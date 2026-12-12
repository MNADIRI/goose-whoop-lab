# Modèle d'état unique (`state-2`)

`Rust/core/src/state_model.rs`. Calculé dans `whoop_lab::analyze` sous la clé `state_model`, en mode
**ombre** : rien dans l'app ne l'affiche encore, il tourne à côté des moteurs à règles pour être comparé.

## États (filtre de Kalman linéaire, pas d'un jour)

| État | Sens | Dynamique |
| --- | --- | --- |
| P | capacité aérobie (VDOT) | marche lente, monte avec la charge cardio chronique |
| F | charge cardio aiguë (jours types) | décroît en τ_F, nourrie par la charge du jour |
| M | charge mécanique (course + marche/6) | décroît en τ_M |
| S | stress systémique (maladie, sommeil, vie) | décroît en τ_S, nourri par la dette de sommeil |

Les charges chroniques C et Cm (moyenne exponentielle 28 j) donnent l'équilibre F − C, l'équivalent du TSB
(Banister, Kolossa 2017).

## Observations

VFC (ln RMSSD), FC de repos, température cutanée, fréquence respiratoire, jambes et énergie du check-in, VDOT
des séances (poids : course 3, relation 0,75, autre 1). Chaque canal physiologique est d'abord ramené à un
résidu par un modèle de niveau local ; le bruit estimé est aussi le plus petit changement utile (SWC).

## Ajustement et sorties

- Constantes de temps ajustées par grille sur la vraisemblance (τ_F, τ_M, τ_S).
- Évaluation chronologique distincte de l’estimation courante, décrite dans [la revue du plan](review/PLAN_7.md).
  Dès 42 jours, le moteur réserve les 14 derniers, ajuste paramètres et normalisation sur le passé et écarte le VDOT
  du rejeu. Le modèle connaît le sommeil écoulé et la charge antérieure. Il évalue tous les canaux sur le même état
  a priori, avant toute mise à jour des observations du matin. Une erreur de référence nulle donne un gain indéfini.
- Par jour : capacité, charge cardio et équilibre, charge mécanique, stress systémique, niveau et
  probabilités rouge/orange par dimension, probabilité d'être prêt pour une séance clé.
- Scénarios : 3 jours de repos, séance clé demain.
