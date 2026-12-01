# Live Activities iOS — spécification pour Claude

Référence analysée : `772e84a3d3e1ecd63548424d402819fdef3ea990` sur `whoop-lab/personal-build`. Implémenter d’abord la course guidée, puis les séances libres du parcours Sport. Conserver le fonctionnement local et le widget quotidien.

## Point de départ dans le dépôt

- [AppShellView](../GooseSwift/AppShellView.swift) et [FormeSessionViews](../GooseSwift/FormeSessionViews.swift) lancent la séance du jour ou une séance libre. `SportController` dans [Sport.swift](../GooseSwift/Sport.swift) porte le cycle de vie, les compteurs récents et l’état moteur. `FormeLiveSessionView.block(at:)` lit `planned_start` et la prescription adaptée pour le guidage à l’écran. Extraire cette projection et l’utiliser dans les deux présentations.
- [LiveActivityContentView](../GooseSwift/LiveActivityContentView.swift) appelle le [contrôleur ActivityKit](../GooseSwift/WorkoutLiveActivityController.swift) depuis le parcours historique `ActivityKind`. Celui-ci affiche surtout durée, FC, distance et kcal estimées par `elapsed / 8`. Le nouveau parcours `SportKind` doit publier depuis son propre cycle de vie, indépendamment de la présence de la feuille SwiftUI. Conserver les appels historiques compatibles et empêcher la coexistence de deux cartes pour une même séance.
- [training_plan.rs](../Rust/core/src/training_plan.rs) fournit `minutes`, `reps`, `work_min` facultatif et des plages allure/FC. Il n’expose pas de cible de cadence. Le moteur peut calculer la cadence a posteriori ; l’historique R18 arrive par lot (voir [SPORT.md](SPORT.md)). `ActivityLocationTracker` fournit distance, allure lissée et dénivelé. `FormeLiveSessionView.freshHR` considère la FC valide pendant 10 s si le bracelet est prêt.

## Écran verrouillé et Dynamic Island

Ordre de lecture à une main, en mouvement : **phase et numéro**, **temps restant**, **consigne et mesure**, puis **phase suivante**. Env. 32–40 pt pour le chrono en taille standard, chiffres tabulaires, libellés lisibles en plein jour et en mode Always-On. Palette mn health, contraste élevé, couleur doublée d’un libellé et d’un pictogramme. Une métrique principale et au plus deux secondaires. Si l’espace manque, retirer d’abord les métriques secondaires, puis la ligne suivante. Conserver phase et chrono à grande taille de texte ; VoiceOver lit phase, répétition, temps, cible et mesure, sans annonce chaque seconde.

Exemple pour une prescription de six répétitions :

```text
EFFORT · 3/6                       0:42
Allure          4:18 /km    Cible 4:15–4:25 /km
À suivre        Trot · 2 min
```

Si le bloc prescrit une cadence, la ligne principale devient « Cadence  Cible 174–180 pas/min » tant que la mesure manque, puis « 177 pas/min · Cible 174–180 » avec une source fraîche. « Lent / Dans la cible / Rapide » qualifie l’allure ; « Sous la cible / Dans la cible / Au-dessus » qualifie cadence ou FC. Un indicateur exige une mesure valide et une cible comparable. Utiliser une courte fenêtre stable et de l’hystérésis après un changement de bloc pour éviter les bascules à chaque mesure. Aucun feu vert pendant la stabilisation ni sur estimation périmée.

| Surface | Contenu |
| --- | --- |
| Écran verrouillé | Carte ci-dessus. En libre, type et temps écoulé, puis mesure principale et secondaires utiles. |
| Island compacte | Icône de phase à gauche, chrono à droite. En libre, icône de sport et durée écoulée. |
| Island minimale | Icône de phase ou de sport ; libellé d’accessibilité explicite. |
| Island déployée | Phase, répétition, chrono, consigne/mesure principale et phase suivante selon la place. |

La carte et l’Island ouvrent la séance courante via le routeur de l’app et un identifiant vérifié ; après arrêt, ouvrir son détail lorsqu’il est prêt, sinon Sport. En première livraison, garder les commandes d’arrêt et d’annulation dans l’app. N’afficher « En pause » que si le parcours source supporte vraiment la pause. Pour ce parcours, figer le chrono et reprendre au même point, en excluant la durée de pause. La récupération planifiée reste une phase active et compte dans la séance.

## Métriques selon la séance

| Séance / phase | À mettre en avant | Contexte si disponible |
| --- | --- | --- |
| Échauffement, footing facile, récupération active, sortie longue | Temps restant si bloc prévu ; allure souple si cible d’allure, sinon FC fraîche et zone si prescrite | Distance, prochaine phase ; dénivelé en sortie vallonnée si utile |
| Seuil, intervalles, fartlek, allure 20 km, allure objectif | Effort n/N et temps restant ; allure GPS lissée vs plage ou cadence si c’est la consigne principale | Prochaine récupération ; FC secondaire sur les efforts longs, jamais utilisée pour piloter un sprint |
| Lignes droites, côtes courtes | Effort n/N, compte à rebours et consigne courte ; cadence si explicitement prescrite | Récupération en marchant/trottant ; omettre la comparaison d’allure si la fenêtre GPS est trop longue |
| Récupération entre répétitions | « Récupération n/N », temps restant et prochaine consigne (effort n+1 ou retour au calme) | FC fraîche en repère facultatif ; aucun écart à la cible de l’effort précédent |
| Retour au calme | Temps restant et consigne facile | FC fraîche ou distance totale |
| Test / course | Test : temps restant sur le bloc et allure mesurée. Course : distance restante si une cible de distance structurée existe, sinon distance parcourue et allure | Allure cible si prescrite. Une durée estimée de course ne déclenche pas la fin réelle. |
| Course libre | Durée, allure lissée et distance GPS | FC fraîche, distance cumulée identifiée comme telle si GPS perdu |
| Musculation | Libre : durée et « Séries · rép. sur 10 min » si le moteur les fournit. Guidée : exercice et série n/N seulement avec un plan structuré et une progression confirmée | Repos restant seulement avec un vrai timer déclenché. Ne jamais convertir le volume estimé du plan en compteur de séries terminées. |
| Tennis | Durée et « Frappes · 10 min » si alimenté par l’IMU | FC fraîche ; aucun score supposé |
| Sauna | Durée ; FC fraîche si disponible et autorisée par le réglage de confidentialité | Température consultable après synchronisation, sans seuil ou estimation sur la carte |
| Autre / sport historique | Durée et FC fraîche ; distance/allure uniquement pour les activités avec une mesure fiable adaptée | Pas de tours de bassin, puissance, cadence vélo/rameur ou minutes de zone déduits sans source |
| Jour de repos | Aucune carte | — |

## Contrat et exécution

1. Créer une projection pure et testable du temps actif vers phase, échéance, indice/total, consigne structurée et phase suivante. Utiliser la prescription effectivement adaptée et enregistrée avec cette séance. Pour un bloc répété, `minutes` est la durée du cycle et `work_min` celle de l’effort. Développer effort puis récupération pour chaque cycle, y compris le dernier si le cycle le prévoit. À une frontière exacte, passer au bloc suivant. Ignorer les durées non finies ou non positives, borner la durée de travail, tolérer les champs absents. Sans `work_min`, ne pas parser les libellés historiques pour inventer une récupération. Typage des phases explicite et rétrocompatible ; les générateurs pourront ajouter un champ facultatif pour lever les ambiguïtés (ex. accélération de la semaine course). Après les blocs, afficher « Plan terminé » et le chrono écoulé tant que l’enregistrement continue.
2. Ajouter, si des séances techniques doivent prescrire la cadence, un champ facultatif structuré (plage et unité pas/min, priorité de cible explicite) de Rust au snapshot de séance et jusqu’aux deux interfaces. Pas de valeur par défaut générique. Pour une cadence mesurée, valider une source horodatée à faible latence sur iPhone verrouillé avant d’activer l’affichage : par exemple dérivation R21 validée face à une référence, dans un lot distinct. À défaut, livrer la consigne seule. Ne jamais convertir allure en cadence ou utiliser la dernière moyenne R18 comme mesure instantanée.
3. Étendre les attributs partagés avec ID de séance moteur stable, état sémantique, dates de la phase, temps actif figé, répétition, consigne courante/suivante, quelques métriques optionnelles avec fraîcheur et état d’acquisition. Données brutes hors payload ; encodage rétrocompatible (champs ajoutés facultatifs ou décodage avec valeurs par défaut). Tester le scénario de mise à jour par-dessus l’app installée. Garder les données ActivityKit sous 4 Ko. Réutiliser la config Xcode existante et le widget quotidien. Localiser labels et unités ; protéger les métriques sensibles sur les surfaces verrouillées (vérifier le rendu de la confidentialité sur appareil), avec un réglage local si les réglages système ne suffisent pas.
4. Démarrer après confirmation moteur et obtention de l’ID canonique. Suivre `active` et distinguer le tampon `ending` d’un arrêt confirmé. En V1, ouvrir la carte pour un départ manuel ou une séance détectée explicitement ouverte/rejointe au premier plan ; aucune carte sur `watch`. À la relance, réassocier par ID, nettoyer les cartes orphelines, sans redémarrage en boucle si l’utilisateur a retiré la carte. Appels sériels, ancien état invalidé en cas de stop, d’effacement ou de nouvelle séance rapprochée. En cas d’annulation, retirer immédiatement ; après arrêt réussi, bref récapitulatif (5 min proposées), avec chiffres finaux disponibles et durée figée. L’enregistrement continue si iOS refuse ou retire la carte.
5. Le chrono est rendu par le système (`Text(timerInterval:countsDown:)` borné pour une phase, date de départ pour le temps écoulé). L’app publie immédiatement à chaque transition confirmée et aux événements structurants, et coalesce les métriques entre ces événements (~10–15 s pour commencer, à mesurer). La boucle moteur de 30 s n’est pas le déclencheur du compte à rebours. Programmer les frontières côté app lorsqu’elle tourne et resynchroniser sur événements BLE, GPS et retour au premier plan. Fixer `staleDate` au plus tard à la fin de la phase (ou une échéance de fraîcheur plus proche si nécessaire) et prévoir l’état « Mise à jour en attente » avec retrait de la consigne échue. La vue ne progresse pas seule vers le prochain bloc si l’app est suspendue ; elle évite de laisser un chrono continuer au-delà de l’échéance. Vérifier ce rendu sur appareil. Aucun serveur/APNs ni mécanisme gardant artificiellement l’app active. Distinguer fraîcheur de la carte et fraîcheur des capteurs : FC avec règle de 10 s existante, invalidation immédiate à la déconnexion ; allure et cadence uniquement sur échantillons récents valides, avec horodatage réel. Prioriser phase et chrono si un capteur disparaît ; présenter « GPS indisponible » ou « Bracelet déconnecté » selon le cas.

## Ordre de livraison et critères d’acceptation

- Lot 1 : projection partagée, modèle ActivityKit, course guidée et libre, navigation et cycle de vie. Utiliser des exemples de preview en français pour une phase longue, un sprint, une récupération, un état périmé et une fin. Mesurer sur iPhone réel l’écart entre frontière et changement de carte, sur écran verrouillé ; viser ≤ 2 s lorsque l’app reçoit des événements en arrière-plan, relever le résultat et les cas suspendus.
- Lot 2 : modes libres Sport, compteurs récents annotés, confidentialité et tests multi-surface. Lot distinct pour cadence mesurée ou séries guidées, après preuve de la disponibilité et de l’exactitude des données en direct.
- Tests unitaires de projection : 15 min + 6 × (90 s effort / 120 s trot) + 10 min ; tester chaque frontière, dernière récupération, plan terminé, bloc sans `work_min`, champs invalides, pause/reprise sur parcours compatible, et priorité de cible seulement si prescrite.
- Essais sur iPhone : départ du jour depuis Sport, départ libre, reprise après verrouillage et relance, détection automatique en arrière-plan, refus ActivityKit, GPS refusé/perdu, perte et retour du bracelet, suppression de la carte par l’utilisateur, annulation et deux séances consécutives. Vérifier FC et allure absentes quand invalides, absence de carte fantôme, widget quotidien intact, chiffres stables, texte à grande taille, VoiceOver, Always-On, et compatibilité avec et sans Dynamic Island.
- Exécuter le build app + extension et les tests Swift pertinents ; si modification du schéma Rust, lancer aussi `cargo test --lib` dans `Rust/core`. Relever dans la PR les métriques réellement validées en arrière-plan et les écarts observés.

Références : [ActivityKit — Displaying live data](https://developer.apple.com/documentation/activitykit/displaying-live-data-with-live-activities), [Apple HIG — Live Activities](https://developer.apple.com/design/human-interface-guidelines/live-activities).
