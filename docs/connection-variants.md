# Variante de conectare — clasament

Clasamentul confirmat de utilizator. Ordinea reflectă ce preferă el acum, nu o
validare finală.

## Clasament

| Loc | Varianta | Cod necesar | Status |
|---|---|---|---|
| 1 | **WebRTC/Nostr** (în mod, fără cod) | Nu | Implementat, CI verde. **Raportat funcțional de utilizator, cross-network:** hotspot Orange ↔ fibră Digi (raportat, nemăsurat în repo). Nemăsurat: ping, și dacă sesiunea a fost directă sau prin TURN. Plan: `docs/validate-webrtc-nostr-cross-network.md` |
| 2 | **Tailcat** (`tc...`) | Da | Implementat și default-ul actual. Confirmat ca funcțional (flow-ul de bază). |

## Variante de încercat mai târziu

Nu sunt începute. Rămân pe listă, în ordinea în care le alege utilizatorul:

- Hole-punch UDP brokerat de panel, cu relay de rezervă
- Relay pur prin panel
- Cod scurt (PIN), link sau QR, peste un transport existent
- Reverse tunnel (frp / Cloudflare Tunnel)
- libp2p
- GameNetworkingSockets
- Tor / onion

## Regulă de decizie

- Dacă WebRTC trece testul cross-network, rămâne pe primul loc.
- Dacă nu trece, se încearcă următoarea variantă din listă, iar Tailcat rămâne fallback.
