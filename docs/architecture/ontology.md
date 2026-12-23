# Noyau ontologique : objets, liens, temps, actions (D176–D191, D367–D370, D589, D1437–D1452)

| | |
|---|---|
| Statut | Noyau livré en 0.2.0 (lots L0–L5, 2026-10-10). Actions D183 livrées le 2026-10-13. D367, D368, D369 et D1057 livrés. Ontologie complète (D1437–D1452, §12) : PRD, rien n'est codé |
| Numérotation | **D176…D191**, **D367…D370**, **D589**, **D1220**, **D1243…D1247**, **D1437…D1452**. Décision « étiquettes et ontologie » sans numéro (§4) |
| Repose sur | `docs/journal/inventory.md` D42 (couche Resource), D43 (placements), D69 (recherche), `media.md` (D159–D175), `viz.md`, `ai-assistant.md` (D123, D142–D145), `security.md` (R1–R23) |
| Sécurité | Chaque changement passe `security.md` §6 |

## Résumé

Le noyau ontologique donne à PNeX un modèle d'objets métier que l'org définit elle-même. Tout ce que
PNeX connaît est un objet typé, relié à d'autres objets, porteur de temps. Chaque fait dit d'où il
vient, et l'humain peut agir depuis l'objet. Le noyau ne connaît aucun métier : les métiers vivent
dans des packs. Ce document fixe le modèle, ses règles de lecture et d'écriture, le stockage graphe
(annexe A) et la GMAO livrée en packs (annexes B et C).

## Concepts

- **Objet** : une chose du monde réel (pompe, site, chaîne, personne). Il a une identité UUID dans
  `objects`, un type, un titre, des propriétés et une validité `valid_from` / `valid_to`.
- **Type système** : type déclaré dans le code (`device`, `flow`, `media_asset`…). Son contenu reste
  dans sa table native.
- **Type d'org** : type que l'org déclare en données (`object_types`, versions en ajout seul).
- **Propriété** : fait typé d'un objet. Une **propriété temporelle** (`series`, `events`) désigne
  des données dans O2, elle ne les copie pas.
- **Lien** : relation typée et datée entre deux objets, avec des attributs et une provenance.
- **Liaison** : lien système `measures` qui relie une capability d'un device à une propriété
  `series` d'un objet.
- **Containment** : arbre de rangement à un seul parent (site › ligne › machine).
- **Plage** : intervalle de temps (`time_ranges`) sur un objet.
- **Action** : opération déclarée sur un type et exécutée par un flow déployé.
- **Provenance** : origine d'un fait (`source_ref`), journalisée dans le stream O2 `object_changes`.
- **Pack** : ensemble YAML versionné de types, liens, actions, réglages, fonctions, flows et requêtes
  nommées. Décidé, non codé : aussi des connecteurs (`pipelines.md` D1232).
- **Couche d'org** : ce que l'org surcharge dans un pack (réglages, libellés, couleurs).
- **Proposition** : écriture machine en attente d'une décision humaine (D367).
- **Définition** : phrase qui dit ce que représente un type, une propriété ou un type de lien (D1220).
- **Identité** : jugement qui dit que deux objets sont, ou ne sont pas, la même entité réelle (D1402).
- **Groupe d'identité** : objets reliés de proche en proche par des liens `same_as` ouverts (D1403).
- **Indice** : ce que deux objets d'un type partagent, ou ce qui les oppose, avec son poids (D1405).
- **Étiquette** : classement libre `clé:valeur` d'un objet, sans schéma (D42, D218).

```mermaid
classDiagram
  direction LR
  Pack "1" --> "*" Type : déclare
  Type "1" --> "*" Propriete : schéma
  Type "1" --> "*" Action : déclare
  Objet "*" --> "1" Type : est un
  Objet "1" --> "*" Lien : source ou cible
  Objet "1" --> "*" Plage : porte
  Objet "1" --> "*" Objet : contient
  Proposition --> Objet : modifie
  Proposition --> Lien : ouvre
```

## 1. Fonctionnement

### 1.1 Les cinq primitives et leurs stockages

```mermaid
---
config:
  layout: elk
---
flowchart LR
  ui[UI, assistant, flows] --> q[Requête D185]
  q --> obj[(objects + tables natives)]
  q --> lk[(resource_edges)]
  q --> o2[(O2 séries et événements)]
  ui --> act[Action D183]
  act --> bus[Bus Valkey]
  bus --> flow[Flow déployé]
  ui --> wr[Service d'écriture]
  wr --> obj
  wr --> lk
  wr --> prov[(O2 object_changes)]
```

Toute lecture passe par un point unique, la requête D185. Toute écriture passe par le service
partagé entre l'UI, l'API et l'assistant. Le service écrit la provenance de chaque fait dans
`object_changes`. Les octets et la télémétrie restent dans leurs stockages : MediaStore et O2.
L'ontologie les désigne par identifiant.

### 1.2 Identité d'un objet

```mermaid
---
config:
  layout: elk
---
flowchart LR
  nat[Écriture native] --> trg[Trigger pnex_object_identity]
  trg --> id[(objects)]
  del[Suppression native] --> cls[Trigger pnex_object_close]
  cls --> vt[valid_to posé]
  org[Écriture d'objet d'org] --> id
  edge[Insertion de lien] --> fk[Trigger : deux identités]
  fk --> id
```

PostgreSQL écrit l'identité d'un objet système dans la même transaction que la ligne native. Les
seeds et les chemins chauds reçoivent donc leur identité sans code applicatif. Le trigger de mise à
jour porte seulement sur la colonne de titre. Une écriture de présence ou d'état ne le déclenche
jamais. Une suppression ferme l'identité, elle ne l'efface pas.

### 1.3 Cycle de vie d'un lien

```mermaid
stateDiagram-v2
  [*] --> Ouvert : créer
  [*] --> Clos : créer avec valid_to
  Ouvert --> Ouvert : modifier les attributs
  Ouvert --> Clos : fermer
  Clos --> Clos : modifier les attributs
  Clos --> [*] : purge de l'org
```

Fermer un lien pose `valid_to`. Le lien reste dans l'historique. Un lien créé avec `valid_to`
s'écrit directement comme historique, même si la paire a déjà un lien ouvert. Seuls les liens
ouverts sont uniques par paire et comptent pour la cardinalité. `valid_to` ne peut pas être futur.
Une fin annoncée va dans un attribut, par exemple `planned_end`. Les extrémités, le type et la
validité d'un lien ne changent pas : il faut fermer le lien et en créer un autre.

## 2. Principes

Le noyau capte des sources, les rattache à des objets typés et les relie dans le temps. Il permet
d'agir et dit d'où vient chaque fait. Il a cinq primitives, et rien d'autre.

| Primitive | Question |
|---|---|
| **Objet** | De quoi parle-t-on ? |
| **Lien** | Comment ces choses sont-elles reliées, et depuis quand ? |
| **Temps** | Que s'est-il passé, quand, et sur quelle plage ? |
| **Action** | Que peut-on faire sur cet objet, qui l'a fait, avec quel résultat ? |
| **Provenance** | D'où vient chaque fait, et peut-on le rejouer ? |

Le noyau tourne sur PostgreSQL, d'un seul serveur au cluster. Le capteur à 3 € et l'objet métier
vivent dans le même modèle. L'ontologie est optionnelle : un device sans objet rattaché fonctionne
normalement.

## 3. Non-objectifs

- **Base graphe dédiée** : tout reste dans PostgreSQL (annexe A, D589).
- **Notebook Python** : le calcul passe par les flows, les fonctions et le carnet Starlark, qui lit
  seulement (D1314, `notebooks.md`). Le tableau local d'une page est admis, car une formule lit
  seulement (`pages.md` P7b).
- **Fédération implicite entre orgs** : le partage entre orgs est explicite et contractuel (D567).
- **Décision par l'IA** : l'assistant propose, l'humain ou un flow déployé agit (D123).

La parité fonctionnelle avec les plateformes opérationnelles n'est plus un non-objectif depuis D551
(`operational-platform.md`).

## 4. Décisions

### D176 — Les types d'objets sont des données, versionnées

Un type d'org vit dans `object_types` et `object_type_versions`, en ajout seul. Une version porte le
schéma des propriétés, les règles de containment et les actions. Une écriture donne
`expected_version`, sinon le serveur répond 409. Les types système sont déclarés dans
`pnex_core::ontology` et ne se suppriment pas. Une ligne d'org sous une clé système est une
**extension** : elle ajoute des propriétés, sans toucher aux colonnes natives. Le noyau dérive les
règles de containment du registre des types. Le `KindSpec` écrit à la main n'existe plus.

### D177 — Identité universelle, contenu natif en place

Chaque objet, système ou d'org, a une ligne d'identité dans `objects` : UUID, `org_id`, `type_id`,
titre, `valid_from` / `valid_to`. Le contenu natif d'un type système reste dans sa table, en 1:1,
avec une FK vers `objects.id`. `objects.native_id` garde la clé native en texte. Les liens ont de
vraies FK vers `objects.id`. Les propriétés d'un objet d'org sont un document JSONB validé par
schéma, pas une table par propriété. Un index GIN couvre l'égalité sur toutes les propriétés.

Raison : déplacer les devices dans une table générique casserait `/ws/device`, la présence et l'OTA,
sans gain. Les options écartées sont dans l'annexe A2.

### D178 — Propriétés typées, y compris temporelles

`pnex-core` porte le format des propriétés (`PropertyDef`). Le front (wasm32) et le back valident
avec le même code.

| Famille | Types |
|---|---|
| Scalaires | `text`, `number` (unité, bornes), `bool`, `date`, `date_time`, `enum`, `geo_point`, `geo_area`, `url` (http(s) seulement, R11), `ref`, `money`, `fuzzy_time` (`cases.md` K5) |
| Temporelles | `series` (une série O2 : métrique et dimensions), `events` (un stream O2 filtré sur `object=<id>`) |
| Planification | `recurrence` (annexe B13) |

Une propriété temporelle désigne où vivent les données. Le moteur de lecture (`series-batch`,
`_search`) ne change pas. Une erreur de validation est un jeton de champ : `required`,
`max_length:N`, `invalid`, `unknown`, `duplicate`.

### D179 — Liens typés, temporels, porteurs d'attributs

`link_types` déclare `key`, `name`, `inverse_name`, `from_type`, `to_type` (ou `*`), la cardinalité
de chaque côté, le schéma des attributs et `temporal`. `resource_edges` (D42) est la table des
liens. Elle porte `link_type_id`, `attributes`, `valid_from` / `valid_to` et `source_ref`. Une
lecture « à la date T » voit seulement les liens valides à T. La section 1.3 montre le cycle de vie
d'un lien. Un type de lien peut déclarer `bundle` (`source` ou `target`) : ce bout regroupe
l'autre dans la vue Histoire d'un dossier (`cases.md` D1130). La purge `purge_for` (D42) ferme les liens, elle ne les supprime pas.

### D180 — Le containment reste un arbre, séparé des liens

Le containment sert la hiérarchie physique et organisationnelle : un parent, pas de cycle. Le schéma
de type déclare « peut contenir » et « peut être contenu dans ». Les liens servent tout le reste. Un
arbre se navigue, un graphe se requête : le noyau ne les fusionne pas. Une hiérarchie à plusieurs
parents (groupes, filiales) est une vue d'arbre calculée sur des liens de pack (`partners.md`
D305).

### D181 — Le temps appartient aux objets, pas aux devices

```mermaid
sequenceDiagram
  participant U as Utilisateur
  participant S as Service ontologie
  participant O2 as O2
  U->>S: lier C47 à P12.température
  S->>S: ouvrir le lien measures
  U->>S: remplacer C47 par C88
  S->>S: fermer le lien de C47
  S->>S: ouvrir le lien de C88
  U->>S: lire P12.température
  S->>O2: série de C47 sur sa validité
  S->>O2: série de C88 sur sa validité
  S-->>U: une courbe continue
```

Le lien système `measures` va d'un device vers tout type. Ses attributs sont `{metric, property}`.
Une propriété `series` a un seul capteur ouvert à la fois, sinon le serveur répond 409
`ontology-link-cardinality`. Le service recompose la série segment par segment. Il coupe chaque
segment à la validité de son lien. L'objet survit donc à ses capteurs.

### D182 — Les plages s'appliquent à n'importe quel objet

`time_ranges` (`media.md` D169) accepte `scope_kind = object`. Une plage peut être une
émission, un poste d'équipe, un lot ou un mandat. `POST /api/v1/telemetry/aggregate` agrège une
série O2 (`sum`, `avg`, `max`, `min`, `increase`) par plage d'une portée (D171). Un
graphique lit cette route (`viz.md` §3.7). Une écriture de plage sur un objet exige le `write_role` du type de
l'objet (D188). Un viewer ou un member sans ce rôle reçoit 403 `ontology-write-forbidden`.

### D183 — Actions déclarées sur les types, exécutées par des flows, tracées

D1438 modifie cette décision : une action peut écrire elle-même dans l'ontologie. Un effet externe ou physique reste le travail d'un flow.

```mermaid
sequenceDiagram
  participant U as UI ou API
  participant S as Backend
  participant V as Valkey
  participant F as Flow déployé
  U->>S: POST objects/{id}/actions/{key}
  S->>S: vérifier write_role et paramètres
  S->>S: vérifier les conditions (D1438)
  S->>S: chercher les flows déclencheurs
  alt ni écriture déclarée ni flow
    S-->>U: 409 ontology-action-no-flow
  else
    S->>S: écritures déclarées, une transaction
    S->>V: PUBLISH pnex:act:v1:{org}
    V->>F: nœud pnex-action-trigger
    S->>S: journal action.invoke
    S-->>U: liens modifiés, flows joints
  end
```

Le schéma du type déclare une action dans `actions` : clé, nom, schéma des paramètres. Un pack ou
l'import YAML la déclare. Le service valide les paramètres comme des propriétés et vérifie les `ref`
dans l'org (R1). L'invocation est sans retour, comme les contrôles D127. Le journal dit à quels
flows (id, version) le service a envoyé l'action. Le journal est l'entrée `action.invoke` de
`object_changes`, visible dans l'onglet Provenance.

- Le déploiement refuse un déclencheur dont l'action n'existe plus (`ontology-action-unknown`).
- `confirm: true` affiche un avertissement. Une invocation UI passe toujours par un dialogue et un
  clic.
- L'assistant utilise `propose_action` : l'outil vérifie, liste les flows et n'envoie rien. L'UI
  montre « Vérifier et exécuter », qui ouvre le même dialogue pré-rempli (D123).

### D184 — Provenance obligatoire sur chaque fait

Chaque objet, propriété modifiée et lien porte `source_ref`. Les formes sont `manual:<user>`,
`assistant:<user>`, `import:<job>`, `flow:<id>@<version>:<node>`, `device:<id>`, `device_placements`,
`stream:<id>/segment:<id>` et `api:<token>`.
Une écriture de flow nomme son nœud : on sait quel nœud a écrit le fait, par exemple un nœud LLM.

Le stream O2 `object_changes` garde l'avant, l'après et la provenance. Il n'y a pas de table d'audit
en base. La rétention suit D72. Le serveur écrit en file et lit sans provisionner. La page objet
montre l'onglet **Provenance** : « d'où vient ce chiffre, ce lien ».

### D185 — Une API de requête sur l'ontologie

La requête est un JSON déclaratif. Il n'y a pas de langage textuel. Elle filtre par type,
propriétés, étiquettes effectives et containment. Elle traverse des liens à type explicite, au plus
`MAX_HOPS` (4) sauts, à une date `as_of`. Elle joint la dernière valeur ou un agrégat des propriétés
`series`. Le schéma de la requête vit dans `pnex-core` : l'UI, l'assistant et les flows parlent le
même langage.

- Le serveur contrôle les clés de propriété par jeu de caractères et lie toujours les valeurs.
- L'égalité utilise `@>` (index GIN).
- À `as_of`, le service filtre les liens sur `valid_from` / `valid_to`. Il filtre les objets
  seulement sur leur fermeture : `valid_from` d'un objet est sa date d'enregistrement.
- La recherche globale (D69) couvre les objets.

Le voisinage, l'impact et le chemin utilisent l'interface graphe interne (annexe A3, D589).

### D186 — UI : un explorateur générique, les pages actuelles deviennent des vues

| Route | Contenu |
|---|---|
| `/ontology` | objets, schéma, packs |
| `/ontology/object/:id` | propriétés, liens à date et historique, graphe radial, temps, actions, provenance |
| `/ontology/types/:type_key` | éditeur de type |

L'éditeur de type (as-UI) et l'export / import YAML (as-code) écrivent la même source de vérité
(`agents.md` §3.18). Les pages `/devices`, `/media`, `/cameras`, les dashboards et les tours
restent. Ce sont des vues de types système, avec un bouton « Page objet ». Un utilisateur hobbyiste
peut ignorer l'ontologie : il passe par les packs et les pages spécialisées.

### D187 — Dashboards et rapports se lient aux objets et aux types

Une liaison de lecture (`SourceRef`, D129) peut viser `object_property` : un objet et une propriété
temporelle. Un **dashboard de type** porte `layout.object_type`. Il s'affiche pour n'importe quel
objet du type, avec un sélecteur d'objet. Le serveur résout la propriété au capteur courant
(`/objects/{id}/bindings`), puis le pipeline `series-batch` lit la série. Les rapports
(`media.md` D173) utilisent la même requête D185.

### D188 — Permissions : l'org reste la frontière

La frontière de sécurité est l'org, puis la plateforme (R1, R2). Chaque type porte un `write_role` :
member, admin ou owner. Un viewer lit seulement. Le schéma (types, types de liens, packs, import)
exige `ontology.schema:write`. Les droits par ligne et les marquages viennent de OP3
(`governance.md`). Ils se branchent sur le point de lecture unique (D185).

### D189 — L'assistant IA raisonne sur l'ontologie

Le serveur injecte le schéma de l'org dans le prompt système. L'assistant a ces outils :

| Outil | Effet |
|---|---|
| `describe_ontology` | lit le schéma |
| `query_ontology`, `get_object` | lisent par D185 |
| `create_object`, `update_object`, `open_link`, `close_link`, `save_object_type` | écrivent par le service du contrôleur (`expected_version`, R1, R2, D144) |
| `propose_action` | propose une action (D183), sans l'exécuter |

L'assistant n'archive et ne supprime jamais. La fiche `assistant-kb/ontology.md` décrit ces outils.
Un type système, un type de lien système ou un nœud sans fiche pour l'assistant est un travail non
fini (D142).

### D190 — Packs : la frontière entre le noyau et les métiers

Un pack est un YAML versionné dans `crates/pnex-backend/packs/`. Il déclare des types, des types de
liens, des actions, des réglages, des fonctions, des modèles de flows et des modèles de pages. Le
noyau ne connaît aucun métier. Une fonction utile à un seul pack va dans le pack. La garde
`tests/engine_genericity.rs` refuse tout nom de type, de lien ou de pack dans le code du moteur
(D441, `external-apps.md` D432). Un concept partagé passe par un rôle que le pack déclare sur son type
(`role: person`) : le moteur cherche le rôle, jamais la clé (D441).

Une org importe aussi son propre pack par `POST /ontology/import`. Le serveur garde ce pack entier
dans `packs.definition`. Une version différente le remplace. Les modèles de pages, les hiérarchies, les
réglages, les paires causales et les requêtes nommées viennent alors de ce pack. `packs::installed` est
le seul lecteur des packs d'une org. L'import refuse un contenu invalide. Il refuse aussi une clé de
modèle ou de hiérarchie qu'un autre pack installé porte déjà (`duplicate`).

Un pack est aussi le kit officiel du hub : un seul manifeste, une seule installation (décision #23, `hub.md`).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  inst[Installer le pack] --> req{requires présent ?}
  req -- non --> dep[Installer les dépendances]
  dep --> own
  req -- oui --> own{Clé à l'org hors pack ?}
  own -- oui --> ko[Refus]
  own -- non --> ho[Appliquer hands_over]
  ho --> mrg[Fusion pack + couche d'org + ajouts]
  mrg --> ver[Nouvelle version des types]
  ver --> fn[Fonctions et flows non modifiés par l'org]
```

- `requires:` installe d'abord les packs dont le pack utilise les types.
- `extends:` (D306) étend un type d'un autre pack. Une couche pays s'écrit `<pack générique>_<pays>`
  et contient seulement ce qui est propre au pays.
- Le format porte aussi `unique` (D302), des mappings d'import (D301), des fonctions et des modèles
  de flows jamais déployés par l'installation (D316, D123).
- `agents:` (`agents.md` D1149) livre des agents internes. L'installation les crée si l'org n'a aucun
  agent de ce nom et si la personne qui installe a le droit `agents:write`. Elle ne les lance jamais.
  Un nœud `agent_run` d'un modèle de flow nomme son agent par `agent_name`.
- `queries:` livre des requêtes nommées (`pipelines.md` D948).
- `connectors:` (`pipelines.md` D1232, décidé, à coder) livre des connecteurs sans secret. L'installation
  les crée si l'org n'a aucun connecteur de ce nom et si la personne qui installe a le droit
  `connectors:write`. Une montée de version ne les modifie jamais.
- Les types installés appartiennent à l'org et restent éditables. Une montée de version garde les
  ajouts de l'org : propriétés, actions, attributs de lien, types source et cible (test
  `pack_upgrade_keeps_org_additions`).

Packs livrés, entre autres : `maintenance`, `maintenance_partners`, `investigation`,
`media_coverage`, `companies`, `companies_fr`, `prospecting_b2b`, `quali_watch`, `web_presence`,
`crm`, `markets`. La liste complète est le dossier `crates/pnex-backend/packs/`.

### D191 — Migration 0.1 → 0.2 : non destructive

La 0.2.0 a migré les données d'une base 0.1. Les tables système sont devenues des types système.
Chaque entité existante a reçu sa ligne d'identité. Les lignes `placed_on` ont reçu leur type de
lien. `device_placements` (D43) reste un index matérialisé : un trigger tient les liens `placed_at`
(device → map_pin, cardinalité un). Déplacer un device ferme un lien et en ouvre un autre. Les
routes `/api/v1/resources/*` restent servies. Les routes `/api/v1/ontology/*` sont additives :
`CONTRACT` n'a pas changé pour elles.

### Étiquettes et ontologie : deux rôles, pas deux modèles

Décision du 2026-10-11, sans numéro D.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  f[Un fait sur un objet] --> q{Raisonner, requêter ou agir dessus ?}
  q -- oui --> o[Propriété ou lien]
  q -- non --> e[Étiquette]
  e --> d{Même clé sur beaucoup d'objets d'un type ?}
  d -- oui --> o
```

- L'ontologie dit ce que l'objet **est** : type, propriétés typées, liens datés et sourcés.
- Une étiquette est un classement de travail (`lot:2026`, `à-vérifier`), pour trier et filtrer. D218
  étend les étiquettes à tout objet listable et à la recherche globale.
- Les étiquettes d'un objet sans table propre sont rangées sous le type `object:<type>` (SEC-97).
  Un type à table propre (`device`, `flow`) garde sa clé seule.
- L'API des étiquettes vérifie d'abord l'accès propre à l'objet. Seule la personne qui gère une
  boîte mail l'étiquette (D454). Une Table ou un objet marqué exige l'habilitation, à la lecture
  comme à l'écriture (D801). Une recherche par étiquette ne montre jamais un objet caché.
- Une étiquette qui porte un fait métier (`marque:grundfos`) est une dette. Sa place est une
  propriété ou un lien.
- Les dimensions des séries O2 (`__name__`, `device_id`) ne sont pas des étiquettes. Elles
  sélectionnent les données d'une propriété `series`.
- Sur une fiche, le type et les propriétés viennent d'abord. Les étiquettes sont des `LabelTag`
  discrets.

## 5. Modèle de données

| Table / stream | Rôle |
|---|---|
| `objects` | identité de tout objet, propriétés des objets d'org (D177) |
| `object_types` / `object_type_versions` | types d'org et extensions de types système (D176) |
| `link_types` | types de liens (D179) |
| `resource_edges` | liens typés, temporels, avec attributs (D179) |
| `link_versions`, `object_versions` | temps de connaissance (`markets-research.md` D912–D917) |
| `resource_containments`, `resource_labels`, `resource_folders` | containment, étiquettes, dossiers (D42, D180) |
| `device_placements` | index matérialisé des liens `placed_at` (D191) |
| `time_ranges` | plages sur tout objet (D182) |
| `packs` (+ `settings`, `display`) | packs installés et couche d'org (D190, D368) |
| O2 `object_changes` | historique, provenance, invocations `action.invoke` (D183, D184) |

Migrations : `m20261011_000002_ontology` (identité, types, liens temporels, packs, reprise 0.1),
`m20261011_000010_placed_at_links` (D191).

## 6. Exemple de bout en bout (pack Maintenance)

Un technicien installe le pack `maintenance` et crée la pompe P12 dans la ligne L2. Il lie le
capteur C47 à `P12.température`. Le flow d'anomalie lit la propriété de l'objet, pas l'identifiant
du capteur. Le remplacement de C47 par C88 ne casse donc ni le flow, ni le dashboard de type
(diagramme de D181). L'invocation de `start_maintenance` suit le diagramme de D183.

## 7. Exigences

1. Chaque objet doit avoir une ligne `objects`, écrite dans la transaction de sa ligne native.
2. Une écriture de présence ou d'état d'un device ne doit pas toucher `objects`.
3. Une suppression d'objet ou de lien doit fermer sa validité, jamais effacer la ligne.
4. Le front et le back doivent valider une propriété avec le même code `pnex-core`.
5. Une propriété temporelle ne doit copier aucune donnée de O2.
6. Une propriété `series` doit avoir au plus un lien `measures` ouvert.
7. Une lecture `as_of` doit voir seulement les liens valides à cette date.
8. Une requête D185 doit refuser plus de `MAX_HOPS` (4) sauts.
9. Chaque écriture doit porter un `source_ref` et une entrée `object_changes`.
10. Une invocation d'action sans flow déployé doit répondre 409 `ontology-action-no-flow`.
11. L'assistant doit écrire par le service du contrôleur, jamais archiver ni supprimer.
12. Le code du moteur ne doit nommer aucun type, lien ou pack (`tests/engine_genericity.rs`).
13. Une montée de version de pack doit garder les ajouts et la couche de l'org.
14. Un parcours de graphe plafonné doit le dire par `truncated`, jamais en silence (D589).
15. Une valeur écrite par un client (flow, pipeline, application) doit aller dans une propriété générique d'un pack. Si la propriété manque, le pack doit la recevoir. Une propriété locale d'org, le champ `notes` ou `registry_id` ne la remplacent pas.

16. Une définition doit tenir en 600 caractères dans chaque langue. Au-delà, le schéma est refusé.
17. Une IA qui lit un objet doit recevoir les définitions écrites de ses types et propriétés (D1220).
18. Chaque type d'un pack doit avoir une définition, en anglais et en français (`shipped_packs_are_valid`).
19. Une définition doit dire un fait vérifié dans le code ou le pack. Un point inconnu doit être dit inconnu.
20. Un lien `same_as` ou `different_from` doit relier deux objets du même type et porter son motif (D1402).
21. Un groupe d'identité ne doit jamais contenir deux objets reliés par un lien `different_from` ouvert (D1403).
22. Seule une personne doit pouvoir relier par `same_as` deux personnes ou deux groupes de plusieurs fiches (D1405).

## 8. Risques

- **Sur-généricité** : un noyau trop abstrait devient lent et illisible. Parade : types système dans
  leurs tables, packs concrets, pas de langage de requête textuel.
- **Performance du JSONB** : un index GIN couvre toutes les propriétés, mais il sert seulement à
  l'égalité (`eq`). Les opérateurs `in`, `contains`, `starts_with` et les comparaisons lisent chaque
  objet du type.
- **Complexité perçue** par les makers : l'ontologie reste invisible tant qu'ils n'en ont pas besoin
  (D186, D190).
- **Comparaison commerciale** : jamais de comparaison à un éditeur nommé (D552).

## 9. Questions ouvertes

Ces choix reviennent à Shan.

1. Un langage de requête textuel (Cypher ou GQL réduit) : en 0.3, ou jamais ?
2. Les types système et le format des packs deviennent-ils une spécification publique versionnée à
   part, en vue d'une fondation ?
3. Types libres par org ou base fixe étendue : D176 répond (types système, types d'org, packs). Shan
   doit reconfirmer ce choix.

Le temps de connaissance (bitemporel) a sa réponse dans `markets-research.md` D912–D917.

## 10. Mise en œuvre

Cette section donne les choix d'implémentation. Elle ne change pas les décisions D176–D191.

### 10.1 Identité tenue par la base

Les triggers de la section 1.2 tiennent l'identité des types système.

- La table native porte `object_id` (FK, unique). `objects.native_id` est la clé native en texte.
  Pour un type d'org, c'est l'id de l'objet lui-même.
- `resource_edges` reçoit ses deux identités par trigger à l'insertion.

### 10.2 Propriétés (D178)

`PropertyDef` a un `kind` à plat. Il se désérialise à la main via `Value`, à cause du piège
`arbitrary_precision` des enums taggés. `TypeSet` vaut `"*"` ou une liste de clés, lisible en YAML.

### 10.3 Temps (D181, D182)

Les préréglages de fenêtre des plages comptent 7 j et 30 j.

### 10.4 Requête, graphe, UI (D185–D188)

Le trait de stockage graphe, asynchrone, vit côté backend (`services/ontology/graph.rs`). Les
algorithmes purs vivent dans `pnex_core::ontology::graph`. La page objet s'ouvre sur l'onglet « Vue
d'ensemble » : 8 propriétés remplies au plus, 5 liens au plus, l'état de l'empreinte vocale d'une
personne. L'onglet « Propriétés » replie les champs vides. L'en-tête garde « Ajouter à un dossier »,
la page de modèle et « Modifier ». Le menu « Plus d'actions » porte les autres gestes. L'aperçu POI (`DashboardLive`) n'a pas de
sélecteur d'objet de type.

### 10.5 Provenance, packs, assistant (D184, D189, D190)

- Packs : YAML embarqués. L'installation crée puis versionne les types. Elle refuse une clé qui
  appartient à l'org hors pack.
- `PUT /api/v1/ontology/links/{id}` remplace les attributs d'un lien, ouvert ou clos, validés contre
  son type. Il ne s'applique pas aux liaisons `measures`. Sur un lien `depicts`, seul `main` change
  (l'image principale, `cases.md` D1511). Le journal note `link.update`
  avec la version précédente (test `link_attributes_update_in_place`).
- Test du lien clos à côté du lien ouvert : `closed_link_is_history_beside_the_open_one`.
- Pack `media_coverage` : `media`, `program`, `party`, `mandate`, et des liens qui portent leur
  source, leur date de consultation et leur début collecté. Il exige `investigation` (test
  `media_coverage_pack_requires_investigation`).

## 11. Décisions de pérennité (D367–D370)

Critère : ce qui deviendrait un piège de migration si PNeX attendait.

### D367 — La proposition est un objet du noyau

```mermaid
---
config:
  layout: elk
---
flowchart LR
  src[Import, LLM, flow, recherche web] --> p[Proposition]
  p --> box[Boîte à valider]
  box --> d{Décision humaine}
  d -- accepter --> svc[Service partagé avec l'UI]
  svc --> obj[(Objet ou lien)]
  d -- rejeter --> j[(Journal des décisions)]
  svc --> j
```

Une écriture machine peut arriver comme proposition au lieu d'une donnée vivante. Une proposition
porte une cible, une différence, des preuves, une source, une confiance et un auteur machine.
Accepter applique la différence par le service partagé avec l'UI : mêmes contrôles, mêmes 409. Les
packs ne déclarent plus d'état `to_validate` par type. Le détail et les lots P0–P4 sont dans
`proposals.md` (D371–D377).

### D368 — Contrat pack + couche d'org

Un pack déclare ses points réglables : réglages, libellés et couleurs des valeurs d'énumération,
modèles de pages, hiérarchies. Une org surcharge seulement ces points, dans sa couche. Elle peut
toujours ajouter des propriétés et des actions (`keep_org_additions`). À la montée de version, la
fusion est fixe : pack, puis couche d'org, puis ajouts de l'org. `hands_over` s'applique avant.

**Réglages.** Le pack déclare `settings` : `key`, nom, description, `kind` (`number`, `text`,
`bool`), `default`, `min` / `max`.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  ui[Bouton Réglages] --> patch[PATCH packs/key/settings]
  patch --> col[(packs.settings)]
  col --> v{Valeur de l'org ?}
  v -- oui --> org[Valeur de l'org]
  v -- non --> def[Valeur du pack]
  org --> dep[Déploiement du flow]
  def --> dep
  dep --> st[pack_setting dans Starlark]
```

- `null` rend un réglage au pack. Une clé inconnue ou une valeur hors bornes donne 400.
- Une réinstallation ou une montée de version ne touche pas la couche de l'org.
- Une fonction Starlark lit `pack_setting("<pack>.<clé>", défaut)`, dans une fonction et pas au
  niveau du module. Le déploiement copie les valeurs dans chaque nœud Starlark de l'org. Un
  changement s'applique donc au prochain déploiement, geste humain (D123).

**Libellés et couleurs** (D370). `PropertyDef.labels` donne un libellé par langue à chaque valeur, à
côté de `colors` (8 langues au plus). Sans libellé, l'UI affiche la clé en mots. La couche de l'org
est la colonne `packs.display`, clé `type:<clé>/<propriété>` ou `link:<clé>/<attribut>`. Chaque
écriture de type y note ce qui diffère du pack propriétaire. Un libellé que l'org a retiré vaut
`null` et reste retiré à la montée de version. Les pages générées (`page_render`) écrivent le
libellé dans la langue de l'auteur. La même couche garde la couleur (`color`, jetons `cat-1` … `cat-8`) et
l'icône d'un type que l'org a changées (`cases.md` D1511).

**Transitions** (`proposals.md` D1062, D1065). `PropertyDef.transitions` déclare les changements
de valeur permis d'une énumération : `from`, `to`, `permission`, `role`, `requires` et `approval`.
Le serveur refuse un autre changement. La table `object_transition_trace` garde chaque changement
d'une énumération qui déclare des transitions.

**Propriété retirée par le pack** (choix de Shan, 2026-12-03). La colonne `packs.shipped_properties`
garde les propriétés et les attributs de lien que le pack a écrits à sa dernière installation. À la
montée de version, une clé que le pack ne livre plus part du type si aucun objet ni lien de l'org,
historique compris, n'a de valeur pour elle. Sinon, elle reste comme un ajout de l'org, et la réponse
de l'installation la nomme dans `retired`. Une org installée avant cette colonne ne retire rien à sa
première montée. La même règle vaut pour une extension (D306), dès sa première montée : chaque
propriété d'une extension porte déjà son pack. Une propriété d'extension gardée reste attribuée au
pack. Une version suivante qui la livre de nouveau la remplace.

**Fonctions et flows du pack.** Une montée de version écrit une nouvelle version d'une fonction ou
d'un flow que l'org n'a pas modifié. Dès que l'org a sa propre version, le pack n'y touche plus.
`PackView.kept` liste ces éléments modifiés. `POST /ontology/packs/{key}/take` écrit la version du
pack par-dessus. La version de l'org reste dans l'historique. Un flow mis à jour reste à redéployer
(D123).

### D369 — Identité externe et frontière des transactions

Conception validée par Shan le 2026-11-30.

**Concepts.**
- **Système externe** : un outil hors de PNeX qui donne ses propres identifiants (`odoo`,
  `hubspot`). Sa clé suit `valid_key`.
- **Identité externe** : le couple (système externe, identifiant externe) d'un objet ou d'un lien
  de l'org. Un objet a au plus une identité par système. Une identité désigne au plus un objet
  vivant par org.

```mermaid
classDiagram
  Objet "1" --> "0..*" IdentiteExterne : est connu sous
  Lien "1" --> "0..*" IdentiteExterne : est connu sous
  IdentiteExterne : system
  IdentiteExterne : external_id
  IdentiteExterne : version
  IdentiteExterne : synced_at
  IdentiteExterne : direction
```

**Règles.**
- L'identité externe vit dans une table du noyau, `external_ids`, pas dans une propriété de pack.
  Aucun pack ne crée de champ `<outil>_id` ni de clé `outil:<id>` dans `ref` ou `notes`.
- Une ligne porte : `system`, `external_id`, `version` (etag ou numéro de révision, optionnel),
  `synced_at`, `direction` (`in`, `out`, `both`). Unicité : (org, système, identifiant externe,
  nature de la cible).
- Le nœud `object_upsert` accepte la clé `@external:<system>`. Il lit l'identifiant dans
  `msg.external_id`. Il trouve l'objet par son identité externe, ou il le crée et écrit l'identité
  dans la même transaction. Cette clé refuse `propose` : une proposition ne porte pas d'identité.
- Un mapping d'import accepte la même clé. La valeur se lit sous `properties`, comme `@id`.
- Un filtre de requête (D185) accepte la clé `@external:<system>` avec `eq`, `in`, `exists` et
  `missing`. Le filtre compare seulement les identités de l'org de l'objet. Un autre opérateur est
  refusé (400). Le filtre vaut dans `filters`, dans `reached` et dans le `where` d'une métrique.
- L'option `with_external_ids` d'une requête donne à chaque ligne `external_ids` (système →
  identifiant). Le serveur lit les identités d'une page en une seule requête SQL. Le nœud
  `ontology_query` a la même option.
- Le nœud `link_upsert` peut nommer une extrémité par son identité externe : `source_key` ou
  `target_key` vaut `@external:<system>`. L'identifiant se lit dans `msg.payload.source_external_id`
  ou `msg.payload.target_external_id`. Une identité inconnue donne la même réponse qu'un id
  inconnu.
- Le nœud `link_upsert` peut aussi nommer le lien lui-même : `link_key` vaut `@external:<system>`,
  et l'identifiant se lit dans `msg.payload.link_external_id`. Une identité inconnue crée le lien
  et son identité dans la même transaction. Un lien ouvert de la paire sans identité la reçoit.
  Si le lien trouvé relie d'autres extrémités, le nœud le ferme et ouvre le lien de la nouvelle
  paire, qui reprend l'identité, en une transaction (choix de Shan, 2026-12-03). Cette clé refuse
  `propose`.
- Un objet archivé ou un lien fermé cède son identité à la nouvelle cible. Une cible vivante la
  garde : l'écriture est refusée (`ontology-external-id-taken`).
- Une synchro envoie la `version` qu'elle a lue dans `expected_version`. Si la version stockée est
  différente, le serveur refuse l'écriture (`ontology-external-version-conflict`). Ainsi, une
  synchro n'écrase jamais une version qu'elle n'a pas lue.
- Un effacement (D610) supprime les identités externes de l'objet effacé.
- Les changements sortants vers un outil externe passent par la boîte d'envoi durable (D1061).
- Les écritures chiffrées (mouvements de stock, lignes de facture, temps passés) vont dans des
  tables dédiées en ajout seul. L'ontologie reste le graphe des choses.

**Interfaces.**
- `GET /api/v1/ontology/objects/{id}/external-ids` : liste (`ontology:read`).
- `PUT /api/v1/ontology/objects/{id}/external-ids/{system}` : écrit ou remplace (`ontology:write`).
- `DELETE /api/v1/ontology/objects/{id}/external-ids/{system}` : retire (`ontology:delete`, exclu du
  MCP comme destructif).
- `GET /api/v1/ontology/external-ids?system=…&external_id=…&kind=object|link` : résolution vers
  l'objet ou le lien (`ontology:read`).
- Les mêmes routes existent sous `/ontology/links/{id}`.

**Données existantes.** Le moteur ne lit jamais une clé `outil:<id>` écrite dans une propriété.
Un client qui en a écrit les réécrit par l'API dans `external_ids`, puis vide la propriété.

### D370 — Clé d'énumération stable, libellé séparé

La clé d'une valeur d'énumération (`customer`, `to_validate`) est un identifiant stable. Personne ne
la renomme, pas même pour la traduire. Le libellé est séparé, par langue, et l'org peut le
surcharger (D368). Renommer une clé est une migration de données. La même règle s'applique au texte
d'un modèle de page : `body` en anglais, `bodies.fr` pour le français, avec les mêmes champs `{{…}}`
(garde du test des packs).

### D1056 — Clé naturelle composée, forme stockée des points de contact

- Une propriété `unique` peut déclarer `unique_with` : des propriétés sœurs obligatoires qui
  complètent la clé naturelle (D302). Le moteur garde alors un objet vivant par org, type et
  ensemble de valeurs. Un identifiant est unique par `kind` et `value` : le même texte sous deux
  natures donne deux objets.
- Une propriété texte peut déclarer `normalize: email` ou `normalize: phone`. Une adresse est
  stockée sans espace et en minuscules. Un numéro est stocké au format international E.164
  (`+33612345678`). Le moteur refuse une valeur qui ne prend pas cette forme, par exemple un numéro
  sans indicatif pays. Le moteur ne devine jamais le pays : un import lit un numéro national avec
  le pays de sa source (conversion `phone:FR`).
- Une valeur de téléphone peut aussi arriver sous la forme `{number, country}` (code ISO 3166) : le
  moteur la stocke en E.164 avec ce pays (choix de Shan, 2026-12-03). Le champ téléphone de l'UI
  envoie cette forme avec le pays choisi à côté du numéro. Le nœud `object_upsert` donne un pays par
  propriété (`phone_countries`) aux valeurs texte du message.
- `normalize: profile_url` donne l'adresse canonique d'un réseau de profils déclaré par un pack
  (D951). Sur un autre site, l'adresse passe en `https`, sans fragment ni `/` final.
- `normalize_by` choisit la forme selon une énumération sœur. La `value` d'un identifiant suit son
  `kind`.
- `final_of: <clé>` déclare une paire IA / humain (`proposals.md` D1136). Cette propriété texte
  porte le texte final de la propriété texte sœur que l'IA écrit. `final_by: <clé>` nomme la
  propriété texte sœur qui porte l'e-mail de l'auteur du texte final.
- `input_of: <clé>` déclare que cette propriété texte garde l'entrée du texte IA de la propriété
  sœur (`payload.input` de `llm_text`). Le rejeu d'une compétence la lit (`proposals.md` D1148).
- Un filtre `eq`, `ne` ou `in` d'une requête sur un type prend la forme stockée de sa propriété.
- Le nœud `object_upsert` met les valeurs sous leur forme stockée avant de chercher l'objet et avant
  de contrôler les oppositions (D447, D610). Les oppositions et les effacements comparent ainsi les
  mêmes formes, quel que soit le type qui porte la donnée.
- Une adresse partagée par plusieurs personnes est un seul identifiant, relié à chacune par
  `uses_identifier`. L'attribut `source` du lien dit où le lien a été trouvé. Le début de validité du
  lien donne sa date.

### D1057 — Objet retrouvé par son lien

- Le nœud `object_upsert` accepte la clé `@linked:<link_type>`. Il lit l'id d'un objet de l'org
  dans `msg.linked_id`. Il trouve l'objet vivant de son type relié à cet objet par un lien ouvert
  de ce type. Sinon, il crée l'objet et le lien dans la même transaction.
- L'objet écrit est la source du lien si son type est dans `from_types`. Sinon, il est la cible.
- Le déploiement refuse le nœud si son type n'est ni dans `from_types` ni dans `to_types`. À
  l'exécution, le lien passe les contrôles habituels : types des extrémités et oppositions (D447).
- Si plusieurs objets sont reliés, le nœud met à jour le plus récent.
- Cette clé refuse `propose`, comme `@external`.

### D1061 — Boîte d'envoi durable

Choix de Shan (2026-12-03). La boîte d'envoi donne à un outil externe tous les changements de l'org
qu'il suit, sans perte. Le nœud `ontology_trigger` garde ses événements 7 jours (D1294) : il réveille
un flow, mais une synchro sortante (`direction: out`, D369) a besoin de tout l'historique.

La boîte d'envoi repose sur le flux des changements D435 (`external-apps.md`), et non sur une
seconde file (choix de Shan, 2026-12-03).

**Concepts.**
- **Boîte d'envoi** : le flux des changements D435 (`ontology_changes`), lu par des consommateurs.
- **Consommateur** : un lecteur nommé du flux (ex. `erp`), avec ses types d'objets et de liens et
  son curseur. Le serveur garde le curseur.
- **Curseur** : la dernière position du flux que le consommateur a acquittée.
- **Clés changées** : les colonnes et les clés de propriétés qu'une mise à jour a changées.

```mermaid
sequenceDiagram
  participant W as Écriture (UI, API, flow, pipeline)
  participant DB as PostgreSQL
  participant C as Consommateur (route ou nœud)
  W->>DB: objet ou lien écrit
  DB->>DB: trigger D435 : ligne du flux, avec les clés changées
  C->>DB: lire après le curseur
  DB-->>C: changements (état courant, clés changées)
  C->>C: pousser vers l'outil externe
  C->>DB: acquitter jusqu'à la position n
```

Les triggers de D435 sur `objects` et `resource_edges` couvrent toutes les voies d'écriture. La ligne
s'écrit dans la transaction de l'écriture. Le flux ne copie aucune valeur, donc un effacement (D610)
n'a rien à y nettoyer. Le compactage de D435 garde la dernière ligne d'un objet. Cette ligne reçoit
l'union des clés changées des lignes qu'elle remplace (choix de Shan, 2026-12-03).

**Exigences.**
1. Une ligne de mise à jour doit porter ses clés changées. Une création, une fermeture ou une
   suppression porte une liste vide.
2. Un consommateur doit commencer à la tête du flux. Une copie complète se lit par
   `GET /api/v1/ontology/changes?since=0`.
3. Un consommateur doit lire seulement les types qu'il suit, dans l'ordre du flux, par pages bornées.
4. Un acquit doit avancer le curseur, jamais le reculer, jamais au-delà de la tête.
5. Si une ligne a été purgée avant l'acquit, la lecture doit rendre `resync: true` et repartir de
   `0`. La copie complète finit quand l'acquit atteint la tête.
6. La tête du flux ne doit jamais précéder la marque de purge. Sinon, un lecteur à la tête recevrait
   toujours 410.
7. La lecture doit demander `ontology:read`. La déclaration et l'acquit demandent `ontology:write`, la
   suppression `ontology:delete`.
8. Le compte de service d'une application doit lire seulement son périmètre (D433), masqué par
   classification (D443).
9. Le nœud `ontology_outbox_read` (« Boîte d'envoi ») doit lire une page par message entrant. Le
   nœud `ontology_outbox_ack` (« Acquitter la boîte d'envoi ») doit acquitter `msg.outbox.next`. Les
   deux passent par le même service que la route (choix de Shan, 2026-12-03). Le déploiement refuse
   un nœud sans consommateur ou avec un consommateur inconnu.
10. La validation d'une écriture retour porte sur la donnée PNeX (D1069). La boîte d'envoi reste
    séparée des propositions (choix de Shan, 2026-12-03). L'écriture retour par connecteur ne lit
    pas la boîte d'envoi : elle naît à l'acceptation (D1069).

**Interfaces.**
- `GET /api/v1/ontology/outbox-consumers`, `POST`, `PUT /{key}`, `DELETE /{key}` : déclarer les
  consommateurs (clé, `object_types`, `link_types`). 50 consommateurs au plus par org.
- `GET /api/v1/ontology/outbox/{key}?limit=` : les changements après le curseur, avec `keys` et
  `resync`.
- `POST /api/v1/ontology/outbox/{key}/ack` (`{ "up_to": "<next>" }`) : avancer le curseur.
- Page Ontologie, onglet « Boîte d'envoi » : la liste des consommateurs, leurs types suivis et le
  nombre de changements en attente (`pending`, compté jusqu'à 10000). Un membre qui a
  `ontology:write` déclare et modifie un consommateur. Avec `ontology:delete`, il le supprime (choix
  de Shan, 2026-12-03).
- MCP : la lecture et la déclaration sont exposées. L'acquit et la suppression sont exclus, car un
  acquit fait perdre des changements au consommateur.

**Reste à faire.**
- Faire un e2e des nœuds de flow et de l'onglet « Boîte d'envoi ».

### D1066 — Provenance, marque IA et revue sur toute version

Choix de Shan, 2026-12-03. Constats : `docs/journal/audit-2026-12-03-traceability.md`.

- Chaque table de versions porte `source_ref` (forme D184). Le serveur l'écrit depuis le principal,
  jamais depuis la requête.
- Un nœud de flow écrit `flow:<id>@<version>:<node>`. Le serveur vérifie d'abord que ce nœud est
  déployé et de la bonne sorte. Une analyse de média écrit `analysis:<id>`.
- Une version écrite par un LLM porte `ai_generated` et son modèle (`ai_model`). Un objet et un
  lien gardent la marque de leur dernière écriture, et leur version la recopie.
- Une écriture IA guidée par une compétence porte aussi `ai_instruction` (`<uuid>@<version>`, D1136).
  Un objet garde la marque de chaque propriété dans `property_marks` : date, `source_ref`, modèle et
  compétence. Un trigger la tient à jour. Une écriture sur une autre propriété ne l'efface donc pas.
- Une version porte son statut de revue, sur le modèle des Pages : `approved_by`, `approved_at`. La
  porte de validation (D563) et les propositions (D367) l'écrivent à l'acceptation.
- Le journal O2 `object_changes` reçoit aussi les versions des objets hors ontologie.
- Le tiroir de versions commun (D221) montre la source, la marque IA et la revue. Les affichages de
  versions propres migrent vers lui, un écran par commit.
- Une étiquette système (`ia:`, `revue:`) est une vue de recherche de ces champs. Personne ne la
  modifie à la main.
- `source_ref` remplace `author` et `created_by` dans les tables de versions. L'UI résout le nom à
  la lecture. Le contrat d'API change (`feat(api)!`).
- Le périmètre couvre toutes les tables de versions. Un modèle (`ml_models`) reçoit sa table de
  versions. Un trigger écrit une version quand le fichier ou les réglages d'inférence changent. Un
  nouveau nom ou une vérification ne crée pas de version.
- Une version écrite avant D1066 garde son auteur connu : `created_by` devient `manual:<id>`, un
  `author` qui est l'e-mail d'un utilisateur aussi. Sinon, elle porte `source_ref = 'unknown'`.
  Elle n'a ni marque IA ni revue.
- Une version marquée IA et non revue ne se déploie pas, ne s'active pas et ne se publie pas. Ce
  blocage vaut pour les types qui ont cette étape : flow, compétence, agent, environnement, règle de
  site, pipeline, Page, app. Pour les autres types, la sauvegarde rend la version courante : la
  version montre seulement sa marque IA et sa revue.
- Une personne qui a le droit d'écriture du type approuve une version IA. La personne qui a lancé
  l'écriture IA ne l'approuve jamais : `<user>` pour `assistant:<user>`, la personne qui a déployé
  la version du flow pour `flow:<id>@<version>:<node>`.
- Les versions des objets hors ontologie vont dans le même stream `object_changes`, avec `kind` et
  `id`. Un trigger de chaque table de versions écrit la création et l'approbation dans la table
  `version_journal`. Le backend vide cette table vers O2 toutes les 2 s.

### D1145 — La provenance nomme l'auteur et le relecteur

Proposée le 2026-12-10, à confirmer par Shan. Une version renvoie `author: {id, name} | null` et `approved_by_user: {id, name} | null`, à côté de `source_ref` et `approved_by`. Le serveur résout le nom à la lecture, pour toutes les tables de versions. `author` est nul pour un flow, un import ou un pack. Un compte supprimé garde sa pierre tombale (D299). Elle remplace la règle « l'UI résout le nom » de D1066. Un client tiers n'a plus à charger la liste des membres.

### D1069 — Écriture retour validée sur la donnée PNeX

Choix de Shan (2026-12-04). Un flow trouve une donnée qui manque dans un système externe. Il prépare
l'écriture par une proposition. Un humain accepte la proposition. Puis le backend de PNeX écrit dans
l'outil par un connecteur. D1069 donne la forme de l'écriture retour de D555. Premier cas : une note
de réunion, un contact ou une opportunité écrits dans Odoo depuis la boîte « À valider ».

**Concepts.**
- **Écriture retour** : un changement accepté d'un objet de PNeX que le backend écrit dans un outil
  externe, sur l'identité externe de l'objet (D369).
- **Mapping d'écriture** : la partie `write_back` d'un consommateur (D1061). Elle nomme le
  connecteur, le système externe et, pour chaque type d'objet, les champs et les appels de l'outil.
- **Opération** : ce que le mapping déclare pour écrire, dans la forme de la sorte du connecteur
  (appel HTTP, instruction SQL, message Kafka, objet S3). Le backend remplace ses marques (`$id`,
  `$fields`) par les valeurs de l'objet.
- **Appel déclaré** : l'opération d'un connecteur `rest` : une méthode, un chemin et un corps JSON.
- **Ligne d'écriture retour** : la ligne de `proposal_write_backs` qui garde les valeurs acceptées
  et l'état de leur écriture pour un consommateur.
- **État d'écriture retour** : `waiting`, `sending`, `written`, `conflict` ou `failed`, avec un code de motif.

```mermaid
classDiagram
  class Consommateur {
    key
    object_types
  }
  class MappingEcriture["write_back"] {
    connector
    system
  }
  class TypeMappe["types.<type>"] {
    fields
    update
    version
    create
  }
  class LigneEcritureRetour["proposal_write_backs"] {
    state
    reason
    values
  }
  Consommateur --> MappingEcriture : 0..1
  MappingEcriture --> TypeMappe : 1..*
  Proposition --> LigneEcritureRetour : 0..* à l'acceptation
  LigneEcritureRetour --> Consommateur : pour
```

**Fonctionnement.**

```mermaid
sequenceDiagram
  participant F as Flow
  participant H as Humain
  participant P as Propositions
  participant W as Écriture retour (backend)
  participant X as Outil externe
  F->>P: proposition, avec les valeurs d'avant
  H->>P: accepter, dans « À valider »
  P->>P: écrire l'objet et une ligne waiting, même transaction
  W->>P: lire les lignes waiting
  alt objet avec identité externe
    W->>X: lire la version de la fiche
    alt version différente de external_ids.version
      W->>P: conflict, événement sur l'objet
    else
      W->>X: appel update
      W->>P: written, nouvelle version dans external_ids
    end
  else sans identité, create déclaré
    W->>X: appel create, sur la fiche de l'objet lié
    W->>P: written, identifiant rendu dans external_ids
  end
```

Une proposition `object_update` garde les valeurs d'avant au moment où le producteur la crée. La
boîte montre ainsi « vide → PDG », jamais un appel brut. À l'acceptation, le service des
propositions cherche les consommateurs dont `write_back.types` contient le type de l'objet. Pour
chacun, il écrit une ligne `waiting` avec les valeurs acceptées, dans la transaction de l'écriture.
Une ligne est écrite dans deux cas. Une valeur acceptée a un champ dans le mapping. Ou l'objet n'a
pas d'identité externe, et le type déclare `create`. Toutes les 5 s, le backend passe au plus
20 lignes `waiting` à `sending`, en une instruction (`SKIP LOCKED`). Puis il les envoie. Une erreur de
l'outil donne `failed` avec un code machine, jamais le texte de l'outil. Une ligne restée `sending`
10 min passe à `failed` (`write-back-outcome-unknown`). Motif : le serveur s'est arrêté pendant
l'appel, et l'outil a peut-être écrit. Renvoyer la ligne risquerait une seconde écriture.

**Règles et motifs.**
- L'humain valide la donnée dans PNeX, par une proposition. Il ne valide pas l'appel externe. La
  poussée qui suit ne demande pas une seconde validation. Motif : l'humain juge une valeur, pas une
  requête HTTP.
- Seule une proposition acceptée produit une écriture retour (choix de Shan, 2026-12-04). Une
  modification faite dans l'UI, un import ou un flow qui écrit sans proposer n'écrit rien dans
  l'outil. Motif : toute écriture dans l'outil reste un geste humain. Un import venu de l'outil ne
  revient donc jamais vers lui en écho.
- La ligne naît à l'acceptation, pas dans la boîte d'envoi (choix de Shan, 2026-12-04). Motif : le
  flux D435 est compacté et garde l'état courant. Il ne dit pas quelle proposition a fait un
  changement. Il enverrait aussi une modification faite après l'acceptation. La ligne garde les
  valeurs exactes que l'humain a acceptées, et l'état par proposition que lit une application.
- Le mapping d'écriture vit sur le consommateur (choix de Shan, 2026-12-04). Motif : le
  consommateur déclare déjà ce qu'un outil suit. Le mapping est une donnée de l'org : il connaît les
  champs propres de son outil (`x_…` dans Odoo). Un pack ne les connaît pas. Un connecteur garde
  seulement l'accès. Un outil a un consommateur.
- Le connecteur `rest` envoie les appels déclarés, avec `POST`, `PUT` ou `PATCH` (choix de Shan,
  2026-12-04). Il ajoute ses en-têtes fixes (`headers`, comme `X-Odoo-Database`). Motif : un moteur
  générique sert tout outil HTTP. Un connecteur par éditeur mettrait le nom d'un outil dans le
  moteur (D793).
- Le backend fait l'appel, sous la garde d'egress R8. Le secret reste au coffre. Un flow ne tient
  jamais le secret d'une écriture retour.
- Avant une mise à jour, le backend relit la version de la fiche par l'appel `version`. Si elle
  diffère de `external_ids.version`, il n'écrit pas. La ligne passe à `conflict` (code
  `write-back-conflict`). Le service publie le changement `proposal.write_conflict` sur l'objet,
  qui réveille les flows par `ontology_trigger`. Le flow propose de nouveau sur l'état courant de
  l'outil (choix de Shan, 2026-12-04). Motif : la donnée de l'outil a bougé, donc la proposition
  ne vaut plus. Un humain la revoit sur l'état réel.
- Si `external_ids.version` est vide, le backend écrit sans comparer, puis il garde la version lue
  après l'écriture. Motif : un import qui n'a pas gardé de version ne doit pas bloquer toute
  écriture. La comparaison vaut dès la première écriture.
- Un objet sans identité externe crée une fiche seulement si son type déclare `create` (choix de
  Shan, 2026-12-04). Sinon, aucune ligne n'est écrite. L'identifiant rendu par l'outil
  (`id_pointer`) va dans `external_ids`, en `direction: out`. Motif : une note de réunion n'existe
  pas encore dans l'outil. Sa création est le cas principal. Un type sans `create` ne crée jamais une
  fiche par surprise.
- `create.link` nomme un type de lien. L'appel se choisit par le type de l'objet lié, qui doit avoir
  une identité externe. Exemple : une `activity` liée par `activity_on` à une `opportunity` devient
  un `message_post` sur la fiche `crm.lead`. Liée à une `organization`, elle devient un
  `message_post` sur `res.partner`. Ajouter une note ne change aucun champ de la fiche : il n'y a
  pas de contrôle de version.
- Un appel d'écriture n'est pas rejoué après l'envoi. Il est rejoué seulement sur `429`, ou si la
  connexion a échoué avant l'envoi. Motif : un `message_post` rejoué écrit deux notes.
- Un flow peut encore pousser lui-même par `ontology_outbox_read`. D1069 ajoute la voie du connecteur.

**Opérations par sorte de connecteur (choix de Shan, 2026-12-04).** Odoo a fait naître l'écriture
retour, mais le moteur doit écrire dans tout système externe. Un seul moteur garde le même
cycle : acceptation, ligne, envoi, état. Seule l'opération change avec la sorte du connecteur.
Motif : la validation humaine, l'état par proposition, l'idempotence et l'egress ne dépendent pas de
la cible. Un mécanisme par cible les dupliquerait.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  A[Proposition acceptée] --> L[(Ligne d'écriture retour)]
  L --> M{Sorte du connecteur}
  M --> H[http : appel déclaré]
  M --> Q[sql : instruction paramétrée]
  M --> K[kafka : message]
  M --> S[s3 : objet]
  H --> E[État : written, conflict, failed]
  Q --> E
  K --> E
  S --> E
```

| Sorte | Opération | Mise à jour et version | Création | État |
|---|---|---|---|---|
| `http` | appel déclaré (méthode, chemin, corps) | appel `version`, puis `update` | appel `create`, identifiant rendu | codé |
| `sql` | instruction paramétrée (`INSERT`, `UPDATE`, upsert) | colonne de version lue, puis `UPDATE … WHERE version = $v` | `INSERT … RETURNING` | à faire |
| `kafka` | message sur un sujet déclaré, clé et valeur avec marques | aucune : un journal ne se met pas à jour | un message par changement accepté | à faire |
| `s3` | `PUT` d'un objet sous une clé déclarée, corps JSON avec marques | aucune : l'objet se remplace | un objet par changement accepté | à faire |

Règles de ces opérations :
- Deux familles existent. Une base de fiches (`http`, `sql`) met à jour une fiche, contrôle sa
  version et rend un identifiant. Un journal (`kafka`, `s3`) ajoute un message ou un objet par
  changement accepté. Un journal n'a pas de conflit.
- La clé d'idempotence d'un journal est l'identifiant de la ligne d'écriture retour. Motif : un
  lecteur reconnaît un message reçu deux fois, sans que PNeX rejoue un envoi.
- Une instruction SQL est déclarée dans le mapping, jamais écrite par la donnée. Les valeurs
  passent toujours en paramètres liés. Motif : une valeur venue d'un flow ne doit jamais devenir du
  SQL.
- L'écriture retour SQL ouvre une session en écriture, et seulement pour elle (choix de Shan,
  2026-12-04). L'étape `connector` d'un pipeline garde sa session en lecture seule (D791). Motif :
  un pipeline ingère et ne doit jamais écrire chez le tiers. L'écriture retour suit une acceptation
  humaine.
- Un objet S3 est un appel d'API (`PUT`), sous la garde d'egress R8, avec les clés au coffre (choix
  de Shan, 2026-12-04). D796, levée depuis par `catalog.md` D1199, visait le stockage des Tables et des
  fichiers de PNeX, jamais une écriture retour.
- Une sorte nouvelle ajoute une forme d'opération et son envoi. Elle ne change ni la ligne, ni
  l'état, ni l'acceptation.

**Exigences.**
1. Une proposition `object_update` doit garder les valeurs d'avant de ses clés à sa création.
2. `GET /api/v1/proposals` doit rendre `changes` (clé, avant, après), `writes_to` (systèmes d'une
   proposition ouverte) et `write_backs` (système, état, motif).
3. L'acceptation doit écrire les lignes d'écriture retour dans la transaction de l'écriture.
4. Seule une proposition acceptée doit produire une ligne d'écriture retour.
5. Une mise à jour dont la version externe a changé ne doit rien écrire dans l'outil.
6. Un appel d'écriture ne doit jamais être rejoué après une réponse perdue.
7. Le motif d'un échec doit être un code machine, jamais le texte de l'outil (R4).
8. Le mapping doit refuser une marque inconnue, un chemin qui sort de la base du connecteur et un
   connecteur qui n'est pas `rest`.
9. Déclarer `write_back` demande `ontology:write` et `connectors:use`.

**Interfaces.**

```yaml
# PUT /api/v1/ontology/outbox-consumers/odoo
key: odoo
object_types: [opportunity, activity]
write_back:
  connector: 6f1c…           # a rest connector of the org
  system: odoo               # key of external_ids
  types:
    opportunity:
      fields: { name: name, expected_revenue: expected_revenue }
      version: { method: POST, path: /json/2/crm.lead/read,
                 body: { ids: ["$id:number"], fields: [write_date] }, pointer: /0/write_date }
      update:  { method: POST, path: /json/2/crm.lead/write,
                 body: { ids: ["$id:number"], vals: "$fields" } }
    activity:
      create:
        link: activity_on
        calls:
          opportunity:  { method: POST, path: /json/2/crm.lead/message_post,
                          body: { ids: ["$linked_id:number"], body: "$prop.content",
                                  message_type: comment, subtype_xmlid: mail.mt_note } }
          organization: { method: POST, path: /json/2/res.partner/message_post,
                          body: { ids: ["$linked_id:number"], body: "$prop.content",
                                  message_type: comment, subtype_xmlid: mail.mt_note } }
        id_pointer: /0
```

- Marques, valeur JSON entière seulement : `$id`, `$linked_id` (texte), `$id:number`,
  `$linked_id:number` (nombre), `$fields` (champs mappés des valeurs acceptées), `$title`,
  `$prop.<clé>`. Dans un chemin : `{id}` et `{linked_id}`.
- `ProposalView.changes` : `[{ key, before, after }]`. `ProposalView.writes_to` : `["odoo"]`.
  `ProposalView.write_backs` : `[{ consumer, system, state, reason, updated_at }]`.
- Connecteur `rest` : `rest.headers`, en-têtes fixes non secrets. L'UI les saisit dans le formulaire
  du connecteur, un `Nom: valeur` par ligne (SEC-98).
- UI : la boîte « À valider » montre « Avant » et la section « Écriture retour ». L'onglet « Boîte
  d'envoi » montre « écrit dans <système> » et garde le mapping quand un membre modifie les types.
- Codes : `write-back-conflict`, `write-back-unmapped`, `write-back-object-gone`,
  `write-back-outcome-unknown`, `write-back-no-version`, `write-back-no-external-id`,
  `write-back-not-a-number`, et les codes `connector-*` du connecteur.
- Code : `pnex_core::ontology::write_back`, `services/ontology/write_back.rs`, migration 000199.
  Test : `tests/write_back.rs`.

**Reste à faire.**
- Saisir le mapping d'écriture dans l'UI. Aujourd'hui, il se déclare par l'API.
- Une table de valeurs par champ (clé d'énumération de PNeX → identifiant de l'outil, comme une
  étape `stage_id`). Aujourd'hui, une valeur part telle quelle.
- L'écriture retour d'un lien (une personne qui rejoint une organisation).
- Relancer une ligne `failed` depuis l'UI.
- Les opérations `sql`, `kafka` et `s3` (table ci-dessus). Pour Kafka : une sorte de connecteur
  nouvelle et une bibliothèque à choisir, après contrôle de sa maintenance et de sa licence. Le
  mapping prend alors la forme `update: { http: {…} }` : l'API change (`feat(api)!`).
- Le miroir en lecture d'un outil qui lit par `POST` (`search_read` d'Odoo) : l'étape `connector`
  d'un pipeline lit seulement par `GET` (D793).

### D1159 — Une clé locale bloque le pack qui la livre, et l'UI le dit

Une org peut créer à la main un type ou un type de lien dont un pack livre la même clé plus tard.
L'installation du pack ne reprend pas ce type local, car les deux définitions peuvent avoir deux
sens. Cas réel : dans les orgs 3 et 8, `work_item_opened_by` visait `forge_account`. Agent_ops 1.3.0
relie le ticket à un `identifier`.

- L'installation refuse avec le code `ontology-pack-key-taken` (409). `args.keys` nomme chaque clé
  en conflit, triée. L'ancien refus sans clé (`ontology-already-exists`) ne sert plus à ce cas.
- `GET /ontology/packs` donne `blocked_by` pour un pack absent ou en retard : la page Packs affiche
  ces clés et désactive le bouton d'installation.
- Une clé d'un pack qui s'appuie sur ce pack n'est pas un conflit : `hands_over` la reprend (D363).
- Un test installe tous les packs livrés dans une seule org, deux fois. Aucun pack ne doit être
  bloqué (`every_pack_installs_together`).
- Le produit ne supprime pas un type de lien qui a des liens, même fermés. Une clé locale déjà
  utilisée se libère donc hors de l'UI : voir « Reste à faire ».

### D1220 — Chaque type, propriété et lien porte sa définition, et toute IA la lit

Choix de Shan, 2026-12-12. Codé le même jour.

**Décision.** `ObjectTypeDef`, `PropertyDef` et `LinkTypeDef` reçoivent `description` (anglais) et
`descriptions` (par langue). La définition tient en 600 caractères. Elle suit le schéma : le pack la
livre, l'org peut l'écrire ou la corriger, et chaque version du type la garde. Toute IA qui lit un
objet reçoit la définition avec la donnée, sans réglage.

**Pourquoi ce choix est nécessaire.** Avant D1220, un objet disait sa forme, pas son sens. Le nom,
le genre et les valeurs admises étaient les seuls indices.

1. **Le sens existait, mais il se perdait.** Les auteurs des packs l'écrivaient en commentaire dans
   le YAML. La lecture du YAML jette les commentaires. Ni l'UI, ni l'API, ni l'IA ne les voyaient.
   Pire : 42 champs avaient déjà une clé `description`, que le moteur ignorait sans le dire.
2. **L'IA devinait à partir du nom.** Un nom court a plusieurs sens. Le tableau montre quatre cas du
   pack `crm`. Chaque erreur donne une réponse fausse qui a l'air juste.
3. **Le mode automatique rend l'erreur plus grave.** Une personne connaît son métier et voit l'écart.
   Un flow automatique (`decision-models.md` D1219) n'a pas ce savoir : il agit sur ce qu'il lit.
4. **La consigne de chaque nœud ne suffit pas.** Écrire le sens dans chaque prompt crée des copies
   qui divergent. La définition s'écrit une fois, près de la donnée.
5. **Un glossaire séparé ne règle pas ce point.** Un glossaire dit le sens d'un mot à une personne
   qui le cherche. L'IA reçoit un objet, pas un mot. Le sens doit donc venir avec l'objet.

| Propriété | Lecture fausse sans définition | Ce que dit la définition |
|---|---|---|
| `quote.amount`, `invoice.amount` | les deux montants se comparent | le devis est hors taxes, la facture est taxes comprises |
| `opportunity.probability` vide | zéro, ou une valeur tirée de l'étape | personne ne l'a donnée, ne rien déduire |
| `activity.draft` | le mail envoyé | un texte d'IA, jamais ce qui est parti |
| `opportunity.expected_close` | la date de clôture | une prévision du vendeur |

**Comment la définition arrive à chaque IA.**

```mermaid
---
config:
  layout: elk
---
flowchart LR
  P[Pack YAML] --> S[Schéma de l'org]
  E[Éditeur de type] --> S
  S --> O["Outil describe_ontology"]
  S --> M[API et MCP]
  S --> N["Nœud llm_text d'un flow"]
  S --> U[Formulaire et page de l'objet]
  O --> A[Assistant et agents]
  M --> X[Clients LLM externes]
```

- **Outils et MCP** : le modèle lit le schéma lui-même. `describe_ontology` donne la définition de
  chaque type, propriété et lien.
- **Nœud `llm_text`** : le modèle n'a aucun outil. Le serveur ajoute donc à l'appel un bloc de
  définitions (`pnex_core::ontology::meaning`). Il retient les types que les nœuds placés avant
  nomment dans leur configuration. Il garde seulement les propriétés dont la clé est dans la donnée.
  Le bloc tient en 12 000 caractères et s'arrête à une ligne entière.
- **Le graphe déployé fait foi.** Le message d'un flow ne porte pas le type de ses propriétés. Le
  serveur lit donc le graphe en base. Il ne croit pas le runtime, qui est non fiable.
- **Une fonction qui renomme une clé perd la définition de cette clé.** La fiche du nœud le dit.
- **Mise à jour d'un pack** : la définition écrite par l'org reste. Elle va dans la couche d'org, comme
  les libellés (D368, D370). Un pack ne remplace jamais le texte d'une personne (D1135).
- **Nœuds sans objet** : `vision_caption`, `media_fuse` et `text_decide` lisent une image, des
  segments ou un texte libre. Ils ne reçoivent pas de définition.

**Sécurité.** Une définition est écrite par une personne qui a le droit de modifier le schéma. Le
bloc la présente comme une définition, jamais comme une tâche. Il contient le schéma, aucune valeur
d'objet : il n'ouvre aucune lecture nouvelle.

**Options écartées.**

| Option | Raison |
|---|---|
| Garder les commentaires YAML | personne ne les lit après l'installation, et une org ne peut pas les corriger |
| Lier chaque propriété à un terme du glossaire | un pack de plus à installer et un lien à suivre avant de comprendre un champ |
| Mettre le sens dans une compétence | une compétence dit comment écrire, pour un usage. La définition vaut pour tous les usages |
| Faire nommer les types dans le nœud d'IA | un réglage de plus à oublier, alors que le graphe les nomme déjà |

**Ce que D1220 ne promet pas.** Aucune mesure ne chiffre encore le gain sur les réponses des
modèles. La mesure est dans « Reste à faire ».

### D1243 — Un filtre sur un montant dit sa devise

Un filtre sur une propriété `money` prend `{"amount": 500000, "currency": "EUR"}` ou le texte
`500000 EUR`. Le serveur compare seulement les montants dans cette devise. Il ne convertit rien. Un
nombre seul reçoit 400 `currency-required`, car avant il ne trouvait rien, sans erreur. Les règles
(`filter_matches`) et le `where` d'une métrique suivent la même forme.

### D1244 — Une requête rend les liens de ses lignes

L'option `with_links` nomme 8 types de liens au plus. Chaque ligne porte alors `links` : les liens
de ces types, dans les deux sens, à l'instant de la requête. Une ligne a 200 liens au plus, et
`links_truncated` dit qu'il y en a d'autres (exigence 14). Le masquage (D443) et le périmètre d'une
application (D434) s'appliquent à ces liens. Le nœud `ontology_query` a déjà la même option.

Option écartée : une route dédiée aux liens. Elle ajoute une route à protéger et ne filtre pas sur
les objets.

### D1245 — Un point d'intérêt porte sa position

La lecture d'un objet `map_pin` et la requête rendent `position` (`latitude`, `longitude`). Le
serveur la lit dans `map_pins`, sans copie. L'appelant doit avoir `pois:read`. Une lecture à `as_of`
n'a pas de position, car la position n'a pas d'historique. Le flux des changements n'a pas de
position non plus : déplacer un point n'écrit aucun changement.

### D1246 — L'option `indexed` disparaît

`indexed` n'avait aucun effet dans le moteur. Un index GIN couvre déjà l'égalité sur toutes les
propriétés. Le champ n'existe plus dans le schéma, l'éditeur de type ni les packs. Le serveur ignore
`indexed` dans une définition enregistrée avant.

Option écartée : un index par propriété marquée. Il ralentit chaque écriture et ajoute des index à
gérer par type et par org, sans mesure qui le justifie.

### D1247 — Un flow de PNeX trouve la position d'une ville

La ville d'un profil (`profile_city`) est un texte libre. Chaque application qui veut une carte
cherchait la position de son côté, et la gardait hors de PNeX.

Le nœud de flow `geo_geocode` demande la position d'un lieu au géocodeur par défaut de l'org
(`geo-layers.md`, L20). Il refuse l'appel si le fournisseur interdit de garder ses réponses. Le pack
`prospecting_b2b` (4.16.1) ajoute deux propriétés à `person` : `profile_location` (`geo_point`,
donnée personnelle) et `profile_city_located`, la ville déjà cherchée. Son flow « cities of
profiles » traite 100 personnes au plus par quart d'heure. Quand la ville change, il efface l'ancienne
position, puis cherche la nouvelle au passage suivant.

Options écartées :
- Une propriété qui calcule seule sa position à partir d'un texte : un appel réseau caché dans une
  écriture, et un échec difficile à voir.
- La position calculée par l'application : chaque application refait le travail, et les autres ne la
  voient pas.

### D1402 — Une identité est un lien, jamais une fusion

Décision de Shan du 2026-12-19. Elle remplace la fusion de doublons (`cases.md` K62). Codé.

Une même personne peut avoir plusieurs fiches : plusieurs noms, plusieurs pièces d'identité,
plusieurs véhicules. Le même cas existe pour une société lue dans deux registres, ou pour une machine
connue de deux outils. Une fusion perd l'origine de chaque fait, et une fusion fausse ne se défait pas.

Deux liens système portent le jugement :

| Lien | Sens |
|---|---|
| `same_as` | les deux objets sont la même entité réelle |
| `different_from` | les deux objets sont deux entités différentes, malgré ce qu'ils partagent |

- Les deux liens sont symétriques. Ils relient deux objets du même type, quel que soit ce type.
- L'attribut `reason` est obligatoire : il dit ce qui prouve le jugement. C'est une donnée personnelle.
- Chaque objet garde ses propriétés, ses liens et leur provenance.
- Fermer le lien défait le jugement. Le lien fermé reste dans l'historique.
- Un lien ouvert est un jugement rendu. Une identité seulement possible est une proposition
  `link_create` (D367), avec sa confiance et ses preuves.
- Un chemin et un voisinage ne suivent pas `different_from`, sauf si l'appelant le demande.
- Effacer une personne propose l'effacement des fiches reliées par `same_as`, dans les deux sens.
- L'ancienne route `POST /resources/edges` refuse ces deux liens, car elle ne porte pas de motif.

### D1403 — Un groupe ne se contredit jamais

Codé. Un **groupe d'identité** est l'ensemble des objets reliés de proche en proche par des liens
`same_as` ouverts.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  A[Fiche A] ---|same_as| B[Fiche B]
  B ---|same_as| C[Fiche C]
  A -. "different_from : refusé" .- C
  D[Fiche D] ---|different_from| A
  D -. "same_as : refusé" .- C
```

Le serveur lit le groupe entier avant d'écrire. Il refuse un lien qui mettrait deux objets déclarés
différents dans le même groupe, avec 409 `ontology-identity-conflict`. Une personne ferme alors le
lien qui est faux.

### D1404 — Lire le groupe comme une seule entité

Codé (lot ER2, 2026-12-19).

- La requête D185 a l'option `resolve_identity`. Au départ et à chaque saut, elle étend chaque objet à
  son groupe. `same_as` ne compte pas dans les 4 sauts. La route `GET /ontology/path` a la même option.
- Le groupe se calcule à la lecture, à l'instant `as_of`. PNeX ne stocke aucune fiche maîtresse.
- Une ligne de résultat reste une fiche. Les fiches d'une même entité portent la même valeur
  `identity`. Un agrégat compte donc des fiches, pas des entités.
- `count` compte les fiches, `entities` compte les entités. Au-delà de 10 000 fiches, la réponse ne
  donne pas `entities`.
- Plusieurs filtres peuvent tenir sur des fiches différentes de la même entité. Le nom peut être sur
  une fiche et la date de naissance sur une autre. Une telle requête prend 8 conditions au plus et
  s'arrête après 5 secondes, avec 503 `ontology-aggregate-timeout`.
- Le nœud de flow `ontology_query` a la même option et sort `identity` avec chaque objet.
- L'onglet « Même entité » d'un objet montre ses fiches, les motifs, les propriétés et les liens. Deux
  valeurs différentes s'affichent côte à côte, chacune avec sa fiche. « Séparer » ferme un lien.
- L'onglet lit 100 fiches au plus et donne le total.
- Mesure sur 150 k objets et 1,3 M liens (2026-12-19) : 3 ms pour une personne et deux sauts, 0,4 s pour
  les 100 k personnes, 5 s pour les 100 k personnes et un saut.
- Le chemin d'un dossier suit toujours le groupe. Le graphe du dossier dessine les liens `same_as`.
- Le masquage des données personnelles s'applique à chaque fiche, comme sans l'option.

### D1405 — Les règles de rapprochement sont dans les packs

Codé (lot ER3, 2026-12-19). Un type déclare ses indices dans `clues`. Le moteur ne connaît aucun métier.

| Poids | Exemple | Effet |
|---|---|---|
| `strong` | même pièce d'identité | une proposition |
| `weak` | nom proche, même véhicule, même adresse | deux indices faibles font une proposition |
| `against` | deux lieux éloignés à la même heure, dates de naissance différentes | retire la proposition et le dit |

| `on` | Ce que l'indice compare |
|---|---|
| `property` | la valeur d'une propriété `key` |
| `link` | un objet relié aux deux fiches par un lien ouvert de type `key` |
| `name` | les titres, et les noms reliés par le type `key`, à quelques lettres près et dans tout ordre |
| `place` | deux lieux à plus de 50 km, par des liens `key` dont les deux dates se recouvrent |

`only` limite un indice aux liens qui portent ces attributs. Exemple : `{kind: lives}`. Un type accepte
16 indices au plus.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  E[Objet ou lien changé] --> F[Flow de rapprochement]
  F --> P[Proposition same_as et ses indices]
  P --> G{Mode de l'org D563}
  G -->|accepté| L[Lien same_as]
  G -->|rejeté| R[Jamais reproposé]
```

- Le rapprochement est un lien déduit. Il tourne donc dans un flow, pas dans un pipeline (D998). Le
  nœud `identity_match` lit `msg.payload.object_id` et compare cet objet aux autres de son type.
- Sans réglage de l'org, une personne décide (D563). L'option `automatic` du nœud relie tout de suite
  une paire qui a un indice fort et aucun indice contraire. Une fiche qui fait déjà partie d'un groupe
  passe toujours par une personne.
- Entre deux personnes, PNeX peut proposer `same_as` (choix de Shan, 2026-12-19, qui lève
  l'interdiction K11 pour ce cas). Les deux fiches doivent être dans le même dossier ouvert, et ce
  dossier doit déclarer sa base de traitement (K38).
- Une personne décide toujours entre deux personnes, quel que soit le réglage de l'org. Il en va de
  même entre deux groupes de plusieurs fiches, où un seul lien faux relie beaucoup d'objets. Le serveur
  refuse toute autre écriture avec 409 `ontology-identity-person` : flow, import, règle, agent,
  assistant et client MCP, même pour un lien déjà fermé.
- Un indice partagé par plus de 10 entités, comme le téléphone d'un standard, perd son poids.
- Un rejet dit « pas assez de preuves ». Il n'écrit pas `different_from`, qui est un autre jugement.
  La paire ne revient pas. Un lien `same_as` fermé a le même effet.
- Quand les indices changent, le flow retire sa proposition ou la dépose avec le nouveau motif.
- Le motif cite ce que les fiches partagent. Il est classé personnel. `evidence` ne donne que le nom
  des indices. Le titre d'un objet marqué n'apparaît jamais.
- Le nœud lit les indices contraires de la fiche reçue, pas ceux des autres fiches de son groupe. La
  personne qui décide les voit dans l'onglet « Même entité ».
- Une passe compare 200 fiches au plus, les mieux placées d'abord. Elle lit par fiche les 20 noms portés
  et les 200 présences datées les plus récents.
- Effacer une personne retire le motif des propositions qui la citent.
- Déclarer la base de traitement d'un dossier ne relance pas le flow. Le changement suivant d'une
  fiche ou d'un de ses liens le relance.

### D1406 — Les pièces d'identité et les véhicules deviennent des données typées

Codé (lot ER3, 2026-12-19), pack `investigation` 3.4.0.

- **Pièce d'identité** (`identity_document`, lien `holds_document`) : nature, pays émetteur, numéro,
  dates de validité. Les trois premiers forment la clé, car deux pays peuvent donner le même numéro.
- **Véhicule** (`vehicle`, liens `drives` et `has_plate`) : il est relié à sa plaque par un lien daté.
  Une plaque change, le véhicule reste.
- **Nom porté** (`borne_name`, lien `bears_name`) : il est relié à la personne par un lien daté et
  sourcé. Il remplace le texte libre `aliases`, que le moteur ne pouvait ni dater ni comparer. Une org
  qui a rempli `aliases` garde cette propriété.
- **Date de naissance** (`birth_date`) sur la personne.

Le pack livre deux flows en brouillon, un pour les personnes et un pour les organisations. Effacer
une personne propose d'effacer ses pièces et ses noms portés.

## 12. Ontologie complète (D1437–D1452, D1510)

**Statut** : PRD du 2026-12-20. Les lots ON1, ON3 et ON4 sont codés. Le lot ON2 (D1438, D1439) est codé en partie (voir « Reste à faire »). Dans le lot ON5, D1445, D1446 et D1447 sont codés. Les autres lots ne sont pas codés. L'étude `docs/journal/ontology-2026-12-20.md` liste 16 manques (E1 à E16). Shan veut les traiter tous. Un choix marqué « Shan » est pris. Le reste attend sa relecture.

### 12.1 Termes

- **Conversion** : règle qui dit quoi faire des valeurs stockées quand un type change.
- **Plan** : effet d'un changement de type, calculé avant toute écriture.
- **Cycle de vie** : état d'un type, d'une propriété ou d'un type de lien : Expérimental, Actif, Déprécié, puis Bloqué à la date de fin (D1447).
- **Élément dépendant** : flow, règle, tableau de bord, page, application, agent, import, filtre, ensemble d'objets ou règle « Objets visibles » (D1442) qui nomme le type.
- **Empreinte** : somme SHA-256 de ce que le plan a lu. Elle change quand une de ces choses change.
- **Verrou** : choix de l'org qui refuse tout changement cassant d'un type.
- **Condition d'envoi** : règle qui doit être vraie pour qu'une action parte.
- **Écriture déclarée** : écriture d'objet ou de lien que l'action porte elle-même, sans flow.
- **Ensemble d'objets** : objets nommés au niveau de l'org. Il est vivant (une requête D185) ou figé (une liste choisie à la main).
- **Filtre enregistré** : filtres, tri et colonnes qu'une personne garde pour les réutiliser.
- **Attribut de personne** : valeur qu'un administrateur pose sur un membre (région, équipe).
- **Interface** : forme commune à plusieurs types (propriétés, liens, actions), sans objet propre.
- **Propriété dérivée** : valeur calculée à la lecture depuis les objets liés, jamais stockée.
- **Contrainte nommée** : format et valeurs permises que plusieurs propriétés partagent.
- **Scénario** : suite d'actions jouées par-dessus la donnée réelle, puis fusionnée ou jetée.
- **Branche** : copie de travail des définitions, jamais des valeurs.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  conv[Conversion] --> type[Type]
  cont[Contrainte nommée] --> type
  inter[Interface] --> type
  br[Branche] --> type
  type --> act[Action]
  act -->|écrit| obj[Objet]
  sc[Scénario] -->|rejoue| act
  filtre[Filtre enregistré] --> ens[Ensemble d'objets]
  ens --> obj
  attr[Attribut de personne] -->|limite| obj
  obj --> der[Propriété dérivée]
```

### 12.2 Lots

Choix de Shan : la sûreté d'abord.

| Lot | Contenu | Décisions | Dépend de |
|---|---|---|---|
| ON1 | Changement de schéma sûr | D1437 | — |
| ON2 | Action atomique, annulation | D1438, D1439 | — |
| ON3 | Explorateur, ensembles, filtres | D1440, D1441 | — |
| ON4 | Droits par ligne et par propriété | D1442 | I4, I5 (`iam.md`) |
| ON5 | Interfaces, dérivées, listes, contraintes, cycle de vie | D1443 à D1447 | ON1. Les dérivées attendent ON4 |
| ON6 | Scénario, branche | D1448, D1449 | ON2, ON4, ON5 |
| ON7 | Recherche par le sens, découverte de processus, lien composé, règle de conflit | D1450 à D1452, D1441 | ON3, `doc-search.md` P2 |

### 12.3 Décisions

### D1437 — Un changement cassant exige une conversion (E4)

Choix de Shan. Le serveur compare le nouveau schéma aux valeurs stockées. Un changement est cassant quand une valeur devient fausse, ou quand une propriété remplie part. C'est le cas d'un autre genre, d'une borne plus stricte ou d'un champ devenu requis.

```mermaid
sequenceDiagram
  participant P as Personne ou pack
  participant S as Backend
  participant B as PostgreSQL
  P->>S: nouvelle définition du type
  S->>B: compter les objets touchés
  alt aucun objet touché
    S->>B: enregistrer la version
  else conversion absente
    S-->>P: 409 ontology-type-breaking (propriétés, nombres)
  else conversion donnée
    S->>B: convertir et enregistrer
  end
```

- Une conversion est `cast`, `move` (vers une autre propriété), `fill` (valeur pour les vides), `drop`, `map`, `scale` ou `keep`.
- `map` renomme des valeurs (ancienne → nouvelle). Il ne touche que les valeurs que la nouvelle définition refuse.
- Changer ou retirer l'unité d'un nombre est cassant (choix de Shan, 2026-12-20). Déclarer une première unité ne l'est pas.
- `scale` calcule chaque nombre dans la nouvelle unité (`factor`, `offset`). `keep` garde les nombres quand l'ancienne unité était fausse. Les deux nomment l'unité de départ dans `from`. Ils ne font rien à une valeur dans une autre unité : un pack peut donc les garder d'une version à l'autre.
- Un `move` emporte l'unité de la valeur. La propriété d'arrivée dans une autre unité demande alors son propre `scale`.
- Les conversions s'appliquent dans l'ordre donné. Une seule valeur encore fausse annule tout.
- `move` refuse si la propriété d'arrivée porte déjà une autre valeur. `drop` retire toutes les valeurs d'une propriété supprimée. Si la propriété reste, `drop` retire seulement les valeurs que la nouvelle définition refuse.
- Le refus donne, par propriété, la raison, le nombre d'objets et 3 objets en exemple. Il ne donne jamais une valeur : le lecteur ouvre l'objet avec ses propres droits.
- La conversion porte sur les objets actifs et les liens ouverts. Un objet archivé et un lien fermé gardent leurs valeurs : ils sont de l'historique.
- L'historique garde les anciennes valeurs, même après `drop`. Le journal peut perdre une ligne (D184). Le serveur copie donc l'état d'avant dans `object_versions`, puis y garde chaque état suivant de l'objet.
- Une valeur dont la propriété a quitté le type reste protégée. Un lecteur sans le droit de lire les données personnelles ou sensibles ne la voit pas dans l'historique. Un effacement la retire (SEC-131).
- Seule une personne donne une conversion. Un client IA, un agent ou une clé d'accès reçoit le refus. L'import YAML d'un pack qui porte des conversions suit la même règle.
- Les règles de décision d'une transition (D1412) suivent la conversion, dans la même transaction. Une règle à étapes suit la propriété déplacée et la valeur renommée. Une règle automatique d'une propriété convertie disparaît : une personne décide, jusqu'à un nouveau choix de l'org. Une règle dont la transition n'est plus déclarée disparaît aussi.
- Un pack livre ses conversions avec sa version, dans `conversions:`, par `type:<clé>` ou `link:<clé>`. Elles mènent aux définitions livrées, quelle que soit la version installée. Un `move` ou un `drop` ne touche que les propriétés que le pack a livrées.
- Sans ces conversions, la montée de version est refusée avant la première écriture. `GET /packs` le dit dans `breaking`.
- La même règle vaut pour les attributs d'un lien. Sa cardinalité et ses types de bout n'ont pas de conversion : une personne ferme d'abord les liens en trop.

### D1510 — Un changement de type passe par un plan

Choix de Shan (2026-12-21). Le plan complète D1437 et prépare D1449. Le serveur le calcule sans rien écrire et sans LLM. Deux calculs sur le même état donnent le même plan.

```mermaid
sequenceDiagram
  participant P as Personne ou machine
  participant S as Backend
  participant B as PostgreSQL
  P->>S: demander le plan (définition, conversions)
  S->>B: lire le type, les valeurs et les éléments dépendants
  S-->>P: effet, éléments, version de départ, empreinte
  P->>S: enregistrer, avec l'empreinte
  S->>B: refaire le plan
  alt empreinte différente
    S-->>P: 409 ontology-type-plan-stale
  else même empreinte
    S->>B: convertir et enregistrer
  end
```

- Le plan donne le nombre d'objets, les propriétés ajoutées, retirées et modifiées, les règles du type touchées (rôle d'écriture, contenance, étape réservée à une personne), les conversions requises et les éléments dépendants.
- Il distingue trois effets. **Cassé** : l'élément lit une propriété ou une valeur qui n'existe plus. **Modifié** : l'élément nomme ce qui change, une personne le relit. **Sans effet** : l'élément nomme le type, pas ce qui change.
- Le code d'une fonction et les consignes d'un agent sont lus comme du texte. Leur effet est « modifié », jamais « cassé », car un texte ne prouve pas une lecture.
- Une règle « Objets visibles » (D1442) est cassée si sa propriété part ou change de genre, ou si une valeur portée par un membre quitte la liste. Le membre ne verrait plus ces objets.
- Le plan compte les éléments que le lecteur n'a pas le droit de voir, par effet. Il ne les nomme jamais. L'effet total en tient compte.
- **Quand le plan est exigé** : dès que le changement casse ou modifie une valeur ou un élément. Sans empreinte, le serveur répond `ontology-type-plan-required`. Un changement sans effet passe sans plan.
- L'empreinte porte la version de départ, la définition, les conversions, le verrou et tous les éléments dépendants, visibles ou non. Elle ne porte pas le nombre d'objets : une ingestion en cours ne périme pas un plan.
- **Qui applique** : une personne, quand le plan exige une conversion ou casse un élément. Une machine reçoit `ontology-type-person`.
- Une machine dépose alors une proposition `type_change` dans « À valider » (`proposals.md`, D563). La proposition garde la définition et les conversions. Le serveur refait le plan à la lecture, et la décision porte l'empreinte lue. La personne peut choisir d'autres conversions. Elle ne change pas la définition.
- **Verrou** : un administrateur verrouille un type avec un motif. Tout plan cassant et toute conversion sont alors refusés (`ontology-type-locked`), même celui d'un pack, et la suppression du type aussi. Il n'existe aucun passe-droit. Pour passer, un administrateur retire le verrou. Les deux gestes vont au journal.
- Un pack calcule ses propres plans. S'il casse un type verrouillé, `GET /packs` le dit dans `locked` et rien n'est écrit.

### D1438 — Une action écrit elle-même, en une transaction (E1)

Choix de Shan, qui modifie D183. Une action déclare des écritures et des conditions. Le serveur les exécute en une transaction : tout réussit ou rien n'est écrit. Il rend la liste des objets et des liens modifiés.

- Un effet externe ou physique passe toujours par un flow (D123, D564). Il part après la transaction. S'il échoue, la donnée reste et l'échec se voit.
- Une action qui n'a que des écritures déclarées n'a pas besoin d'un flow déployé. Sans écriture ni flow, elle répond toujours `ontology-action-no-flow`.
- Un paramètre peut désigner un objet ou plusieurs. L'objet courant ou la sélection donne sa valeur par défaut.
- Une condition utilise la grammaire des filtres D185, étendue à « toutes », « une » et « aucune ». Elle lit l'objet, un paramètre ou la personne.
- Chaque condition porte son message, en anglais et en français.
- Une condition ne peut pas être « la personne n'est pas dans ce groupe ». Un groupe inconnu la rendrait vraie à tort.
- Un essai à blanc montre les conditions et les écritures, sans rien écrire.
- Les contrôles existants restent : `write_role`, transitions (D1062, D1411), masques D443, `expected_version`.
- Le mode D563 porte sur l'action entière. Une machine dépose une seule proposition, pas une par objet.
- Une seule entrée de journal relie l'auteur, l'action, sa version, ses paramètres et tous les objets touchés.
- Une valeur qui commence par `$` nomme un paramètre. `$$` écrit un texte qui commence par `$`.
- Une condition qui nomme un paramètre vide n'est pas remplie. Sans cette règle, un champ laissé vide lèverait la condition.
- Une condition lit le rôle de la personne (`$me.role`) et ses équipes (`$me.teams`, par id). Elle accepte `eq` et `in`, dans `all` ou `any`, avec des valeurs écrites dans l'action. Un paramètre y est refusé, car la personne choisirait la réponse. Une équipe effacée ne remplit jamais la condition.
- Comparer la personne à l'objet (« seul le responsable clôture ») attend D1442 : un administrateur doit d'abord relier le compte à sa fiche (choix de Shan, 2026-12-21).
- Le serveur relit les conditions sur l'objet verrouillé, dans la transaction. `{"unlink": "<lien>"}` ferme les liens ouverts de ce type.
- Les liens se ferment avant que les nouveaux s'ouvrent : un lien à une seule cible peut donc changer de cible.
- La section « Actions » de la page d'un type règle les paramètres, les conditions et les écritures. Un type système n'a pas cette section (D176).
- Un compte de service demande une action par `POST …/actions/{key}/ask` (permission `ontology.actions:ask`, choix de Shan du 2026-12-21). Il n'écrit et ne lance jamais rien. Une action sans écriture suit la même voie : ses flows partent à l'acceptation.
- Un client IA qui lance une action à écritures dépose la même proposition, de `kind: action_run`. La réponse porte `proposed: true`, et `invocation_id` nomme la proposition. Rien n'est écrit.
- Le serveur vérifie les conditions avant de déposer la proposition, puis pour la personne qui décide. Une condition qui lit le rôle ou les équipes d'un compte de service attend cette personne.
- Un compte a 500 demandes ouvertes au plus. Au-delà, la réponse est 409 `ontology-asks-full`.
- Un objet marqué refuse l'action, sa vérification et sa demande à qui n'a pas l'habilitation (`marking-required`).
- Seule une personne accepte. L'action entière s'exécute avec ses droits, en une transaction avec l'acceptation.
- Si l'objet ou la définition de l'action a changé depuis la demande, l'acceptation reçoit 409 `ontology-version-conflict`.
- La proposition expire après 7 jours. La même demande rend la proposition ouverte, ou celle qu'une personne a refusée, tant qu'elle n'a pas expiré.

```json
{
  "key": "assign",
  "name": "Assign",
  "params": [{ "key": "technician", "kind": "ref", "to": ["person"] }],
  "conditions": [
    { "all": [{ "key": "status", "op": "eq", "value": "open" }],
      "message": "Only an open order can be assigned.",
      "messages": { "fr": "Seul un ordre ouvert peut être affecté." } }
  ],
  "writes": [
    { "set": { "status": "assigned" } },
    { "link": "assigned_to", "target": "$technician" }
  ]
}
```

### D1439 — L'auteur annule son action si rien n'a bougé (E11)

Choix de Shan. L'auteur de l'action peut l'annuler. Un administrateur aussi. PNeX remet les anciennes valeurs dans une nouvelle version. Tout revient, ou rien.

- Si un objet touché a changé depuis, le serveur refuse (`ontology-action-changed-since`) et montre ce qui a changé.
- L'annulation ne rappelle jamais un message déjà parti. L'écran le dit avant la confirmation.
- Elle passe les mêmes droits que l'action d'origine, au moment de l'annulation. Une transition (D1062) que le type ne déclare pas dans l'autre sens est donc refusée.
- La table `action_runs` garde des ids et des instants, jamais une valeur. Les anciennes valeurs viennent de `object_versions` : un effacement les retire, et l'annulation est alors refusée.
- Une machine n'annule jamais une action. L'annulation n'a pas de durée maximale (choix de Shan, 2026-12-20).

### D1440 — Un filtre enregistré appartient à son auteur (E5)

Choix de Shan. Chaque personne garde ses filtres pour s'en servir à nouveau. Seul l'auteur d'un filtre peut le modifier, l'effacer ou le partager. Les autres s'en servent ou le copient.

- Le partage va à une personne, à une équipe ou à l'org.
- Partager un filtre ne donne jamais accès à un objet. Chacun voit ses seuls objets.
- L'auteur fait d'un filtre un ensemble d'objets de l'org s'il a le droit de créer un ensemble.
- Un filtre et un ensemble sont une même donnée (table `object_sets`). Une clé en fait un ensemble. Cette clé ne change plus.
- Une machine ne partage pas un filtre, ne crée pas d'ensemble et ne modifie pas ce que d'autres utilisent.
- Quand l'auteur quitte l'org, ses filtres jamais partagés sont effacés. Un filtre partagé continue de servir. Un administrateur peut le reprendre à son nom ou l'effacer (choix de Shan, 2026-12-20).

### D1441 — L'ensemble d'objets est une notion de l'org, l'explorateur la montre (E5, E13)

Choix de Shan, qui étend D434. Un ensemble nommé sert aux applications, règles, flows, pages, tableaux de bord et agents. Il se calcule avec les droits du lecteur.

Tout membre peut créer un ensemble et se servir de ceux des autres. Seuls son auteur et un administrateur le modifient ou l'effacent, car des applications et des règles en dépendent (choix de Shan, 2026-12-20).

Dans l'onglet Objets, une personne doit pouvoir :

- filtrer par propriété, depuis une liste ou un graphique, pour garder ou exclure des valeurs
- passer aux objets liés, avec le chemin suivi toujours visible
- comparer deux ensembles
- lancer une action sur la sélection (D1438), exporter la sélection
- chercher par le sens **dans** un ensemble, jamais sur toute l'org d'abord (lot ON7)

Le moteur a déjà les filtres, les sauts, les agrégats (D579) et le tableau croisé (AN4). Le lot branche l'écran dessus.

Sont faits : le filtre par propriété, depuis une liste ou le compte par valeur, le passage aux objets liés, le chemin, les filtres enregistrés, les ensembles, la comparaison, l'export CSV et l'action sur les objets cochés d'une page. Un ensemble a aussi un manifeste YAML, de `kind: ObjectSet`, retrouvé par sa clé. Un filtre n'en a pas, car il appartient à une personne.

Une requête nomme un ensemble par sa clé, dans `object_set`. Les autres champs de la requête réduisent encore la sélection. Ce champ sert donc à tout ce qui lit des objets : règle, flow, bloc de page, tableau de bord, assistant, agent et API.

- Le serveur calcule l'ensemble à chaque lecture, avec les droits du lecteur. Une règle garde les droits de son auteur.
- Un ensemble ne peut pas en nommer un autre, car il pourrait se nommer lui-même. Un filtre enregistré peut nommer un ensemble.
- Le serveur refuse d'effacer un ensemble que nomme une règle, un flow déployé, un tableau de bord ou une application (`ontology-set-in-use`). `args.names` cite dix noms au plus. Le serveur ne cherche ni dans les pages, ni dans les filtres enregistrés.
- Un ensemble effacé, ou qui nomme un type disparu, donne une erreur sur `object_set`. Une règle qui le nomme ne se déclenche plus.
- Une clé d'API à date fixe ne peut pas nommer d'ensemble, car sa définition est celle d'aujourd'hui.
- Modifier un ensemble change ce que lisent les flows et les règles qui le nomment, sans nouveau déploiement.

### D1442 — Un droit par ligne compare un attribut de la personne à l'objet (E3)

Choix de Shan. Il précise la granularité « Objet » de D296. Exemple : la région du membre est celle du site.

- Un administrateur pose l'attribut dans PneX, sur la fiche du membre (choix de Shan, 2026-12-21). La personne ne peut jamais modifier ses propres attributs.
- Une politique d'objet cache la ligne. Une politique de propriété cache la valeur. Les deux se combinent.
- Sans attribut, la personne ne voit pas la ligne.
- Un propriétaire ou un administrateur de l'org voit toutes les lignes (choix de Shan, 2026-12-21). Pour lui cacher un objet, l'org emploie un marquage (D798).
- Un objet sans valeur à comparer reste caché aux autres membres (choix de Shan, 2026-12-21). L'écran de la politique donne le nombre de ces objets.
- La politique est un prédicat SQL dans chaque lecture. La liste d'identifiants des objets marqués (`governance::hidden_objects`) ne suffit pas : une politique peut cacher presque tous les objets d'un type.
- Une requête, un compte et une recherche portent la politique comme condition SQL. Une fiche, un lien et un graphe vérifient en une seule requête les objets de la réponse.
- Un objet hors de portée quitte la réponse, avec ses liens (D297). Un objet marqué reste visible sous un nom masqué (D801).
- Une politique est activable seulement quand toutes les lectures l'appliquent.
- Les attributs sont sur l'adhésion (`organization_members.attributes`), une clé et ses valeurs. Ils disparaissent avec elle. Un compte de service n'en a pas : il ne voit donc aucune ligne sous politique.
- La propriété que la politique compare doit être une énumération, une référence ou une contrainte nommée, jamais un texte libre. Sinon, celui qui écrit le texte se donne l'accès.
- Une personne ne peut pas modifier cette propriété pour faire sortir un objet de sa portée ou l'y faire entrer, sauf droit explicite.
- Le nom d'une propriété cachée reste visible. Si son existence est sensible, il faut un type séparé.
- Le bouton « Voir comme » d'un membre donne, par type sous règle, ses objets visibles sur le total et trois objets qu'il ne voit pas (choix de Shan, 2026-12-22). Personne n'agit au nom du membre.

**Danger :** une politique d'objet ne protège pas la Table source. L'écran doit nommer ces Tables et proposer de les marquer (D798).

### D1443 — Une interface dit ce que plusieurs types ont en commun (E6)

Un pack déclare une interface (choix de Shan, 2026-12-22). Un type en porte plusieurs, et une interface peut en étendre une autre. Le type dit quelle propriété remplit chaque champ de l'interface.

- La requête D185, les actions, `ontology_trigger` et les bouts d'un lien acceptent une interface à la place d'un type.
- `role` (D441) reste le mot du moteur pour un concept unique par org.
- L'ontologie commune (D1431) peut déclarer ses types de base comme interfaces. Ce point se tranche avec le lot BA-L6.

État : la requête et les bouts d'un lien sont codés. Un pack déclare `interfaces` : une clé, un nom, `extends` et des champs `fields` (une clé et une sorte chacun). Un type déclare `implements` : pour chaque interface, la propriété qui remplit un champ. Sans correspondance, la propriété a la clé du champ. À la lecture du pack, le serveur complète `implements` avec les interfaces étendues. Il refuse un champ sans propriété de même sorte et de même `many`, une interface inconnue ou une clé d'interface égale à une clé de type. Seul un pack écrit `implements` : un type écrit à la main garde la valeur stockée (`def.implements` invalide sinon). Une requête nomme `interface`. Un filtre sur un champ lit, pour chaque type, la propriété qui le remplit. Un bout de lien `from_types` ou `to_types` accepte une clé d'interface. Premier cas : `installed_equipment` (maintenance 1.16.0), porté par `machine`, `pump`, `controller` et `compressor`.

Un nœud `ontology_trigger` peut suivre une interface. Il reçoit alors les événements de chaque type qui la porte, et `properties` nomme les champs de l'interface. Chaque événement emporte la correspondance des interfaces suivies (`implements`), et le serveur la retire avant la livraison au flow. `states` exige un type.

Une interface peut déclarer des actions (choix de Shan, 2026-12-23). À la lecture du pack, chaque type qui la porte reçoit une copie de l'action. Les conditions et les écritures de la copie lisent la propriété qui remplit chaque champ. La copie garde le nom de son interface (`interface`). Un nœud `action_trigger` sur l'interface reçoit donc l'action de chaque type. Premier cas : `start_maintenance` passe de `machine` et `pump` à `installed_equipment` (maintenance 1.17.0).

Reste à faire : `states` sur une interface. Un tri sur un champ d'interface. Un écran qui montre les interfaces d'un type.

### D1444 — Une propriété dérivée se calcule avec les droits du lecteur (E7)

Choix de Shan pour les droits. La définition donne un chemin de liens et un agrégat D579.

Choix de Shan (2026-12-22) : le serveur calcule une dérivée sur la fiche d'un objet, et dans une liste ou une requête seulement si la colonne est demandée. Il fait un calcul par dérivée pour toute la page, pas un par objet. Au début, une dérivée ne sert ni au tri ni au filtre.

- Le calcul porte sur les objets visibles. Si des objets sont cachés, l'écran, l'API et l'IA reçoivent la marque « partiel ».
- La marque ne donne jamais le nombre d'objets cachés.
- Le chemin a `MAX_HOPS` sauts au plus. Une dérivée ne lit pas une autre dérivée.
- Une règle ou un flow la lit avec les droits de son auteur.
- Elle suit `as_of`, comme le reste de la requête.

État : codé. Un type déclare `derived` : une clé, un nom, un chemin `path` de sauts, un agrégat `op` (D579), une propriété et un filtre `where` optionnels. Une requête nomme ses dérivées dans `derived`. Chaque saut garde les règles du lecteur (marques D801, règles de lignes D1442). Une seconde marche, sans ces règles, met seulement la marque `partial`. Une dérivée qui lit une propriété cachée au lecteur n'a pas de valeur. Premier cas : `machine.open_work_orders` (maintenance 1.15.0).

### D1445 — Une propriété peut porter une liste simple (E8)

Choix de Shan. Une propriété reçoit `many: true` : plusieurs valeurs du même genre (texte, nombre, date, énumération, url). L'ordre est gardé et les doublons sont refusés (`duplicate`). Une liste a `LIST_MAX` (100) valeurs au plus. Une liste vide est l'absence de valeur.

- Un filtre porte sur « contient une de » (`contains_any`) ou « contient toutes » (`contains_all`). Sur une liste, le moteur refuse les autres opérateurs, sauf `exists` et `missing`.
- Une liste ne peut pas être unique, ni avoir des transitions, un `normalize_by`, un `final_of` ou un `input_of`.
- Dès qu'une valeur a sa date ou sa source, c'est un objet lié. Pas de propriété composée, pas de réducteur.
- La conversion D1437 `cast` met une valeur dans une liste d'une valeur. Avec `separator`, elle coupe un texte en valeurs. Une liste d'une valeur redevient sa valeur.
- Premiers cas : `equipment_model.variants`, `observed_page.cited_codes` et `market_segment.activity_codes` (coupés à la virgule), `opportunity.missing_criteria` (coupé à la ligne). La fonction `crm` qui écrit les critères manquants écrit une liste.

### D1446 — Une contrainte nommée sert à plusieurs propriétés (E9)

Choix de Shan (2026-12-22) : la contrainte vit dans le pack, pas dans une table de l'org.

- Un pack déclare ses contraintes dans `constraints`. Une contrainte a la forme d'une propriété : clé, genre, valeurs, bornes, longueur, `normalize`, `normalize_by`, textes des valeurs, définition.
- Une propriété cite une contrainte par `constraint`, à la place de son genre.
- Le serveur lit le pack et copie dans la propriété le genre, la forme normalisée et les bornes de la contrainte. Il copie aussi les textes des valeurs et la définition, si la propriété n'en a pas.
- La contrainte vient du pack, ou d'un pack qu'il requiert (`requires`). Une contrainte inconnue rend le pack invalide.
- Corriger la contrainte corrige toutes ses propriétés à la montée du pack, par la conversion D1437.
- Le premier usage : la source d'une piste et la source d'une opportunité du pack `crm`.

### D1447 — Un type, une propriété ou un lien a un cycle de vie (E10)

Choix de Shan pour l'effet de l'état « déprécié ». Choix de Shan pour l'état de départ (2026-12-22) : un type, une propriété ou un type de lien d'un pack, et tout ce qui existait avant D1447, est Actif. Ce qu'une personne crée à la main commence Expérimental.

```mermaid
stateDiagram-v2
  [*] --> Expérimental
  Expérimental --> Actif : publier
  Actif --> Déprécié : raison, date de fin, remplaçant
  Déprécié --> Actif : annuler
  Déprécié --> Bloqué : date de fin passée
  Bloqué --> Déprécié : reporter la date
  Bloqué --> [*] : supprimé par une personne
```

- Le champ `lifecycle` porte l'état : `experimental`, `active` ou `deprecated`, avec `reason`, `ends_on` et `replaced_by`. Bloqué n'est pas stocké : un élément déprécié est bloqué à partir de sa date de fin.
- Expérimental : la suppression est permise. Toutes les propriétés d'un type expérimental sont expérimentales. Actif : la suppression est refusée (`ontology-still-active`). Un élément publié ne redevient jamais expérimental.
- Publier un type dans l'éditeur publie aussi ses propriétés expérimentales.
- Une définition envoyée sans `lifecycle` garde l'état enregistré (choix de Shan, 2026-12-22) : un client qui ignore le champ ne publie pas un brouillon. Le serveur écrit toujours `lifecycle` dans ses réponses. Un nouveau type, une nouvelle propriété ou un nouveau type de lien sans `lifecycle` prend l'état par défaut.
- Déprécié : tout marche, avec un avertissement. L'UI l'affiche dans le formulaire d'un objet. Le déploiement d'un flow rend `deprecated`. La création d'un objet répond avec l'en-tête `Sunset` (RFC 8594).
- Bloqué : créer un objet, donner une première valeur à une propriété ou créer un lien est refusé (`ontology-retired`, `args.kind`, `args.key`). Lire, corriger une valeur et fermer un lien restent possibles.
- Retirer une propriété active à la main est refusé avant sa date de fin. Une montée de pack retire ses propriétés elle-même.
- PNeX ne supprime jamais un type seul.
- Le plan d'un changement (D1510) liste ce qui dépend du type.

### D1448 — Un scénario est un groupe de propositions (E2)

Choix de Shan. Un scénario garde une suite d'actions D1438, lue par-dessus la donnée réelle. Il n'existe pas de second système d'accord : la fusion est l'accord sur le groupe, avec les étapes de D1064.

```mermaid
stateDiagram-v2
  [*] --> Ouvert : créer
  Ouvert --> Ouvert : jouer une action
  Ouvert --> Soumis : demander la fusion
  Soumis --> Ouvert : corriger
  Soumis --> Fusionné : accepter
  Soumis --> Jeté : rejeter
  Ouvert --> Jeté : expirer
  Fusionné --> [*]
  Jeté --> [*]
```

- La requête D185 accepte un scénario, comme elle accepte `as_of`. Deux scénarios se comparent.
- La fusion rejoue les actions dans l'ordre, en une transaction. Les droits et les conditions se vérifient de nouveau.
- Si un objet a changé entre-temps, l'écran montre l'écart avant la fusion.
- Un effet externe part seulement à la fusion. Une action physique ne part jamais d'un scénario (D564).
- Un changement de type rend le scénario périmé. Il faut alors le rejouer.
- Un scénario expire après 31 jours par défaut. L'org règle cette durée.
- Les propositions d'un scénario ouvert ne s'affichent pas dans « À valider ».

### D1449 — Une branche porte les définitions, pas les valeurs (E12)

Choix de Shan, qui précise D556. Une branche porte ensemble types, liens, actions, flows et applications. Le scénario porte les valeurs.

- Chaque élément modifié reçoit son propre accord. La fusion attend tous les accords.
- La fusion applique tout en une transaction, avec les conversions D1437.
- Si l'élément a changé sur la version principale, une personne choisit la bonne version.
- Un flow de la branche s'essaie dans un scénario. Il n'écrit jamais dans la donnée réelle, ni dehors, ni dans le physique.

### D1450 — L'historique d'un état montre le processus réel (E14)

La vue processus D1415 compare les transitions prévues (D1062) aux passages réels (`object_transitions`, D722). Elle donne le nombre et la durée de chaque passage. Elle distingue trois cas : prévu et vu, prévu jamais vu, vu jamais prévu. Un objet a un seul état par processus. Un filtre cache les passages rares.

État : codé (2026-12-23). La source est la trace durable `object_transition_trace` (D1065) en PostgreSQL, pas le flux O2 de D722 : la vue garde ainsi les droits du lecteur. `ProcessStatus.moves` donne chaque changement vu, avec le nombre d'objets et la durée médiane dans l'état quitté. Un changement prévu jamais vu a `count` 0. La section « Processus réel » de la vue processus montre les trois cas, et « Au moins » cache les changements rares. Un changement prévu jamais vu reste toujours affiché.

Reste à faire : une période de lecture. Aujourd'hui, la vue lit toute la trace, dans la limite de 5 secondes.

### D1451 — Un lien composé traverse un objet intermédiaire (E15)

Un type de lien peut se déclarer par un chemin : `person → assignment → project`. Il se calcule à la lecture et ne s'écrit pas. Si l'objet intermédiaire est caché au lecteur, le lien n'existe pas pour lui (D297).

Choix de Shan (2026-12-23) : le premier lot calcule le lien composé sur la fiche d'un objet et dans le filtre d'une requête.

État : codé. Un type de lien déclare `path` : 2 à `MAX_HOPS` sauts, chacun sur un type de lien stocké. Il n'a ni attribut ni symétrie. Toute écriture d'un lien composé est refusée. La lecture d'un objet donne `composed` : pour chaque lien composé, les objets atteints depuis l'un ou l'autre bout, 100 au plus (`truncated`). Un filtre de requête sur la clé d'un lien composé accepte `eq`, `ne`, `in`, `exists` et `missing`. Chaque objet du chemin garde les règles du lecteur (marques D801, règles de lignes D1442). Premier cas : `received_part`, de `installed_equipment` à `spare_part` par l'ordre de travail (maintenance 1.18.0).

Reste à faire : le graphe d'un dossier, `traverse` d'une requête et les nœuds de flow.

### D1452 — Un mapping choisit qui gagne entre la source et la personne (E16)

Aujourd'hui, la correction humaine reste tant que la source ne change pas la valeur (Q-P6, `pipelines.md`). Ce comportement reste le défaut. Un champ d'un mapping peut choisir « la personne gagne ». La nouvelle valeur de la source devient alors une proposition, jamais une perte silencieuse.

État : codé. Une propriété d'un mapping déclare `person_wins: true`. Si la valeur dans l'ontologie diffère de la valeur du dernier run, une personne l'a changée. Une nouvelle valeur de la source devient alors une proposition `object_update`, et le run n'écrit pas cette propriété. Les autres propriétés de l'objet s'écrivent. Sans base (premier run), la source écrit.

### 12.4 Exigences

Ces exigences suivent la liste du §7.

23. Un changement cassant sans conversion doit être refusé, avec le nombre d'objets touchés (D1437).
24. Une action dont une écriture échoue ne doit laisser aucune écriture (D1438).
25. Une condition non remplie doit rendre son message, sans dévoiler une propriété masquée (D1438).
26. Une annulation doit être refusée si un objet touché a changé depuis (D1439).
27. Seul l'auteur d'un filtre doit pouvoir le modifier, l'effacer ou le partager (D1440). Le serveur répond 403 aux autres.
28. Un filtre ou un ensemble partagé ne doit montrer à chacun que ses objets visibles (D1440, D1441).
29. Une personne ne doit pas pouvoir modifier ses propres attributs (D1442).
30. Une personne sans l'attribut demandé ne doit pas voir la ligne, ni son compte, ni son titre dans la recherche (D1442).
31. Une valeur dérivée partielle doit le dire à l'UI, à l'API et à l'IA (D1444).
32. Créer un objet d'un type bloqué doit être refusé. Le lire et le corriger doivent rester possibles (D1447).
33. Un scénario ouvert ne doit produire aucun effet externe ni physique (D1448).
34. Une fusion doit revérifier les droits et les conditions au moment où elle s'applique (D1448, D1449).
35. Le calcul d'un plan ne doit rien écrire et ne doit appeler aucun LLM (D1510).
36. Un changement qui casse ou modifie une valeur ou un élément doit porter l'empreinte du plan de l'état courant (D1510).
37. Un plan doit compter les éléments que le lecteur ne peut pas voir, sans donner leur nom ni leur identifiant (D1510).
38. Une machine ne doit pas appliquer un plan qui convertit des valeurs ou casse un élément (D1510).
39. Un type verrouillé doit refuser tout plan cassant, venu d'une personne, d'une machine ou d'un pack (D1510).

### 12.5 Interfaces

| Route (sous `/api/v1/ontology`) | Permission | Effet |
|---|---|---|
| `PUT /types/{key}` | `ontology.schema:write` | accepte `conversions` et `plan` (empreinte), répond 409 `ontology-type-breaking`, `ontology-type-plan-required` ou `ontology-type-plan-stale` |
| `POST /types/{key}/plan` | `ontology.schema:write` | calcule le plan, n'écrit rien (D1510) |
| `POST /types/{key}/propose` | `ontology.schema:write` | dépose une proposition `type_change`, répond 202 (D1510) |
| `PUT /types/{key}/lock` | `ontology.schema:write`, une personne | verrouille ou déverrouille avec un motif (D1510) |
| `PUT /types/{key}`, `PUT /link-types/{key}` | `ontology.schema:write` | `lifecycle` dans la définition, et dans chaque propriété (D1447) |
| `POST /objects/{id}/actions/{key}` | `write_role` du type | rend les objets et liens modifiés |
| `POST /objects/{id}/actions/{key}/check` | `write_role` du type | essai à blanc |
| `POST /action-runs/{id}/undo` | auteur ou `admin` | annule (D1439) |
| `/object-sets`, `/object-sets/{id}` | `ontology:read`, `ontology.filters:write` pour garder un filtre, `ontology:write` en plus pour un ensemble. L'auteur modifie, ou un `admin` pour un ensemble et un filtre sans auteur | filtres et ensembles |
| `POST /object-sets/compare/query` | `ontology:read` | compte ce que deux requêtes partagent, 200 000 objets au plus de chaque côté |
| `/scenarios`, `/scenarios/{id}/submit` | `ontology:write` | scénarios |
| `/branches`, `/branches/{id}/merge` | `ontology.schema:write` | branches |

Chaque route suit `api.md`. Ni MCP ni l'assistant ne peuvent annuler, fusionner ou supprimer.

Le tableau de D563 reçoit trois lignes. Leur mode par défaut est `human` :

- lancer une action à écritures déclarées
- soumettre un scénario
- écrire une valeur de source contre une correction humaine

### 12.6 Reste à trancher

Ces choix reviennent à Shan.

1. **Propriété composée (D1445)** : écartée aujourd'hui. Rouvrir si un pack a un vrai cas.

## Annexe A — Ontologie et stockage graphe

### A1. Principes

POI et placements sont des types intégrés, migrés, jamais dupliqués (D191). Le méta-modèle (format
des schémas, types et liens système, interface graphe) vit dans `pnex-core`.

### A2. Stockage : identité universelle

| Option | Verdict |
|---|---|
| Tout dans des tables `object` / `link` génériques | Écartée : chemins chauds en JSONB, perte des FK typées et des entités SeaORM |
| `ResourceRef` en chaîne, sans identité | Écartée : pas de FK sur les liens, intégrité par purge applicative |
| **Table d'identité pour tout objet, contenu natif en place** | **Retenue** (D177) |

Contraintes pour toute projection graphe future : identifiants stables, un type par lien, source et
destination explicites.

### A3. Accès graphe

| Besoin | Mécanisme |
|---|---|
| Parcours de la requête D185 | jointures et CTE générées par le cœur Rust, timeout et plafond de lignes |
| Voisinage, impact, plus court chemin | lecture niveau par niveau (D589) |
| Algorithmes (cycles, composantes) | `petgraph` ou code pur de `pnex-core`, sur le sous-graphe chargé |
| Filtre temporel | SQL sur `valid_from` / `valid_to` |

Toutes les requêtes graphe passent par une seule interface, un trait Rust. L'API D185 reste bornée à
4 sauts. SQL/PGQ n'est pas dans PostgreSQL 19 (vérifié sur 19beta4). Il donnerait seulement une
syntaxe. PNeX reste sur PostgreSQL 18. Il passera à 19 en GA, quand PostGIS et pgvector le suivront
sur arm64. pgRouting (GPL-2) et Apache AGE (A4) sont des branchements possibles, jamais des
prérequis.

Une ontologie opérationnelle n'exige pas de base graphe : objets en tables, liens par clés, parcours
bornés. L'écart réel est dans les actions, les droits fins et l'intégration de sources.

### A4. Apache AGE : réserve, pas départ

- AGE (Apache-2.0) apporte openCypher et les chemins de longueur variable.
- Cible éventuelle : une projection en lecture, alimentée par triggers, sur le même serveur.
  PostgreSQL relationnel reste la source de vérité. PNeX fonctionne sans AGE.
- AGE seul est écarté : perte des jointures, `agtype` sans schéma, temporel verbeux, pas de
  migrations Loco, retard possible sur les versions majeures.
- Le coût réel d'une projection est la cohérence de deux modèles, pas le disque.

### A5. Options écartées

| Option | Raison |
|---|---|
| Neo4j | Une brique de plus, GPL pour la version Community |
| SurrealDB | Licence BSL |
| XTDB, ArcadeDB | JVM, trop lourd pour le serveur de référence |
| AgensGraph | Fork de PostgreSQL : il remplace la base de toute la plateforme |
| Grafeo, LadybugDB, NeuG | Une base de plus à synchroniser, isolation par org à refaire. À tester seulement si AGE échoue |
| DuckDB + DuckPGQ | Dépassements de temps et erreurs au comparatif |
| FalkorDB, TuringDB | Licences SSPL, BSL |

### D589 — Graphe à grande échelle : PostgreSQL d'abord, AGE en réserve

Shan a tranché le 2026-11-04. PostgreSQL reste la seule source de vérité. PNeX corrige la requête de
parcours avant d'ajouter un composant. AGE reste la seule réserve : une projection en lecture,
jamais une dépendance d'une fonction essentielle. Si PNeX l'adopte, ce sera un seul graphe à labels
génériques (`object`, `link`). L'org devient une propriété filtrée dans chaque requête.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  s[Objet de départ] --> l[Lire un niveau]
  l --> c{Plafond ou délai de 3 s ?}
  c -- oui --> t[Fin, truncated = vrai]
  c -- non --> n{Profondeur atteinte ?}
  n -- non --> l
  n -- oui --> ok[Réponse complète]
```

- Voisinage et impact lisent niveau par niveau, sans revisite, plafonnés à 5 000 liens
  (`EDGES_MAX`). La réponse porte `truncated`.
- L'impact suit le sens des liens, dans la limite de `depth`.
- Le chemin part des deux extrémités, plafonné à 200 000 liens (`PATH_EDGES_MAX`). Coupé avant
  d'aboutir, il répond 503 `ontology-path-incomplete`, jamais un faux 404. Trouvé malgré une coupe,
  il porte `truncated`.
- Test : `tests/ontology.rs`, `a_walk_past_its_cap_says_so`.

Mesure de référence (30 M de liens, PostgreSQL réglé, 95ᵉ percentile à 3 sauts) :

| Cas | Index actuels | Index couvrants |
|---|---|---|
| Plafond de 5 000 liens, objet ordinaire | 25 ms | 10 ms |
| Plafond de 5 000 liens, objet très connecté | 9 ms | 5 ms |
| Sans plafond, objet ordinaire (~555 000 liens) | 2,3 s | 1,2 s |
| Sans plafond, objet très connecté (~24 M de liens) | délai dépassé | 89 s |

La cible (moins de 500 ms à 3 sauts sur 30 M de liens) est atteinte avec un plafond signalé. Le
graphe de test est synthétique, à une seule org, sans `as_of` ni masquage. Le comparatif public
`graph-bench` ne tranche pas : il ne mesure pas PostgreSQL.

**Conditions pour rouvrir la question.** Une seule suffit. Sans elle, la question reste close.

1. La requête corrigée rate la cible sur des données réelles.
2. Des parcours de 5 sauts ou plus, interactifs, sur des millions d'objets, deviennent un goulot.
3. Cypher devient un besoin utilisateur.

Dans ce cas, tester AGE en projection, sur les mêmes graphes : réponses, disque, 8 clients,
écritures concurrentes, `kill -9`. Une autre base entre seulement si AGE échoue et qu'elle fait 10
fois mieux sans perte de données.

## Annexe B — Calendrier GMAO

La GMAO est un pack (D190). Le noyau gagne seulement ce qui sert aussi hors maintenance : la
propriété `recurrence` et l'état d'occurrence des plages. L'étude de l'existant (roadmap P2.20,
décision #26) est dans `research/gmao-calendar/` : une fiche par projet, `matrice.md`, `patterns.md`
(18 patterns, 9 anti-patterns) et `modele-cible.md`. Le solveur d'optimisation et le serveur CalDAV
sont hors de l'étude.

### B1. Objectif

Étudier des projets open source sur quatre plans : modèle métier, UX, moteur de récurrence,
optimisation. En tirer des règles en langage naturel, puis écrire le code depuis zéro en Rust.

### B2. Règles d'étude (clean-room)

PNeX est sous MIT. Une partie du corpus est sous copyleft.

| Règle | Détail |
|---|---|
| Aucun extrait de code dans les notes | Ni copier-coller, ni pseudo-code calqué sur une source copyleft |
| Comportements, pas implémentations | « La date suivante part de la clôture de l'OT » oui, « la fonction X appelle Y » non |
| Schéma au niveau concept | Entités, relations, états. Jamais les noms de tables ou de colonnes |
| Captures en usage interne | `shots/` n'est pas versionné |
| Séparation | Notes dans `research/gmao-calendar/`. Le code part du PRD, pas des notes |
| Projets permissifs aussi | Réécrire par défaut. Seules des crates MIT/BSD/Apache vérifiées s'utilisent telles quelles |

### B3. Corpus

Modèle métier : Atlas CMMS, Odoo Maintenance, ERPNext, openMAINT (copyleft). UI : EventCalendar,
FullCalendar core, Frappe Gantt (MIT). Moteur : `rrule`, `icalendar` (MIT / Apache-2.0), RustiCal
(AGPL, étude seulement). Contraintes : quickstart Timefold (Apache-2.0).

### B4. Méthode par projet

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

### B6. Scénarios communs

| # | Scénario | Observation |
|---|---|---|
| S1 | Graissage tous les 3 mois sur une pompe | saisie, aperçu des dates |
| S2 | Vidange toutes les 500 h de marche | déclencheur compteur |
| S3 | Décaler une occurrence sans toucher la règle | exception ou modification de série |
| S4 | Clôturer un OT en retard de 10 jours | échéance fixe ou flottante |
| S5 | Charge d'une équipe sur 4 semaines | vue ressource, conflit |
| S6 | Arrêt de 3 jours avec 8 OT dépendants | Gantt, dépendances |

### B7. Grille comparative

`research/gmao-calendar/matrice.md` note chaque projet de 0 à 3 par critère : récurrence, compteur,
fixe ou flottant, matérialisation, vues, Gantt, glisser-déposer, conflits, mobile, interop,
performance.

### B8. Hypothèses de modèle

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

### B11. Questions ouvertes

1. Le compteur produit-il une date prévisionnelle au calendrier ? Avec le nœud forecast ?
2. L'horizon de matérialisation (90 jours) devient-il réglable par org ?
3. Les calendriers ouvrés (fériés, astreintes, horaires d'équipe) entrent-ils dès la v1 ?
4. Comment représenter un OT correctif pour voir la charge réelle ?
5. Le mode hors ligne entre-t-il en v1 ?
6. Le calendrier est-il une vue générique des plages (noyau) ou une vue du pack ?

### B12. État de l'étude

L'étude documentaire est faite, sans instance lancée. Aucun projet ne couvre à la fois modèle, vue
de charge et Gantt. Le compteur est partout manuel. FullCalendar premium est exclu par sa licence.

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

- **D1444, règles et flows** : une règle ou un flow ne lit pas encore une dérivée. Le calcul existe pour la fiche et la requête seulement.
- **D1444, colonnes** : la liste des objets ne propose pas encore une dérivée comme colonne. La fiche les montre toutes.
- **D1445, données réelles** : la coupe de `cited_codes` et `activity_codes` à la virgule n'est pas vérifiée sur les données des orgs. Aucun code du dépôt n'écrit ces deux propriétés.
- **D1445, coupe dans l'UI** : le formulaire de conversion met une valeur dans une liste d'une valeur. Couper un texte à un séparateur demande l'API ou un pack.
- **D1446, motif** : une propriété n'a pas encore de motif (expression régulière). Une contrainte n'en a donc pas non plus.
- **D1446, pack importé** : le serveur garde un pack importé avec ses contraintes déjà copiées. Si une contrainte d'un pack requis change, le pack importé garde l'ancienne copie jusqu'à sa prochaine importation.
- **D1220, champs restants** : tous les types des packs et leurs champs au sens trompeur ont une
  définition (292 en tout). Les autres champs n'en ont pas, car leur nom suffit. Les types système
  (`device`, `flow`…) n'en ont pas non plus.
- **D1220, mesure** : comparer les réponses d'un même modèle avec et sans définitions, sur les quatre
  cas du tableau.
- **D1220, rejeu** : le rejeu d'une compétence (D1138) ne connaît pas le flow d'origine. Il donne
  seulement les définitions des types que la donnée nomme.
- **D1437** : l'unité d'une série de mesures (`series`) change sans conversion. Les points sont dans O2, pas dans l'objet.
- **D1510** :
  - Le plan se refait juste avant l'écriture, pas dans sa transaction. La version et les valeurs sont relues dans la transaction. Un verrou posé ou un élément créé dans cet intervalle n'est pas vu.
  - Un type de lien n'a pas encore de plan. La règle D1437 le protège seule.
  - Le plan ne voit pas une propriété lue à travers un lien suivi.
  - Un type système sans propriété ajoutée par l'org n'a pas de verrou.
  - La page Packs ne montre pas les éléments qu'une montée de version casse. Elle montre les valeurs et les verrous.
  - Le serveur lit tous les documents de l'org à chaque plan. Au-delà de quelques milliers, il faut un index des types nommés.
- **D1438** : restent la condition qui compare la personne à l'objet (après D1442), la saisie des attributs d'un lien dans l'éditeur d'actions, et les modes `autonomous`, `validator` et `chain` pour une machine (D563). Un lien inconnu dans `writes` n'est vu qu'au moment de l'action, car un pack écrit ses types avant ses liens.
- **D1442** : Le rappel des objets en retard (`processes::remind_late`, en cours sur une autre branche) doit appliquer la politique à chaque destinataire, dans le compte comme dans le titre.
- **Ontologie complète** : lots ON3 à ON7 (§12.2) et choix de Shan (§12.6). Chaque nouveau terme
  visible entre au lexique (`design-system.md` §7) et dans sa garde avec son lot.
- **Actions D183** : éditeur d'actions dans l'éditeur de type, retour de résultat par
  le flow, plafond de débit par objet. Pas d'action système (archiver) en V1.
- **Étiquetage d'ingestion** `object=<kind>/<id>` sur les points de télémétrie (D181) : non fait. La
  liaison `measures` couvre le besoin.
- **Performance** : mesures sur 100 k objets (§8). Les scripts de `k6/` donnent la charge.
- **Assistant** : deep-link de la trace vers l'objet écrit. La trace nomme l'objet.
- **API** : `/api/v1/resources/*` n'est pas marqué déprécié (D191).
- **Graphe** : les parcours de la requête D185 (`query.rs`) n'ont pas reçu la lecture niveau par
  niveau. Le coût en écriture des index couvrants n'est pas mesuré.
- **Règles pour un flow de pack** (revue de tous les packs, 2026-12-14) :
  - `ontology_query` rend 500 objets au plus, triés par titre par défaut. Si le flow ne retire pas
    de la liste les objets déjà traités, la fin de l'alphabet n'est jamais lue. Donner alors un
    `order_by` qui met en premier les objets utiles (les plus récents, ceux qui ont un seuil).
  - Un flow ou un pipeline qui copie un outil source donne les dates de cet outil (D723). Une clé
    `@external:<système>` les garde.
  - Une date par défaut vient d'une propriété de l'objet, pas de l'heure du passage.
- **Packs (D368)** : pas de fusion d'une fonction ou d'un flow modifié par l'org avec la version du
  pack, c'est l'une ou l'autre. Le nœud JavaScript ne lit pas les réglages.
- **D369** : l'onglet Provenance montre les identités externes d'un objet. Un membre qui a
  `ontology:delete` peut en retirer une, après confirmation. Écrire une identité à la main reste
  réservé à l'API (choix de Shan, 2026-12-03). Dans l'onglet Liens, une ligne se déplie et charge
  les identités de son lien. La boîte d'envoi des changements sortants (D1061) a ses routes, ses
  nœuds de flow et son onglet. La référence d'un objet vers
  un objet d'une autre org par clé naturelle (`legal-research.md` §3.4) est un autre concept, le
  « Renvoi » (« Cross-reference », choix de Shan, 2026-12-03). Il n'est pas encore codé.
- **D1056** : depuis `crm` 4.4.0, `lead.phone` a `normalize: phone`, sans migration (choix de Shan,
  2026-12-03). Un lead dont le numéro stocké est national est refusé à sa prochaine modification,
  jusqu'à ce que son numéro passe au format international.
- **D1069** : table de valeurs par champ, écriture retour d'un lien, relance d'une ligne `failed`,
  miroir en lecture par `POST` (voir D1069).
- **Calendrier GMAO** : compteur (S2 en heures de marche), équipes et vue de charge, Gantt d'arrêt,
  flux `.ics`, proposer `start_maintenance` à l'ouverture d'une occurrence, jours en UTC.
- **Étude GMAO** : jouer les 6 scénarios sur Atlas, Odoo et EventCalendar. Relire `modele-cible.md`.
  Vérifier qu'aucun extrait de code tiers n'est dans `research/`.
- **Annexe C** : lots C-QR2 à C-UI (§C3). C-QR1 est codé.
- **Questions de Shan** : §9 et B11.
- **D1066** : `source_ref`, marque IA, revue, ligne de provenance du tiroir, approbation par type,
  blocage, journal des versions hors ontologie, marque IA des objets et des liens, et versions de
  `ml_models` sont codés. Reste : étiquettes système `ia:` et `revue:`. Une proposition acceptée ne
  garde pas encore la marque IA de son auteur.
- **Types listables sans versions** : la garde `every_listable_kind_is_versioned_or_exempted`
  (`services/provenance.rs`) exempte chaque type sans versions avec sa raison. Trois types
  attendent des versions : `rule`, `notify_template`, et `firmware_project` (ses révisions n'ont pas
  de provenance). Le type `app` attend la reprise de l'app builder.
- **Question de Shan (D1066)** : les clés d'étiquettes système doivent être en anglais (règle des
  identifiants). Faut-il `ai:` et `review:` à la place de `ia:` et `revue:` ? Quelles valeurs
  (`review:pending`, `review:approved`) ? L'étiquette système attend cette réponse.
- **D1159** : l'UI ne sait pas libérer une clé locale déjà utilisée (liens fermés compris). Cette
  clé bloque le pack qui la livre. Choix à faire par Shan : une reprise explicite par le pack (option
  `adopt` à l'installation), ou une suppression qui garde l'historique ailleurs.
