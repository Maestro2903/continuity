# 03 · Why Linux cannot join Google's system

My first question was whether a Linux computer could pretend to be a Googlebook and use the phone's own cross device services directly. The answer is no, for three independent reasons. Quick Share is the only part that opens up.

## 1. The phone's side is a closed Google app

On the phone, the features live in Google Play services and in an app Google calls Cross device services, package `com.google.ambient.streaming`. A teardown of that app found a service named `CastMirroringAppStreamingService`, which is where app casting starts https://jetstream.blog/en/android-cross-device-services-cast-mirroring-app-streaming-service-app-teardown/ `[S]`. Neither the app nor its wire protocol is documented. Google's troubleshooting page says the devices talk directly over the local WiFi, that networks with client isolation break the link, and that DNS filters can block "Google cross device discovery and attestation endpoints" https://support.google.com/googlebook/answer/18735325 `[S]`.

## 2. Trust comes from Google's servers

Both devices must be signed in to the same primary Google account and must join a device group that the account keeps on Google's side https://support.google.com/googlebook/answer/16945063 `[S]`. A Linux computer has no way to be added to that group as a laptop.

## 3. The phone checks the laptop's hardware

The phone refuses to cast apps to a Googlebook that fails hardware key attestation. Magisk's creator confirmed that rooting a Googlebook breaks app casting for exactly this reason https://www.androidauthority.com/lose-cross-device-feature-root-googlebook-3730485/ `[S]`. Hardware key attestation proves that a signing key lives inside certified secure hardware. A normal Linux machine, and even Googlebook OS running in a virtual machine with software keys, cannot produce that proof `[E]`.

## 4. What about running Googlebook OS itself on Linux

Two community projects boot Google's official Googlebook recovery images under QEMU and KVM: one for Linux on x86_64 https://github.com/chaitan3/gbos-vm-linux and one for Apple Silicon https://github.com/skylartaylor/gbos-vm `[S]`. Both replace the hardware security parts with software KeyMint and no secure element, so app casting would still be refused `[E]`. They are useful for studying the system, not as a product. Leaked prerelease images also circulate; I do not use them.

## 5. Quick Share is the exception

Quick Share's protocol has independent open implementations, so a Linux computer can already send to and receive from the phone's stock Quick Share without any companion app. rquickshare does this on Linux over WiFi https://github.com/Martichou/rquickshare, and Google publishes its own Nearby Connections and Quick Share code under the Apache license https://github.com/google/nearby `[S]`. I plan to embed one of them for file sharing.

## 6. The path taken

So I built my own link: a companion app on the phone, a daemon and viewer on Linux, and pairing by QR code. On the phone, the privileged work (virtual displays, input, tethering, background clipboard) uses permissions that Android grants to its shell user or to an app holding the companion app streaming role. Both are reachable without root, through a single setup over ADB. Chapter 06 shows which Android versions allow which route.
