# Connecteurs et requêtes nommées (D791–D797, D1160–D1170, D1232–D1239, D1290–D1293, D1379, D1631–D1633)

## 1. Résumé

Un connecteur donne à PNeX un accès enregistré à un système externe : base, API REST, webhook ou serveur git. Ses identifiants restent au coffre. Un pipeline lit par un connecteur. Un flow joue une requête nommée, à paramètres typés, livrée par un pack ou écrite par une org. Ce document est pour les auteurs de packs, les développeurs du moteur et les relecteurs de sécurité.

Ce document vient de `pipelines.md`. Ses sections gardent leur numéro d'origine, car le code et les autres documents les citent. Le catalogue des connecteurs générés est dans `connector-catalog.md`.

## 2. Concepts

Les autres termes (Pipeline, Table, Étape) sont dans `pipelines.md` §2.

- **Connecteur** : accès enregistré à une base, une API REST ou un point d'arrivée d'appels signés. Ses identifiants restent au coffre (D791). Un pack peut le livrer en YAML, sans secret (D1232).
- **Webhook** : connecteur qui reçoit les appels signés d'un autre système (D795).
- **Requête nommée** : une requête à paramètres typés, livrée par un pack ou écrite par une org. Elle vise les Tables (D948) ou un connecteur (D1160, §3.10).
- **Dossier de requêtes** : chemin texte qui range une requête nommée dans un arbre, pour l'affichage seulement (D1233).
- **Pagination** : la façon de demander les pages suivantes à une API : `page`, `offset`, `cursor` ou `link` (D793, D1234).
- **Suite** : la valeur opaque `next` d'un résultat coupé. Le nœud `named_request` la reçoit pour lire les pages suivantes (D1235).

## 3. Fonctionnement

### 3.10 Connecteurs

```mermaid
---
config:
  layout: elk
---
flowchart LR
  pg[postgres] --> q[Étape connector]
  my[mysql ou sqlserver sous TLS] --> q
  ch[clickhouse ou trino par HTTP] --> q
  mg[mongodb par relais] --> q
  es[elasticsearch par HTTP] --> q
  rest[rest] --> q
  wh[webhook] --> box[(connector_inbox)]
  box --> q
  q -->|fichier CSV| rd[read]
  rd --> w[write]
  w --> tab[(Table)]
  tab --> obj[write objects]
```

Un connecteur a un nom, une sorte, une cible et ses identifiants au coffre (D791). Les sortes sont `postgres`, `mysql`, `sqlserver`, `clickhouse`, `trino`, `mongodb`, `elasticsearch`, `rest`, `webhook`, `git`, `s3` et `syslog`. Un pipeline lit seulement, et jamais un connecteur `s3` ou `syslog`. Un connecteur `rest` écrit pour l'écriture retour (`ontology.md` D1069). Les connecteurs `rest`, `syslog` et `s3` reçoivent la piste d'audit (`governance.md` D1580, D1581). L'étape `connector` d'un pipeline d'org porte la requête. Son exécution demande `connectors:use`. Le résultat suit le chemin de tout fichier : table, objets, planification, événements.

- **SQL** : session en lecture seule, une seule instruction préparée d'abord, délai et plafond d'octets (500 Mo par défaut, 2 Go au plus). MySQL et SQL Server exigent TLS (D792, D1631).
- **SQL Server** : il n'a pas de session en lecture seule. PNeX accepte un seul `SELECT`, avec son `WITH` s'il en a un. Il refuse tout mot réservé d'écriture ou de contrôle hors d'un texte, d'un nom entre crochets ou d'un commentaire. Il annule ensuite la transaction de lecture (D1631).
- **ClickHouse** : PNeX parle à son interface HTTP, avec le réglage `readonly`. Le serveur refuse lui-même toute écriture, une deuxième instruction et la lecture d'une autre adresse (`url()`, `remote()`). PNeX place la requête dans une sous-requête, donc une clause `FORMAT` est refusée (D1632).
- **Trino** : PNeX parle à l'interface HTTP du coordinateur. Il contrôle d'abord que le texte est une requête, puis il la joue dans une transaction `READ ONLY`. Le champ « Base » porte `catalogue` ou `catalogue.schéma` (D1634).
- **MongoDB** : la requête est un pipeline d'agrégation en JSON, avec sa collection. PNeX accepte une liste fermée d'étapes de lecture. Il refuse `$out`, `$merge` et tout JavaScript (`$where`, `$function`, `$accumulator`), à toute profondeur (D1633).
- **Elasticsearch et OpenSearch** : la requête est une recherche en JSON, avec son index. PNeX accepte `query`, `sort` et `size`, et refuse tout script. Il appelle seulement des adresses de lecture (D1635).
- **REST** : authentification `none`, `bearer`, `header`, `basic` ou `oauth2_client_credentials`. Pagination `page`, `offset`, `cursor` ou `link`. Une étape `connector` lit par `GET` seulement. Un hôte qui change en cours de pagination est refusé (D793). En-têtes fixes non secrets : `headers`. Les appels `POST`, `PUT` et `PATCH` servent seulement l'écriture retour d'un consommateur (`ontology.md` D1069).
- **Incrémental** : `cursor` nomme une colonne ou un champ. La dernière valeur avance seulement quand l'exécution réussit (`pipeline_cursors`). Un import qui lit une Table prend la dernière ligne d'une clé comme son état le plus récent. `full_every` relance une lecture complète, qui voit les suppressions (D794). Au plafond d'octets, une lecture à curseur s'arrête par tranche au lieu d'échouer (D1090).

```mermaid
sequenceDiagram
  participant X as Système externe
  participant H as POST /api/v1/hooks/{id}
  participant B as connector_inbox
  participant I as Étape connector
  X->>H: corps JSON signé HMAC-SHA256
  H->>H: signature en temps constant
  H->>B: appel gardé
  H-->>X: 202
  I->>B: appels au-delà du dernier id lu
  I->>I: table (append), puis write objects
```

Un appel inconnu, sans secret, mal signé ou périmé reçoit le même `401 hook-signature-invalid` (D795). Un corps fait 1 Mio au plus. Une boîte garde 100 000 appels non lus sur 7 jours, sinon `503 hook-inbox-full`. Le limiteur commun compte 600 appels par minute et par adresse cliente.

Une adresse privée reste refusée, même sous la politique `lan`, sauf hôte listé pour l'org par l'admin plateforme. La boucle locale et les métadonnées cloud restent refusées même listées (Q-P2). Un fichier entre par l'envoi en parties, `pnex dataset load` ou une URL. Le stockage cloud du client viendra par un connecteur (`catalog.md` D1199, à coder).

#### Connecteurs `s3` et `syslog` (`governance.md` D1580, D1581)

Un connecteur `s3` désigne un bucket : l'hôte, le port, TLS, le bucket (champ `database`), la région, l'id de la clé (champ `username`) et la clé secrète au coffre. Il emploie des adresses de chemin seulement. Le test liste le bucket. Un connecteur `syslog` désigne un serveur syslog : l'hôte, le port (6514 par défaut) et TLS, sans secret. Le test ouvre une connexion, avec TLS. Les deux suivent la règle de sortie des autres connecteurs : l'adresse vérifiée, sans redirection ni proxy, et TLS sauf hôte listé ou serveur de développement.

#### Connecteur `git` (D1360)

Un connecteur `git` désigne un serveur git : un hôte, un port, TLS et un jeton au coffre. L'étape `connector` nomme les dépôts :

```yaml
- connector: { as: raw, name: forge, git: { repositories: [shop/api.git], refs: [main] } }
- read: { as: commits, from: raw, format: git, records: commits }
```

- Sans `refs`, PNeX lit la branche par défaut.
- Le serveur télécharge l'historique, sans le contenu des fichiers si le serveur git le permet. Il ne décode rien.
- Le worker décode le fichier sans réseau. `records` vaut `commits`, `changes` ou `files`.
- Avec `contents: true`, l'étape prend les fichiers actuels de chaque branche, sans l'historique. Le format `code` les lit : `records` vaut `files`, `symbols`, `references`, `links`, `names`, `passages` ou `contents` (chaque fichier texte entier).
- Avec `latest_tag: "v*"` à la place de `refs`, l'étape lit l'étiquette la plus récente qui correspond au motif. Les nombres du nom se comparent comme des nombres : `v1.10` suit `v1.9`.
- Si aucune branche n'a bougé, l'étape ne donne aucun fichier et les Tables restent telles quelles.
- Si une branche a bougé, l'étape relit tous ses dépôts.

Le document complet et les colonnes sont dans `code-map.md` §6.

#### Remplir une Table par deux voies (D1379)

Une forge limite les appels à son API. Deux voies remplissent donc les Tables d'un dépôt. Chaque voie est un pipeline, avec son connecteur :

- La **voie git** lit l'historique et le code en un téléchargement, par un connecteur `git`. Elle n'appelle pas l'API.
- La **voie API** lit ce que git ne contient pas, par un connecteur `rest` à curseur : demandes de fusion, revues, tickets. Elle demande seulement ce qui a changé.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  G[Serveur git] -->|si une branche a bougé| PG[Pipeline git]
  A[API de la forge] -->|changé depuis le curseur| PA[Pipeline REST]
  PG --> T[(Tables)]
  PA --> T
  T -->|question sans appel sortant| F[Flow, agent, assistant]
  A -->|un appel par passage| F
```

Un flow lit d'abord la Table. Il appelle l'API pour les seules nouveautés, une fois par passage et non une fois par objet. Un flow n'écrit pas dans une Table : la collecte reste au pipeline (D998).

| Donnée | Voie | Écriture |
|---|---|---|
| Code actuel, historique complet | git | `replace: true` et `by: repo`, un seul pipeline par Table |
| Fait qui ne change pas (commit) | git ou API | `key: [repo, sha]` |
| Objet qui change (demande de fusion) | API | `key: [project_id, iid, updated_at]`, une ligne par état |

Deux pipelines peuvent ajouter des lignes à la même Table. Le moteur les fait écrire chacun leur tour. Quatre règles gardent la Table juste :

1. Une Table qui a deux pipelines ne reçoit jamais `replace: true`. Sinon, chaque écriture efface les lignes de l'autre voie.
2. Les deux pipelines donnent les mêmes colonnes. Une étape `sql` les aligne avant `write`. Une Table garde ses colonnes, même avec `replace: true` : une colonne de plus demande une nouvelle Table.
3. `key` garde la première ligne écrite et écarte les suivantes. La clé d'un objet qui change contient donc sa date de changement. Sinon, une demande de fusion reste ouverte pour toujours dans la Table.
4. Une lecture qui recouvre une autre est sans danger : `key` écarte les lignes déjà présentes. Une reprise d'historique et une lecture récente peuvent donc se croiser.

Voici la voie API pour les demandes de fusion :

```yaml
key: shop_changes_requested
steps:
  - connector:
      as: raw
      name: forge-api
      rest:
        path: /merge_requests
        params: { scope: all, state: all, order_by: updated_at, sort: asc }
        paging: page
        page_param: page
        size_param: per_page
        page_size: 100
        columns:
          - { name: project_id, pointer: /project_id }
          - { name: iid, pointer: /iid }
          - { name: title, pointer: /title }
          - { name: state, pointer: /state }
          - { name: updated_at, pointer: /updated_at }
      cursor: { column: /updated_at, param: updated_after }
  - read: { as: rows, from: raw, format: csv }
  - write: { from: rows, table: { name: shop_merge_requests, key: [project_id, iid, updated_at] } }
```

L'état actuel d'un objet est sa dernière ligne :

```sql
SELECT project_id, iid, title, state, updated_at
FROM (
  SELECT *, row_number() OVER (PARTITION BY project_id, iid ORDER BY updated_at DESC) AS n
  FROM shop_merge_requests
) AS r
WHERE n = 1
```

- **Historique manquant** : le premier run n'a pas de curseur, donc il lit tout. Au plafond, il s'arrête par tranche et le run suivant continue (D1090). L'API doit rendre les lignes dans l'ordre du curseur (`sort: asc`).
- **Donnée absente de la Table** : la Table peut être en retard sur la forge. Une réponse vide veut dire « pas dans la Table à cette date », jamais « n'existe pas ». Le flow donne la date de la Table, ou vérifie par un appel.
- **Suppression** : un ajout ne voit pas un objet supprimé dans la forge, même avec `full_every`.
- **Historique réécrit** : avec `key`, un commit retiré d'une branche reste dans la Table. Avec `replace: true`, il disparaît.
- **Forge saturée** : sur un `429` ou une erreur `5xx`, un connecteur `rest` fait cinq essais au plus. Il suit `Retry-After`, 60 s au plus par attente. `every` sur l'étape évite d'en arriver là.
- **Dépôt qui bouge** : sans `by`, une branche qui bouge fait télécharger tous les dépôts de l'étape. Avec `replace: true` et `by: repo`, le run télécharge les seuls dépôts qui ont bougé. Il garde dans la Table les lignes des autres. `by` nomme la colonne qui porte le dépôt. Le résultat est égal à une lecture complète, même après un historique réécrit. Si le document, la liste des dépôts ou la version de PNeX change, le run relit tout. `by` demande une seule source, un connecteur `git`, et `by` ou `key` sur chaque écriture. Une ligne ne doit pas dépendre de deux dépôts : un total par auteur se calcule par dépôt.
- **Table en retard** : un horaire court (`recurrence: 15m`) réduit le retard. Un appel par passage du flow comble le reste.
- **Objet absent** : un flow demande l'objet à un pipeline d'org avec le nœud `pipeline_ask`. Ce pipeline commence par un axe `asked`, puis lit l'objet par `fetch`, car une étape `connector` ne prend pas de ligne en entrée. Un run déjà en file ou en cours refuse la demande (`pipeline-run-active`), sans compter ses lignes dans le plafond du jour.
- **Branche de version** : la colonne `branches` de `commits` nomme les branches lues qui contiennent le commit. Un correctif recopié (`cherry-pick`) a un autre `sha`, donc `branches` ne le voit pas. Cherchez alors son ticket ou la ligne `cherry picked from commit` de son message. Avec `key`, la colonne garde les branches de la première lecture : utilisez `replace: true`.

Reste à coder, chaque point est proposé :

| Manque | Effet aujourd'hui |
|---|---|
| Lecture git des seuls nouveaux commits | Un dépôt qui bouge est encore téléchargé en entier. Demander les seuls nouveaux commits oblige à garder l'historique brut entre deux runs |
| Masquer les e-mails en option | L'identité des auteurs est en clair (D1376). `pseudonym()` dans le SQL du pipeline est le seul masquage. Un réglage de l'org, avec purge, reste à écrire |
| Tags git dans l'historique | `records: commits` donne les branches qui contiennent un commit, pas les tags. Une version marquée par un tag n'est pas dans la Table |

#### Requêtes nommées sur un connecteur (D1160–D1170, D1232–D1239, D1290–D1293)

État au code : la forme YAML, les versions, les routes, le nœud de flow, l'écran et le journal sont codés. L'étape de pipeline l'est aussi.

La requête nommée (D948) s'étend à une cible externe. Le connecteur donne la connexion et ses identifiants. La requête nommée donne ce qu'on demande au connecteur.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  pack[Pack YAML] --> nq[Requête nommée]
  pack -->|crée à l'installation| cx
  org[Org] --> nq
  nq --> ver[Versions]
  nq -->|cible| tab[(Tables PNeX)]
  nq -->|cible| cx[Connecteur]
  ver -->|épinglée au deploy| node[Nœud named_request]
  ver -->|read seulement| step[Étape connector]
  ver --> test[Tester]
```

- **Sortes** : `sql` sur un connecteur `postgres`, `mysql`, `sqlserver`, `clickhouse` ou `trino`. `mongodb` sur un connecteur `mongodb`. `elasticsearch` sur un connecteur `elasticsearch`. `http` et `graphql` sur un connecteur `rest` (D1160).
- **Paramètres** : les types de D948 (`text`, `integer`, `number`, `date`, `timestamp`, `uuid`, `choice`), et `table` pour une question aux Tables (`code-map.md` D1374). Une question aux Tables accepte aussi `json` : le SQL reçoit son texte entre guillemets, par exemple une erreur trop longue pour `text`. Un paramètre s'écrit `{{nom}}`. Le modèle n'a ni boucle, ni condition, ni filtre (D1161).
- **Encodage par place** (D1162) :
  - SQL externe : le pilote lie la valeur (`$1`, `?`). Trino ne lie rien : PNeX y écrit la valeur en hexadécimal. Une valeur ne devient jamais du texte SQL.
  - URL : la valeur est encodée en pourcentage. Elle ne change jamais l'hôte.
  - Corps JSON et variables GraphQL : la valeur typée remplace le jeton entier. Un jeton au milieu d'une chaîne est refusé à l'enregistrement.
- **Versions** : chaque enregistrement crée une version, comme une fonction (D497). Un flow épingle sa version au deploy. Une requête d'un pack suit la version du pack (D1163).
- **Écriture** : la requête déclare `mode: read` ou `mode: write`. Le compte ou le jeton du connecteur porte les droits chez le tiers, pas PNeX. `read` ouvre une session SQL en lecture seule, un `GET` ou une `query` GraphQL. `write` ouvre une session en écriture, un `POST`, `PUT`, `PATCH` ou `DELETE`, ou une `mutation` GraphQL. Un `POST` peut être déclaré `read` par son auteur, s'il ne modifie rien (`connector-catalog.md` D1286). Un pipeline joue seulement `read` (D791, D1164).
- **Dans un flow** : le nœud `named_request` joue une requête enregistrée, ou une requête écrite à la main dans le nœud, de même forme, gardée dans la version du flow. Les valeurs viennent du message (`$msg.<chemin>`, comme `ontology_query`). La sortie fait 500 lignes et 1 Mio au plus. Une grosse lecture reste un pipeline (D998, D1165).
- **Droits** : `named-requests:run` (membre) joue une requête qui lit. `named-requests:write` (admin) enregistre ou modifie une requête, et joue une requête qui écrit chez le tiers. Un admin donne ce droit à une personne par l'IAM, sans lui donner les connecteurs (D1167, D1239).
- **Un seul nœud HTTP** : `named_request` remplace `http_fetch`, sans compatibilité ni conversion (D1168, D1237).
- **Écrite à la main** : un membre écrit sa requête dans le nœud, sans admin ni pack. Elle porte alors une `url` et son authentification, ses secrets au coffre. Citer un connecteur de l'org dans une requête écrite à la main demande `named-requests:write`, car le compte du connecteur agit (D1237, D1239).
- **Journal** : chaque appel vers un système externe laisse une ligne, quel que soit le chemin. Personne ne peut le couper (D1238). La ligne garde l'id de la requête et sa collection. Le journal se filtre par période, appelant, connecteur, collection, requête, action et résultat (D1293).
- **Requête d'un pack** : elle suit la version du pack, et l'org ne la modifie pas. Une org peut la copier en requête d'org, puis modifier sa copie (D1169).
- **Connecteur prêt à l'emploi** : le YAML d'un pack porte une section `connectors:`, à côté de `queries:`. La mise en service suit le premier diagramme ci-dessous. Une montée de version du pack n'écrase jamais ce connecteur (D1232).
- **Collection** : chaque requête d'org est dans une collection d'org, et une seule. Les requêtes d'un pack forment la collection du pack, dont l'id est la clé du pack. Une collection d'org peut être vide et porter des étiquettes (D1290).
  - Une requête enregistrée sans collection va dans la collection qui porte le nom de son connecteur, ou `Tables`. PNeX crée cette collection si elle manque.
  - La copie d'une requête de pack va dans la collection d'org qui porte le nom du pack, sauf si la copie en nomme une autre.
  - Une collection se supprime seulement vide : ni requête, ni connecteur (409 `named-request-collection-not-empty`).
- **Dossier** : `folder` range une requête dans sa collection, pour l'affichage seulement (`v4/CI`). Un flow cite l'id et la version de la requête, jamais son dossier (D1233).
- **Connecteur d'une collection** : un connecteur sert une collection, ou aucune (`collection`). Plusieurs connecteurs servent la même collection : une instance par serveur du même service (D1292).
- **Instance choisie dans le nœud** : le nœud `named_request` garde le connecteur de la requête, ou choisit un autre connecteur de l'org, ou une adresse à lui (`url` et authentification, secrets au coffre). Sur les Tables, aucun choix n'existe (D1291).
- **Version de l'API** : chaque version de l'API du tiers a son dossier et ses requêtes. Le chemin de la requête porte cette version, pas `base_path`. Deux versions vivent ainsi sur un seul connecteur.
- **Pagination** : une requête `http` ou `graphql` en `read` reprend la pagination de l'étape `connector` (`none`, `page`, `offset`, `cursor`, `link`). Le connecteur peut porter une pagination par défaut. `page_size` et `max_pages` acceptent un paramètre de la requête (D1234).
- **Résultat coupé** : le nœud rend des pages entières et dit s'il en reste (D1235). Le second diagramme ci-dessous montre la reprise.
- **Pipeline** : une étape `connector` cite une requête nommée `read` à version épinglée, ou garde sa requête en dur (D1170).
- **Écran** : l'entrée « Requêtes nommées » du groupe Automatisation, à côté de Fonctions, car les flows et les pipelines s'en servent (choix de Shan, 2026-12-11). Trois onglets (choix de Shan, 2026-12-15, maquette https://claude.ai/artifact/HjXAyGCsHeuGpDfvTAy6mD) :
  - Collections : la liste des collections. Une collection ouverte montre ses requêtes, et la requête choisie s'ouvre dans le panneau de droite.
  - Connecteurs : les mêmes connecteurs que la page Pipelines, avec la collection que chacun sert.
  - Appels sortants : le journal et ses filtres. Le panneau d'un appel ouvre la requête, ou filtre sur la même requête, le même flow ou le même connecteur.
- **Choix dans le nœud** : une recherche dans le panneau du nœud, sans fenêtre. Elle montre d'abord les collections. Un texte cherche dans toutes les requêtes, sans tenir compte des accents.
- **Tester** : un bouton de l'éditeur de requête joue la requête par le même chemin que le nœud, avec les mêmes plafonds. Il montre le résultat, le statut et la durée. Une requête `write` SQL tourne dans une transaction annulée et montre les lignes touchées. Une requête `write` HTTP demande une confirmation, car l'appel part chez le tiers (D1166).

Mise en service d'un connecteur livré par un pack (D1232) :

```mermaid
sequenceDiagram
  actor A as Admin de l'org
  participant P as PNeX
  participant C as Coffre
  participant T as Service tiers
  A->>P: installe le pack
  P->>P: connecteur du même nom ?
  alt absent
    P->>P: crée le connecteur, sans secret
  else présent
    P->>P: garde celui de l'org
  end
  A->>P: change l'hôte si besoin, pose le secret
  P->>C: garde le secret
  A->>P: Tester une requête du pack
  P->>T: appel authentifié
  T-->>P: réponse
  P-->>A: lignes, statut, durée
```

Lecture paginée dans un flow, puis reprise (D1234, D1235) :

```mermaid
sequenceDiagram
  participant F as Nœud named_request
  participant B as Backend
  participant T as Service tiers
  F->>B: requête, version, valeurs
  loop jusqu'à la dernière page, max_pages ou le plafond
    B->>T: page suivante
    T-->>B: lignes
  end
  B-->>F: rows, truncated, next
  opt truncated vaut true
    F->>B: même requête, after = next
    B->>B: vérifie l'hôte de la suite
    B->>T: page suivante
  end
```

**Danger :** donnez au connecteur un compte qui a seulement les droits utiles. Une requête `write` agit avec tous les droits de ce compte chez le tiers.

**Attention :** l'annulation d'un test SQL n'annule pas l'effet externe d'un trigger ni l'avance d'une séquence chez le tiers.

## 4. Exigences

Les exigences de sécurité des connecteurs restent dans la grille de `pipelines.md` §4.2 : exigences 2 à 5, 11 et 13 à 21.

## 5. Décisions

### D791 — Un cadre, quatre sortes, lecture seule
`postgres`, `mysql`, `rest`, `webhook`. Levée en partie par D1069 (`ontology.md`, 2026-12-04) : un connecteur `rest` écrit chez le tiers, seulement après une proposition acceptée. Une écriture retour SQL ouvrira une session en écriture, pour elle seule. Le pipeline garde sa session en lecture seule.

### D792 — MySQL sous TLS seulement
TLS obligatoire. L'exception `RUSTSEC-2023-0071` de `deny.toml` porte ce motif.

### D793 — REST générique déclaratif
Authentification, pagination et colonnes en YAML. Aucun connecteur par éditeur dans le code. Un pack peut livrer le YAML d'un éditeur précis (`catalog.md` D1195). Les appels d'écriture d'Odoo (`POST /json/2/<modèle>/<méthode>`) se déclarent aussi, dans le mapping d'un consommateur (D1069).

### D794 — Incrémental par colonne curseur
Curseur avancé après le commit. `full_every` relance une lecture complète.

### D795 — Webhooks entrants vers une table
HMAC-SHA256, boîte `connector_inbox`, `202` immédiat, lecture par l'import du connecteur. PNeX génère le secret, ou l'utilisateur colle celui que le service impose (choix de Shan, 2026-11-20). Un webhook d'événements peut additionner à la réception au lieu de garder ses appels (`live-monitoring.md` D1393).

### D796 — Pas de stockage cloud externe (levée)
Levée par `catalog.md` D1199 (choix de Shan, 2026-12-12) : un connecteur lit et écrit un compartiment du client. Tant que le lot DC1 n'est pas codé, seul le S3 de PNeX est lu. Une écriture retour vers un S3 externe (un `PUT` d'objet après une acceptation) n'est pas un stockage : `ontology.md` D1069 la permet (choix de Shan, 2026-12-04).

### D797 — Hors OP2 (levée)
Écriture retour : forme dans `ontology.md` D1069. Levée pour le reste par `catalog.md` (choix de Shan, 2026-12-12) : tables virtuelles (D1196), réplication logique (D1200), Elasticsearch, SFTP et OAuth2 avec consentement (D1199). Rien n'est codé.

### D1160 — Une requête nommée peut viser un connecteur
Choix de Shan (2026-12-11). La requête nommée (D948) garde sa forme et gagne une cible : les Tables PNeX ou un connecteur. Sortes `sql`, `http`, `graphql`. Une org peut écrire ses requêtes, un pack peut en livrer. Pas de second objet « requête » à côté de D948 (audit C1–C6).

### D1161 — Paramètres typés, modèle sans logique
Choix de Shan (2026-12-11). Les types de D948. Un jeton `{{nom}}` par valeur. Pas de boucle, de condition ni de filtre minijinja : une requête reste lisible et testable.

### D1162 — Une valeur est encodée selon sa place
Choix de Shan (2026-12-11). SQL externe : paramètre lié par le pilote, jamais un littéral (la règle de D948 vaut pour DataFusion seulement). URL : encodage en pourcentage. JSON : la valeur typée remplace le jeton entier.

### D1163 — Requête versionnée, épinglée au deploy
Choix de Shan (2026-12-11). Même cycle qu'une fonction (D497) : une version par enregistrement avec sa provenance (`ontology.md` D1066), la version épinglée au deploy, `named_request_unresolved` si elle manque.

### D1164 — Les droits d'écriture viennent du compte du connecteur
Choix de Shan (2026-12-11). Une requête déclare `read` ou `write`. PNeX ne filtre pas les méthodes : le compte ou le jeton du connecteur porte les droits chez le tiers. Un pipeline joue seulement `read` (D791). L'écriture retour d'une proposition acceptée reste D1069.

### D1165 — Nœud `named_request` : enregistrée ou en direct
Choix de Shan (2026-12-11). Un flow joue une version enregistrée, ou une requête en direct gardée dans sa version. Plafonds de petite donnée (D998).

### D1166 — Tester, visible et gardé
Choix de Shan (2026-12-11) : un bouton visible, pas un banc caché. Même chemin, même egress et mêmes plafonds que le nœud. Un test `write` SQL est annulé. Un test `write` HTTP demande une confirmation.

### D1167 — Jouer une requête : `named-requests:run`, niveau membre
Choix de Shan (2026-12-11). Un membre joue une requête nommée déjà enregistrée. Écrire ou modifier une requête sur un connecteur demande `named-requests:write` (admin, D1239). Le connecteur et son compte restent sous le contrôle de l'admin.

### D1168 — `named_request` en direct remplace `http_fetch`
Choix de Shan (2026-12-11) : casser pour harmoniser. Un seul nœud HTTP, un seul chemin d'egress. Les flows existants cassent : ni conversion ni compatibilité (choix de Shan, 2026-12-13).

### D1169 — Requête d'un pack : lecture, puis copie
Choix de Shan (2026-12-11). La requête d'un pack suit la version du pack et reste en lecture. Une org la copie en requête d'org pour la modifier.

### D1170 — Étape `connector` : requête citée ou en dur
Choix de Shan (2026-12-11). Une étape `connector` cite une requête nommée `read` à version épinglée, ou garde sa requête en dur, comme le nœud de flow.

### D1232 — Un pack livre le connecteur avec ses requêtes
Choix de Shan (2026-12-13) : tout se déclare en YAML dans un pack, sans nouveau concept. `connectors:` a les champs d'un connecteur (D791), sans secret. Même règle que les flows et les fonctions d'un pack (D316) : créé à l'installation si l'org n'en a pas de ce nom. Comme pour un agent de pack (D1149), la personne qui installe doit avoir le droit de le créer (`connectors:write`).

### D1233 — Dossier de requêtes, pour l'affichage seulement
Choix de Shan (2026-12-13). `folder` est un chemin texte. L'arbre s'en déduit, sans table, sans droit et sans héritage. Les étiquettes (D218) restent un classement libre.

### D1234 — Une seule pagination, réglable par paramètre
Choix de Shan (2026-12-13). Les champs de `RestQuery` (D793) servent au pipeline et à la requête nommée. Un paramètre peut avoir une valeur par défaut (`default`).

### D1235 — Un résultat coupé se voit et se reprend
Choix de Shan (2026-12-13). Le nœud rend `truncated` et `next`, et ne coupe jamais une page. Un pipeline garde son erreur `connector-rest-page-limit`.

### D1236 — Un service externe passe par les requêtes nommées du catalogue
Choix de Shan (2026-12-13), amendé le 2026-12-18. Une API du catalogue (`connector-catalog.md` D1324) n'a pas de pack : le catalogue livre seul son connecteur et ses requêtes. Le pack `gitlab.yaml` est supprimé pour cette raison. La règle est dans `connector-catalog.md` §4, exigences 11 et 12. Un service absent du catalogue garde son propre pack. Un pack métier le cite par `requires:`. Deux métiers partagent ainsi un connecteur.

### D1237 — Requête nommée obligatoire, et libre à écrire
Choix de Shan (2026-12-13). Un flow appelle un système externe seulement par `named_request`. L'obligation sert le suivi. Elle ne bloque personne : un membre écrit sa requête à la main dans le nœud, avec une `url` et ses propres secrets. Ce mode garde trois usages de l'ancien nœud : proxy sortant, réponse en texte, adresse du réseau local sous la politique d'egress. Il tient les plafonds d'un flow (500 lignes, 1 Mio, 60 s). Un message ne donne jamais l'adresse entière, seulement des valeurs.

### D1238 — Journal des appels externes
Choix de Shan (2026-12-13). `named_request`, Tester, l'étape `connector` et l'écriture retour écrivent une ligne par appel : date, origine (flow, pipeline ou personne), système, requête et version, `read` ou `write`, méthode, statut, durée, nombre de lignes. Le journal ne garde jamais une valeur de paramètre, une ligne reçue, un secret ni une URL complète. L'hôte et le nom de la requête suffisent (R4, R16).

### D1239 — `named-requests:write`, un droit à part
Choix de Shan (2026-12-13) : un droit IAM pour la personne qui lit et qui écrit. `named-requests:run` joue les lectures. `named-requests:write` enregistre une requête et joue celles qui écrivent chez le tiers. Il remplace `connectors:use` pour les requêtes nommées (D1167). Le nom public est « named request », car `query` évoque seulement le SQL. Les sortes restent `sql`, `http` et `graphql`.

### D1290 — Collection de requêtes
Une requête d'org est dans une seule collection d'org. Les requêtes d'un pack forment la collection du pack. La collection remplace le premier niveau du dossier. La migration a converti ce niveau, sinon le connecteur, sinon `Tables`.

### D1291 — Le nœud choisit l'instance
Le nœud `named_request` garde le connecteur de la requête, en choisit un autre, ou donne une adresse à lui. Le choix est dans la version du flow, et le deploy le vérifie (`named_request_invalid`).

### D1292 — Un connecteur sert une collection
`connectors.collection` vaut l'id d'une collection d'org, la clé d'un pack installé, ou rien. Un connecteur livré par un pack sert la collection du pack.

### D1293 — Filtres du journal des appels
La ligne du journal garde la requête et sa collection. `GET /external-calls` filtre par appelant, connecteur, collection, requête, action, résultat et période.

### D1631 — SQL Server : un `SELECT` contrôlé, puis annulé
Choix de Shan (2027-01-01) pour les bases : SQL Server, puis ClickHouse, puis MongoDB, puis toute base qui a une image locale de test. Client : `tiberius`, avec rustls et sans OpenSSL. TLS est obligatoire, sinon le mot de passe est lisible.

Une transaction annulée ne suffit pas : un `COMMIT` dans le texte y échappe. Un analyseur SQL complet ne suffit pas non plus : il lit `select 1 commit` comme un alias. PNeX cherche donc les mots réservés (`pnex_core::named_query::tsql`). Un mot réservé ne peut pas être un nom nu, donc une lecture correcte n'est pas refusée. `OPENQUERY`, `OPENROWSET` et `OPENDATASOURCE` sont refusés, car ils envoient un texte à un autre serveur. `NEXT VALUE FOR` est refusé, car aucune annulation ne rend une valeur de séquence.

**Attention :** donnez au connecteur un compte qui lit seulement. Une fonction du serveur peut avoir un effet que PNeX ne voit pas.

### D1632 — ClickHouse par son interface HTTP
Choix de Shan (2027-01-01) pour la base. Aucun client nouveau : l'interface HTTP rend une ligne JSON par ligne, et garde les chiffres d'un grand entier. Une date avec heure sort en UTC. Le certificat TLS est vérifié, à la différence des autres bases (SEC-64). Si le serveur échoue après les premières lignes, la lecture échoue : PNeX ne garde jamais une Table incomplète.

ClickHouse n'a pas de transaction. Tester une écriture est donc refusé avec `named-request-no-undo`. Un flow la joue.

### D1633 — MongoDB par un pipeline d'agrégation JSON
Choix de Shan (2027-01-02) : un pipeline JSON, en lecture seule. Un formulaire ne sait ni grouper ni joindre.

- **Texte** : PNeX garde le pipeline comme un texte. L'ordre des clés a un sens (`$sort` sur deux champs), et `jsonb` le perd.
- **Valeurs** : `"{{nom}}"` prend tout un texte. Une valeur ne devient jamais une étape, un opérateur ni un champ. Hors d'une condition, PNeX met sous `$literal` un texte qui commence par `$`. Un paramètre `json` qui contient un opérateur est refusé.
- **Valeur facultative absente** : sa condition disparaît, comme un paramètre d'URL. La requête lit alors plus de documents.
- **Types** : un `timestamp` et une `date` deviennent une date MongoDB, un `uuid` un UUID binaire. `{"$oid": "{{id}}"}` donne un identifiant. Le curseur d'un pipeline dit son type de la même manière : `{"$date": "{{cursor}}"}`.
- **Colonnes** : un pipeline exige `columns`, car une Table garde les mêmes colonnes. `customer.name` lit un champ imbriqué. Une liste reste en JSON dans sa cellule.
- **Réseau** : le pilote officiel résout les noms et suit un replica set. Il ne reçoit donc jamais le réseau. Il parle à une socket locale, et PNeX relie cette socket à la seule adresse contrôlée. PNeX vérifie le certificat TLS avec le nom du serveur.
- **Compte** : PNeX le cherche dans `admin`, puis dans la base lue.

**Attention :** donnez au connecteur un compte qui lit seulement (`read`).

### D1634 — Trino par son interface HTTP
Lot pris dans le choix de Shan pour D1631 (toute base qui a une image locale de test). Un seul connecteur lit toutes les sources reliées au cluster : Hive, Iceberg, Delta Lake, bases SQL. Aucun client nouveau.

- **Lecture seule** : la transaction `READ ONLY` refuse toute écriture dans une source. Elle la refuse aussi dans le texte qu'une fonction `query()` envoie à un PostgreSQL. Elle laisse pourtant passer `DROP CATALOG` sur un serveur à catalogues dynamiques (essai réel du 2027-01-02). PNeX joue donc d'abord `SELECT * FROM (<texte>) q LIMIT 0`, qui n'accepte qu'une requête.
- **Curseur** : Trino ne compare pas un texte à une date ni à un nombre. Ce premier appel donne le type de la colonne du curseur, et PNeX écrit la valeur avec ce type.
- **Ordre** : Trino perd l'ordre d'une sous-requête. Sans curseur, PNeX joue donc le texte tel qu'il est écrit.
- **Réseau** : le serveur donne l'adresse de chaque page. PNeX en garde seulement le chemin, et reste sur l'adresse contrôlée (R8). PNeX vérifie le certificat TLS.
- **Dates** : une date avec fuseau sort en UTC, avec tous ses chiffres.
- **Écriture** : la plupart des sources écrivent seulement hors d'une transaction. Tester une écriture est donc refusé avec `named-request-no-undo`. Un flow la joue.

**Attention :** donnez au connecteur un compte qui lit seulement. Une source autre que PostgreSQL peut exécuter une écriture reçue par `query()`.

### D1635 — Elasticsearch et OpenSearch par une recherche JSON
Choix de Shan (2027-01-02) : la recherche JSON, pas le SQL. Essai réel sur Elasticsearch 9.2 et OpenSearch 3.10 : le SQL d'OpenSearch perd des lignes sans erreur, et celui d'Elasticsearch refuse un champ qui contient une liste. Une seule sorte, `elasticsearch`, sert les deux serveurs. Aucun client nouveau.

- **Lecture complète** : PNeX ouvre une vue fixe de l'index (« point in time »), puis lit page par page. Si une partie de l'index échoue, la lecture échoue.
- **Ordre des pages** : PNeX ajoute `_shard_doc` et `_index` au tri. Sans `_index`, OpenSearch perd des lignes quand une recherche lit plusieurs index (39 sur 2 100 à l'essai).
- **Valeurs** : `"{{nom}}"` prend tout un texte. Une valeur ne devient jamais une clause ni un champ. Un paramètre `json` donne une valeur ou une liste de valeurs, jamais un objet.
- **Valeur facultative absente** : sa condition disparaît. La requête lit alors plus de documents.
- **Colonnes** : PNeX demande d'abord le type de chaque champ. Une date sort en UTC avec tous ses chiffres. Un objet ou une liste reste en JSON dans sa cellule. Un champ sous un objet `nested` est refusé, car Elasticsearch ne le rend pas à sa place.
- **Tri** : chaque objet de `sort` porte un seul champ. Avec deux champs, leur ordre se perd.
- **Curseur** : il donne seul l'ordre, donc `sort` et `size` sont refusés avec lui. Un document sans ce champ n'est pas lu.
- **Compte** : un utilisateur et son mot de passe, ou une clé d'API si l'utilisateur est vide.
- **TLS** : PNeX vérifie le certificat. Un cluster avec le certificat qu'il a créé lui-même est donc refusé.

**Attention :** donnez au connecteur un compte qui lit seulement les index utiles.

## 6. Interfaces

Les routes des connecteurs sont dans `pipelines.md` §6.2.

### 6.5 Requêtes nommées sur un connecteur (D1160–D1170, D1232–D1239, D1290–D1293)

Forme d'une requête, dans un pack (`queries:`) ou dans le corps d'une route d'org. Les champs de D948 restent. `connector`, `kind`, `mode` et `request` sont nouveaux. Sans `connector`, la requête vise les Tables PNeX, comme aujourd'hui.

```yaml
queries:
  - key: open_orders
    name: Open orders of a customer
    names: {fr: "Commandes ouvertes d'un client"}
    connector: erp            # connector name, never a vault key
    kind: sql                 # sql | http | graphql
    mode: read                # read | write (D1164)
    params:
      - { name: customer, type: text }
      - { name: since, type: date, optional: true }
    sql: >-
      SELECT id, total, status FROM orders
      WHERE customer_ref = {{customer}} AND created_at >= {{since}}
  - key: ticket_create
    name: Create a ticket
    connector: helpdesk
    kind: http
    mode: write
    params:
      - { name: title, type: text }
      - { name: priority, type: choice, values: [low, high] }
    request:
      method: post            # get | post | put | patch | delete
      path: /api/tickets      # appended to the connector base URL
      query: {}
      headers: {}             # non-secret headers only
      body: {title: "{{title}}", priority: "{{priority}}"}
  - key: repo_issues
    name: Open issues of a repository
    connector: forge
    kind: graphql
    mode: read
    params:
      - { name: repo, type: text }
    graphql:
      path: /graphql          # optional, appended to the connector base URL
      query: "query($repo: String!) { repository(name: $repo) { issues(states: OPEN, first: 50) { nodes { title } } } }"
      variables: {repo: "{{repo}}"}
```

Règles de forme :

- `sql` sert la sorte `sql`, `request` la sorte `http`, `graphql` la sorte `graphql`. Un autre champ est refusé.
- La méthode `get` et une `query` GraphQL exigent `mode: read`. Une autre méthode et une `mutation` exigent `mode: write`.
- `path` commence par `/`. Il ne contient ni schéma, ni hôte, ni segment `.` ou `..` (`pipelines.md` §4.2, exigence 4). Une valeur vide, `.` ou `..` y est refusée.
- Un `{{nom}}` est refusé dans `headers` et dans le texte d'une `query` GraphQL : ses valeurs passent par `variables`.
- Chaque valeur de `query` accepte un `{{nom}}`, seul ou dans un texte plus long. La valeur est encodée : elle n'ajoute jamais un autre paramètre d'URL.
- Un paramètre facultatif absent retire le paramètre d'URL qui le cite. Dans un corps JSON, il vaut `null`.
- Dans `body` et `variables`, une valeur JSON qui vaut exactement `"{{nom}}"` reçoit la valeur typée. Un jeton dans une chaîne plus longue est refusé.
- Une requête `sql` en `write` commence par `INSERT`, `UPDATE`, `DELETE`, `MERGE`, `REPLACE`, `WITH` ou `SELECT`. Un ordre DDL valide sa transaction seul sur certains serveurs, et Tester ne pourrait pas l'annuler.
- Chaque refus de forme est une erreur de champ (`field-invalid`), avec le champ et un jeton (`required`, `invalid`, `not_allowed`, `mismatch`, `token_in_string`).
- Une requête d'org vise un connecteur de l'org, de la bonne sorte, ou les Tables de l'org (`connector` absent, D1240). Sur les Tables, `kind` vaut `sql` et `mode` vaut `read`.

Connecteur et requêtes paginées dans un même pack (D1232–D1234). Le corps d'une route d'org garde la même forme de requête.

```yaml
key: forge
name: Forge
version: 1.0.0
connectors:
  - name: forge
    kind: rest
    host: forge.example.com   # the org changes it for its own server
    port: 443
    rest:
      base_path: /api
      auth: header            # the secret stays in the vault
      header_name: PRIVATE-TOKEN
      paging: {paging: link, size_param: per_page, page_size: 50}
queries:
  - key: v4_pipelines
    name: List pipelines
    names: {fr: Lister les pipelines}
    folder: Forge/v4/CI
    connector: forge
    kind: http
    mode: read
    params:
      - { name: project, type: text }
      - { name: status, type: choice, values: [running, success, failed], optional: true }
      - { name: since, type: date, default: "2026-01-01" }
      - { name: size, type: integer, default: 50 }
      - { name: pages, type: integer, default: 5 }
    request:
      method: get
      path: /v4/projects/{{project}}/pipelines
      query:                  # every URL parameter takes a variable
        status: "{{status}}"  # left out of the URL when not given
        updated_after: "{{since}}T00:00:00Z"
        order_by: updated_at
    paging: {paging: link, size_param: per_page, page_size: "{{size}}", max_pages: "{{pages}}"}
```

- `paging` d'une requête remplace en entier celui du connecteur. Les champs sont ceux de `RestQuery` : `paging`, `page_param`, `size_param`, `page_size`, `cursor_pointer`, `cursor_param`, `max_pages`.
- `records` est un pointeur JSON vers le tableau des lignes (`/data/items`). Vide, le corps entier est le tableau. Il sert les sortes `http` et `graphql`.
- `paging` est refusé sur une requête `write` : chaque page répéterait l'écriture.
- En `graphql`, `cursor_param` nomme une variable de la requête, et seuls `none` et `cursor` sont admis. Une page vide n'arrête pas la lecture : certains services filtrent après la pagination. La lecture s'arrête sans curseur, sur un curseur déjà vu, ou à `max_pages`.
- En `sql`, la requête écrit `LIMIT {{size}} OFFSET {{start}}`. `paging` est refusé.
- `folder` a 5 niveaux et 200 caractères au plus, séparés par `/`. Il est facultatif.
- `default` a le type de son paramètre. `optional` et `default` ensemble sont refusés.
- Un connecteur de pack qui porte un secret est refusé au chargement du pack.
- Si l'org n'a plus de connecteur du nom cité, la requête rend `named-request-connector-missing`.

Routes (même cycle que `/functions`, D497) :

| Route | Effet | Permission |
|---|---|---|
| `GET /api/v1/named-requests` | Requêtes sur un connecteur, de l'org et des packs installés (`Paginated<QueryView>`) | `named-requests:run` |
| `POST /api/v1/named-requests` | Crée une requête d'org, version 1 | `named-requests:write` |
| `GET /api/v1/named-requests/{request}` | Une requête, sa dernière version | `named-requests:run` |
| `PUT /api/v1/named-requests/{request}` | Nouvelle version (`expected_version`) | `named-requests:write` |
| `DELETE /api/v1/named-requests/{request}` | Supprime une requête qu'aucun flow déployé n'épingle (409 `named-request-in-use`, avec le nœud) | `named-requests:delete` (admin) |
| `GET /api/v1/named-requests/{request}/versions` | Versions | `named-requests:run` |
| `PATCH /api/v1/named-requests/{request}` | Change le dossier, sans nouvelle version (D1233) | `named-requests:write` |
| `POST /api/v1/named-requests/copy` | Copie une requête de pack en requête d'org (D1169) | `named-requests:write` |
| `POST /api/v1/named-requests/{request}/test` | Tester : joue une version avec des valeurs, rend lignes, statut, durée (D1166) | `named-requests:run` |
| `GET /api/v1/named-request-collections` | Collections de l'org, puis une par pack installé qui livre des requêtes, avec leurs comptes (`search`) | `named-requests:run` |
| `POST /api/v1/named-request-collections` | Crée une collection d'org (409 `named-request-collection-name-taken`) | `named-requests:write` |
| `PATCH /api/v1/named-request-collections/{collection}` | Renomme une collection d'org, ou change sa description | `named-requests:write` |
| `DELETE /api/v1/named-request-collections/{collection}` | Supprime une collection vide (409 `named-request-collection-not-empty`) | `named-requests:delete` (admin) |
| `GET /api/v1/external-calls` | Journal des appels externes, du plus récent au plus ancien (`Paginated`, filtres `writes`, `system`, `source`, `collection`, `request`, `failed`, `from`, `to`) | `external-calls:read` (admin) |
| `POST /internal/flow/named-request` | Appel du nœud `named_request` par le runtime, jeton machine | `Machine` |

- Le runtime des flows ne reçoit jamais un identifiant de connecteur. Le nœud appelle le backend, qui joue la requête et rend le résultat.
- Le backend revérifie `named-requests:run` sur l'auteur de la version du flow à chaque appel.
- MCP : `GET` exposés. `POST /named-requests/{request}/test` est `EXCLUDED` (sortant). Les écritures sont `EXCLUDED`.
- L'id d'une requête d'org est un UUID. Celui d'une requête de pack est `<pack>.<clé>` (`forge.v4_pipelines`), sans version : elle suit son pack.
- Codes : `named-request-not-found`, `named-request-name-taken`, `named-request-version-conflict`, `named-request-connector-missing`, `named-request-page-too-large`, `named-request-no-undo`, `named-request-in-use`. Au deploy : `named_request_unset`, `named_request_invalid`, `named_request_unresolved`.
- Tester une écriture `http` ou `graphql` exige `confirm: true`.
- Tester une écriture SQL l'annule par `ROLLBACK`. Une table MySQL sans transaction (MyISAM) garde l'écriture : PNeX ne peut pas l'annuler.
- Une écriture SQL Server qui contient `COMMIT`, `ROLLBACK` ou `TRANSACTION` est refusée : la transaction appartient à PNeX. `OUTPUT` ne rend pas ses lignes, seulement leur nombre.
- Une lecture SQL Server avec un curseur ne commence pas par `WITH`, car PNeX la place dans une sous-requête triée.
- Un appel dure 60 s au plus. Après 30 s, aucune page nouvelle n'est demandée : le résultat est coupé, avec sa suite.

Étape d'un pipeline qui cite une requête enregistrée (D1170) :

```yaml
- connector:
    as: raw
    name: erp                 # the connector of the request, checked when it runs
    request: {id: "…", version: 3, params: {customer: C42}}
    cursor: {column: updated_at, start: "1970-01-01"}
```

- L'étape lit avec les plafonds d'un pipeline, pas ceux d'un flow. Seule une requête `read` est admise.
- `version` est obligatoire pour une requête d'org, et interdite pour une requête de pack.
- Avec un curseur SQL, le paramètre `cursor` de la requête reçoit la valeur gardée. Il a un `default`, pour que Tester marche.
- Un curseur est refusé sur une requête `graphql`.
- Une requête citée par un pipeline ne se supprime pas.

Journal (D1238) :

- Une ligne s'ouvre avant l'appel et se ferme après. Une ligne sans durée est un appel coupé par un arrêt du serveur.
- `source` vaut `flow:<id>@<version>:<nœud>`, `pipeline:<…>`, `user:<id>` ou `write_back:<…>`.
- Le serveur garde une ligne 90 jours.

Configuration du nœud `named_request` :

```json
{"saved": {"id": "…", "version": 3},
 "params": {"customer": "$msg.payload.customer", "since": "$today-30"},
 "output": "array",
 "on_error": "reject"}
```

Sortie d'une lecture paginée : `{"rows": […], "truncated": true, "next": "…"}`. `next` est opaque : le serveur le chiffre avec la clé de l'org, et le lie à la requête et à ses valeurs. Une suite écrite à la main, ou rejouée avec d'autres valeurs, est refusée. Le champ `after` du nœud le reçoit (`"after": "$msg.next"`). Le backend vérifie que la page reprise reste sur l'hôte du connecteur, car `next` passe par le message d'un flow. Une première page qui dépasse seule le plafond du nœud rend `named-request-page-too-large`.

Écrite à la main, `saved` est remplacé par `inline: {target, definition}`. `definition` a la forme YAML ci-dessus, sans `key` ni `name`. `target` porte `url`, `auth` et `proxy`. Il remplace `connector` (D1237). Les valeurs suivent la syntaxe de `ontology_query` (`$msg.<chemin>`, `$today`, `$now`).

## 7. Reste à faire

**Requêtes nommées sur un connecteur (§3.10, D1160–D1170, D1232–D1239), codées :**

- Q-NQ1 à Q-NQ4 : tranchées par Shan le 2026-12-11 (D1167–D1170). Interfaces : §6.5.
- Q-NQ5 : tranchée par Shan le 2026-12-13 (D1236).
- Une étape `connector` de pipeline exige encore le connecteur que la requête nomme. Elle ne peut pas choisir une autre instance (D1291 vaut pour le nœud seul). L'étape doit recevoir le même choix (Q-NQ6, choix de Shan, 2026-12-31). Ce lot reste à coder.
- La migration inverse de D1290 remet la collection en tête du dossier. Une requête sans dossier y reçoit le nom de sa collection.

**Connecteurs :**

- Oracle attend un client Rust fiable. `oracle-rs` 0.1.7 a échoué le 2027-01-02 face à un vrai serveur. Il rend 100 lignes sur 100 000 sans erreur, et il perd la connexion sur une table absente. Les autres clients exigent la bibliothèque native d'Oracle.
- Snowflake et BigQuery attendent un compte réel de test. Liste complète des bases possibles : ci-dessous.
- TLS sans vérification du certificat (SEC-64) : `sslrootcert` par connecteur à la première demande.
- Jeton OAuth2 non rafraîchi pendant un run. Erreur de statut REST sans le code HTTP dans `args`.

**Bases de données possibles :**

Cette liste compare PNeX à Apache Superset, lu à la source le 2027-01-02 (dossier `superset/db_engine_specs`). PNeX lit déjà PostgreSQL, MySQL, SQL Server, ClickHouse, Trino, MongoDB, Elasticsearch et OpenSearch. Le connecteur `postgres` lit aussi TimescaleDB et CockroachDB, et le connecteur `mysql` lit MariaDB (essais réels du 2027-01-02, test `a_compatible_database_is_read_as_postgresql`). RisingWave est refusé à la connexion, car il n'a pas de session en lecture seule. Les clients Rust viennent de crates.io, à la même date. Aucun n'est essayé, sauf celui d'Oracle.

| Rang | Bases | Accès possible depuis Rust | Essai en local |
|---|---|---|---|
| 1. Protocole déjà parlé, à essayer avant tout code | Protocole PostgreSQL : YugabyteDB, Aurora PostgreSQL, Greenplum, Redshift, Hologres, Materialize, Denodo. Protocole MySQL : Aurora MySQL, SingleStore, StarRocks, Doris, OceanBase. Protocole SQL Server : Azure Synapse | Connecteurs `postgres`, `mysql` et `sqlserver` actuels. Le connecteur `mysql` exige TLS, que StarRocks et Doris n'activent pas d'office | Oui, sauf les services de cloud, Hologres et Denodo |
| 2. Un connecteur, plusieurs sources | Presto | Protocole de Trino, avec d'autres noms d'en-têtes | Oui |
| 2. Un connecteur, plusieurs sources | Dremio, Apache DataFusion, Arc, par Arrow Flight SQL | `arrow-flight` 60 (Apache-2.0) | Oui |
| 3. Entrepôts de cloud | Snowflake | `snowflake-connector-rs` 1.3 (MIT) | Non, compte réel |
| 3. Entrepôts de cloud | BigQuery | `google-cloud-bigquery` 0.21 (Apache-2.0) | Non, compte réel |
| 3. Entrepôts de cloud | Databricks | API HTTP : pas de client sur crates.io | Non, compte réel |
| 3. Entrepôts de cloud | Athena, DynamoDB, Aurora Data API | SDK AWS officiels (Apache-2.0) | Non, compte réel |
| 3. Entrepôts de cloud | Spanner, Google Datastore, Azure Data Explorer, MaxCompute, Firebolt, MotherDuck, Cloudflare D1, Cloudflare Analytics Engine, Google Sheets, Opteryx | `google-cloud-spanner` 0.36 pour Spanner, API HTTP à étudier pour les autres | Non, compte réel |
| 4. Interface HTTP, comme ClickHouse | Druid, Pinot, CrateDB, Solr, Drill, Kylin, OpenObserve, Parseable | HTTP, sans pilote | Oui |
| 5. Client Rust propre à la base | SAP HANA | `hdbconnect_async` 0.33 (MIT ou Apache-2.0) | À vérifier |
| 5. Client Rust propre à la base | Databend, YDB, Couchbase | Clients officiels (Apache-2.0) | Oui |
| 5. Client Rust propre à la base | Exasol, TDengine, Firebird, IoTDB, MonetDB | Clients peu utilisés ou anciens, à éprouver comme celui d'Oracle | Oui |
| 6. Pas de client Rust convenable trouvé | Hive, Spark SQL, Impala, Db2, Db2 for i, Netezza, Vertica, Teradata, Sybase, Ocient, Phoenix, Oracle | Bibliothèque native ou ODBC. Hive se lit déjà par le connecteur `trino` | Selon la base |
| Hors sujet | SQLite, DuckDB, Shillelagh, base méta de Superset | Un fichier s'importe dans une Table. Les deux derniers sont internes à Superset | Sans objet |

Le rang suit l'ordre conseillé : d'abord ce qui ne demande pas de code, puis ce qui ouvre plusieurs sources à la fois. Shan choisit les lots.
