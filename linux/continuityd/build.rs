fn main() -> Result<(), Box<dyn std::error::Error>> {
    let proto_dir = std::path::Path::new("../../proto");
    let protos = [
        proto_dir.join("common.proto"),
        proto_dir.join("devicelink.proto"),
        proto_dir.join("appcast.proto"),
        proto_dir.join("input.proto"),
        proto_dir.join("notifications.proto"),
        proto_dir.join("handoff.proto"),
        proto_dir.join("fs.proto"),
        proto_dir.join("webcam.proto"),
        proto_dir.join("envelope.proto"),
    ];
    for p in &protos {
        println!("cargo:rerun-if-changed={}", p.display());
    }
    prost_build::compile_protos(&protos, &[proto_dir])?;
    Ok(())
}
