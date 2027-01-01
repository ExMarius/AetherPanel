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

## Static relay on your own VPS (replaces e4mc with a fixed address)

e4mc's domain rotates on every tunnel restart. If the community owner
runs this relay on a server with a fixed public address, players
always join the same `<relay-host>:<public-port>` — forever, no
accounts for members, works behind CGNAT (member panels connect
outbound).

**Owner, once, on the VPS** (any cheap box with a static IPv4):

1. Put this panel's Linux binary and a `relay.toml` on the VPS:

   ```toml
   listen = "0.0.0.0:7000"   # tunnel port member panels connect to
   bind = "0.0.0.0"          # interface for the public player ports

   [[members]]
   id = "server1"
   token = "a-long-random-secret-1"
   port = 30001              # this member's fixed public port

   [[members]]
   id = "server2"
   token = "a-long-random-secret-2"
   port = 30002
   ```

2. Open the tunnel port and every member port in the firewall, then
   run `./aetherpanel --static-relay-server relay.toml` (under systemd
   or tmux; one entry per member scales to 100+ lines trivially).
3. Hand each member four values: relay host (the VPS IP, or your own
   DDNS name pointing at it), tunnel port, their token, their public
   port.

**Each member:** panel → **Comunitate** tab → "Relay static" section:
fill in Adresă relay / Port tunel / Port public / Token relay →
**Salvează setările relay**. The fixed address appears in the
published addresses labelled `static relay` within seconds (no
restart). Environment equivalents: `AETHER_STATIC_RELAY_HOST`,
`AETHER_STATIC_RELAY_PORT` (tunnel), `AETHER_STATIC_RELAY_TOKEN`,
`AETHER_STATIC_RELAY_PUBLIC_PORT`.

Notes: one tunnel forwards to one local server port (the panel's
first listed server); other servers keep their own direct/e4mc
addresses. e4mc stays on as an automatic fallback. Player traffic
passes through the VPS, so size its bandwidth for your peak player
count. The tunnel speaks plain TCP with a per-member token — use
long random tokens and keep the relay config private.

## playit.gg (fixed address, no VPS or domain)

When there is no VPS to host the static relay on, playit.gg is the
drop-in e4mc replacement: an outbound agent (works behind CGNAT)
whose tunnel addresses are persistent — `<name>.joinmc.link:<port>`
never changes unless you recreate the tunnel.

1. Create a free account at playit.gg.
2. **Tunnels → Create**: TCP tunnel, local address
   `127.0.0.1:<your server port>` (25565 unless changed).
3. **Agents → claim a new agent** and copy its secret key (hex).
4. In the panel's **Comunitate** tab, "Playit.gg" section: paste the
   secret key → **Salvează setările Playit**. The panel downloads the
   official agent into its data folder (`<data>/playit/`), runs it
   with your key, and publishes the detected tunnel address labelled
   `playit relay`. If an agent build doesn't print its address, paste
   it into the optional manual-address field instead (the value is
   shown in the playit dashboard; a manual address always wins).

Free tier limits: 4 TCP tunnels per account — fine for a personal
setup; community members each use their own free account, or the
owner-VPS relay above. Environment equivalents:
`AETHER_PLAYIT_SECRET_KEY`, `AETHER_PLAYIT_ADDRESS`. Set
`AETHER_PLAYIT_AGENT` to use an agent binary you installed yourself
instead of the panel-downloaded one.

## AetherPanel tunnel service (free for every panel user)

The panel ships with a free tunnel service so anyone using
AetherPanel gets a fixed player address with zero configuration —
no account, no VPS, no domain on the user's side. The project owner
operates the relay servers; member panels connect outbound (CGNAT
proof) presenting their stable panel identity, and the relay
allocates each identity a stable public port from a configured
range. The address (`<relay-host>:<allocated-port>`) is published
automatically, labelled `panel tunnel`, and survives restarts on
both sides.

**Owner setup:**

1. Run the relay on any cheap VPS with a static IP (or a DDNS name
   pointing at it), with a `[service]` section in `relay.toml`
   (`listen`/`bind` as usual, `members` may be empty):

   ```toml
   listen = "0.0.0.0:7000"
   bind = "0.0.0.0"
   members = []

   [service]
   enabled = true
   start = 40000
   count = 1000
   ```

   Open the tunnel port and the whole public range in the firewall,
   then `./aetherpanel --static-relay-server relay.toml`.
2. Point the shipped panels at your relays: set `DEFAULT_RELAYS` in
   `src/static_relay.rs` to your relay endpoints (`host:7000`, one
   per line in the array) before building releases. Users can
   override the list any time in the Comunitate tab (`tunnel_relays`
   in `config.toml`); multiple endpoints rotate automatically when
   one is unreachable.

**Users:** nothing to do — the service is on by default. The
Comunitate tab can turn it off or point it at different relays.
One tunnel forwards to the panel's first listed server port, like
the member relay. Abuse note: the service accepts any panel
identity by design (it is a free community service); the owner
controls exposure via the range size and can disable `[service]`
without affecting static members. e4mc remains the automatic
fallback when no relay is reachable.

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
