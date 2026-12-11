# 09 · Build, install and run

## 1. Build the Linux binaries

### 1.1. Ubuntu 24.04 on x86_64

Run the build from the repository root. `docker/linux-build-noble.Dockerfile` uses Ubuntu 24.04 on `linux/amd64`, Rust 1.91.0 and FFmpeg 6 libraries. It targets Ubuntu 24.04 and Linux Mint 22.x. The Cargo command selects the three Linux executables. `[S]`

The command below copies them out of the Cargo target volume into `dist/linux-x86_64/` for installation. `[E]`

```sh
docker build --platform linux/amd64 \
  -f docker/linux-build-noble.Dockerfile \
  -t continuity-linux-noble .

mkdir -p dist/linux-x86_64

docker run --rm --platform linux/amd64 \
  -v "$PWD":/src \
  -v continuity-cargo-noble:/root/.cargo/registry \
  -v continuity-target-noble:/target \
  -e CARGO_TARGET_DIR=/target \
  -w /src/linux continuity-linux-noble \
  sh -ec 'cargo build --release --locked -p continuityd -p continuity-cli -p continuity-viewer
    cp /target/release/continuityd /target/release/continuity-cli \
      /target/release/continuity-viewer /src/dist/linux-x86_64/'
```

### 1.2. Debian Bookworm

`docker/linux-build.Dockerfile` uses `rust:1.91-bookworm` and installs Clippy and rustfmt. The build below selects the Linux packages explicitly because the workspace also contains the Android library. With the repository mounted at `/src`, Cargo writes the executables to `linux/target/release/`. `[S]`

```sh
docker build -f docker/linux-build.Dockerfile \
  -t continuity-linux-build .

docker run --rm \
  -v "$PWD":/src \
  -v continuity-cargo:/usr/local/cargo/registry \
  -w /src/linux continuity-linux-build \
  cargo build --release --locked \
    -p continuityd -p continuity-cli -p continuity-viewer
```

Use a clean `linux/target/` or a separate `CARGO_TARGET_DIR` when switching build environments. The packaged viewer needs the FFmpeg library versions against which it was linked. `[E]`

## 2. Build the Android APK

`docker/android-build.Dockerfile` uses `linux/amd64`, Java 17, Android SDK 35, NDK `27.2.12479018`, Rust 1.91.0 and `cargo-ndk` 3.5.4. In `android/app/build.gradle.kts`, `preBuild` depends on `buildContinuityQuic`. That task runs `cargo ndk` for `arm64-v8a` and `x86_64` at API 34, builds the locked release version of `continuity-quic-android` and places the resulting libraries in `app/build/generated/jniLibs`. Gradle packages that directory as the app's JNI libraries. `[S]`

Keep the named volume `continuity-android-home` mounted at `/root/.android` across builds. It preserves the debug signing key at `/root/.android/debug.keystore`. A fresh container without the saved key generates a different signature, and `adb install -r` over an APK signed with the previous key fails with `INSTALL_FAILED_UPDATE_INCOMPATIBLE`. The Gradle cache is mounted separately. `[E]`

```sh
docker build --platform linux/amd64 \
  -f docker/android-build.Dockerfile \
  -t continuity-android-build .

docker volume create continuity-android-home

docker run --rm --platform linux/amd64 \
  -v "$PWD":/src \
  -v continuity-android-home:/root/.android \
  -v continuity-gradle:/root/.gradle \
  -v continuity-cargo-android:/usr/local/cargo/registry \
  -w /src/android continuity-android-build \
  ./gradlew assembleDebug
```

The APK is `android/app/build/outputs/apk/debug/app-debug.apk`. `[S]`

## 3. Install on Linux

### 3.1. Runtime packages

The two Linux Dockerfiles install build packages. Their common apt list contains `protobuf-compiler`, `pkg-config`, `clang`, `libfuse3-dev`, `libavcodec-dev`, `libavutil-dev`, `libswscale-dev`, `libva-dev`, `libvulkan-dev`, `glslc`, `libwayland-dev`, `libxkbcommon-dev`, `libopus-dev` and `libpulse-dev`. The Ubuntu image also explicitly installs `ca-certificates`, `curl`, `build-essential`, `libx11-dev`, `libx11-xcb-dev`, `libxcursor-dev`, `libxrandr-dev` and `libxi-dev`. The Debian image explicitly adds `fuse3`. `[S]`

For Ubuntu 24.04 or Mint 22.x, the following apt command maps the build libraries to runtime packages and includes `fuse3` for the phone mount and `vainfo` for the installer's VAAPI probe. I checked the viewer's and daemon's library dependencies with `objdump -p` and installed this list on my Linux system. `[V]`

```sh
sudo apt-get update
sudo apt-get install -y \
  fuse3 libfuse3-3 \
  libavcodec60 libavutil58 libswscale7 \
  libva2 libva-drm2 vainfo \
  libvulkan1 libwayland-client0 libxkbcommon0 \
  libx11-6 libx11-xcb1 libxcursor1 libxrandr2 libxi6 \
  libopus0 libpulse0 xdg-utils
```

The viewer also needs a Vulkan driver and a VAAPI driver appropriate to the GPU for hardware decode. The tested `i965` path uses the `i965-va-driver` package. `[E]`

```sh
sudo apt-get install -y i965-va-driver
```

The webcam path invokes `ffmpeg` and writes to a V4L2 loopback device. The optional microphone path invokes `pactl` and loads `module-pipe-source`. Linux quick actions invoke `busctl` for media controls and `wpctl` for volume. `[S]`

### 3.2. Install the user service

`linux/packaging/install-user.sh` copies `continuityd`, `continuity-cli` and `continuity-viewer` to `~/.local/bin/`. It installs `continuityd.service` under `~/.config/systemd/user/`, reloads systemd's user configuration and enables and starts the service with `systemctl --user enable --now`. The unit runs the daemon from `~/.local/bin`, joins `graphical-session.target` and restarts after failure. `[S]`

The installer probes `vainfo` with `LIBVA_DRIVER_NAME=iHD` first. If that fails and the `i965` probe succeeds, it writes `LIBVA_DRIVER_NAME=i965` to `~/.config/environment.d/50-continuity-vaapi.conf` and sets it in the current systemd user manager. A cast viewer launched from an existing terminal inherits the terminal environment, so set the variable on the cast command when that terminal needs `i965`. `[S]`

```sh
bash linux/packaging/install-user.sh dist/linux-x86_64
export PATH="$HOME/.local/bin:$PATH"
systemctl --user status continuityd.service
```

For binaries built with the Debian command, pass `linux/target/release` to the installer. `[S]`

## 4. Set up the phone

### 4.1. Install and provision over ADB

On Xiaomi, enable **USB debugging**, **USB debugging (Security settings)** and **Install via USB** in Developer options. Approve the ADB connection on the phone. The security setting permits the runtime permission grants used by the provisioning script. **Install via USB** allows the APK install from ADB. The provisioning steps were tested on a Xiaomi 12 Pro running Android 15. `[V]`

```sh
adb devices
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
bash scripts/provision_adb.sh
```

With multiple phones connected, replace `SERIAL` with the device serial shown by `adb devices`. The script accepts an optional package name as its first argument and an optional serial as its second argument. `[S]`

```sh
adb -s SERIAL install -r android/app/build/outputs/apk/debug/app-debug.apk
bash scripts/provision_adb.sh com.continuity.app SERIAL
```

The script checks ADB connectivity and prints the phone model, Android version and SDK level. It then performs these steps. `[S]`

1. Enable role qualification bypass and grant `android.app.role.COMPANION_DEVICE_APP_STREAMING` to the app for Android user `0`. The role grants virtual device and trusted display capabilities. The bypass must remain enabled because the role controller reevaluates holders after package changes. The script identifies Android 14 and 15 as supported for this bypass and records its removal in Android 16. `[S]`
2. Remove any existing association for `02:00:00:00:00:01` and recreate it with the app streaming profile. Android 15 requires the profile when creating the virtual device. `[S]`
3. Attempt grants for `android.permission.RECORD_AUDIO` and `moe.shizuku.manager.permission.API_V23`. The script continues if either grant fails. `[S]`
4. On MIUI or HyperOS, allow app operation `10020` for display on the lock screen and `10021` for popups while running in the background. The comments identify these settings as necessary to prevent silent cast launch failures when the phone is locked or the app is in the background. `[S]`

The script prints the role holders and attempts to display the companion association profile. `[S]`

### 4.2. Start Shizuku

Install Shizuku on the phone and open it. For a Shizuku release that ships the `libshizuku.so` starter, run the following command with one ADB device connected. It uses the installed APK path to locate the starter. The launcher comes from the Shizuku release notes. This report uses the command for that launcher variant. `[E]` https://github.com/RikkaApps/Shizuku/releases/

```sh
adb shell 'apk=$(pm path moe.shizuku.privileged.api | sed -n "1s/^package://p"); test -n "$apk" && "${apk%/*}"/lib/*/libshizuku.so'
```

Open ProjectContinuity and tap **Authorize Shizuku** if access is still pending. The app uses the Shizuku service for operations including task handling, audio capture and phone storage access. `[S]`

## 5. Pair and cast

### 5.1. Pair with a QR code

Open ProjectContinuity on the phone. Run the CLI, tap **Pair a computer** and scan the terminal QR code. The daemon keeps the QR session for five minutes. It discovers phones through mDNS by default. You can supply the phone's address and port using `--host` and `--port`. QR pairing completed on the test hardware. `[V]`

```sh
continuity-cli pair
```

### 5.2. Pair with a PIN and fingerprint

Open **Pair a computer** to generate the legacy PIN. Read the PIN and copy the TLS certificate fingerprint from the phone dashboard. The CLI requires `--pin` and `--fp` together. The fingerprint must contain at least the first 16 hexadecimal characters. `[S]`

```sh
printf 'Phone PIN: '
read -r pin
printf 'Phone TLS fingerprint: '
read -r fp
continuity-cli pair --pin "$pin" --fp "$fp"
```

### 5.3. Query the phone and open the first cast

Run the following commands from the Linux desktop session. The status, capability and app queries worked on the test hardware. Chrome at 1280 by 800 and Messages cast to separate X11 windows on Linux Mint 22.3 with VAAPI H.264 decode. `[V]`

```sh
continuity-cli status
continuity-cli capabilities
continuity-cli apps
LIBVA_DRIVER_NAME=i965 continuity-cli cast com.android.chrome --width 1280 --height 800
```

The normal `cast` command queries phone capabilities and launches `continuity-viewer` from the directory containing the CLI. `[S]`

I built every binary in this chapter with these Docker images on my Mac, installed it on my Linux system with the install script, and set up my phone with the provisioning script. Chapter 10 has the results. `[V]`
