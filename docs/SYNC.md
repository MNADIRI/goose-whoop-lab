# History sync

## How it works

The strap records everything in flash pages (R18 every second, events, R26, R20…). A sync is:

1. `GET_DATA_RANGE` (34) → pointers, as u32 words from body offset 1:
   `[w0, read, newest, acked, tag, …]`. Healthy: `read == acked`.
2. `SEND_HISTORICAL_DATA` (22) → the strap streams pages: `HistoryStart`, ~45 packets, `HistoryEnd`.
3. After each `HistoryEnd` the app sends `HISTORICAL_DATA_RESULT` (23) `01 <page u32> <tag u32>`;
   the strap answers with the next page, then `HistoryComplete`.

Syncs run every 5 min while connected (`WhoopLabAutoExport`), every 60 s during a sport watch,
every 45-300 s around a Smart Wake window, and on foreground when the data is over 3 min old.

Throughput (20 Nov, 10.5 h backlog): 40 862 packets in 7 min, 900 pages of ~45 packets,
0.32 s per page, 38 ms between pages, i.e. about 40 s per hour of data. A 5 min sync in the
background takes ~35 s (the strap sends ~10 packets/s on a relaxed connection).

## The stuck transfer (13 Nov, 19→20 Nov)

| night | start | end | failures | ended by |
|---|---|---|---|---|
| 12→13 Nov | 00:17 | 09:34 | 52 | strap, by itself |
| 17 Nov | 11:41 | 12:58 | 79 | app relaunch |
| 19→20 Nov | 23:42 | 10:34 | 632 | app relaunch (new notifications + hello) |

Signature: `GET_DATA_RANGE` is answered (or times out for a few minutes), `SEND_HISTORICAL_DATA`
is answered SUCCESS, then at most a `HistoryStart` and nothing; `read = acked + 1` and stays there
while `newest` keeps growing. On 19 Nov it began 4 s after a `HistoryComplete`, when a sport watch
asked for a new sync immediately. The old code retried every minute for ten hours: no data, the
phone (already at 20 %, Low Power Mode) fell to 1 %, and the whole night arrived at 10:34.

## Recovery (from 20 Nov)

`GooseBLEClient+SyncRecovery.swift`, by failures in a row (repeating every 8):

1. retry in 20 s
2. re-acknowledge the page the strap holds as acknowledged (`01 <acked> <tag>`, idempotent)
3. fresh session: WHOOP notifications off/on + client hello
4. reconnect (the sync runs as soon as the link is ready)
5. to 8: retries spaced 2 / 5 / 10 / 10 min

Periodic callers wait during the back-off (`canStartPeriodicSync`) and never start a sync less
than 15 s after the previous one. Back in the foreground, a failing strap gets a fresh session and
a sync at once. Each recovery is logged as `historical_sync.recovered … steps=…`, which tells
which step clears the strap the next time it happens.

## Diagnostic log

`Documents/GooseSwift/goose-ble-live.log` is written in 64 KB / 5 s batches through one open
handle (it used to open, write, fsync and close per line, which drew an iOS `diskwrites_resource`
report) and rotates at 16 MB to `goose-ble-live.prev.log`. A device copy stops at 40 MB, so the
old unbounded file could no longer be read.

## Background CPU, memory and writes (20 Nov)

Measured on the iPhone, app in the background, phone locked, 6 min with two syncs:

| | before | after |
|---|---|---|
| CPU | 8.2 s / 330 s, killed at 90 % for 53 s (11:03) | 3.4 s / 360 s (~1 %) |
| memory footprint | 390-667 MB (largest process in jetsam events) | 62-75 MB |
| writes per sync (~370 packets) | ~10 MB (1.07 GB in 296 s for the morning backlog) | ~0.2 MB |

What changed:
- the recovery rollup read R18 by `json_extract` over every decoded frame, once per baseline
  night (48 s of CPU that continued into the background): it reads `whoop5_r18` by `ts` now;
- analysis requests are interruptible: their SQLite queries stop when the app reports the
  background (`app.set_background`, `Rust/core/src/interrupt.rs`); ingest is never interrupted;
- windowed decoded-frame reads use two new indexes (`raw_evidence(captured_at)`,
  `decoded_frames(evidence_id)`) instead of a full scan and an on-disk sort of every row, and the
  window is cached 60 s while no frame arrives (about ten reports read it per refresh);
- the R18 re-parse runs once; the schema migration once per file and process;
- frames are committed in 1 s batches (one transaction per frame before);
- the heart-rate / HRV series files (10 + 2 MB) are rewritten every 30 min instead of 5, the prune
  no longer scans or shifts 100k samples per beat, the resting-HR window is sorted once a minute;
- the SwiftUI tree is replaced by an empty view 3 s after going to the background (live values kept
  re-rendering the Today screen); the sport engine runs every 2 min when idle in the background.

## Foreground metrics refresh (20 Nov)

The packet-derived inputs refresh (19 bridge requests) logs its time and the memory each step adds
(`health.packet_inputs run … memory: …` in the live log). On the iPhone:

| | before | after |
|---|---|---|
| duration | 26.1 s | 13.8 s |
| peak footprint | 1 398 MB (vital events +861 MB, heart rate +273 MB) | 370 MB |

- the vital-event report kept two inputs per R18 second (~90k objects): the lists now hold the
  latest 256 plus every resolved and verified input, with counts, flags and signals computed over
  all of them (`VitalInputSummary`);
- the decoded window and the capture correlation are shared (`Arc`) between the reports of a run
  and dropped when it ends (`cache.clear`);
- arrays over 200 entries are cut to their first and last 50 before crossing the bridge (the app
  reads counts, the first feature and short daily lists);
- the heart-rate feature report, read by no screen, is no longer requested;
- the refresh after a sync runs at most every 15 min (was 5).

The first sync after a launch still writes ~10-15 MB (catch-up work run once per launch); later
background syncs ~0.2 MB.

## Bluetooth switched off (21 Nov)

iOS reports no disconnect when Bluetooth is turned off: the old peripheral handle stayed set and
the `poweredOn` handler only reconnected when it was nil. Bluetooth was off 13:25-13:44, nothing
reconnected until the app was reopened at 17:11 (3 h 45 of history then came in one burst). The
handler now reconnects whenever the strap is not connected, with a sync once ready.

## Synchro différée : bracelet à plat, app fermée ou expirée (1er déc.)

**Ce qui s'est passé du 29 nov. au 1er déc.** La signature gratuite de l'app a expiré le 29 nov. : iOS a refusé de la
rouvrir pendant 39 h. Le bracelet a tout gardé :
- il garde environ **3 semaines** d'historique (131 072 pages, environ 250 pages par heure) ;
- après la réinstallation, une seule synchro a ramené 146 234 paquets (9 679 pages) en 17 min, en arrière-plan.

Les écrans sont pourtant restés sur le 29 jusqu'à l'ouverture de l'app : l'analyse ne tournait qu'au premier plan.

**Corrections**
- **Rattrapage visible.** `GET_DATA_RANGE` donne le retard en pages (environ 15 paquets par page). À partir d'une heure
  de retard, l'en-tête affiche « Rattrapage N % » au lieu de « Synchro… » (`historicalBacklogPackets`).
- **Écritures groupées.** Pendant un rattrapage, la file d'écriture passe à des lots de 1 024 lignes, attend jusqu'à 2 s
  qu'ils se remplissent et accepte 8 192 lignes en attente. Le 1er déc., des lots de 128 lignes environ chaque seconde
  avaient écrit 1,07 Go en 4 min (rapport iOS `diskwrites_resource`).
- **Analyse en arrière-plan.** Si un rattrapage d'au moins une heure finit app fermée, une tâche de fond
  (`com.marwannadiri.goose.analysis`, sans limite de CPU) relance l'analyse avant la prochaine ouverture.
- **Analyse protégée.** Une analyse lancée au premier plan demande un délai d'arrière-plan si on quitte l'app ; un échec
  se relance seul une minute plus tard.
- **Message à l'écran.** L'écran Aujourd'hui affiche « Mise à jour de tes données depuis le … » pendant une analyse qui
  rattrape plus de 2 h.
- **Journal.** `whoop_lab analysis` (durée, jours, date des dernières données) et `app.signing` (expiration) sont écrits
  dans le journal.

## Signature de 7 jours (compte Apple gratuit)

- **Avertissement.** L'app lit l'expiration de son profil (`embedded.mobileprovision`). L'écran Aujourd'hui prévient
  3 jours avant.
- **Renouvellement depuis le Mac.** `Scripts/renew-ios-app.sh` recompile et réinstalle par-dessus l'app, sans toucher aux
  données, quand il reste moins de 3 jours et que l'iPhone est joignable. Renouveler avant l'expiration évite de devoir
  ré-approuver le développeur sur l'iPhone. Le lancer toutes les 3 h avec `Scripts/com.marwannadiri.goose.renew.plist`
  (launchd).
- **Limites.** Il faut le Mac allumé, l'iPhone joignable et Xcode connecté à l'identifiant Apple (il s'est déconnecté
  deux fois). Seul le programme développeur payant (profils d'un an, ou TestFlight avec builds de 90 jours) supprime la
  contrainte.

## Analyse continue et ouverture lente (5 déc.)

**Constat (journal du 4→5 déc.)**
- La synchro avec le bracelet a tourné toute la nuit, toutes les 10 min, en 8 à 14 s chacune.
- L'analyse, elle, n'a pas tourné entre 21:00 et l'ouverture de 09:49. Nuit, écrans et widget sont donc restés sur
  la veille.
- À l'ouverture :
  - l'analyse a d'abord échoué sur « database is locked » ;
  - elle a ensuite été relancée 5 à 6 fois en 2 min (3 à 11 s chacune) ;
  - le rafraîchissement des entrées techniques a tourné en parallèle : 15 à 40 s, dont
    `recovery_sensor_daily_rollup` 13 à 17 s.

**Corrections**
- **Analyse en arrière-plan après chaque synchro.**
  - Fréquence : toutes les 15 min de 04:00 à 12:00 (la nuit est prête au réveil), toutes les 45 min le reste du temps.
  - Jamais sous 10 % de batterie hors charge.
  - L'app reste éveillée 8 s de plus pour que le widget soit reconstruit à partir de la nouvelle analyse.
  - `refreshInBackgroundIfDue` ; le gros rattrapage garde aussi sa tâche de fond.
- **Verrous de la base.** L'ingestion des trames, la copie R18 et la note RPE prennent le verrou d'écriture d'emblée
  (`BEGIN IMMEDIATE`). Une transaction lancée en lecture puis passée en écriture échouait aussitôt quand la synchro
  venait d'écrire : désormais elle attend (5 s au plus).
- **Ouverture.**
  - L'analyse n'est relancée que si la dernière date de plus de 2 min.
  - Les demandes qui arrivent pendant une analyse sont regroupées en une seule relance.
  - Les entrées techniques (paquets) ne tournent plus à chaque ouverture : seuls les écrans techniques les
    utilisent, et ils les rafraîchissent eux-mêmes.
