# Community prototype: panel + client mod + player

## Status

This is an early, non-production prototype. AetherPanel implements the
host-side invitation flow, and `client/` contains a small Fabric client mod for
Minecraft 1.21.1. The complete release packages include Tailcat `v0.8.0` for
Windows x64 and Linux x64; players do not need to install Tailcat separately
when using the release JAR.

## Host: AetherPanel

- Download the complete Windows `.zip` or Linux `.tar.gz` package from the
  `community-prototype` release and extract it.
- The package contains the AetherPanel executable and `tailcat`/`tailcat.exe`
  side by side. The panel finds Tailcat automatically next to itself; no PATH
  setup or manual tunnel configuration is needed.
- The **Community prototype** tab starts `tailcat serve --key=new <server-port>`
  as a child process, so each invitation uses a fresh, single-session key.
- It reads Tailcat's output, extracts the `tc...` address, and forwards other
  output to the server console for diagnostics.
- It reports an error if Tailcat exits or does not produce an address within
  15 seconds.
- It lets the user copy the invitation or stop it, and stops Tailcat when the
  server is stopped/killed, when Java exits, and when AetherPanel shuts down.
- `AETHER_TAILCAT` can override the executable for advanced development use.

## Client: Fabric mod

The normal way to use the prototype is to download
`aetherpanel-community-0.1.0.jar` from the same release. That JAR includes the
Windows and Linux Tailcat runtimes. On first use the mod extracts the appropriate
binary to a temporary directory and starts it automatically; no Tailcat install,
Tailscale account, Tailscale app, TUN device, root access, or manual tunnel
configuration is required.

The mod adds **Connect with Tailcat** to Multiplayer. It starts:

```text
tailcat --key=new forward --bind=127.0.0.1 <invitation> 0:25565
```

It reads Tailcat's loopback listener address and opens Minecraft's normal
connection screen to that address. `AETHER_TAILCAT` remains an optional override.

For a source build, CI downloads and verifies the official Tailcat archives and
injects them into `client/src/main/resources/tailcat` before Gradle runs. A source
build made without those generated resources falls back to `PATH` or
`AETHER_TAILCAT`; use the release JAR for the self-contained experience.

## Intended flow

1. Extract and start the complete AetherPanel package.
2. Create and start a Minecraft server in AetherPanel.
3. Open **Community prototype** and click **Create player invitation**.
4. Copy the `tc...` invitation and give it to a player using the release client
   mod.
5. In Minecraft, open **Multiplayer → Connect with Tailcat**, paste the
   invitation, and click **Connect**.

The host and client use the same raw Tailcat address format; no `mcl1_` wrapper
is needed for the CLI-based client.

## Optional automatic registry prototype

Set `AETHER_REGISTRY_URL` on the panel and client to enable the next prototype
step. The registry implementation and its tests are in `registry/`.

- With a registry configured, the panel starts Tailcat for online servers and
  publishes their names and Tailcat addresses automatically, independently of
  the visible tab.
- The client's Multiplayer button opens a list of published servers instead of
  asking for an invitation code. The client can also auto-connect and retry on
  a 15-second registry cycle when no world or manual screen is active.
- Set `AETHER_AUTO_CONNECT=false` (or `-Daether.autoConnect=false`) to keep the
  list but disable automatic connection.
- Without `AETHER_REGISTRY_URL`, the original invitation flow is unchanged.

The registry is intentionally a small in-memory prototype. It has no
authentication, TLS, persistence, or rate limiting, and this repository does not
deploy a public registry. A cross-PC deployment needs a reachable HTTPS registry
with an identity/authorization layer before it can be considered production-ready.

## Security and limitations

- Treat the invitation as a secret. Do not publish it in public DNS, chat, or
  screenshots.
- Keep Minecraft `online-mode=true` and use the whitelist.
- Tailcat `v0.8.0` archives are downloaded in CI and checked against the official
  SHA-256 checksums. The client uses the embedded binary hash for its cache key.
- The prototype does **not** configure Tailcat client allowlists. A production
  version needs client identities and `--allow` or an equivalent control plane.
- Public Tailcat DERP relays are rate-limited and best-effort. Direct P2P is
  preferred for latency; relayed connections can be slower.
- Only Minecraft 1.21.1/Fabric and Windows/Linux x64 Tailcat runtimes are
  targeted by this minimal client prototype.
- No claim is made about Digi/CGNAT compatibility, 25+ players, low ping, or
  production stability until those are tested.
- Backups, Auto-Sleep, Host Migration, and the other production requirements
  are not implemented by this prototype.

## Validation

CI runs the Rust tests, builds both complete panel packages, builds and tests
the Fabric client, verifies that the client JAR contains both Tailcat runtimes,
and checks the Linux Tailcat executable's help command. An actual Minecraft
connection still needs to be tested in an environment with Minecraft and the
required network access.
