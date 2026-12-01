# mn health

Application iOS personnelle et 100 % locale pour le bracelet **WHOOP 5.0** : récupération, sommeil, effort, sport et
plan d'entraînement, calculés sur l'iPhone à partir des données brutes du bracelet, sans compte ni serveur.

> Build personnel, non distribué. Il s'installe depuis Xcode sur un iPhone de développement (voir
> [Installation](#installation)). Seul le WHOOP 5.0 est pris en charge.

mn health est né d'un fork de **Goose** (application locale compagnon du WHOOP 5.0). Les noms techniques hérités
restent dans le code (`GooseSwift`, `goose_core`, `GooseSwift.xcodeproj`) ; le produit s'appelle désormais
**mn health** (nom affiché, widget, notifications).

## Ce que fait l'app

**Quatre onglets**, une charte unique (cartes « aura », chiffres matriciels, Manrope) :

| Onglet | Contenu |
|---|---|
| **Aujourd'hui** | Séance du jour (ouvre Sport), récupération, effort et sommeil, signes de santé décalés, mesures au repos de la journée |
| **Sommeil** | Score, phases, régularité, SpO₂, perfusion, respiration, onde de pouls, réveil intelligent |
| **Sport** | Semaine du plan jour par jour, séance du jour adaptée au matin, séances enregistrées, charge, progression vers l'objectif |
| **Indicateurs** | Signaux de santé, fatigue, rythme circadien, forme d'entraînement, composition corporelle, bilan de la semaine, méthodes |

**Récupération (v3)** — VFC de la nuit et sur 7 nuits, pouls au repos, durée, qualité et dette de sommeil, charge des
48 h, respiration, température, récupération cardiaque et ressenti du matin, comparés à ta propre référence ; plafonds
de sécurité en cas de signes de maladie ou de nuit courte.

**Plan d'entraînement dynamique** — objectif chiffré (20 km de Bruxelles), trajectoire de niveau et jalons, périodisation
à rebours du jour J. Le niveau (VDOT) se met à jour à **chaque séance** : relation allure–pouls, niveau de la séance,
compétitions, désentraînement — sans test. Chaque matin, 6 dimensions (santé, système nerveux,
sommeil, muscles, charge, énergie) ajustent la séance : intensité baissée d'un cran, volume réduit, séance clé reportée,
repos.

**Séances** — détection automatique (course, tennis, musculation, sauna) ou départ manuel avec le bouton ▶︎ (qui devient
« Démarrer » sur la séance du jour). Enregistrement : trace GPS complète du téléphone, FC et R-R, cadence, pas,
température, capteurs de mouvement 100 Hz du bracelet. Calculs : tours, allure ajustée à la pente, dénivelé, cadence et
foulée, zones, efficacité cardiaque, découplage, récupération cardiaque, respiration, séries et répétitions,
comparaison à la séance prévue (blocs suivis en direct), effort ressenti noté de 0 à 10.

**Widget** — écran verrouillé et écran d'accueil : récupération le matin, journée avec la séance prévue, préparation du
sommeil le soir, réveil la nuit.

## Architecture

```text
GooseSwift/                         App SwiftUI (écrans Forme*, BLE, contrôleurs sport / réveil / analyse)
GooseWorkoutLiveActivityExtension/  Widget « mn health » et Live Activity de séance
Rust/core/                          Moteur Rust (protocole, stockage SQLite, tous les algorithmes)
Rust/core/include/                  En-tête du pont C (JSON sur C)
Scripts/                            Build Rust pour Xcode, renouvellement de la signature
docs/                               Documentation technique par domaine
lab/                                Outils Python hors app (analyses, jeux de données, import Strava)
```

L'app parle au bracelet en Bluetooth, stocke les trames dans SQLite et appelle le moteur Rust par un pont JSON
(`GooseRustBridge.swift` → `goose_core_bridge.h`). Modules principaux du moteur :

| Module | Rôle |
|---|---|
| `whoop5_records.rs`, `whoop5_store.rs`, `historical_sync.rs` | Décodage des trames WHOOP 5.0, ingestion, synchronisation de l'historique |
| `whoop_lab_analysis.rs` | Analyse jour par jour : nuit, phases, VFC, respiration, effort, calories, indices |
| `health_indices.rs`, `baselines.rs` | Récupération v3, fatigue, alertes précoces, références personnelles |
| `ppg.rs`, `optical.rs`, `night_optics.rs` | Onde de pouls, VFC et perfusion optiques, audit des capteurs |
| `sport.rs`, `sport/metrics.rs`, `sport/heat.rs` | Détection et analyse des séances, métriques GPS + bracelet, sauna |
| `training_plan.rs` | Plan d'entraînement, modèle de niveau dynamique, adaptation du matin |
| `daily_context.rs` | Cartes du widget selon le moment de la journée |
| `smart_wake.rs` | Réveil intelligent sur sommeil léger |
| `body_comp.rs` | Composition corporelle (InBody, Santé) |

## Installation

Prérequis : macOS avec Xcode, SDK iOS 26, Rust via `rustup` avec les cibles iOS, un compte Apple pour la signature.

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
```

Le moteur Rust est compilé par la phase de build Xcode (`Scripts/build_ios_rust.sh`) ; les archives `.a` ne sont pas
versionnées.

Build pour l'iPhone (identifiant d'appareil avec `xcrun devicectl list devices`) :

```bash
xcodebuild -project GooseSwift.xcodeproj -scheme GooseSwift -configuration Debug \
  -destination 'id=<udid>' -derivedDataPath build/dd-device \
  -allowProvisioningUpdates -allowProvisioningDeviceRegistration build
```

Installation **par-dessus** l'app existante, puis lancement :

```bash
xcrun devicectl device install app --device <device-id> build/dd-device/Build/Products/Debug-iphoneos/GooseSwift.app
xcrun devicectl device process launch --device <device-id> --terminate-existing com.marwannadiri.goose
```

> Ne jamais désinstaller l'app : toutes les données (historique du bracelet, nuits, séances) sont dans son conteneur
> et seraient perdues.

**Signature de 7 jours** (compte Apple gratuit) : `Scripts/renew-ios-app.sh` reconstruit et réinstalle l'app quand il
reste moins de 3 jours ; `Scripts/com.marwannadiri.goose.renew.plist` le lance toutes les 3 h via launchd. Détails dans
[docs/SYNC.md](docs/SYNC.md).

## Tests

```bash
cd Rust/core && cargo test --lib
```

Les tests marqués `#[ignore]` rejouent des données réelles exportées du téléphone (variables d'environnement
`GOOSE_*` décrites dans chaque test).

## Documentation

| Fichier | Sujet |
|---|---|
| [docs/TRAINING.md](docs/TRAINING.md) | Récupération v3, plan d'entraînement, adaptation, niveau dynamique, import Strava |
| [docs/SPORT.md](docs/SPORT.md) | Détection et analyse des séances, métriques de séance |
| [docs/OPTICAL.md](docs/OPTICAL.md) | Capteurs optiques, onde de pouls, VFC et perfusion optiques |
| [docs/SENSORS.md](docs/SENSORS.md) | Ce que mesure chaque capteur du bracelet |
| [docs/SYNC.md](docs/SYNC.md) | Synchronisation, rattrapage, analyse en arrière-plan, signature |
| [docs/SMART_WAKE.md](docs/SMART_WAKE.md) | Réveil intelligent |
| [docs/WIDGET.md](docs/WIDGET.md) | Widget écran verrouillé et écran d'accueil |
| [docs/BODY_COMPOSITION.md](docs/BODY_COMPOSITION.md) | Composition corporelle |
| [docs/STORAGE.md](docs/STORAGE.md) | Stockage local, volumes, CPU |
| [docs/STRAP_BEHAVIOR_AUDIT.md](docs/STRAP_BEHAVIOR_AUDIT.md), [docs/WHOOP5_NOOP_AUDIT.md](docs/WHOOP5_NOOP_AUDIT.md) | Audits du comportement du bracelet |

`docs/goose-swift-mvp/` contient les notes de conception héritées de Goose.

## Données et confidentialité

- Tout reste sur l'iPhone : pas de compte, pas de serveur, pas d'envoi de données de santé.
- L'export brut et les outils de débogage restent dans Profil › Développeur, hors des écrans du quotidien.
- Les écrans montrent l'état réel d'une mesure (en calibration, incomplète, indisponible) plutôt qu'une valeur inventée.
- Les contenus santé restent descriptifs : ce ne sont pas des avis médicaux.

## Indépendance et crédits

mn health est un projet indépendant, sans lien avec WHOOP. Il ne contient pas de code appartenant à WHOOP : l'app
lit les données que le bracelet expose en Bluetooth. Les noms de produits ne servent qu'à décrire la compatibilité.

Basé sur le projet open source **Goose**. Le design des premiers écrans santé s'inspirait de
[Bevel](https://www.bevel.health/), sans affiliation.
