<div align="center">

# ProjectContinuity for Linux

Your Android phone's apps, running in real Linux windows.

![Android 14 and newer](https://img.shields.io/badge/Android-14%2B-3DDC84?logo=android&logoColor=white)
![Linux on X11 or Wayland](https://img.shields.io/badge/Linux-X11%20%7C%20Wayland-FCC624?logo=linux&logoColor=black)
![Rust](https://img.shields.io/badge/Rust-1.91-000000?logo=rust)
![Kotlin](https://img.shields.io/badge/Kotlin-2.1-7F52FF?logo=kotlin&logoColor=white)
![Status alpha](https://img.shields.io/badge/status-alpha-orange)

<img src="docs/images/linux-desktop.jpg" alt="Chrome and Google Messages from an Android phone, each in its own window on a Linux Mint desktop" width="860">

<sub>Chrome and Google Messages from my phone, each in its own window on my Linux system. The phone is locked the whole time.</sub>

</div>

## Why I built this

Google made Googlebooks work beautifully with Android phones: phone apps open in laptop windows, notifications follow you, files are one click away. But it only works on laptops Google certified, and it checks the hardware to make sure. I wanted the same thing on my Linux machine, so I built it.

There is no root, no Google account link and no cloud. The phone and the computer talk directly over your WiFi, after you pair them once with a QR code.

## What it does

| Feature | Status |
|---|---|
| Open any phone app in its own Linux window, several at once | Working |
| Windows take the app's shape: wide for Chrome, tall for Messages | Working |
| Works while the phone is locked, and the phone stays free to use | Working |
| QR pairing with pinned certificates | Working |
| Hardware video decoding (VAAPI) drawn with Vulkan, on X11 and Wayland | Working |
| Phone status: battery, WiFi strength, installed apps | Working |
| Clipboard both ways, sending files, phone storage as `~/Phone`, phone as webcam | Built, being retested |
| Sound from cast apps | In progress |
| Notifications, calls, instant hotspot, unlock with your phone | Planned |

## How it works

```mermaid
flowchart LR
  subgraph Phone["Android phone"]
    A["Phone app"] --> VD["Virtual display<br/>one per app"]
    VD --> E["Hardware encoder<br/>H.264, Opus audio"]
    E --> Q["QUIC server<br/>admission gate"]
  end
  subgraph PC["Linux computer"]
    D["continuityd<br/>user service"] --> V["Viewer window<br/>VAAPI and Vulkan"]
    D --> S["Desktop<br/>clipboard, files"]
  end
  Q <== "QUIC over WiFi, pinned TLS" ==> D
```

Each app you open gets its own hidden display on the phone. The phone encodes that display with its hardware encoder and streams it over an encrypted QUIC connection. On Linux the viewer decodes it on the GPU and shows it in a normal window. Your clicks, scrolling and typing go back as input on that display, so the phone's own screen is never touched.

## Get started

### What you need

| | |
|---|---|
| Phone | Android 14 or newer. Tested on a Xiaomi 12 Pro with Android 15 |
| Linux | X11 or Wayland, a GPU with VAAPI and Vulkan (Intel Haswell or newer). Tested on Linux Mint 22.3 |
| Network | Phone and computer on the same WiFi. Hotel and office networks that isolate devices will not work |
| Build machine | Docker. Everything builds in containers, no Rust, Java or Android SDK needed |

### 1. Build

```sh
# Linux side: x86_64, matches Ubuntu 24.04 and Linux Mint 22
docker build --platform linux/amd64 -f docker/linux-build-noble.Dockerfile -t continuity-linux-noble .
docker run --rm --platform linux/amd64 -v "$PWD":/src -v continuity-target-noble:/target \
  -e CARGO_TARGET_DIR=/target -w /src/linux continuity-linux-noble \
  cargo build --release --locked -p continuityd -p continuity-cli -p continuity-viewer

# Phone app
docker build --platform linux/amd64 -f docker/android-build.Dockerfile -t continuity-android-build .
docker run --rm --platform linux/amd64 -v "$PWD":/src -v continuity-gradle:/root/.gradle \
  -v continuity-android-home:/root/.android -w /src/android continuity-android-build ./gradlew assembleDebug
```

Keep the `continuity-android-home` volume. It holds the signing key, and a new key on every build stops Android from updating the app.

### 2. Install on Linux

```sh
linux/packaging/install-user.sh path/to/the/binaries
```

This copies the three programs to `~/.local/bin`, starts `continuityd` as a systemd user service, and picks the right VAAPI driver for older Intel GPUs. No root needed.

### 3. Set up the phone, once

Turn on Developer options and USB debugging. On Xiaomi phones also turn on "USB debugging (Security settings)" and "Install via USB". Then, over USB or wireless debugging:

```sh
adb install android/app/build/outputs/apk/debug/app-debug.apk
scripts/provision_adb.sh
```

Install [Shizuku](https://github.com/RikkaApps/Shizuku/releases) and start it from the computer (for now, again after every phone restart):

```sh
adb shell "$(adb shell pm path moe.shizuku.privileged.api | sed 's/package://; s#/base.apk##')/lib/arm64/libshizuku.so"
adb shell pm grant com.continuity.app moe.shizuku.manager.permission.API_V23
```

### 4. Pair

```sh
continuity-cli pair
```

A QR code appears in the terminal. On the phone, open the app, tap "Pair a computer" and scan it.

### 5. Open a phone app on Linux

```sh
continuity-cli apps                                          # list package names
continuity-cli cast com.android.chrome --width 1280 --height 800
continuity-cli cast com.google.android.apps.messaging
```

Drag a window's edge and the app lays itself out again for the new size. Close the window and the app leaves the virtual display.

## Project layout

| Path | What lives there |
|---|---|
| `android/` | The phone app in Kotlin and Jetpack Compose |
| `linux/continuityd/` | The Linux service: discovery, pairing, the QUIC link, clipboard, files |
| `linux/continuity-cli/` | The command line tool |
| `linux/continuity-viewer/` | The cast window: VAAPI decoding, Vulkan drawing, input |
| `linux/continuity-quic-android/` | The phone's QUIC server in Rust, built into the app |
| `proto/` | Protobuf messages both sides share |
| `docker/` | Build images |
| `scripts/provision_adb.sh` | One time phone setup |
| `linux/packaging/` | Install script and systemd unit |
| `docs/` | Developer report and protocol notes |

## Security

Pairing happens by QR code, and the QR code is the only place the secret ever goes. It carries the computer's certificate fingerprint and a random 256 bit secret. Both devices then prove they saw the same code with HMAC SHA256 over both TLS certificates, so a device listening on the network cannot pair and cannot sit in the middle. After that each side accepts only the certificate it pinned, and on the phone a single gate in the native layer refuses every stream, datagram and event from anything else. The full protocol is in [docs/PAIRING.md](docs/PAIRING.md).

## Docs

The [developer report](docs/report/ProjectContinuity-Developer-Report.pdf) (28 pages) covers how Googlebook continuity works and why Linux cannot join it, the architecture, the security model, what I found on Android 14 to 17 and Xiaomi HyperOS, the Linux side on an older Intel GPU, a code reference, setup steps, the full test log and the roadmap.

## Roadmap

- [x] QR pairing and a hardened link
- [x] Phone apps in Linux windows, several at once
- [x] X11 support, hardware decoding on older GPUs, windows that keep the app's shape
- [ ] Sound in cast windows
- [ ] A built in helper that replaces Shizuku, survives phone restarts and brings Android 16 and 17
- [ ] Notifications with replies, Do Not Disturb sync
- [ ] Quick Share and phone files in the file manager
- [ ] Phone app drawer in the panel, continue the app you had open on the phone
- [ ] Instant hotspot and WiFi sharing
- [ ] Calls with Bluetooth audio
- [ ] Unlock your Linux login with your phone

## Known limits

Cast windows have no sound yet. Apps locked to portrait show sideways in a wide window. Starting and closing many casts in a row can leave new windows empty until the service restarts. A phone restart undoes the Shizuku step. Banking and DRM video apps show black, the same as on a Googlebook.
