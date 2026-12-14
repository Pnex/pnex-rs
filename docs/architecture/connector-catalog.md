# Catalogue de connecteurs et import OpenAPI (D1280–D1288)

| | |
|---|---|
| **Roadmap** | P2.55 |
| **Statut** | Inventaire et mesures faits le 2026-12-15. Aucun code. D1280–D1288 sont proposées et attendent Shan (§7). |
| **Repose sur** | `pipelines.md` §3.10 (connecteurs, requêtes nommées, D1160–D1170, D1232–D1239), `catalog.md` D1199 (OAuth2, stockages) |
| **Inventaire** | `connectors/inventory.csv` |

## 1. Résumé

PNeX appelle déjà un service externe par une requête nommée : des variables typées, une pagination, un journal. Il manque la quantité. Ce document dit quels services existent, lesquels PNeX sait appeler, et comment le prouver. Un import lit la spécification OpenAPI d'un service et écrit ses requêtes nommées. Un service compte comme disponible seulement si un test l'a joué contre un vrai serveur.

## 2. Concepts

- **Service** : logiciel ou site qui répond à une API (GitLab, NetBox, data.gouv.fr).
- **Spécification** : fichier OpenAPI (2.0, 3.0 ou 3.1) qui décrit les opérations d'un service.
- **Opération** : un chemin et une méthode d'une spécification.
- **Inventaire** : la liste des services, une ligne par service, dans `connectors/inventory.csv`.
- **Sélection** : les opérations qu'un pack garde, avec leur nom français et leur dossier.
- **Import** : la conversion d'une spécification et d'une sélection en un connecteur et des requêtes nommées.
- **Pile locale** : le fichier `compose.yaml` qui lance un vrai serveur du service sur la machine de test.
- **Protocole** : une API commune à beaucoup de portails (CKAN, STAC). Un connecteur par portail et les mêmes requêtes suffisent.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  inv[Inventaire] -->|donne| spec[Spécification]
  spec --> imp[Import]
  sel[Sélection] --> imp
  imp -->|écrit| pack[Pack du service]
  pack --> cx[Connecteur]
  pack --> nq[Requêtes nommées]
  pile[Pile locale] --> t[Test]
  nq --> t
  t -->|met à jour| inv
```

## 3. Fonctionnement

### 3.1 Sources de l'inventaire

Relevé du 2026-12-15. L'inventaire compte 1 857 services.

| Source | Services | Licence | Ce que PNeX prend |
|---|---|---|---|
| n8n, `packages/nodes-base/nodes` | 282 | Sustainable Use License | Les noms seulement |
| Airbyte, registre `oss_registry.json` | 583 | ELv2 pour 566 sources sur 597 | Les noms seulement |
| Activepieces, `packages/pieces/community` | 731 | MIT hors dossiers `ee` | Les noms, et la lecture du code est permise |
| APIs.guru, `openapi-directory` | 656 | CC0 pour l'annuaire | Les adresses des spécifications |
| Dépôts officiels des éditeurs | 41 spécifications lues | Celle de chaque éditeur | La spécification, lue à l'import |

- 1 254 services viennent d'un outil d'automatisation. 93 sont dans les trois listes : ce sont les plus demandés.
- 86 de ces 1 254 services ont une spécification trouvée. Le rapprochement se fait par le nom. Une case `spec` vide dit « pas trouvée », pas « inexistante ».
- Un même service peut garder deux lignes si deux listes le nomment autrement.
- APIs.guru vieillit : la dernière mise à jour d'une spécification date de 2023. L'import prend donc la spécification de l'éditeur quand elle existe.

**Danger :** ne copiez jamais le code, les descriptions ni les icônes des nœuds de n8n ou des connecteurs d'Airbyte. Leurs licences interdisent l'usage commercial ou l'offre en service géré.

### 3.2 Ce que la forme actuelle accepte

Mesure sur 2 413 spécifications d'APIs.guru, soit 113 838 opérations. 116 autres étaient illisibles. Azure, Google et AWS faussent les totaux : la seconde colonne les retire.

| Mesure | Toutes | Sans Azure, Google, AWS |
|---|---|---|
| API | 2 413 | 1 210 |
| Opérations | 113 838 | 86 263 |
| Opérations qui entrent dans une requête nommée actuelle | 80,7 % | 85,6 % |
| API dont l'authentification est déjà gérée | 1 418 | 1 086 |

Ce chiffre dit que la forme de l'appel passe. Il ne dit pas que l'appel marche. La mesure ignore aussi les écarts E1 et E2 : une opération passe même si PNeX lit seulement sa première page.

Les écarts du moteur, par ordre de traitement (comptes sans Azure, Google ni AWS) :

| # | Écart | Poids mesuré | Réponse |
|---|---|---|---|
| E1 | La page suivante est une URL dans le corps JSON (`next`, `@odata.nextLink`, lien `rel: next`) | 5 740 lectures, dont 5 129 de Microsoft Graph. Aussi NetBox, OData, STAC, OGC API | Nouvelle pagination `next_url` (D1283) |
| E2 | `$` refusé dans un nom de paramètre d'URL (`$filter`, `$limit`) | 16 393 opérations, presque toutes de Microsoft Graph. Aussi Socrata et OData | Admettre `$` (D1284) |
| E3 | Corps `application/x-www-form-urlencoded` | 1 108 opérations, 80 API. Presque tout Stripe, la moitié de Slack et de Zulip | Corps `form` (D1285) |
| E4 | Recherche en `POST` qui ne modifie rien | Environ 950 opérations, 88 API. Aussi Qdrant et Elasticsearch | Lecture en `POST` déclarée (D1286) |
| E5 | Clé d'API dans l'URL seulement | 64 API | Authentification `query` (D1287) |
| E6 | OAuth2 avec le consentement d'une personne | 928 API, dont 871 d'Azure et de Google | Déjà décidé (`catalog.md` D1199), à coder |
| E7 | Paramètre d'URL répété (`id=1&id=2`) | 13 383 opérations portent un tableau, mais beaucoup acceptent des virgules | Hors lot, une valeur avec virgules |
| E8 | Fichier envoyé (`multipart`), réponse XML ou binaire | 400 envois, environ 480 réponses hors Microsoft Graph | Hors lot : `fetch` et `unpack` d'un pipeline |
| E9 | Signature AWS | 271 API | Hors lot |
| E10 | Le curseur est l'identifiant de la dernière ligne lue (`starting_after` de Stripe) | Non mesuré | À traiter avec Stripe |

Deux écarts apparents n'en sont pas. Un en-tête obligatoire constant (`Xero-Tenant-Id`, `Notion-Version`) va dans les `headers` du connecteur. Une opération à plus de 12 paramètres garde ceux de la sélection.

### 3.3 Protocoles de l'open data

Un portail public parle presque toujours un protocole commun. Un pack par protocole couvre tous ses portails : l'org change seulement l'hôte. Chaque ligne vient d'un appel réel du 2026-12-15, sauf SensorThings dont le serveur de démonstration n'a pas répondu.

| Protocole | Lignes | Page suivante | Aujourd'hui | Image locale |
|---|---|---|---|---|
| CKAN 3 | `/result/results` | `start`, `rows` | Accepté | `ckan/ckan-dev` |
| Opendatasoft Explore v2.1 | `/results` | `offset`, `limit` | Accepté | aucune (service fermé) |
| uData (data.gouv.fr) | `/data` | `page`, ou URL `/next_page` | Accepté | `udata/udata` (image de 2024) |
| ArcGIS REST | `/features` | `resultOffset` | Accepté | aucune |
| WFS 2.0 en GeoJSON | `/features` | `STARTINDEX`, `COUNT` | Accepté | `kartoza/geoserver` |
| SPARQL 1.1 | `/results/bindings` | `LIMIT` dans le texte | Accepté sans variable | à choisir |
| Socrata SODA | racine | `$offset`, `$limit` | Bloqué par E2 | aucune |
| OGC API Features | `/features` | lien `rel: next` | Première page (E1) | `geopython/pygeoapi` |
| STAC | `/features` | lien `rel: next` | Première page (E1) | `stac-utils/stac-fastapi-pgstac` |
| OData v4 | `/value` | `@odata.nextLink`, parfois relative | Première page (E1), filtres bloqués (E2) | à choisir |
| SensorThings | `/value` | `@iot.nextLink` | Non vérifié | `fraunhoferiosb/frost-server` |
| SDMX | CSV ou XML | aucune | Pipeline seulement | aucune |
| OAI-PMH | XML | `resumptionToken` | Pipeline seulement | à choisir |
| DCAT | JSON-LD, graphe entier | variable | Pipeline seulement | aucune |

**Attention :** ne placez jamais une variable dans le texte d'une requête SPARQL. L'URL est encodée, mais le texte SPARQL ne l'est pas. Une valeur peut alors changer la requête.

Plusieurs pipelines de packs lisent déjà des sources publiques (GLEIF, SEC, BCE, GDELT, Wikidata, data.gouv.fr). Ces pipelines ont leurs propres tests et restent en place. Ils ne comptent pas ici.

### 3.4 Import d'une spécification

```mermaid
sequenceDiagram
  actor D as Auteur du pack
  participant I as Import
  participant E as Éditeur du service
  participant P as Pack YAML
  D->>I: adresse de la spécification, sélection
  I->>E: télécharge la spécification
  I->>I: convertit chaque opération choisie
  I->>P: connecteur, requêtes, version lue
  I-->>D: opérations refusées, avec le motif
```

Règles de conversion :

| Dans la spécification | Dans la requête nommée |
|---|---|
| `servers[0]` | Hôte et `base_path` du connecteur |
| `securitySchemes` | `auth` du connecteur, jamais un secret |
| Paramètre de chemin ou d'URL | Paramètre typé (`enum` → `choice`, `date` → `date`, `uuid` → `uuid`) |
| Corps JSON | Un paramètre par propriété de premier niveau, `json` pour un objet ou un tableau |
| `page` et `per_page`, `offset` et `limit`, curseur | `paging`, avec `size` et `pages` en paramètres |
| Réponse avec un seul tableau | `records` |
| Réponse avec plusieurs tableaux | Refus, la sélection donne `records` |
| Étiquette de l'opération (`tags`) | `folder` |

Une spécification ment parfois : celle de GitHub annonce l'en-tête `Link`, celle de GitLab ne l'annonce pas, alors que GitLab l'envoie. La sélection peut donc corriger `paging` et `records`, et seul le test contre un vrai serveur fait foi.

### 3.5 Preuve contre un vrai serveur

```mermaid
stateDiagram-v2
  [*] --> absent
  absent --> generated: import réussi
  generated --> simulated: test sur un faux serveur
  generated --> written: test écrit sur un vrai serveur
  simulated --> written: test écrit sur un vrai serveur
  written --> verified: test vert en CI
  verified --> written: test rouge ou image changée
```

| Statut | Ce qu'il prouve |
|---|---|
| `absent` | Rien |
| `generated` | Le pack se charge et passe les contrôles de forme |
| `simulated` | L'appel a la forme voulue. Le service n'a jamais répondu |
| `written` | Un test joue le vrai serveur, mais la CI ne le lance pas |
| `verified` | La CI a joué chaque requête contre le vrai serveur |

Un test `verified` lance la pile locale, crée des données, puis joue les requêtes par la route `/named-requests/{id}/test`. Il vérifie quatre points :

1. Une lecture rend les lignes créées, et pas seulement un statut 200.
2. Une lecture paginée passe au moins deux pages et rend chaque ligne une seule fois.
3. Une écriture est relue par une lecture.
4. Un mauvais secret rend une erreur codée.

Le moteur refuse la boucle locale en production. Le test ouvre donc la politique d'egress de son propre processus, comme les tests actuels de `named_requests.rs`. La règle de production ne change pas.

Un service fermé (Stripe, Slack, Notion) n'a pas de pile locale. Il reste `simulated` tant qu'une org ne l'a pas joué avec son compte.

## 4. Exigences

1. L'import doit être une fonction pure de `pnex-core`, sans appel réseau.
2. L'import doit produire la forme de D1160, sans champ propre à un service.
3. L'import doit nommer chaque opération refusée et son motif. Il ne doit jamais en écarter une en silence.
4. Deux imports de la même spécification et de la même sélection doivent donner le même fichier.
5. Un pack importé doit garder l'adresse et l'empreinte `sha256` de la spécification lue.
6. Un pack importé ne doit porter aucun secret (R16).
7. L'URL d'une page suivante doit rester sur l'hôte du connecteur, même relative (`pipelines.md` §4.2, R8).
8. Une image d'une pile locale doit être épinglée par son empreinte.
9. Le statut `verified` doit venir d'un test qui passe en CI. Une garde doit refuser un `verified` sans pile locale.
10. Le site, le guide et l'UI doivent compter seulement les services `verified`.

## 5. Décisions

### D1280 — Inventaire unique, dans `connectors/`
Proposée. Une ligne par service dans `connectors/inventory.csv`, avec ses sources, sa spécification, son image et son statut. Ce document garde les familles et les règles, pas la liste.

### D1281 — La spécification, jamais le code d'un concurrent
Proposée. PNeX écrit ses requêtes depuis la spécification de l'éditeur. n8n et Airbyte donnent seulement des noms de services.

### D1282 — Import avec sélection
Proposée. GitLab compte 1 970 opérations : les importer toutes rend l'arbre des requêtes inutilisable. Un pack garde les opérations de sa sélection.

### D1283 — Pagination `next_url`
Proposée. Un pointeur JSON donne l'URL suivante, absolue ou relative. Pour un tableau `links`, le moteur prend l'élément `rel: next`. Une même règle sert la requête nommée et l'étape `connector`.

### D1284 — `$` admis dans un nom de paramètre d'URL
Proposée. Le nom est encodé comme la valeur.

### D1285 — Corps de formulaire
Proposée. `request.form` remplace `request.body` pour un service qui refuse le JSON. Un champ porte un texte ou un paramètre entier.

### D1286 — Lecture en `POST`, déclarée
Proposée, amende D1164. L'auteur d'une requête déclare qu'un `POST` ne modifie rien. Un membre peut alors la jouer, et elle peut paginer. Le curseur va alors dans un champ du corps, comme chez Qdrant. La sélection le déclare, l'import ne le devine jamais.

### D1287 — Clé d'API dans l'URL
Proposée. `auth: query` et `query_name`. La clé reste au coffre. Elle ne paraît ni dans le journal, ni dans une erreur, ni dans un log.

### D1288 — Deux nombres, jamais mélangés
Proposée. « Compatible » compte les services dont la spécification s'importe. « Vérifié » compte les services `verified`. PNeX annonce seulement le second.

## 6. Interfaces

Dossier de travail :

```text
connectors/
  inventory.csv              # every service, its spec, its status
  <service>/
    selection.yaml           # operations kept, French names, folder, corrections
    compose.yaml             # the real server, image pinned by digest
    check.yaml               # seed calls, then requests and the rows expected
crates/pnex-backend/packs/<service>.yaml   # written by the import, shipped
```

Colonnes de `inventory.csv` :

| Colonne | Sens |
|---|---|
| `service` | Nom affiché |
| `listed_by` | Sources qui le citent : `n8n`, `activepieces`, `airbyte`, `apis.guru` |
| `spec_origin`, `spec` | `official`, `official index` ou `apis.guru`, et l'adresse |
| `specs`, `operations` | Spécifications lues et opérations comptées |
| `fits_pct` | Part des opérations que la forme actuelle accepte |
| `auth` | Authentifications déclarées |
| `local_image` | Image du serveur, si elle existe |
| `status` | Statut de §3.5 |

Tableau de migration, première vague. Chaque service couvre une difficulté différente :

| Service | Spécification | Opérations | Forme acceptée | Ce que le test prouve | Dépend de | Statut |
|---|---|---|---|---|---|---|
| PostgreSQL | sans objet | sans objet | sans objet | Lecture SQL | — | `verified` |
| MySQL | sans objet | sans objet | sans objet | Lecture SQL sous TLS | Test à lancer en CI | `written` |
| GitLab CE | officielle | 1 970 | 95 % | En-tête secret, en-tête `Link` | 4 Go de mémoire | `simulated` |
| Forgejo | officielle | 519 | 99 % | `Link`, écriture puis relecture | — | `absent` |
| Grafana | officielle | 318 | 97 % | `basic`, pagination `page` | — | `absent` |
| Keycloak | officielle | 415 | 99 % | OAuth2 de machine, `first` et `max` | TLS local, car `token_url` exige `https` | `absent` |
| CKAN | aucune, écrite à la main | — | — | Protocole open data, `offset` | — | `absent` |
| NetBox | servie par l'instance | 1 256 | 100 % | URL suivante dans le corps | D1283 | `absent` |
| pygeoapi | servie par l'instance | 115 | 99 % | Tableau `links`, sans authentification | D1283 | `absent` |
| Qdrant | officielle | 69 | 86 % | Lecture en `POST`, curseur | D1286 | `absent` |
| Zulip | officielle | 167 | 47 % | Corps de formulaire | D1285 | `absent` |

Seconde vague, avec une spécification et une image : Metabase, Baserow, OpenProject, Vikunja, Meilisearch, authentik, Chatwoot, Airflow, OpenSearch, MISP, Grist, listmonk, STAC. L'inventaire donne leurs mesures.

## 7. Reste à faire

Ordre proposé :

1. **CO0** : fonction d'import et sélection, avec GitLab comme témoin. L'import doit retrouver les 12 requêtes écrites à la main.
2. **CO1** : banc commun (`compose.yaml`, `check.yaml`, job CI), puis Forgejo, Grafana, Keycloak, CKAN et GitLab.
3. **CO2** : D1283 et D1284, puis NetBox et pygeoapi.
4. **CO3** : D1285, D1286 et D1287, puis Zulip et Qdrant.
5. **CO4** : bouton « Importer une spécification » dans Requêtes nommées, pour une org.

Questions ouvertes :

- **Q-CO1** : l'import sert-il d'abord les packs livrés, ou une org dans l'UI ? Proposition : les packs d'abord, avec la même fonction.
- **Q-CO2** : un membre peut-il jouer un `POST` déclaré en lecture (D1286) ? Une déclaration fausse lui donne une écriture.
- **Q-CO3** : faut-il avancer OAuth2 avec consentement (E6) ? Sans lui, Google et Microsoft restent fermés.

Non vérifié : les spécifications officielles de Mattermost, OpenAI et Twilio n'ont pas pu être lues. Aucune image n'a été lancée.
