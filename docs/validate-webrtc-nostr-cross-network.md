# Validare cross-network — WebRTC/Nostr (#2)

Plan de test pentru varianta opt-in WebRTC/Nostr, ca să confirmi că se conectează
între două PC-uri pe rețele diferite. **Acest plan se execută de tine, pe 2 PC-uri
acasă** — nu poate fi rulat din sandboxul de dezvoltare (o singură mașină, fără
Minecraft/2 PC-uri).

## Rezultat testat (ce s-a verificat în realitate)

- **Testat de utilizator, pe două rețele diferite:** serverul panelului a apărut în
  lista WebRTC și un al doilea PC (rețea Digi Fiber, alt ISP) s-a conectat la lume.
  Conexiunea a mers cu STUN implicit, fără TURN.
- **Netestat încă:** stabilitatea pe sesiuni lungi (~25 de minute), crash/time-out
  în timpul jocului, și mai mulți jucători.
- **Netestat:** lista vanilla Multiplayer (serverele panelului ca servere obișnuite).
  Lista WebRTC e încă listă separată, opt-in.
- **Testat în CI (nu pe rețele):** punte WebRTC→panel cu un status ping Minecraft
  (`panel-bridge.yml`), refuz pentru server nelistat, și build-ul modului cu testele
  lui (inclusiv: un anunț fără port apare în listă, `CommunityDirectoryTest`).

WebRTC rămâne **opt-in**. Tailcat a fost scos din cod.

Status CI la scrierea acestui text: branch `arena/7730864a-aetherpanel`, commit
`4253362`, run `52631329909` (success pe Rust tests, Panel linux/windows, Build Fabric
client cu `gradlew clean test build`, Publish test client JAR).

---

## 1. Ce validează (și ce NU)

| Validat | Nu e validat de acest test |
|---|---|
| Modulul WebRTC se pornește când e activat | Latență / 25+ jucători / stabilitate producție |
| Descoperirea serverului prin releele Nostr | Comportamentul pe fiecare tip de NAT în parte |
| Handshake-ul WebRTC + conectarea la lumea gazdă | Securitatea anunțurilor (sunt publice, vezi §6) |
| Jocul real pe lumea gazdă de pe al doilea PC | Mai mult de 2 participanți simultan |

**Important:** ca să fie un test *cross-network* real, cele 2 PC-uri trebuie să fie
pe **NAT-uri/rețele diferite** (ex. unul pe WiFi de acasă, altul pe hotspot mobil,
sau două case diferite). Dacă ambele sunt pe aceeași LAN, testezi doar descoperirea
LAN — trece trivial și nu exercită traversarea NAT.

---

## 2. Prerequisite: build client-ului din branch

Asset-urile de release publice vechi conțin încă Tailcat (netestate WebRTC). Pentru #2 ai
nevoie de un JAR client build-uit din branch-ul curent:

```
# din rădăcina repo-ului
./gradlew :client:build
# JAR-ul rezultat: client/build/libs/<nume>.jar
```

Pune acel JAR în instalația Fabric 1.21.1 (Fabric Loader + Fabric API) pe ambele PC-uri.

**Build-uri pentru testul pe două rețele (același commit `4253362`, run `52631329909`):**

- JAR-ul modului (WebRTC activ în build): https://github.com/ExMarius/AetherPanel/releases/download/community-webrtc-test-52631329909/aetherpanel-community-0.1.0.jar
- Panel Linux: https://github.com/ExMarius/AetherPanel/releases/download/community-webrtc-test-52631329909/aetherpanel-community-linux-x86_64.tar.gz
- Panel Windows: https://github.com/ExMarius/AetherPanel/releases/download/community-webrtc-test-52631329909/aetherpanel-community-windows-x86_64.zip
- Pagina run-ului: https://github.com/ExMarius/AetherPanel/actions/runs/52631329909

Panelul și JAR-ul trebuie să fie din același commit, altfel protocolul poate să nu se potrivească.

---

## 3. Config exact (JVM args / env)

Se pune în **JVM Arguments** la profilul Fabric din Minecraft Launcher, sau ca
variabilă de mediu. Este **identic pe ambele PC-uri**, cu excepția TURN-ului
(adăugat doar dacă P2P-ul eșuează — vezi §5).

### Minim (STUN implicit: stun.l.google.com:19302 și stun.cloudflare.com:3478)
```
-Daether.webrtc.enabled=true
```
sau env: `AETHER_WEBRTC_ENABLED=true`

STUN e folosit implicit pe ambele PC-uri (și în mod, și în panel). Schimbi lista cu
`-Daether.stun.urls=stun:...,stun:...` sau env `AETHER_STUN_URLS` (max 4, CSV,
trebuie să înceapă cu `stun:`/`stuns:`). `AETHER_STUN_URLS=none` îl dezactivează.
STUN doar află adresa publică; nu transmite trafic. Ca rezervă, când rețelele nu se
pot ajunge direct, se folosește implicit un releu TURN demonstrativ public (vezi
mai jos). Panelul (PC A) citește același `AETHER_STUN_URLS`; pentru test lasă-l nesetat.

### Dacă vrei să forțezi alte relee Nostr (opțional; astea sunt default-urile)
```
-Daether.webrtc.enabled=true
-Daether.nostr.relays=wss://nos.lol,wss://relay.damus.io,wss://relay.primal.net,wss://relay.snort.social,wss://relay.nostr.net,wss://nostr-pub.wellorder.net,wss://offchain.pub,wss://nostr.bitcoiner.social
```
sau env: `AETHER_NOSTR_RELAYS=wss://nos.lol,wss://relay.damus.io,wss://relay.primal.net,wss://relay.snort.social,wss://relay.nostr.net,wss://nostr-pub.wellorder.net,wss://offchain.pub,wss://nostr.bitcoiner.social`
(CSV, `ws://` sau `wss://`; dacă un relay e căzut, înlocuiește-l.)

### TURN propriu (opțional, peste releul demonstrativ implicit)
```
-Daether.webrtc.enabled=true
-Daether.turn.url=turn:HOST:3478?transport=udp
-Daether.turn.username=USER
-Daether.turn.password=PASS
```
sau env: `AETHER_TURN_URL` / `AETHER_TURN_USERNAME` / `AETHER_TURN_PASSWORD`.
**Implicit** (nimic configurat) se folosește releul demonstrativ public OpenRelay
(`turn:openrelay.metered.ca:80`, `turns:openrelay.metered.ca:443`), ca rezervă când
ruta directă eșuează. Traficul rămâne criptat cap-la-cap (DTLS) — releul nu poate
citi fluxul de joc — dar releul demonstrativ poate fi lent sau indisponibil uneori.
Pentru utilizare serioasă configurează propriul TURN (ex. coturn): câștigă mereu
în fața celui implicit. `AETHER_TURN_URL=none` dezactivează releul complet.
Dacă pui `aether.turn.url` fără `username`+`password`, modulul aruncă `IOException`
la pornire.

> Descoperirea e pe un **topic global fix** (`aetherpanel-community-servers-v1`),
> deci cele 2 PC-uri se văd automat — **nu există cod/room de partajat**. (Vezi §6
> pentru implicații de confidențialitate.)

---

## 4. Pași (host = PC A, client = PC B)

### PC A — gazdă (panel)
1. Pornește panelul din build-ul de mai sus, cu un server Paper 1.21.1.
2. Pornește serverul din panel până la **Online**.
3. Activează publicarea în listă pentru server (comutatorul din panel; e oprit implicit).
   Fără asta, serverul nu apare în lista celuilalt PC.
4. Lasă STUN implicit (nu seta `AETHER_STUN_URLS`), dacă nu ai un motiv să schimbi.

### PC A — gazdă (varianta veche, lume din mod)
1. Deschide o lume single-player (trebuie să fii *în* lumea integrată).
2. `Esc` → meniul de joc → butonul **„WebRTC community (experimental)”**.
   - Doar dacă ești într-o lume deschisă apare butonul **„Host current world (WebRTC)”**.
3. Apasă **„Host current world (WebRTC)”**.
   - Lumea se leagă **doar pe loopback** (fără anunț LAN) și începe să anunțe
     prin releele Nostr la fiecare ~10s.

### PC B — client
1. **Multiplayer** → lista comunității. Serverele panelului **Online** apar aici, cu
   nume, MOTD și versiune; ping-ul apare ca „—” până la conectare.
   Lista vanilla Multiplayer **nu** afișează încă serverele panelului.
2. Lista se actualizează la ~2s. Serverul ar trebui să apară în ~10–15s
   (anunț la 10s, TTL intrare 45s). Dacă nu apare, deschide lista din nou.
3. Click pe server → pornește conexiunea (`ready()` are timeout **30s**). Fără cod.
   Dacă conexiunea directă eșuează, mesajul din mod spune că rețelele nu s-au găsit
   direct (fără TURN nu există fallback).
4. La succes, Minecraft de pe PC B se conectează la `127.0.0.1:<port-local>`
   (tunelul WebRTC duce traficul la lumea de pe PC A). Ești în lumea gazdă.

### Criterii de succes
- PC B vede serverul în listă fără cod.
- PC B intră în lumea PC A-ului și poate merge/interacționa.
- Fără crash/toast de eroare pe niciun PC.

---

## 5. Troubleshooting

| Simptom | Cauză probabilă | Rezolvă |
|---|---|---|
| Serverul nu apare în listă (PC B) | Relay Nostr căzut/blocat | Înlocuiește `-Daether.nostr.relays` cu un relay funcțional |
| Click → mesaj „no direct path between the networks…” sau „Direct connection failed…” după ~45s | Nici ruta directă, nici releul TURN implicit nu au răspuns (NAT foarte restrictiv sau releu demonstrativ căzut/lent) | Reîncearcă; configurează propriul TURN (§3); sau alt tip de rețea |
| Click → „Could not connect… timed out” după ~45s | Semnalizare pierdută (relay) sau gazda nu răspunde | Verifică relay-urile și logurile panelului |
| Toast „WebRTC is not supported on this OS/arch” | Native lib WebRTC lipsă pentru OS-ul tău | Doar Windows/Linux x64 sunt vizate în prototype |
| Eroare la pornire despre TURN | `url` pus fără `username`+`password` | Completează toate 3 proprietățile TURN |

---

## 6. Confidențialitate (nu blochează testul, dar știut)

- Anunțurile de server sunt **publice și semnate**, pe topicul global Nostr. Oricine
  rulează modulul le poate vedea. Semnalizarea directă e criptată (NIP-44) între
  identități efemere. Pentru un test controlat e OK; nu lăsa o lume „Online” cu
  conținut sensibil după ce ai terminat.
- Identitatea e efemeră (nouă la fiecare pornire); nu e nevoie de cont.

---

## 7. Ce raportezi înapoi

Pentru fiecare combinație testată, notează:
- Configul folosit (STUN implicit, STUN personalizat, sau + TURN).
- PC-urile erau pe rețele diferite? (da/nu + tip NAT dacă știi).
- A apărut serverul în listă? (da/nu, după câte secunde)
- PC B a intrat în lume? (da/nu)
- A fost **P2P direct** sau **prin TURN**? (metodă în §8)
- Orice toast/eroare sau log relevant.

---

## 8. Cum deosebești P2P direct de relay TURN

Modulul nu afișează un indicator UI. Metode:

- **Wireshark pe interfața publică a gazdei:** dacă vezi trafic UDP către IP-ul
  public al clientului → **P2P**. Dacă vezi trafic doar către serverul TURN → **relay**.
- **Fără TURN adăugat + conectare reușită** între 2 NAT-uri diferite → aproape
  sigur **P2P** (ALTrefl XOR nu e disponibil fără TURN).
- **Cu TURN adăugat + conectare reușită** după ce fără TURN eșua → cel mai probabil
  **relay** (libwebrtc cade pe TURN când P2P eșuează).
- **Log-uri (fără adrese):** atât panelul (`RUST_LOG=aetherpanel=info`, sau
  `aetherpanel=debug`) cât și modul (`latest.log`, logger `com.aetherpanel.community`)
  scriu tipul fiecărui candidat (`webrtc local candidate: host|srflx`,
  `webrtc remote candidate: ...`), starea ICE (`webrtc ICE connected|failed`, respectiv
  `WebRTC ICE ...`) și `webrtc STUN servers: N`. Un candidat `srflx` înseamnă că STUN a
  funcționat. `relay` apare când conexiunea a mers prin releul TURN (implicit cel demonstrativ
public, sau propriul TURN dacă e configurat).
