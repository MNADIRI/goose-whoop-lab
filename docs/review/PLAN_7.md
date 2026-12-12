# MN Health · décision d’entraînement et récupération

Revue du moteur Rust et de sa restitution SwiftUI au 12 décembre 2026. Base `9cf396e`.
La priorité pour le 20 km est de cumuler les séances spécifiques bien exécutées jusqu’à la course.
Une VFC élevée, une séance tenue et une progression de la capacité aérobie répondent à trois questions différentes.

## Ce qui change dans l’app

| Situation | Comportement observé dans le code initial | Décision proposée |
|---|---|---|
| 2 × 25 min au seuil, réduction demandée de 20 % | L’arrondi à deux répétitions conservait 50 min de travail | 2 × 20 min, les deux récupérations de 2 min restent intactes. Avec 15 min d’échauffement et 10 de retour, 69 min au total |
| Garde, séance déplacée, puis nouvelle alerte santé | La substitution mémorisée pouvait primer sur les signaux actualisés | Une alerte repasse par la décision santé. Un report vers dimanche tient compte de la séance clé projetée lundi |
| 95 % ou plus du plan réalisé et séance clé peu coûteuse | Dérive, récupération et équilibre de charge absents pouvaient laisser passer +15 % | Le palier accéléré exige les trois mesures. Une semaine accélérée exclut le renforcement matinal |
| Supplément faisant passer la sortie à 11,1 km après un maximum GPS de 10 km | Aucune comparaison avec la distance maximale récente | Refus du supplément. Pour le programme de base, indication de la différence et maintien du choix de l’athlète |
| Mesure de FC isolée une minute après l’arrêt | Un seul paquet pouvait définir la chute de FC | Chaque fenêtre de la nouvelle analyse exige 8 secondes sur 11. Les effectifs restent consultables |
| Course cet après-midi | La meilleure HRR du jour entrait dans le score du matin | La dernière HRR admissible des sept jours antérieurs entre dans le score |
| Journée sans port suffisant | Charge absente lue comme zéro et fraîcheur potentiellement surestimée | Dans Récupération v3, interruption de la série de charge. Zéro mesuré reste valide |
| Consultation d’une ancienne nuit | Ressenti du jour courant, note globale de sommeil, coefficients nominaux | Ressenti daté, qualité hors durée et poids effectivement appliqués |

Les exemples sont des cas de logique ou de tests synthétiques. Cette revue n’utilise aucun export privé d’athlète.

## 1. De la mesure à la séance

**Niveau et allure.** Le code combine des courses déclarées, des estimations fondées sur la réserve cardiaque
et une régression vitesse–FC. Ces deux dernières observations partagent des données. Elles ne constituent
donc pas deux validations indépendantes du VDOT. Les échantillons de la relation vitesse–FC et du coût à
allure égale partagent maintenant les filtres de stabilité, de pente connue et de couverture GPS. Ils
proviennent des minutes 5 à 45. On rejette une variation d’allure supérieure à 6 % dans la minute précédente,
les ruptures de cadence temporelle et, si elle est renseignée, une couverture GPS sous 90 %. L’extrapolation
du seuil au-delà de 25 bpm est écartée. Une référence à vitesse égale exige deux courses **dans la même
tranche** de 5 m/min, quatre échantillons par course, puis cinq minutes appariées. Chaque course fournit
une médiane. Une sortie très longue ne peut donc pas monopoliser sa tranche.

Sur les blocs courts, le pouls suit avec retard. Le verdict cardiaque des efforts exige désormais des blocs
d’au moins trois minutes et au moins 70 % du temps cardiaque exploitable après le délai initial.
Pour le 10 × 90 s, privilégier la réalisation mécanique et le ressenti. La voie d’estimation sur séance
entière reste une approximation et peut encore réutiliser cette sortie.

**Décision hebdomadaire.** Les paliers existants de 7, 10 et 15 % sont des choix de produit. Dans le
mode ambitieux, +15 % requiert au moins 95 % du volume, une séance clé à faible coût cardiaque, une
sortie d’au moins 60 minutes avec découplage mesuré, un maximum absolu des découplages admissibles
≤5 %, une récupération moyenne ≥60 sur au moins quatre jours et un équilibre TSB/CTL ≥−0,1 calibré.
La branche standard reste à 7 %. Les semaines de récupération et l’affûtage conservent leurs règles propres.
Le volume cible en minutes et la somme des séances construites peuvent différer.

**Décision du matin.** Le moteur évalue sept dimensions, y compris la réponse à la dernière séance.
Le composite de récupération ne reçoit pas de vote supplémentaire. Pour augmenter le travail, il faut
des dimensions observées et vertes, une bonne qualité R-R cette nuit, au moins cinq nuits de VFC dans
les sept dernières, une tendance ≥+0,5 écart-type, énergie et jambes ≥4/5, puis un signal favorable
de la réponse à l’effort ou de la balance de charge. Les restrictions de garde, d’allègement et d’affûtage
restent actives. Les hausses de durée ne s’appliquent ni aux sprints en côte, ni à une course, ni à un test.

**Comptabilité.** Le module `training_plan/dose.rs` déplace le calcul après le placement des gardes.
Il recherche la plus grande quantité de travail compatible avec le repère de 25 % sur une grille de
facteurs de 0,50 à 0,99, en recalculant aussi le dénominateur. Certains formats fixes peuvent maintenir
un dépassement. `dose.over_budget` le rend explicite. Pour un ajout facultatif, les séances manquées
ne financent aucun effort supplémentaire. Le récapitulatif final porte sur les prescriptions visibles,
y compris celles des jours passés. La distribution réellement observée en zones FC reste séparée.
Une séance clé déplacée peut toujours créer un dépassement signalé.

**Exposition mécanique.** `today.distance_exposure` compare l’estimation de la plus longue course
prescrite au maximum des 30 jours précédents, à partir de trois courses admissibles couvertes à ≥95 % par GPS.
Sans référence ou sans estimation, le résultat est indéterminé. Au-delà de 110 %, pas d’ajout facultatif.
Ce seuil transpose prudemment une association observationnelle à une distance estimée. Il ne prédit
pas une blessure individuelle. Le ratio aigu/chronique reste un indicateur de contexte et une limite
héritée pour les ajouts. Sa valeur ne fournit aucune probabilité de blessure.

## 2. Interpréter le score de récupération

Dans `health_indices.rs`, les composantes historiques restent explicites. Le score 0–100 est une
transformation logistique heuristique avec plafonds. Une valeur de 80 ne signifie pas 80 % de chances
de réussir une séance. La couverture pondérée mesure la disponibilité des composantes.
La VFC sur sept jours exige trois mesures et cinq antérieures hors fenêtre. Une dette de sommeil partielle
peut pénaliser mais ne donne aucun bonus de fraîcheur. Pour la charge, la couverture minimale reprend
les 12 h du bilan hebdomadaire. Une référence de forme exige 28 jours consécutifs observés. La HRR est
rattachée à la fin de sa fenêtre et comparée aux 42 jours précédant la mesure.
L’onde de pouls expérimentale ne fait plus franchir de seuil d’alerte santé.

**Personnalisation.** Chaque jour de calcul utilise uniquement les jours précédents pour le choix des poids.
Les dix derniers matins admissibles sont réservés. Sur la partie antérieure, au moins 30 paires par composante
permettent un multiplicateur borné. Sur les dix matins réservés, on compare les corrélations entre le
ressenti et deux composites objectifs, avant plafonnement et sans le ressenti lui-même. Une corrélation
positive et un gain ≥0,02 sont exigés. La composante vasculaire doit en outre améliorer le modèle retenu,
être présente les dix matins et satisfaire le critère de corrélation partielle historique.
Le score affiché réintègre ensuite le ressenti. La sélection sur dix observations est bruitée, surtout
avec autocorrélation. Elle n’établit ni la causalité, ni un gain de performance. `recovery_validation`
décrit la sélection pour le prochain calcul, les poids du jour figurent dans `indices.recovery.components`.

## 3. Modèle d’état et expérience suivante

`state_model.rs` décompose capacité aérobie, charge cardio, contrainte mécanique et stress systémique.
Son estimation descriptive reste ajustée sur toute la série. Dès 42 jours, un rejeu distinct réserve
14 jours et fige constantes de temps, échelles et bruit sur l’historique précédent. Les observations VDOT
recalculées avec les seuils actuels sont exclues de ce rejeu. L’erreur de chaque signal est mesurée sur
le même état avant assimilation du matin. Le sommeil de la nuit est déjà connu. Les valeurs sont
donc des estimations conditionnelles au réveil. Les résidus physiologiques sont comparés à leur niveau
local, les notes au point neutre 3/5. Si l’erreur de référence est nulle, le gain reste indéfini.
La probabilité de disponibilité multiplie encore des probabilités marginales dépendantes.
Le modèle reste en observation, sans pouvoir prescrire.

### Prochaine architecture proposée, hors activation

1. **Figer les décisions.** Écrire localement un événement immuable par décision avec heure, version,
   qualité et provenance des entrées, prescriptions candidates, motif du choix et séance effectivement
   lancée. Distinguer une nouvelle mesure d’une correction de synchronisation. Une note saisie le soir
   ne devrait jamais servir d’entrée dans un rejeu du matin.
2. **Comparer des microcycles sur 14 jours.** Générer maintien, suppression du dernier bloc, maintien
   de l’allure avec récupération allongée, décalage et substitution facile. Verrouiller gardes, course,
   affûtage, séances déjà lancées et alertes avant calcul. Écarter les options qui rapprochent deux
   grosses contraintes mécaniques, y compris tennis et force des jambes. Conserver un front de compromis
   entre minutes spécifiques tenables, endurance facile et fatigue attendue à la prochaine séance clé.
   Ne compter aucun bénéfice fictif pour un scénario non exécuté.
3. **Mesurer la réponse propre à l’athlète.** Suivre sur parcours stable le pouls à vitesse fixée, la
   dérive après échauffement, le ressenti, la fraction des blocs tenus et les jambes le lendemain.
   Comparer par domaine et durée, pente, chaleur, vent, sommeil, garde et protocole de récupération.
   Séparer sRPE × minutes, charge cardiaque et charge mécanique. Une séance de tennis sollicite les
   appuis différemment d’un footing de même TRIMP. Pour la force, recueillir séries difficiles,
   répétitions en réserve et contacts pliométriques. Le détecteur de séries ne mesure pas ces variables.
4. **Évaluer avant promotion.** Audit chronologique par blocs successifs contre plan fixe, règles actuelles
   et médiane personnelle. Publier effectifs, données manquantes, erreur absolue sur coût à allure égale,
   calibration et score de Brier pour la tenue des blocs. Réserver un bloc final à l’évaluation indépendante
   et quantifier l’incertitude par rééchantillonnage de semaines. Les séances annulées restent censurées.
   Une comparaison prospective entre options équivalentes acceptables serait nécessaire pour attribuer un effet.
5. **Sommeil et capteurs.** Les 480 minutes fixes et les stades issus du poignet restent des approximations.
   Recueillir le besoin perçu et les siestes après garde, dissocier durée, continuité et décalage horaire.
   Valider les R-R et la dérive contre une référence thoracique à plusieurs intensités. Ne pas assimiler
   un seuil DFA-α1 à une mesure de lactate ou un délai de pouls à une pression artérielle.

## Sources et portée

- [Manresa-Rocamora et coll., 2021](https://pubmed.ncbi.nlm.nih.gov/34639599/) et [Schaffarczyk et Sperlich, 2026](https://pubmed.ncbi.nlm.nih.gov/42724227/). L’avantage moyen en performance du guidage par VFC reste incertain. La décision doit pouvoir être examinée.
- [Saw et coll., 2016](https://pubmed.ncbi.nlm.nih.gov/26423706/). Les mesures subjectives peuvent être sensibles aux changements de charge. Un ressenti corrélé à un score ne démontre pas la capacité à courir plus vite.
- [Haugen et coll., 2022](https://pubmed.ncbi.nlm.nih.gov/35362850/) et [Rosenblat et coll., 2025](https://pubmed.ncbi.nlm.nih.gov/39888556/). Beaucoup de volume facile et une spécificité progressive chez l’élite. Les comparaisons entre distributions polarisée et pyramidale ne dégagent pas de règle universelle. Les minutes de blocs et le temps en zones cardiaques sont des mesures différentes.
- [Schimpchen et coll.](https://pubmed.ncbi.nlm.nih.gov/36332619/) et [Daanen et coll.](https://pubmed.ncbi.nlm.nih.gov/22357753/). L’interprétation du coût sous-maximal et de la HRR dépend de la standardisation.
- [Frandsen et coll., 2025](https://pubmed.ncbi.nlm.nih.gov/40623829/) et [Impellizzeri et coll., 2020](https://pubmed.ncbi.nlm.nih.gov/32502973/). Cohorte de 5 205 coureurs sur la distance par séance et limites méthodologiques du ratio aigu/chronique.
- [Walsh et coll., 2021](https://pubmed.ncbi.nlm.nih.gov/33144349/). Individualiser les besoins de sommeil.
- [Busso et Chalencon, 2023](https://pubmed.ncbi.nlm.nih.gov/36791017/). En natation, la qualité d’ajustement d’un modèle de charge ne garantit pas sa valeur prédictive. Justification méthodologique, sans transfert direct des coefficients à la course.

Les seuils, pondérations et fenêtres de cette implémentation restent des hypothèses à valider localement.
Les sessions historiques ne sont pas toutes réanalysées à l’installation. Une ancienne HRR peut donc être
dépourvue de décompte de couverture. Aucun changement de schéma SQLite ni transfert hors téléphone.
