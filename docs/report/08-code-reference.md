# 08 · Code reference

## 1. Repository layout

This chapter describes the `main` branch at commit `7b650b6`. `[S]`

| Directory | Contents |
|---|---|
| `android/` | Kotlin companion app, Gradle wrapper, Android resources and AIDL interfaces. `[S]` |
| `docker/` | Build images for Ubuntu, Debian and Android. `[S]` |
| `docs/` | QR pairing protocol and development findings. `[S]` |
| `linux/` | Rust workspace, native viewer code and user service packaging. `[S]` |
| `proto/` | Shared Protocol Buffers schemas. `[S]` |
| `scripts/` | Android provisioning over ADB. `[S]` |
| `dist/` | Local build output ignored by Git. This checkout contains three x86_64 Linux executables in `dist/linux-x86_64/`. `[S]` |

## 2. Linux workspace

`linux/Cargo.toml` lists four members. Three produce Linux executables. The fourth produces the native library shipped in the Android app. `[S]`

### 2.1. `continuityd`

The daemon discovers phones, pairs with them, maintains QUIC connections and exposes local IPC. It also bridges media, clipboard, file and webcam traffic. Its main dependencies include Tokio, Quinn, Rustls, Prost, `mdns-sd`, `rcgen`, Serde, `fuser`, `arboard` and `wl-clipboard-rs`. `[S]`

- `build.rs` generates Rust bindings for the shared Protocol Buffers schemas. `[S]`
- `src/main.rs` runs the daemon, checks local peer credentials and dispatches IPC commands. `[S]`
- `src/certs.rs` creates and loads the local identity and persists pinned peer certificates. `[S]`
- `src/clipboard.rs` watches the Linux clipboard and applies updates from the phone. `[S]`
- `src/file_transfer.rs` sends and receives file payloads and handles acknowledgments. `[S]`
- `src/handoff.rs` opens URLs received from the phone through `xdg-open`. `[S]`
- `src/mdns.rs` browses for phones advertising `_continuity._tcp.local.`. `[S]`
- `src/pairing.rs` generates the QR session and computes and verifies pairing proofs. `[S]`
- `src/peer_pool.rs` manages active QUIC connections, reconnects and distributes incoming events. `[S]`
- `src/quic_client.rs` implements QUIC framing and bridges cast media to local Unix sockets. `[S]`
- `src/quick_actions.rs` maps action names and sends desktop media and volume commands through `busctl` and `wpctl`. `[S]`
- `src/remote_fs.rs` exposes phone storage through FUSE. `[S]`
- `src/webcam.rs` feeds camera data to FFmpeg and routes optional microphone audio through a FIFO and `pactl`. `[S]`

### 2.2. `continuity-cli`

The CLI turns terminal commands into JSON IPC requests, renders the pairing QR code and launches the viewer during a normal cast. Its main dependencies are Clap, Tokio, Serde, `serde_json` and `qrcode`. `[S]`

- `src/main.rs` defines commands, exchanges IPC messages and manages the viewer process. `[S]`

### 2.3. `continuity-viewer`

The viewer presents a cast in an X11 or Wayland window, plays audio and sends input to the daemon. It uses `winit`, `raw-window-handle` and OpenH264, and links against FFmpeg, Vulkan, VAAPI, Opus and PulseAudio libraries. The build uses `cc` and `glslc`. `[S]`

- `build.rs` compiles shaders and C sources and declares native libraries. `[S]`
- `src/main.rs` manages windows, cast IPC, media receive and input forwarding. `[S]`
- `src/lavc_dec.c` probes VAAPI support and decodes video through FFmpeg. `[S]`
- `src/audio_out.c` decodes Opus and writes audio through PulseAudio. `[S]`
- `src/vk_presenter.c` presents decoded frames through Vulkan. `[S]`
- `src/quad.vert` supplies vertex positions and texture coordinates for the video quad. `[S]`
- `src/quad.frag` samples the video texture for presentation. `[S]`

### 2.4. `continuity-quic-android`

This crate builds the Android shared library `libcontinuity_quic.so`. It uses JNI to call Kotlin and uses Quinn, Rustls and Tokio for the server. Other dependencies include `bytes`, `sha2`, `hex` and `rustls-pki-types`. `[S]`

- `src/lib.rs` runs the QUIC server, gates streams on peer authorization, dispatches streams and exports the JNI functions. `[S]`

## 3. Android app

### 3.1. Kotlin files

The paths below are relative to `android/app/src/main/kotlin/com/continuity/app/`. `[S]`

| File | Responsibility |
|---|---|
| `MainActivity.kt` | Hosts the Compose UI, handles permission requests and refreshes service state. `[S]` |
| `cast/AppCastManager.kt` | Manages virtual displays, app launches, media encoding and input injection. `[S]` |
| `handoff/ClipboardSyncManager.kt` | Watches the Android clipboard and applies remote clipboard updates. `[S]` |
| `handoff/FileHandoffManager.kt` | Prepares shared files, sends them through QUIC and handles incoming files. `[S]` |
| `handoff/ShareFileActivity.kt` | Accepts files from the Android share sheet for transfer to the PC. `[S]` |
| `handoff/ShareUrlActivity.kt` | Accepts shared URLs for handoff to the PC. `[S]` |
| `handoff/UrlHandoffHandler.kt` | Opens received URLs and forwards local URLs to the PC. `[S]` |
| `link/BootReceiver.kt` | Starts the foreground link service on boot. `[S]` |
| `link/CertStore.kt` | Manages the Android identity, certificate fingerprint and paired client pins. `[S]` |
| `link/DeviceLinkService.kt` | Runs the foreground device link, handles pairing and dispatches control messages. `[S]` |
| `link/NsdAdvertiser.kt` | Registers and unregisters the service with Android network service discovery. `[S]` |
| `link/PairingQr.kt` | Parses the QR pairing URI and its session fields. `[S]` |
| `link/QuicTransport.kt` | Loads the native library and bridges Kotlin calls and callbacks to JNI. `[S]` |
| `link/StreamAuth.kt` | Defines the preferred port and provides stream token and TLS socket helpers. `[S]` |
| `status/DeviceStatusProvider.kt` | Builds device info, capabilities, status and launchable app responses. `[S]` |
| `status/QuickActionHandler.kt` | Handles phone quick actions and sends PC action requests. `[S]` |
| `ui/ContinuityTheme.kt` | Defines the Compose theme. `[S]` |
| `ui/ContinuityUiState.kt` | Holds device, service, permission and pairing state for the UI. `[S]` |
| `ui/DashboardScreen.kt` | Displays connection details, pairing controls and feature status. `[S]` |
| `ui/PairingScannerScreen.kt` | Provides pairing controls and scans the terminal QR code with CameraX and ZXing. `[S]` |
| `ui/SetupScreen.kt` | Presents setup steps and permission actions. `[S]` |
| `vdm/RemoteFsHandler.kt` | Executes remote filesystem requests against Android storage. `[S]` |
| `vdm/ShizukuTaskManager.kt` | Requests Shizuku access and binds to the privileged user service. `[S]` |
| `vdm/TaskResizeUserService.kt` | Implements the AIDL service for task, audio, clipboard and filesystem operations. `[S]` |
| `vdm/VdmCompat.kt` | Wraps virtual device, display, input and audio APIs through reflection. `[S]` |
| `webcam/WebcamStreamer.kt` | Captures and encodes camera video, captures optional microphone audio and controls the lens and torch. `[S]` |

### 3.2. JNI entry points

Each export in `linux/continuity-quic-android/src/lib.rs` has the prefix `Java_com_continuity_app_link_QuicTransport_`. The table gives the suffixes declared by `QuicTransport`. `[S]`

| Entry point | Responsibility |
|---|---|
| `nativeStartServer` | Starts the server with certificate, private key, preferred port and callback. `[S]` |
| `nativeStopServer` | Stops the QUIC server. `[S]` |
| `nativeDisconnectPeers` | Closes current peer connections. `[S]` |
| `nativeSendVideoDirect` | Sends video from a direct buffer. `[S]` |
| `nativeSendVideoBytes` | Sends video from a byte array. `[S]` |
| `nativeSendAudioDirect` | Sends cast audio from a direct buffer. `[S]` |
| `nativeSetAudioHeader` | Sets the header for a display's audio stream. `[S]` |
| `nativeClearMediaSession` | Clears media state for a display. `[S]` |
| `nativeSendEvent` | Queues an event envelope for connected peers. `[S]` |
| `nativeSendFile` | Sends a file descriptor's contents and returns the peer acknowledgment. `[S]` |
| `nativeSendCameraData` | Queues webcam video bytes. `[S]` |
| `nativeSendMicData` | Queues webcam microphone bytes. `[S]` |

## 4. Wire protocol

### 4.1. QUIC stream tags

The direction column identifies which endpoint opens the stream and which way the main payload travels. The opening endpoint writes the tag as one byte. `[S]`

| Tag | Name | Direction | Purpose |
|---|---|---|---|
| `0x01` | `STREAM_CONTROL` | Linux opens, both send | Control requests and responses. `[S]` |
| `0x02` | `STREAM_VIDEO` | Linux opens, phone sends media | Cast video for a display, with receiver feedback in reverse. `[S]` |
| `0x03` | `STREAM_AUDIO` | Linux opens, phone sends media | Cast audio header and stream fallback. Audio datagrams also use `0x03`. `[S]` |
| `0x04` | `STREAM_INPUT` | Linux to phone | Reliable input fallback. Input datagrams carry the envelope directly. `[S]` |
| `0x05` | `STREAM_EVENT` | Phone to Linux | Unsolicited event envelopes. `[S]` |
| `0x06` | `STREAM_FILE` | Either opens and sends, receiver replies | File header, file bytes and acknowledgment. `[S]` |
| `0x07` | `STREAM_FS` | Linux opens, both send | Remote filesystem requests and responses. `[S]` |
| `0x08` | `STREAM_CAMERA` | Linux opens, phone sends media | Encoded webcam video. `[S]` |
| `0x09` | `STREAM_MIC` | Linux opens, phone sends media | Webcam microphone data. `[S]` |

### 4.2. Control framing and messages

Linux opens a bidirectional stream and writes `0x01` once. Each request and response consists of a four byte unsigned length in big endian order followed by exactly that many bytes of serialized `Envelope`. The response has no tag byte. `Envelope` carries a `uint64 request_id` and one payload. Android echoes the request ID and Linux serializes each request and response exchange on the control stream. The phone permits request frames up to 64 KiB during pairing and 20 MiB after authorization. Linux limits control responses to 16 MiB. `[S]`

| Feature | Message names | Container |
|---|---|---|
| Errors | `ErrorResponse` | `Envelope` `[S]` |
| Pairing | `PairRequest`, `PairResponse` | `Envelope` `[S]` |
| Status and capabilities | `CapabilitiesRequest`, `CapabilitiesResponse`, `DeviceStatusRequest`, `DeviceStatusResponse` | `Envelope` `[S]` |
| Quick actions | `QuickActionRequest`, `QuickActionResponse` | `Envelope` `[S]` |
| Apps | `AppListRequest`, `AppListResponse` | `Envelope` `[S]` |
| Cast | `StartAppRequest`, `StartAppResponse`, `StopAppRequest`, `StopAppResponse`, `ResizeAppRequest`, `ResizeAppResponse` | `Envelope` `[S]` |
| Input | `TouchEvent`, `KeyEvent`, `ScrollEvent`, `MouseMoveEvent`, `MouseButtonEvent`, `FocusDisplayEvent` | `Envelope` `[S]` |
| Notifications | `NotificationPosted`, `NotificationRemoved` | `Envelope` schema. The Linux event handler has no notification cases. `[S]` |
| Clipboard and handoff | `ClipboardUpdate`, `OpenUrlRequest` | `Envelope` `[S]` |
| File transfer | `FileTransferHeader`, `FileTransferAck` | `STREAM_FILE` `[S]` |
| Remote filesystem | `FsRequest`, `FsResponse` | `STREAM_FS` `[S]` |
| Webcam session | `StartWebcamRequest`, `StartWebcamResponse`, `StopWebcamRequest`, `StopWebcamResponse` | `Envelope` `[S]` |
| Webcam controls | `SwitchCameraLensRequest`, `SetTorchRequest`, `WebcamActionResponse` | `Envelope` `[S]` |

## 5. Daemon IPC

The daemon and CLI default to `$XDG_RUNTIME_DIR/continuityd.sock` and fall back to `/run/user/<uid>/continuityd.sock` when the environment variable is absent. Both accept `--socket`. The daemon sets socket mode `0600` and checks that the connecting process has the daemon's UID. A direct viewer invocation has a separate fallback of `/tmp/continuityd.sock`. The CLI passes its resolved socket to the viewer explicitly. `[S]`

The daemon reads one JSON request per line, skips blank lines and writes one JSON response per request followed by a newline. Each request has a `cmd` field. A response carries `ok` and either `data` or `error`. `[S]`

| `cmd` | Operation |
|---|---|
| `discover` | Lists phones found by mDNS. `[S]` |
| `pair_qr_start` | Creates a QR session and returns its URI and expiry. `[S]` |
| `pair_qr_wait` | Waits for a phone that scanned the QR code to complete pairing. `[S]` |
| `pair` | Pairs with a phone using its displayed PIN and certificate fingerprint. `[S]` |
| `capabilities` | Queries phone capabilities, including display and codec information. `[S]` |
| `status` | Queries current phone status, including battery state. `[S]` |
| `apps` | Lists launchable apps, with optional system apps. `[S]` |
| `start_app` | Starts a cast and returns display details and local media socket paths. `[S]` |
| `stop_app` | Stops a cast by display ID. `[S]` |
| `resize_app` | Changes a cast display's size and density. `[S]` |
| `touch` | Sends a touch event to a cast display. `[S]` |
| `key` | Sends a key press or release. `[S]` |
| `scroll` | Sends horizontal and vertical scroll input. `[S]` |
| `mouse_move` | Sends pointer motion. `[S]` |
| `mouse_button` | Sends a mouse button press or release. `[S]` |
| `focus_display` | Requests focus for a cast display. `[S]` |
| `open_url` | Asks the phone to open a URL. `[S]` |
| `send_clipboard` | Sends text to the phone clipboard. `[S]` |
| `send_file` | Transfers a local file to the phone. `[S]` |
| `quick_action` | Sends a named phone action and optional value. `[S]` |
| `start_webcam` | Starts camera streaming to a V4L2 device, optionally with microphone audio. `[S]` |
| `stop_webcam` | Stops the webcam session. `[S]` |
| `webcam_lens` | Switches the active camera lens. `[S]` |
| `webcam_torch` | Sets the camera torch state. `[S]` |

## 6. CLI commands

Most commands that target a paired phone accept `--device-id`, `--host` and `--port`. Pairing accepts `--host` and `--port`. `[S]`

| Command | Operation |
|---|---|
| `discover` | Lists discovered phones. `[S]` |
| `pair` | Shows a QR code. Use `--pin` with `--fp` for legacy pairing. `[S]` |
| `capabilities` | Prints paired phone capabilities. `[S]` |
| `status` | Prints paired phone status. `[S]` |
| `apps` | Lists launchable apps. `--include-system` includes system apps. `[S]` |
| `cast <package_name>` | Opens a cast window. `--headless` starts the cast without launching the viewer. `[S]` |
| `stop-cast <display_id>` | Stops a cast. `[S]` |
| `open-url <url>` | Opens an HTTP or HTTPS URL on Android. `[S]` |
| `clip <text>` | Sets the Android clipboard text. `[S]` |
| `send-file <path>` | Sends a file to Android's `Downloads/Continuity` directory. `[S]` |
| `find-phone` | Rings the phone. `--stop` stops the ring. `[S]` |
| `action <action>` | Sends a phone quick action. `--value` supplies an integer value. `[S]` |
| `webcam start` | Starts the camera, with optional `--mic` and a configurable `--video-dev`. `[S]` |
| `webcam stop` | Stops the webcam session. `[S]` |
| `webcam lens <lens>` | Switches between `back` and `front`. `[S]` |
| `webcam torch <state>` | Sets the torch to `on` or `off`. `[S]` |

I tested QR pairing and the `status`, `capabilities` and `apps` commands on my phone and my Linux system. `[V]`
