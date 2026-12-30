# Community prototype: panel + in-mod WebRTC/Nostr

## Status

This is an early, non-production prototype. Tailcat, the LAN discovery, the
**Join with code** screen and the optional HTTP registry have been removed from
the code. The only remaining flow is the WebRTC/Nostr one:

- the panel can publish a server on public Nostr relays (per-server switch,
  off by default);
- the Fabric mod lists those servers as rows in vanilla **Multiplayer**; a click
  on a row connects through WebRTC, without a code;
- **Open to LAN** in the mod also publishes the open world over WebRTC, on the
  same port.

Cross-network play between two PCs is not yet validated (see *Validation*).

## Host: AetherPanel

- Download and extract the complete Windows `.zip` or Linux `.tar.gz` package.
  The package contains only the panel executable.
- In the server's **Community** tab, turn on *List this server publicly*. The
  server is announced only while it is **Online**.
- The announcement contains the panel key, server name, status, player count,
  MOTD and version. It contains no address, port, invitation, SDP or ICE data.

## Client: Fabric mod

Build the JAR from source with `-PwebrtcDefaultEnabled=true` (test JAR), or
enable it with `AETHER_WEBRTC_ENABLED=true` or `-Daether.webrtc.enabled=true`.
Release builds default to disabled. The mod needs Minecraft 1.21.1, Fabric Loader
and Fabric API.

- Open **Multiplayer**: the panel's servers appear at the top of the list. They
  are not written to `servers.dat`, and Edit, Delete and move are disabled for
  them. Ping shows `—` until you connect.
- Double-click or **Join** connects through WebRTC.

## Security and limitations

- Announcements are public: relays and anyone reading them can see the panel key
  and the server name.
- Panel lists and signals from other peers are untrusted: they are validated and
  size-limited. A server is identified by its key, not by its name.
- STUN is enabled by default (`stun.l.google.com:19302`,
  `stun.cloudflare.com:3478`); override with `AETHER_STUN_URLS` (comma separated,
  `none` disables). There is no TURN relay by default. A custom TURN server can be
  supplied with `aether.turn.url`, `aether.turn.username` and `aether.turn.password`
  (or the `AETHER_TURN_*` environment variables). No TURN credential is embedded.
- Relay URLs can be replaced with `AETHER_NOSTR_RELAYS` or `-Daether.nostr.relays`
  (comma-separated `ws://` / `wss://` URLs).
- Public relays can refuse, rate-limit or lose events. NAT traversal, relay
  availability, reconnects and multiple players are not validated. Relayed
  connectivity is not proof of direct P2P connectivity.
- Minecraft 1.21.1 / Fabric only. Mixins are compiled in CI but are not verified
  inside the game in every case.

## Validation

CI runs the Rust tests, the Nostr protocol tests, the native two-peer WebRTC
bridge tests (including a status ping through the panel's host and the refusal
path), and builds the panel packages and the Fabric client JAR from the same
commit. A two-PC cross-network test is still required before calling the flow
validated; see `docs/validate-webrtc-nostr-cross-network.md`.
