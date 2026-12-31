# GMAO : calendrier, ordres de travail, pièces et stock (D1129)

## Résumé

La GMAO est livrée en packs, pour tout corps de métier de la maintenance. Le calendrier matérialise les dates des plans de maintenance (annexe B). Les ordres de travail, les pièces, le stock et les fournisseurs sont des objets et des liens (annexe C). Aucun type ni règle de métier n'entre dans le moteur. Ce document est pour les auteurs de packs et les développeurs du noyau.

Ce document vient de `ontology.md`. Ses annexes gardent leur lettre et leurs numéros d'origine, car le code et les autres documents les citent.

## Concepts

- **Plan de maintenance** : objet `maintenance_plan` qui porte la récurrence d'un entretien.
- **Occurrence** : plage que le matérialiseur écrit pour une date d'un plan.
- **Ordre de travail (OT)** : objet `work_order`, un travail à faire sur un objet.
- **Mouvement de stock** : objet `stock_movement`, une entrée ou une sortie de pièces. Personne ne le corrige.
- **Niveau de stock** : objet `stock_level`, le compte d'une pièce à un emplacement.

## Annexe B — Calendrier GMAO

La GMAO est un pack (D190). Le noyau gagne seulement ce qui sert aussi hors maintenance : la
propriété `recurrence` et l'état d'occurrence des plages. L'étude de l'existant (roadmap P2.20,
décision #26) est dans `research/gmao-calendar/` : une fiche par projet, `matrice.md`, `patterns.md`
(18 patterns, 9 anti-patterns) et `modele-cible.md`. La méthode, le corpus, les scénarios et les
hypothèses (B1 à B8, B12) sont dans `research/gmao-calendar/methode.md`. Le solveur d'optimisation et
le serveur CalDAV sont hors de l'étude.

### B11. Questions ouvertes

Tranché le 2026-12-31 par Shan :

- Un OT correctif est une plage réelle, de son début à sa fin. Elle s'affiche à côté des plages préventives prévues.

- Le calendrier est une vue générique des plages du noyau. La GMAO en est un usage.
- Un compteur produit une date prévisionnelle par le nœud forecast. La date est une proposition, et une personne planifie.
- La v1 porte les jours fériés, les astreintes, les horaires d'équipe et le mode hors ligne.
- L'horizon de matérialisation est un réglage de l'org, 90 jours par défaut.

### B13. Calendrier livré

```mermaid
---
config:
  layout: elk
---
flowchart LR
  ev[Objet créé, modifié ou archivé] --> m[Matérialiseur]
  occ[Occurrence modifiée] --> m
  tick[Balayage 6 h, un pod] --> m
  m --> d[Dates sur 90 jours]
  d --> r[(Plages rec:propriété:date)]
  m --> k{Occurrence touchée par un humain ?}
  k -- oui --> keep[Jamais réécrite]
  k -- non --> upd[Suit la règle et le titre]
```

```mermaid
stateDiagram-v2
  [*] --> planned
  planned --> due : lead_days atteint
  due --> late : fin prévue passée
  planned --> done : clôturer
  due --> done : clôturer
  late --> done : clôturer
  planned --> cancelled : annuler
  due --> cancelled : annuler
  late --> cancelled : annuler
```

- **Noyau** : `pnex-core/src/ontology/recurrence.rs`. Début, tous les N jours, semaines, mois ou
  ans, fin facultative, `floating`, durée, `lead_days`. 1000 dates au plus, fins de mois sans
  dérive. Pas de RRULE : il faudra `rrule` quand un plan demandera BYDAY ou une heure.
- **État** : `pnex_core::time_range::occurrence_state`, partagé par le serveur, l'UI et l'assistant.
- **Matérialiseur** : `services/ontology/recurrence.rs`, `HORIZON_DAYS` = 90. Les occurrences
  portent sur l'objet qui tient la récurrence, le plan. La cible se rejoint par `maintains`. Toute
  propriété `recurrence` de tout type produit ses plages.
- **Pack** : type `maintenance_plan`, lien `maintains` vers tout type, device compris.
- **UI** : `/calendar`, grille du mois native Dioxus. Le dialogue d'occurrence marque réalisée
  (date, temps passé), annule ou déplace. L'occurrence change seule, jamais le plan. La carte
  « Occurrences » de l'onglet Temps apparaît sur le plan et sur tout objet lié à lui.
- **Sécurité** : une plage d'objet exige le `write_role` du type (D182, D188). Le nœud
  `range_upsert` d'un flow déployé n'est pas concerné.
- **Assistant** : fiche `assistant-kb/calendar.md`, `list_calendar` (lecture),
  `propose_occurrence_change` (rien n'est écrit, même règle `scope_writable` que l'API).

## Annexe C — GMAO générique : ordres de travail, pièces, stock, fournisseurs, QR

La GMAO vaut pour tout corps de métier de la maintenance. Elle repose sur la collecte et la mesure
existantes : devices, séries d'objets, alertes, calendrier. Aucun type ni règle de métier n'entre
dans le moteur. Un métier ajoute au besoin sa couche `maintenance_<métier>`.

### C1. Choix (Shan, 2026-11-12)

| Sujet | Choix |
|---|---|
| Ordre de travail (OT) | Objet `work_order` du pack Maintenance. La procédure des Pages s'y rattachera plus tard |
| Stock de pièces | Par emplacement (magasin, site, véhicule), seuil de réapprovisionnement, sortie à la clôture d'un OT |
| Fournisseurs et prix | Les `organization` du graphe (pack `investigation`, partagé avec le CRM). Pas de type « fournisseur » |
| QR code | Sur la fiche de chaque objet, planche d'étiquettes imprimable, scan dans l'app mobile |
| Client (D1129, 2026-12-09) | Lien `operates` (« exploite ») d'une `organization` ou d'une `person` vers un `site`. Il sert tout métier : le client d'une entreprise d'intervention, un particulier ou l'entreprise qui fait sa propre maintenance. Pas de type « client » |

### C2. Modèle

```mermaid
classDiagram
  direction LR
  work_order --> Objet : work_order_on
  work_order --> maintenance_plan : from_plan
  work_order --> spare_part : uses_part
  spare_part --> Objet : fits
  organization --> spare_part : supplies
  organization --> site : operates
  stock_movement --> spare_part
  stock_movement --> stock_location
  stock_level --> spare_part
  stock_level --> stock_location
```

- `work_order` : référence unique, nature (`preventive`, `corrective`, `inspection`, `improvement`),
  état, priorité, dates, compte rendu, heures, emplacement d'où sortent les pièces. Les états sont
  `requested`, `planned`, `in_progress`, `on_hold`, `done`, `cancelled`. Depuis la version 1.13.0,
  l'état est un processus : le pack déclare ses transitions (`business-automation.md` §3.11).
- `stock_movement` : le stock est un journal. Un mouvement porte une pièce, un emplacement, une
  quantité signée, un motif, une date et un OT. Personne ne corrige un mouvement : on en ajoute un.
- `stock_level` : une ligne par pièce et emplacement, `on_hand` calculé, seuil `min_quantity`,
  drapeau `below_min`.
- Pack `maintenance_partners` (`requires: [maintenance, investigation]`) : `supplies` (prix `money`,
  référence fournisseur, délai, minimum, préféré), `assigned_to` (technicien), `performed_by`
  (sous-traitant), `manufactures`, `operates` (client d'un site, D1129).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  wo[OT done] --> f1[Flow pièces sorties, chaque heure]
  f1 --> mv[(stock_movement wo:OT:pièce)]
  f1 --> mk[OT : pièces sorties le]
  mv --> f2[Flow niveaux de stock, chaque heure]
  f2 --> lv[(stock_level)]
  lv --> bm[below_min]
```

Les deux flows sont des modèles en brouillon. L'installation ne les déploie jamais (D123). La clé
`wo:<OT>:<pièce>` rend le rejeu sans doublon. Un OT sans emplacement attend. Le flow des niveaux
écrit seulement les niveaux qui changent.

Limites connues :

- 500 niveaux et 1000 couples pièce × emplacement par passe.
- Un niveau sans mouvement n'est jamais signalé sous le seuil.
- Un OT dont une partie des mouvements s'écrit est marqué quand même.

Les nomenclatures, références de pièces et variantes d'équipement sont dans `parts-docs.md`
(D960–D971, lots PD0 et PD1).

### C3. Lots suivants

| Lot | Contenu |
|---|---|
| C-QR1 | Codé avec PD1a : QR sur la fiche objet, URL courte vers un jeton `qr_tags` (D962, `parts-docs.md` §5), planche d'étiquettes, planches vierges (D963) |
| C-QR2 | Scan dans l'app mobile : caméra, puis objet ouvert |
| C-PV | OT préventif créé depuis une occurrence de plan qui devient due |
| C-AL | Une alerte d'un device lié à un équipement propose un OT correctif |
| C-DOC | Document d'intervention par métier : modèle de page du pack métier, rempli depuis l'OT |
| C-ACH | Demande d'achat depuis un niveau sous le seuil, fournisseur préféré proposé |
| C-UI | File des OT d'un technicien, fiche pièce avec stock et prix par fournisseur |

## Reste à faire

- **Calendrier GMAO** : compteur (S2 en heures de marche), équipes et vue de charge, Gantt d'arrêt,
  flux `.ics`, proposer `start_maintenance` à l'ouverture d'une occurrence, jours en UTC.
- **Étude GMAO** : jouer les 6 scénarios (`research/gmao-calendar/methode.md` B6) sur Atlas, Odoo et EventCalendar. Relire `modele-cible.md`.
  Vérifier qu'aucun extrait de code tiers n'est dans `research/`.
- **Annexe C** : lots C-QR2 à C-UI (§C3). C-QR1 est codé.
- **Questions de Shan** : B11 est tranchée. Reste à coder.
