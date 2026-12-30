# AetherPanel Community client (prototype)

A Fabric **client** mod for Minecraft 1.21.1 that lists servers from AetherPanel
panels in vanilla **Multiplayer** and connects to them over WebRTC.

The mod is opt-in in release builds. Enable it with `AETHER_WEBRTC_ENABLED=true`
or `-Daether.webrtc.enabled=true`; the manual test JAR (built with
`-PwebrtcDefaultEnabled=true`) enables it by default.

## What it does

- Panel servers appear as rows at the top of **Multiplayer**. They are not saved
  to `servers.dat`; Edit, Delete and move are disabled for them. Ping shows `—`
  until you connect.
- Double-click or **Join** connects through WebRTC, without a code.
- **Open to LAN** also publishes the open world over WebRTC, on the same port.
  Friends on another network see it in their Multiplayer list.

Discovery and signaling use signed Nostr events on public relays. Announcements
are readable by relays; direct signaling is NIP-44 encrypted between ephemeral
identities. STUN is enabled by default and can be disabled. A custom TURN server
can be set with `aether.turn.url`, `aether.turn.username` and
`aether.turn.password` (or `AETHER_TURN_URL`, `AETHER_TURN_USERNAME`,
`AETHER_TURN_PASSWORD`). Relay URLs can be replaced with `AETHER_NOSTR_RELAYS`
or `-Daether.nostr.relays`.

## Limits

- Public relays can refuse, rate-limit or lose events.
- NAT traversal, relay availability, reconnects and multiple players are not
  validated on two PCs in different networks yet.
- Relayed connectivity is not proof of direct P2P connectivity.
- Only Minecraft 1.21.1 / Fabric is targeted.

See `../docs/community-prototype.md` for the full status and security notes.
