# Scratch Implementation Findings (`VirtualDeviceManager` + `MediaCodec` on Android 14)

Verified on target device: **`I2202` (`10.0.0.10:40131`), Android 14 (API 34), non-rooted (`uid=2000`)**.  
Reference prototype: [`scratch/mirror/`](../scratch/mirror/).

---

## 1. Companion Role & `CREATE_VIRTUAL_DEVICE` Gating

- **Manifest requirement:** Using `CompanionDeviceManager` without declaring:
  ```xml
  <uses-feature android:name="android.software.companion_device_setup" android:required="true" />
  ```
  throws `IllegalStateException` on `getMyAssociations()` / `associate()`.
- **Direct association blocked for 3rd-party apps:** Calling `CompanionDeviceManager.associate()` with `AssociationRequest.DEVICE_PROFILE_APP_STREAMING` throws:
  ```text
  SecurityException: Application must hold android.permission.REQUEST_COMPANION_PROFILE_APP_STREAMING
  ```
- **Working non-rooted ADB provisioning (one-time per install):**
  ```bash
  adb shell cmd role set-bypassing-role-qualification true
  adb shell cmd role add-role-holder android.app.role.COMPANION_DEVICE_APP_STREAMING <package>
  adb shell cmd companiondevice associate 0 <package> <mac_address>
  ```
  This grants `android.permission.CREATE_VIRTUAL_DEVICE` and `android.permission.ADD_TRUSTED_DISPLAY` (`GRANTED_BY_ROLE`) without root.
- **Fallback if zero-ADB setup is ever needed:** `MediaProjection` + `DisplayManager.createVirtualDisplay` (full-screen mirror only, not isolated per-app virtual displays).

---

## 2. `VirtualDeviceManager` & Off-Screen `VirtualDisplay`

- **Hidden / `@SystemApi` surface:** `VirtualDeviceManager.createVirtualDevice(int, VirtualDeviceParams)`, `VirtualDevice.createVirtualDisplay(...)`, and `VirtualDevice.launchPendingIntent(...)` are not in the public `android.jar` SDK stubs and must be accessed via `@SystemApi` stubs (`compileOnly`) or reflection.
- **Display flags:** `VirtualDisplayConfig` requires `VIRTUAL_DISPLAY_FLAG_PUBLIC | VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY | VIRTUAL_DISPLAY_FLAG_TRUSTED` (`1 << 10`).
- **Launching activities onto the virtual display:**
  - `startActivity(..., ActivityOptions.setLaunchDisplayId(displayId))` throws `SecurityException: Permission Denial ... with launchDisplayId`.
  - **Working method:** `VirtualDevice.launchPendingIntent(displayId, PendingIntent, Executor, IntConsumer)` with `Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_MULTIPLE_TASK`.
  - Verified `status=0` (`LAUNCH_SUCCESS`) for both local activities (`TestContentActivity`) and **3rd-party apps** (`com.vivo.calculator`), running resumed in `mode=freeform` on the off-screen `VirtualDisplay` while `MainActivity` stays on `Display #0`.

---

## 3. Input Injection (`VirtualTouchscreen`)

- `android.hardware.input.VirtualTouchscreenConfig` (`$Builder(width, height)` + `setAssociatedDisplayId(displayId)` + `setInputDeviceName(...)`) and `VirtualTouchEvent` (`$Builder`) are `@SystemApi`.
- `virtualDevice.createVirtualTouchscreen(config)` and `sendTouchEvent(event)` (`ACTION_DOWN=0`, `ACTION_UP=1`, `TOOL_TYPE_FINGER=1`) succeeded with zero errors against `com.vivo.calculator` on `Display #10`.

---

## 4. `MediaCodec` H.264 Streaming Behavior

- **Zero-copy capture:** `MediaCodec.createEncoderByType("video/avc")` with `COLOR_FormatSurface` attached directly to `VirtualDisplayConfig.Builder.setSurface(inputSurface)`.
- **Measured throughput:** `313,439` bytes in `125` chunks over `2s` (~62.5 fps at `720x1280`), decoded cleanly by `ffmpeg` (`30` frames in `0.67s`).
- **Reconnection requirement:** `MediaCodec` only emits SPS/PPS (`BUFFER_FLAG_CODEC_CONFIG`) once at encoder start. The server **must cache `csd-0`/`csd-1`** and re-send it to any new/reconnecting client, followed by `encoder.setParameters(PARAMETER_KEY_REQUEST_SYNC_FRAME)` for an immediate IDR frame.
- **Decoder probing:** `ffplay`/`ffmpeg` needs `-probesize 32 -analyzeduration 0` to start rendering immediately without buffering 5 MB.

---

## 5. Non-Rooted Android 14 Boundaries

- `CAPTURE_AUDIO_OUTPUT` is `signature|privileged` → use `AudioPlaybackCapture` where supported.
- `FLAG_SECURE` windows (DRM/banking) render black on non-privileged `VirtualDisplay`.
- `TETHER_PRIVILEGED` (Instant Hotspot) is unavailable to non-system apps.
