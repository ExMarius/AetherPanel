# WebRTC interop test (Java offerer <-> Rust answerer)

Test-only harness. It is not part of the panel binary or the mod JAR.

- `relay/relay.py`: minimal in-memory Nostr relay for local use. Not a public relay.
- `rust-peer/`: answers WebRTC offers arriving as NIP-44 encrypted Nostr events and echoes every data-channel message back.
- `client/src/test/java/com/aetherpanel/community/WebRtcInteropTest.java`: Java offerer. Sends 4 MiB in 16 KiB messages, checks the echo byte by byte, then closes and reconnects with a second session.

Run it through `.github/workflows/webrtc-interop.yml` (workflow_dispatch or a push that touches these paths).

What it proves: signaling format and NIP-44 compatibility between Rust and Java, SDP/ICE exchange, data-channel transfer in both directions, close and reconnect.

What it does NOT prove: connectivity through NAT or between two networks. Both peers run on one CI machine, so this says nothing about real ping, P2P vs relay, or whether a home router blocks the path. That needs the cross-network test in `docs/validate-webrtc-nostr-cross-network.md`.
