# Labo bracelet : commandes de lecture et R-R en mouvement

Écran : **Indicateurs → Labo bracelet** (`GooseSwift/StrapLab.swift`). Les résultats sont écrits dans
`Documents/strap_lab/*.json` et copiés aussitôt dans le dossier de données whoop-lab (iCloud Drive, celui de
l'export brut), sous `strap_lab/`.

## Pilote automatique : rien à faire

- **Lecture** : lancée seule une fois par révision du labo (`labRevision`), de 8 h à 22 h, quand le bracelet est
  connecté, sans synchronisation ni séance en cours. Interrompue (bracelet perdu), elle reprend plus tard.
- **R-R en mouvement** : une mesure d'une minute par levier, pendant le mouvement réel. Pendant une séance
  enregistrée, le flux FC est déjà allumé ; sinon, de 8 h à 22 h, une sonde IMU de 12 s toutes les 15 min
  vérifie que le bras bouge. Trois mesures valides (≥ 30 s de mouvement mesuré) par levier, témoin compris ;
  les leviers réversibles d'abord, puis les écritures de config (une clé à la fois, restaurée et relue ;
  plus aucune écriture après un échec de restauration). Fichier cumulé `rr-motion-auto.json`.
- **Conclusion** : un levier qui donne ≥ 15 R-R par minute de mouvement et ≥ 3 fois le témoin est **adopté** :
  il s'allume et s'éteint avec chaque capture FC en mouvement (séances, marches). Résumé
  `rr-motion-summary-<date>.json`.
- **Mac** (`Scripts/renew-ios-app.sh`, toutes les minutes via launchd) : les nouveaux commits de la branche
  sont compilés puis installés (USB ou Wi-Fi) ; un commit qui ne compile pas est annulé et l'app gardée.
- **GitHub Actions** (`.github/workflows/ios-build.yml`) : compile l'app sans signature à chaque PR.

## Campagne de lecture (`read-<date>.json`)

Ne modifie rien sur le bracelet.

1. Commandes simples jamais essayées ou mal connues : 1, 2, 7, 11, 26, 35, 40, 42, 44, 67, 76, 80, 84, 98, 132,
   141, 145, 151, chacune sans données puis avec `[1]`.
2. 132 avec `[1, k]` pour k = 0…7 (lecture indexée).
3. 121 (configuration) et 128 (drapeaux) : formes de charge utile (vide, `[1]`, `[1,0]`, 32 zéros, `[1]`+zéros,
   `[1]`+0xff), puis 64 noms de clés candidats, chacun en ASCII complété de zéros et en SHA-256, précédés de la
   révision `01`.
4. Les clés qui répondent SUCCESS sont gardées (`UserDefaults` `strapLab.keys`) pour le labo R-R.

Chaque réponse garde : commande, charge utile, statut (réponse / délai), code résultat
(0 échec, 1 succès, 2 en attente, 3 non supportée), corps en hexadécimal et en ASCII, durée.

## R-R en mouvement (`rr-motion-<date>.json`)

Le micrologiciel n'envoie aucun R-R quand le poignet bouge. Le labo essaie chaque levier réversible, mesure
15 s immobile puis 40 s en bougeant les bras, compte les R-R reçus (paquet 40, profil HR générique) et le
mouvement réel (écart type de l'accéléromètre R21, seuil 0,05 g), puis éteint le levier.

| Levier | Allumer | Éteindre |
| --- | --- | --- |
| témoin (début et fin) | – | – |
| flux R10/R11 | 63 `[1,1]` | 63 `[1,0]` |
| flux R7 | 16 `[1,1]` | 16 `[1,0]` |
| données brutes | 81 `[1]` | 82 `[1]` |
| labrador (filtré + brut) | 124 et 139 `[1,1]` | `[1,0]` |
| clé de config trouvée (option « Écritures critiques ») | 119/120 `[1]`+clé+valeur inversée | valeur d'origine, puis relecture |

Une écriture critique non restaurée est signalée « ATTENTION … non restauré » dans le journal et le fichier.
Exclus volontairement : réécriture du micrologiciel (DFU), `set/force_dp_type`, `force_trim` : pas d'image du
micrologiciel, risque de bloquer le capteur optique. En dernier recours, un redémarrage (29) remet l'état.

Le profil HR générique 0x2A37 (cmd 14) n'est plus essayé : allumé pendant 4 sorties et une séance de
musculation (1er–5 déc.), il n'a donné aucun R-R en mouvement (docs/SENSOR_TESTS.md).

Un levier est jugé utile si `rr` en mouvement > 0 avec `moving_frames` élevé, alors que le témoin donne 0.

## Pendant les séances, et R-R optique (8 déc. 2026)

- **Le labo n'avait jamais mesuré en mouvement.** La fenêtre « en mouvement » n'était ouverte que par l'ancienne
  capture manuelle. Elle s'ouvre maintenant aussi pendant une séance de sport (`active` ou `ending`). Pendant une
  séance, les flux de sport restent allumés : le labo ne teste que les leviers qui ne les coupent pas. Le profil HR
  générique (cmd 14) n'est plus essayé (0 R-R en mouvement sur 4 runs et une séance de force, voir SENSOR_TESTS.md).
- **Constat sur les 5 runs depuis le 1er déc. :** 0 R-R en mouvement, ni par le paquet 40 ni par le profil 0x2A37.
  La campagne de lecture est complète (aucune clé de configuration trouvée). Le blocage est dans le micrologiciel.
- **Contournement : les battements sont recalculés depuis le signal optique.** Pendant une séance, l'app allume le flux
  optique brut (107 et 108 `[1,1]`, trames de 2140 octets, 25 échantillons/s par canal), stocké dans `sport_optical`
  (7 jours pour les séances, 2 jours sinon). À l'arrêt, l'ordre est 108, 107, 106, puis 3.
  `sport/ppg_motion.rs` prend le canal vert, retire le mouvement par régression sur l'accéléromètre (3 axes et leurs
  dérivées, fenêtres de 8 s, décalage cherché sur ±1 s), puis repère chaque battement sur la pente maximale, guidé par
  la FC. Le résultat va dans `physio.rr_optical` : couverture, battements, RMSSD après contrôle qualité.
- **Précision.** C'est un signal optique, pas un ECG. Sur la marche du 12 nov., la couverture va de 40 à 95 % et le
  placement des battements est bruité de quelques dizaines de ms. Le RMSSD au repos est plus haut que celui du bracelet
  (62–75 contre 55 ms). Il est utilisable pour la FC battement par battement et les tendances, pas pour une VFC fine
  pendant l'effort.
- **Sélection par fenêtre (9 déc. 2026).** Six candidats par fenêtre de 8 s (pas de 4 s) : vert A (LED 1 → PD3), vert
  B (LED 4 → PD4), A+B, chacun brut ou nettoyé par régression sur l'accéléromètre **et** le gyroscope. On garde celui
  dont la part spectrale autour de la FC du bracelet (et de son harmonique) est la plus forte, normalisé, puis recollé
  par recouvrement triangulaire. Le nettoyage n'est appliqué que quand il aide : appliqué partout, il dégradait les
  passages immobiles. Le canal IR de contact (bloc 4) n'est **pas** utilisé comme régresseur : il porte lui aussi le
  pouls et le retirait (battements plausibles à l'arrêt : 59 → 41 %). Rejeu du 12 nov. : 51 à 95 % de couverture par
  minute. `physio.rr_optical.cleaned_windows_pct` donne la part des fenêtres où un candidat nettoyé a gagné.
