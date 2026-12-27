# AetherPanel community registry (prototype)

A tiny in-memory HTTP registry for the optional shared-registry mode of the
community prototype. It has no third-party dependencies. The default LAN flow
does not require this service or any environment variable.

```sh
python3 registry/server.py --host 127.0.0.1 --port 8787
```

For the optional shared-registry mode, set this on both the panel and the
Minecraft client launch environment:

```text
AETHER_REGISTRY_URL=http://127.0.0.1:8787
```

The Java client also accepts `-Daether.registry.url=http://127.0.0.1:8787`.
Set `AETHER_AUTO_CONNECT=false` or `-Daether.autoConnect=false` to disable
automatic connection while keeping the server list available.

## API

- `GET /health` — health check.
- `GET /servers` — list published servers.
- `PUT /servers/<hex-id>` — publish or replace an entry with JSON
  `{"name":"...","address":"tc...","port":25565}`.
- `DELETE /servers/<hex-id>` — remove an entry.

Run the tests with:

```sh
python3 -m unittest discover -s registry -p 'test_*.py'
```

## Prototype limits

Entries are kept in memory and disappear when the process stops. There is no
authentication, authorization, TLS, persistence, or rate limiting. A registry
for different computers must be reachable over the network and should be placed
behind HTTPS and an identity/authorization layer before public use. This
prototype does not deploy a public registry for you.
