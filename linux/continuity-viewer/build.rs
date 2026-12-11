use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn compile_spv_words(src: &str, out_name: &str, out_dir: &PathBuf) -> Vec<u32> {
    let out_path = out_dir.join(out_name);
    let status = Command::new("glslc")
        .args(["-O", src, "-o", out_path.to_str().unwrap()])
        .status()
        .expect("Failed to run glslc");
    assert!(status.success(), "glslc failed for {src}");
    let bytes = fs::read(&out_path).unwrap();
    assert!(bytes.len() % 4 == 0);
    bytes
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn format_u32_array(name: &str, words: &[u32]) -> String {
    let mut s = format!("static const uint32_t {name}[] = {{\n");
    for (i, w) in words.iter().enumerate() {
        if i % 8 == 0 {
            s.push_str("    ");
        }
        let _ = write!(s, "0x{w:08x}, ");
        if i % 8 == 7 || i + 1 == words.len() {
            s.push('\n');
        }
    }
    s.push_str("};\n");
    s
}

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=src/lavc_dec.c");
    println!("cargo:rerun-if-changed=src/audio_out.c");
    println!("cargo:rerun-if-changed=src/vk_presenter.c");
    println!("cargo:rerun-if-changed=src/quad.vert");
    println!("cargo:rerun-if-changed=src/quad.frag");

    let vert = compile_spv_words("src/quad.vert", "quad.vert.spv", &out_dir);
    let frag = compile_spv_words("src/quad.frag", "quad.frag.spv", &out_dir);
    let header = format!(
        "#pragma once\n#include <stdint.h>\n{}\n{}\n",
        format_u32_array("quad_vert_spv", &vert),
        format_u32_array("quad_frag_spv", &frag)
    );
    fs::write(out_dir.join("spv_shaders.h"), header).unwrap();

    cc::Build::new()
        .include(&out_dir)
        .file("src/lavc_dec.c")
        .file("src/audio_out.c")
        .file("src/vk_presenter.c")
        .compile("lavc_dec");
    println!("cargo:rustc-link-lib=avcodec");
    println!("cargo:rustc-link-lib=avutil");
    println!("cargo:rustc-link-lib=swscale");
    println!("cargo:rustc-link-lib=pulse-simple");
    println!("cargo:rustc-link-lib=pulse");
    println!("cargo:rustc-link-lib=opus");
    println!("cargo:rustc-link-lib=vulkan");
    println!("cargo:rustc-link-lib=va");
    println!("cargo:rustc-link-lib=va-drm");
}
