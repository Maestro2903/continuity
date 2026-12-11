# 10 · Test log

I ran all tests on 11 December 2026 with my Xiaomi 12 Pro (`zeus`, Android 15, HyperOS 3.0.3, build `AQ3A.250226.002`) and my Linux system described in chapter 07. I built everything on my Mac in Docker and copied it to the Linux system over SSH. Entries are newest first.

## 1. Results

| Time (IST, approximate) | Test | Result |
|---|---|---|
| 23:45 | Chrome (1280 by 800) and Google Messages cast at the same time | Pass: two windows, correct shapes, phone locked |
| 23:40 | Chrome cast after granting HyperOS app ops 10020 and 10021 | Pass |
| 23:38 | Calculator cast while the phone was locked | Fail: launch aborted by HyperOS ("KeyguardLocked") |
| 23:36 | Viewer window sized to the stream | Pass for shape; picture missing (see 23:38) |
| 23:34 | Chrome cast with Baseline accepted as Constrained Baseline | Pass: first picture from the project's own pipeline |
| 23:32 | Chrome cast with H.264 after the VAAPI probe fix | Fail: hardware decoder refused Baseline |
| 23:30 | Chrome cast, first attempt with the project's viewer | Fail: HEVC chosen, not decodable on Haswell |
| 23:29 | Cast after role grant | Fail: association had no device profile |
| 23:28 | Cast after Shizuku started | Fail: role revoked when Shizuku was installed |
| 23:27 | Status, capabilities and app list over the paired link | Pass: 75 apps listed |
| 23:26 | QR pairing with session id | Pass |
| 23:13 | QR pairing, second attempt | Fail: phone held the first code's secret; Linux gave up |
| 23:12 | QR pairing, first attempt | Fail: discovery list was cleared on every retry |
| 23:06 | Install the APK over ADB | Pass after "Install via USB" prompt accepted |
| 23:01 | scrcpy `--new-display` with Messages and Chrome | Pass for video; input blocked until Security settings switch |

## 2. Bugs found and fixed during testing

Every failure above led to a fix that is now on the `main` branch:

1. The QR pairing loop kept only phones still in the discovery list, uses the QUIC port from mDNS, and logs every attempt.
2. QR codes carry a session id; a phone holding another code answers "retry".
3. Debug builds are signed with a key kept in a Docker volume, so updates install over the previous build.
4. `provision_adb.sh` keeps the role bypass on, creates the association with the app streaming profile and grants the HyperOS app ops.
5. The viewer asks the VAAPI driver which codecs it decodes and accepts H.264 Baseline.
6. The viewer window follows the stream's aspect ratio.

## 3. Not yet tested on this hardware

Clipboard sync, file transfer in both directions, the `~/Phone` mount, the webcam bridge, keyboard and mouse input in the project's own viewer (input was confirmed through scrcpy), window resizing that resizes the phone display, and behaviour after a phone restart.
