# Relations d'affaires : écosystème, concurrence, contrats et litiges

| | |
|---|---|
| **Roadmap** | P2.54 |
| **Statut** | BR0 à BR5 codés le 2026-12-14. Le reste est au §7. |
| **Repose sur** | `ontology.md` (liens datés D179, provenance D184), `crm.md` (D329–D343, D448), `cases.md` (versements K55, détention K56), `due-diligence.md` (D468–D483), pack `contracts` (D1248–D1251), `operational-platform.md` (D998) |

## 1. Résumé

Le pack `crm` suit une vente entre l'org et un compte. Il ne dit presque rien des relations entre les entreprises elles-mêmes. Le pack `business_relations` ajoute ces relations : qui fournit qui, qui affronte qui, qui a gagné un appel d'offres, qui est en litige, qui a versé combien. Il sert la vente, l'analyse concurrentielle, les enquêtes et la due diligence. Une carte « Écosystème » montre ces relations autour d'une entreprise.

## 2. Concepts

- **Relation** : un lien direct et daté entre deux entreprises, avec sa nature et sa source.
- **Affaire** : un objet qui réunit plusieurs parties, avec ses dates, ses montants et ses étapes. Un appel d'offres, un contrat, un litige et une opération sont des affaires.
- **Partie** : une entreprise ou une personne liée à une affaire, avec un **rôle** (acheteur, candidat, demandeur…).
- **Appel d'offres** (`tender`) : une consultation ouverte par un acheteur. Un **lot** est un appel d'offres lié à son parent.
- **Candidature** (`bids_on`) : la participation d'une entreprise à un appel d'offres, avec son rôle, son prix, son rang et son résultat.
- **Contrat** (`contract`) : un accord signé avec un client. Il vit dans le pack `contracts`, au-dessus de `crm`.
- **Litige** (`dispute`) : un conflit entre des parties, devant un juge ou non.
- **Opération** (`deal`) : une acquisition, une fusion, une scission, une levée de fonds ou une coentreprise.
- **Décision d'autorité** (`authority_decision`) : une amende, une sanction, un agrément ou une procédure collective.
- **Produit** (`product`) : un produit ou un service qu'une entreprise fabrique, vend ou utilise.
- **Programme industriel** (`industrial_program`) : un avion, un navire, un réacteur ou un chantier auquel plusieurs entreprises participent.
- **Segment de marché** (`market_segment`) : un couple métier et zone où des entreprises visent les mêmes clients.
- **Prix relevé** (`price_point`) : un prix vu un jour, avec sa source.
- **Point concurrentiel** (`competitive_point`) : une force, une faiblesse ou une objection, et la réponse à donner.
- **Droit de propriété intellectuelle** (`ip_right`) : un brevet, une marque, un dessin ou un droit d'auteur.
- **Lien symétrique** : un lien qui vaut dans les deux sens. « Est concurrent de » en est un.
- **Notre société** : une `organization` avec `own_company` vrai. Un groupe peut en avoir plusieurs.
- **Certitude** : `confirmed` (acte ou source officielle), `reported` (presse, tiers) ou `supposed` (déduit, à valider).

```mermaid
classDiagram
  class Organization["Entreprise"]
  class Tender["Appel d'offres"]
  class Dispute["Litige"]
  class Deal["Opération"]
  class Decision["Décision d'autorité"]
  class Product["Produit"]
  class Program["Programme industriel"]
  class Segment["Segment de marché"]
  Organization --> Organization : relations directes
  Organization --> Tender : buys_through, bids_on
  Organization --> Dispute : litigates_in
  Organization --> Deal : takes_part_in_deal
  Decision --> Organization : decided_about
  Organization --> Product : makes, uses_product
  Product --> Program : component_of
  Organization --> Program : works_on
  Organization --> Segment : targets_segment
  Dispute --> Tender : dispute_about
```

## 3. Fonctionnement

### 3.1 Lien, affaire ou événement

```mermaid
---
config:
  layout: elk
---
flowchart TD
  Q{Que dit le fait ?} -->|un état qui dure entre deux entreprises| L[Relation : lien daté]
  Q -->|plusieurs parties, étapes ou montants| A[Affaire : objet + rôles]
  Q -->|un moment précis| E[Événement : objet event]
  E -->|de l'argent change de main| V[Versement K55 : payer, payee]
```

La règle évite deux défauts. Un lien ne porte pas trois parties. Un objet par relation simple rend le graphe illisible.

### 3.2 Relations directes

| Lien | Se lit | Attributs propres |
|---|---|---|
| `supplier_of` | A fournit B (une société ou un site) | `kind`, `what`, `yearly_amount`, `share_of_purchases`, `share_of_revenue`, `sole_source`, `critical`, `approved` |
| `competes_with` | A est concurrent de B (symétrique) | `strength`, `where` |
| `partners_with` | A est partenaire de B (symétrique) | `kind`, `exclusive` |
| `distributes` | A distribue une société ou un produit | `kind`, `territory`, `exclusive` |
| `refers_business_to` | A apporte des affaires à B | `commission` |
| `reference_of` | A est une référence client de B | — |
| `advises` | A conseille B | `kind` (droit, audit, banque, assurance…) |
| `funds` | A finance B ou un programme | `kind` (prêt, subvention, caution…), `amount`, `due_on` |
| `insures` | A assure B | `risk`, `ceiling` |
| `leases_to` | A loue un bien à B | `what`, `yearly_amount` |
| `succeeds` | A succède à B | `kind` (nom, fusion, scission, transfert) |
| `refuses_business_with` | A refuse de travailler avec B | `kind` (déréférencé, exclu, non-concurrence…) |
| `founded` | A a fondé B | — |

Chaque lien porte aussi `certainty`, `source`, `retrieved_on` et `note`. Ses dates sont celles du lien (D179). Une relation finie reste lisible : « était fournisseur jusqu'en 2025 ».

Un lien symétrique se range une seule fois par paire, dans un ordre fixe. L'ordre de saisie ne compte pas. Une requête le suit depuis chaque bout.

Restent dans leur pack : `subsidiary_of`, `manages`, `owns`, `employs`, `member_of` et `exhibits_at`.

### 3.3 Appel d'offres

```mermaid
stateDiagram-v2
  [*] --> announced
  announced --> open
  open --> under_review : date limite passée
  under_review --> awarded
  under_review --> unsuccessful
  open --> cancelled
  under_review --> cancelled
  awarded --> challenged : recours
  challenged --> awarded
  challenged --> cancelled
  awarded --> [*]
```

- `tender` porte la référence, l'objet, la procédure, le code CPV, les montants estimé et attribué, la durée, les critères et les dates.
- `buys_through` relie l'acheteur, avec son rôle.
- `bids_on` relie chaque candidat : `role` (`sole`, `lead`, `co_contractor`, `subcontractor`), `result` (`invited`, `pending`, `shortlisted`, `won`, `lost`, `rejected`, `withdrawn`, `declined`), `incumbent`, `price`, `rank`, `score`, `share` et `reason`.
- `lot_of` relie un lot à sa consultation. `renews` relie la relance d'un même besoin.
- Dans `crm`, `pursues` relie une opportunité à son appel d'offres. `faces` dit qui d'autre est en lice, et `lost_to` qui a gagné contre nous.

Le face-à-face se calcule à la lecture (D1265) : qui affronte qui, combien de fois et avec quel résultat. Il ne se stocke pas.

### 3.4 Litige, opération et décision

- `dispute` porte la nature (impayé, qualité, brevet, concurrence…), la voie, la juridiction, le numéro, les montants réclamé et accordé, et l'état.
- `litigates_in` relie chaque partie avec son rôle (demandeur, défendeur, avocat…) et son issue (`won`, `lost`, `partial`, `settled`).
- `appeal_of` relie un appel à la première décision. `dispute_about` relie l'objet du litige, quel que soit son type.
- `deal` porte la nature, l'état, le montant et la part acquise. `takes_part_in_deal` donne le rôle de chaque partie.
- `authority_decision` porte l'autorité, la nature (amende, agrément, rappel, procédure collective…), le montant et les dates. `decided_about` relie la cible.

### 3.5 Produit, programme et marché

- `makes`, `uses_product` et `distributes` relient une société à un produit. `rivals` relie deux produits entre lesquels un client choisit.
- `component_of` relie un produit à un autre produit ou à un programme. `works_on` dit la place d'une société dans le programme (maître d'œuvre, rang 1, rang 2…).
- `targets_segment` porte la part de marché, le rang et la position.
- `price_of` et `point_about` relient un prix relevé et un point concurrentiel à une société ou à un produit.
- `holds_right`, `licensed_to` et `protects` relient un droit de propriété intellectuelle.

### 3.6 Les cas couverts

| Phrase du métier | Comment PNeX l'écrit |
|---|---|
| A fournit les pièces pour B | `supplier_of`, `kind: goods`, `what` |
| A fournit les pièces du programme X | `works_on` avec son rang, ou `makes` un produit puis `component_of` |
| A est le seul fournisseur de B | `supplier_of`, `sole_source` |
| A est concurrent de B | `competes_with`, ou face-à-face calculé sur les appels d'offres |
| A a remporté l'appel d'offres contre B et C | trois `bids_on` : `won`, `lost`, `lost` |
| A a répondu en groupement avec B | deux `bids_on` : `lead` et `co_contractor` |
| Nous avons perdu contre A | `lost_to` de l'opportunité, ou `bids_on` de notre société |
| A est le titulaire sortant | `bids_on`, `incumbent` |
| A a délogé B chez C | `supplier_of` de B terminé, celui de A ouvert |
| Nous avons un contrat avec B jusqu'en 2028 | `contract` du pack `contracts` |
| A a un contrat avec C, deux sociétés tierces | `party_to` (§7, BR7). En attendant : `supplier_of`, ou `uses_product` avec sa fin de contrat |
| A a attaqué B en justice et a perdu | `dispute` : A `claimant` et `lost` |
| A a versé 2 M€ à B | événement avec `amount`, `payer` et `payee` (K55) |
| A finance B, A cautionne B | `funds`, `kind: loan` ou `guarantee` |
| A a racheté B, A et B ont fusionné | `deal`, puis `subsidiary_of` ou `succeeds` |
| A et B ont créé une coentreprise | `deal` de nature `joint_venture`, puis deux `owns` |
| A a été condamné à une amende | `authority_decision`, `kind: fine` |
| A est en redressement | `authority_decision`, `kind: insolvency` |
| A vend 20 % moins cher que B | deux `price_point` |
| Les clients reprochent X à A | `competitive_point`, `kind: objection` |
| A a un brevet que B utilise | `ip_right` : `holds_right` et `licensed_to` |
| A a déréférencé B | `refuses_business_with`, `kind: delisted` |
| A et B fournissent le même client | calculé depuis `supplier_of` |
| A et B partagent un dirigeant | deux `manages`, trouvés par le chemin K51 |
| Un salarié de A est passé chez B | deux `employs` datés |
| A expose au même salon que B | deux `exhibits_at` (pack `watch`) |
| A a le même avocat ou la même banque que B | calculé depuis `advises` |
| A dépend à 40 % de B | `supplier_of`, `share_of_purchases` |

### 3.7 D'où viennent les faits

| Source | Ce qu'elle donne | Ce qu'elle ne donne pas |
|---|---|---|
| DECP (déjà lue par `decp_awards`) | acheteur, titulaires, montant, durée | les perdants |
| BOAMP (déjà lu par `boamp_tenders`) | consultation, acheteur, date limite | les perdants, en général |
| BODACC (déjà lu) | procédures collectives, cessions | les litiges entre entreprises |
| Presse (pack `watch`) | contrats, procès, rachats | des faits sûrs : toujours à valider |
| Comptes rendus de rendez-vous | concurrents en place, prix, dates de fin | une preuve écrite |
| Saisie | tout | — |

Les imports `decp_awards` et `boamp_tenders` écrivent un `tender` à côté de l'actualité (D1269). DECP relie l'acheteur et les titulaires quand ils existent déjà dans l'org. L'import ne crée jamais une société inconnue.

Un fait affirmé par une source officielle entre par l'import. Un fait lu dans un texte par un modèle passe par une proposition (D998, D1135).

### 3.8 Carte « Écosystème »

La carte est l'onglet Hiérarchie de la page de l'entreprise. Une application cliente lit la même route.

```mermaid
---
config:
  layout: elk
---
flowchart TD
  G[Groupements] --> M[Maison mère]
  M --> S1[Filiale sœur]
  M --> E[Entreprise ouverte]
  M --> S2[Filiale sœur]
  E --> F[Ses filiales]
  P[Fournisseurs] --> E
  E --> C[Clients]
  E --- K[Concurrents]
  E --- A[Contrats, appels d'offres, litiges]
```

- La hiérarchie `ecosystem` monte d'abord au sommet du groupe (`up`), puis redescend. L'entreprise ouverte est mise en évidence.
- Le groupement de la maison mère s'affiche avec sa provenance (`inherited`) : « est membre de FÉDÉRATION X via ACME ».
- Autour de l'arbre se lisent les liens de l'entreprise ouverte seule (`around`). Les personnes d'une filiale sœur n'y sont pas.
- Un groupe `shared` trouve les sociétés liées aux mêmes objets : mêmes appels d'offres, mêmes clients, mêmes conseils.
- Un arbre s'arrête à 500 éléments et un groupe à 50. Le chemin vers l'entreprise ouverte n'est jamais coupé.

## 4. Exigences

1. Le pack `business_relations` doit dépendre de `companies` seulement. `prospecting_b2b`, et donc `crm`, doit le réutiliser.
2. Le moteur ne doit contenir aucune clé propre au pack (D441).
3. Chaque relation et chaque rôle doit porter une certitude et une source.
4. Une candidature perdue doit rester lisible après l'attribution.
5. Une entreprise peut être à la fois cliente, fournisseur et concurrente.
6. Un montant doit garder sa devise. Aucune somme ne doit mêler deux devises (K54).
7. Un fait extrait par un modèle doit passer par une proposition.
8. Un face-à-face calculé ne doit jamais s'écrire comme un lien.
9. Un litige ne doit accepter une personne physique que comme conseil, expert ou représentant. Le pack le dit, le serveur ne le contrôle pas encore.
10. Un lien symétrique doit refuser son double, quel que soit l'ordre des deux bouts.
11. Un attribut comparé que l'appelant ne peut pas lire ne doit laisser que le nombre de rencontres (D443).
12. La carte doit afficher le nombre d'éléments non montrés quand elle coupe une liste.

## 5. Décisions

| # | Décision | Choix |
|---|---|---|
| D1260 | Un pack `business_relations` | pack générique sous `prospecting_b2b` ; lien, affaire ou événement selon la règle du §3.1 ; le rôle est un attribut du lien ; un versement reste un événement (K55) |
| D1261 | Certitude commune | `confirmed`, `reported`, `supposed` sur toute relation |
| D1262 | Lien symétrique | `symmetric` sur un type de lien : mêmes types et même nom aux deux bouts, un ordre fixe par paire |
| D1263 | Hiérarchie montante et Écosystème | `up`, `inherited` et `around` dans un pack ; même route que les autres hiérarchies |
| D1264 | Notre société | propriété `own_company` d'une `organization`, pas un réglage : un groupe a plusieurs sociétés |
| D1265 | Face-à-face | calculé à la lecture, jamais stocké |
| D1266 | Statut commercial réduit | `competitor` et `partner` quittent `account_status` et deviennent des liens |
| D1267 | `uses_solution` supprimé | par `supplier_of` et `uses_product` |
| D1268 | L'opportunité et ses rivaux | `pursues`, `faces` et `lost_to` dans `crm` |
| D1269 | Marchés publics | DECP et BOAMP écrivent des `tender` |
| D1270 | Contrats de tiers | `party_to` ira dans le pack `contracts`, pas ici |

## 6. Interfaces

### 6.1 Ruptures

| Changement | Reprise des données |
|---|---|
| `account_status: competitor` ou `partner` | un lien `competes_with` ou `partners_with` avec notre société |
| `uses_solution` | un lien `supplier_of` dans l'autre sens, ou `uses_product` |

**Attention :** changer ces statuts avant de monter le pack. Sinon, la fiche garde un statut que le serveur ne prend plus, et on ne peut plus la changer.

### 6.2 Moteur

```yaml
link_types:
  - { key: competes_with, symmetric: true }
hierarchies:
  - key: ecosystem
    up: [{ link: subsidiary_of }]
    steps: [{ link: subsidiary_of, inverse: true }]
    inherited: [member_of]
    around:
      - { link: supplier_of, name: Suppliers, inverse: true, side: before }
      - { link: bids_on, name: Met on tenders, shared: true, by: result }
```

`GET /api/v1/ontology/objects/{id}/hierarchy?key=ecosystem` renvoie `nodes` (avec `current`), `inherited` et `around`. Sans `key`, la route choisit la hiérarchie qui monte depuis ce type d'objet.

Le nom `supplies` est déjà pris par `maintenance_partners` (une entreprise vers une pièce détachée). Il garde ce sens.

## 7. Reste à faire

- **BR6** : lire la presse et les comptes rendus, et proposer des relations avec leur citation.
- **BR7** : ajouter `party_to` au pack `contracts` pour les contrats entre deux tiers.
- **BR8** : relier `bids_on` aux mandataires et cotraitants, que DECP ne distingue pas.

Les choix de Shan :

- **Q-BR3** (tranchée le 2026-12-31 par Shan) : les litiges viennent aussi de la jurisprudence. La source vient du chantier de recherche juridique (`legal-research.md`).
- **Q-BR4** (tranchée le 2026-12-31 par Shan) : un litige reçoit un marquage par défaut, posé par le pack. Seuls les membres habilités le lisent (D801). À coder : un pack ne peut pas encore poser un marquage par défaut sur un type (`governance.md` §7).
- **Q-BR6** (tranchée le 2026-12-31 par Shan) : un juriste valide le stockage des litiges avant la première org cliente.
