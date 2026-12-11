# 05 · Security and pairing

A phone link that can open apps, read files and use the camera must only ever answer the computer its owner paired. The code I started from did not meet that bar. This chapter lists what I found, what I changed, and how my QR pairing works.

## 1. Problems found in the original code

When I reviewed the code I started from, I found these issues `[S]`:

| Area | Problem | Effect |
|---|---|---|
| Phone streams | File, filesystem, cast, camera and mic streams skipped the pairing check | Any device on the WiFi could read or write shared storage while Shizuku ran |
| Phone events | Every connection received broadcast events | Unpaired devices could read clipboard updates |
| First pairing | Linux trusted the fingerprint announced over mDNS | A spoofed phone could collect the PIN and be pinned |
| PIN | No attempt limit, no pairing window, check and rotation not atomic | Six digits could be guessed |
| Linux files | Private key and peer list written with the default umask; socket fallback in `/tmp` | Other local users could read or reach them |
| File receive | Transfer ID used in a path; no size limit | Path traversal and disk filling |

## 2. What changed

On the phone, a single admission gate in the native QUIC server now decides who gets in. A connection is admitted only if its TLS client certificate is byte for byte one that the phone pinned. Until then it may do exactly one thing: send pairing requests on the control stream. Any datagram, extra stream or other request closes it. Event delivery, outbound files and every media stream use the admitted set only `[S]`.

Pairing on the phone binds to the certificate seen in the TLS handshake, not a copy inside the message. PIN pairing now needs an open five minute window, allows five failures, and checks and rotates the PIN under one lock. Incoming files must match their declared size, may not exceed 8 GiB, and must match their SHA256 digest when one is sent `[S]`.

On Linux, the private key, certificate and peer list are written with mode 0600 in a 0700 folder. The IPC socket lives in `$XDG_RUNTIME_DIR` with mode 0600, and the daemon checks the UID of every client. A connection that is not to a pinned certificate gets no events, files or audio. Transfer IDs are reduced to letters, digits, dash and underscore, incoming files are capped, and sends, casts and webcam sessions always go to the phone that was asked for `[S]`. I added four unit tests for the fingerprint parser, file permissions and transfer ID cleaning, and three more for the pairing proofs `[V]`.

## 3. QR pairing

The QR code is the one channel an attacker on the network cannot see or change, so the secret travels only through it.

```mermaid
sequenceDiagram
  participant L as Linux daemon
  participant P as Phone app
  Note over L: create secret S (256 bit) and session id
  L->>L: show QR: fingerprint of C_L, S, name, id
  Note over P: Pair a computer, scan QR
  L->>P: QUIC handshake (Linux cert C_L, phone cert C_P)
  L->>P: PairRequest: id, proof = HMAC(S, linux label, C_L, C_P)
  P->>P: check window, id, sha256(C_L), proof
  P-->>L: PairResponse: proof = HMAC(S, phone label, C_L, C_P)
  L->>L: check phone proof, pin C_P
  P->>P: pin C_L, wipe S
```

Each side proves it knows the secret with HMAC SHA256 over both certificates exactly as it saw them in the handshake. A device in the middle sees a different certificate on each side, so at least one proof fails. The secret is 256 bits and never sent, so a captured proof cannot be brute forced the way a six digit PIN can. The two labels stop a phone proof from being replayed as a Linux proof `[E]`.

The session id fixes a problem I hit in testing. If the phone still holds an older QR code while Linux shows a newer one, the phone answers "retry" instead of "rejected", and the attempt does not count against the five allowed failures `[V]`. I checked the Linux proof against an independent Python HMAC computation, so both sides compute the same bytes `[V]`.

## 4. What is still open

Leaving the role bypass on (chapter 06) lets any tool with shell access hand roles to apps; only privileged callers such as ADB can do that, so the risk is small but real `[E]`. The phone app's cast audio path and the remote filesystem still run through Shizuku, which accepts any app the user authorises. The shell helper I plan in chapter 11 will narrow that to this app alone.
