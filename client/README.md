# AetherPanel Community client (prototype)

A Fabric **client** mod for Minecraft 1.21.1 that displays online servers from
AetherPanel panels. It does not use an invitation form.

## Use the release JAR

Download `aetherpanel-community-0.1.0.jar` from the AetherPanel
`community-prototype` release and copy it into the `mods` folder of a Minecraft
1.21.1 Fabric installation with Fabric Loader and Fabric API. The release JAR
includes the Windows x64 and Linux x64 Tailcat runtimes.

**No configuration is required for the automatic LAN flow.** Start a server in
AetherPanel, then open **Multiplayer → Community servers** in Minecraft. The
panel announces online servers automatically and the list updates without a
manual refresh. Automatic connection and reconnection run on a 15-second cycle
when no world or manual screen is active.

Disable only automatic connection with `AETHER_AUTO_CONNECT=false` or
`-Daether.autoConnect=false`.

A separate shared HTTP registry is optional. To use it, set
`AETHER_REGISTRY_URL=<registry-url>` or
`-Daether.registry.url=<registry-url>`.

## Source builds

CI downloads the official Tailcat `v0.8.0` archives, verifies their SHA-256
checksums, and injects the executables into `src/main/resources/tailcat` before
running Gradle. The release JAR is the self-contained option.

## Experimental WebRTC/Nostr path

The JAR also contains a separate **WebRTC servers (experimental)** screen. It
uses signed Nostr events for discovery/signaling and WebRTC data channels inside
the Minecraft JVM. The original Tailcat flow remains the default community
flow. To host, open the current single-player world, press **Esc**, choose
**WebRTC community (experimental)**, then **Host current world (WebRTC)**. To
join, open **Multiplayer → WebRTC servers (experimental)** on the other client
and select the announced world. The experimental host is an integrated
single-player world, not a dedicated server, and has not passed a two-peer
cross-network test.

Direct signaling uses NIP-44 encryption between ephemeral Nostr identities;
public announcements are signed but readable by relays. STUN is enabled by
default. A custom TURN server can be supplied with `aether.turn.url`,
`aether.turn.username` and `aether.turn.password` (or the corresponding
`AETHER_TURN_*` environment variables). No public TURN secret is bundled.

## Prototype limits

- LAN discovery broadcasts Tailcat addresses, which are connection
  capabilities. Use it only on a trusted LAN; UDP broadcast and the host
  firewall must allow it.
- A zero-configuration internet-wide registry is not included. Cross-network
  use needs a hosted, authenticated HTTPS registry.
- Only Minecraft 1.21.1/Fabric and Windows/Linux x64 runtimes are targeted.
- The optional HTTP registry is in-memory and has no authentication, TLS,
  persistence, or rate limiting.
- CGNAT compatibility on every network, ping, uptime, backups, Auto-Sleep, Host
  Migration, and 25+ players still require separate validation.
