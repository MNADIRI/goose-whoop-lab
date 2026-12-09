# Optique WHOOP 5.0 : ce qu'on reçoit et ce qu'on peut en tirer

Mesures du 10 novembre (firmware 50.38.1) : 59 rafales R26 de la nuit, et 1 513 s de R20 lors du test optique
(749 s en direct et 764 s en historique, récupérées dans l'export iCloud).

## Flux disponibles

| Flux | Activation | Contenu | Couverture |
|---|---|---|---|
| R26 (paquet 47) | par défaut | 1 voie, 25 échantillons par seconde, longueur d'onde inconnue | rafales de 40 s toutes les 20 min environ (3–4 % de la nuit) |
| R20 historique (paquet 47) | `TOGGLE_PERSISTENT_R20` (153) | 5 blocs × 2 voies, 25 échantillons par seconde et par voie active, réglages LED et détecteur | continu tant que c'est activé |
| R20 direct (paquet 43) | `ENABLE_OPTICAL_DATA` (107) + `TOGGLE_OPTICAL_MODE` (108) | même format, 1 trame par seconde, environ 1 s de retard | continu tant que c'est activé |

Rôle des blocs observé sur le segment immobile (127 s, FC du bracelet 53 bpm) :

| Bloc | LED (source / courant) | Détecteur | AC/DC | Pouls | Lecture |
|---|---|---|---|---|---|
| 0 A / B | 1 / 3 350 et 4 / 6 700 | 3 / 4 | 0,72 % | 52,7 bpm, part du pic 0,89 | même longueur d'onde (r = 0,98, rapport des rapports 0,98), forte perfusion : vert probable |
| 4 A / B | 2 / 200 | 3 / 1 | 0,04 / 0,16 % | 52,7 bpm | autre LED, faible part pulsatile : rouge ou infrarouge probable |
| 3 A / B | 2 / 0 et 4 / 0 | 3 / 4 | — | aucun | LED éteinte : lumière ambiante / bruit de fond (~250) |
| 1, 2 | 3 / 12 750 et 2 / 5 300 | 1 | — | — | configurés mais 0 échantillon dans ce mode |

Les longueurs d'onde ne sont **pas étiquetées** dans les trames. « Vert » et « rouge ou infrarouge » sont des déductions
tirées des niveaux de perfusion, pas des faits.

R26 a un gain automatique : le niveau continu passe de 60 000 à 470 000 d'une rafale à l'autre, en même temps que
`status_raw` (2816, 2656, 2832). Sa valeur de base est **signée** : un bug de décodage est corrigé (décodeur v2).

## Faisabilité

| Mesure | Verdict | Raison |
|---|---|---|
| **SpO₂** | **Non, pour l'instant** | Il faut deux longueurs d'onde rouge **et** infrarouge pulsatiles au même endroit, et un étalonnage. On voit une seule LED faiblement pulsatile (source 2). La troisième source (3, courant 12 750), candidate infrarouge, est configurée mais n'est pas échantillonnée dans ce mode. Un rapport vert/rouge n'est pas une méthode SpO₂ établie. |
| **Pression systolique / diastolique** | **Non** | Pas d'ECG ni de second site (donc pas de temps de transit du pouls), 25 Hz trop lent pour la forme du pouls, et pas de brassard pour étalonner. Une valeur serait trompeuse. |
| **Fréquence respiratoire** | **Déjà meilleure par les intervalles R-R** | Sur des rafales R26 de 40 s, on trouve 8 à 26 respirations/min. La méthode R-R sur toute la nuit donne 15,5, sur 148 fenêtres. R20 en continu permettrait de la recouper, sans gain prouvé. |
| **Pouls, qualité du signal** | **Oui (fait)** | R26 : 0,6 bpm d'écart moyen avec la FC du bracelet. R20 : 52,7 contre 53 bpm. |
| **Indice de perfusion relatif** | **Oui, expérimental** | AC/DC du bloc 0, comparable seulement à réglage LED identique. |
| **Lumière ambiante / bracelet mal porté** | **Oui** | Bloc 3, pour contrôler la qualité. |

## Modèles PPG de base (AnyPPG, PaPaGei)

Ce sont de vrais modèles ouverts :
- **PaPaGei** (Nokia Bell Labs, ICLR 2025) : 57 000 h de PPG publics, 20 tâches évaluées.
- **AnyPPG** (2025) : appris en s'appuyant sur l'ECG, environ 100 000 h ; plage de 25 à 128 Hz selon une source secondaire.

**Pas maintenant**, pour quatre raisons :
1. Ils ne créent pas d'information absente : sans voie infrarouge, pas de SpO₂ ; sans référence, pas de pression.
2. Ils attendent des segments continus. Seul R20 en continu (activé à la demande) s'en approche, et un R20 continu toute la
   nuit pèse 2 140 o/s, soit environ 30 Mo pour 4 h, avec un coût batterie inconnu.
3. On n'a aucune référence (oxymètre, brassard, polysomnographie) pour valider ce qu'ils prédiraient.
4. Il faudrait embarquer et faire tourner un réseau de neurones sur l'iPhone pour un gain non démontré.

Usage raisonnable plus tard : calculer des représentations du signal (embeddings) sur du R20 vert continu pour des modèles
personnels (stades de sommeil, récupération). C'est à évaluer contre les mesures actuelles, avec des données de référence.

## Prochaine étape utile

Activer R20 en historique pendant 20 à 30 min **de sommeil**. WHOOP calcule sa SpO₂ la nuit, et les blocs 1 et 2 (source 3)
pourraient n'être échantillonnés qu'à ce moment-là. S'ils contiennent une voie pulsatile, une étude SpO₂ relative (ratio of
ratios, tendances nocturnes, sans valeur absolue tant qu'il n'y a pas d'étalonnage) deviendrait envisageable.

## Quels flux sont mesurés, quand, et transmis comment

D'après les données du 9 au 10 novembre (21 h → 16 h, firmware 50.38.1).

| Flux | Quand il est produit | Comment il arrive | Remarques |
|---|---|---|---|
| R18 (FC, R-R, gravité, accélération dynamique, pas, activité, peau, état du bracelet) | **en continu, 1 enregistrement/s, 24 h/24** | stocké dans le bracelet, envoyé à la synchro de l'historique | Les R-R ne sont présents que 20 à 80 % des secondes : peu le jour (mouvement), environ 75 % la nuit |
| R26 (PPG compact, 1 voie, 25 Hz) | **rafales de 40 s toutes les 14 à 21 min, jour et nuit** | historique | La configuration optique (`status_raw`) change à l'endormissement (2816 → 2656 → 2832) et au réveil (→ 2896) |
| R20 (optique brute, plusieurs LED + ambiante) | **seulement sur commande** | `153` → historique ; `107`+`108` → direct (paquet 43) | Le bracelet ne l'enregistre pas de lui-même |
| R21 / IMU six axes | **seulement sur commande** | `106` → direct (paquet 43) ; `154` → historique (non testé) | |
| FC + R-R en direct (paquet 40) | **seulement sur commande** (`3`) | direct, 1/s | |
| Événements (paquet 48) | à l'événement | historique et direct | rapport d'état fréquent, batterie environ toutes les 15 min, connexions BLE, double tap… |

**Tout n'est pas transmis.** Le bracelet échantillonne ses capteurs bien plus vite qu'il n'enregistre :
- par défaut, il **calcule à bord** la FC, les R-R, la gravité, les pas, l'état du bracelet et la température de peau, et
  ne garde que ce résumé par seconde (R18) ;
- il y ajoute de courts extraits de PPG (R26).

Le signal optique brut multi-LED (R20) et l'IMU brute ne sont produits que si l'app les demande. Pour la batterie et la
mémoire du bracelet, c'est sans doute le plus gros poste : R20 pèse 2 140 o/s contre 124 o/s pour R18.

**Pas de SpO₂ brute dans l'historique standard.** Les octets de R18 qui pourraient la porter (65–68, 83–103, 110–112)
valent **toujours 0**, jour et nuit. Seuls changent à l'endormissement l'octet 35 (7 → 71), l'octet 40 et quelques mots
d'état : ce sont des indicateurs de mode, pas des mesures. Sur la 4.0, NOOP trouve `spo2_red` et `spo2_ir` dans
l'historique ; sur ce 5.0, ces valeurs n'y sont pas.

## Comment WHOOP calcule (d'après ses publications et des tests indépendants)

- **SpO₂** : LED rouge et infrarouge, par la méthode classique du rapport des parts pulsatiles (AC/DC) rouge / infrarouge.
  Mesure **pendant le sommeil seulement**, par prélèvements ponctuels toutes les quelques minutes. Calcul fait par WHOOP,
  à partir de données optiques que l'app officielle déclenche ou récupère. On peut supposer, sans preuve, que l'app
  officielle active un mode optique (type R20) la nuit, ce que goose ne fait pas.
- **Fréquence respiratoire** : mesurée pendant le sommeil à partir du rythme cardiaque. La méthode détaillée n'est pas
  publiée ; l'approche standard est l'arythmie sinusale respiratoire (RSA), celle de goose.
- **Pression artérielle (WHOOP MG, « Blood Pressure Insights », bêta)** :
  - PPG mesuré **pendant le sommeil** ;
  - **étalonnage obligatoire** avec 3 mesures d'un brassard validé, et nouvel étalonnage demandé si un écart important
    apparaît ;
  - résultat affiché en **plage**, pas en valeur ;
  - non validé de façon indépendante, et ayant fait l'objet d'un avertissement de la FDA en 2025.

## Pression artérielle avec nos signaux : ce qui est faisable

La démarche honnête est celle de WHOOP : **des tendances personnelles étalonnées**, pas une mesure absolue.
1. **Capture** : R20 vert (bloc 0) pendant 20 à 30 min de sommeil calme chaque nuit.
2. **Caractéristiques du pouls** : temps de montée, largeur à mi-hauteur, AC/DC (seulement à réglage LED identique),
   FC et VFC. À 25 Hz, les dérivées secondes et l'onde dicrote ne sont pas exploitables, donc le jeu de caractéristiques
   reste pauvre.
3. **Étalonnage** : au moins 3 mesures au brassard saisies par toi (systolique et diastolique), puis régression
   personnelle avec une incertitude affichée.
4. **Sortie** : une **plage** et une tendance sur plusieurs nuits, marquées expérimentales, avec une alerte de nouvel
   étalonnage si l'erreur sur une mesure de contrôle dépasse un seuil.

Précision attendue : inconnue tant que des mesures de contrôle au brassard n'ont pas été comparées. La littérature sur la
pression sans brassard à partir du PPG seul rapporte des erreurs de l'ordre de 8 à 15 mmHg, même après étalonnage.

## Signaux présents mais pas encore exploités (analyse du 10 novembre)

| Source | Signal | Lecture probable | Indice | Usage possible |
|---|---|---|---|---|
| R18 `cadence_raw` | période du pas | arrêt 138, marche 128, course 81 | course/marche = 0,63 ≈ rapport des périodes de pas réelles ; en 1/256 s : ~120 pas/min en marche, ~190 en course | cadence, intensité de la marche |
| R18 `optical_amplitude_a/b` | amplitude optique **chaque seconde, 24 h/24** | indice de perfusion continu candidat | corr. 0,57 avec la FC, sensible au mouvement | tendance de vasoconstriction nocturne (plus dense que les rafales R26) |
| R18 `hr_quality_raw` | confiance dans la FC | plus haute la nuit | corr. 0,45 avec la présence de R-R | pondérer FC et VFC, contrôle qualité |
| R18 `aux_temp1/2` | températures carte / environnement | 29–30 °C le jour, 31–32 °C la nuit | toujours présentes | écart peau − environnement (couette, chambre), correction de la température de peau |
| R18 `unknown_f32` | énergie de mouvement (log) | corr. 0,66 avec log(accélération dynamique) | | redondant avec `dyn_accel` |
| R18 octet 35, octet 40 | indicateurs de mode | octet 35 : 7 le jour → 71 la nuit | | mode nuit du firmware |
| R18 `cardiac_flags_raw` | champ de bits (0, 1, 32, 64, 96, 128…) | inconnu | | à étudier |
| Événement 3 `BATTERY_LEVEL` | **batterie en %** (u16@1 / 10) et **tension en mV** (u16@5) | décodé (v3) | 99,7 % = « SOC report: 99.70 » du journal | autonomie, coût réel de l'IMU / R20 |
| Événement 63 | température de la batterie candidate (u16@5 / 10) | 20–44 °C | | sécurité de charge |
| Événement 29 `STRAP_CONDITION_REPORT` (428 fois) | contient le mot d'état optique (2816–2819) | état des capteurs | | suivi du mode |
| Événements 110, 120 | inconnus (8 et 32 octets) | | | à étudier |
| Journal du firmware (paquet 50) | texte, **décodé à partir de l'octet 21 de la trame** (v3) | sous-systèmes `SLEEPFLAG` (états du sommeil), `SIGPROC-WEAR-DETECT V5` (port), `SENSORS: AFE configuration changed`, `SUPERVISOR: SOC report`, capteur de peau AMS **AS6221**, statistiques de transfert | | états internes du firmware, à reconstituer dans l'ordre (morceaux de 55 octets) |

Les noms des états de `SLEEPFLAG` et de la détection de port apparaissent dans le journal, mais les lignes sont souvent
coupées : il faut les réassembler dans l'ordre des trames pour les exploiter.

## Test optique de nuit

Onglet Alarme → « Test optique de nuit ». Avec le réveil intelligent armé, l'app active R20 en historique (commande 153)
pendant 30 min, environ 2 h après l'endormissement détecté et au moins 40 min avant la fenêtre de réveil, puis le coupe.
Les données remontent aux synchronisations suivantes et dans l'export iCloud (`whoop-lab/raw`). On saura alors si les
blocs 1 et 2 (source 3, candidate infrarouge) s'allument pendant le sommeil.

## Rétro-ingénierie approfondie (10 novembre) : nature des signaux et usages

| Signal | Nature (preuve) | Confiance | Feature |
|---|---|---|---|
| **R18 octet 82** | **SpO₂ calculée par le bracelet** : seulement en sommeil, fenêtres de 30 s sur une horloge fixe de 20 min (xx:16, xx:36, xx:56) ; chaque seconde vaut soit 70–100 (%), soit un code (2, 8, 16, 32, 128, 144, 160, 168) | élevée sur le format, valeur **non validée** | **branchée** : `night.spo2` (médiane des fenêtres, minimum, fenêtres < 95 % / < 90 %), carte Corps. Nuit du 9–10 : médiane 99 %, minimum 97 %, 8 fenêtres valides sur 24 |
| R18 `rr_adjacent` octet bas | copie de la FC (écart médian 0) | élevée | redondant |
| R18 `rr_adjacent` octet haut | 0 en activité, ~48–53 au repos ou en sommeil, suit la FC (r = 0,84 en sommeil) | moyenne | FC de repos du firmware : à comparer à notre FC de repos |
| R18 `cardiac_flags` | champ de bits : bit 5 (88 %) = immobile ou FC accrochée ; bits 0, 4, 6 = mouvement (R-R rarement présents) | moyenne | masque de qualité pour la FC et les R-R |
| R18 `hr_quality` | confiance FC, ~IBI/9 ms, plus haute avec des R-R | moyenne | pondération de la FC, contrôle qualité |
| R18 `cadence_raw` | période du pas (arrêt 138, marche 128, course 81) | moyenne | cadence, intensité de la marche |
| R18 `optical_amplitude_a/b` | amplitude optique chaque seconde | moyenne | indice de perfusion continu |
| R18 octet 34 | suit la FC sur 5 min (r = 0,76) | faible | — |
| R18 octet 35 | bits 5–7 = état du bracelet × 32 ; bits bas inconnus | élevée (bits hauts) | redondant avec l'état du bracelet |
| R18 octet 40 | inverse de la FC (r = −0,66), lié à `hr_quality` | faible | — |
| R18 `aux_temp1/2` | températures carte / environnement | moyenne | gradient peau − environnement |
| R18 octets 65–68, 83–103, 110–112 | toujours 0 | élevée | réservés |
| Événement 3 `BATTERY_LEVEL` | batterie % (u16@1 / 10), tension mV (u16@5) | élevée | décodé |
| Événement 29 `STRAP_CONDITION_REPORT` | toutes les 10 min ; u16@6 en ‰ qui baisse lentement (954 → 949 en 1 h) ; contient aussi le mot d'état optique | moyenne | suivi batterie / état |
| Événement 63 | température de la batterie candidate (u16@5 / 10) | faible | — |
| Événement 120 | 32 o, à intervalles multiples de 2 h, contient la constante 7200 (s) | faible | résumé périodique du firmware, à étudier |
| Réponse `GET_HELLO` (145) | **numéro de série et identifiant du bracelet** | élevée | **volontairement non exploité** (vie privée) |
| Journal du firmware (paquet 50) | `SLEEPFLAG`, `WEAR-DETECT V5`, `AFE configuration changed`, `SOC report`, capteur AS6221 | élevée | états internes du firmware |

Validation (8 déc., 27 nuits et 1 947 minutes de marche ou de course, docs/SENSOR_TESTS.md) :
- **SpO₂** : reste à comparer à un oxymètre de doigt. Les fenêtres basses isolées ou instables sont maintenant écartées.
- **Cadence** : **validée** contre le compteur de pas du bracelet : pas/min = 12 000 / `cadence_raw` (période en 1/200 s),
  erreur moyenne 1,9 pas/min (marche 111 → 107 pas/min, course 82 → 146 pas/min). La lecture « 1/256 s » ci-dessus était fausse.
- **FC de repos du firmware** : c'est la **médiane de la FC du sommeil** (r = 0,99, écart −0,1 ± 0,4 bpm sur 27 nuits),
  5,6 bpm au-dessus de notre minimum sur 5 min : redondant, rien à ajouter.

## Activation pattern of the optical sensors (9–19 Nov)

| What | When | Content | Retrieved |
|---|---|---|---|
| Green heart rate (LED 1 + LED 4) | always | R18 HR each second, R18 bytes 107–109 (level, amplitude) | yes, every sync |
| Infrared contact (LED 2 at 2 mA) | always | wrist bits, R20 block 4 when recorded | yes |
| Green bursts (R26) | 40 s every 1 161 s at night, 1 240 s by day | 25 Hz raw green, block 0 slot A | yes |
| Strap SpO₂ (red LED 3 + infrared LED 2, photodiode 1) | **30 s every 1 200 s**, the first 20 min after its sleep onset (23:01 → 23:21:18; 23:10 → 23:30:19), only in band state "sleep", until waking | R18 byte 82: % (33 of 47 windows), else status codes 2/8/32/128/160… | the value yes; the red / infrared samples never |
| Full frame (R20, 5 slots × 2 photodiodes) | only on command | 2 140 B/s | when recorded |

The SpO₂ schedule is locked to the sleep onset, not to the green bursts: offsets from −544 to +540 s.

**Night 1 (17 Nov)** recorded no frame, for two reasons:
- **Timing:** its windows followed the green bursts, so none overlapped a SpO₂ window.
- **Commands:** `TOGGLE_PERSISTENT_R20` (153) was sent alone. The strap logged "Enable Persistent Optical data
  save" but wrote nothing. On 10 Nov, frames came with `ENABLE_OPTICAL_DATA` (107) sent too.

Effects on the strap: none.
- The green bursts kept their night period.
- Its SpO₂ kept coming (median 99 %).
- Burst AGC codes vary every night anyway.
- Battery: 0.43 %/h with windows vs 0.38 %/h without, within the 1 % resolution.

**Windows from 19 Nov (`night-optics-2`):**
- **SpO₂ windows:** 80 s around each predicted SpO₂ window (20 s before → 30 s after, the strap clock running ~9 s
  behind the phone). The first of the night is predicted from the sleep onset (± 60 s).
- **Control windows:** a 60 s window every third cycle, halfway between two SpO₂ windows.
- **Commands:**
  - mode A: 107 + 153;
  - mode B: + `TOGGLE_OPTICAL_MODE` (108, live), used automatically once two synced mode-A windows bring no frame.
- **Ingest:** live optical frames are now ingested into `whoop5_r20_slot`.
- **Replay on 17–19 Nov:** 47 of 47 SpO₂ windows fully covered, about 39 min of recording per night.

**Report, per window:**
- red / infrared presence and pulsatility;
- the strap's SpO₂ for the same seconds;
- the red / infrared ratio of ratios.

From 3 windows with both, it also fits a personal calibration line (ratio → strap SpO₂, residual error). That's
the condition for computing our own SpO₂ from the raw signal, and for knowing its error against the strap.

**Day test, 19 Nov 10:29 (mode A, 70 s):** 72 s of full frames came back through the history sync.
- **Sampled:** green, ambient and infrared contact.
- **Empty:** the red / infrared slots, as expected by day, since the strap only uses them for its night SpO₂.
- **Conclusion:** ENABLE_OPTICAL_DATA + the record flag is the working combination.

## VFC et perfusion tirées du PPG (nuit du 26 au 27 nov., `ppg.rs`)

Deux métriques calculées sur les rafales R26 immobiles du sommeil, sans nouvelle commande au bracelet.

**VFC par l'onde de pouls** (`night.hrv_ppg`) :
- **Méthode :** points de montée maximale sur la reconstruction à 200 Hz, intervalles successifs à moins de 20 %,
  rafales gardées si le pouls égale la FC du bracelet et si l'amplitude des battements varie de moins de 30 %.
- **Correction :** RMSSD par rafale moins le décalage PPG − R-R de la nuit (médiane sur les rafales qui ont aussi des R-R,
  au moins 4), sinon 6 ms.
- **Mesure du 27 nov. :** 25 rafales nettes sur 28, appariées aux R-R des mêmes secondes : r = 0,90, écart médian
  4,5 ms, décalage 6,1 ms. Médiane de la nuit 54,6 ms contre 50,4 ms pour la VFC R-R de la nuit entière.
- **Usage :** la récupération prend cette VFC quand la nuit n'a pas assez de R-R (`night.hrv_source = "ppg"`).

**Perfusion de la nuit** (`night.perfusion.ppg`) :
- **Méthode :** (P95 − P5 du pouls filtré 0,5–4 Hz) / niveau optique moyen, par rafale nette du sommeil.
- **Gain automatique :** l'indice reste continu quand le bracelet change de réglage (2384 → 2640 → 2912, niveau moyen
  divisé par deux), donc les rafales et les nuits se comparent.
- **Mesure du 27 nov. :** médiane 2,13 %, 1,84 % la première heure, 2,42 % au milieu de la nuit (+32 %), 1,59 % la
  dernière heure (−34 %), maximum 3,9 % à 4 h 57.
- **Amplitude R18 :** l'ancien indice (octets 108–109) suit la FC (r = 0,80 sur 5 min) bien plus que la perfusion des
  rafales (r = 0,34) ; il reste dans `perfusion.optical_amplitude_median` mais n'est plus affiché.
