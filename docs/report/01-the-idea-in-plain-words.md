# 01 · The idea in plain words

## 1. What I built

A Googlebook is a laptop from Google that runs an Android based system. When you sign in with the same Google account as your phone, the two start working as one: phone apps open in windows on the laptop, notifications show up on the laptop, files on the phone appear in the laptop's file manager, and the laptop can borrow the phone's mobile data with one click. Google calls this group of features cross device services.

I built ProjectContinuity for Linux to bring the same experience to an ordinary Linux computer. The phone runs a small companion app. The computer runs a background service and a viewer. Together they rebuild the Googlebook features with open tools instead of Google's private ones. I built it on top of Uday Khare's ProjectContinuity, which provided the first daemon, viewer and phone app. My work is the security model, QR pairing, X11 support, Android 15 and HyperOS setup, the decoding fixes for older GPUs, and all of the testing in this report.

## 2. An analogy

Think of the phone as a workshop and the Linux computer as an office with a large window into that workshop.

When you open a phone app on Linux, the app keeps running in the workshop, on the phone, with its own data and accounts. The phone sets up a second, invisible workbench (a virtual display) just for that app, films it, and sends the live picture to the office. The office window shows the picture at desk size. When you click or type at the window, your actions travel back to the workshop and happen there. Nothing is installed on the computer; pictures go one way and your actions go the other.

Pairing is like two people exchanging house keys in person. The computer shows a QR code and the phone looks at it. Because the code passes by eye and never over the network, nobody listening on the WiFi can copy the key, and from then on each side only lets in the other.

## 3. Why not simply use Google's own system

Google's version only accepts laptops that Google itself has certified. The phone checks a hardware signature inside each Googlebook before it will cast apps to it, and the laptop must be registered in your account by Google's servers. A Linux computer cannot pass those checks, so I built my own path. Quick Share is the one exception: its protocol has open implementations, so Linux can already talk to the phone's built in Quick Share. Chapter 03 has the details.

## 4. What works today

On my Xiaomi 12 Pro with Android 15 and my Linux system, the following works end to end `[V]`:

- The phone and the computer pair by QR code.
- The computer can ask the phone for its battery, WiFi strength, screen size and installed apps.
- Phone apps open in their own Linux windows. Chrome opens in a wide, laptop shaped window with its desktop layout and Google Messages in a tall, phone shaped window, both at once, while the phone stays locked and free to use.

Sound in cast windows, notification mirroring, calls, instant hotspot and surviving a phone restart are still open. Chapter 11 lists them with the plan for each.

## 5. How this report is organised

Chapter 02 compares Googlebook features with this project. Chapter 03 explains why Google's own system is closed to Linux. Chapters 04 to 07 describe the architecture, the security model, the Android findings and the Linux findings. Chapter 08 is a code reference, chapter 09 explains how to build and run everything, chapter 10 is the test log and chapter 11 lists known issues and the roadmap.
