# AetherPanel Community client (prototype)

A Fabric **client** mod for Minecraft 1.21.1 that displays online servers from
the AetherPanel community registry. It does not use an invitation form.

## Use the release JAR

Download `aetherpanel-community-0.1.0.jar` from the AetherPanel
`community-prototype` release and copy it into the `mods` folder of a Minecraft
1.21.1 Fabric installation with Fabric Loader and Fabric API. The release JAR
includes the Windows x64 and Linux x64 Tailcat runtimes.

Configure the registry endpoint in the client launch environment:

```text
AETHER_REGISTRY_URL=<registry-url>
```

The Java client also accepts `-Daether.registry.url=<registry-url>`.

The Multiplayer button opens the online server list. Automatic connection and
reconnection run on a 15-second cycle when no world or manual screen is active.
Disable only automatic connection with `AETHER_AUTO_CONNECT=false` or
`-Daether.autoConnect=false`.

Without a registry URL the mod shows a configuration message instead of an
invitation screen.

## Source builds

CI downloads the official Tailcat `v0.8.0` archives, verifies their SHA-256
checksums, and injects the executables into `src/main/resources/tailcat` before
running Gradle. The release JAR is the self-contained option.

## Prototype limits

- Only Minecraft 1.21.1/Fabric and Windows/Linux x64 runtimes are targeted.
- The registry is an in-memory prototype without authentication, TLS,
  persistence, or rate limiting. A public cross-PC deployment needs those
  controls and a reachable HTTPS endpoint.
- Tailcat addresses in the registry are credentials and require appropriate
  access control.
- Public DERP relays are rate-limited and best-effort; direct P2P is preferred.
- CGNAT compatibility on every network, ping, uptime, backups, Auto-Sleep, Host
  Migration, and 25+ players still require separate validation.
