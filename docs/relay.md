# Our own tunnel relay (CGNAT-proof)

For networks where neither router port-mapping (PCP/NAT-PMP/UPnP) nor a
public IPv6 address exists — classic IPv4 CGNAT — the panel can dial out to
a relay server that we run ourselves, on any cheap/free VPS with a public
address (e.g. Oracle Cloud Always Free, EU region). Joining players get the
relay endpoint over the encrypted signaling channel and connect to it like
a port-forwarded server; the relay pipes their bytes down the panel's
outbound agent connection into the Minecraft server.

## Run the relay (on the VPS)

```sh
./aetherpanel --relay-server 0.0.0.0:9000 YOUR_SECRET_TOKEN
```

Keep it running (systemd/tmux). The control port only accepts agents that
present the token; each registered server gets a public TCP port in the
20000–22000 range on the same host.

## Point the panel at it

On the machine running AetherPanel, set before launching the panel:

```sh
export AETHER_RELAY_URL=<vps-public-ip>:9000
export AETHER_RELAY_TOKEN=YOUR_SECRET_TOKEN
```

Every listed server then gets a relay endpoint, offered to players
automatically alongside the mapped/IPv6 endpoints (all race; first wins).
Panel console shows `[Community] Relay tunnel online (host:port): ...`.

Without these variables nothing changes: the relay leg simply never starts.

## Zero-setup alternative: Cloudflare quick tunnels

No VPS at all: with `AETHER_CF_TUNNEL=1` the panel creates a Cloudflare
quick tunnel per server automatically (no account/domain) and offers it
to players the same way. See [cloudflare.md](cloudflare.md) for limits.
