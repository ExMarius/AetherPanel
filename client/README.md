# AetherPanel Community client (prototype)

A small Fabric **client** mod for Minecraft 1.21.1. It adds **Connect with
Tailcat** to Multiplayer, accepts the `tc...` invitation created by AetherPanel,
starts Tailcat in forward mode, and connects Minecraft to the loopback listener
automatically.

## Use the release JAR

Download `aetherpanel-community-0.1.0.jar` from the AetherPanel
`community-prototype` release and copy it into the `mods` folder of a Minecraft
1.21.1 Fabric installation with Fabric Loader and Fabric API. The release JAR
includes the Windows x64 and Linux x64 Tailcat runtimes, so Tailcat does not need
to be installed separately.

On first use the mod extracts the appropriate bundled executable to a temporary
directory and starts it automatically. No Tailscale account, Tailscale app, TUN
device, root access, or manual tunnel configuration is used.

Then:

1. Extract and start the complete AetherPanel package.
2. Start the server and open **Community prototype**.
3. Click **Create player invitation** and copy the `tc...` address.
4. In Minecraft, open **Multiplayer → Connect with Tailcat**.
5. Paste the invitation and click **Connect**.

The mod starts `tailcat --key=new forward --bind=127.0.0.1 <invite> 0:25565` and
reads the loopback address printed by Tailcat. Stop/close the connection screen
or stop the server to end the tunnel. `AETHER_TAILCAT` can override the runtime
for advanced development use.

## Source builds

CI downloads the official Tailcat `v0.8.0` archives, verifies their SHA-256
checksums, and injects the executables into `src/main/resources/tailcat` before
running Gradle. A source build without those generated resources falls back to
`tailcat`/`tailcat.exe` in `PATH` or `AETHER_TAILCAT`; the release JAR is the
self-contained option.

## Optional automatic server list

Set `AETHER_REGISTRY_URL` (or `-Daether.registry.url`) to the address of the
prototype registry in `registry/`. The Multiplayer button then opens a list of
published servers instead of requesting an invitation code. Automatic connect
and reconnect run on a 15-second cycle when no world or manual screen is active; disable them
with `AETHER_AUTO_CONNECT=false` or `-Daether.autoConnect=false`.

Without a registry URL, the original invitation screen remains available. The
registry is an in-memory prototype without authentication, TLS, persistence, or
rate limiting; a public cross-PC deployment needs those controls and a reachable
HTTPS endpoint.

## Prototype limits

- Only Minecraft 1.21.1/Fabric and Windows/Linux x64 runtimes are targeted.
- The invitation is a secret and is the only access control in this prototype.
  A production version needs client identities and a Tailcat `--allow` list.
- Public DERP relays are rate-limited and best-effort; direct P2P is preferred.
- CGNAT compatibility, ping, uptime, backups, Auto-Sleep, Host Migration, and
  25+ players still require separate validation.
