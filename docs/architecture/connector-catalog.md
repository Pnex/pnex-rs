# Catalogue de connecteurs et import OpenAPI (D1280–D1288, D1324)

| | |
|---|---|
| **Roadmap** | P2.55 |
| **Statut** | Inventaire, import et génération faits le 2026-12-15. 23 services sont `verified` contre un vrai serveur (§3.5, §7.1). D1280–D1282, D1285, D1286, D1324, D1563–D1568, D1570 et D1571 sont codées. D1283, D1284, D1287 et D1288 sont proposées. |
| **Repose sur** | `connectors.md` §3.10 (connecteurs, requêtes nommées, D1160–D1170, D1232–D1239), `catalog.md` D1199 (OAuth2, stockages) |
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

Relevé du 2026-12-15. L'inventaire compte 1 862 services.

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
| Corps JSON, toutes les propriétés obligatoires | Un paramètre par propriété |
| Corps JSON avec une propriété facultative | Un seul paramètre `body` de type `json`. Une propriété absente partirait sinon en `null` |
| `page` et `per_page`, `offset` et `limit`, curseur | `paging`, avec `size` et `pages` en paramètres |
| Liste `null` au chemin des enregistrements | Page vide. listmonk répond ainsi après la dernière page. Un chemin absent reste une erreur |
| Paramètre obligatoire avec une valeur par défaut | Facultatif : le serveur applique sa valeur. Envoyé, `csvDelimiter` de Meilisearch refuse un corps JSON |
| Paramètre `since` que la réponse rend (`paging.since` de Gotify) | Curseur. Un curseur `0` marque la fin des pages, car il renverrait au début |
| Réponse avec un seul tableau | `records` |
| Réponse avec plusieurs tableaux, sans nom connu | Une seule ligne, le corps entier |
| Page qui commence à 0 | Pas de pagination : PNeX compte depuis 1 et perdrait la première page |
| `offset` qui vaut 1 par défaut ou au minimum | Numéro de page, pas nombre de lignes. OpenProject compte ainsi |
| `404` sur une page après la première | Fin des pages (D1567). Django REST framework répond ainsi, chez authentik |
| `x-pnex-prefix`, `x-pnex-username` sur un schéma | Texte avant le secret, utilisateur fixe de `basic` (D1568). Posés par la sélection |
| `x-pnex-headers` à la racine | En-têtes fixes de chaque appel (D1570). Un paramètre d'en-tête requis du même nom ne refuse plus l'opération. Posés par la sélection |
| Étiquette de l'opération (`tags`) | `folder` |

Une spécification ment parfois : celle de GitHub annonce l'en-tête `Link`, celle de GitLab ne l'annonce pas, alors que GitLab l'envoie. La sélection peut donc corriger `paging` et `records`, et seul le test contre un vrai serveur fait foi.

Certains services ne donnent leur spécification que depuis un serveur en marche. `connectors/<service>/compose.yaml` lance alors ce serveur, et `scripts/connectors.py fetch <service>` la lit :

- **Dependency-Track** : ses API v1 et v2 sont réunies dans un seul pack, donc un seul connecteur.
- **SonarQube** : la Web API v1 a son propre format. Le script la convertit, et déduit la forme des réponses de leurs exemples. L'API v2 est dans le même pack. Les opérations internes sont écartées. Une opération qui exige un mot de passe est refusée (`body:form`), car il irait dans l'URL.

Le script dit aussi comment une machine se connecte (`SIGN_IN`), si la spécification ne le dit pas. Pour Keycloak, `{host}` dans l'adresse des jetons devient l'hôte de l'org à l'ajout de l'API.

**Attention :** `generate` sans nom de service réécrit tous les packs, et perd ceux dont la spécification n'est pas dans le cache. Pour un service, donnez son nom.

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

Un service sans aucune lecture paginée passe les points 1, 3 et 4. Le point 2 ne s'applique pas à lui (D1563).

Le moteur refuse la boucle locale en production. Le test ouvre donc la politique d'egress de son propre processus, comme les tests actuels de `named_requests.rs`. La règle de production ne change pas.

Un service fermé (Stripe, Slack, Notion) n'a pas de pile locale. Il reste `simulated` tant qu'une org ne l'a pas joué avec son compte.

### 3.6 Une org ajoute une API

```mermaid
sequenceDiagram
  actor A as Admin de l'org
  participant P as PNeX
  participant T as Service tiers
  A->>P: cherche une API dans le catalogue, puis l'ajoute
  P->>P: crée le connecteur, sans secret
  P-->>A: collection de l'API, en lecture seule
  A->>P: pose le secret du connecteur
  A->>P: Tester une requête
  P->>T: appel authentifié
  T-->>P: réponse
```

- La compilation du serveur lit `connectors/packs/` et compresse chaque fichier à part. Le serveur ouvre seulement les API qu'une org a ajoutées.
- La table `api_services` garde les API de chaque org. Les requêtes restent dans le serveur : une correction arrive avec la version suivante.
- Une collection du catalogue a pour id `api.<clé>`. Ses requêtes se jouent, se copient et se citent dans un flow comme celles d'un pack.
- Si la spécification ne donne pas d'hôte, l'ajout demande l'adresse du serveur de l'org. Avec `basic` ou OAuth2, il demande aussi l'identifiant.
- Retirer une API garde son connecteur et son secret. Le retrait est refusé si un flow déployé ou un pipeline joue une de ses requêtes.

**Attention :** le catalogue montre des API au statut `generated`. L'écran dit qu'elles n'ont pas été essayées sur le vrai service.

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
11. L'accès à un service externe doit passer par les requêtes nommées. Si le service est au catalogue d'API, l'org l'ajoute depuis **Requêtes nommées**, onglet **Catalogue d'API**.
12. Un pack d'ontologie ne doit jamais livrer le connecteur ni les requêtes d'un service du catalogue. Si une requête du catalogue est fausse ou manque, la correction va dans l'import (`openapi_import`) ou dans la spécification lue, jamais dans un pack écrit à la main.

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
Appliquée le 2026-12-27, choix de Shan. `request.form` remplace `request.body` pour un service qui refuse le JSON. Chaque champ porte un texte avec ses `{{param}}`. Un champ dont le paramètre manque n'est pas envoyé. Un objet ou une liste part en texte JSON. Une écriture seulement : une lecture déclarée pagine dans un corps JSON (D1286). L'import convertit un corps `application/x-www-form-urlencoded`, un champ par propriété. Un champ de fichier reste refusé (`body:file`).

### D1286 — Lecture en `POST`, déclarée
Choix de Shan, 2026-12-27, amende D1164. L'auteur d'une requête déclare qu'un `POST` ne modifie rien : `mode: read` sur un `POST`, ou la case « Ce POST ne modifie rien » de l'éditeur. Tout membre peut alors la jouer, et elle peut paginer. Les champs de page (taille, page, curseur) vont alors dans le corps JSON, comme chez Qdrant. Le risque est accepté : une déclaration fausse donne une écriture aux membres. Seul qui écrit les requêtes nommées peut déclarer. Pour un pack généré, la table `READS` de `scripts/connectors.py` le déclare : elle pose `x-pnex-read` (chemin des enregistrements et pagination) sur l'opération. L'import ne le devine jamais. Cette décision répond à Q-CO2.

### D1287 — Clé d'API dans l'URL
Proposée. `auth: query` et `query_name`. La clé reste au coffre. Elle ne paraît ni dans le journal, ni dans une erreur, ni dans un log.

### D1288 — Deux nombres, jamais mélangés
Proposée. « Compatible » compte les services dont la spécification s'importe. « Vérifié » compte les services `verified`. PNeX annonce seulement le second.

### D1324 — Le catalogue est dans l'application, essai compris
Choix de Shan, 2026-12-16. Toutes les API générées sont proposées, même jamais essayées : sans elles, personne ne peut les valider. Une org ajoute une API à la fois. Cette décision répond à Q-CO1. Une API du catalogue n'a jamais de pack d'ontologie en double (`connectors.md` D1236, 2026-12-18).

### D1563 — Un service sans lecture paginée est vérifié sur trois points
Choix de Shan, 2026-12-27. Si aucune requête du pack ne pagine, le point 2 du §3.5 ne s'applique pas. Le service passe à `verified` avec les points 1, 3 et 4. Grist est le premier.

### D1564 — Pagination d'un `GET` déclarée par la sélection
Choix de Shan, 2026-12-27. Une spécification peut taire la pagination d'un `GET`, alors que son serveur pagine. La table `READS` de `scripts/connectors.py` peut alors la déclarer, comme pour un `POST` (D1286) : `x-pnex-read` donne le chemin des enregistrements et la pagination. Les points 1 à 4 du §3.5 s'appliquent. Metabase est le premier (`limit` et `offset` sur `GET /api/user`).

### D1567 — Un `404` après la première page termine la lecture
Appliquée le 2026-12-27. Un `404` a son code propre, `connector-rest-not-found`. Sur la première page, il reste une erreur. Sur une page suivante d'une pagination `page` ou `offset`, il termine la lecture : Django REST framework répond ainsi après la dernière page. Tout autre statut reste une erreur, pour ne jamais prendre une panne pour une fin. Les requêtes nommées et les pipelines suivent la même règle.

### D1568 — Le pack donne la forme du secret
Appliquée le 2026-12-27, choix de Shan. Un connecteur REST porte `header_prefix`, un texte envoyé avant le secret dans `header_name` (`Token ` pour Baserow). Un pack peut aussi donner l'utilisateur fixe d'une connexion `basic` (`apikey` pour OpenProject). La personne colle alors la clé seule. La sélection les déclare par `x-pnex-prefix` et `x-pnex-username` sur un schéma de connexion. L'import ne les devine jamais.

### D1570 — En-têtes fixes du connecteur
Appliquée le 2026-12-28. Un pack peut donner des en-têtes que le service demande à chaque appel (`rest.headers`). Nextcloud demande `OCS-APIRequest: true`. Sa spécification le déclare sur chaque opération : sans D1570, 53 opérations étaient refusées. La sélection pose ces en-têtes, jamais l'import.

### D1571 — Première page à 0
Appliquée le 2026-12-28. Une pagination `page` porte `first_page`, 1 par défaut. L'import le met à 0 quand la spécification donne 0 en défaut ou en minimum du paramètre de page. Avant D1571, ces listes ne lisaient que leur première page. Les packs déjà générés le prennent à leur prochaine génération.

## 6. Interfaces

| Route | Effet | Permission |
|---|---|---|
| `GET /api/v1/api-services` | Liste le catalogue, avec `search` et `added` | `named-requests:run` |
| `POST /api/v1/api-services/{service}` | Ajoute l'API et son connecteur. `host` si l'API n'en donne pas, `username` avec `basic` ou OAuth2 | `connectors:write` |
| `DELETE /api/v1/api-services/{service}` | Retire l'API, garde le connecteur | `named-requests:delete` |

Dossier de travail :

```text
connectors/
  inventory.csv              # every service, its spec, its status
  packs/                     # written by the script, one pack per spec
  .cache/                    # the specs, out of git
  <service>/
    compose.yaml             # the real server, image pinned by digest
    seed.sh                  # creates rows, prints the secret
scripts/connectors.py        # fetch, then generate
```

Colonnes de `inventory.csv` :

| Colonne | Sens |
|---|---|
| `service` | Nom affiché |
| `listed_by` | Sources qui le citent : `n8n`, `activepieces`, `airbyte`, `apis.guru` |
| `spec_origin`, `spec` | `official`, `official index` ou `apis.guru`, et l'adresse |
| `specs` | Spécifications lues sur spécifications connues |
| `operations`, `imported` | Opérations comptées, opérations converties |
| `first_page_only` | Listes dont PNeX ne sait lire que la première page |
| `refused` | Opérations refusées, par motif |
| `auth`, `auth_missing` | Authentifications déclarées, et ce qui manque à PNeX |
| `local_image` | Image du serveur, si elle existe |
| `status` | Statut de §3.5 |

Tableau de migration, première vague. Chaque service couvre une difficulté différente :

| Service | Spécification | Opérations | Forme acceptée | Ce que le test prouve | Dépend de | Statut |
|---|---|---|---|---|---|---|
| PostgreSQL | sans objet | sans objet | sans objet | Lecture SQL | — | `verified` |
| Gotify | officielle | 43 | 88 % | Curseur `since`, écriture puis relecture, mauvais secret | — | `verified` |
| MySQL | sans objet | sans objet | sans objet | Lecture SQL sous TLS | Test à lancer en CI | `written` |
| GitLab CE | officielle | 1 970 | 95 % | En-tête secret, en-tête `Link` | 4 Go de mémoire | `simulated` |
| Forgejo | officielle | 519 | 99 % | Pagination `page`, écriture puis relecture, mauvais secret | — | `verified` |
| Grafana | officielle | 318 | 97 % | `basic` dans l'en-tête, pagination `page`, écriture puis relecture, mauvais secret | — | `verified` |
| Vikunja | officielle | 172 | 92 % | Pagination `page`, écriture puis relecture, mauvais secret | — | `verified` |
| Meilisearch | officielle | 113 | 93 % | Pagination `offset`, écriture asynchrone puis relecture, mauvais secret | — | `verified` |
| listmonk | officielle | 122 | 90 % | `basic` avec un utilisateur d'API, pagination `page`, écriture puis relecture, mauvais secret | — | `verified` |
| Keycloak | officielle | 415 | 99 % | OAuth2 de machine, `first` et `max` | TLS local, car `token_url` exige `https` | `absent` |
| CKAN | aucune, écrite à la main | — | — | Protocole open data, `offset` | — | `absent` |
| NetBox | servie par l'instance | 1 256 | 100 % | URL suivante dans le corps | D1283 | `absent` |
| pygeoapi | servie par l'instance | 115 | 99 % | Tableau `links`, sans authentification | D1283 | `absent` |
| Grist | officielle | 120 | 93 % | Sans lecture paginée (D1563), écriture puis relecture par un filtre, mauvais secret | — | `verified` |
| Qdrant | officielle | 71 | 89 % | Lecture en `POST` déclarée, curseur dans le corps, écriture puis relecture, mauvais secret | — | `verified` |
| Metabase | officielle | 730 | 99 % | Clé d'administrateur en en-tête, pagination `offset` déclarée (D1564), écriture puis relecture, mauvais secret | — | `verified` |
| Baserow | officielle | 547 | 99 % | Jeton de base dans `Authorization`, précédé de `Token ` par le pack (D1568), pagination `page`, écriture puis relecture, mauvais secret | — | `verified` |
| OpenProject | officielle | 350 | 99 % | `basic` avec l'utilisateur `apikey` donné par le pack (D1568) et un jeton, `offset` numéro de page, écriture puis relecture, mauvais secret | — | `verified` |
| authentik | officielle | 1 212 | 100 % | Jeton de démarrage `AUTHENTIK_BOOTSTRAP_TOKEN`, pagination `page` jusqu'au `404` (D1567), écriture puis relecture, mauvais secret | — | `verified` |
| Chatwoot | officielle | 166 | 99 % | Jeton d'API en `Bearer` (depuis la 4.19), pagination `page` de 15 contacts, écriture puis relecture, mauvais secret | — | `verified` |
| MISP | officielle | 166 | 100 % | clé en en-tête, `restSearch` déclaré en lecture et paginé par `page` et `limit` de son corps (D1286), écriture puis relecture, mauvais secret | — | `verified` |
| OpenSearch | officielle | 804 | 96 % | `basic` du greffon de sécurité, pagination `from` et `size` de la recherche déclarée (D1564), écriture puis relecture, mauvais secret | — | `verified` |
| Zulip | officielle | 167 | 95 % | `basic` avec l'email et la clé d'API, écriture en corps de formulaire (D1285) puis relecture, mauvais secret. Trois contrôles (D1563) : Zulip pagine par un message d'ancrage | — | `verified` |
| Nextcloud | officielle, cœur + `provisioning_api` + `files_sharing` | 125 | 100 % | `basic` avec un mot de passe d'application, en-tête fixe (D1570), pagination `offset` des utilisateurs, partage par lien puis relecture, mauvais secret | La création d'un utilisateur exige le mot de passe du compte, jamais un mot de passe d'application | `verified` |
| Mattermost | officielle, assemblée depuis ses sources dans l'ordre de son Makefile | 611 | 99 % | Jeton d'accès, pagination `page` depuis 0 (D1571), écriture puis relecture, mauvais secret | — | `verified` |
| Dolibarr | servie par son serveur de contrôle, modules usuels actifs | 425 | 100 % | Clé dans `DOLAPIKEY`, pagination `page` depuis 0 (D1571) que la spécification ne dit pas, 404 après la dernière page (D1567), écriture puis relecture, mauvais secret | La spécification liste seulement les modules actifs. Régénérer le pack demande sa pile | `verified` |
| Odoo | aucune : le script l'écrit depuis la description des modèles de l'API JSON-2 | 60 | 100 % | Jeton `bearer`, lecture déclarée (D1286) paginée par `offset` dans son corps, écriture puis relecture, mauvais secret | 12 modèles choisis (contacts, comptabilité, produits), 5 méthodes chacun. Un autre modèle demande son module et une ligne du script. Régénérer le pack demande sa pile | `verified` |
| Invoice Ninja | officielle | 416 | 93 % | Jeton de l'entreprise dans `X-API-TOKEN` et en-tête fixe `X-Requested-With` (D1570), pagination `page`, écriture puis relecture, mauvais secret | La spécification ne déclare aucune façon de se connecter : la sélection la donne | `verified` |
| EspoCRM | servie par son serveur de contrôle, pour son administrateur | 343 | 100 % | Clé d'un utilisateur d'API dans `X-Api-Key`, pagination `offset` et `maxSize` que la sélection déclare (D1564), écriture puis relecture, mauvais secret | La spécification décrit les entités de l'instance. Régénérer le pack demande sa pile | `verified` |
| Firefly III | officielle, version 6.7.8 | 244 | 95 % | Jeton d'accès personnel `bearer`, pagination `page` et `limit`, écriture puis relecture, mauvais secret | La pile prend la version que la spécification décrit. 11 opérations répondent autre chose que du JSON | `verified` |

La seconde vague est finie. STAC reste `generated` : son pack vient d'un catalogue public, sans connexion ni écriture, et il pagine par un lien `next` dans la réponse. Les contrôles 3 et 4 ne s'appliquent pas. Choix de Shan, 2026-12-27 : STAC attend. Airflow 3 attend un mode de connexion : il n'a pas de clé fixe, un client échange un mot de passe contre un jeton de 24 h (`/auth/token`). Choix de Shan, 2026-12-27 : Airflow attend.

## 7. Reste à faire

### 7.1 Fait et pas fait

Choix de Shan (2026-12-15) : convertir et générer d'abord, tester plus tard.

| Sujet | État |
|---|---|
| Inventaire des services | Fait |
| Import d'une spécification (`pnex_core::openapi_import`) | Écrit et compilé. Ses tests unitaires sont écrits, **jamais lancés** |
| Génération d'un pack par spécification (`scripts/connectors.py`) | Fait le 2026-12-15 : 651 services sur 1860, un pack par spécification lue (2 256 packs, 66 Mo). Les packs sont dans `connectors/packs/` |
| Taux de conversion par service | 69050 opérations converties sur 86072 (80.2 %). Sur ces requêtes, 3370 listes ne lisent que la première page. Le tableau des refus est au §7.1.1 |
| Appel d'un vrai service par un pack généré | Fait à la main le 2026-12-18 pour SonarQube 26.12, Dependency-Track 5.2.3, Keycloak 26.8.3 et OpenObserve 1.0.0 : 17 requêtes, toutes en 200. La connexion OAuth2 de Keycloak n'est pas essayée. Aucun test ne le rejoue, donc leur statut reste `generated` |
| Piles locales de Forgejo, Grafana, Vikunja, Gotify, Qdrant, Meilisearch, listmonk, Grist, Metabase, Baserow, OpenProject, authentik, Chatwoot, OpenSearch, MISP, Zulip, Nextcloud, Mattermost, Dolibarr, Odoo, Invoice Ninja, EspoCRM, Firefly III | Elles démarrent et se remplissent. Les 23 services sont `verified` (2026-12-28) : la CI démarre leurs piles et joue les contrôles du §3.5 |
| Packs générés dans l'application | Fait le 2026-12-16 (D1324, §3.6) |
| En-tête `Accept` | Fait le 2026-12-27. Un connecteur REST envoie `Accept: application/json, */*;q=0.5`. Sans lui, MISP répond par une redirection |
| Écarts E1 à E6 du moteur (§3.2) | Pas fait |
| Sélection par service, noms français | Pas fait |

#### 7.1.1 Refus par motif

| Motif | Opérations | Raison |
|---|---|---|
| `path` | 9 171 | Chemin hors de la forme d'une requête. Ce sont surtout les routes `/#Action=…` d'AWS, qui exigent aussi une signature que PNeX n'a pas |
| `header` | 5 905 | En-tête obligatoire sans valeur fixe |
| `answer:not_json` | 834 | Réponse qui n'est pas du JSON |
| `body:form`, `body:file`, `body:other` | 918 | Corps de formulaire, fichier ou autre format (D1285) |
| `query` | 102 | Nom de paramètre que PNeX refuse, par exemple `$filter` (D1284) |
| `body:on_get` | 64 | Corps sur un `GET` |
| `form:request.headers invalid` | 28 | En-tête fixe que PNeX interdit |

Authentifications que PNeX n'a pas : OAuth2 avec consentement pour 44 services, clé dans l'URL pour 46 services. Leurs requêtes sont générées, mais leur connecteur ne peut pas se connecter.

Spécifications non lues : 9 sur 2 487 (6 ne sont pas de l'OpenAPI, 1 n'est pas un YAML valide, 2 packs ne se relisent pas).

**Attention :** un statut `generated` dit seulement que la spécification se convertit. Une pagination ou un pointeur de lignes peut être faux tant qu'un vrai serveur n'a pas répondu.

### 7.2 Suite

1. Vérifier la licence des descriptions des packs générés. Les packs copient les descriptions des éditeurs. Si une licence l'exige, reformuler la description. La structure (routes, paramètres, types, pagination) sert l'interopérabilité et ne demande pas cette passe.
2. Coder D1283 et D1284 (page suivante par URL, `$` dans un paramètre).
3. Coder D1287. Régénérer, un service à la fois, les packs qu'un corps de formulaire (D1285) ou une première page à 0 (D1571) bloquait : une régénération complète tire les écarts des spécifications en amont.
4. Rocket.Chat demande à chaque appel un jeton et l'identifiant de son utilisateur. Cet identifiant est propre à l'organisation, pas au pack : il faut une forme de connexion à deux valeurs.

### 7.3 Questions ouvertes

- **Q-CO3** (tranchée le 2026-12-31 par Shan) : OAuth2 avec consentement (E6) se code au premier client qui a Google Workspace ou Microsoft 365. Le même lot sert M4 (`mail.md`).

Une page suivante donnée par un lien porte l'adresse que le serveur se connaît. Un serveur mal configuré donne un autre hôte, et PNeX refuse ce lien. Constaté sur Forgejo (`ROOT_URL`).
