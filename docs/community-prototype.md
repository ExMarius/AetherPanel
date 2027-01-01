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
- Join order: direct WebRTC first. When no direct path exists between the
  two networks, the game falls back to the public
  [e4mc](https://minecrafthub.io/mods/e4mc) relay network: the panel opens an
  outbound QUIC tunnel to a volunteer-run e4mc relay, and the joining mod
  connects through the domain the relay assigns. That domain is handed to the
  joining player only, over the encrypted signaling channel, and is a
  capability (anyone holding it can try to connect; the game's own
  online-mode authentication and whitelist still apply), so treat it like a
  password and do not share it further. The relay is a third party with no
  uptime guarantee and may rate-limit; it only forwards the game's own
  encrypted traffic. If the e4mc leg fails, the previous relay-stream
  transport over the Nostr relays is tried last. Voice rides the WebRTC leg
  (direct or TURN) whenever that connects; when the game itself is on e4mc,
  voice datagrams travel through the same tunnel as framed streams the
  panel demultiplexes to the local voice server (one UDP socket per player),
  so voice also works with no direct path at all. A WebRTC voice channel
  that opens later takes voice back over automatically. The direct leg
  wins the moment it opens — no artificial waiting window; if it dies
  mid-login (silence while login is still early), the join is torn down
  and retried automatically on the fallback legs instead of hanging until
  the game client's own timeout. WebRTC voice datagrams are sent without
  retransmits (UDP
  semantics, like SVC itself); voice over e4mc still rides the reliable
  tunnel stream, so it remains the higher-latency bridge until the WebRTC
  upgrade lands. Admission ceilings
  (128 sessions per server, 256 total) sit far above one host's real
  capacity; what limits a busy host is its CPU, uplink, and the public
  relays. `AETHER_E4MC=off` on the host (or `-Daether.e4mc=off` on the
  client) disables the e4mc legs (game and voice).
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
