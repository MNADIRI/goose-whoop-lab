# Tests capteurs : inventaire, données et conclusions (8 déc. 2026)

Données relues : l'export brut du téléphone dans whoop-lab (`raw/`, 6 581 fichiers, 2 841 940 trames du 9 nov. 21 h au
7 déc. 13 h 14, heure de Paris), soit 2 335 684 secondes R18 et 27 nuits, plus les 30 séances de `sport/`. Les analyses
ont été faites en lecture seule, avec `lab/import_raw.py` et les décodeurs de `lab/whoop5`.

**L'export s'est arrêté le 7 déc. à 13 h 14** (aucun fichier depuis) : rien n'est encore arrivé du labo bracelet
(PR 7), qui n'écrit dans whoop-lab que depuis la PR 8 (8 déc.).

## Inventaire

| Test | Code | Données | État |
|---|---|---|---|
| Session capteurs guidée (12 nov.) | `SensorSession` (retiré le 14 nov.) | 1 987 trames | conclu : docs/SENSORS.md |
| Test optique R20 direct et historique (10 et 12 nov.) | commandes 107, 108, 153, 154 | 1 745 trames R20 historiques, 950 en direct | conclu : docs/OPTICAL.md |
| Lectures AFE 40, 42, 44 (17 nov.) | | réponse 3 (non supporté) | conclu |
| R10/R11 en direct (63) | | réponse 3 aux 13 essais (9 nov. → 3 déc.) | conclu : refusé sous cette forme |
| Mode optique de nuit bloqué par le flux FC en direct (audit du 11 nov.) | correctif `SmartWake.swift` | 27 nuits | **confirmé**, voir SpO₂ |
| Fenêtres optiques de nuit, 4 nuits (17–20 nov.) | `NightOptics.swift`, `night_optics.rs` | 26 réponses à 153 la nuit 1, **aucune commande la nuit 3** | **incomplet** : pas encore relancé |
| Profil cardio standard 0x2A37 pendant les séances (2 déc.) | `Sport.swift`, cmd 14 | 80 réponses OK, 4 sorties, 1 musculation | **conclu : inutile**, désactivé |
| 2 min immobile après « Terminer » (2 déc.) | `FormeSessionViews.swift`, `sport/metrics.rs` | 4 sorties | **défaut trouvé**, corrigé |
| VFC et perfusion par l'onde de pouls (27 nov.) | `ppg.rs` | | conclu : r = 0,90 avec les R-R |
| SpO₂ du bracelet (octet 82) | `spo2_summary` | 404 fenêtres valides | filtre qualité ajouté |
| Cadence (`cadence_raw`) et FC de repos du firmware | | 1 947 min de marche/course, 27 nuits | validés |
| Labo bracelet : lectures + R-R en mouvement (7 déc.) | `StrapLab.swift` | pas encore exporté | en attente |
| Flux optique continu la nuit (21 h → 10 h), 14 nuits, demande du 9 déc. | `NightOptics.swift` | à partir du 9 déc. au soir | en cours |
| Campagne ECG / AFE : lectures 40/42/44, clés ECG, bascules 124/125/139 (9 déc.) | `StrapLab.swift` | automatique, de jour | en attente du bracelet |
| Écriture optique 39/41/43 avec retour, balayage des commandes inconnues (9 déc.) | `StrapLab.swift` | automatique, de jour, après une synchro | en attente du bracelet |

## Conclusions

**1. SpO₂ du bracelet.** Médiane par nuit 96–99 % sur les 27 nuits. Les fenêtres propres varient de 2 points en médiane
(p90 : 6). Les seules fenêtres basses groupées (76–91 %) sont celles de la nuit du 10 au 11 nov., la nuit où le flux FC en
direct a empêché la configuration optique de nuit : après le correctif, aucune autre série basse. Les 7 fenêtres basses
suivantes sont toutes isolées entre des voisines à 95–100 %, et 4 d'entre elles s'étalent sur 9 à 15 points ou ont lieu
bras en mouvement. **Changement** : une fenêtre étalée sur plus de 8 points est écartée, une fenêtre basse isolée est
mise à part (`isolated_low`) et ne compte plus dans la médiane, le minimum, les fenêtres sous 95/90 % et les
désaturations descriptives (analyse v18). L'écran l'indique.

**2. R-R en mouvement.** Aucune voie ne donne de R-R quand on bouge : 0,0 % des battements pendant les sorties du 1er,
3, 4 et 5 déc., avec ou sans le profil cardio standard, en direct comme dans l'historique. Sur tout l'historique éveillé :
R-R présents dans 63 % des secondes sous 0,02 g d'accélération dynamique, 22 % à 0,05–0,1 g, 2 % à 0,2–0,5 g, 0,0 % dans
les classes marche et course du bracelet. **Changement** : profil cardio standard désactivé par défaut et retiré des
leviers du labo. Pour la VFC à l'effort (DFA-α1, seuil aérobie), une ceinture ECG reste la seule voie fiable.

**3. VFC de récupération.** Les sorties n'en avaient jamais : le flux direct s'arrête à « Terminer », et le calcul ne
lisait que lui. L'historique du bracelet avait pourtant 29–45 % des battements entre 30 et 180 s après l'arrêt (3 et
4 déc.). **Changement** : les R-R de l'historique comblent les secondes sans R-R en direct (sans doublon), et la fenêtre
de 2 min est la première qui contient assez de battements, jusqu'à 8 min après l'arrêt (`rmssd_recovery_from_s`).
La séance est réanalysée une seconde fois quand ses 10 premières minutes sont synchronisées (moteur sport-6).

**4. Fenêtres optiques de nuit.** La seule nuit « avec » qui a envoyé des commandes (17 nov.) n'a envoyé que le drapeau
d'enregistrement, qui seul n'enregistre rien ; la nuit du 19 nov. n'a rien envoyé, et aucune trame R20 n'est arrivée
la nuit jusqu'au 7 déc. On ne sait donc toujours pas si le bracelet échantillonne sa paire rouge + infrarouge pendant
sa mesure SpO₂. **Changement** : 2e série de 4 nuits (avec, sans, avec, sans) à partir de la soirée suivant
l'installation, commandes 107 + 153, mêmes sécurités ; la raison de chaque plan est maintenant journalisée.

**5. Cadence.** Validée contre le compteur de pas du bracelet : pas/min = 12 000 / `cadence_raw`, erreur moyenne
1,9 pas/min (marche : 111 → 107 pas/min, course : 82 → 146 pas/min). C'est la formule déjà utilisée par l'app.

**6. « FC de repos » du firmware** (octet haut de `rr_adjacent`) : c'est la médiane de la FC du sommeil (r = 0,99, écart
−0,1 ± 0,4 bpm), 5,6 bpm au-dessus de notre minimum sur 5 min. Redondant : rien à brancher.

## Reste à faire

- Relire `strap_lab/` (lectures, R-R en mouvement, `ecg-afe`) et les trames R20 de nuit dès que l'export reprend.
- Flux optique de nuit, 3e série (9 déc., « jamais arrêté ni pendant la nuit ni pendant les séances ») :
  - 107 + 153 (et 108 en mode B) allumés de 21 h à 10 h, renvoyés toutes les 5 min, une fenêtre « continuous » par
    nuit dans le journal ; plus de nuit de référence ni de seuil de batterie.
  - Tout arrêt de 107/153 la nuit, et de 107/108/153 pendant une séance, est refusé dans
    `writeSensorStreamCommands` et dans le labo bracelet (`optical.off.kept_on` dans le journal), quel que soit
    l'émetteur : fin de séance, garde de nuit, arrêt manuel.
  - L'arrêt vient de `NightOptics` après 10 h, et jamais pendant une séance.
- SpO₂ absolue : une nuit avec un oxymètre de doigt.
