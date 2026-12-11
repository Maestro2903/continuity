# 07 · Linux desktop findings

I test on my Linux system, an ASUS ET2231I all in one PC running Linux Mint 22.3 (based on Ubuntu 24.04) with the Cinnamon desktop on X11, an Intel Haswell GPU (HD Graphics 4400), 4 cores and 3.7 GB of RAM `[V]`. It is an older, modest machine, which made it a good test: anything that works here works on most computers.

## 1. X11 as well as Wayland

The original viewer and clipboard only supported Wayland. Cinnamon runs on X11, so I made the viewer build winit with both backends and create its Vulkan surface from whatever window handle it gets: Wayland, Xlib or Xcb. The clipboard picks the Wayland path when `WAYLAND_DISPLAY` is set and an X11 path through the arboard crate when only `DISPLAY` is set, polling every 500 ms and comparing a digest so remote updates do not echo back `[S]`. On my Linux system the viewer reports `presenter=vulkan (Xlib, DMA-BUF)` `[V]`.

## 2. Video decoding on an older GPU

Two decoder problems showed up only on my real hardware `[V]`:

| Symptom | Cause | Fix |
|---|---|---|
| Empty window, HEVC errors | The probe asked FFmpeg, not the GPU, whether HEVC could be decoded in hardware; Haswell has no HEVC decoder | The probe now queries the VAAPI driver's profiles and entry points |
| Empty window with H.264 | The phone sends H.264 Baseline, which VAAPI only exposes as Constrained Baseline | Decode with the profile mismatch flag |
| VAAPI picks the wrong driver | Mesa tries the iHD driver, made for newer Intel chips | `LIBVA_DRIVER_NAME=i965`, set by the install script |

Mesa prints "Haswell Vulkan support is incomplete" but the viewer's Vulkan path works: frames decoded by VAAPI are imported as DMA buffers and drawn without a copy `[V]`.

## 3. Window shape

The viewer used to open a phone shaped window whatever the stream's size, so a 1280 by 800 Chrome stream sat small in the middle of a tall window. I changed it to open at the requested cast size (scaled to fit the screen) or phone shaped when no size is given, and when the stream's shape changes it resizes the window to the same aspect ratio, with a 2 % tolerance so the window and the phone never fight `[V]`.

## 4. Service and permissions

`continuityd` runs as a systemd user service tied to the graphical session, so it inherits `DISPLAY` and `XAUTHORITY` and can reach the clipboard `[V]`. ADB over USB needed the Android udev rules (`android-sdk-platform-tools-common`); without them adb reports "no permissions" `[V]`. mDNS works on the home network, which matters because both QR pairing and ADB discovery use it; networks with client isolation would block both `[E]`.

## 5. Calls through Bluetooth

PipeWire 1.0.5 with WirePlumber 0.4.17 and BlueZ 5.72 are installed, and the Bluetooth adapter advertises the hands free profile `[V]`. Pairing the phone with my Linux system over Bluetooth should therefore route call audio to its speakers and microphone without any project code; the project's part is the answer, decline and dial controls `[E]`.
