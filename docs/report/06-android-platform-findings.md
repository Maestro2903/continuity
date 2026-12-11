# 06 · Android platform findings

Casting an app to another screen needs permissions that ordinary apps never get. This chapter records what I found about which Android versions allow which route, what Android's shell user can do, and the extra steps Xiaomi's HyperOS needs.

## 1. The companion app streaming role

Android grants `CREATE_VIRTUAL_DEVICE` and `ADD_TRUSTED_DISPLAY` to the holder of the role `COMPANION_DEVICE_APP_STREAMING`. The role is marked system only, but some roles may be granted over ADB when "role qualification bypass" is switched on. I read the role definitions in AOSP for each release to see where that shortcut exists https://android.googlesource.com/platform/packages/modules/Permission/+/refs/heads/android17-release/PermissionController/res/xml/roles.xml `[S]`:

| Role | Android 14 | Android 15 | Android 16 | Android 17 |
|---|---|---|---|---|
| App streaming, bypass over ADB | Yes | Yes | No | No |
| Limited virtual device role (no trusted displays) | No | No | Partial | Partial |
| Computer role (notifications, media) | Yes | Yes | Yes | Yes |

The limited virtual device role appears in Android 16 and 17 behind the feature flag `enableLimitedVdmRole`; whether a given phone ships with that flag on has to be checked on the device with `aflags` `[Q]`.

## 2. What the shell user can do

On every version, Android's shell user (the account ADB commands run as, and the account Shizuku runs as) holds the permissions the remaining features need. In the Android 17 Shell package manifest https://android.googlesource.com/platform/frameworks/base/+/refs/heads/android17-release/packages/Shell/AndroidManifest.xml these are all present `[S]`:

| Permission | Feature it unlocks |
|---|---|
| `ADD_TRUSTED_DISPLAY`, `CREATE_VIRTUAL_DEVICE` | App casting on Android 16 and 17 |
| `INJECT_EVENTS` | Clicks and typing in cast windows |
| `CAPTURE_AUDIO_OUTPUT` | Per app sound |
| `READ_CLIPBOARD_IN_BACKGROUND` | Clipboard from phone to Linux |
| `TETHER_PRIVILEGED` | Instant hotspot |
| `READ_WIFI_CREDENTIAL` | Sharing saved WiFi networks |
| `MANAGE_ACTIVITY_TASKS` | Moving a running app onto a cast display |

scrcpy already uses the shell route to create virtual displays: on my test phone, `scrcpy --new-display` opened Google Messages and Chrome in two separate Linux windows before any project code ran `[V]`.

## 3. Lessons from Android 15 on a real phone

The setup that worked on Android 14 in the original project needed three changes before it worked on my Android 15 phone `[V]`:

1. The role bypass must stay on. Android checks role holders again whenever packages change; with the bypass off, it revoked the role from the app as soon as Shizuku was installed.
2. The companion device association must be created with the app streaming profile (`cmd companiondevice associate 0 <package> <mac> android.app.role.COMPANION_DEVICE_APP_STREAMING`). Without a profile, Android 15 refuses to create the virtual device with "Unsupported CDM Association device profile null".
3. Uninstalling the app removes both the role and the association, so they must be granted again after a reinstall.

## 4. Xiaomi HyperOS

HyperOS adds its own gates on top of Android `[V]`:

| Setting or app op | Without it |
|---|---|
| USB debugging (Security settings) | Input injection fails with an `INJECT_EVENTS` error; `pm grant` and `install -g` fail |
| Install via USB | Every ADB install needs a tap on the phone; a locked or dark screen cancels it |
| App op 10020, show on lock screen | Launches onto the cast display are aborted with "KeyguardLocked" while the phone is locked |
| App op 10021, background windows | Launches are aborted with "Abort background activity starts" when the app is not in front |

The last two failed silently: the launch API reported success, the virtual display stayed empty, and the encoder never received a frame (the phone logged "released unpopulated slots"). I added both app ops to `scripts/provision_adb.sh` for Xiaomi phones.

## 5. Encoder notes

The phone app configures H.264 in Baseline profile. FFmpeg's VAAPI decoder refuses plain Baseline unless told to accept a profile mismatch, because VAAPI only exposes Constrained Baseline. Android encoders do not use the Baseline only tools, so I made the viewer set `AV_HWACCEL_FLAG_ALLOW_PROFILE_MISMATCH` `[V]`. The Qualcomm encoder on the test phone also offers HEVC and AV1, which the viewer picks only when the Linux GPU can decode them.
