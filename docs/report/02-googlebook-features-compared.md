# 02 · Googlebook features compared

Googlebook OS shipped on 4 October 2026 on laptops from Acer, ASUS, Dell, HP and Lenovo. Its phone features need an Android 17 phone signed in to the same Google account, Bluetooth and WiFi on, and both devices on the same WiFi network or the phone's hotspot https://support.google.com/googlebook/answer/16945063 https://support.google.com/googlebook/answer/18735325 `[S]`. The table compares each feature with where my project stands on 11 December 2026.

## 1. Feature matrix

"Partial" means the code exists but has not been retested on the test hardware, or works with a known gap.

| Feature | Googlebook | This project today | Planned here |
|---|---|---|---|
| Phone apps in laptop windows | Yes | Yes | Yes |
| Several cast apps at once | Yes | Yes | Yes |
| Works while the phone is locked | Yes | Yes | Yes |
| Sound from cast apps | Yes | No | Yes |
| QR pairing | Yes | Yes | Yes |
| Notifications with actions | Yes | No | Yes |
| Do Not Disturb sync | Yes | No | Yes |
| Phone files in the file manager | Yes | Partial | Yes |
| Clipboard both ways | No | Partial | Yes |
| Quick Share | Yes | No | Yes |
| Instant hotspot | Yes | No | Yes |
| Share saved WiFi networks | Yes | No | Partial |
| Continue a phone task on the laptop | Yes | Partial | Partial |
| Phone as webcam | No | Partial | Yes |
| Calls on the laptop | No | No | Yes |
| Unlock the laptop with the phone | No | No | Yes |

Googlebook's clipboard, webcam, calls and phone unlock entries are "No" because Google's help pages list none of them; dormant phone unlock code was found in Android betas but is not a shipped feature.

## 2. How each Googlebook feature maps here

Cast My Apps https://support.google.com/googlebook/answer/16945281 becomes per app virtual displays on the phone, streamed to the Linux viewer. Continue On https://developer.android.com/develop/adaptive-apps/guides/googlebook/cross-device-continuity, which hands an activity's state to the laptop through a private system channel, cannot be received by a third party app; the closest equivalent is moving the live task onto a cast display, so the same app continues on Linux exactly where it was. Notification sync uses Android's notification listener on the phone and the freedesktop notification service on Linux. Instant hotspot https://support.google.com/googlebook/answer/16944110 needs a privileged call that Android's shell user can make, so it waits for the shell helper described in chapter 11. Calls use Bluetooth: the Linux computer already advertises the hands free profile, so call audio can go to its speakers and microphone the way it does in a car `[V]`.

## 3. Where this project goes further

The Linux viewer can open any app, not only the one in front on the phone. Pairing works without a Google account. Everything runs on the local network, with no Google server in the loop, which also means it works on a Linux machine that Google would never certify.

