# AetherPanel Community client (prototype)

A small Fabric **client** mod for Minecraft 1.21.1. It adds **Connect with
Tailcat** to Multiplayer, accepts the `tc...` invitation created by AetherPanel,
starts the official Tailcat CLI in forward mode, and connects Minecraft to the
loopback listener automatically.

## Prerequisites

- Java 21 and Gradle (or use the included wrapper).
- Fabric Loader 0.16.10+ and Fabric API for Minecraft 1.21.1.
- The official Tailcat CLI available as `tailcat`/`tailcat.exe` in `PATH`, or
  set `AETHER_TAILCAT` to its executable path.

No Tailscale account, Tailscale app, TUN device, root access, or manual tunnel
configuration is used. Tailcat uses its userspace WireGuard/magicsock transport
and the public DERP relay fallback.

## Build and install

```sh
cd client
./gradlew build
```

Copy `build/libs/aetherpanel-community-0.1.0.jar` into the `mods` folder of a
Minecraft 1.21.1 Fabric installation. Then:

1. Start the server in AetherPanel and open **Community (prototype)**.
2. Click **Create player invitation** and copy the `tc...` address.
3. In Minecraft, open **Multiplayer → Connect with Tailcat**.
4. Paste the invitation and click **Connect**.

The mod starts `tailcat --key=new forward --bind=127.0.0.1 <invite> 0:25565`.
It reads the loopback address printed by Tailcat and opens the normal Minecraft
connection screen. Stop/close the connection screen or stop the server to end
the tunnel.

## Prototype limits

- Tailcat CLI is a prerequisite on the player computer; it is not bundled or
  downloaded by this mod yet.
- The invitation is a secret and is the only access control in this prototype.
  A production version needs client identities and a Tailcat `--allow` list.
- Only Minecraft 1.21.1/Fabric is targeted in this minimal prototype.
- Public DERP relays are rate-limited and best-effort; direct P2P is preferred.
- CGNAT compatibility, ping, uptime, backups, Auto-Sleep, Host Migration, and
  25+ players still require separate validation.
