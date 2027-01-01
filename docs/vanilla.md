# Joining without the mod (vanilla clients) — the primary path

The client mod is **abandoned**: it is no longer built, tested or
shipped, and nobody needs it. Every listed server is reachable by a
stock Minecraft client at a plain address (Multiplayer → Add Server →
paste the address), and the panel keeps that address current
automatically:

| Endpoint | Works behind CGNAT? |
|---|---|
| e4mc relay domain (started automatically per listed server) | Yes |
| Our own relay public port (`AETHER_RELAY_URL`) | Yes |
| Public IPv6 (`[addr]:port`) | Yes (bypasses IPv4 CGNAT) |
| Router-mapped IPv4 (PCP/NAT-PMP/UPnP) | No (first NAT only) |

## Where players get the address

- **Panel console** of the server:
  `[Community] Vanilla join address(es): ...` whenever it changes.
- **Discord**, when `AETHER_DISCORD_WEBHOOK` is set on the host panel:
  `🟢 Server is online — use: <address>`, plus an 🔴 offline note.
- **File** `.aetherpanel/vanilla-addresses.txt` next to where the panel
  runs, refreshed automatically — copy/share its contents anywhere.

The e4mc tunnel is started for every listed server as soon as it is
listed (`AETHER_E4MC=off` opts out), so a universal address exists even
before the first player joins and even on pure CGNAT with no IPv6.

## Stable hostname (DDNS, optional)

Raw addresses rotate (e4mc domains change on tunnel restart, IPv6
prefixes can rotate at the ISP). With a DDNS name the panel keeps one
stable hostname current for you — players save it once. Two ways,
depending on scale:

### Personal (DuckDNS)

1. Create a free account at duckdns.org and a subdomain (e.g.
   `gameserver` → `gameserver.duckdns.org`), copy your token.
   (DuckDNS is free forever with no periodic confirmation. No-IP's
   free tier deletes hostnames not confirmed every 30 days — IP
   updates do not count as confirmation — so it is not recommended.
   DuckDNS also caps an account at 5 subdomains.)
2. In the panel, open a server's **Comunitate** tab, fill in the
   DuckDNS token + subdomain under "Subdomeniu DDNS (DuckDNS)", then
   **Salvează setările DDNS** (persisted in `config.toml`, applied
   within seconds, no restart).

### Community-wide (owner's Cloudflare zone, no per-member accounts)

For 100+ servers with a single owner account:

1. **Owner, once:** put a domain on Cloudflare's free plan, create an
   API token scoped to that zone with DNS Edit permission, and note
   the Zone ID (zone overview page). Share token + Zone ID with
   members over a private channel only — the token can edit every
   record in the zone; rotate it if it ever leaks.
2. **Each member:** in the panel's Comunitate tab, fill in Token
   Cloudflare, Zone ID and Domeniul zonei (shared by the owner), plus
   only their **own subdomain** in the Subdomeniu field, then save.
   No account of their own anywhere.

The panel then upserts that member's A / AAAA / Minecraft SRV records
automatically whenever its public addresses (or port) change. When no
direct address exists yet (pure CGNAT without IPv6), nothing is
published and the e4mc address remains the way in. The DDNS name
appears first in the published addresses, labelled `DDNS direct`.
Joining uses the default port 25565, or `<name>:<port>` appended
explicitly for other ports (except that the automated SRV record
already supplies the first listed server's port).

Environment variables (`AETHER_CLOUDFLARE_TOKEN`,
`AETHER_CLOUDFLARE_ZONE_ID`, `AETHER_DDNS_DOMAIN`,
`AETHER_DUCKDNS_TOKEN`, `AETHER_DUCKDNS_DOMAINS`) override the saved
panel settings when set.

## What vanilla players give up vs. the old mod

Structural, not bugs — vanilla Minecraft only speaks plain TCP to an
address typed by hand:

- no in-game server discovery (announcements live in Discord/the panel
  console/the addresses file, not in the multiplayer list),
- no WebRTC hole-punching leg and no Cloudflare WebSocket leg
  (both needed guest-side code; the panel still contains those legs
  but nothing consumes them any more),
- no integrated voice chat.

## Security note

Once posted, these addresses are effectively public: anyone who can
read the Discord channel (or forwards the message/file) can attempt to
join. Keep announcements in a private/community channel and protect
the server itself (online-mode and/or a whitelist).
