# Community prototype: panel + client mod + player

## Status

This is an early, non-production prototype. AetherPanel implements the
host-side invitation flow, and `client/` contains a small Fabric client mod for
Minecraft 1.21.1. The mod uses the official Tailcat CLI; it does not bundle or
download a native helper.

## Host: AetherPanel

- Adds a **Community (prototype)** tab to each server.
- Starts `tailcat serve --key=new <server-port>` as a child process, so each
  invitation uses a fresh, single-session key.
- Reads Tailcat's output, extracts the `tc...` address, and forwards other
  output to the server console for diagnostics.
- Reports an error if Tailcat exits or does not produce an address within 15
  seconds.
- Lets the user copy the invitation or stop it.
- Stops Tailcat when the server is stopped/killed, when the Java process exits,
  and when AetherPanel shuts down.

The Tailcat executable is expected in `PATH`. Set `AETHER_TAILCAT` to use a
specific executable path.

## Client: Fabric mod

The client mod is in `client/`. Build it with Java 21 and the included Gradle
wrapper:

```sh
cd client
./gradlew build
```

Install `build/libs/aetherpanel-community-0.1.0.jar` in a Minecraft 1.21.1
Fabric installation with Fabric Loader and Fabric API. The official Tailcat CLI
must be available as `tailcat`/`tailcat.exe` in `PATH`, or set `AETHER_TAILCAT`
to its path on the player computer.

The mod adds **Connect with Tailcat** to Multiplayer. It starts:

```text
tailcat --key=new forward --bind=127.0.0.1 <invitation> 0:25565
```

It reads Tailcat's loopback listener address and opens Minecraft's normal
connection screen to that address. No Tailscale account, Tailscale app, TUN
device, root access, or manual tunnel configuration is used.

## Intended flow

1. Create and start a Minecraft server in AetherPanel.
2. Open **Community (prototype)** and click **Create player invitation**.
3. Copy the `tc...` invitation and give it to a player using the client mod.
4. In Minecraft, open **Multiplayer → Connect with Tailcat**, paste the
   invitation, and click **Connect**.

The host and client use the same raw Tailcat address format; no `mcl1_` wrapper
is needed for the CLI-based client.

## Security and limitations

- Treat the invitation as a secret. Do not publish it in public DNS, chat, or
  screenshots.
- Keep Minecraft `online-mode=true` and use the whitelist.
- The prototype does **not** configure Tailcat client allowlists. A production
  version needs client identities and `--allow` or an equivalent control plane.
- Public Tailcat DERP relays are rate-limited and best-effort. Direct P2P is
  preferred for latency; relayed connections can be slower.
- Only Minecraft 1.21.1/Fabric is targeted by this minimal client prototype.
- No claim is made about Digi/CGNAT compatibility, 25+ players, low ping, or
  production stability until those are tested.
- Backups, Auto-Sleep, Host Migration, and the other production requirements
  are not implemented by this prototype.

## Validation

The host parser has standalone Rust tests, including the documented Tailcat
address format. The client includes tests for parsing Tailcat's `forward`
listener output. Full Rust and Fabric builds and an actual Minecraft connection
must be run in an environment with the required toolchains and dependencies.
