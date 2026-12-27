# Community prototype: panel + client mod + online server list

## Status

This is an early, non-production prototype of the **direct community list** flow.
AetherPanel can publish online servers to a shared registry, and the Fabric
client can display those servers instead of asking for an invitation code.

The registry is a separate, small prototype service in `registry/`. It is not
deployed publicly by this repository. A reachable registry URL is required for
cross-PC discovery; `127.0.0.1` on each computer refers to that computer itself,
so the panel and client must use the same address of the registry host.

## Host: AetherPanel

- Download and extract the complete Windows `.zip` or Linux `.tar.gz` package.
  Tailcat is included next to the panel executable.
- Set `AETHER_REGISTRY_URL` to the registry endpoint.
- The **Community** tab publishes servers automatically when they reach the
  **Online** state and the registry is configured, independently of the visible tab.
- Tailcat is started as a child process and its address is registered with the
  server name and port. Stopping the server removes the registry entry.
- Without a registry URL the panel shows a configuration message; it does not
  display an invitation screen.

## Client: Fabric mod

Download `aetherpanel-community-0.1.0.jar` from the `community-prototype`
release and install it in a Minecraft 1.21.1 Fabric installation with Fabric
Loader and Fabric API. The JAR includes the Windows and Linux Tailcat runtimes.

Set the registry endpoint in the client launch environment:

```text
AETHER_REGISTRY_URL=<registry-url>
```

The Java client also accepts `-Daether.registry.url=<registry-url>`.
The Multiplayer button opens the online server list. Automatic connection and
reconnection run on a 15-second cycle when no world or manual screen is active.
Set `AETHER_AUTO_CONNECT=false` or `-Daether.autoConnect=false` to disable only
automatic connection.

Without a registry URL the client shows a configuration message, not an
invitation form.

## Intended flow

1. Start or deploy the registry from `registry/`.
2. Configure the same registry URL on the panel and client.
3. Start a server in AetherPanel; it is published automatically.
4. Start Minecraft with the mod. The client discovers published servers and can
   connect without a manual invitation code.
5. Use the server list to choose another online server when needed.

## Security and limitations

- Tailcat addresses are credentials and must not be treated as public data.
  A production registry needs authentication, authorization, TLS, persistence,
  rate limiting, and a Tailcat client allowlist.
- The included registry is in-memory and has no authentication, TLS,
  persistence, or rate limiting. Do not expose it publicly as-is.
- Only Minecraft 1.21.1/Fabric and Windows/Linux x64 Tailcat runtimes are
  targeted by this prototype.
- Public Tailcat DERP relays are rate-limited and best-effort. Direct P2P is
  preferred for latency; relayed connections can be slower.
- No claim is made about Digi/CGNAT compatibility on every network, 25+ players,
  low ping, or production stability until those are tested.
- Backups, Auto-Sleep, Host Migration, and the other production requirements
  are not implemented by this prototype.

## Validation

CI runs the Rust tests, registry HTTP tests, client JSON tests, builds both
complete panel packages, builds and tests the Fabric client, and verifies that
the client JAR contains both Tailcat runtimes. The automatic cross-PC registry
flow still needs a real deployment and an end-to-end test on two computers.
