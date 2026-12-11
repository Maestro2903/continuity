# 04 · Architecture

The system has two halves joined by one encrypted QUIC connection over WiFi. The phone does the privileged and heavy work: it runs the apps, draws them on virtual displays and encodes them. The Linux side discovers the phone, keeps the connection alive, decodes video and puts everything onto the desktop.

## 1. Components

The parts and the links between them:

```mermaid
flowchart LR
  subgraph Phone["Android phone"]
    App["ProjectContinuity app<br/>pairing, status, clipboard, files"]
    VDM["Virtual displays<br/>one per cast app"]
    Enc["Hardware encoder<br/>H.264 or HEVC, Opus audio"]
    Shz["Shizuku helper<br/>runs as shell user"]
    Quic["Native QUIC server<br/>Rust, admission gate"]
    App --> VDM --> Enc --> Quic
    App --> Shz
  end
  subgraph Linux["Linux computer"]
    D["continuityd<br/>systemd user service"]
    CLI["continuity-cli"]
    V["continuity-viewer<br/>VAAPI decode, Vulkan window"]
    Desk["Desktop<br/>clipboard, files, notifications"]
    CLI --> D
    V --> D
    D --> Desk
  end
  Quic <== "QUIC over WiFi, pinned TLS" ==> D
```

## 2. The phone side

The Kotlin app holds the user interface, pairing, device status, clipboard sync, file transfer and the cast manager. The QUIC server is a Rust library (`continuity-quic-android`) loaded through JNI; it owns the network, checks every incoming connection against the pinned certificates and calls back into Kotlin for each request `[S]`.

For casting, the app creates a virtual device through Android's VirtualDeviceManager, then one trusted virtual display per app. A hardware MediaCodec encoder takes the display's frames through an input surface, so frames never pass through app memory. The app launches the chosen activity onto that display with `launchPendingIntent`, and keyboard, mouse and touch input from Linux arrive as events on virtual input devices bound to the same display `[S]`. Some window management and audio capture go through Shizuku, which runs as Android's shell user `[S]`.

## 3. The Linux side

`continuityd` is a long running user service. It browses mDNS for `_continuity._tcp`, keeps one QUIC connection per paired phone, serves a JSON line protocol on a Unix socket in `$XDG_RUNTIME_DIR`, and connects phone events to the desktop: clipboard, URL handoff, file reception into `~/Downloads/Continuity`, the `~/Phone` FUSE mount and the webcam bridge `[S]`. `continuity-cli` is a thin client of that socket. `continuity-viewer` is one process per cast window; it asks the daemon to start a cast, receives the video and audio through local Unix sockets bridged from QUIC streams, decodes with FFmpeg and VAAPI, and draws the decoded DMA buffers with Vulkan `[S]`.

## 4. What happens when you open an app

When you run `continuity-cli cast com.android.chrome`, the cast goes from command to picture like this:

```mermaid
sequenceDiagram
  participant V as Viewer
  participant D as continuityd
  participant P as Phone app
  V->>D: start_app (size, dpi, codec)
  D->>P: StartAppRequest over QUIC
  P->>P: new virtual display, encoder, launch app
  P-->>D: display id, then H.264 and Opus streams
  D-->>V: frames over local Unix sockets
  V->>V: VAAPI decode, Vulkan window
  V->>D: clicks, keys, resize
  D->>P: input on that display
```

Resizing the window sends `resize_app`; the phone resizes the virtual display and the app lays itself out again for the new size, the way a Googlebook window behaves `[S]`. Closing the window stops the session and removes the display.

## 5. Streams on the QUIC connection

Every stream starts with a one byte tag: control (request and response), video, audio, input, events, files, filesystem, camera and microphone. Chapter 08 lists the tags and messages. Input also travels as QUIC datagrams for low latency, with a reliable stream as fallback `[S]`.
