# Direct two-PC test (UPnP, no tunnel)

This is an optional direct-access mode in the AetherPanel **Community** tab. It
does not start Tailcat, does not use the shared registry, and does not create an
invitation code. The existing Tailcat/LAN community flow is unchanged and can be
resumed by stopping direct mode.

## Requirements

- The host server is **Online** in AetherPanel.
- The host router supports **UPnP IGD** and has UPnP enabled. NAT-PMP/PCP-only
  routers are not covered by this prototype.
- Both PCs use the same Minecraft version.
- The host server has `online-mode=true`. Configure the Minecraft whitelist with
  the accounts that should be allowed; direct mapping does not bypass Minecraft
  authentication or the whitelist.
- The host firewall allows TCP traffic to the configured Minecraft port.

## Host PC

1. Start the server in AetherPanel and wait until it is **Online**.
2. Open **Community → Direct connection (no tunnel)**.
3. Click **Enable direct UPnP**.
4. When the address appears, click **Copy address**. It has the form
   `public-ip:25565` (or the configured port).
5. Leave the panel and server running.

## Second PC

1. Open Minecraft → **Multiplayer → Direct Connection**.
2. Paste the copied IP address and port. This is a normal Minecraft direct
   connection, not a Tailcat invitation or a registry lookup.
3. Join with an account allowed by the host server's whitelist.

## Stop or troubleshoot

- **Stop direct** in the panel removes the UPnP mapping and returns to the
  existing community flow.
- If no gateway answers, UPnP is disabled or unsupported on the router.
- If the mapping is created but the second PC cannot connect, check CGNAT,
  double NAT, the host firewall, the server port, and the whitelist.
- A mapping does not prove public reachability. This mode can fail on CGNAT and
  is not a replacement for a private mesh network.

CI compilation and unit tests are not a substitute for this real two-PC test.
