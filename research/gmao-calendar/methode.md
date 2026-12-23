# Méthode de l'étude « Calendrier GMAO »

Ces sections viennent de l'annexe B de `docs/architecture/gmao.md`. Elles gardent leurs numéros. L'annexe B garde les questions ouvertes (B11) et le calendrier livré (B13).

## B1. Objectif

Étudier des projets open source sur quatre plans : modèle métier, UX, moteur de récurrence,
optimisation. En tirer des règles en langage naturel, puis écrire le code depuis zéro en Rust.

## B2. Règles d'étude (clean-room)

PNeX est sous MIT. Une partie du corpus est sous copyleft.

| Règle | Détail |
|---|---|
| Aucun extrait de code dans les notes | Ni copier-coller, ni pseudo-code calqué sur une source copyleft |
| Comportements, pas implémentations | « La date suivante part de la clôture de l'OT » oui, « la fonction X appelle Y » non |
| Schéma au niveau concept | Entités, relations, états. Jamais les noms de tables ou de colonnes |
| Captures en usage interne | `shots/` n'est pas versionné |
| Séparation | Notes dans `research/gmao-calendar/`. Le code part du PRD, pas des notes |
| Projets permissifs aussi | Réécrire par défaut. Seules des crates MIT/BSD/Apache vérifiées s'utilisent telles quelles |

## B3. Corpus

Modèle métier : Atlas CMMS, Odoo Maintenance, ERPNext, openMAINT (copyleft). UI : EventCalendar,
FullCalendar core, Frappe Gantt (MIT). Moteur : `rrule`, `icalendar` (MIT / Apache-2.0), RustiCal
(AGPL, étude seulement). Contraintes : quickstart Timefold (Apache-2.0).

## B4. Méthode par projet

```mermaid
---
config:
  layout: elk
---
flowchart LR
  run[Lancer avec un jeu réaliste] --> ux[Jouer les 6 scénarios B6]
  ux --> mod[Lire le modèle au niveau concept]
  mod --> src[Lire une source pour une règle précise]
  src --> cap[Captures dans shots/]
  cap --> v[Verdict : reprendre, améliorer, éviter]
```

Le jeu réaliste compte 3 sites, 20 équipements, 3 équipes et 10 plans préventifs mixtes. Chaque
projet a sa fiche `research/gmao-calendar/<projet>.md`.

## B6. Scénarios communs

| # | Scénario | Observation |
|---|---|---|
| S1 | Graissage tous les 3 mois sur une pompe | saisie, aperçu des dates |
| S2 | Vidange toutes les 500 h de marche | déclencheur compteur |
| S3 | Décaler une occurrence sans toucher la règle | exception ou modification de série |
| S4 | Clôturer un OT en retard de 10 jours | échéance fixe ou flottante |
| S5 | Charge d'une équipe sur 4 semaines | vue ressource, conflit |
| S6 | Arrêt de 3 jours avec 8 OT dépendants | Gantt, dépendances |

## B7. Grille comparative

`research/gmao-calendar/matrice.md` note chaque projet de 0 à 3 par critère : récurrence, compteur,
fixe ou flottant, matérialisation, vues, Gantt, glisser-déposer, conflits, mobile, interop,
performance.

## B8. Hypothèses de modèle

| Hypothèse | État |
|---|---|
| Un plan se rattache à tout objet, device nu compris | fait : lien `maintains` (B13) |
| Déclencheur date | fait : propriété `recurrence`, sans RRULE |
| Déclencheur compteur (heures de marche) | ouvert : propriété `series` (D181) |
| Déclencheur condition (alerte de flow) | ouvert : flows, notifications (D86) |
| Mode `fixed` ou `floating` | fait : champ `floating` |
| Occurrence = plage D182 sur un horizon glissant | fait : plage de l'objet plan, 90 jours |
| OT = procédure instanciée des Pages (`pages.md` P9) | remplacé : OT = objet `work_order` (annexe C1) |
| Action au début d'une occurrence | ouvert : action D183, exécutée par un flow (D123) |
| Ressources : technicien, équipe, compétence | partiel : `assigned_to` (annexe C2) |
| Assistant | fait : il propose, il n'écrit jamais en silence |

## B12. État de l'étude

L'étude documentaire est faite, sans instance lancée. Aucun projet ne couvre à la fois modèle, vue
de charge et Gantt. Le compteur est partout manuel. FullCalendar premium est exclu par sa licence.
