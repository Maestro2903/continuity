# Pairing protocol (v2, QR)

Goal: a phone and a Linux PC pin each other's TLS certificates with no way for another device on the
same network to get in the middle. The QR code is the only channel an attacker cannot see or change.

## Roles

- **Phone** (`C_P`): QUIC server, advertises `_continuity._tcp` over mDNS.
- **Linux** (`C_L`): QUIC client, presents its client certificate in the TLS handshake.
- `C_L` and `C_P` are the DER bytes of each side's certificate as seen in the QUIC handshake.

## Flow

1. **Linux shows a QR code.** `continuity-cli pair` makes the daemon create a 32-byte random secret `S`
   and print a QR code for:
   `continuity://pair?v=2&fp=<sha256(C_L) hex>&s=<base64url(S)>&n=<hostname>&id=<16 hex>`
   `id` is a public random session ID; it is not secret and only distinguishes QR codes.
   `S` lives only in daemon memory and expires after 5 minutes.
2. **The phone scans it.** "Pair a computer" opens the pairing window (5 minutes), scans the QR code and
   keeps `{fp_L, S, name}` in memory until the window closes.
3. **Linux connects.** It finds the phone over mDNS (or `--host/--port`) and opens QUIC with no pin,
   capturing `C_P` from the handshake.
4. **Linux proves it knows `S`.** It sends `PairRequest{version=2, client_name,
   proof = HMAC-SHA256(S, "continuity-pair-v2/linux" || C_L || C_P)}`. It never sends `S` itself.
5. **The phone checks.** It rejects the request unless the pairing window is open, a QR code was
   scanned, `sha256(C_L from the handshake) == fp_L`, and `proof` matches its own computation
   (constant-time). On success it pins `C_L`, closes the window, forgets `S`, and replies
   `PairResponse{accepted, device_info, proof = HMAC-SHA256(S, "continuity-pair-v2/phone" || C_L || C_P)}`.
6. **Linux checks.** It pins `C_P` only if the phone's `proof` matches. Otherwise it pins nothing.

Linux sends `session_id = id` with each request and retries every 2 seconds for up to 5 minutes,
trying each phone it discovers. A phone with no scanned QR code, or holding a code with a different
`id`, answers `retry=true`, which does not count as a failure. Once a QR code is scanned,
five failed proofs close the pairing window and the user has to start over on both sides.

## Why this holds

- A device in the middle sees a different `C_L` or `C_P` on each leg, so either the phone's
  fingerprint check or both HMACs fail.
- `S` is 256 bits and never crosses the network, so a captured proof cannot be brute-forced offline
  (unlike a 6-digit PIN).
- Domain-separated labels stop a phone proof from being replayed as a Linux proof.

## Wire changes (`proto/devicelink.proto`)

```proto
message PairRequest {
  string client_name = 1;
  string pin = 2;              // v1 only, removed after v2 ships
  bytes client_cert_der = 3;   // v1 only; v2 uses the handshake certificate
  uint32 version = 4;          // 2
  bytes proof = 5;             // HMAC-SHA256, 32 bytes
  string session_id = 6;       // the QR code's id
}

message PairResponse {
  bool accepted = 1;
  string reason = 2;
  DeviceInfo device_info = 3;
  bytes proof = 4;             // v2: phone proof, 32 bytes
  bool retry = 5;              // v2: this phone has not scanned a QR code yet
}
```

## Interim v1 (PIN) rules until the phone ships v2

- The user must pass `--fp` with at least the first 16 hex characters of the fingerprint shown on the
  phone's dashboard. The fingerprint in the mDNS TXT record is never trusted.
- The phone accepts a PIN only while its pairing window is open, at most 5 failures, and only if
  `client_cert_der` equals the handshake certificate.
