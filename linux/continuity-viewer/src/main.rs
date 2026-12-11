use anyhow::{bail, Context, Result};
use clap::Parser;
use openh264::decoder::Decoder;
use openh264::formats::YUVSource;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalSize};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

#[derive(Parser, Debug)]
#[command(name = "continuity-viewer", about = "Native App Cast viewer for ProjectContinuity")]
struct Args {
    #[arg(long)]
    package: String,
    #[arg(long)]
    device_id: Option<String>,
    #[arg(long)]
    host: Option<String>,
    #[arg(long)]
    port: Option<u16>,
    #[arg(long)]
    phone_w: u32,
    #[arg(long)]
    phone_h: u32,
    #[arg(long)]
    phone_dpi: u32,
    #[arg(long, default_value = "")]
    supported_codecs: String,
    #[arg(long, default_value_t = 0)]
    width: i32,
    #[arg(long, default_value_t = 0)]
    height: i32,
    #[arg(long, default_value_t = 0)]
    dpi: i32,
    #[arg(long, default_value_t = 60)]
    fps: i32,
    #[arg(long)]
    socket: Option<PathBuf>,
}

fn default_socket_path() -> PathBuf {
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        return PathBuf::from(runtime).join("continuityd.sock");
    }
    PathBuf::from("/tmp/continuityd.sock")
}

fn ipc_call_sync(sock_path: &PathBuf, payload: serde_json::Value) -> Result<serde_json::Value> {
    let mut stream = UnixStream::connect(sock_path)
        .with_context(|| format!("Failed to connect to {}", sock_path.display()))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let msg = serde_json::to_string(&payload)? + "\n";
    stream.write_all(msg.as_bytes())?;
    stream.flush()?;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let resp: serde_json::Value = serde_json::from_str(&line)?;
    if !resp["ok"].as_bool().unwrap_or(false) {
        bail!(
            "{}",
            resp["error"].as_str().unwrap_or("Unknown IPC error")
        );
    }
    Ok(resp["data"].clone())
}

fn spawn_input_sender(sock_path: PathBuf) -> Result<Sender<String>> {
    let mut stream = UnixStream::connect(&sock_path)
        .with_context(|| format!("Failed to connect to {}", sock_path.display()))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let (tx, rx) = mpsc::channel::<String>();

    std::thread::spawn(move || {
        let mut line = String::new();
        while let Ok(mut msg) = rx.recv() {
            // Coalesce queued pointer-move events so rapid mouse movement stays zero-lag.
            if msg.contains("\"mouse_move\"") || msg.contains("\"action\":2") {
                while let Ok(next) = rx.try_recv() {
                    if next.contains("\"mouse_move\"") || next.contains("\"action\":2") {
                        msg = next;
                    } else {
                        if stream.write_all(msg.as_bytes()).is_err() {
                            return;
                        }
                        line.clear();
                        if reader.read_line(&mut line).is_err() {
                            return;
                        }
                        msg = next;
                        break;
                    }
                }
            }
            if stream.write_all(msg.as_bytes()).is_err() {
                break;
            }
            line.clear();
            if reader.read_line(&mut line).is_err() {
                break;
            }
        }
    });

    Ok(tx)
}

fn map_keycode(code: KeyCode) -> Option<i32> {
    match code {
        KeyCode::Escape => Some(111),
        KeyCode::Home => Some(122),
        KeyCode::End => Some(123),
        KeyCode::PageUp => Some(92),
        KeyCode::PageDown => Some(93),
        KeyCode::Insert => Some(124),
        KeyCode::Delete => Some(112),
        KeyCode::Tab => Some(61),
        KeyCode::CapsLock => Some(115),
        KeyCode::ShiftLeft => Some(59),
        KeyCode::ShiftRight => Some(60),
        KeyCode::ControlLeft => Some(113),
        KeyCode::ControlRight => Some(114),
        KeyCode::AltLeft => Some(57),
        KeyCode::AltRight => Some(58),
        KeyCode::F1 => Some(131),
        KeyCode::F2 => Some(132),
        KeyCode::F3 => Some(133),
        KeyCode::F4 => Some(134),
        KeyCode::F5 => Some(135),
        KeyCode::F6 => Some(136),
        KeyCode::F7 => Some(137),
        KeyCode::F8 => Some(138),
        KeyCode::F9 => Some(139),
        KeyCode::F10 => Some(140),
        KeyCode::F11 => Some(141),
        KeyCode::F12 => Some(142),
        KeyCode::Enter | KeyCode::NumpadEnter => Some(66),
        KeyCode::Backspace => Some(67),
        KeyCode::Space => Some(62),
        KeyCode::Comma => Some(55),
        KeyCode::Period | KeyCode::NumpadDecimal => Some(56),
        KeyCode::Minus | KeyCode::NumpadSubtract => Some(69),
        KeyCode::Equal => Some(70),
        KeyCode::BracketLeft => Some(71),
        KeyCode::BracketRight => Some(72),
        KeyCode::Backslash => Some(73),
        KeyCode::Semicolon => Some(74),
        KeyCode::Quote => Some(75),
        KeyCode::Backquote => Some(68),
        KeyCode::Slash | KeyCode::NumpadDivide => Some(76),
        KeyCode::NumpadAdd => Some(157),
        KeyCode::NumpadMultiply => Some(155),
        KeyCode::ArrowUp => Some(19),
        KeyCode::ArrowDown => Some(20),
        KeyCode::ArrowLeft => Some(21),
        KeyCode::ArrowRight => Some(22),
        KeyCode::Digit0 | KeyCode::Numpad0 => Some(7),
        KeyCode::Digit1 | KeyCode::Numpad1 => Some(8),
        KeyCode::Digit2 | KeyCode::Numpad2 => Some(9),
        KeyCode::Digit3 | KeyCode::Numpad3 => Some(10),
        KeyCode::Digit4 | KeyCode::Numpad4 => Some(11),
        KeyCode::Digit5 | KeyCode::Numpad5 => Some(12),
        KeyCode::Digit6 | KeyCode::Numpad6 => Some(13),
        KeyCode::Digit7 | KeyCode::Numpad7 => Some(14),
        KeyCode::Digit8 | KeyCode::Numpad8 => Some(15),
        KeyCode::Digit9 | KeyCode::Numpad9 => Some(16),
        KeyCode::KeyA => Some(29),
        KeyCode::KeyB => Some(30),
        KeyCode::KeyC => Some(31),
        KeyCode::KeyD => Some(32),
        KeyCode::KeyE => Some(33),
        KeyCode::KeyF => Some(34),
        KeyCode::KeyG => Some(35),
        KeyCode::KeyH => Some(36),
        KeyCode::KeyI => Some(37),
        KeyCode::KeyJ => Some(38),
        KeyCode::KeyK => Some(39),
        KeyCode::KeyL => Some(40),
        KeyCode::KeyM => Some(41),
        KeyCode::KeyN => Some(42),
        KeyCode::KeyO => Some(43),
        KeyCode::KeyP => Some(44),
        KeyCode::KeyQ => Some(45),
        KeyCode::KeyR => Some(46),
        KeyCode::KeyS => Some(47),
        KeyCode::KeyT => Some(48),
        KeyCode::KeyU => Some(49),
        KeyCode::KeyV => Some(50),
        KeyCode::KeyW => Some(51),
        KeyCode::KeyX => Some(52),
        KeyCode::KeyY => Some(53),
        KeyCode::KeyZ => Some(54),
        _ => None,
    }
}

use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::Condvar;

extern "C" {
    fn lavc_probe_hw(mime: *const c_char) -> c_int;
    fn lavc_dec_create(mime: *const c_char, prefer_hw: c_int) -> *mut c_void;
    fn lavc_dec_is_hw(d: *mut c_void) -> c_int;
    fn lavc_dec_decode(
        d: *mut c_void,
        data: *const u8,
        len: c_int,
        out_pixels: *mut *mut u32,
        out_cap: *mut c_int,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> c_int;
    fn lavc_dec_decode_dmabuf(
        d: *mut c_void,
        data: *const u8,
        len: c_int,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> *mut c_void;
    fn lavc_drm_frame_free(drm_frame: *mut c_void);
    fn lavc_dec_destroy(d: *mut c_void);

    fn vk_presenter_create(
        platform: SurfacePlatform,
        display: *mut c_void,
        surface: *mut c_void,
        xid: std::ffi::c_ulong,
        width: u32,
        height: u32,
    ) -> *mut c_void;
    fn vk_presenter_resize(ctx: *mut c_void, width: u32, height: u32);
    fn vk_presenter_present_dmabuf(
        ctx: *mut c_void,
        drm_frame: *mut c_void,
        x_ndc: f32,
        y_ndc: f32,
        w_ndc: f32,
        h_ndc: f32,
    ) -> c_int;
    fn vk_presenter_destroy(ctx: *mut c_void);

    fn audio_out_create(is_opus: c_int, sample_rate: c_int, channels: c_int) -> *mut c_void;
    fn audio_out_write(ctx: *mut c_void, data: *const u8, len: c_int) -> c_int;
    fn audio_out_destroy(ctx: *mut c_void);
}

struct AudioPlayer {
    ptr: *mut c_void,
}

impl AudioPlayer {
    fn new(is_opus: bool, sample_rate: u32, channels: u16) -> Option<Self> {
        let ptr = unsafe {
            audio_out_create(
                if is_opus { 1 } else { 0 },
                sample_rate as c_int,
                channels as c_int,
            )
        };
        if ptr.is_null() {
            None
        } else {
            Some(Self { ptr })
        }
    }

    fn write(&mut self, data: &[u8]) -> bool {
        unsafe { audio_out_write(self.ptr, data.as_ptr(), data.len() as c_int) == 0 }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { audio_out_destroy(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

struct DmaBufFrame {
    ptr: *mut c_void,
    width: usize,
    height: usize,
}

unsafe impl Send for DmaBufFrame {}

impl Drop for DmaBufFrame {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { lavc_drm_frame_free(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

#[repr(u32)]
enum SurfacePlatform {
    Wayland,
    Xlib,
    Xcb,
}

struct VkPresenter {
    ptr: *mut c_void,
}

impl VkPresenter {
    fn new(window: &Window) -> Option<Self> {
        let size = window.inner_size();
        let (platform, display, surface, xid, name) = match (
            window.display_handle().ok()?.as_raw(),
            window.window_handle().ok()?.as_raw(),
        ) {
            (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) => (
                SurfacePlatform::Wayland, d.display.as_ptr(), w.surface.as_ptr(), 0, "Wayland",
            ),
            (RawDisplayHandle::Xlib(d), RawWindowHandle::Xlib(w)) => (
                SurfacePlatform::Xlib, d.display?.as_ptr(), std::ptr::null_mut(), w.window, "Xlib",
            ),
            (RawDisplayHandle::Xcb(d), RawWindowHandle::Xcb(w)) => (
                SurfacePlatform::Xcb, d.connection?.as_ptr(), std::ptr::null_mut(),
                w.window.get().into(), "Xcb",
            ),
            _ => {
                eprintln!("continuity-viewer: unsupported Vulkan window/display handles");
                return None;
            }
        };
        let ptr = unsafe {
            vk_presenter_create(platform, display, surface, xid, size.width, size.height)
        };
        if ptr.is_null() {
            eprintln!("continuity-viewer: Vulkan presenter initialization failed on {name}");
            None
        } else {
            eprintln!("continuity-viewer: presenter=vulkan ({name}, DMA-BUF)");
            Some(Self { ptr })
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        unsafe { vk_presenter_resize(self.ptr, width, height) };
    }

    fn present_dmabuf(&mut self, frame: &DmaBufFrame, x_ndc: f32, y_ndc: f32, w_ndc: f32, h_ndc: f32) -> bool {
        unsafe { vk_presenter_present_dmabuf(self.ptr, frame.ptr, x_ndc, y_ndc, w_ndc, h_ndc) == 0 }
    }
}

impl Drop for VkPresenter {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { vk_presenter_destroy(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

struct LavcDecoder {
    ptr: *mut c_void,
    pixels: *mut u32,
    cap: c_int,
}

impl LavcDecoder {
    fn new(mime: &str, prefer_hw: bool) -> Option<Self> {
        let c_mime = CString::new(mime).ok()?;
        let ptr = unsafe { lavc_dec_create(c_mime.as_ptr(), if prefer_hw { 1 } else { 0 }) };
        if ptr.is_null() {
            None
        } else {
            Some(Self {
                ptr,
                pixels: std::ptr::null_mut(),
                cap: 0,
            })
        }
    }

    fn is_hw(&self) -> bool {
        unsafe { lavc_dec_is_hw(self.ptr) != 0 }
    }

    fn decode_dmabuf(&mut self, pkt: &[u8]) -> Option<DmaBufFrame> {
        let mut w: c_int = 0;
        let mut h: c_int = 0;
        let ptr = unsafe {
            lavc_dec_decode_dmabuf(
                self.ptr,
                pkt.as_ptr(),
                pkt.len() as c_int,
                &mut w,
                &mut h,
            )
        };
        if !ptr.is_null() && w > 0 && h > 0 {
            Some(DmaBufFrame {
                ptr,
                width: w as usize,
                height: h as usize,
            })
        } else {
            if !ptr.is_null() {
                unsafe { lavc_drm_frame_free(ptr) };
            }
            None
        }
    }

    fn decode_into(&mut self, pkt: &[u8], dst: &mut FrameData) -> bool {
        let mut w: c_int = 0;
        let mut h: c_int = 0;
        let ret = unsafe {
            lavc_dec_decode(
                self.ptr,
                pkt.as_ptr(),
                pkt.len() as c_int,
                &mut self.pixels,
                &mut self.cap,
                &mut w,
                &mut h,
            )
        };
        if ret > 0 && w > 0 && h > 0 && !self.pixels.is_null() {
            let uw = w as usize;
            let uh = h as usize;
            let count = uw * uh;
            dst.width = uw;
            dst.height = uh;
            dst.pixels.resize(count, 0);
            unsafe {
                std::ptr::copy_nonoverlapping(self.pixels, dst.pixels.as_mut_ptr(), count);
            }
            true
        } else {
            false
        }
    }
}

impl Drop for LavcDecoder {
    fn drop(&mut self) {
        unsafe {
            lavc_dec_destroy(self.ptr);
            if !self.pixels.is_null() {
                libc_free(self.pixels as *mut c_void);
            }
        }
    }
}

extern "C" {
    #[link_name = "free"]
    fn libc_free(ptr: *mut c_void);
}

fn select_best_codec(supported_csv: &str) -> String {
    let phone_codecs: Vec<&str> = supported_csv
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let supports = |mime: &str| {
        phone_codecs.is_empty() || phone_codecs.iter().any(|c| c.eq_ignore_ascii_case(mime))
    };
    for mime in ["video/hevc", "video/avc", "video/av01"] {
        if supports(mime) {
            if let Ok(cm) = CString::new(mime) {
                if unsafe { lavc_probe_hw(cm.as_ptr()) } != 0 {
                    return mime.to_string();
                }
            }
        }
    }
    "video/avc".to_string()
}

struct ResizeJob {
    display_id: i32,
    width: u32,
    height: u32,
    dpi: i32,
}

fn spawn_resize_worker(
    sock_path: PathBuf,
    device_id: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    shared_display_id: Arc<Mutex<Option<i32>>>,
) -> Arc<(Mutex<Option<ResizeJob>>, Condvar)> {
    let slot: Arc<(Mutex<Option<ResizeJob>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));
    let worker_slot = slot.clone();
    std::thread::spawn(move || loop {
        let job = {
            let (lock, cv) = &*worker_slot;
            let mut guard = lock.lock().unwrap();
            while guard.is_none() {
                guard = cv.wait(guard).unwrap();
            }
            guard.take().unwrap()
        };
        if let Ok(resp) = ipc_call_sync(
            &sock_path,
            serde_json::json!({
                "cmd": "resize_app",
                "device_id": device_id,
                "host": host,
                "port": port,
                "display_id": job.display_id,
                "width": job.width as i32,
                "height": job.height as i32,
                "dpi": job.dpi,
            }),
        ) {
            if let Some(new_did) = resp["display_id"].as_i64() {
                *shared_display_id.lock().unwrap() = Some(new_did as i32);
            }
        }
    });
    slot
}

struct FrameData {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
enum ViewerEvent {
    Redraw,
    StreamClosed,
}

struct ViewerApp {
    args: Args,
    sock_path: PathBuf,
    display_id: Arc<Mutex<Option<i32>>>,
    frame_buf: Arc<Mutex<FrameData>>,
    dmabuf_slot: Arc<Mutex<Option<DmaBufFrame>>>,
    frame_dims: Arc<Mutex<(u32, u32)>>,
    /// Stream size the window shape was last matched to.
    snapped_dims: (u32, u32),
    current_dmabuf: Option<DmaBufFrame>,
    input_tx: Sender<String>,
    resize_slot: Arc<(Mutex<Option<ResizeJob>>, Condvar)>,
    proxy: EventLoopProxy<ViewerEvent>,
    vk: Option<VkPresenter>,
    window: Option<Arc<Window>>,
    mouse_down: bool,
    cursor_pos: (f64, f64),
    last_mouse_pos: Option<(f32, f32)>,
    pending_resize: Option<(u32, u32, Instant)>,
    last_sent_size: (u32, u32),
}

impl ViewerApp {
    fn align8(v: u32) -> u32 {
        ((v.max(320) + 15) / 16) * 16
    }

    fn dynamic_dpi(&self, height: u32) -> i32 {
        if self.args.dpi > 0 {
            return self.args.dpi;
        }
        let ph = self.args.phone_h.max(1);
        let pdpi = self.args.phone_dpi.max(160);
        ((height * pdpi) / ph).clamp(160, pdpi) as i32
    }

    fn viewport(vid_w: u32, vid_h: u32, dst_w: u32, dst_h: u32) -> (u32, u32, u32, u32) {
        if dst_w == 0 || dst_h == 0 || vid_w == 0 || vid_h == 0 {
            return (0, 0, 0, 0);
        }
        let target_ratio = vid_w as f64 / vid_h as f64;
        let win_ratio = dst_w as f64 / dst_h as f64;
        if win_ratio > target_ratio {
            let vh = dst_h;
            let vw = ((vh as f64 * target_ratio).round() as u32).clamp(1, dst_w);
            let vx = (dst_w - vw) / 2;
            (vx, 0, vw, vh)
        } else {
            let vw = dst_w;
            let vh = ((vw as f64 / target_ratio).round() as u32).clamp(1, dst_h);
            let vy = (dst_h - vh) / 2;
            (0, vy, vw, vh)
        }
    }

    fn map_coords(&self, px: f64, py: f64) -> Option<(f32, f32)> {
        let win = self.window.as_ref()?;
        let size = win.inner_size();
        let (vid_w, vid_h) = *self.frame_dims.lock().unwrap();
        let (vx, vy, vw, vh) = Self::viewport(vid_w, vid_h, size.width, size.height);
        if vw == 0 || vh == 0 {
            return None;
        }
        let rx = px - vx as f64;
        let ry = py - vy as f64;
        if rx < 0.0 || ry < 0.0 || rx >= vw as f64 || ry >= vh as f64 {
            return None;
        }
        let tx = ((rx / vw as f64) * vid_w as f64)
            .clamp(0.0, (vid_w - 1) as f64) as f32;
        let ty = ((ry / vh as f64) * vid_h as f64)
            .clamp(0.0, (vid_h - 1) as f64) as f32;
        Some((tx, ty))
    }

    fn current_display_id(&self) -> Option<i32> {
        *self.display_id.lock().unwrap()
    }

    fn send_touch(&self, action: &str, x: f32, y: f32) {
        let Some(did) = self.current_display_id() else {
            return;
        };
        let msg = serde_json::json!({
            "cmd": "touch",
            "display_id": did,
            "pointer_id": 1,
            "action": action,
            "x": x,
            "y": y,
            "pressure": 1.0,
        })
        .to_string()
            + "\n";
        let _ = self.input_tx.send(msg);
    }

    fn send_key(&self, key_code: i32, down: bool) {
        let Some(did) = self.current_display_id() else {
            return;
        };
        let msg = serde_json::json!({
            "cmd": "key",
            "display_id": did,
            "key_code": key_code,
            "down": down,
        })
        .to_string()
            + "\n";
        let _ = self.input_tx.send(msg);
    }

    fn send_scroll(&self, x_axis: f32, y_axis: f32) {
        let Some(did) = self.current_display_id() else {
            return;
        };
        let msg = serde_json::json!({
            "cmd": "scroll",
            "display_id": did,
            "x_axis": x_axis,
            "y_axis": y_axis,
        })
        .to_string()
            + "\n";
        let _ = self.input_tx.send(msg);
    }

    fn send_mouse_move(&self, dx: f32, dy: f32) {
        let Some(did) = self.current_display_id() else {
            return;
        };
        let msg = serde_json::json!({
            "cmd": "mouse_move",
            "display_id": did,
            "dx": dx,
            "dy": dy,
        })
        .to_string()
            + "\n";
        let _ = self.input_tx.send(msg);
    }

    fn send_mouse_button(&self, button_code: i32, down: bool) {
        let Some(did) = self.current_display_id() else {
            return;
        };
        let msg = serde_json::json!({
            "cmd": "mouse_button",
            "display_id": did,
            "button_code": button_code,
            "down": down,
        })
        .to_string()
            + "\n";
        let _ = self.input_tx.send(msg);
    }

    fn sync_mouse_to(&mut self, tx: f32, ty: f32) {
        if let Some((lx, ly)) = self.last_mouse_pos {
            if (tx - lx).abs() < 0.5 && (ty - ly).abs() < 0.5 {
                return;
            }
        }
        self.send_mouse_move(tx, ty);
        self.last_mouse_pos = Some((tx, ty));
    }

    fn start_cast(&mut self, rw: u32, rh: u32) {
        let w = if self.args.width > 0 {
            Self::align8(self.args.width as u32)
        } else {
            rw
        };
        let h = if self.args.height > 0 {
            Self::align8(self.args.height as u32)
        } else {
            rh
        };
        let dpi = self.dynamic_dpi(h);
        self.last_sent_size = (w, h);
        let best_codec = select_best_codec(&self.args.supported_codecs);

        let resp = match ipc_call_sync(
            &self.sock_path,
            serde_json::json!({
                "cmd": "start_app",
                "device_id": self.args.device_id,
                "host": self.args.host,
                "port": self.args.port,
                "package_name": self.args.package,
                "width": w as i32,
                "height": h as i32,
                "dpi": dpi,
                "fps": self.args.fps,
                "video_codec": best_codec,
            }),
        ) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("start_app failed: {e:#}");
                return;
            }
        };

        let Some(host) = resp["host"].as_str() else { return };
        let Some(stream_port) = resp["stream_port"].as_u64() else { return };
        let Some(display_id) = resp["display_id"].as_i64() else { return };
        let negotiated_codec = resp["negotiated_codec"]
            .as_str()
            .unwrap_or(&best_codec)
            .to_string();
        let audio_sock = resp["audio_sock"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let video_sock = resp["video_sock"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let negotiated_audio_codec = resp["negotiated_audio_codec"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let stream_token = resp["stream_token"]
            .as_str()
            .unwrap_or("")
            .to_string();

        *self.display_id.lock().unwrap() = Some(display_id as i32);
        let stream_host = host.to_string();
        let stream_port = stream_port as u16;
        let buf_clone = self.frame_buf.clone();
        let dmabuf_clone = self.dmabuf_slot.clone();
        let dims_clone = self.frame_dims.clone();
        let proxy = self.proxy.clone();

        if !audio_sock.is_empty() {
            let audio_token = stream_token.clone();
            std::thread::spawn(move || {
                let Ok(mut atcp) = UnixStream::connect(&audio_sock) else {
                    eprintln!("Failed to connect audio unix socket {audio_sock}");
                    return;
                };
                if !audio_token.is_empty() && atcp.write_all(audio_token.as_bytes()).is_err() {
                    return;
                }
                let mut hdr = [0u8; 10];
                if atcp.read_exact(&mut hdr).is_err() {
                    return;
                }
                let is_opus = &hdr[0..4] == b"OPUS";
                let sample_rate = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
                let channels = u16::from_be_bytes([hdr[8], hdr[9]]);
                let Some(mut player) = AudioPlayer::new(is_opus, sample_rate, channels) else {
                    eprintln!("continuity-viewer: failed to open PulseAudio output");
                    return;
                };
                eprintln!(
                    "continuity-viewer: audio={} ({}Hz {}ch)",
                    if negotiated_audio_codec.is_empty() {
                        if is_opus { "audio/opus" } else { "audio/raw" }
                    } else {
                        negotiated_audio_codec.as_str()
                    },
                    sample_rate,
                    channels
                );
                let mut len_buf = [0u8; 4];
                let mut pkt = Vec::with_capacity(4096);
                while atcp.read_exact(&mut len_buf).is_ok() {
                    let len = u32::from_be_bytes(len_buf) as usize;
                    if len == 0 || len > 256 * 1024 {
                        break;
                    }
                    pkt.resize(len, 0);
                    if atcp.read_exact(&mut pkt).is_err() {
                        break;
                    }
                    if !player.write(&pkt) {
                        break;
                    }
                }
            });
        }

        std::thread::spawn(move || {
            let Ok(mut tcp) = UnixStream::connect(&video_sock) else {
                eprintln!("Failed to connect video unix socket {video_sock}");
                return;
            };
            if !stream_token.is_empty() && tcp.write_all(stream_token.as_bytes()).is_err() {
                return;
            }

            enum ActiveDecoder {
                Lavc(LavcDecoder),
                OpenH264(Decoder),
            }
            let mut dec = if let Some(ld) = LavcDecoder::new(&negotiated_codec, true) {
                eprintln!(
                    "continuity-viewer: codec={} decoder=libavcodec(hw={})",
                    negotiated_codec,
                    ld.is_hw()
                );
                ActiveDecoder::Lavc(ld)
            } else if let Ok(oh) = Decoder::new() {
                eprintln!("continuity-viewer: codec=video/avc decoder=openh264");
                ActiveDecoder::OpenH264(oh)
            } else {
                eprintln!("Failed to initialize any video decoder for {negotiated_codec}");
                return;
            };

            let mut len_buf = [0u8; 4];
            let mut pkt = Vec::with_capacity(65536);
            let mut local_frame = FrameData {
                width: 0,
                height: 0,
                pixels: Vec::new(),
            };
            let mut last_fb = Instant::now();
            let mut rx_bytes: u64 = 0;
            let mut rx_frames: u32 = 0;
            let mut max_decode_ms: u16 = 0;
            let mut decode_fail_streak: u32 = 0;
            while tcp.read_exact(&mut len_buf).is_ok() {
                let len = u32::from_be_bytes(len_buf) as usize;
                if len == 0 || len > 8 * 1024 * 1024 {
                    break;
                }
                pkt.resize(len, 0);
                if tcp.read_exact(&mut pkt).is_err() {
                    break;
                }
                rx_bytes += (4 + len) as u64;
                let t_dec0 = Instant::now();
                let decoded = match &mut dec {
                    ActiveDecoder::Lavc(ld) if ld.is_hw() => {
                        if let Some(df) = ld.decode_dmabuf(&pkt) {
                            *dims_clone.lock().unwrap() = (df.width as u32, df.height as u32);
                            *dmabuf_clone.lock().unwrap() = Some(df);
                            true
                        } else {
                            false
                        }
                    }
                    ActiveDecoder::Lavc(ld) => {
                        if ld.decode_into(&pkt, &mut local_frame) {
                            *dims_clone.lock().unwrap() = (local_frame.width as u32, local_frame.height as u32);
                            let mut guard = buf_clone.lock().unwrap();
                            guard.width = local_frame.width;
                            guard.height = local_frame.height;
                            std::mem::swap(&mut guard.pixels, &mut local_frame.pixels);
                            true
                        } else {
                            false
                        }
                    }
                    ActiveDecoder::OpenH264(oh) => {
                        if let Ok(Some(yuv)) = oh.decode(&pkt) {
                            yuv_to_rgb32_into(&yuv, &mut local_frame);
                            *dims_clone.lock().unwrap() = (local_frame.width as u32, local_frame.height as u32);
                            let mut guard = buf_clone.lock().unwrap();
                            guard.width = local_frame.width;
                            guard.height = local_frame.height;
                            std::mem::swap(&mut guard.pixels, &mut local_frame.pixels);
                            true
                        } else {
                            false
                        }
                    }
                };
                let dec_ms = t_dec0.elapsed().as_millis().min(u16::MAX as u128) as u16;
                if dec_ms > max_decode_ms {
                    max_decode_ms = dec_ms;
                }
                if decoded {
                    rx_frames += 1;
                    decode_fail_streak = 0;
                    if proxy.send_event(ViewerEvent::Redraw).is_err() {
                        break;
                    }
                } else {
                    decode_fail_streak += 1;
                }

                let fb_elapsed = last_fb.elapsed();
                if fb_elapsed >= Duration::from_millis(250) || decode_fail_streak >= 15 {
                    let secs = fb_elapsed.as_secs_f64().max(0.05);
                    let recv_bps = ((rx_bytes as f64 * 8.0) / secs) as u32;
                    let rx_fps_x10 = ((rx_frames as f64 * 10.0) / secs) as u32;
                    let req_kf = decode_fail_streak >= 15;
                    let congested = max_decode_ms > 35;
                    let mut flags: u8 = 0;
                    if req_kf {
                        flags |= 0x01;
                        decode_fail_streak = 0;
                    }
                    if congested {
                        flags |= 0x02;
                    }
                    let mut fb = [0u8; 12];
                    fb[0] = if req_kf { 2 } else { 1 };
                    fb[1] = flags;
                    fb[2..4].copy_from_slice(&max_decode_ms.to_be_bytes());
                    fb[4..8].copy_from_slice(&recv_bps.to_be_bytes());
                    fb[8..12].copy_from_slice(&rx_fps_x10.to_be_bytes());
                    let _ = tcp.write_all(&fb);
                    last_fb = Instant::now();
                    rx_bytes = 0;
                    rx_frames = 0;
                    max_decode_ms = 0;
                }
            }
            let _ = proxy.send_event(ViewerEvent::StreamClosed);
        });
    }

    fn stop_cast(&mut self) {
        if let Some(did) = self.display_id.lock().unwrap().take() {
            let _ = ipc_call_sync(
                &self.sock_path,
                serde_json::json!({
                    "cmd": "stop_app",
                    "device_id": self.args.device_id,
                    "host": self.args.host,
                    "port": self.args.port,
                    "display_id": did,
                }),
            );
        }
    }
}

impl ApplicationHandler<ViewerEvent> for ViewerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        // Open the window in the shape of the stream: the requested cast size if one was given,
        // otherwise a phone-shaped window. Large sizes are scaled down to fit a laptop screen.
        let (want_w, want_h) = if self.args.width > 0 && self.args.height > 0 {
            (self.args.width as u32, self.args.height as u32)
        } else {
            ((self.args.phone_w / 3).max(360), (self.args.phone_h / 3).max(720))
        };
        let scale = (1400.0 / want_w as f64).min(860.0 / want_h as f64).min(1.0);
        let init_w = ((want_w as f64 * scale).round() as u32).max(320);
        let init_h = ((want_h as f64 * scale).round() as u32).max(320);
        let attrs = Window::default_attributes()
            .with_title(&self.args.package)
            .with_resizable(true)
            .with_min_inner_size(LogicalSize::new(320, 320))
            .with_inner_size(LogicalSize::new(init_w, init_h));
        let window = Arc::new(event_loop.create_window(attrs).unwrap());
        let size = window.inner_size();
        let vk = VkPresenter::new(&window);
        if size.width >= 320 && size.height >= 320 {
            self.pending_resize = Some((
                Self::align8(size.width),
                Self::align8(size.height),
                Instant::now(),
            ));
        }
        window.request_redraw();
        self.window = Some(window);
        self.vk = vk;
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: ViewerEvent) {
        match event {
            ViewerEvent::Redraw => {
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            ViewerEvent::StreamClosed => {
                self.stop_cast();
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.stop_cast();
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(vk) = &mut self.vk {
                    vk.resize(new_size.width, new_size.height);
                }
                if new_size.width >= 320 && new_size.height >= 320 {
                    let rw = Self::align8(new_size.width);
                    let rh = Self::align8(new_size.height);
                    self.pending_resize = Some((rw, rh, Instant::now()));
                }
                if let Some(win) = &self.window {
                    win.request_redraw();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.last_mouse_pos = None;
            }
            WindowEvent::Focused(false) => {
                self.last_mouse_pos = None;
                let msg = serde_json::json!({
                    "cmd": "focus_display",
                    "display_id": 0,
                })
                .to_string()
                    + "\n";
                let _ = self.input_tx.send(msg);
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x, position.y);
                if let Some((tx, ty)) = self.map_coords(position.x, position.y) {
                    self.sync_mouse_to(tx, ty);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let button_code = match button {
                    MouseButton::Left => Some(1),     // BUTTON_PRIMARY
                    MouseButton::Right => Some(2),    // BUTTON_SECONDARY
                    MouseButton::Middle => Some(4),   // BUTTON_TERTIARY
                    MouseButton::Back => Some(8),     // BUTTON_BACK
                    MouseButton::Forward => Some(16), // BUTTON_FORWARD
                    _ => None,
                };
                if let Some(code) = button_code {
                    let (px, py) = self.cursor_pos;
                    if let Some((tx, ty)) = self.map_coords(px, py) {
                        self.sync_mouse_to(tx, ty);
                    }
                    let down = state == ElementState::Pressed;
                    if button == MouseButton::Left {
                        self.mouse_down = down;
                    }
                    self.send_mouse_button(code, down);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    if let Some(android_key) = map_keycode(code) {
                        self.send_key(android_key, event.state == ElementState::Pressed);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x, y),
                    MouseScrollDelta::PixelDelta(pos) => {
                        ((pos.x as f32) / 40.0, (pos.y as f32) / 40.0)
                    }
                };
                if dx != 0.0 || dy != 0.0 {
                    self.send_scroll(dx.clamp(-1.0, 1.0), dy.clamp(-1.0, 1.0));
                }
            }
            WindowEvent::HoveredFile(_) => {
                if let Some(win) = &self.window {
                    win.set_title("Drop file to send to phone...");
                }
            }
            WindowEvent::HoveredFileCancelled => {
                if let Some(win) = &self.window {
                    win.set_title(&self.args.package);
                }
            }
            WindowEvent::DroppedFile(path) => {
                if let Some(win) = &self.window {
                    win.set_title(&self.args.package);
                }
                let sock_path = self.sock_path.clone();
                let device_id = self.args.device_id.clone();
                let host = self.args.host.clone();
                let port = self.args.port;
                std::thread::spawn(move || {
                    let abs = std::fs::canonicalize(&path).unwrap_or(path);
                    let req = serde_json::json!({
                        "cmd": "send_file",
                        "device_id": device_id,
                        "host": host,
                        "port": port,
                        "path": abs.to_string_lossy(),
                    });
                    match ipc_call_sync(&sock_path, req) {
                        Ok(resp) => eprintln!("File sent: {resp}"),
                        Err(e) => eprintln!("File send failed: {e}"),
                    }
                });
            }
            WindowEvent::RedrawRequested => {
                let Some(win) = &self.window else {
                    return;
                };
                let size = win.inner_size();
                if size.width == 0 || size.height == 0 {
                    return;
                }
                if let Some(newer) = self.dmabuf_slot.lock().unwrap().take() {
                    self.current_dmabuf = Some(newer);
                }
                // Keep the window in the stream's shape so the picture fills it (no letterboxing).
                if let Some(df) = &self.current_dmabuf {
                    let dims = (df.width as u32, df.height as u32);
                    if dims != self.snapped_dims && dims.0 > 0 && dims.1 > 0 {
                        self.snapped_dims = dims;
                        let vid_ratio = dims.0 as f64 / dims.1 as f64;
                        let win_ratio = size.width as f64 / size.height as f64;
                        if (vid_ratio / win_ratio - 1.0).abs() > 0.02 {
                            let max_h = win
                                .current_monitor()
                                .map(|m| (m.size().height as f64 * 0.88) as u32)
                                .unwrap_or(860);
                            let mut tw = size.width;
                            let mut th = (tw as f64 / vid_ratio).round() as u32;
                            if th > max_h {
                                th = max_h;
                                tw = (th as f64 * vid_ratio).round() as u32;
                            }
                            let _ = win.request_inner_size(PhysicalSize::new(tw.max(320), th.max(320)));
                        }
                    }
                }
                if let (Some(vk), Some(df)) = (&mut self.vk, &self.current_dmabuf) {
                    let (vx, vy, vw, vh) =
                        Self::viewport(df.width as u32, df.height as u32, size.width, size.height);
                    let ww = size.width as f32;
                    let wh = size.height as f32;
                    let x_ndc = (vx as f32 / ww) * 2.0 - 1.0;
                    let y_ndc = (vy as f32 / wh) * 2.0 - 1.0;
                    let w_ndc = (vw as f32 / ww) * 2.0;
                    let h_ndc = (vh as f32 / wh) * 2.0;
                    vk.present_dmabuf(df, x_ndc, y_ndc, w_ndc, h_ndc);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some((rw, rh, when)) = self.pending_resize {
            let delay = if self.current_display_id().is_none() {
                Duration::from_millis(16)
            } else {
                Duration::from_millis(25)
            };
            if when.elapsed() >= delay {
                self.pending_resize = None;
                if self.current_display_id().is_none() {
                    self.start_cast(rw, rh);
                } else if (rw, rh) != self.last_sent_size {
                    if let Some(did) = self.current_display_id() {
                        self.last_sent_size = (rw, rh);
                        let dpi = self.dynamic_dpi(rh);
                        let (lock, cv) = &*self.resize_slot;
                        *lock.lock().unwrap() = Some(ResizeJob {
                            display_id: did,
                            width: rw,
                            height: rh,
                            dpi,
                        });
                        cv.notify_one();
                    }
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(when + delay));
            }
        }
    }
}

fn yuv_to_rgb32_into(yuv: &impl YUVSource, dst: &mut FrameData) {
    let (w, h) = yuv.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    if dst.width != w || dst.height != h {
        dst.width = w;
        dst.height = h;
        dst.pixels.resize(w * h, 0);
    }
    let y_plane = yuv.y();
    let u_plane = yuv.u();
    let v_plane = yuv.v();
    let (y_stride, u_stride, v_stride) = yuv.strides();

    for y in 0..h {
        let y_row = y * y_stride;
        let u_row = (y / 2) * u_stride;
        let v_row = (y / 2) * v_stride;
        let out_row = y * w;
        for x in 0..w {
            let yy = y_plane[y_row + x] as i32 - 16;
            let uu = u_plane[u_row + x / 2] as i32 - 128;
            let vv = v_plane[v_row + x / 2] as i32 - 128;

            let c = 298 * yy.max(0);
            let r = ((c + 409 * vv + 128) >> 8).clamp(0, 255) as u32;
            let g = ((c - 100 * uu - 208 * vv + 128) >> 8).clamp(0, 255) as u32;
            let b = ((c + 516 * uu + 128) >> 8).clamp(0, 255) as u32;
            dst.pixels[out_row + x] = (r << 16) | (g << 8) | b;
        }
    }
}

static STOP_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn handle_sig(_sig: c_int) {
    STOP_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

extern "C" {
    fn signal(sig: c_int, handler: extern "C" fn(c_int)) -> usize;
}

fn main() -> Result<()> {
    unsafe {
        signal(2, handle_sig);  // SIGINT
        signal(15, handle_sig); // SIGTERM
    }
    let args = Args::parse();
    let sock_path = args.socket.clone().unwrap_or_else(default_socket_path);
    let input_tx = spawn_input_sender(sock_path.clone())?;

    let frame_buf = Arc::new(Mutex::new(FrameData {
        width: 0,
        height: 0,
        pixels: Vec::new(),
    }));

    let shared_display_id = Arc::new(Mutex::new(None));
    let resize_slot = spawn_resize_worker(
        sock_path.clone(),
        args.device_id.clone(),
        args.host.clone(),
        args.port,
        shared_display_id.clone(),
    );

    let event_loop = EventLoop::<ViewerEvent>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let sig_proxy = proxy.clone();
    std::thread::spawn(move || {
        while !STOP_REQUESTED.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = sig_proxy.send_event(ViewerEvent::StreamClosed);
    });

    let mut app = ViewerApp {
        args,
        sock_path,
        display_id: shared_display_id,
        frame_buf,
        dmabuf_slot: Arc::new(Mutex::new(None)),
        frame_dims: Arc::new(Mutex::new((0, 0))),
        snapped_dims: (0, 0),
        current_dmabuf: None,
        input_tx,
        resize_slot,
        proxy,
        window: None,
        vk: None,
        mouse_down: false,
        cursor_pos: (0.0, 0.0),
        last_mouse_pos: None,
        pending_resize: None,
        last_sent_size: (0, 0),
    };
    event_loop.run_app(&mut app)?;
    app.stop_cast();
    Ok(())
}
