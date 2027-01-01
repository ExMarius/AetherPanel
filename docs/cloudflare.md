# Cloudflare quick tunnel (automatic, no account/VPS)

> Legacy path: this leg needs the (now abandoned, no longer shipped)
> client mod to speak WebSocket. Vanilla joining does not use it —
> see [vanilla.md](vanilla.md). Kept in the panel, dormant.

For hosts behind CGNAT who have no VPS to spare: the panel can expose each
listed server through a Cloudflare **quick tunnel**
(`cloudflared tunnel --url http://127.0.0.1:<port>`) and hand joining
players the resulting `*.trycloudflare.com` URL over the usual encrypted
signaling (`cf_endpoint`). The guest mod speaks WebSocket natively, so
players install nothing; the panel spawns and supervises everything.

## Enable it (host machine)

```sh
export AETHER_CF_TUNNEL=1
```

Then start the panel as usual. On first use the panel downloads the
official `cloudflared` binary once (~35 MB, from
`github.com/cloudflare/cloudflared/releases`) into `./.aetherpanel/`, or
uses `AETHER_CF_CLOUDFLARED=/path/to/cloudflared` / a `cloudflared` found
next to the panel or on `PATH`. Per listed server it starts a local
WebSocket bridge plus one quick tunnel; the panel console shows
`[Community] Cloudflare tunnel online: ...`. The URL changes on every
panel start — players always receive the current one when they join.

## Limits to know (Cloudflare's own docs)

- Quick tunnels are **for testing/development**: no uptime guarantee, and
  the hostname changes every run.
- ~200 concurrent (in-flight) connections per tunnel.
- Production-grade use needs a named tunnel on your own domain (free
  Cloudflare account); this automatic variant is the zero-setup option
  and races alongside the direct/IPv6/e4mc/relay legs — if Cloudflare is
  unreachable, the other legs carry the join.

Disable with `AETHER_CF_TUNNEL=0` (or by unsetting it): nothing changes
for players, the leg simply is not offered.
