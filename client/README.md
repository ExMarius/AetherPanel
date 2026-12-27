# AetherPanel Community client (prototype)

A Fabric **client** mod for Minecraft 1.21.1 that displays online servers from
AetherPanel panels and provides a manual Tailcat invitation screen for other
networks.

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

## Join from another network

1. In AetherPanel's **Community** tab, start the server and wait until Tailcat
   generates an invitation.
2. Copy the complete `tc...` invitation and note the displayed Minecraft port.
3. In Minecraft, open **Multiplayer → Community servers → Join with code**.
4. Paste the invitation, enter the port and press **Connect**.

The implemented flow does not require a Tailscale account or router port
forwarding. Tailcat still needs working internet/relay connectivity, and this
prototype has not been validated on two PCs in different networks.

A separate shared HTTP registry is optional. To use it, set
`AETHER_REGISTRY_URL=<registry-url>` or
`-Daether.registry.url=<registry-url>`.

## Source builds

CI downloads the official Tailcat `v0.8.0` archives, verifies their SHA-256
checksums, and injects the executables into `src/main/resources/tailcat` before
running Gradle. The release JAR is the self-contained option.

## Optional WebRTC/Nostr prototype

The same source-built JAR can enable a separate experimental transport with
`AETHER_WEBRTC_ENABLED=true` or `-Daether.webrtc.enabled=true`. This option
requires a newly built client JAR; the existing public release assets are
unchanged. It is disabled by default. Enabling it adds **WebRTC servers (experimental)** to Multiplayer
and **WebRTC community (experimental)** to the in-game menu; it does not remove
or replace **Community servers** or **Join with code**.

The experimental host is the current integrated single-player world. Open
**Host current world (WebRTC)** from the WebRTC screen. It is not a dedicated
AetherPanel server host, launcher, or standalone VPN application.

Discovery and signaling use signed Nostr events on public relays. Announcements
are readable by relays; direct signaling is NIP-44 encrypted between ephemeral
identities. STUN is enabled by default. A custom TURN server can be supplied
with `aether.turn.url`, `aether.turn.username` and `aether.turn.password` (or
`AETHER_TURN_URL`, `AETHER_TURN_USERNAME`, `AETHER_TURN_PASSWORD`). Relay URLs
can be replaced with `AETHER_NOSTR_RELAYS` or `-Daether.nostr.relays`, using a
comma-separated list of `ws://`/`wss://` URLs.

No public TURN credential is bundled. Public relays can refuse, rate-limit or
lose events. NAT traversal, relay availability, reconnects, multiple players,
and two-PC/cross-network play remain unvalidated; relayed connectivity is not
proof of direct P2P connectivity.

## Prototype limits

- LAN discovery broadcasts Tailcat addresses, which are connection
  capabilities. Use it only on a trusted LAN; UDP broadcast and the host
  firewall must allow it.
- Automatic cross-network discovery is not included. Use the manual Tailcat
  invitation flow for other networks; the optional registry remains a separate
  prototype.
- Only Minecraft 1.21.1/Fabric and Windows/Linux x64 runtimes are targeted.
- The optional HTTP registry is in-memory and has no authentication, TLS,
  persistence, or rate limiting.
- CGNAT compatibility on every network, ping, uptime, backups, Auto-Sleep, Host
  Migration, and 25+ players still require separate validation.
