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
