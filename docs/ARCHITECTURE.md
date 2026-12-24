# Architecture — `cuemix-web`

> Document **vivant** et source de vérité technique. Toute modification structurelle
> met à jour ce fichier **et** `README.md` dans la même PR. Spécification d'origine : [`HANDOFF.md`](HANDOFF.md) (v12.0.0).
> Protocole matériel : [`MOTU-PROTOCOL.md`](MOTU-PROTOCOL.md).

| | |
|---|---|
| Version du contrat | `0.3.0`, plus `power`, prise enceintes et `/api/v1` (D29), réglages OSC en direct `set_osc_settings` / `osc_settings` et choix de version à installer (D30), `return_db` et `set_return_level`, `rename_preset` / `delete_preset` / `set_preset_in_simple` et champ `hidden` de l'événement `presets` (D34) ; DSP / réverbe / horloge à la forme du matériel, lus sur la MOTU (présets schema v2, D19–D23) |
| MSRV | Rust `1.85`, édition 2021 (D18) |
| Frontend | Svelte 5 + Vite + TypeScript → `frontend/dist/` (embarqué via `rust-embed`) |

---

## 1. Vue d'ensemble

```text
 Navigateurs (Web UI)                    Contrôleurs OSC (TouchOSC, QLab…)
        │  JSON / WebSocket /ws  (unités natives)   │  UDP :8000 (1-based, faders 0..1)
        ▼                                           ▼
 ┌──────────────────┐                     ┌────────────────────┐
 │ web::server      │                     │ osc::bridge        │
 │ axum + rust-embed│                     │ osc::address (0..1 ⇄ natif) │
 └────────┬─────────┘                     └─────────┬──────────┘
          │ EngineHandle::command(Origin, Command)  │
          │ ◄──────── broadcast<Envelope{origin,target,event}>
          ▼                                         ▼
 ┌──────────────────────────────────────────────────────────────┐
 │ engine (acteur, seul propriétaire de MotuState)              │
 │  apply(Param) → Param effectif → broadcast + DeviceLink      │
 │  presets (JSON) · labels.json · indicateur « ● Modifié »     │
 └──────────────────────────┬───────────────────────────────────┘
          DeviceLink.commands │ ▲ DeviceLink.events (Identified/Synced/Changed/Meters/Status)
                              ▼ │
 ┌──────────────────────────────────────────────────────────────┐
 │ motu::client  — reconnexion, sync Option A, mode démo        │
 │ motu::throttle (40 Hz/param) · motu::props (table prop_id)   │
 │ motu::protocol (BE, 8.24) · motu::discovery (IP, mDNS, ARP)  │
 └──────────────────────────┬───────────────────────────────────┘
                            │ ws://<169.254.x.x>:1280 (binaire)
                            ▼
                MOTU UltraLite-mk5 (USB CDC-Ethernet)
```

Principe : **un seul type de changement, [`Param`](../src/state.rs)**, circule dans les deux
sens. Un client demande un `Param` ; l'`engine` l'applique, le borne et diffuse le `Param`
**effectif** à tous les clients (feedback bidirectionnel) et l'envoie au matériel. Les
changements venant du matériel sont appliqués et diffusés, **jamais renvoyés** au matériel.

## 2. Carte des modules

| Fichier | Rôle | Statut |
|---|---|---|
| `src/lib.rs` | Racine, lints `deny(unwrap_used, expect_used)` hors tests | ✅ |
| `src/main.rs` | CLI, logs, orchestration (`JoinSet`), arrêt propre Ctrl-C/SIGTERM (3 s de grâce) | ✅ |
| `src/config.rs` | `config.toml` + surcharges `CUEMIX_*` | ✅ |
| `src/state.rs` | `MotuState`, `Topology`, `DeviceInfo`, `Param`, `Command`, `ServerEvent`, `diff`, `all_params` | ✅ |
| `src/motu/identify.rs` | Identification de l'appareil (modèle, firmware, dimensions, paires stéréo, noms) et décodage de la matrice de mix depuis le dump de connexion | ✅ |
| `src/engine.rs` | Acteur : `EngineHandle`, `Envelope{Origin,Target}`, `DeviceLink`, `Shutdown`, requêtes `Summary` / `Api` (HTTP court) | ✅ |
| `src/engine/sequence.rs` | Marche/arrêt serveur (D29) : un `Option<Fade>` par canal et branche `sleep_until` de la boucle, niveau mémorisé, séquence de la prise enceintes (Main), événements `power` / `speaker_plug` | ✅ |
| `src/power.rs` | Courbe du fondu (smoothstep, 12 ms/dB, 250–1200 ms, pas de 28 ms), `Fade`, niveau mémorisé (`power.json`) — pur, testé à horloge virtuelle | ✅ |
| `src/plug.rs` | Prise enceintes : réglages, URL (vecteurs `design/vectors/speaker-plug-urls.json`), barrière (adresses locales), client HTTP GET écrit à la main sur `TcpStream` | ✅ |
| `src/presets.rs` | Présets (`<presets_dir>/<nom>.json`), `labels.json`, écritures atomiques | ✅ |
| `src/motu/fader.rs` | Lois de fader `0..1` (mix et trims) — utilisées **uniquement aux bords** | ✅ |
| `src/motu/protocol.rs` | Trames BE, `8.24`, `Int16`, `Value`/`ValueKind` | ✅ |
| `src/motu/props.rs` | Table `prop_id` (69 entrées, `verified: false`), `encode`/`decode` ; DSP/réverbe/horloge décodés ; **EQ d'entrée et de sortie actifs** (écrits) ; encodeurs `encode_unverified` (dynamique, réverbe, horloge) **non actifs** | 🟡 partiel (§8) |
| `src/motu/throttle.rs` | Limiteur par paramètre, dernière valeur garantie | ✅ |
| `src/motu/client.rs` | Client WS, `PropCodec`, sync Option A, backoff 1→10 s, mode démo | ✅ |
| `src/motu/discovery.rs` | IP explicite → mDNS (provisoire) → ARP + sonde TCP | 🟡 (§8) |
| `src/osc/address.rs` | Table OSC ⇄ `Command`, conversions 0..1 ⇄ unités natives | ✅ |
| `src/osc/bridge.rs` | UDP `rosc` (sans la feature `std` : elle n'ajoute que le formatage des timetags via `time`, dont les versions corrigées dépassent la MSRV), pairs (TTL 10 min, max 64), bundles ≤ 8 KiB ; **changement de réglages en direct** (`OscApply` : nouveau socket lié d'abord, l'ancien gardé en cas d'échec ; dump complet aux cibles ajoutées) | ✅ |
| `src/osc/settings.rs` | Réglages OSC enregistrés (`osc.json`) : `OscSettings { listen, targets }`, validation (syntaxe, ports, 8 cibles au plus, barrière sur chaque adresse résolue), lecture/écriture atomique, `start_bridge` (osc.json > `config.toml`) | ✅ |
| `src/engine/osc.rs` | Réglages OSC côté moteur : état courant, `listening`, `error`, un seul changement à la fois ; événement `osc_settings` | ✅ |
| `src/web/server.rs` | Axum : `/ws`, `/api/health` (`api`), SPA embarquée, `X-Forwarded-For` | ✅ |
| `src/web/api.rs` | HTTP court `GET /api/v1/summary`, `POST /api/v1/command` (contrôles, widgets, Raccourcis ; même règle `Origin` que `/ws`) | ✅ |
| `src/web/admin.rs` | Jeton admin facultatif (`[web] admin_token = "auto"`) : création du fichier (0600, 32 octets aléatoires), lien d'appairage (fragment `#pair=`), `GET /api/admin`, `POST /api/admin/pair` (cookie `HttpOnly`, `SameSite=Strict`), `POST /api/admin/unpair` ; `is_admin` (cookie ou `Authorization: Bearer`, comparaison en temps constant) | ✅ |
| `src/web/update.rs` | `GET /api/update` (statut du timer root, liste des versions, `version_pinning`, `show_prerelease`), `POST /api/update` : corps facultatif `{"version":"vX.Y.Z"}` validé (syntaxe **et** présence dans la liste du statut), écrit dans le fichier de demande de façon atomique ; `POST /api/update/check` (contrôle immédiat, sans corps, délai de 30 s) ; `PUT /api/update/prefs` (`update-prefs.json`) ; en-tête `x-cuemix-update` exigé en écriture | ✅ |
| `src/zeroconf.rs` | Annonce mDNS `http://<mdns_hostname>.local:<port>` | ✅ |
| `tests/` | Mock MOTU + intégration `mock_motu`, `motu_client`, `osc_bridge`, `web_server`, `speaker_plug` (séquence complète contre une vraie prise HTTP sur 127.0.0.1), `osc_settings` (changement de réglages OSC en direct sur de vrais sockets UDP) | ✅ |

Le code Rust vit à la **racine** (`Cargo.toml`, `src/`), conformément à HANDOFF §7.

## 3. Contrats

### 3.1 Unités : natives au cœur, `0..1` aux bords (décision D8)

L'état, les présets et le JSON WebSocket portent les **unités natives de la MOTU** :

| Contrôle | Champ | Unité / plage | Fil MOTU |
|---|---|---|---|
| Fader de mix | `gain` | gain linéaire `0.0..=MIX_GAIN_MAX` (3.98107 = +12 dB), `1.0` = 0 dB | `8.24` (Q4 : linéaire, à confirmer) |
| Main / casque | `db` | dB entiers `-100..=0` | `U8` atténuation (0 = 0 dB, 100 = −100 dB) |
| Gain préampli | `db` | dB entiers, micros `0..=74`, lignes `0..=20` | `U8` |
| Pan | `value` | `-1.0..=1.0` | écrit selon la disposition lue sur l'appareil |

La position de fader normalisée `0..1` n'existe **qu'aux bords** : OSC (`osc::address`) et le
widget fader de l'UI (Phase 3, même loi portée en TypeScript).

```text
Fader de mix :  gain(p) = (p / 0.75)^K      K = (12/20) / log10(1/0.75) ≈ 4.8024
                p = 0 → −inf · 0.5 → −16.9 dB · 0.75 → 0 dB · 1.0 → +12 dB
Trims       :  dB(p) = dB_mix(p · 0.75)    même courbe, 1.0 → 0 dB, plancher −100 dB
```

Fonctions totales (NaN et ±inf → silence, hors plage → borné) ; **l'OSC rejette NaN/inf** avant
conversion (une valeur invalide ne coupe jamais le son).

### 3.2 Virgule fixe signée `8.24` et trames

* `raw = round(v · 2^24)` en `i32` BE ; plage `[-128, 128)` ; hors plage/non fini → `ProtocolError`.
* Trame : `[prop_id: u16 BE][index: u16 BE][payload]`, payload selon `ValueKind`
  (`Fixed` 4 o, `U32` 4 o, `U8` 1 o, `I16` 2 o signé, `Str32` 32 o). Toute trame malformée → erreur, jamais de
  panique (balayage exhaustif 0..64 octets testé).
* ⚠ Les **fréquences d'EQ ne sont pas en `8.24`** mais en `Int32` Hz (Q1 résolu, lues via
  `U32` interprété signé) ; les temps DSP sont en `Int16` ms (`ValueKind::I16`) ; les tableaux
  ne sont pas représentables par `ValueKind` (voir §8).

### 3.3 État central (`state::MotuState`)

```text
MotuState
├── topology: { mixes: 7, mixer_inputs: 32, preamps: 8, mic_inputs: 2, routing: 18 × 22 }  (démo ; lue sur la MOTU à la connexion)
├── mixes[7]: { name, channels[32]: { gain, pan, mute, solo } }
├── main: { db }
├── preamps[8]: { gain_db, phantom, pad, phase }   (+48V / Pad : seulement les 2 entrées micro)
├── input_eq[8][4]: { mode, bypass, freq_hz, gain_db, bw_oct }   (préamplis × INPUT_EQ_BANDS ; lu et écrit)
├── compressors[8]: { bypass, threshold_db, attack_ms, release_ms, ratio, makeup }   (lu, non écrit)
├── gates[2]: { bypass, threshold_db, attack_ms, release_ms }     (entrées micro ; lu, non écrit)
├── output_eq[12][3]: { mode, bypass, freq_hz, gain_db, bw_oct }  (OUTPUT_EQ_OUTPUTS slots × OUTPUT_EQ_BANDS ; lu et écrit, slot 1 jamais écrit)
├── reverb: { decay, damping, predelay_ms, width, preset }        (lu, non écrit ; départs/retour = mixes)
├── routing: { matrix[input][output]: bool }                          (non mappé)
├── control_room: { dim, mono, speaker_b, talkback, phones_db }
└── clock: { sample_rate, source }                                (lu, non écrit)
```

* Dimensions DSP : `input_eq` et `compressors` = `topology.preamps`, `gates` =
  `topology.mic_inputs`, `output_eq` = constantes `OUTPUT_EQ_OUTPUTS` × `OUTPUT_EQ_BANDS`
  (mk5 : 12 × 3). `MotuState::reset_dsp` reconstruit ces sections aux défauts du dump.
* Réverbe : ses **départs** sont les faders du mix « Reverb » (mix 6) et son **retour** est
  l'entrée de mixage « Reverb » (30-31) de chaque mix : ils vivent dans `mixes` (`mix_vol`).
* `mode` d'EQ = octet brut (0 cloche, 2 shelf ?, 3 passe-haut) ; les valeurs inconnues sont
  conservées telles quelles.

* Indices **0-based** partout sauf OSC (1-based).
* `apply(&Param)` : rejette non-fini / index hors bornes **sans muter** ; borne et arrondit
  (dB entiers) ; renvoie `None` si rien ne change.
* `diff(&target)` : `Param`s pour passer d'un état à l'autre (rappel de préset) ;
  `all_params()` : tous les `Param` adressables (dump OSC après snapshot).

### 3.4 Moteur (`engine`)

* Acteur unique ; files : requêtes 1024, matériel 1024 (`try_send`, ne bloque jamais),
  broadcast 4096 (`Lagged` → le client se resynchronise via `initial_events()`).
* `Envelope { origin: Web(id) | Osc(addr) | Hardware | System, target: All | Only(origin), event }`.
  Les réponses (`Presets` sur `ListPresets`) et les `Error` ne vont qu'à l'émetteur.
* Seuls les `Param` **mappés matériellement** (`motu::props::is_mapped`) entrent dans la file
  matériel ; si elle est pleine, le param est **abandonné** (log `warn`).
* **MOTU identifiée** : un `Param` non mappé est refusé (`Error` à l'émetteur, rien n'est
  diffusé), qu'il vienne du WebSocket, d'OSC ou de `/api/v1`. En mode démo, tout est simulé. La
  liste des noms de `Param` écrivables (`props::writable_names`) part dans `SessionInfo.writable` :
  le web UI n'en tient pas de copie.
* Rappel de préset : refusé si la topologie diffère ; fichier **normalisé** (forme vérifiée,
  valeurs bornées via `apply`) ; **trims (main/casque) et +48V jamais rappelés** (D13) ; MOTU identifiée (état relu à la connexion) → seul le **diff** est envoyé
  (le mix complet ferait ~900 écritures, ~22 s au rythme du pacer) ; sinon (démo, pas encore
  synchronisé) tous les params mappés du préset, puis `Snapshot`. `● Modifié` ignore trims et +48V. MOTU identifiée :
  le rappel et `● Modifié` gardent la valeur courante de tout `Param` non écrivable.
* `Identified(DeviceInfo)` (juste avant `Synced`) : modèle, firmware, dimensions comptées dans
  le dump, paires stéréo et noms d'affichage. Topologie différente → l'état est reconstruit aux
  dimensions de l'appareil. Les `Param` non écrivables reprennent leur valeur par défaut (une
  valeur simulée en démo ne passe pas pour celle de la carte), puis `Synced` pose ce que la carte
  rapporte. `DeviceInfo` va dans `SessionInfo.device` (pas dans les présets) ;
  remis à `null` en mode démo.
* `Synced(Vec<Param>)` : appliqué **par-dessus** l'état courant ; les champs non rapportés par
  la MOTU (non mappés) sont conservés.
* Liste des présets en cache mémoire (aucune I/O disque par connexion client).
* Labels : nom 1–64 caractères imprimables, couleur `#RRGGBB` ; écriture `fsync` + renommage ;
  retour arrière et erreur si l'écriture échoue.
* **Marche/arrêt de Monitor (Main) et Phones** (`power`, D29). Le moteur possède le fondu :
  `Option<Fade>` par canal, une branche `sleep_until(prochaine échéance)` dans le `select!`.
  Courbe du fondu : smoothstep, linéaire en dB, 12 ms/dB, 250–1200 ms,
  un pas toutes les 28 ms sur une grille fixe, valeurs en dB entiers, dernier pas exactement à
  l'heure. Chaque pas est un `Changed` d'origine `System` (tous les clients voient le bouton
  bouger, y compris celui qui a appuyé). **Ce qui annule un fondu** : un `set` de ce volume
  (Web, OSC, API) ; une valeur du matériel à plus de 0,5 dB de tous les derniers pas écrits
  (l'écho d'un pas écrit ne l'annule pas : on retient les 8 derniers pas, conservés lors d'une inversion et pendant 2 s après la fin du fondu ; une valeur matérielle sans rapport avec eux est un geste). Les présets ne touchent pas ces volumes (D13) :
  ils n'annulent rien. **Niveau mémorisé** : Arrêt le
  mémorise sauf si un fondu tourne déjà ; Marche remonte jusqu'à lui puis l'oublie ; un `set`
  (ou un geste matériel) vers un vrai niveau l'oublie ; sans mémoire, Marche va à −70 dB. Fichier
  `power.json` (`[storage] power_file`), écrit après chaque changement, jamais dans un préset.
  « Marche » = niveau au-dessus du minimum ; `fading` vient du moteur.
* **Prise enceintes** (Main seulement, `[speaker_plug]`, D29) : Arrêt = fondu → fin au minimum →
  `off_delay_ms` → prise éteinte (pas si un geste a annulé le fondu : la prise reste allumée) ;
  Marche = prise allumée → réponse OK → `warmup_ms` → fondu (pas de réponse dans `timeout_ms` :
  fondu tout de suite + `notice` « Speaker plug did not respond ») ; Arrêt pendant l'attente annule
  la montée et éteint la prise. Seul `power` pilote la prise (ni un geste sur le bouton, ni
  Phones). La requête part dans une tâche, jamais dans la boucle : sa réponse revient comme
  message interne (`Internal`), numérotée — une réponse périmée (annulée entre-temps) est ignorée.
  Un `set_speaker_plug` est validé, **contrôlé par la barrière** (tâche), écrit dans
  `speaker-plug.json` puis diffusé.
* **État réel de la prise** : le relais est relu toutes les 10 s et à la demande
  (`refresh_speaker_plug`, `GET /api/v1/summary?fresh=true`), avec l'adresse d'état du type de
  prise (`Switch.GetStatus`, `/relay/N`, `cm?cmnd=Power`) ; `custom` n'en a pas, son état reste
  celui des requêtes envoyées. Les demandes simultanées partagent une lecture, deux lectures sont
  espacées d'au moins 1 s, et une lecture attend au plus 2 s (ou `timeout_ms` s'il est plus court).
  Aucune lecture n'est lancée pendant une séquence, un fondu de Main, un test ou une requête de
  marche/arrêt, et une réponse dépassée par l'un d'eux est ignorée. Une prise muette vaut
  `unknown`, jamais `off`. Relais lu éteint : `main.on` est faux même si le niveau est resté haut,
  `return_db` est ce niveau, et la lecture ne touche ni au volume ni à la prise. Un « Marche » suit
  alors la séquence normale ; un `set_return_level` met le niveau au minimum et retient la valeur
  choisie. Relais rallumé au mur : `main.on` suit de nouveau le niveau.
* **Liaison MOTU** (D29) : le fondu tourne dans tous les modes (la démo reste utilisable), mais la prise
  n'est commandée, et un niveau n'est mémorisé (et écrit dans `power.json`), que si la liaison est `Online`
  **et** l'état lu sur la carte (`Synced`). Quand la liaison quitte `Online`, les fondus et la séquence de la
  prise s'arrêtent sans aucune requête à la prise (son état est laissé tel quel, `warming` redevient
  `unknown`). Un `power` qui aurait eu besoin de la prise hors de ce cas lance le fondu seul et diffuse
  `notice` « MOTU not connected: speaker plug left as is ».
* **Requêtes à la prise** : marche/arrêt et test passent par une seule tâche, avec sa file, jamais deux à la fois (les lectures d'état sont à part) ; de la séquence on ne
  garde que le dernier souhait, qui n'est pas renvoyé si la prise est déjà connue dans cet état (même
  version des réglages) ; un changement de réglages invalide les réponses en route, et un `set_speaker_plug`
  plus ancien ne remplace jamais un plus récent (numéro d'ordre). `test_speaker_plug` passe par la même tâche
  et est refusé pendant une séquence, et en « On » tant que Main n'est pas au minimum (« Turn Monitor off
  first »). Délai avant l'extinction : au moins 50 ms. Marche alors que Main est audible mais que la prise
  n'est pas connue allumée : le bouton est mis au minimum (enceintes hors tension, donc silence), puis
  prise → échauffement → remontée au niveau d'origine ; Marche pendant le délai d'extinction (prise encore
  allumée) remonte directement, sans échauffement. L'écriture de `power.json` se fait en tâche de fond
  (atomique, dernière valeur gagnante).
* `power` et `speaker_plug` sont émis à la connexion (après `presets`) et à chaque changement
  réel (comparés au dernier envoyé, à la fin de chaque tour de boucle) ; ils ne touchent jamais
  `● Modifié`.
* **Réglages OSC** (D30) : `set_osc_settings` est validé (syntaxe : `listen` `ip:port` avec port 1024–65535 sans multicast, 0 à 8 cibles `ip:port` / `[v6]:port` / `nom:port`),
  puis une tâche résout les noms et applique la **même barrière que la prise** (`plug::resolve_fenced` : privé, lien-local, bouclage) ;
  le pont reçoit alors `OscApply` : il lie le **nouveau** socket d'abord (échec : l'ancien continue d'écouter et le demandeur reçoit
  un `error`) — sauf quand le nouveau est sur le même port et que le système refuse tant que l'ancien est ouvert (`0.0.0.0:8000` → `127.0.0.1:8000`) :
  l'ancien est alors libéré le temps de l'essai et repris en cas d'échec. Les cibles changent sans nouveau socket ; un dump complet part vers les cibles **ajoutées**
  (pas vers celles qui restent). Après un nouveau socket, les pairs appris sont oubliés (ils s'inscrivent de nouveau en écrivant au nouveau port). Puis le moteur écrit `osc.json`
  (atomique) **avant** de diffuser `osc_settings` (qui est donc enregistré quand un client le voit) ; un seul changement à la fois (« another OSC change is in progress »).
  Les noms de cibles sont résolus à l'application et au démarrage, pas à chaque envoi. Familles : un socket IPv4 n'atteint que des cibles IPv4 ; `[::]` atteint les deux (IPv4 sous forme IPv4-mappée) ; une adresse IPv6 précise n'atteint que de l'IPv6.
  **Démarrage** : un nom de cible qui ne se résout pas (réseau pas encore monté) n'écarte pas `osc.json` : l'adresse d'écoute et les autres cibles sont gardées, la cause va dans `osc_settings.error`
  et le nom est réessayé **toutes les 60 s** (tick interne) par le même chemin ; une fois résolu, la cible reçoit un dump et l'erreur disparaît. Une adresse hors barrière n'est jamais réessayée.
  **Échec en direct** (port pris, adresse refusée, barrière) : le demandeur reçoit `error`, `osc_settings` est rediffusé avec la cause dans `error` ; le prochain changement réussi l'efface.
  `listening` est faux si le pont n'a plus de vrai socket (l'ancien n'a pu être repris après l'échec d'un déplacement sur le même port, `ApplyOutcome.listening`) ou si sa tâche s'est arrêtée.
* **Requêtes HTTP courtes** : `Request::Summary` et `Request::Api { command }` ; la seconde exécute
  la commande comme un client mais renvoie le **vrai résultat** (rejet capturé par `reply_error`)
  au lieu d'un événement `error` vers un WebSocket.

### 3.5 Contrat JSON WebSocket (`/ws`)

Client → serveur (`Command`, tag `cmd`) :

```json
{"cmd":"set","param":"mix_vol","bus":0,"ch":3,"gain":1.0}
{"cmd":"set","param":"main_vol","db":-12}
{"cmd":"set","param":"preamp_gain","ch":0,"db":30}
{"cmd":"set","param":"phantom","ch":0,"on":true}
{"cmd":"load_preset","name":"live"}
{"cmd":"save_preset","name":"live"}
{"cmd":"import_preset","name":"from file","text":"{\"schema_version\":2,\"state\":{…}}"}
{"cmd":"list_presets"}
{"cmd":"delete_preset","name":"old"}
{"cmd":"rename_preset","name":"live","to":"live 2"}
{"cmd":"set_preset_in_simple","name":"studio","show":false}
{"cmd":"set_label","ch":2,"label":{"name":"Vox","color":"#06B6D4"}}
{"cmd":"power","channel":"main","on":false}
{"cmd":"set_return_level","channel":"phones","db":-24}
{"cmd":"set_speaker_plug","settings":{"enabled":true,"kind":"shelly_rpc","host":"plug.example","switch_id":0,"on_url":"","off_url":"","username":"","password":"…","warmup_ms":2000,"off_delay_ms":300,"timeout_ms":2000}}
{"cmd":"test_speaker_plug","on":true}
{"cmd":"refresh_speaker_plug"}
{"cmd":"set_osc_settings","settings":{"listen":"0.0.0.0:8000","targets":["192.0.2.20:9000","ipad.local:9000"]}}
```

Serveur → client (`ServerEvent`, tag `event`) — à la connexion : `snapshot`, `labels`, `presets`, `power`, `speaker_plug`, `osc_settings` (puis `patch` s'il est connu).

```json
{"event":"snapshot","state":{…},"session":{"active_preset":null,"modified":false,"connection":"demo","writable":["input_eq_bw",…]}}
{"event":"changed","params":[{"param":"dim","on":true}]}
{"event":"status","connection":"online"}
{"event":"session","active_preset":"live","modified":true,"connection":"online","device":{"model":"UL5E","firmware":"2.0.8+2568","topology":{…},"input_names":["Mic 1",…],"mix_names":["Main 1-2",…],"stereo_inputs":[…],"stereo_buses":[…]},"writable":["input_eq_bw",…]}
{"event":"presets","names":["default","live","studio"],"hidden":["studio"]}
{"event":"labels","channels":{"2":{"name":"Vox","color":"#06B6D4"}}}
{"event":"meters","levels":[0.0,0.12,…]}
{"event":"power","main":{"on":true,"fading":"out","plug":"on","return_db":-18.0},"phones":{"on":true,"fading":null,"plug":null,"return_db":null}}
{"event":"speaker_plug","settings":{…},"urls":{"on":"http://plug.example/rpc/Switch.Set?id=0&on=true","off":"…&on=false"},"state":"unknown"}
{"event":"speaker_plug_result","on":true,"ok":false,"message":"no answer (timeout)"}
{"event":"osc_settings","settings":{"listen":"0.0.0.0:8000","targets":["192.0.2.20:9000"]},"listening":true,"error":null}
{"event":"notice","level":"warning","message":"Speaker plug did not respond"}
{"event":"error","message":"…"}
```

`power` : `on` = niveau au-dessus du minimum (`TRIM_MIN_DB`), `fading` ∈ `null`/`"in"`/`"out"`
(pendant l'attente de la prise : Main = `"in"`, `plug` = `"warming"`), `plug` ∈ `null` (aucune prise
active, toujours `null` pour `phones`) ou l'état de la prise. Il n'appartient pas à l'état de la carte :
ni `● Modifié`, ni préset. `speaker_plug` : `settings` (voir ci-dessous, **sans** `password` : `has_password` seulement), `urls` (`""` si les réglages ne
permettent pas de les construire), `state` ∈ `off|on|warming|error|unknown`. `speaker_plug_result`
ne va qu'au client qui a demandé le test (`test_speaker_plug` s'exécute sur les réglages **enregistrés**,
même désactivés ; un seul test à la fois). `notice` est diffusé à tous. Un `set_speaker_plug` refusé
(plage, URL, identifiants, barrière) répond par un `error` au demandeur seul. Un `set_speaker_plug` accepté qui
ne change rien de visible (nouveau mot de passe seulement) est confirmé par un `speaker_plug` au seul demandeur.

`osc_settings` : `settings` = ce qui est en vigueur ; `listening` = le socket UDP est lié (faux seulement avant que le pont ne s'annonce, par exemple dans les tests) ;
`error` = `null`, ou le dernier problème : réglages enregistrés non (tous) utilisés au démarrage (fichier illisible, port pris : retour à `config.toml` ; cible non résolue : le reste est gardé), ou échec d'un changement en direct ; effacé par le changement suivant qui réussit. Un
`set_osc_settings` refusé (syntaxe, barrière, port occupé, « OSC is not running ») répond par un `error` au demandeur seul et ne change rien. Il n'est pas
disponible par `POST /api/v1/command`. Non transmis en OSC.

Réglages OSC (`OscSettings`) : `listen` (`ip:port`, `0.0.0.0` / `::` / bouclage / une adresse de la machine — le `bind` tranche —, port 1024–65535, ni multicast ni diffusion) et `targets`
(0 à 8, `ip:port`, `[v6]:port` ou `nom:port`, port 1–65535 ; chaque adresse résolue doit passer la barrière ci-dessous ; les doublons après résolution sont fusionnés). Les IP sont renvoyées
sous forme canonique, les espaces retirés.

Réglages de la prise (`SpeakerPlugSettings`) :

```json
{"enabled":true,"kind":"shelly_rpc","host":"plug.example","switch_id":0,"on_url":"","off_url":"",
 "username":"","password":"…","warmup_ms":2000,"off_delay_ms":300,"timeout_ms":2000}
```

Ce que les clients reçoivent (`SpeakerPlugView`, dans l'événement `speaker_plug`) : les mêmes champs
**sans `password`**, plus `"has_password":true|false`.

`kind` ∈ `shelly_rpc` (Gen2/Plus/Pro/Gen3/Gen4 : `http://HOST/rpc/Switch.Set?id=N&on=true|false`),
`shelly_gen1` (`http://HOST/relay/N?turn=on|off`), `tasmota` (`http://HOST/cm?cmnd=Power%20On|Off`,
`Power<N+1>` si N > 0), `custom` (`on_url` / `off_url` tels quels, `http://` obligatoire ; `host` vide).
`host` : IP ou nom, sans schéma, chemin ni identifiants ni espaces, IPv6 entre crochets, `:port`
optionnel. Plages : `switch_id` 0–15, `warmup_ms` 0–10000, `off_delay_ms` 0–5000, `timeout_ms`
500–10000 ; les URL ne sont exigées que si `enabled`. Les mêmes vecteurs valides/invalides
(`design/vectors/speaker-plug-urls.json`) servent à `cargo test` et à vitest.

**Identifiants** (facultatifs) : `username` (`""` = `admin` pour `shelly_rpc`, l'utilisateur
fixe d'un Shelly Gen2+ protégé par `Shelly.SetAuth`) et `password` (absent ou vide = pas
d'authentification). 128 caractères au plus, aucun caractère de contrôle (CR, LF, NUL…), pas de `:`
dans `username`. Le mot de passe est **en écriture seule** : jamais renvoyé à un client (ni événement,
ni journal — `Debug` le masque), seul `has_password` l'est. Dans `set_speaker_plug` : `password` absent
ou `null` = garder celui enregistré **si l'adresse de la prise est la même** (`host`, ou les
`hôte:port` des deux URL `custom`, sans casse) — sinon il est oublié, pour qu'un mot de passe ne parte
jamais vers une machine pour laquelle il n'a pas été saisi ; `""` = l'effacer ; autre valeur = le
remplacer. Il est stocké en clair dans `speaker-plug.json`, écrit en mode **0600** (Unix), ou dans
`[speaker_plug] password` de `config.toml` (à protéger soi-même, par exemple `chmod 640`, groupe du
service).

Échange : la première requête part **sans** identifiants. Sur `401` et seulement si un mot de passe
est enregistré, la même requête est renvoyée une fois, sur une nouvelle connexion (`Connection: close`),
avec `Authorization` calculé d'après `WWW-Authenticate` : Digest RFC 7616 (`SHA-256` préféré, `MD5`,
variantes `-sess`, `qop=auth` ou sans `qop`, `opaque` renvoyé, `nc=00000001`, `cnonce` aléatoire : 128 bits du générateur du système, `getrandom`) ;
pour un Shelly Gen2+ : `HA1 = SHA256(admin:realm:pass)`, `HA2 = SHA256(GET:uri)`,
`response = SHA256(HA1:nonce:nc:cnonce:auth:HA2)`. Basic (RFC 7617) seulement pour `shelly_gen1`,
`tasmota` et `custom` (un `shelly_rpc` qui demande Basic est refusé). `auth-int`, `SHA-512-256` et
`userhash` ne sont pas pris en charge. Un second `401` = « wrong user name or password », sans autre
essai ; un `401` sans mot de passe enregistré = erreur explicite. Une redirection n'est jamais suivie,
donc les identifiants ne vont qu'à l'URL qui les a demandés, après la barrière.

**Barrière** (à l'enregistrement **et** avant chaque envoi) : `GET http://` seulement, aucune
redirection, aucun identifiant dans l'URL (ils ne passent que par `Authorization`, après un `401`) ; toute adresse résolue doit être privée (`10/8`, `172.16/12`,
`192.168/16`), lien-local (`169.254/16`, `fe80::/10`), de bouclage (`127/8`, `::1`) ou ULA IPv6
(`fc00::/7`) — une adresse IPv4 « mappée » suit la règle IPv4 ; la connexion se fait sur l'adresse
**déjà vérifiée** (pas de seconde résolution). Délai `timeout_ms` pour l'ensemble (résolution
comprise) ; seule la ligne d'état et les en-têtes sont lus (8 KiB max), 2xx = succès, le corps est ignoré.

#### API HTTP courte (`/api/v1`, version `1`, D29)

Pensée pour des appels de quelques secondes en arrière-plan (contrôles, widgets, Raccourcis) : pas de
WebSocket ni de snapshot. `GET /api/health` annonce `"api": 1` (entier, incrémenté si une route
change de façon incompatible ; les clients ignorent les champs inconnus). Les deux routes appliquent
la même règle `Origin` que `/ws` (403 `{"ok":false,"error":"origin not allowed"}` ; pas d'`Origin` =
accepté) et répondent avec `Cache-Control: no-store`.

`GET /api/v1/summary` → 200 :

```json
{"api":1,"version":"0.6.0",
 "main":{"db":-12.0,"on":true,"fading":null,"plug":"on","return_db":null},
 "phones":{"db":-100.0,"on":false,"fading":null,"plug":null,"return_db":-30.0},
 "preset":{"active":"live","modified":false},
 "presets":["default","live"],
 "motu":{"status":"online","model":"UL5E","firmware":"2.0.8+2568"}}
```

`db` = dB entiers `-100..0` ; `on`, `fading`, `plug`, `return_db` comme l'événement `power` (`return_db` : dB entiers vers lesquels un « Marche » ramène le canal tant qu'il est éteint ou en fondu de sortie — le niveau mémorisé, sinon −70 dB ; `null` quand il est allumé ou en fondu d'entrée ; absent des serveurs antérieurs) ; `motu.status` ∈
`online`/`connecting`/`demo` ; `model` / `firmware` = `null` sans appareil identifié.

`GET /api/v1/summary` répond tout de suite avec le dernier état connu. `?fresh=true` relit d'abord le
relais de la prise (3 s au plus, écart entre lectures compris), même forme de réponse ; un serveur
antérieur ignore le paramètre.

`POST /api/v1/command` — corps JSON = **la même `Command` que `/ws`**, limitée à
`{"cmd":"set","param":"main_vol","db":-12}`, `{"cmd":"set","param":"phones_vol","db":-30}`,
`{"cmd":"power","channel":"main","on":true}` et `{"cmd":"load_preset","name":"live"}` (corps ≤ 16 KiB,
sinon 413 ; `Content-Type: application/json` obligatoire, sinon 415). Réponses : `200 {"ok":true}` ; sinon `{"ok":false,"error":"…"}` avec **400** (JSON invalide,
commande non permise,
valeur ou nom refusé par le moteur), **404** (préset inexistant), **403** (`Origin`), **503**
(moteur arrêté). Le changement est diffusé à tous les clients comme d'habitude (origine `System`).

`param` : `mix_vol` (`gain`), `mix_pan` (`value`), `mix_mute`, `mix_solo`, `main_vol` (`db`),
`preamp_gain` (`db`), `phantom`, `pad`, `phase`, `route`, `dim`, `mono`, `speaker_b`,
`talkback`, `phones_vol` (`db`), `output_trim` (`ch`, `db`), et **un param par propriété
matérielle** pour le DSP (lus sur la MOTU ; seuls les EQ d'entrée et de sortie sont écrits) : `input_eq_mode` (`ch`, `band`,
`mode` octet brut), `input_eq_bypass` (`on`), `input_eq_freq` (`hz` entiers), `input_eq_gain`
(`db`), `input_eq_bw` (`octaves` = Q), idem `output_eq_*` (`ch` = **slot** d'EQ 0–11 : 0 Main L-R, 1 inutilisé, 2–9 Line 3–10, 10 Phones L-R, 11 Reverb ; `band` 0–2),
`gate_bypass` / `comp_bypass` (`on` = bypass), `gate_threshold` / `comp_threshold` (`db`),
`gate_attack` / `gate_release` / `comp_attack` / `comp_release` (`ms` entiers), `comp_ratio`
(`ratio`), `comp_makeup` (`gain` linéaire), `reverb_decay` / `reverb_damping` / `reverb_width`
(`value` 0–100), `reverb_predelay` (`ms` 0–100), `reverb_preset` (`preset`), `sample_rate`
(`rate` : `"48000"`…), `clock_source` (`source` : `internal`/`spdif`/`optical`). Chaque message
est idempotent ; plages dans `state::dsp_limits` (provisoires, larges ; miroir TS :
`frontend/src/lib/protocol.ts`,
loi de fader : `frontend/src/lib/fader.ts`, portage exact de `motu::fader`). Le serveur ne renvoie pas un `changed` au client
qui l'a provoqué ; `meters` est limité à 60/s par client (la source en produit ≈ 30/s). Messages entrants ≤ 256 KiB (un fichier de réglages importé fait ≈ 20 Ko). `import_preset` enregistre le JSON reçu (même format qu'un fichier de preset, toute version lisible) sous `<name>.json` puis le rappelle comme `load_preset`.

**Vecteurs de protocole** (`design/vectors/protocol.json`, généré, jamais édité à la main) : un
exemple de chaque `Param`, `Command` et `ServerEvent`, sérialisé par les types Rust eux-mêmes
(`tests/protocol_vectors.rs`, qui refuse de compiler tant qu'une nouvelle variante n'a pas son
exemple), plus l'état obtenu en appliquant tous les `Param` (`after_params`). Côté web,
`frontend/src/lib/protocol.test.ts` vérifie que les commandes et événements typés par
`protocol.ts` sont identiques à ces JSON, que le réducteur traite chaque `Param` et chaque événement,
et qu'il aboutit au même état que le serveur. Un changement de protocole échoue donc d'un côté ou de
l'autre au lieu de dériver. Régénérer : `UPDATE_VECTORS=1 cargo test --test protocol_vectors`, puis
relire le diff. Le futur client iOS peut s'appuyer sur le même fichier.

### 3.6 Table OSC (UDP `:8000`, indices **1-based**)

La table des adresses (arguments, `Param` et conversions) est tenue à un seul endroit :
[README, *OSC quick reference*](../README.md#osc-quick-reference). Les adresses sont celles de
HANDOFF §3.1, plus `/controlroom/phones/vol`, `/output/{n}/trim`, les adresses DSP / réverbération /
horloge, `/mix/main/power` · `/controlroom/phones/power` (`Command::Power`, D29) et `/sync`.
Source de vérité côté code : `src/osc/address.rs` (`parse` et `feedback`, testés aller-retour).

Pont OSC : un pair est enregistré (TTL 10 min, 64 max, **8 nouveaux / 10 s**) dès qu'un message
est accepté, et reçoit un **dump complet** — dumps limités à **1 / s au total** (anti-amplification
UDP) ; `/sync` (sans argument) en redemande un ; bundles imbriqués > 8 niveaux rejetés avant
décodage ; le feedback `changed` va aux cibles
configurées + pairs, **sauf l'émetteur** ; bundles découpés ≤ 8 KiB. Le feedback `power`
(`/mix/main/power`, `/controlroom/phones/power`) va à **tous** les pairs, émetteur compris (le fondu est
l'œuvre du serveur, pas un geste du pair), seulement pour les canaux dont l'état a changé, et fait
partie du dump complet. Non transmis en OSC :
`presets`, `labels`, `meters`, `meter_raw`, `status`, `session`, `speaker_plug`, `speaker_plug_result`, `osc_settings`, `notice`, `error`. `meter_raw` (`{"event":"meter_raw","raw":[255,13,…]}`) porte la trame de meters brute du MOTU (propriété 6000, non décodée), ≈ 30/s (`METER_RAW_INTERVAL` = 33 ms), pour la vue de diagnostic *Meter probe* (`/?probe`) qui sert à établir la table des meters.

`patch` (`{"event":"patch","sources":[46,47,…]}`) porte la table de patch 5010 lue sur la carte (index = destination, valeur = point source ; liste vide = inconnue). Le client MOTU l'accumule (`apply_patch_frame`), le moteur la garde (`Engine.patch`, hors `MotuState` et hors présets), la diffuse à chaque changement, la rejoue après les événements initiaux quand elle est connue et la vide en mode démo. Lecture seule : aucun `Command`, aucun encodeur, pas de `check_writable`. Côté web : `store.patch`, tableau « Patch (5010) » du *Meter probe*, et `outputSourcePoint` (`meterMap.ts`) qui fait suivre aux meters de sortie la source réellement patchée dès que `MK5_PATCH_DEST` (indice de destination par sortie, vide tant qu'il n'est pas lu sur la carte) est renseigné.

### 3.7 Configuration (`config.rs`)

Fichier : `--config` → `$CUEMIX_CONFIG` → `./config.toml` → `/etc/cuemix-web/config.toml` ;
absent = défauts, invalide = erreur, clés inconnues signalées par un avertissement (D15). Surcharges `CUEMIX_HTTP_BIND`,
`CUEMIX_OSC_LISTEN`, `CUEMIX_MOTU_IP`. `throttle_hz = 40` → 25 ms.

`[storage]` : `presets_dir`, `labels_file`, `power_file` (niveaux mémorisés, défaut
`/var/lib/cuemix-web/power.json`) et `speaker_plug_file` (réglages enregistrés depuis l'interface, défaut
`/var/lib/cuemix-web/speaker-plug.json`) — dans le volume Docker `cuemix-data` comme `labels.json`,
git-ignorés (`data/power.json`, `data/speaker-plug.json`). Aussi `osc_file` (réglages OSC enregistrés depuis l'interface, défaut `/var/lib/cuemix-web/osc.json`,
`{"listen":"0.0.0.0:8000","targets":[…]}`) et `update_prefs_file` (interrupteur « pré-versions », défaut `/var/lib/cuemix-web/update-prefs.json`,
`{"show_prerelease":bool}`), git-ignorés aussi (`data/osc.json`, `data/update-prefs.json`).

`osc.json` **remplace** `[network] osc_listen` / `osc_feedback_targets` (et donc `CUEMIX_OSC_LISTEN`) tant qu'il existe ; le supprimer rend la main à `config.toml`.
Illisible, invalide, hors barrière ou impossible à lier au démarrage : avertissement dans le journal, valeurs de `config.toml` utilisées, raison dans `osc_settings.error`.
Seul un `config.toml` dont l'adresse ne se lie pas arrête le serveur. `update-prefs.json` remplace `[update] channel` pour l'interface seulement (jamais lu par root) ; sans fichier,
`channel` (`prerelease`, `pre`, `alpha` ou `beta`) donne la valeur par défaut de l'interrupteur.

`[speaker_plug]` : mêmes champs que `SpeakerPlugSettings` (§3.5) ; défauts `enabled = false`,
`kind = "shelly_rpc"`, `host = ""`, `switch_id = 0`, `username = ""`, pas de `password`, `warmup_ms = 2000`, `off_delay_ms = 300`,
`timeout_ms = 2000`. `speaker-plug.json` est écrit en mode 0600 : il peut contenir le mot de passe de la prise. Si `speaker_plug_file` existe, son contenu **remplace entièrement** cette section.
Des réglages invalides au démarrage (fichier ou section) **ou un `speaker-plug.json` illisible** donnent une
prise **désactivée** (avertissement dans le journal) : on ne revient jamais silencieusement à une autre prise. `config.example.toml` donne un exemple commenté en `192.0.2.10` ; les vraies adresses ne
vont jamais dans Git.

### 3.8 Mises à jour et choix de version (D30)

Trois acteurs, chacun avec ses droits :

* **Racine, minuterie** : `cuemix-update --check --status-file` (toutes les heures) écrit `update-status.json` — champs de base (`installed`, `latest`, `tag`, `channel`,
  `update_available`, `checked_at`, `release_url`) plus `features` (`["pin","check"]` : cet outil sait installer la version demandée, et l'unité `cuemix-update-check-request.path` lance un contrôle à la demande de l'interface), `releases` (au plus 20, plus récentes d'abord, brouillons exclus :
  `{"tag","version","prerelease","published_at"}`), `latest_stable` et `latest_pre` (tag ou `null`). La liste vient de `GET /repos/…/releases?per_page=30`, lue **sans `jq`** (awk sur les clés
  de premier niveau de la sortie indentée de GitHub) ; chaque champ est revalidé avant d'être écrit. Format de liste non reconnu ou API en échec : liste vide, le contrôle n'échoue pas.
  La racine **ne lit pas** `update-prefs.json` (écrit par l'utilisateur web) : une demande vide installe la plus haute version du canal de `config.toml` (précédence semver), et seulement si elle est plus récente que l'installée ; l'interrupteur ne change que ce que propose l'interface (le serveur web calcule le badge à partir de `latest_stable` / `latest_pre`, et l'interface envoie toujours un tag explicite).
  Seules les versions ≥ le **plancher** (`v1.0.1` : `MIN_PIN_VERSION` dans `src/web/update.rs`, `MIN_VERSION` dans `deploy/cuemix-update.sh`, `deploy/min-version` ; la CI vérifie qu'ils sont égaux) figurent dans `releases` côté racine et web :
  une version plus ancienne réintroduirait une faille ou un bug grave corrigé depuis. La dernière release publie son plancher
  (asset `min-version`, lu par `cuemix-update` dans la release que l'API donne comme dernière, 64 octets au plus, `X.Y.Z` strict, signé avec le commentaire `cuemix-web min-version <tag de cette release>`) et le statut le
  recopie dans `min_version` : il ne peut que **relever** le plancher intégré, jamais l'abaisser (le serveur web garde le maximum des deux,
  car le statut est dans un répertoire où l'utilisateur web peut écrire). **Règle** : toute release qui corrige une faille ou un bug grave
  relève le plancher dans les trois fichiers. `cuemix-update` garde le plus haut plancher signé qu'il a vérifié dans `/var/lib/cuemix-update/floor` (répertoire réservé à root) : il s'applique même si une réponse ultérieure en porte un plus bas ou aucun. Les scripts d'installation appliquent le plus haut de `deploy/min-version` et de ce fichier. Un hôte n'a le plancher intégré `v1.0.1` qu'avec le `cuemix-update` de 1.0.1 ; celui de 1.0.0 le lit dans le `min-version` signé sans le garder, ceux de 0.11.0 et antérieurs ignorent ce fichier. `--rollback` remet le binaire conservé sans appliquer le plancher.
* **Serveur web (non privilégié)** : `GET /api/update` renvoie `installed`, `channel`, `enabled`, `version_pinning` (le statut annonce `features` ∋ `pin`), `show_prerelease`, `update_available`,
  `latest` (`{tag,version,prerelease}` : le plus récent de *stable*, ou de *stable + pré-version* si `show_prerelease`, comparé par la précédence semver), `latest_stable`, `latest_pre`, `releases`,
  `status` (brut), `pending`, `pending_version`, `last_result` (`{code,outcome,at,version}`). `POST /api/update` accepte `{"version":"vX.Y.Z"}` : la syntaxe (regex ci-dessous) **et** la présence du tag dans `releases`
  sont vérifiées, la version installée est refusée, et `version_pinning` doit être vrai (sinon **422**, contrôlé avant la liste : on ne retombe jamais en silence sur « la plus récente ») ; une version sous le plancher est refusée (400, « releases older than v1.0.1 cannot be installed… »), pré-versions du plancher comprises. Deux installations acceptées à moins de **30 s** : la seconde reçoit **429**. La demande est écrite dans un fichier temporaire (nom unique) puis
  liée en dur (`link`) sur `update-request` : atomique, et refusée (409) s'il en existe déjà une. Sans corps : fichier vide (la plus récente du canal). `PUT /api/update/prefs` enregistre l'interrupteur.
  `POST /api/update/check` (bouton « Check for updates » à côté du numéro de version) demande un contrôle **tout de suite** : il crée, vide, `update-check-request` à côté du fichier de demande (même écriture atomique) ; l'unité racine `cuemix-update-check-request.path` lance alors le service de contrôle habituel, qui supprime d'abord la demande (`ExecStartPre`) puis écrit le statut. Il faut `features` ∋ `check` dans le statut (sinon **422** : personne ne prendrait la demande), aucun corps (400 sinon), et les mêmes garde-fous que les autres écritures (`Origin`, en-tête, jeton admin, 413). Un seul contrôle accepté par **30 s** (GitHub limite à 60 appels non authentifiés par heure, un contrôle en fait deux) : dans ce délai, la réponse est `200 {"requested":false,"retry_after":N}` et l'interface reprend le dernier statut ; sinon `202 {"requested":true}`. Les deux portent `checked_at` (revalidé) : l'interface relit `GET /api/update` jusqu'à ce qu'il change (`check_pending` faux), 45 s au plus. `GET /api/update` ajoute `check_now` (le bouton n'apparaît que s'il est vrai) et `check_pending`.
  Les écritures exigent l'en-tête `x-cuemix-update` ; corps ≤ 1 KiB. Les quatre routes appliquent aussi la règle `Origin` de `/ws` (403).
* **Racine, demande** : l'unité `.path` lance `cuemix-update --run-request FILE --result-file FILE --status-file FILE`. Le fichier de demande est une **entrée non fiable** (le service web peut y écrire n'importe quoi,
  y compris un lien symbolique) : fichier ordinaire de 64 octets au plus, lu **une seule fois** par `timeout 5 dd iflag=nofollow,nonblock bs=65 count=1` (un lien symbolique ou un FIFO échangé entre le contrôle et la lecture ne peut ni être suivi ni bloquer root), vide (la plus récente du canal) ou **un seul tag** (≥ plancher) `^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$` ; le contenu n'est jamais passé à un
  shell (un seul argument après `--version`) ni recopié dans les journaux ; tout autre contenu est refusé (code 2) sans rien installer, y compris un répertoire posé à la place du fichier (il est supprimé ; de même pour un répertoire posé sur `update-result`, `update-status.json` ou `update-check-request`). Le fichier est supprimé dès qu'il est lu. Une version plus ancienne est
  autorisée (rétrogradation) avec les mêmes garde-fous : sha256, binaire qui annonce la bonne version, contrôle de santé, retour arrière automatique. Le code de sortie va dans `update-result` (`CODE HORODATAGE [TAG]`),
  puis le statut est rafraîchi. `update-status.json` et `update-result` sont **construits dans `/var/lib/cuemix-update`** (répertoire réservé à root, 0700, créé par le script ; refusé s'il est un lien symbolique, n'appartient pas à root ou est inscriptible par d'autres), puis déplacés par `mv -fT` : root ne crée, n'écrit ni ne `chmod` jamais rien dans `/var/lib/cuemix-web` (écrivable par l'utilisateur web, sans bit collant), et un lien symbolique posé sur la destination est **remplacé**, pas suivi (`-T` empêche d'entrer dans un répertoire recréé entre-temps). Une installation en cours est attendue (`--wait-lock`, 60 s) au lieu d'échouer « occupé » ; les deux services ont un `TimeoutStartSec` (contrôle 2 min, installation 15 min).

**Installations existantes** : le programme de mise à jour intégré ne remplace que le **binaire**. `cuemix-update` (script) et les unités `systemd` ne sont poussés que par les scripts d'installation
(`deploy/proxmox-setup.sh --update` côté hôte Proxmox, `deploy/linux-setup.sh --refresh-updater` sur Linux). Tant que ce n'est pas fait, le côté racine reste celui de la version précédente : son statut n'a pas `features`, donc
`version_pinning` est `false` et l'interface masque le choix de version (le bouton *Install* installe la plus récente du canal). De même, sans `features` ∋ `check`, `check_now` est `false` et le bouton de contrôle immédiat est masqué.

## 4. Comportements moteur

* **Découverte** : `[motu].ip` explicite (seul) ; sinon liste ordonnée de candidats — annonce
  UDP JSON sur `:1280` (provisoire, 1,5 s, groupe multicast non documenté) → mDNS (nom
  contenant motu/ultralite **obligatoire**) → voisins ARP `169.254.x.x` sondés en TCP `:1280` ;
  **nos propres adresses sont exclues** ; le client essaie chaque candidat dans l'ordre.
  Un candidat n'est retenu que si la route vers lui sort par `network.motu_interface` ; si ce réglage est
  vide ou ne nomme aucune interface présente, par toute interface sauf celle de la route par défaut
  (`/proc/net/route` ; l'interface de sortie vient d'un `connect` UDP, qui n'émet rien).
* **Lien muet** : après 3 s sans aucun message de la carte, le client envoie un ping WebSocket ; 3 s de
  plus sans rien, et le lien est considéré comme perdu.
* **Option A — matériel prioritaire** : la MOTU pousse **spontanément tout son état** à la
  connexion puis chaque changement. Le client collecte chaque trame jusqu'à **500 ms sans trame
  non-mètre** (les mètres, prop `6000`, défilent en continu), plafond **5 s**, identifie
  l'appareil (`Identified`), décode le dump avec ce layout, puis `Synced` → `Snapshot` à tous. On ne réécrit jamais l'état au matériel à la reconnexion.
* **Données de la carte non fiables** : une adresse découverte (annonce, mDNS, ARP) doit être `169.254.x.x` ;
  seul `[motu].ip` peut désigner une autre adresse. Message WebSocket ≤ 64 KiB ; dump de connexion ≤ 32 768
  trames et 4 MiB (la carte réelle en envoie ≈ 2 500), sinon le lien est coupé. Dimensions bornées : 16 mixes,
  64 entrées de mixer, 16 préamplis (micros ≤ préamplis), 64 × 64 au routage ; textes coupés à 32 octets.
* **Mode démo** : MOTU absente → `Demo`, état en mémoire ; les commandes sont drainées.
  Sur un hôte Proxmox, le lien MOTU doit rester sur le pont isolé : règle `udev` + hook `post-up` + minuteur `systemd` de 30 s (`cuemix-motu-bridge --all`), et NetworkManager (s'il tourne) l'ignore (`NM_UNMANAGED`, `nmcli device set … managed no`) ; sinon ses réactivations détachent le lien et l'application retombe en démo. Voir `docs/HANDOFF.md` §6.1.
* **Throttling** : par paramètre, 1re valeur immédiate puis ≤ 1 / 25 ms, valeurs intermédiaires
  fusionnées, dernière garantie ; puis **cadenceur global ≥ 20 ms entre trames** (y compris les
  params multi-trames et les rafales de rappel) — la MOTU ferme la socket si on écrit trop vite.
* **Statut** : `Connecting` seulement au 1er essai et après une perte de connexion ; `Demo`
  pendant les nouvelles tentatives.

## 5. Chaîne de build & CI

* Ordre **non négociable** : `frontend` (`npm ci && npm run build`) **puis** `cargo build`
  (`rust-embed` sans `allow_missing` : pas de binaire sans UI).
* npm n'exécute jamais les scripts d'installation des paquets (`frontend/.npmrc` :
  `ignore-scripts=true`, et `npm ci --ignore-scripts` en CI) : c'est la voie habituelle d'un paquet
  compromis pour exécuter du code sur la machine de build. Aucun paquet du lock n'en a besoin
  (seul `fsevents`, optionnel et macOS uniquement, en déclare un).
* `.cargo/config.toml` : résolution compatible MSRV 1.85 (`cargo update` choisit des versions compatibles).
* `ci.yml` : frontend → rust (matrice : stable = fmt, clippy `-D warnings`, tests ; 1.85 = `cargo check`) · shell (shellcheck ; portes CI/release : `tests/packaging/workflows.py` ; clés de release : `scripts/check-release-keys.sh`, `tests/release-keys/run.sh` et ses mutations) · gitleaks + RFC1918 · `package` (binaire musl x86_64) → `smoke` (les quatre installations : Docker, `.deb`, `linux-setup.sh`, `proxmox-setup.sh` ; `tests/packaging/run.sh` et ses mutations) · security. « CI passed » dépend de tous ces jobs ; c'est le contrôle requis par le ruleset de `main`.
* `.deb` (`deploy/deb/build.sh`, scripts `deploy/deb/`) : binaire dans `/usr/bin`, unité systemd générée depuis `deploy/cuemix-web.service`, règle udev et helper `deploy/motu-linklocal.sh`, utilisateur `cuemix`. La règle udev (`deploy/99-motu-mk5.rules.template`, commune à toutes les installations) marque le lien du vendeur `07fd` `NM_UNMANAGED` ; elle teste les clés `ENV` d'`usb_id` (vendeur et pilote sont sur des parents différents) et passe `$name` au helper (udev renomme le lien pendant l'événement). Pas de `cuemix-update` ni d'unités de mise à jour : sans fichier de statut, l'UI ne propose pas d'installer. `preinst` refuse une machine installée par `linux-setup.sh`, et réciproquement.
* Docker : `/var/lib/cuemix-web` appartient à `nonroot` (65532) dans l'image, ce dont hérite un volume nommé vide. Le lien MOTU se configure sur l'hôte (`linux-setup.sh --motu-link`).
* `deploy/lib/common.sh` : journalisation, `run` (mode `--dry-run`), nettoyage du répertoire de travail, `install_if_changed` et liste des unités de mise à jour, partagés par `linux-setup.sh` et `proxmox-setup.sh` (exécutés depuis un clone du dépôt). `cuemix-update.sh` reste autonome : il est copié seul sur la machine.
* `security.yml` (appelé par `ci.yml` : un seul run par PR ou fusion ; il garde son déclenchement hebdomadaire et manuel) : `cargo audit` · `npm audit` · dependency-review (PR) · CodeQL ; actions épinglées par SHA de commit.
* `release.yml` : musl x86_64/aarch64/armv7 (`cargo-zigbuild`), `.deb`, GitHub Release, image
  `ghcr.io` amd64/arm64 (distroless `nonroot`). `permissions: {}` par défaut, les jobs qui
  exécutent du code tiers (npm, scripts de build des crates) n'ont que `contents: read` ; seul `publish` a
  `contents: write` et seul `docker` a `packages: write`, après `sign` et `publish` et dans l'environnement `release` ; `persist-credentials: false` partout (le jeton ne reste
  pas dans `.git/config`) ; aucun cache (npm, `rust-cache`, Docker `gha`) dans les builds de release ; `deploy/min-version`
  est publié avec la release (la copie signée par le job `sign`) et doit être ≤ au tag ; l'image Docker
  reprend le binaire des archives de la release. Toutes les actions, y compris celles de GitHub, sont
  épinglées par SHA de commit ; l'archive de gitleaks est vérifiée par sha256 ; l'image de base Docker est
  épinglée par digest ; un lancement manuel (`workflow_dispatch`) sur une branche construit sans rien publier.
* Release en une PR (D35, `docs/RELEASING.md`) : `scripts/bump-version.sh X.Y.Z` met la version dans `Cargo.toml`,
  `Cargo.lock`, `frontend/package.json`, `frontend/package-lock.json` et date la section du CHANGELOG ;
  `scripts/check-version.sh` vérifie qu'elles concordent (CI de chaque PR, job `release-tag` de `ci.yml`, préliminaire de
  `release.yml`). Le job `release-tag` de `ci.yml` (push sur `main` modifiant `Cargo.toml`, après « CI passed », `contents: write` + `actions: write`,
  aucun code tiers) crée le tag annoté `vX.Y.Z` s'il n'existe pas, puis lance `release.yml` sur ce tag par
  `workflow_dispatch` (un tag créé avec `GITHUB_TOKEN` ne déclenche pas d'autre workflow). `release.yml` refuse
  un tag qui a déjà une release (au préliminaire et juste avant la publication).
* Releases signées par minisign (D32, D37) : `cuemix-update` vérifie la signature (clé épinglée, nom de fichier exact)
  avant le sha256 et avant toute extraction. `accepted_keys` rend la clé épinglée (`MINISIGN_PUBKEY`) si elle a la forme d'une
  clé minisign Ed25519, sinon rien. La même fonction est dans `deploy/lib/common.sh` pour `linux-setup.sh` et le script de
  provisionnement Proxmox (qui la reçoit par `declare -f`) ; `tests/release-keys/` applique la même table de cas aux deux et
  la CI compare les deux corps.
* `cuemix-update` n'exécute jamais en root un binaire seulement téléchargé : le contrôle `--version` passe par
  `setpriv` (uid/gid 65534, `--no-new-privs`, environnement vidé ; repli `runuser -u nobody`, sinon refus).
  Seul le membre `cuemix-web` de l'archive est extrait (`--no-same-owner`), et il doit être un fichier ordinaire
  (pas de lien symbolique).

## 6. Sécurité

* Aucun `unwrap`/`expect` en production ; trames et JSON malformés → erreurs, jamais de panique.
* Noms de présets validés (`[A-Za-z0-9 _.-]{1,64}`, pas de `.` initial) : pas de traversée.
* Serveur web : seuls les fichiers embarqués sont servis (`..`, `\`, NUL → `index.html`).
* **Garde d'hôte (anti DNS rebinding)** : avant toute route, l'en-tête `Host` (ou le dernier
  `X-Forwarded-Host` si `trust_forwarded_headers`) doit être une adresse IP, `localhost`, un nom `*.local`,
  `network.mdns_hostname`, ou figurer dans `web.allowed_hosts` / les hôtes de `web.allowed_origins` ; sinon **421**.
  Une page piégée qui fait pointer son propre domaine vers le serveur envoie `Host` = `Origin` = son domaine :
  le contrôle `Origin` seul ne suffit pas. Les noms acceptés sont journalisés au démarrage.
* **Jeton admin (D33, facultatif)** : installations, pré-versions, prise et OSC réservés aux appareils appairés
  quand `[web] admin_token = "auto"` (voir `src/web/admin.rs`).
* **Limites** : boucle d'acceptation propre (`serve`, hyper HTTP/1 + `hyper-util`, déjà tirés par axum ;
  `axum::serve` n'a pas de délai de lecture des en-têtes) : **10 s** pour envoyer les en-têtes (attaque « slowloris »),
  **10 s** pour envoyer le corps (`BODY_TIMEOUT`, compté depuis les en-têtes), **20 s** pour recevoir une réponse
  (`RESPONSE_TIMEOUT`, de la première écriture au tampon vidé ; la connexion est alors fermée) : `web/limits.rs`.
  Pas de plafond HTTP par adresse (derrière un proxy, tous les clients partagent la sienne),
  **256** connexions HTTP servies à la fois (au-delà, la nouvelle connexion est fermée), WebSockets limités à **64**
  au total et **16** par adresse client (503 au-delà ; adresse = `X-Forwarded-For` si `trust_forwarded_headers`),
  **200** présets (nouveau nom refusé au-delà, écrasement toujours permis). Pont OSC : un datagramme dont la source
  n'est pas locale (même barrière que la prise : privée, lien-local, boucle) est ignoré, donc une adresse source
  falsifiée ne fait pas envoyer d'état à un tiers.
* **systemd** : `cuemix-web.service` active `PrivateDevices`, `ProtectProc=invisible`, `ProcSubset=pid`,
  `ProtectClock`, `ProtectHostname`, `ProtectKernelLogs`, `RestrictNamespaces`, `RestrictRealtime`,
  `MemoryDenyWriteExecute`, `SystemCallFilter=@system-service ~@privileged` (EPERM), `RestrictAddressFamilies=AF_INET
  AF_INET6 AF_UNIX AF_NETLINK` (netlink : liste des interfaces pour mDNS et le lien MOTU), `UMask=0077`,
  `MemoryMax=256M`, `TasksMax=256`, `LimitNOFILE=4096` (exposition `systemd-analyze security` : 1,4). Les unités root
  de mise à jour : `ProtectSystem=strict`, écriture limitée à `/usr/local/bin`, `/var/lib/cuemix-web`, `/run`,
  `StateDirectory=cuemix-update` (0700) et un `/tmp` privé. `ReadWritePaths` et `StateDirectory` sont des
  montages distincts : `atomic_publish` crée donc son fichier temporaire dans le répertoire de destination,
  avec `O_EXCL` (`dd conv=excl`, sans réouverture ni `chmod`, mode donné par `umask 022`), puis le renomme.
* **En-têtes de sécurité** sur toutes les réponses : `Content-Security-Policy` (`default-src 'self'`,
  `script-src 'self'`, `style-src 'self' 'unsafe-inline'` pour les directives `style:` de Svelte,
  `connect-src 'self' ws://<hôte> wss://<hôte>`, `frame-ancestors 'none'`, `object-src 'none'`, `base-uri 'none'`,
  `form-action 'none'`), `X-Frame-Options: DENY` (anti clickjacking), `X-Content-Type-Options: nosniff`,
  `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy: same-origin`.
* `/ws` : en-tête `Origin` vérifié (même hôte que `Host`, ou `web.allowed_origins`), sinon 403
  (anti-détournement cross-site) ; envois bornés à 2 s (un client bloqué est déconnecté) ;
  `X-Forwarded-For` : entrée la plus à droite, seulement si `trust_forwarded_headers` (défaut `false`).
* `/api/v1/*` : même contrôle `Origin` que `/ws` ; commandes limitées à `main_vol`, `phones_vol`, `power`,
  `load_preset` ; corps ≤ 16 KiB.
* **Couche de validation des entrées** : tout ce qui entre est vérifié *avant* usage, puis relu
  dans des structures typées, jamais dans un `serde_json::Value` (`deny_unknown_fields` pour les corps
  de mise à jour et les réglages prise/OSC ; les `Command`/`Param` sont typées mais tolèrent les champs en trop).
  `web/body.rs` : taille, `Content-Type: application/json` (si corps), UTF-8, aucun caractère de
  contrôle (hors espaces JSON), puis le parse typé (413/415/400). `/api/v1/command` exige un corps JSON ;
  `POST /api/update` accepte l'absence de corps. `Command::validate()` (`state.rs`) est appelée par
  `/ws`, `/api/v1/command`, le pont OSC (`/preset/load`) **et** à l'entrée de `Engine::on_command` :
  noms de présets, texte d'import ≤ 256 KiB sans NUL, étiquettes (pas de contrôles ni de caractères bidi/
  largeur nulle, couleur `#RRGGBB`), textes de la prise et des réglages OSC. Les nombres des
  `Command::Set` restent contrôlés par `MotuState::apply` (non fini → refus, indice hors plage → refus,
  valeur finie → bornée). Prise : `plug::parse_url` n'accepte que l'ASCII non réservé `-._~/?&=:,+;` et
  `%XX` (≤ 2048), noms d'hôte par étiquettes (≤ 253) ; la requête GET écrite à la main ne peut donc jamais
  contenir CR/LF/espace. OSC : adresse ≤ 128 octets, ≤ 4 arguments, indices et ports en chiffres seulement.
  Fichiers relus (`labels.json`, `power.json`, `osc.json`, `speaker-plug.json`, statut de mise à jour) :
  contenu invalide → ignoré/valeurs par défaut. Limites connues : caractères de contrôle C1 dans le texte
  d'import (rejeté plus loin par le parse du préset) et noms réservés Windows (sans effet sous Linux). Le front reproduit les règles (formulaires), le serveur fait foi.
* **Prise enceintes** : le serveur reçoit une adresse à contacter, donc il est borné — `http://` en GET
  uniquement, sans redirection ni identifiants, délai court, réponse lue sur 8 KiB au plus, et toute
  adresse résolue doit être privée, lien-local ou de bouclage (à l'enregistrement **et** à chaque envoi,
  sur l'adresse vérifiée). Un seul test manuel à la fois. Identifiants facultatifs : envoyés
  seulement après un défi `401` (Digest RFC 7616, Basic pour Shelly Gen1 / Tasmota / URL perso), jamais
  après une redirection ; mot de passe en écriture seule (`speaker-plug.json` en 0600).
* **Accès** : pas de comptes ; le jeton admin facultatif (D33, ci-dessus) réserve installations, prise et
  OSC aux appareils appairés. Sinon, n'exposer que sur un LAN de confiance ou derrière un proxy
  authentifiant.
* Fichiers locaux git-ignorés : `config.toml`, `*.local.toml`, `deploy/*.env`, `.env`, `*.pem`,
  `*.key`, `data/labels.json`, `data/power.json`, `data/speaker-plug.json`, `data/osc.json`, `data/update-prefs.json`, `data/presets/*.json`.
* `.gitleaks.toml` : règles par défaut + RFC1918 ; exemples en `192.0.2.x`/`127.0.0.1`/`169.254.x.x`.

## 7. Journal des décisions

| # | Décision | Raison |
|---|---|---|
| D1 | Loi de fader = loi de puissance `(p/0.75)^K` | Exacte aux 3 ancrages HANDOFF, inversible |
| D2 | `8.24` : arrondi + erreur hors plage | Pas de valeur fausse silencieuse vers le matériel |
| D3 | Un seul type `Param`, bidirectionnel, idempotent | Feedback Web/OSC trivial |
| D4 | 0-based interne/JSON, 1-based OSC | Tableaux JS ; convention TouchOSC/QLab |
| D5 | Clamp des valeurs finies, rejet des non finies / index invalides | Tolérance aux contrôleurs |
| D6 | Code Rust à la racine (HANDOFF §7) | HANDOFF fait foi |
| D7 | Dépendances ajoutées au premier usage | Manifeste propre |
| D8 | **Unités natives MOTU** dans l'état/présets/JSON ; `0..1` seulement en OSC et widget UI | Codec quasi direct, présets = valeurs matérielles ; JSON ne peut pas porter `-inf` dB → gain linéaire pour les mix |
| D9 | `engine` = acteur unique, `Envelope{origin,target}` | Pas de verrou, pas d'écho, réponses ciblées |
| D10 | Sync Option A par fenêtre de silence non-mètre (500 ms, max 5 s) | La MOTU pousse son état sans requête (MOTU-PROTOCOL.md) |
| D11 | Topologie démo 32 entrées mixer / 8 préamplis / 2 micros | Sources motu-mk5-linux (Q2) |
| D12 | Pas d'écho `changed` vers l'émetteur (Web et OSC) | Évite le « tremblement » des faders pendant le geste |
| D13 | Rappel de préset sans trims ni +48V | Sécurité des écoutes et du matériel ; motu-mk5-linux le déconseille |
| D14 | `rust-embed` verrouillé en 8.7.2 dans `Cargo.lock` | ≥ 8.8 tire `sha2 0.11` puis `cpufeatures 0.3` (édition 2024, Rust ≥ 1.85) ; compatible avec la MSRV actuelle (D18), verrou à réévaluer |
| D15 | Compatibilité des données : présets versionnés (`schema_version`, v2, D20), lecture tolérante (`serde(default)`, champs inconnus ignorés), format plus récent refusé clairement ; clés inconnues de `config.toml` = avertissement | Mises à jour et retours arrière sans perte de présets ni démarrage bloqué ; fixtures figées `tests/fixtures/preset-v1.json` et `preset-v2.json` |
| D17 | Version de crate = tag de release (vérifié par `release.yml`) ; tags avec `-` = pré-release (pas de `latest` Docker) | Le contrôle de santé de `cuemix-update` compare la version annoncée par `/api/health` |
| D18 | MSRV **1.85** ; job CI MSRV via `dtolnay/rust-toolchain@master` + `toolchain: "1.85"`, ignoré par Dependabot | tokio 1.54 et toml 1.x exigent 1.85 ; binaires statiques : les utilisateurs ne compilent pas ; conforme à « MSRV 1.80+ » (HANDOFF) |
| D19 | DSP / réverbe / horloge à la forme du matériel : un `Param` **par propriété** (`input_eq_freq`, `comp_makeup`…), pas de blocs entiers | Une trame lue = un param ; pas d'état fantôme côté client pour recomposer un bloc ; codec 1:1 |
| D20 | Présets **schema v2** : migration v0/v1 → v2 dans `presets::parse_preset` (suppression de `channels` et du `reverb` v1, puis `reset_dsp` aux dimensions du préset) ; fixtures figées `preset-v1.json` et `preset-v2.json` | Le DSP des présets v0/v1 (32 tranches, HPF séparé, Q) ne correspond à aucun réglage matériel : rien à convertir honnêtement |
| D21 | Départs/retour de réverbe = paramètres de mix (mix « Reverb », entrée « Reverb ») ; pas de `reverb_send` ni de `return_gain` | C'est ainsi que la MOTU les stocke (dump) |
| D22 | Mode d'EQ = octet brut (`u8`) + noms côté UI ; pas de bypass global d'EQ | Valeurs inconnues conservées ; le matériel n'a qu'un bypass par bande |
| D23 | Encodeurs DSP écrits et testés ; **les EQ d'entrée et de sortie sont actifs** (`props::encode` → `encode_eq_param` ; le slot 1 inutilisé de la sortie n'est jamais écrit ; une règle unique `state::eq_mode_allowed` limite les types de filtre par bande). Compresseur, gate, réverbe et horloge restent dans `props::encode_unverified`, **non branchés** : `is_mapped` faux, rien n'est envoyé | Activation une fonction à la fois après un essai sur la carte |
| D24 | Mises à jour **déclenchées depuis l'UI**, jamais automatiques. Un timer root horaire (`cuemix-update --check --status-file`) écrit le statut ; le bouton *Install* ne fait que créer un fichier de demande que l'unité `.path` root transforme en `cuemix-update` (canal et choix de version : D30) | Le service web reste non-root et sans accès réseau sortant ; seul le dernier release officiel du canal (sha256, santé, retour arrière) peut être installé, et seulement à la demande d'une personne |
| D25 | Meters : trame 6000 brute relayée (`meter_raw`, ≈ 30/s) et décodée **côté client** avec la table du bus de patch du mk5 (`frontend/src/lib/meterMap.ts`), confirmée au *Meter probe* et par la table de CueMix 5 | Le serveur reste agnostique ; d'autres modèles = une autre table |
| D26 | Onglet *Routing* supprimé ; `route` et la matrice restent dans l'état (inertes) pour la compatibilité des présets | La matrice booléenne ne correspond pas au matériel (5010 = une source par sortie) ; les mixes couvrent l'usage |
| D27 | Valeur 1006/1026 = **Q** (0,45-10) et non une largeur en octaves ; le champ garde le nom `bw_oct` pour les présets | Table et UI de CueMix 5 |
| D29 | **Marche/arrêt de Monitor et Phones sur le serveur** (commande `power`, fondu du moteur, niveau mémorisé dans `power.json`), **prise enceintes** (Main : arrêt = fondu → délai → prise éteinte ; marche = prise → échauffement → fondu), et **API HTTP courte** `/api/v1` (`docs/IOS-PLAN.md` §5.1–5.2b). Le navigateur ne fait pas de fondu ; les réglages de la prise viennent de `[speaker_plug]` et du fichier enregistré depuis l'interface ; la requête est un `GET` HTTP écrit à la main sur `TcpStream` (aucune dépendance HTTP ajoutée) et **bornée par une barrière d'adresses locales** | Le niveau mémorisé et le fondu doivent être partagés entre appareils (téléphone, portable, OSC, contrôles iOS, qui ne peuvent pas faire tourner un fondu) ; une prise commandée par le serveur marche depuis n'importe quel client et ne coupe jamais les enceintes à pleine puissance. Compatibilité : `power` / `speaker_plug` / `notice` sont ignorés par un client qui ne les connaît pas ; à la connexion, `power` suit `presets` |
| D30 | **Réglages OSC enregistrés et appliqués en direct** (`osc.json`, commande `set_osc_settings`, événement `osc_settings`) ; **choix de la version à installer** dans l'interface, y compris plus ancienne. Le canal se choisit dans l'UI (`update-prefs.json`, `PUT /api/update/prefs` ; `[update] channel` donne la valeur par défaut). La racine lit le fichier de demande comme **entrée non fiable** (64 octets, regex stricte de tag, aucun passage par un shell, refus sans installation, aucune recopie dans les journaux ; le serveur web, lui, ne l'écrit qu'après avoir vérifié le tag dans la liste du statut). Séparation des droits : le service web reste non privilégié, sans accès réseau sortant, et ne fait qu'écrire trois petits fichiers ; seule la racine télécharge, vérifie le sha256 et remplace le binaire. Les unités et `cuemix-update` ne se mettent pas à jour seuls : un statut sans `features` ∋ `pin` désactive le choix de version | Les réglages OSC se changent depuis la tablette sans éditer `config.toml` ni redémarrer ; revenir à une version antérieure est le seul remède rapide à une régression en séance (rétrogradation garantie par sha256, santé et retour arrière) ; rien de ce que le service web écrit ne peut choisir autre chose qu'un tag publié |
| D31 | **Plancher de version** : ni l'interface ni la racine n'installent une release plus ancienne que la dernière qui corrige une faille ou un bug grave (`v1.0.1`, relevable par l'asset `min-version` de la dernière release) ; seul root, en ligne de commande, peut passer outre (`cuemix-update --version vX --force`, ou `--rollback`, qui remet le binaire conservé quelle que soit sa version). Restreint D30 (« y compris plus ancienne ») | Sans plancher, n'importe quel client du réseau (ou une page piégée) pourrait réinstaller une version vulnérable ; le retour arrière rapide reste possible entre versions saines |
| D32 | **Releases signées (minisign)** (clés : D37) : chaque fichier publié (`.tar.gz`, `.deb`, `min-version`) est signé par un job `sign` séparé, dans l'environnement GitHub protégé `release` (relecteur obligatoire, tags `v*`), qui n'exécute aucun code de build tiers et seul lit `MINISIGN_SECRET_KEY` / `MINISIGN_PASSWORD`. Le commentaire de confiance de chaque signature est `cuemix-web <nom du fichier>` ; le job vérifie tout contre `deploy/minisign.pub` avant publication. `cuemix-update` (clé épinglée `MINISIGN_PUBKEY`, égale à `deploy/minisign.pub`, vérifié par la CI), `linux-setup.sh` et le script de provisionnement Proxmox (clé passée par l'hôte) refusent tout fichier dont la signature est absente, invalide, d'une autre clé ou nomme un autre fichier ; `minisign -V` tourne en root, comme dans les scripts d'installation : son verdict ne vient pas d'un compte partagé. `min-version` non signé : ignoré (plancher intégré). Le sha256 reste vérifié | Le sha256 vient de la même release que le binaire : qui peut modifier une release (jeton volé, dépendance de build compromise) peut modifier les deux. Clé hors des jobs de build, approbation humaine à chaque release ; attestations GitHub écartées (un outil de plus dans le conteneur, dépendance à Sigstore) |
| D33 | **Jeton admin facultatif** (désactivé par défaut) : `[web] admin_token = "auto"` génère un jeton (fichier 0600) et journalise une fois un lien d'appairage ; `cuemix-web --pair-link` le réaffiche (root). Un appareil appairé (cookie `HttpOnly`, `SameSite=Strict`, ou `Authorization: Bearer`) seul peut : installer une release, changer l'interrupteur des pré-versions (`/api/update*` → 401 sinon), `set_speaker_plug`, `test_speaker_plug`, `set_osc_settings` (erreur au seul client sinon). Le droit d'un WebSocket est fixé à l'ouverture ; l'interface rouvre sa connexion après l'appairage. Faders, présets, marche/arrêt restent ouverts. Révocation : supprimer le fichier et redémarrer | Le réseau domestique compte aussi des invités et des objets connectés : ce qui change le logiciel installé ou les cibles réseau du serveur ne doit pas leur être ouvert, sans imposer une connexion à chaque musicien. Le jeton est dans le fragment de l'URL, jamais dans un journal ni un `Referer` |
| D34 | **Gestion des présets depuis l'interface** : `delete_preset`, `rename_preset` (refusé si le nouveau nom existe : rien n'est jamais écrasé ; le préset est réécrit sous le nouveau nom, champ `name` compris, puis l'ancien fichier est supprimé) et `set_preset_in_simple`. La liste des présets masqués dans la vue Simple est dans `<presets_dir>/.simple-view.json` (`{"hidden_in_simple":[…]}`), sans nouvelle clé de configuration ; aucun nom de préset ne peut commencer par `.`, donc ce fichier n'apparaît jamais dans la liste. L'événement `presets` porte `hidden` (sous-ensemble de `names`, absent des serveurs antérieurs) ; supprimer le préset actif efface `active_preset` (le son ne change pas), le renommer suit le nouveau nom ; le drapeau suit un renommage et disparaît avec une suppression | Le foyer ne voit dans la vue Simple que les présets utiles ; un fichier à part garde les présets eux-mêmes inchangés (compatibles avec les versions antérieures et avec l'export/import) |
| D35 | **Release en une PR et une validation** : la PR de version (`scripts/bump-version.sh`) suffit ; sa fusion dans `main` crée le tag `vX.Y.Z` (job `release-tag` de `ci.yml`) et lance `release.yml` sur ce tag. La seule validation manuelle reste l'approbation de l'environnement `release` (relecteur obligatoire, tags `v*` seulement), qui seule donne accès à la clé de signature (D32) ; la fusion de la PR n'est **pas** cette validation | Moins d'étapes (pas de PR de version séparée ni de tag poussé à la main) sans affaiblir D32 : un jeton sans droit d'approbation ou une fusion hâtive ne signe rien. Risque accepté : un compte GitHub volé qui peut pousser un tag `v*` et approuver l'environnement `release` fait signer une release, que les hôtes installeront. Le lancement par `workflow_dispatch` sur le tag garde la règle « tags `v*` » de l'environnement, au lieu de l'ouvrir à `main` ; ni PAT ni GitHub App à stocker |
| D36 | **`tokio-tungstenite` aligné sur celui d'axum** (0.29 pour axum 0.8) : client MOTU et serveur `/ws` partagent la même pile `tungstenite` ; Dependabot ignore `>= 0.30` jusqu'à ce qu'axum suive | 0.30 n'ajoute qu'une vérification côté serveur (inutile pour le client MOTU ; `/ws` passe par la 0.29 d'axum) et une seconde pile `rand`/`sha1`/`digest` (13 crates d'exécution de plus) : binaire plus petit, moins à auditer |
| D37 | **Une clé de release** : `deploy/minisign.pub` (`0C1985ECA5045AF1`) signe toute version à partir de 1.0.0 ; aucune autre clé n'est acceptée, ni celle qui a signé les 0.x, `--force` compris. `min-version` est signé avec le tag de sa release dans le commentaire de confiance, et `cuemix-update` l'ignore si ce tag n'est pas celui de la release que l'API donne comme dernière. De 1.x à 0.x, seul le retour arrière local (`--rollback`) est possible. Aucune variable d'environnement ni option ne change la clé ou les adresses. `cuemix-update` n'étant pas remplacé par une mise à jour, chaque hôte le rafraîchit une fois (`proxmox-setup.sh --update` ou `linux-setup.sh --refresh-updater`) | Une seule clé à garder, et aucune signature d'une autre clé ne peut faire installer quoi que ce soit. Le tag dans le commentaire de `min-version` empêche de servir un plancher signé plus ancien à la place du dernier |
| D38 | **Sans `--version`, jamais de retour en arrière** : `cuemix-update` n'installe que plus récent que l'installé (avec `--pre`, la plus haute version listée, pas la première ; si le binaire installé est illisible, la version annoncée par `/api/health` compte, sauf `--force`) ; les scripts d'installation gardent un binaire installé plus récent que la dernière release ; `proxmox-setup.sh` ne compile `main` (non signé) qu'avec `--from-source` ; les scripts racine s'exécutent avec `umask 022` | Une « dernière » release plus ancienne (republication, jeton volé) ou une réponse 404 ne doit ni rétrograder un hôte ni y faire entrer du code non signé ; un `umask 077` hérité rendait les fichiers illisibles au compte sans privilèges qui les vérifie |

Les numéros D16 et D28 ne sont pas utilisés.

### Application écran d'accueil (iOS)

- `frontend/public/` (copié tel quel dans `dist/`, donc embarqué par `rust-embed`) : `manifest.json` (`display: standalone`, `start_url: "./?simple"`, `scope: "./"`, couleurs `#121214`), icônes 192/512/maskable, `apple-touch-icon.png`, `icon.svg` (favicon). Tout est en URL **relative** (compatible sous-chemin de reverse proxy). Extension `.json` pour un `Content-Type` sûr côté `rust-embed`. Les icônes sont produites par `frontend/scripts/gen-icons.mjs` (Node seul, sans dépendance), qui régénère aussi `icon.svg`.
- Zones sûres : `viewport-fit=cover` + barre d'état `black-translucent` ; `env(safe-area-inset-*)` (repli `0px`, donc bureau inchangé) sur TopBar (haut, côtés), vue Simple et ControlRoom (bas), bandeau hors-ligne, toasts, tiroir DSP.
- `?simple` force la vue Simple pour ce chargement sans l'écrire dans `localStorage` ; priorité : `?simple` > `localStorage` > largeur d'écran. `?embed` seul (réservé à la future vue web de l'app native, où Simple est natif) ouvre la vue Avancée pour ce chargement (non sauvegardée) et masque le bouton Simple/Avancé, le point d'état et la barre d'onglets du bas ; `?embed&simple` ouvre Simple. Logique pure dans `frontend/src/lib/launch.ts`.
- Au retour de veille (`visibilitychange` visible, `pageshow` persisté), `store.reconnectNow()` rouvre la WebSocket immédiatement si elle n'est ni ouverte ni en cours de connexion (une seule tentative à la fois, backoff remis à zéro pour afficher « connexion » et non « hors ligne »). Si la socket paraît ouverte mais que la session est `online`/`demo` (mètres ≈ 30/s) et qu'aucun message n'arrive dans les 2 s suivant le retour au premier plan, elle est détachée sans attendre la fermeture et une nouvelle connexion est ouverte aussitôt. `manifest.json` porte `id: "./"` ; `theme_color` = couleur de la TopBar (`#16181d`), `background_color` = `#121214`.

### Interface : en-tête, démo, toasts

- En-tête : un seul bouton de vue, qui nomme la vue vers laquelle il bascule (« Advanced » en vue Simple, « Simple » en vue Avancée), de largeur fixe (`6.6em`) pour ne jamais bouger ; en vue Simple un espaceur pousse les boutons à droite comme en vue Avancée.
- Mode démo : pastille ambre « Demo » toujours visible (nom accessible « Demo — no MOTU ») ; le rouge reste réservé aux erreurs.
- Toasts : les erreurs (sans `level`) restent jusqu'au toucher, dans une région `role="alert"` ; avis et avertissements disparaissent après 5 s (`toastTimeout`, `frontend/src/lib/ui.ts`).
- L'onglet suit le fragment d'URL aussi après le chargement (`hashchange`, `tabFromHash` dans `ui.ts`).
- Sous 640 px, le panneau Présets est fixé aux deux bords de l'écran ; les cartes de la vue Entrée se partagent chaque ligne.

### Vue Simple

- Courbe des boutons de volume (Monitor, Phones ; vue Simple et vue Sortie) : `volKnobToNorm` / `volKnobFromNorm` (`frontend/src/lib/fader.ts`), c'est-à-dire la loi « trim » des curseurs étirée pour que le plancher (−100 dB) soit au début de l'arc. Vecteurs partagés avec l'app iOS : `design/vectors/volume-knob.json` (vérifiés par vitest). Flèches, molette et lecteur d'écran : pas exact de 1 dB (prop `keyStep` de `Knob.svelte`, avec `curve`).
- Boutons marche/arrêt : pendant un fondu, couleur de l'état visé et barre animée (immobile avec `prefers-reduced-motion`) ; préchauffage de la prise en ambre avec compte à rebours calculé côté client depuis `warmup_ms` des réglages de la prise et l'instant où l'état `warming` arrive. Sous un canal éteint, « returns to −18 dB » vient du champ `return_db` de l'événement `power` (ligne réservée, pour que le bouton ne bouge pas). Tant que le canal est éteint, son bouton rotatif règle ce niveau de retour au lieu du volume (aiguille et arc gris ; commande `set_return_level`, entiers −99..0 dB, ignorée si le canal est allumé ou en fondu d'entrée ; le serveur le garde dans `power.json` même en démo, car c'est un choix explicite, contrairement au niveau mémorisé à l'arrêt). Option « Keep screen on » (verrou d'écran `navigator.wakeLock`, redemandé à chaque retour au premier plan ; par navigateur, désactivée par défaut, `frontend/src/lib/wakelock.ts`).
- Canal éteint : « Off » au lieu du plancher sous le bouton (et dans `aria-valuetext`).
- Présets en vue Simple : ligne « Preset » (préset courant, « ● Modified ») qui ouvre `PresetPicker.svelte` (fenêtre `Dialog`, un bouton Load par préset, seulement les présets absents de `hidden`, voir D34) ; `store.presetsOpen` compte dans `panelOpen`.
- Mètres (`meters.ts`) : graduations à −40/−18/−6 dBFS, repère d'écrêtage rouge mémorisé dès qu'une trame atteint ≈ −0,3 dBFS, effacé d'un toucher sur le mètre (les mètres ne sont pas une surface de glissement du bouton).

### Vue Avancée : disposition

- Téléphones (≤ 640 px) : barre d'onglets en bas (`.bnav` dans `App.svelte`, icônes + libellés, même ordre et mêmes noms que l'app iOS, Q11) ; l'en-tête garde une seule ligne (`TopBar` prop `phoneTabs`). Avec `?embed`, pas de barre du bas : les onglets restent dans l'en-tête et l'app native fournit sa barre.
- Barre Control Room : Monitor et Phones ont chacun un bouton marche/arrêt (commande `power`, état `powerView`) ; sur téléphone, lignes de 40 px et boutons DIM/MONO/A-B/Talkback repliés derrière ⋯. Le niveau principal s'appelle « Monitor » partout ; pas de remise à 0 dB par double-clic sur ce curseur (un volume ne doit jamais sauter vers le haut).
- Mixer : tranches groupées (`frontend/src/lib/mixerGroups.ts` : Mic, Line, S/PDIF, Optical, Computer, Reverb ; blocs numériques et USB seulement pour la disposition à 32 entrées, sinon « Other ») ; graduation dB à côté du fader Monitor, calculée avec `trimDbToPos` et la géométrie du fader.
- Téléphones : toasts sous l'en-tête.

### Thème et tactile

- Toutes les couleurs de l'interface viennent des jetons de `frontend/src/app.css` (dont `--danger-bg`, `--danger-text`, `--row-active`, `--thumb-hi/lo/edge`, `--grid`, `--grid-strong`, `--axis-text`) ; restent en dur les ombres, les couleurs d'étiquette proposées à l'utilisateur et celles des bandes d'EQ (données). Les mètres (canvas) lisent `--field` et `--meter-*`, graduations (`--meter-tick`) et repère d'écrêtage (`--meter-red`) compris (`refreshMeterPalette` dans `meters.ts`).
- Un seul thème, en gris clair : `--text` `#bfc3ca` (9:1 sur une carte) et `--text-dim` `#90959e` (5,3:1) pour le texte, les aiguilles, les repères et les graduations des mètres. Les mètres lisent leurs couleurs une fois au démarrage (`refreshMeterPalette` dans `main.ts`).
- `@media (pointer: coarse)` : cibles d'au moins 44 px de haut dans chaque composant concerné ; la souris garde la disposition dense.

### Captures d'écran (`docs/images/`)

- Prises en mode démo (aucune MOTU, donc mètres vides ; la légende du README le dit) sur un serveur local `127.0.0.1`, avec des présets et libellés d'exemple ; aucune adresse ni nom d'hôte réel ne doit être visible (sinon `.example` / `192.0.2.x`).
- Bureau, vue Avancée, 1400 × 820 : `webui-mixer.png`, `webui-input.png` (recadrée sur les cartes), `webui-output.png` (préset d'EQ Loudness appliqué).
- Téléphone, 390 × 844 à 2× : vue Simple (`simple-phone.png`), Monitor éteint avec « returns to −18 dB » (`simple-phone-off.png` ; en démo le niveau mémorisé à l'arrêt n'est pas gardé, il est fixé par `set_return_level`), liste des présets (`simple-phone-presets.png`), vue Avancée avec la barre d'onglets du bas (`advanced-phone.png`).
- Vue imposée par `localStorage` (`cuemix.view`) dans un navigateur sans tête ; à reprendre à chaque changement visible de l'interface.

## 8. Questions matériel — état

| # | Sujet | Approche | État |
|---|---|---|---|
| Q1 | Encodage des fréquences EQ | Vérifier dans les sources | ✅ `Int32` Hz (props 1004/1024) ; gain/largeur EQ en `8.24` ; HPF = mode de bande 3 ; **lu** depuis le dump (index `ch × 4 + bande` en entrée, `slot × 3 + bande` en sortie) ; **écrit** (EQ d'entrée et de sortie actifs, D23) |
| Q2 | Dimensions | Défauts démo, topologie réelle à la connexion | ✅ comptées dans le dump de connexion (`motu::identify`) ; défauts D11 confirmés sur un mk5 |
| Q3 | Table `prop_id` | Depuis motu-mk5-linux, puis la table de CueMix 5 (`dev.js`) | ✅ table complète connue (id, type, sens ; voir MOTU-PROTOCOL.md). **Lus et écrits** : gain/phase préamplis (8), pad/48V (2), main (vérifié sur carte), casque, trims de sortie (10, ordre des DAC), mono, talkback, matrice de mix 1016–1019 (`bus × 32 + entrée`, `motu::identify::encode_mix`), format optique 5006. **Mesurés** : meters 6000 (D25). **Lus et écrits** : EQ d'entrée 1002–1006 (8 × 4), EQ de sortie 1022–1026 (12 × 3). **Lus seulement** (encodeurs non actifs, D23) : gate 1007–1010, compresseur 1011–1015 + 1021, réverbe 1030–1034, horloge 10/11. **Connus, non implémentés** : routage 5010 (D26), A/B 5015–5017, talkback 5026–5031, loopback 5014 ; DIM absent du matériel |
| Q4 | Volumes en gain linéaire `8.24` | Gain linéaire | 🟡 non confirmé ; seul indice : seuil de gate « 1 = 0 dB » |

À vérifier **sur le matériel** (bloquant pour l'écriture des faders de mix) :
1. Ordre d'index des props 1016–1019 : `bus × 32 + entrée` déduit du dump (lecture) ; à confirmer par une écriture avant d'activer l'écriture des faders.
2. Chemin WebSocket selon firmware (`/` ou `/<serial>`, port 1280 ou 1281).
3. Format des trames de mètres (prop 6000) ; valeur trim 100 = −100 dB ou −inf.
