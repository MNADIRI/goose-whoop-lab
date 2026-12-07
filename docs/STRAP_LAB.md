# Labo bracelet : commandes de lecture et R-R en mouvement

Écran : **Indicateurs → Labo bracelet** (`GooseSwift/StrapLab.swift`). Les résultats sont écrits dans
`Documents/strap_lab/*.json` et se partagent depuis l'écran.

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
| profil HR générique 0x2A37 | 14 `[1]` | 14 `[0]` |
| flux R10/R11 | 63 `[1,1]` | 63 `[1,0]` |
| flux R7 | 16 `[1,1]` | 16 `[1,0]` |
| données brutes | 81 `[1]` | 82 `[1]` |
| labrador (filtré + brut) | 124 et 139 `[1,1]` | `[1,0]` |
| clé de config trouvée (option « Écritures critiques ») | 119/120 `[1]`+clé+valeur inversée | valeur d'origine, puis relecture |

Une écriture critique non restaurée est signalée « ATTENTION … non restauré » dans le journal et le fichier.
Exclus volontairement : réécriture du micrologiciel (DFU), `set/force_dp_type`, `force_trim` : pas d'image du
micrologiciel, risque de bloquer le capteur optique. En dernier recours, un redémarrage (29) remet l'état.

Un levier est jugé utile si `rr` en mouvement > 0 avec `moving_frames` élevé, alors que le témoin donne 0.
