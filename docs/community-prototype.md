# Community prototype: automatic panel + client discovery

## Status

This is an early, non-production prototype of the **direct community list** flow.
AetherPanel starts Tailcat automatically when a server reaches **Online**, and
the Fabric client displays those servers without asking for an invitation code.

The default zero-configuration flow uses automatic LAN discovery. The optional
HTTP registry in `registry/` can additionally be used when panels and clients
need a shared registry across networks.

## Host: AetherPanel

- Download and extract the complete Windows `.zip` or Linux `.tar.gz` package.
  Tailcat is included next to the panel executable.
- Start a server in AetherPanel. When it reaches **Online**, the panel starts
  Tailcat and broadcasts the server entry automatically; no Community tab
  click and no environment variable are required.
- The panel sends discovery announcements every five seconds on UDP port
  `47823`. Stopping the server removes the announcement.
- The optional `AETHER_REGISTRY_URL` setting is only needed if you also want to
  publish to a separate shared HTTP registry.

## Client: Fabric mod

Download `aetherpanel-community-0.1.0.jar` from the `community-prototype`
release and install it in a Minecraft 1.21.1 Fabric installation with Fabric
Loader and Fabric API. The JAR includes the Windows and Linux Tailcat runtimes.

No registry URL is required for the automatic LAN flow. Open **Multiplayer** and
choose **Community servers**; the list updates as panels announce themselves.
Automatic connection and reconnection run on a 15-second cycle when no world or
manual screen is active. Set `AETHER_AUTO_CONNECT=false` or
`-Daether.autoConnect=false` to disable only automatic connection.

For a separate shared HTTP registry, set `AETHER_REGISTRY_URL` or
`-Daether.registry.url=<registry-url>`. This is optional for the LAN flow.

## Automatic flow

1. Start AetherPanel.
2. Start a server in the panel. It is published automatically when Online.
3. Start Minecraft with the mod on another PC in the same LAN.
4. The client discovers the server and can connect without an invitation code.
5. Stop the server to remove it from the list.

## Security and limitations

- LAN discovery broadcasts Tailcat addresses, which are connection
  capabilities. Anyone who can receive those announcements on the LAN may be
  able to use them. This prototype is intended only for a trusted LAN and must
  not be exposed to untrusted networks.
- A zero-configuration internet-wide registry cannot be provided by this
  repository alone. Cross-network use requires a hosted registry with
  authentication, authorization, TLS, persistence, rate limiting, and a
  Tailcat client allowlist.
- The included HTTP registry is in-memory and has no authentication, TLS,
  persistence, or rate limiting. Do not expose it publicly as-is.
- Only Minecraft 1.21.1/Fabric and Windows/Linux x64 Tailcat runtimes are
  targeted by this prototype. LAN discovery depends on UDP broadcast being
  allowed by the network and host firewall.
- Public Tailcat DERP relays are rate-limited and best-effort. Direct P2P is
  preferred for latency; relayed connections can be slower.
- No claim is made about Digi/CGNAT compatibility on every network, 25+ players,
  low ping, or production stability until those are tested.
- Backups, Auto-Sleep, Host Migration, and the other production requirements
  are not implemented by this prototype.

## Experimental in-mod WebRTC transport

The same client JAR also contains an **experimental** WebRTC data-channel
prototype, isolated behind **Multiplayer → WebRTC servers (experimental)**.
The original Tailcat/LAN/registry flow remains available and is not replaced
by this change.

- The experimental host is the current integrated single-player world. In
  singleplayer, press **Esc → WebRTC community (experimental)** and then choose
  **Host current world (WebRTC)**. It uses a separate
  loopback-only Minecraft TCP listener and bridges one loopback TCP connection
  per WebRTC data channel; it is not a dedicated-server or production hosting
  solution. Stopping hosting closes only that experimental listener.
- Discovery and signaling use signed ephemeral Nostr events on public relays.
  Announcements are public; direct signaling uses NIP-44 encryption between
  ephemeral identities. There is no invitation code and no application-wide
  encryption secret.
- WebRTC uses `webrtc-java-slim` 1.4.2 JNI libraries. The build unpacks the
  platform native libraries into the mod JAR; no Tailcat executable is needed
  for this experimental path.
- STUN is configured by default. For a TURN server, set `aether.turn.url`,
  `aether.turn.username` and `aether.turn.password` (or `AETHER_TURN_URL`,
  `AETHER_TURN_USERNAME`, `AETHER_TURN_PASSWORD`). No public TURN credential is
  embedded in the mod.
- Public relays can refuse, rate-limit or lose events. NAT traversal, relay
  availability, reconnects, multiple players, and cross-network play remain
  unvalidated. Do not treat this screen as a production community service.
- The experimental integrated-world listener does not currently mark the
  server as remote through vanilla's `isRemote()` state. Opening the
  single-player pause menu can therefore pause the world for WebRTC guests;
  this is a known prototype limitation, not a validated hosting lifecycle.

## Validation

CI runs the Rust tests, registry HTTP tests, client JSON, discovery and Nostr
protocol tests, builds both complete panel packages, builds and tests the
Fabric client, and verifies that the client JAR contains both Tailcat runtimes.
A real two-peer WebRTC test and a two-PC LAN/reconnect test are still required
before calling either prototype end-to-end validated.
