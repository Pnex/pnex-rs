# Visualisation : carte, tableaux de bord, contrôles, agrégats, parcours de visite

## 1. Résumé

Ce document décrit les surfaces de visualisation de PNeX dans leur état actuel. La carte montre les sites (POI) de l'org, leurs devices et leurs positions GPS. Les tableaux de bord composent des widgets au format PC ou mobile. Les contrôles d'org portent les commandes posées sur une surface. Les calculs sur des objets donnent des nombres et des répartitions à ces widgets. Un graphique décrit en YAML sa requête et son rendu ECharts ou Perspective. Le Studio crée des parcours de visite en panoramas 360.

Règle de frontière (D123, D128) : **une surface lit, un flow agit.** Une surface n'envoie jamais de commande à un device. Seul un flow déployé par un humain agit sur un device. L'assistant n'agit jamais physiquement : il n'écrit aucune valeur de contrôle (D143).

Documents liés, non répétés ici :

- `design-system.md` : lexique (§7), mode sombre (§3), coquille d'éditeur ;
- `geo-layers.md` : couches géographiques et fournisseurs géo (fond de carte, geocoding) ;
- `vision.md` §3.7 : calques d'annotations, qui sont aussi des surfaces ;
- `app-builder.md` : écrans d'application, construits sur le moteur des tableaux de bord.

## 2. Concepts

- **Site** (POI, table `map_pins`) : un lieu de la carte, avec un emoji, un libellé et une localisation libre. À l'écran : « Site / repère ».
- **Placement** (`device_placements`) : le rattachement d'un device à un site. Un device a au plus un placement.
- **Position GPS** (`device_positions`) : la dernière position connue d'un device.
- **Tableau de bord** (`dashboards`) : document versionné de widgets, au format `desktop` ou `mobile`.
- **Widget** : un élément d'un tableau de bord. Il lit une ou plusieurs sources et peut piloter un contrôle.
- **Source** (`SourceRef`) : liaison de lecture d'un widget. Elle vise une série de télémétrie, une clé de mémoire d'org, une propriété d'objet ou un calcul sur des objets.
- **Surface** : tout ce que l'utilisateur regarde et manipule : tableau de bord, calque d'annotations, écran d'application.
- **Contrôle** (contrôle d'org, `controls`) : une valeur commandée par un humain, partagée par toutes les surfaces. Il n'est jamais lié à un pin.
- **Carte maison** (`home_card`) : un widget composé de plusieurs contrôles et sources nommés par rôle.
- **Modèle de widget** (`viz_widget_library`) : un widget enregistré dans la bibliothèque de l'org, copié quand on le pose.
- **Calcul sur des objets** : un compte, une somme ou une répartition sur les objets d'une requête d'ontologie (D579).
- **Graphique** (`charts`) : document YAML versionné. Il porte une partie `data` (quelles lignes lire) et un moteur de rendu (comment les dessiner).
- **Moteur de rendu** : Apache ECharts (`echarts`) ou Perspective (`perspective`), chargé par la glue JS du front.
- **Parcours** (`tours`) : une visite faite d'étages, de scènes panoramiques et de liens entre scènes.
- **Scène** : un panorama 360 posé sur le plan d'un étage du parcours.

```mermaid
classDiagram
  direction LR
  class Site
  class Device
  class TableauDeBord
  class Widget
  class Source
  class Controle
  class Flow
  class Parcours
  class MediaAsset
  Site --> Device : placement
  Site --> TableauDeBord : placed_on
  Site --> Parcours : placed_on
  TableauDeBord --> Widget : contient
  Widget --> Source : lit
  Widget --> Controle : écrit
  Controle --> Flow : control-source
  Flow --> Device : device-write
  Source --> Device : télémétrie
  Parcours --> MediaAsset : panoramas, plans
```

## 3. Fonctionnement

### 3.1 Carte et sites (D27, D35–D39, D42, D43)

```mermaid
sequenceDiagram
  participant U as Utilisateur
  participant M as map.js (pnexMap)
  participant P as pages/map
  participant API as /api/v1/pois/cluster
  U->>M: déplace ou zoome
  M->>P: __pnexMapView (moveend, 300 ms)
  P->>API: bbox + zoom + filtres
  API-->>P: points ou groupes
  P->>M: setItems
  U->>M: clic sur un groupe
  M->>P: __pnexMapLastClick
  P->>M: flyTo (zoom + 2)
```

Le site est l'objet primaire de la carte (D35). Il n'y a ni bâtiment ni étage en base. La carte utilise maplibre-gl 6.x dans un bundle esbuild (`js/map.js`). Le fond de carte vient du fournisseur géo par défaut de l'org (`geo-layers.md`). Chaque élément est un marqueur HTML, pour garder l'emoji en couleur.

Le serveur groupe les sites (D37). Avec 200 sites ou moins dans la vue, il rend chaque point. Au-delà, il rend des groupes numérotés, 500 au plus. La page `/map` a une barre latérale de recherche et de filtres, un bouton d'ajout et un tiroir de détail. La page `/sites` montre le même arbre sans carte.

Un site porte plusieurs devices (D43). Attacher un device déjà placé répond 409 avec son site actuel. L'utilisateur confirme, puis l'UI déplace le placement. Détacher supprime le placement. Les médias, les tableaux de bord et les parcours s'attachent par une arête `placed_on` de la couche d'organisation (D42, `resource_edges`).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  T[télémétrie latitude, longitude] --> TAP[GpsTapSink]
  TAP --> DP[(device_positions : dernière position)]
  TAP --> LOG[O2 stream positions]
  DP --> MAP[couche GPS de la carte, 15 s]
  LOG --> CASE[trajectoires des dossiers]
```

La position GPS suit une convention de télémétrie (D38) : `latitude` et `longitude` en degrés WGS84, plus des `gps_*` facultatifs. Le tap ne bloque jamais la télémétrie. Une file pleine perd la position.

### 3.2 Tableaux de bord (D24, D31, D34, D40, D41, D123, D124)

```mermaid
stateDiagram-v2
  [*] --> Live
  Live --> Edition : mode=edit et dashboards:write
  Edition --> Live : quitter
  Edition --> Sauvegarde : enregistrer
  Sauvegarde --> Edition : 409 version périmée
  Sauvegarde --> Live : nouvelle version
```

Un tableau de bord est un document versionné en ajout seul (D24). Enregistrer envoie `expected_version_number`. Une version périmée donne 409. La nouvelle version est tout de suite visible. Restaurer une version déplace le pointeur `current_version_number` vers elle.

En mode live, la page lit les valeurs toutes les 15 s par `POST /api/v1/telemetry/series/query` (D31). Le serveur ne stocke jamais les séries. Un élément indisponible rend `available:false` et seul son widget passe en gris. En mode édition, la lecture s'arrête et l'aperçu reste figé (D34). Un membre sans `dashboards:write` reste en live.

Le format est fixé à la création (D123, D132). Le format `desktop` est un canevas libre en pixels, avec des traits visuels entre widgets (D40). Le format `mobile` empile des cartes en sections, sur 2 colonnes (D124). Il ignore `x/y/w/h` et refuse les traits (`mobile_wires_forbidden`). Changer le format au save donne `format_immutable`.

La bibliothèque de widgets est propre à l'org et n'a pas de versions (D41). Poser un modèle copie le widget. Modifier ou supprimer le modèle ne change aucun tableau de bord.

Un tableau de bord peut aussi être un écran d'application (`app_id`, D507) ou la vue d'un type d'objet (`object_type`, D187).

### 3.3 Contrôles et frontière physique (D125–D133)

```mermaid
sequenceDiagram
  participant S as Surface
  participant API as POST /controls/{id}/value
  participant V as Valkey
  participant I as Iggy
  participant N as control-source
  participant W as device-write
  participant D as Device
  S->>API: valeur
  API->>API: accepts + débit 250 ms
  API->>V: SET pnex:ctl:v1:{org}:{id}
  API->>I: message sur pnex:ctl:v1:{org}
  I-->>N: message
  N->>W: payload = valeur
  W->>D: commande (flow déployé)
```

Écrire un contrôle stocke et publie une valeur (D126). Le serveur ne touche jamais un device. La valeur n'a pas de TTL : la dernière commande persiste. Chaque écriture va au stream O2 `ev_controls` : qui, quand, quelle valeur, depuis quelle surface (`via`). Deux écritures sur un contrôle à moins de 250 ms donnent 429 `control-rate-limited`. Un curseur écrit au relâchement.

Un contrôle affiche le niveau réel de sa sortie. Un device rapporte le niveau de chaque sortie après chaque écriture et après chaque `ProvisionAck` (niveau sûr après une reconnexion). Si un flow déployé câble directement le contrôle sur la broche d'un `device_write` sans valeur déclarée, le serveur remplace la valeur stockée par ce niveau (`via` = `device:{slug}`). Le serveur ne publie pas ce changement : aucun flow ne s'exécute et rien ne retourne au device (D123).

Le nœud `pnex-control-source` (D127, D133) s'abonne au canal de l'org. Il a un port de sortie par contrôle et aucune entrée. Avec `emit_on_start`, il relit les valeurs courantes au démarrage. Un nœud sans contrôle s'enregistre en brouillon, mais son deploy est refusé (`control_source_empty`). Le deploy refuse aussi un contrôle inconnu (`control-unknown`).

Huit types de contrôle existent : `switch`, `slider`, `button`, `number`, `select`, `stepper`, `command`, `color` (D125, D137). `ControlSpec::accepts` est la seule validation, partagée entre le navigateur et le serveur. La valeur reste un nombre. Une option de `select` ou `command` ajoute sa clé dans `msg.control.option`.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  SAVE[save de la surface] --> Q{item sans contrôle ?}
  Q -- oui --> NEW[crée un contrôle, origin = surface:item]
  Q -- non --> KEEP[garde le lien]
  RM[item retiré ou surface supprimée] --> R{encore référencé ?}
  R -- non --> DEL[supprime le contrôle]
  R -- oui --> FREE[contrôle indépendant, origin vidée]
```

La surface déclare et le serveur enregistre (D131). Dans la transaction du save, chaque widget de contrôle reçoit son contrôle. Sa clé est stable (`dash-<8 hex>.w-0001`, `annot-<8 hex>.<item>`). Lier un contrôle existant reste possible, pour partager un état entre surfaces. Un flow déployé qui écoute un contrôle empêche sa suppression (409 `control-in-use`). Un contrôle qu'aucun flow déployé n'écoute porte le badge « sans effet ».

Une carte de contrôle peut lire une source d'état (`source[0]`, rôle `state`). Elle montre alors l'état réel sous la valeur commandée (D129).

**Frontière physique.** Aucune surface ne référence l'API de commande device, d'OTA ou de flash. Aucun service de surface ne référence le bus device. Deux gardes bloquantes le vérifient :

- `crates/pnex-frontend/src/surface_guard.rs` (surfaces, éditeurs, cartes maison) ;
- `crates/pnex-backend/tests/surface_device_guard.rs` (services de surface).

L'action manuelle d'un pin depuis la page Pins (D17) reste un outil de prototypage, hors surfaces. L'assistant peut lire et modifier un tableau de bord par `services::dashboards`. Il ne peut pas retirer, relier ou renommer un widget dont le contrôle alimente un flow déployé (`ai-flow-running`, D144).

### 3.4 Tableaux de bord maison (D134–D141)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  CARD[carte thermostat] --> C1[contrôle setpoint]
  CARD --> C2[contrôle mode]
  CARD --> S1[source current]
  C1 --> F1[flow : control-source → device-write]
  C2 --> F2[flow : control-source → device-write]
  BTN[Créer le flow] -.brouillon, jamais déployé.-> F1
```

Une carte maison est un widget `home_card` (D138). Elle déclare des rôles de contrôle et de source. Le save crée un contrôle par rôle actif (clé `…w-0001.setpoint`, libellé « Titre · rôle »). Un rôle optionnel est actif quand son domaine est déclaré. Le catalogue a 18 cartes (`pnex_core::home`) : éclairage, climat, ouvrants, sécurité, énergie, environnement, scènes, appareils, horloge, météo.

Les règles d'état sont communes (D135). Une règle `states` associe une valeur à une couleur, une icône et un libellé. Une valeur plus vieille que `stale_after_s` grise la carte. La palette range les widgets par groupe (D134). Les icônes maison sont des dessins originaux de PNeX (D136).

Le format mobile a des pages, 12 au plus (D139). Une section peut être une pièce : elle affiche une moyenne de température, le nombre de lumières allumées, la puissance totale et un bouton « Tout éteindre ». Ce bouton demande une confirmation, puis écrit la valeur « off » de chaque contrôle `power` de la pièce. Une section « pastilles » montre des résumés courts. Un bouton détail ouvre la carte et la courbe 24 h de ses sources. La grille a 2, 4 ou 6 colonnes selon la largeur. `visible_when` masque une carte selon une règle d'état.

Les accélérateurs (D141) proposent des modèles de tableaux de bord : Maison, Énergie, Sécurité, Jardin et piscine. Une source d'un modèle peut rester non configurée (`SourceRef::is_unset`) : la carte affiche « À configurer ». « Depuis un device » propose une carte selon le pin ou la métrique. « Créer le flow » crée un brouillon `control-source` → `device-write`. Il ne le déploie jamais.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  WX[nœud pnex-weather] -- weather.current --> MEM[memory-write]
  WX -- weather.daily --> MEM
  WX -- weather.hourly --> MET[pnex-metric : séries O2]
  MEM --> CARD[carte Météo]
  MEM --> FL[autres flows]
```

La météo est une donnée d'org (D140). Le nœud `pnex-weather` est une source temporisée, à 10 min au moins. Le serveur construit l'URL du fournisseur à partir d'une liste blanche (R8). MET Norway est le fournisseur par défaut. Open-Meteo est proposé avec sa mention de licence. `pnex-metric` écrit une série par champ numérique d'un objet.

### 3.5 Calculs sur des objets (D579–D588)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  OS[ensemble d'objets ou requête D185] --> AG[route d'agrégat]
  AG --> SRC[source objects de SourceRef]
  SRC --> W[stat, gauge, indicator, symbol, chart]
  AG --> FL[nœud ontology_aggregate]
  AG --> AI[assistant, MCP, SDK]
  T[(table calculée par un pipeline)] -.lot AG5.-> SRC
```

Le calcul vit dans la couche d'ontologie. L'affichage reste dans les widgets existants. `POST /api/v1/ontology/aggregate/query` prend la requête D185 plus `group_by`, `metrics` et `limit` (D579). Le SQL réutilise le plan de `query::run` : mêmes filtres et mêmes masques.

Les métriques forment une liste fermée (D580) : `count`, `count_distinct`, `sum`, `avg`, `min`, `max`, plus un `where` et un ratio. Un ratio sur un dénominateur nul rend une valeur absente. Une somme de monnaie garde une valeur par devise. Un widget à valeur unique affiche « plusieurs devises ».

La répartition se fait par propriété, par période UTC ou par lien, 2 sauts au plus (D581). Un objet sans valeur forme le groupe `key = null`. Un objet lié à deux cibles compte dans les deux groupes. La somme des groupes peut donc dépasser le total.

**Danger :** un calcul peut révéler une valeur masquée. La route refuse donc toute propriété ou tout lien que l'appelant ne peut pas lire (403 `access-denied`, D582). De très petits groupes peuvent encore identifier une personne.

Un widget lit le calcul par `SourceRef.objects` (D583). Dans un écran d'application, `object_set` nomme un ensemble de l'application. Dans un tableau de bord, `query` porte une requête. Dans la vue d'un type, `$object` vaut l'objet affiché. Le save valide le type, les propriétés et les liens. `object_count` a disparu : `stat` avec `count` le remplace (D584).

Chaque requête tourne dans une transaction en lecture seule, avec un délai de 5 s (D586). Un dépassement rend 503 `ontology-aggregate-timeout`. Le widget a son propre minuteur, 60 s par défaut, 10 s au plus court. Il n'y a pas de cache. Le MCP, l'assistant (`aggregate_objects`) et le nœud de flow `ontology_aggregate` utilisent le même service (D587).

### 3.6 Studio : parcours de visite (S1–S15)

```mermaid
stateDiagram-v2
  [*] --> Brouillon : créer (v1)
  Brouillon --> Brouillon : save (nouvelle version)
  Brouillon --> Publie : publish
  Publie --> Publie : save ou republish
  Publie --> Partage : POST share
  Partage --> Publie : DELETE share
  Partage --> Partage : régénérer le jeton
  Publie --> Brouillon : unpublish
  Partage --> Brouillon : unpublish
```

Un parcours est un document versionné en ajout seul (S3). La version courante est la dernière. Il n'y a pas de route de restauration : l'éditeur charge une ancienne version, puis l'enregistre. Publier pose un pointeur `published_version_id` sur une version (S4). Le partage public demande une version publiée (409 `not_published`). Le jeton a 122 bits (S5). Seul un membre avec `tours:write` voit le jeton (S14).

Le document `TourDoc` porte les étages, les scènes et les liens (S6). Le seul mode est `panorama` (S2). Un plan d'étage est un média `floorplan` (S9). Une scène référence un média `panorama`, jamais une copie (S7). La validation a deux niveaux (S8) : `validate_tour_doc` vérifie la structure, `validate_doc_assets` vérifie chaque média dans l'org.

L'éditeur (`components/tour_editor/`) lie chaque nouvelle scène à la plus proche du même étage (S15). Le lien est une paire aller-retour. L'angle vient du plan. Le pitch vaut ±30° entre deux niveaux. Le viewer montre des flèches bleues (marche) ou violettes (escalier).

```mermaid
sequenceDiagram
  participant B as Navigateur
  participant P as /api/v1/public/tours
  B->>P: GET /{token}
  P-->>B: doc publié + versions des médias (no-store)
  B->>P: GET /{token}/assets/{id}?v=n
  P-->>B: octets (immutable, 1 an)
```

La route publique n'a pas d'authentification (S10). Elle sert un média seulement s'il figure dans le document publié et dans l'org du parcours. Un jeton inconnu donne un 404 uniforme. Le document n'est jamais en cache, les octets versionnés le sont (S11). Le viewer étend `viewers.js` et monte une seule scène pannellum à la fois (S12, S13).

### 3.7 Graphiques as code (D1179–D1188, lot C1 livré)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  PK[pack : charts/clé.yaml] --> G[graphique YAML]
  ED[éditeur de l'org] --> G
  G --> D[data]
  G --> R[echarts ou perspective]
  D --> Q[requête D948]
  D --> S[SourceRef]
  Q --> T[(Tables, objets, connecteur)]
  S --> L[télémétrie, mémoire, calcul]
  W[widget chart] --> G
  W --> M[moteur de rendu]
```

Un graphique est un document YAML versionné (D1179). Il a la forme d'un manifeste déclaratif (`api.md` §7) : `apiVersion: pnex.io/v1`, `kind: Chart`, `metadata.name` et `spec`. `metadata.name` est la clé du graphique. `spec` porte le nom affiché, `data` et le moteur de rendu. Le serveur refuse `status` et `metadata.labels` : les étiquettes restent celles de D218. Il dit quelles lignes lire et comment les dessiner. Le YAML est la seule source. L'éditeur de l'UI et la vue texte modifient le même document. L'éditeur réécrit seulement la valeur du champ touché, avec la fonction d'édition YAML de D1088. Les commentaires restent. Une org écrit ses graphiques. Un pack les livre dans `packs/<pack>/charts/<clé>.yaml`. Un graphique de pack s'ouvre en lecture seule. Les versions sont en ajout seul, et une version périmée donne 409 (D24). `metadata.name` ne change pas après la création, car un tableau de bord nomme le graphique par lui.

La partie `data` dit quelles lignes lire (D1182). Elle porte une seule forme :

- `query` contient une requête à la forme de D948 : `params`, puis `sql`, ou `connector` avec `kind` et `request`. Le SQL cite une Table de l'org par son nom, ou les objets d'un type par `objects.<type>`. Les mêmes règles et le même worker s'appliquent, comme pour un bloc vivant (D831). Ce n'est pas un second objet « requête » (D1160).
- `query` peut aussi nommer une requête existante : `<pack>/<clé>`, ou l'id d'une requête de l'org. Une requête de l'org n'a pas de clé, et son id survit à un changement de nom.
- `source` contient une `SourceRef` (D129, D583) : série de télémétrie, clé de mémoire ou calcul sur des objets. Cette forme sert au live.

`data.params` donne la valeur de chaque paramètre de la requête. Le worker exécute la requête sous les droits du lecteur (D825). D585 reste vrai : le widget ne calcule rien sur une Table, il lit le résultat d'une requête. Une réponse de moins de 5 min sert encore (D831). `data.refresh_s` fixe le délai de relecture, 60 s au plus court pour une requête. Une `SourceRef` garde son minuteur (D31, D586) : 15 s pour une série ou une clé de mémoire, 60 s pour un calcul sur des objets.

Une `SourceRef` donne aussi des lignes, avec des colonnes fixes :

| Source | Colonnes |
|---|---|
| série, clé de mémoire | `time` (millisecondes depuis 1970) et `value` |
| série avec `data.aggregate` (D182) | `label`, `span` (heures locales), `basis` (`actual`, `planned`, `slice`) et `value` |
| calcul sur des objets | deux colonnes par groupe : le libellé au nom de sa propriété (`group` pour un groupe par lien), et la clé stable dans `<nom>_key`. Puis une colonne par métrique, au nom de sa `key` |
| historique d'une propriété (`transitions`) | les deux colonnes du groupe, puis `reached`, `rate` et `days` |

Un calcul n'additionne jamais deux devises (D580). Un groupe donne donc une ligne par devise, avec la colonne `currency`. Si la réponse contient plusieurs devises, le libellé du groupe porte aussi la devise. Une métrique sans devise est seulement sur la première ligne du groupe, pour ne pas compter deux fois.

`yAxis.rowHeight` est le seul champ que PNeX ajoute à un axe ECharts. Il donne la hauteur d'une ligne en pixels. Les barres horizontales restent alors groupées en haut du cadre, jusqu'à le remplir.

Le widget `chart` est le seul widget qui trace une courbe ou des barres. Les types `line` et `range_bars` ont disparu. Choix de Shan du 2026-12-18 : les tableaux de bord enregistrés ne sont pas convertis. Un ancien widget `range_bars` affiche un message, et le save refuse les deux types. Les lectures des annotations (`READING_DISPLAYS`) gardent leur mini-courbe `line`.

L'assistant liste, lit, crée et modifie un graphique (`list_charts`, `get_chart`, `create_chart`, `update_chart`). Il passe par le même service que la page et écrit sur la version qu'il a lue. Sa version porte la marque de l'IA, et la version humaine suivante forme la paire (D1135). Il n'écrit jamais de requête sur un connecteur (D1167) et ne supprime rien. Un client MCP suit la même règle (`charts_create`, `charts_update`), même si la personne a le droit `named-requests:write`.

La page `/charts` liste les graphiques de l'org et de ses packs. Son éditeur montre le graphique ou son YAML. Deux boutons, « Graphique » et « YAML », choisissent la vue. Le graphique dessine le texte en cours d'écriture. Il lit les lignes d'une requête modifiée seulement après le save, car le serveur exécute la requête enregistrée. Un nouveau graphique part d'une requête, d'une série d'un appareil ou d'un type d'objet.

Le document porte un seul moteur de rendu (D1180). `echarts` contient une option Apache ECharts telle quelle. `perspective` contient la configuration d'une vue Perspective : `plugin`, `group_by`, `split_by`, `columns`, `aggregates`, `filter`, `sort`. Le front passe l'option au moteur par la glue JS, comme la carte (D27). Le serveur ne traduit rien. Les graphiques SVG maison de D30 restent pour les instruments : jauge, tuile de valeur, sparkline, indicateur.

Le YAML ne porte jamais de lignes (D1181). Le `dataset` d'ECharts reste vide. À chaque lecture, PNeX le remplit avec les lignes de `data`, et `encode` relie les colonnes aux axes. Pour Perspective, PNeX charge les lignes dans la table du viewer. Le serveur refuse `dataset.source` et `series[].data` (`chart-inline-data`). Une donnée statique va dans une Table.

**Danger :** une option ECharts peut charger une image externe ou rendre du HTML. Le serveur refuse donc toute chaîne `image://`, `http://` ou `https://` dans une option (`chart-external-url`, R8). Le front pose `renderMode: richText` sur les infobulles, donc un libellé ne s'affiche jamais en HTML (R11, D1183). Le YAML ne peut pas porter de fonction JS. Le serveur refuse aussi `toolbox.feature.dataView`, car ECharts écrit son titre en HTML.

**Danger :** une requête écrite dans le graphique peut viser un connecteur. Le save exige alors `named-requests:write` en plus de `viz:write`. Sans cette règle, un membre écrit un appel avec les droits du connecteur (D1167).

Un widget `chart` vise un graphique par `<clé>` ou `<pack>/<clé>`, et suit sa version courante (D1184). Il ne porte que sa position et sa taille. Un même graphique sert donc dans plusieurs tableaux de bord.

Cinq types ECharts ne lisent pas le `dataset` : `sankey`, `graph`, `tree`, `treemap` et `sunburst` (D1185). Leur série porte `rows`, qui nomme des colonnes :

- `sankey` et `graph` : `source`, `target` et `value`. PNeX crée un nœud par nom distinct, puis un lien par ligne.
- `tree`, `treemap` et `sunburst` : `path`, une liste de colonnes de la plus large à la plus fine, et `value`.

PNeX retire `rows` et écrit `series[].data` avant de passer l'option au moteur. Le serveur refuse `rows` sur un autre type (`chart-rows-type`).

```mermaid
sequenceDiagram
  participant P as Personne
  participant T as Tableau de bord
  participant A as Graphique A
  participant B as Graphique B
  P->>T: choisit region = Nord
  T->>A: params relus avec $region
  T->>B: params relus avec $region
  P->>A: clique sur la barre « Sud »
  A->>T: region = Sud (emits)
  T->>B: params relus
  P->>T: efface le filtre
```

Un tableau de bord déclare des filtres (D1186). Un filtre a un nom, un type de D948 et une valeur par défaut. Un paramètre de graphique se lie à un filtre par `$<nom>`. Un graphique peut aussi émettre : `emits` relie une colonne à un filtre. Un clic sur une marque donne au filtre la valeur de cette colonne. Les autres graphiques liés relisent alors leurs lignes. Le graphique qui émet ne se filtre pas lui-même. Une pastille montre chaque filtre actif, avec un bouton pour l'effacer. Au save, le serveur refuse un `$<nom>` sans filtre du même nom (`chart-filter-missing`). Si une nouvelle version d'un graphique cite un filtre absent, le widget passe en gris avec cette raison.

Chaque graphique affiché porte un bouton « Télécharger en SVG » (D1187). Le navigateur de la personne redessine le graphique hors de la page, à la taille affichée, avec les lignes déjà lues. Il écrit le fichier par `XMLSerializer`, car `renderToSVGString` n'échappe ni une couleur ni une police du document. Le serveur ne fait rien. Le PDF d'une page (D209, D832) demande un rendu par le navigateur du serveur : il attend le bloc de page qui affiche un graphique.

## 4. Exigences

1. Une surface ne doit jamais appeler l'API de commande device, d'OTA ou de flash.
2. Un service de surface ne doit jamais référencer le bus device.
3. Écrire un contrôle ne doit faire que stocker, publier et journaliser une valeur.
4. Seul un flow déployé par un humain doit agir sur un device.
5. L'assistant ne doit écrire aucune valeur de contrôle.
6. L'assistant ne doit pas modifier un widget couplé à un flow déployé, sauf sa position et sa taille.
7. « Créer le flow » ne doit jamais déployer le flow créé.
8. Un membre sans `controls:operate` doit voir les contrôles désactivés, et l'API doit répondre 403.
9. Un enregistrement avec une version périmée doit répondre 409.
10. Le format d'un tableau de bord ne doit pas changer après sa création.
11. Une cible ou un média absent doit désactiver l'élément au rendu, jamais provoquer de panic.
12. Un widget ne doit jamais lancer de calcul sur une Table.
13. Un calcul sur des objets ne doit jamais grouper, filtrer ni compter sur une donnée que l'appelant ne peut pas lire.
14. Un calcul ne doit jamais additionner deux devises.
15. Le partage public d'un parcours ne doit servir que les médias du document publié.
16. Les règles d'état et les libellés doivent s'afficher en texte, jamais en HTML (R11).
17. Un graphique doit porter un seul moteur de rendu et une seule forme de `data`.
18. Le serveur doit refuser un graphique qui porte des lignes (`chart-inline-data`).
19. Le serveur doit refuser une URL ou une image dans une option (`chart-external-url`).
20. Un graphique doit lire ses lignes sous les droits du lecteur.
21. Le save d'un tableau de bord doit refuser un `$<nom>` sans filtre déclaré (`chart-filter-missing`).
22. La page de rendu d'un export ne doit porter aucune session.
23. Le save d'un graphique qui écrit sa requête sur un connecteur doit exiger `named-requests:write`.

## 5. Décisions

Carte et documents :

- **D22, D23** : réutilisation de `sites` et table `viz_links`. Abrogées par D35, puis par D42.
- **D24** : documents composites versionnés en ajout seul, 409 sur version périmée. Les lignes simples n'ont pas de versions.
- **D25** : plan d'étage = média `floorplan`. Suspendue pour la carte, reprise par le Studio (S9).
- **D26** : liens dans un registre unique, cible morte tolérée au rendu. Remplacée par D42 (`resource_edges`).
- **D27** : carte maplibre-gl en bundle IIFE `window.pnexMap`. Aujourd'hui maplibre-gl 6.x, fond de carte du fournisseur géo de l'org.
- **D28** : maquette 3D three.js. Non livrée (§7).
- **D29** : éditeur de diagrammes en SVG Dioxus. Non livré.
- **D30** : graphiques en SVG maison (`components/charts/`).
- **D31** : valeurs live par lecture REST groupée toutes les 15 s, séries jamais stockées.
- **D32** : navigation par GlobalSignals (`state/viz.rs`) et routes à paramètres de requête.
- **D33** : migration unique du domaine. Sans objet depuis la migration de base D120.
- **D34** : modes live et édition, lecture suspendue en édition.
- **D35** : le site (POI) est l'objet primaire, sans bâtiment ni étage.
- **D36** : un device = un seul site. Remplacée par D43.
- **D37** : groupement des sites par le serveur.
- **D38** : convention GPS et dernière position par device.
- **D39** : attachements de médias et de tableaux de bord à un site. Portés par D42.
- **D40** : canevas libre en pixels et traits visuels.
- **D41** : bibliothèque de widgets par org, copiée à la pose.
- **D42, D43** : couche d'organisation et placements multi-devices, dans `docs/journal/inventory.md`.

Surfaces et contrôles :

- **D123** : format choisi à la création, définitif.
- **D124** : format mobile en sections de cartes.
- **D125** : contrôles d'org, jamais liés à un pin.
- **D126** : écrire un contrôle = stocker et publier, jamais commander un device.
- **D127** : nœud `pnex-control-source`.
- **D128** : une surface est une entrée de flow, jamais un chemin d'actionnement.
- **D129** : liaisons de lecture communes à toutes les surfaces.
- **D131** : la surface déclare, le serveur crée le contrôle au save.
- **D132** : modale de création avec le choix du format.
- **D133** : `control-source` comme catalogue des sources, sans entrée.

Maison :

- **D134** : palette des widgets par groupe.
- **D135** : règles d'état et péremption communes.
- **D136** : icônes maison originales.
- **D137** : contrôles `select`, `stepper`, `command`, `color`.
- **D138** : cartes composées par rôles.
- **D139** : mobile avec pages, pièces, pastilles, détail et visibilité.
- **D140** : nœud `pnex-weather` et carte Météo.
- **D141** : accélérateurs : modèles, « Depuis un device », « Créer le flow ».

Calculs sur des objets :

- **D579** : l'agrégat est une opération de la requête d'ontologie.
- **D580** : métriques en liste fermée, ratio, jamais de mélange de devises.
- **D581** : répartition par propriété, date ou lien.
- **D582** : refus de tout calcul sur ce que l'appelant ne peut pas lire.
- **D583** : `SourceRef.objects` (ensemble nommé ou requête).
- **D584** : les widgets existants lisent la source, `object_count` retiré.
- **D585** : un contrat, deux sources. Un widget ne lance jamais de calcul sur une Table.
- **D586** : délai de 5 s, minuteur propre, pas de cache.
- **D587** : MCP, assistant, flows et SDK par la même route.
- **D588** : le pack `crm` ne livre que des données d'écran.

Graphiques (D1179–D1184 : choix délégué par Shan, D1185–D1188 : choix de Shan, 2026-12-11) :

- **D1179** : un graphique est un document YAML versionné, écrit par l'org ou livré par un pack.
- **D1180** : un seul moteur de rendu, ECharts ou Perspective, avec son option telle quelle.
- **D1181** : le YAML ne porte jamais de lignes. PNeX remplit le `dataset` à chaque lecture.
- **D1182** : `data` porte une requête à la forme de D948 ou une `SourceRef`. Le lot AG5 passe par la requête.
- **D1183** : ni URL, ni image, ni HTML dans une option.
- **D1184** : le widget `chart` vise un graphique par sa clé et suit sa version courante.
- **D1185** : sankey, graph, tree, treemap et sunburst lisent leurs lignes par `rows`, des colonnes nommées.
- **D1186** : filtres déclarés par le tableau de bord, liés par `$<nom>`, avec filtre croisé par `emits`.
- **D1187** : export SVG par un bouton du graphique, dans le navigateur de la personne (choix de Shan, 2026-12-18). Le rendu par le navigateur du serveur (D325), avec un tableau de lignes en repli, attend le PDF d'une page.
- **D1188** : le tableau de bord passe en YAML après les lots C1 à C6 des graphiques.

Studio :

- **S1** : domaine autonome, étages dans le document.
- **S2** : mode panorama seul.
- **S3** : versions en ajout seul, la dernière est courante.
- **S4** : publication par pointeur.
- **S5** : partage public par jeton.
- **S6** : étages, scènes et liens dans `tour_versions.doc`.
- **S7** : médias référencés, jamais copiés.
- **S8** : validation structurelle puis en base.
- **S9** : plan d'étage = média `floorplan`.
- **S10** : route publique sans authentification.
- **S11** : document sans cache, octets immuables.
- **S12** : viewer dans `viewers.js`.
- **S13** : une scène montée à la fois.
- **S14** : jeton visible des seuls membres qui écrivent.
- **S15** : liens automatiques et flèches orientées.

## 6. Interfaces

### 6.1 Routes

| Domaine | Routes | Permission |
|---|---|---|
| Sites | `GET\|POST /api/v1/pois`, `GET\|PATCH\|DELETE /api/v1/pois/{id}`, `GET /api/v1/pois/cluster` | `pois:*` |
| Placements | `POST /api/v1/pois/{id}/devices`, `PATCH\|DELETE /api/v1/pois/placements/{id}` | `pois:*` |
| Positions | `GET /api/v1/device-positions` | `device-positions:read` |
| Tableaux de bord | `GET\|POST /api/v1/dashboards`, `GET\|PATCH\|DELETE /{id}`, `GET /{id}/versions[/{n}]`, `POST /{id}/versions/{n}/restore` | `dashboards:*` |
| Bibliothèque | `GET\|POST /api/v1/viz/widgets`, `GET\|PATCH\|DELETE /{id}` | `viz:*` |
| Télémétrie | `POST /api/v1/telemetry/series/query`, `POST /api/v1/telemetry/aggregate/query` | `telemetry:read` |
| Contrôles | `GET\|POST /api/v1/controls`, `GET\|PATCH\|DELETE /{id}`, `GET /values?ids=`, `POST /{id}/value` | `controls:*`, `controls:operate` |
| Graphiques | `GET\|POST /api/v1/charts`, `GET\|PATCH\|DELETE /{chart}`, `POST /{chart}/query`, `GET /{chart}/versions[/{n}]`. `{chart}` est un UUID, ou `<pack>.<nom>` en lecture | `viz:*` |
| Calculs | `POST /api/v1/ontology/aggregate/query`, `POST /api/v1/apps/{id}/object-sets/{name}/aggregate/query` | `ontology:read` |
| Parcours | `GET\|POST /api/v1/tours`, `GET\|PATCH\|DELETE /{id}`, `GET /{id}/versions[/{n}]`, `POST /{id}/publish`, `POST /{id}/unpublish`, `POST\|DELETE /{id}/share` | `tours:*` |
| Public | `GET /api/v1/public/tours/{token}`, `GET /{token}/assets/{asset_id}?v=n` | aucune |

Contrats manuels : `docs/contracts/viz.http`, `docs/contracts/tours.http`. Le contrat public reste `docs/contracts/openapi.json`. Au MCP, `controls_write_value` est exclu (action physique), comme toute suppression.

### 6.2 Pages

| Route | Contenu |
|---|---|
| `/map`, `/sites` | carte et arbre des sites |
| `/dashboards?:id&:mode` | liste, vue live, éditeur (`mode=edit`) |
| `/controls` | contrôles de l'org, colonne « Déclaré par » |
| `/studio` | parcours et éditeur |
| `/share/:token` | viewer public, hors coquille, sans login |

### 6.3 Données

| Table | Contenu |
|---|---|
| `map_pins` | site : `label`, `emoji`, `latitude`/`longitude`, `location_detail`, `mode`/`x`/`y` gardés pour de futurs plans |
| `device_placements` | `device_registry_id` UNIQUE, `pin_id`, `location_detail` |
| `device_positions` | dernière position, `source` = `telemetry\|manual` |
| `dashboards`, `dashboard_versions` | `layout` JSON (`DashboardLayout`), `current_version_number` |
| `viz_widget_library` | modèles de widgets de l'org |
| `charts`, `chart_versions` | `key`, `doc` (texte YAML), `current_version_number` |
| `controls` | `key`, `label`, `kind`, `spec`, `origin` |
| `tours`, `tour_versions` | `mode`, `share_sha256` et la copie chiffrée du lien, `published_version_id`, `doc` (`TourDoc`) |

Clé Valkey d'un contrôle : `pnex:ctl:v1:{org}:{control_id}`, canal Iggy `pnex:ctl:v1:{org}`. Types partagés : `pnex_core::viz`, `pnex_core::ui_control`, `pnex_core::home`, `pnex_core::weather`, `pnex_core::tour`, `pnex_core::ontology::aggregate`.

Forme d'une source de calcul (D583) :

```json
{"metric": "", "device_id": "", "window": "1h",
 "objects": {"object_set": "open_opportunities", "group_by": [{"property": "stage"}],
             "metrics": [{"key": "total", "op": "sum", "property": "amount"}], "show": "total"}}
```

Forme d'un graphique (D1179–D1184) :

```yaml
apiVersion: pnex.io/v1
kind: Chart
metadata: { name: revenue_by_region }
spec:
  name: Revenue by region
  names: {fr: "Chiffre d'affaires par région"}
  data:
    query:                      # D948 form: same fields, same rules, same worker
      params:
        - { name: since, type: date }
      sql: >-
        SELECT region, SUM(amount) AS revenue
        FROM sales_orders
        WHERE ordered_at >= {{since}}
        GROUP BY region ORDER BY revenue DESC
    params: { since: "2026-01-01" }
    refresh_s: 300
  echarts:                      # raw ECharts option
    dataset: {}                 # filled by PNeX with the rows, never written here
    tooltip: { trigger: axis }
    xAxis: { type: category }
    yAxis: { name: EUR }
    series:
      - { type: bar, encode: { x: region, y: revenue } }
```

Autres formes de `data` et de rendu, sous `spec` :

```yaml
data: { query: markets/market_moves, params: { from: "2026-11-01", to: "2026-11-30" } }
---
data: { source: { metric: temperature, device_id: "…", window: 24h } }
---
perspective: { plugin: Datagrid, group_by: [region], split_by: [year], columns: [revenue], aggregates: { revenue: sum } }
```

Filtre, filtre croisé et `rows` (D1185, D1186) :

```yaml
# dashboard: filters (JSON document until D1188)
filters:
  - { name: region, type: text }
  - { name: since, type: date, default: "2026-01-01" }
---
# chart
data:
  query: sales/revenue_flows
  params: { region: $region, since: $since }
emits: { region: region }       # click on a mark: filter region = the row's region
echarts:
  series:
    - { type: sankey, rows: { source: from_site, target: to_site, value: amount } }
    # tree, treemap, sunburst: rows: { path: [region, city, store], value: amount }
```

## 7. Reste à faire

1. Maquette 3D d'un parcours (`tours.mode = maquette`, D28).
2. Préchargement des panoramas d'un parcours.
3. Vue initiale d'une scène posée en regardant le panorama (aujourd'hui : champs numériques).
4. Export hors ligne d'un parcours : non planifié.
5. Plans d'étage sur la carte, sans hiérarchie (D25 suspendue).
6. Présence d'un device (D108) pour griser une carte : pas encore branchée, seule la péremption grise.
7. Compteur par jour, semaine ou mois calendaires : la carte compte sur la fenêtre glissante de sa source.
8. Fiche détail à l'appui long : remplacée par un bouton, à confirmer.
9. Restaurer une version de tableau de bord ne recrée pas les contrôles libérés entre-temps. La carte affiche « Contrôle supprimé » jusqu'au prochain save.
10. Panneau de calcul : un ratio, plusieurs métriques ou deux sauts s'écrivent seulement dans un pack.
11. Aperçu d'un site (`DashboardLive`) : pas de choix d'objet, donc pas de calcul sur `$object`.
12. Lecture d'une table calculée par un widget (D585, lot AG5) : attend OP1.2 et D575.
13. Seuil minimal de taille de groupe d'un calcul : à décider avec OP3.
14. REP-2 : une serrure ou une alarme doit exiger un code PIN, vérifié par le serveur et rangé au coffre (choix de Shan, 2026-12-31). En attendant : confirmation simple.
15. REP-3, idée de Shan : carte des liaisons surface → contrôle → flow → device, avec l'auteur de chaque flow.
16. Rôle « opérateur » et droits par contrôle : hors périmètre (choix de Shan, 2026-12-31). Les permissions de l'IAM suffisent, à revoir avec I5.
17. Lexique : la condition de D576 devient « Règle de qualité » / « Quality rule » (choix de Shan, 2026-12-31). « Contrôle » reste aux surfaces pilotables (D123). Renommage à faire (`design-system.md` §11).
18. Studio : le plan d'un étage sans dimensions déclarées s'étire à 2000 × 1000 par défaut (`tour_editor/canvas.rs`). Lire les dimensions de l'image reste à faire.
19. **État réel d'une sortie après une coupure** (suite de l'audit 2026-12-05 #14, correctif `2d6c061f`). Le correctif reste à tester sur banc, avec un firmware flashé après lui. Trois trous restent :
    - Pendant la coupure, un contrôle affiche encore la dernière valeur, sans état « Hors ligne » (voir le point 6).
    - La correction couvre seulement un contrôle câblé directement sur la broche d'un `device_write` sans valeur déclarée (`control_pin_refs_of`).
    - Après la coupure, la sortie reste à son `safe_state` : l'état voulu est perdu.

    Shan choisit parmi trois options :
    - **A** : un contrôle d'un device hors ligne affiche « Hors ligne ». Il montre le niveau rapporté par la broche, quel que soit le câblage.
    - **B** : une option par broche, « À la perte du lien » : « Revenir à l'état sûr » (défaut) ou « Garder l'état ». Le firmware garde le niveau en flash (NVS, LittleFS) et le reprend au reboot. Le serveur n'écrit rien, donc D123 reste intact.
    - **C**, déconseillé : le flow reçoit « device revenu » et réécrit la valeur.
20. **Graphiques as code (D1179–D1188)** : le lot C1 est livré (document, versions, routes, validation, `charts/` d'un pack). Lots restants :
    - C2, reste : la réponse de moins de 5 min qui sert encore (D831). La route `query` relit à chaque appel. Le widget, `data.source`, la glue ECharts, le `dataset` et les `rows` (D1185) sont écrits. La glue porte tout ECharts, car un document peut citer chaque type (395 Ko compressés).
    - C3, reste : les filtres n'existent pas sur un écran d'application, qui a ses propres variables. Un graphique à source en direct ne lit aucun filtre.
    - C4 : glue Perspective, reportée (choix de Shan, 2026-12-18) jusqu'à un besoin réel de tableau croisé. Un document `perspective` s'enregistre, rien ne le dessine.
    - C5, reste : rendu d'un graphique par le navigateur du serveur, pour le PDF d'une page (D1187). Il vient avec le point 21.
21. Bloc vivant de page qui affiche un graphique (D831).
22. Tableau de bord en YAML (D1188) : après les lots C1 à C6. Les filtres de D1186 vivent d'abord dans le document JSON.
