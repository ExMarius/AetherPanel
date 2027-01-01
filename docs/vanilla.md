# Joining without the mod (vanilla clients)

The AetherPanel mod is optional. Every plain-TCP endpoint the panel
already knows is an address a **stock Minecraft client** can use
(Multiplayer → Add Server → paste the address) — nothing to install:

| Endpoint | Works behind CGNAT? |
|---|---|
| Router-mapped IPv4 (PCP/NAT-PMP/UPnP) | No (first NAT only) |
| Public IPv6 (`[addr]:port`) | Yes (bypasses IPv4 CGNAT) |
| Our own relay public port (`AETHER_RELAY_URL`) | Yes |
| e4mc relay domain | Yes |

## Automatic announcements (Discord)

Set `AETHER_DISCORD_WEBHOOK` on the host panel and every address
change is posted to that Discord channel: `🟢 Server is online — use:
\`1.2.3.4:21437\``. With a webhook set, the panel also starts the e4mc
tunnel for each listed server right away, so an e4mc domain address
exists even before any mod player joins. Without it, the watcher still
prints the consolidated address into the server's panel console
(`[Community] Vanilla join address(es): ...`) whenever it changes.

## What vanilla players give up

Structural, not bugs — vanilla Minecraft only speaks plain TCP to an
address typed by hand:

- no in-game server discovery (announcements live in Discord/the panel,
  not in the multiplayer list),
- no WebRTC hole-punching leg and no Cloudflare WebSocket leg
  (both need guest-side code),
- no integrated voice chat.

## Security note

Once posted, these addresses are effectively public: anyone who can
read the Discord channel (or forwards the message) can attempt to join.
Keep the webhook in a private/community channel and protect the server
itself (online-mode and/or a whitelist). The mod path stays the
recommended one for automated discovery and the extra legs; vanilla
joining is the zero-install fallback.
