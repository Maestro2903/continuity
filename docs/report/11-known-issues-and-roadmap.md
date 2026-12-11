# 11 · Known issues and roadmap

## 1. Known issues

| Issue | Cause | Plan |
|---|---|---|
| No sound in cast windows | Android denied recording to the shell side capture ("recording not allowed") | Grant `RECORD_AUDIO` through the Security settings path, or capture with the app's own playback capture |
| Setup lost after a phone restart | Shizuku stops at reboot, and the role bypass may reset | Shell helper started by the daemon over wireless debugging; check bypass persistence |
| Android 16 and 17 | The app streaming role can no longer be granted over ADB | Create displays from the shell helper, as scrcpy does |
| Portrait only apps show sideways | An app locked to portrait is rotated inside a wide virtual display | Open such apps in a phone shaped window, or stop the display rotating with its content |
| Empty windows after many casts | Starting and closing several casts in a row left new casts without frames until the service restarted | Find the stale state on the phone or in the daemon and reset it per session |
| Protected apps show black | Apps that set `FLAG_SECURE` (banking, DRM video) | None; Googlebook has the same limit |
| Debug APK is 71 MB | Native library unstripped, two ABIs | Release build with stripping |
| Repository is private | The original project has no license | I will ask the original author to add one |

## 2. Roadmap

I ordered it by what makes the biggest difference to daily use.

1. Sound in cast windows, and resize and input testing in the project's own viewer.
2. A shell helper process started by the daemon over wireless debugging, replacing Shizuku and the role. It brings Android 16 and 17 support, background clipboard, and survival after a phone restart.
3. Notification mirroring with actions and inline reply, plus Do Not Disturb sync.
4. Quick Share by embedding rquickshare, and phone files in the file manager.
5. A phone app drawer in the Cinnamon and GNOME panels, and Continue On by moving the phone's current app onto a cast display.
6. Instant hotspot over a Bluetooth Low Energy control channel and NetworkManager, and saved WiFi sharing.
7. Calls: answer, decline and dial from Linux, with audio over Bluetooth hands free.
8. Phone unlock for the Linux login through a PAM module and a biometric prompt on the phone.
9. Packages for Ubuntu, Fedora and Arch, and the phone app on GitHub releases and open source app stores.

## 3. Open questions

Does the role bypass survive a phone restart on HyperOS? Does `enableLimitedVdmRole` ship enabled on Android 17 Pixels? Can the shell helper restart itself after a reboot without a computer, for example by granting the app `WRITE_SECURE_SETTINGS` once so it can switch wireless debugging back on? Each has a single test on the phone that settles it.
