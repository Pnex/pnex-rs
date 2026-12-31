# Pipelines : ingestion, Tables versionnées (D317–D358, D569–D578, D934–D953, D972–D975, D995–D1000, D1050, D1240–D1242, D1335, D1607–D1614)

## 1. Résumé

Un pipeline fait entrer des données externes dans PNeX. Il lit une source (fichier, page web, API, base, appels poussés), transforme les lignes et les écrit dans une table versionnée, dans l'ontologie ou dans des propositions. Le moteur connaît des transports et des formats, jamais une source : une source nouvelle est un fichier YAML d'un pack, pas une release. Les pipelines servent à l'ingestion. Faire et défaire les liens déduits reste à un flow ou à un humain (D998, `operational-platform.md` §3). Les connecteurs sont dans `connectors.md`, les gros fichiers dans `large-volume.md`, le suivi des exécutions dans `pipeline-observation.md`. Ce document est pour les auteurs de packs, les développeurs du moteur et les relecteurs de sécurité.

## 2. Concepts

- **Pipeline** : document YAML du moteur. Il porte `key`, `hosts`, `steps`, `schedule` et `tests` (D934). Un pack le livre dans `packs/<pack>/pipelines/<clé>.yaml`.
- **Pipeline d'org** : pipeline écrit par une org, servi par `/api/v1/pipelines`, versionné. Ses `tests:` passent avant chaque enregistrement (D934).
- **Étape** : une opération fermée d'un pipeline du moteur : `enumerate`, `fetch`, `connector`, `browse`, `extract`, `unpack`, `read`, `sql`, `call`, `model`, `write` (D936).
- **Table de travail** : résultat nommé d'une étape (`as`), lu par l'étape suivante (`from`, `for_each`). Elle vit le temps de l'exécution (D935).
- **Élément** : une ligne d'une énumération suivie (`track: true`). Son état est gardé entre deux exécutions (D937).
- **Table** : lignes versionnées par transactions, fichiers Parquet sur S3 et catalogue PostgreSQL. Le nom technique est `datasets` (D569, lexique Q-P7).
- **Écriture d'objets** : l'étape `write objects` d'un pipeline. Elle applique un mapping D301 aux lignes d'une table et écrit objets et liens dans l'ontologie (D577, D1050). Un import est devenu un pipeline d'org avec cette étape (D1050).
- **Exécution enchaînée** : une cible et ce dont elle dépend, exécutés dans l'ordre (`data_builds`, D575).
- **Question bornée** : requête nommée sur les Tables, jouée dans un flow, sans suite. Un résultat qui dépasse le plafond est une erreur (D1240).
- **Consommateur de Table** : le nœud de flow `table_consumer`. Il parcourt une Table page par page (D1241).
- **Curseur d'un consommateur** : sa position dans les transactions de la Table. Il est persistant, rangé sous l'id du nœud.
- **Page** : un message de flow dont le `payload` est un tableau de lignes.
- **Sonde** : lecture d'un pipeline jusqu'à une étape, sur un élément, sans écriture (D944).
- **Version** : l'ensemble exact des fichiers d'une Table après un commit. C'est un snapshot Iceberg (D1311). Chaque commit en écrit une.
- **Vue** : la version qu'une lecture voit, la version courante ou celle d'une date passée.

- **Pipeline continu** : pipeline d'org qui ne finit pas. Il lit un flux de lignes et écrit un résultat toutes les quelques secondes (D1607).
- **Flux de Table** : les lignes écrites dans une Table, publiées dans Iggy après chaque écriture validée (D1608).
- **Fenêtre** : intervalle de temps sur lequel une requête continue compte, somme ou compare.
- **Filigrane** : heure jusqu'à laquelle toutes les lignes sont supposées arrivées. Une fenêtre se ferme quand le filigrane la dépasse.

Trois documents définissent les autres termes :

- `connectors.md` §2 : connecteur, webhook, requête nommée, dossier de requêtes, pagination, suite.
- `large-volume.md` §2 : compaction, collecte, objet brut, partie, tranche d'étape, fichier de travail, budget.
- `pipeline-observation.md` §2 : journal des exécutions, position, partition, couverture, parallélisme, lignage.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  pack[Pack] --> pl[Pipeline]
  pack --> nq[Requête nommée]
  pack --> imp[Import]
  pack -->|connectors, D1232| con
  pl -->|write table| tab[(Table)]
  pl -->|write objects, proposals, media| ont[(Ontologie)]
  imp -->|mapping.pipeline| pl
  imp -->|synchro| ont
  org[Org] --> po[Pipeline d'org]
  po -->|write| tab
  tab -->|sql tables| po
  con[Connecteur] -->|connector| po
  eb[Exécution enchaînée] --> imp
  eb --> po
  org --> nq
  nq -->|lit| tab
  nq -->|interroge, D1160| con
```

## 3. Fonctionnement

### 3.1 Vue d'ensemble

```mermaid
---
config:
  layout: elk
---
flowchart LR
  src[Source externe] --> eng[Pipeline]
  hook[Webhook, base, REST] --> con[Connecteur]
  up[Envoi d'un fichier] --> tab
  eng --> tab[(Table)]
  con --> imp[Import]
  tab -->|étape sql| eng
  tab --> imp
  imp --> ont[(Ontologie)]
  imp --> o2[(O2 object_changes)]
  tab -->|dataset.committed| fl[Flows]
  ont -->|ontology_trigger| fl
```

Trois couches se partagent le travail (D998) :

| Couche | Fait | Ne fait pas |
|---|---|---|
| Pipeline | Ingère en volume, sur un horaire, stocke le brut, calcule des ensembles | Ne décide pas d'un lien déduit sans une ligne au tableau des écarts de D998 |
| Ontologie | Porte les entités, leurs liens et les éditions humaines | Ne stocke pas chaque ligne d'une source (D570) |
| Flow | Réagit à un événement, rapproche, propose, relance une collecte | Ne transporte ni ne transforme de volume |

Une ligne n'est pas forcément un objet. Une entité utile aux écrans, aux droits ou aux liens monte dans l'ontologie. Le reste reste dans une table, lue en SQL (D570).

### 3.2 Deux zones de confiance

```mermaid
---
config:
  layout: elk
---
flowchart LR
  subgraph srv[Serveur pnex-server]
    a[enumerate, fetch, browse]
    b[connector, model]
    c[contrôles, commit, synchro]
  end
  subgraph wk[Worker pnex-pipeline-worker]
    d[unpack, extract, read]
    f[sql, call, fichiers des Tables]
    e[requêtes d'analyse]
  end
  srv -->|pipeline_step_jobs| wk
  wk -->|fichier Parquet ou Arrow| srv
  srv --> vault[(Coffre, egress, ontologie)]
  wk --> s3[(S3, catalogue)]
```

Le serveur va chercher et écrit. Il a l'egress, le coffre et l'ontologie. Le worker calcule. Il n'a ni secret, ni table métier, ni réseau externe (D573, D943). Un run passe de l'un à l'autre par une file PostgreSQL. Le runtime de flows ne transporte aucun octet : il exécute du code utilisateur multi-org (D317).

Le worker a son propre rôle PostgreSQL (`pnex_pipeline_worker`), limité au catalogue et aux files. Le chart `pnex-deploy` lui donne une `NetworkPolicy` vers PostgreSQL, S3 et DNS seulement. Ses identifiants S3 sont limités à `org_*/datasets/*` (SEC-61). L'isolation entre orgs repose sur la session SQL, qui n'enregistre que les tables du job (D572).

### 3.3 Exécution d'un pipeline du moteur

```mermaid
---
config:
  layout: elk
---
flowchart LR
  en[enumerate] -->|lignes| fe[fetch]
  fe -->|fichiers| ex[extract]
  ex -->|liens, champs| fe2[fetch]
  fe2 --> un[unpack]
  un --> rd[read]
  rd -->|lignes typées| sq[sql ou call]
  sq --> wr[write]
```

Chaque étape lit une table de travail et en écrit une. Une colonne `file` porte une clé de fichier, jamais des octets. Un corps de plus de 4 Mio va sur S3 (D1309). Le worker exécute `extract`, `read` et `unpack` (`large-volume.md` §3.18). Le budget de l'exécution borne la collecte et la décompression. Les lignes typées vont dans des fichiers Parquet sur S3, que `write` relit.

Le moteur garde un journal par étape : lignes, octets, première adresse, code d'erreur. La page d'une exécution affiche ce journal (`ingest_steps`). Un run de pack y écrit aussi ses étapes, sous `pipeline:<pack>/<key>`. Les étapes d'un pipeline s'effacent avec le journal des exécutions (`PNEX_PIPELINE_RUNS_RETENTION_DAYS`).

Un import peut désigner un pipeline (`mapping.pipeline: <pack>/<clé>`). Le run remplit alors la table de l'import par le moteur (écriture `replace: true`), puis la synchro D577 écrit l'ontologie. Tous les imports des packs passent par ce chemin. Un import qu'une org écrit lit une Table que son pipeline d'org remplit (`source: dataset`).

**Lecteurs de format (D939)** : `csv`, `json`, `xml`, `html`, `ical`, `lines`, `binary`, `xlsx`, `parquet`, `git`, `code`. Le lecteur `parquet` décode seulement les colonnes demandées, par leur nom. Il lit 1 milliard de lignes au plus et garde 4 Go de valeurs au plus. Une colonne déclare son type, son format de date, son fuseau et son échelle. Le fuseau est un nom IANA, heure d'été comprise. Les conversions de fuseau se font dans le pipeline seulement : à la lecture (`timezone`) ou en SQL (`local_to_utc`, `utc_to_local`, `pnex-pipeline-worker/src/tz.rs`). Une heure vécue deux fois est lue comme la première. Ajouter un format change le moteur. Ajouter une source ne le change jamais.

**Starlark (D940)** : `call` passe des lignes à une fonction de la section `pipeline_functions:` du pack. Elle tourne dans un processus enfant du worker, sous une limite mémoire (`flow-engine.md` §3.10), 5 min et 200 000 lignes au plus, sans réseau, secret ni fichier. La validation signale chaque `call`. Un `call` qui revient deux fois pour le même format doit devenir un lecteur.

**Extraction par modèle** : l'étape `model` demande au fournisseur d'IA de l'org les champs d'un extracteur du pack. Elle garde seulement une valeur dont la citation est dans le texte. Elle lit 50 documents par org et par jour au plus (`markets-research.md` D841, D845).

### 3.4 État par élément et cadence

```mermaid
stateDiagram-v2
  [*] --> neuf
  neuf --> done: réponse lue
  neuf --> empty: réponse vide
  neuf --> failed: erreur
  neuf --> waiting: browse lancé
  waiting --> done: navigation finie
  empty --> neuf: retry_after dépassé
  failed --> neuf: retry_after dépassé
  done --> neuf: again_days dépassé
  done --> [*]
```

Une étape `enumerate` peut déclarer `track: true`. Chaque ligne a alors un état par pipeline et par clé, dans `pipeline_items` (D937). Un run prend d'abord les lignes jamais lues, puis celles à redemander. Une étape aval déclare ce que vaut une réponse vide : `empty: settled` ou `empty: retry`. `closed_only` écarte une période pas encore close.

Une ligne `done` n'est jamais reprise : c'est la collecte unique. Avec `again_days: N`, elle redevient à prendre N jours après sa lecture : c'est la collecte périodique (D1000). L'écriture `objects` retrouve alors l'objet par sa clé et le met à jour, sans doublon.

```mermaid
stateDiagram-v2
  [*] --> libre
  libre --> pause: 429, 503 ou coupure
  pause --> pause: refus d'affilée, pause doublée
  pause --> libre: réponse reçue
  note right of pause: 1 min, puis x2, 1 h au plus
```

`fetch` et `browse` portent `every` (un appel par durée) et `pause` (D938). La cadence se compte par hôte, pour tous les orgs. Un `429`, un `503` ou une coupure sur une ligne suivie arrête la passe. La ligne n'est pas marquée et les suivantes attendent la passe d'après. Pendant la pause, une requête vers cet hôte est refusée sans partir (`throttled`). Les `5xx` sont relancés avec attente, `Retry-After` respecté.

`connector` porte aussi `every`, de `1ms` à `60s`, pour un connecteur `rest` ou `git` (D1379). Cette cadence se compte par connecteur et non par hôte. En effet, une forge compte les appels d'un compte, et une org ne doit pas ralentir une autre org. Chaque page et chaque nouvel essai attendent leur tour, pour tous les pipelines qui déclarent `every` sur ce connecteur.

### 3.5 Navigation et lignes redemandées

```mermaid
sequenceDiagram
  participant R as Route ou pipeline_ask
  participant E as Moteur
  participant N as Navigateur ou agent
  participant B as pipeline_items
  R->>E: lignes demandées (axe asked)
  E->>B: ligne en waiting
  E->>N: browse (règle, session)
  Note over E: aucun worker bloqué
  N-->>E: extraits (finalité Pipeline)
  E->>B: reprise à l'étape suivante
  E->>E: sql, call, write
  E-->>R: write ask : lignes suivantes
```

Une étape `browse` met la ligne en `waiting` et rend la main (D995). La fin de la navigation reprend le run à l'étape suivante. `browse` suit directement l'`enumerate`, sinon refus `browse_position`. Un redémarrage du serveur ne perd rien : la navigation finie retrouve sa ligne en base. Une navigation trop longue fait échouer la ligne, jamais le run. `keep: false` efface les extraits dès la reprise. `browser` nomme l'extension navigateur de l'org qui joue la navigation. `captures` donne la durée de conservation des captures d'écran et des PDF (`none`, `days:N`, `keep`, 30 jours par défaut). Les autres `hosts` du document sont les hôtes d'où la navigation peut prendre un PDF (11 hôtes au plus).

Une étape `write: { ask: {} }` redemande au même pipeline les lignes d'une table (D997). Elles partent une fois le run fini, dans l'agent du même membre. Refus `ask_without_asked` si le document n'énumère pas un axe `asked` suivi. Les lignes demandées explicitement sont toutes prises, sauf si l'énumération déclare `per_run`.

**Recherche d'une personne (D999)** : le pipeline `prospecting_b2b/person_match_linkedin` collecte seulement. Il garde les profils dont la carte nomme la personne (minimisation) et écrit un document de lot tamponné `match_to_score`. Trois flows du pack font le reste :

```mermaid
---
config:
  layout: elk
---
flowchart LR
  a[Action find_profile ou horaire] --> f1[Flow identify people]
  f1 -->|pipeline_ask| p[Pipeline person_match_linkedin]
  p -->|document match_to_score| t[ontology_trigger]
  t --> f2[Flow score profiles]
  f2 -->|rattacher| cap[profile_capture_linkedin]
  f2 -->|proposer| pr[Proposition]
  f2 -->|rien| f1
  pr -->|décidée| f3[Flow follow decisions]
  f3 --> cap
  f3 -->|tout refusé| f1
```

`ontology_trigger` publie les objets créés ou modifiés, les liens ouverts ou fermés et les propositions décidées par `flow_events`, dans la transaction du changement (D1294, `flow-engine.md` §3.12). Le message nomme l'objet, jamais ses propriétés. `pipeline_ask` relit la configuration déployée, plafonne par jour (`per_day`) et refuse un objet sous opposition (D341). Il utilise l'agent de celui qui a déployé le flow, ou un agent commun (D550).

Les captures de profil (D333) et la liste d'employés (D779) sont aussi des pipelines du pack `prospecting_b2b` (`profile_capture_<réseau>`, `people_capture_linkedin`), écrits par `write: media` (D996). Les relations du membre sont lues par `my_connections_linkedin`, une page par ligne demandée. Son écriture déclare `share: linkedin` : le serveur écrit aussi les lignes dans chaque org où le membre partage ses relations (`crm.md` §3.6). Les relations d'un contact (D976) sont lues par `connections_capture_linkedin` : la route donne la sélection d'organisations, la fonction `linkedin_contact_connections` garde seulement les personnes de cette sélection, et les cartes brutes sont effacées (`keep: false`).

### 3.6 Synchro vers l'ontologie

```mermaid
---
config:
  layout: elk
---
flowchart LR
  t1[(Base gardée au run précédent)] --> p1[Plan par entité]
  t2[(Lignes du run)] --> p2[Plan par entité]
  p1 --> d{Valeur changée ?}
  p2 --> d
  d -->|oui| w[Écriture en bloc]
  d -->|non| s[Rien]
  w --> c[Commit]
  c --> j[Journal O2 par lots]
  c --> b[(Nouvelle base)]
```

L'étape `write objects` compare les lignes du run à la base gardée au run précédent (`pipeline_object_bases`, D577, D1050). Elle compare des **entités planifiées**, pas des lignes (Q-P8). `plan_row` et `diff::Planned` produisent les objets et liens planifiés par clé d'entité. Une ligne retirée ne ferme donc pas une organisation qu'une ligne sœur porte encore.

Seul ce qui change va vers l'ontologie. Une édition humaine survit tant que la source ne change pas cette valeur (Q-P6). Avec `person_wins: true` sur la propriété, la nouvelle valeur de la source devient une proposition (`ontology-evolution.md` D1452). Sans base (premier run, mapping modifié, base retirée par un effacement), la comparaison se fait à l'ontologie. C'est le seul chemin qui écrase une édition. La sonde montre avant le run ce qu'il écrira (D944).

L'écriture passe par `objects::create_many_with`, `update_many_with` et leurs équivalents pour les liens (D347). Les contrôles sont ceux du chemin unitaire, faits par lots de 5 000 lignes. Une entrée `create: false` laissée de côté faute d'objet est notée (`skipped_keys`) et replanifiée au run suivant.

Le journal des changements part après le commit (D350). Une transaction annulée ne journalise rien (`changes::deferred`, `changes::flush`). Le writer O2 envoie par lots de 1 000 documents ou 1 s, dans une file bornée à 100 000. Le flux `object_changes` garde `history_retention_days`, 3 650 jours par défaut, réglé par l'admin plateforme (Q-P1).

Contrôles d'une étape `write objects` : une ligne en erreur refuse le run (`import-has-errors`), et un `snapshot` ne ferme pas plus de 20 % de ce que l'étape tient (`ingest-suspicious-closures`, D322). Une source publique livre `invalid: skip` sur sa clé et ses textes libres : une valeur sale ne doit pas refuser tout le run.

### 3.7 Tables versionnées et pipelines d'org

```mermaid
stateDiagram-v2
  [*] --> open
  open --> committed: commit PostgreSQL
  open --> aborted: contrôle bloquant
  open --> aborted: 10 min sans battement
  open --> aborted: même sha256 (dataset-unchanged)
  committed --> [*]
  aborted --> [*]: fichiers purgés
```

Une table est une suite de transactions `snapshot`, `append` ou `delete` (D569). La vue courante part du dernier `snapshot` commité, puis applique les transactions suivantes. Lire « au temps T » calcule la même vue à T (`as_of`). Une transaction ouverte ou annulée reste invisible. Un `write` de table déclare `retain_days` (1 à 3 650, 90 par défaut) : une version remplacée reste lisible ce temps. La dernière version n'est jamais purgée.

```mermaid
sequenceDiagram
  participant U as Membre
  participant S as Serveur
  participant Q as pipeline_jobs
  participant W as Worker
  participant C as Catalogue
  U->>S: enregistre (vérifie, joue tests:)
  U->>Q: run (started_by)
  S->>Q: SELECT … FOR UPDATE SKIP LOCKED
  S->>S: relit droits et habilitations (R2)
  S->>W: étape sql (pipeline_step_jobs)
  W->>W: SQL DataFusion
  S->>C: write : contrôles, commit + lignage
  S->>S: dataset.committed dans flow_events
```

Le serveur prend les exécutions des pipelines d'org dans `pipeline_jobs` et joue leurs étapes, comme celles d'un pipeline de pack. Au début de l'exécution, il relit les droits de qui l'a lancée : chaque cible d'écriture demande le droit de sa route (`ontology:write` pour des objets). Un pipeline d'org n'écrit jamais la table d'un import pas encore converti (`table_reserved`). Une étape `browse` joue dans l'extension navigateur de qui a lancé l'exécution (D782) et demande `browse:use`. À la reprise de la ligne, le serveur relit ses droits. S'il en a perdu un, la ligne échoue (`access-denied`). Un pipeline d'org ne peut ni partager vers une autre org (`share`), ni porter son propre horaire (`schedule`) : la route de planification s'en charge. Il peut attendre les réglages d'un pack (`requires`). Il peut nommer dans `after` d'autres pipelines de son org : une exécution enchaînée les lance d'abord, dans cet ordre (D1050). Les réponses de ses tests sont écrites dans le document (`given:`, `tables:` en CSV), 64 Ko au plus.

Le SQL d'une étape `sql` est une entrée hostile (D572). Une session par exécution n'enregistre que les tables déclarées en entrée. Le moteur refuse DDL, DML et instructions de session sur le plan logique. Les fonctions sont en liste blanche, conversions D301 comprises. La mémoire est bornée, avec débordement disque, délai et plafond d'octets.

Le lignage est écrit par l'exécution, jamais déclaré à la main (D574). `dataset_transaction_inputs` donne l'amont et l'aval, la péremption et le saut : mêmes entrées et même version, rien à recalculer.

Contrôles au commit (D576) : `min_rows`, `max_rows`, `unique`, `max_empty_pct`, `max_drop_pct`, `same_columns`. Un contrôle qui échoue annule la transaction. L'aval garde sa dernière version valide. La fraîcheur (`max_age_hours`) est vérifiée par un balayage du serveur.

#### Lire une Table depuis un flow (D1240–D1242)

Un flow lit les lignes d'une Table par `named_request`, sans connecteur. `dataset_trigger` donne seulement des comptes et des ids d'objets. Le flow sert au temps réel : une question bornée y est permise, un parcours passe par un consommateur en basse priorité.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  pl[Pipeline] -->|write| tab[(Table)]
  tab -->|D1240 question bornée| q[named_request Tables]
  q --> rt[Chaîne temps réel]
  tab -->|D1241 pages| wk[Worker DataFusion]
  wk -->|une page à la fois| tc[table_consumer]
  tc --> tr[Traitement]
  tr -->|page traitée : le curseur avance| wk
```

**Question bornée** (D1240). Elle sert à une recherche par clé, un top-N, un agrégat ou l'enrichissement d'un message. Elle passe par le moteur de `/analysis` : SQL D572, droits de qui déploie, marquages et filtrage des lignes (D557). Elle rend 500 lignes et 1 Mio au plus, sans `next`. Un résultat plus gros est refusé (`analysis-result-too-large`) : le besoin relève d'un consommateur ou d'un pipeline (D998).

- **Où l'écrire** : dans le nœud, dans l'org (`named-requests:write`) ou dans un pack. Une définition sans `connector` vise les Tables. Elle est un `SELECT` en lecture seule.
- **Droits** : jouer une question demande `analysis:run`. Pour un flow, le serveur relit à chaque appel les droits et les habilitations de qui déploie.
- **Valeurs** : chaque `{{nom}}` devient un littéral de son type. Le type `json` est refusé.
- **Lignes** : un nombre et un booléen gardent leur type, le reste est du texte.
- **File** : la question attend dans `analysis_queries`, avec `background`. Le worker prend d'abord les requêtes de la page Analyse. Il alterne ensuite une question et une étape de pipeline. Une org a 4 questions en cours au plus.
- **Durée** : 60 secondes, attente comprise. Après ce délai, la question échoue (`analysis-timeout`).
- **Trace** : le serveur efface la question et son résultat dès la réponse. Elle n'entre pas dans le journal des appels externes. La lecture d'une Table marquée va au journal des marquages.

**Consommateur de Table** (D1241). Le nœud `table_consumer` est une source : il démarre une chaîne. Il lit n'importe quelle Table de l'org.

```mermaid
sequenceDiagram
  participant W as Worker
  participant S as Serveur
  participant C as table_consumer
  participant A as Flow en aval
  C->>S: demande la page suivante
  S->>W: un fichier et un rang de ligne
  W-->>S: 500 lignes au plus
  S-->>C: page (table.rows)
  C->>A: message avec son jeton de livraison
  A-->>C: toutes les copies sont finies
  C->>S: page finie, page suivante
  S->>S: avance le curseur
```

- **Curseur** : il suit les transactions de la Table (`flow_table_cursors`). Dans une transaction, il retient un fichier et un rang de ligne. Une transaction `compact` ne change aucune ligne : le curseur la saute.
- **Pages côté worker** : le serveur choisit le fichier, le worker lit ses lignes dans l'ordre. La demande passe par `analysis_queries`, avec `background`, comme une question bornée. Le runtime reçoit seulement des pages prêtes.
- **Délai** : le nœud demande toutes les 10 secondes quand rien n'attend, et sans pause sinon.
- **Démarrage** : `from` vaut `now` (défaut) ou `beginning`. `now` part de la dernière transaction commitée au premier appel du nœud. `beginning` parcourt d'abord la vue courante, puis l'incrément.
- **Snapshot** : le flow reçoit `table.reset`, puis toutes les lignes du `snapshot`. Une Table écrite en `snapshot` à chaque exécution renvoie donc toutes ses lignes à chaque exécution.
- **Acquittement** : il est automatique. Le jeton de livraison du moteur (D1294) acquitte la page quand le flow a fini avec sa dernière copie. Une page non acquittée repart au prochain démarrage du flow. Après 5 démarrages sur la même page, le nœud s'arrête (`table-page-stuck`). La page suivante part seulement après l'acquittement. Un flow lent ralentit sa propre lecture, jamais le runtime.
- **Suppressions** : une suppression ou un effacement ne prévient pas le flow. Le flow reçoit seulement les ajouts et les remplacements. Toute Table convient donc, même sans clé déclarée. Un effacement réécrit un fichier : le flow peut recevoir une seconde fois les lignes d'une transaction en cours de lecture.
- **Retard** : le nœud affiche le nombre de transactions pas encore lues.
- **Plafond** : 20 consommateurs déployés par org.
- **Droits** : le serveur relit à chaque page le droit `datasets:read` et les habilitations de qui déploie. Une perte arrête la lecture, et le nœud dit pourquoi. La lecture reprend seule quand le droit revient.
- **Version purgée** : un flow arrêté plus longtemps que `retain_days` peut avoir un curseur sur une version purgée. Le nœud s'arrête avec une erreur visible et rien ne part. Une personne choisit `from`, puis déploie le flow à nouveau (D1242). `beginning` reprend à la vue courante, `now` reprend au présent.

### 3.8 Réglages du moteur SQL

La mesure OP1.0 a retenu DataFusion contre Polars (Q-O1). DataFusion refuse sur le plan logique, et Polars lit un fichier arbitraire depuis le SQL. Les réglages qui en découlent sont dans `crates/pnex-pipeline-worker/src/engine.rs` :

| Réglage | Raison |
|---|---|
| Jamais d'inférence de schéma | Bug d'`object_store` 0.13 : coupe dans un champ entre guillemets. Le schéma vient du catalogue |
| `FairSpillPool` | Le pool par défaut donne tout au premier opérateur |
| `prefer_hash_join=true` par défaut | Ne trie pas le grand côté face à un petit |
| Repli en jointure par fusion, une fois | Une table de hachage ne déborde jamais. Si elle dépasse le pool, le traitement repart trié, avec la moitié du pool |
| Pod de 4 Go au moins, pool à 75 % | Le moteur alloue aussi hors de son pool |
| `emptyDir` vidé à chaque job | Un job tué laisse ses fichiers de débordement |

Un dépassement d'agrégat finit en `pipeline-memory-exceeded`.

**Attention :** n'écrivez pas `count(DISTINCT x)` à côté d'un autre agrégat sur une grande Table. Le moteur garde alors toutes les valeurs en mémoire, sans débordement sur disque, et peut dépasser son pool. Groupez d'abord par `x`, puis comptez les lignes : cette forme déborde sur disque (mesures : `docs/journal/grand-volume-2026-12-15.md`).

DataFusion met en minuscules les noms sans guillemets : le SQL doit citer une colonne à casse mixte (`"Numero_Fiche"`). L'exception `deny.toml` sur `quick-xml` (RUSTSEC-2026-0194, -0195) part avec la montée vers `object_store` 0.14.

### 3.9 Exécutions enchaînées et événements

```mermaid
---
config:
  layout: elk
---
flowchart LR
  h[Horaire de la cible] --> b[Exécution enchaînée]
  b --> i1[Import fc_certifiers]
  i1 --> i2[Import fc_sheets]
  i2 --> i3[Import fc_partners]
  i3 --> c[Cible]
  i2 -.échec.-> x[Aval bloqué, garde ses données]
```

On planifie une cible (D575). L'exécution enchaînée remonte les dépendances : une table écrite d'un côté, lue de l'autre, ou un `after:` déclaré dans le document. Elle exécute tout amont exécutable, dans l'ordre. Un cycle est refusé. Une entrée en échec bloque l'aval. Une étape à la fois par exécution enchaînée, 12 h au plus (`build-timeout`). L'état vit dans PostgreSQL : un autre pod la reprend. Un run d'import perdu avec son pod repart une fois.

L'horaire est une durée de `5m` à `24h` (`15m`, `6h`), ou une récurrence en jours, semaines, mois ou années (D1379). La durée se compte depuis le dernier déclenchement. Si une exécution dure plus longtemps, une seule autre la suit. Une récurrence en jours part à 3 h UTC. L'horaire se pose par la route, à la création ou avec une nouvelle version. Un manifeste `kind: Pipeline` le porte donc dans `spec.recurrence`, à côté du document. Poser un horaire demande les droits d'une exécution.

Les droits sont revérifiés à chaque déclenchement, sur le rôle géré de la personne qui a posé l'horaire. Sinon l'horaire échoue (`build-author-forbidden`).

Les pipelines des packs ne passent pas par ces exécutions enchaînées. Un balayage par minute lance chaque pipeline d'un pack installé quand son `schedule` est échu (`pipeline_engine::store::sweep`). Un pipeline attend ses pipelines amont du même pack : ceux que nomme son `after`, et ceux qui écrivent une table qu'il lit. Il attend tant qu'un amont planifié est échu ou a échoué à son dernier run. Un run demandé par un membre (sans `schedule`) qui échoue ne bloque rien. Le parallélisme de chaque pipeline borne ses runs simultanés, sous le plafond de son org (D1086).

Les flows reçoivent `dataset.committed` et `dataset.synced` par le nœud `dataset_trigger` (D578). Une exécution réussie d'un pipeline d'org dont une étape `write objects` lit une Table publie `dataset.synced` pour cette Table. L'événement donne les comptes de l'étape et les objets que l'exécution a changés. Le serveur publie `committed` depuis une marque en base (`published_at`), et `synced` depuis la file `dataset_syncs`. Un événement de plus d'une heure n'est jamais publié. Un flow ne lance ni n'écrit jamais une table.

### 3.10 Connecteurs

Voir `connectors.md` §3.10.

### 3.11 Effacement dans les tables

```mermaid
---
config:
  layout: elk
---
flowchart LR
  e[Effacement d'un objet] --> f[(dataset_erasures : empreinte)]
  f --> p[Passe serveur 60 s]
  p --> r[Réécrire les fichiers qui contiennent la valeur]
  r --> c[Commit : une seule version reste lisible]
  c --> s[Retirer de S3 les fichiers qu'elle ne nomme pas]
  s --> a{Lignes retirées ?}
  a -->|oui| d[Tables aval sans déclaration : versions supprimées, recalcul]
```

Une ligne de table n'a aucun lien avec un objet sans déclaration. `PUT /datasets/{id}/identity` dit quelle colonne identifie quel type d'objet. L'enregistrement d'un pipeline fait aussi cette déclaration. Une étape `write objects` qui lit les lignes d'une étape `sql` déclare, sur chaque Table que cette étape lit, les colonnes des valeurs personnelles de son mapping. Seules les colonnes que la Table a déjà sont déclarées. L'enregistrement ajoute des colonnes, il n'en retire jamais. La file garde seulement l'empreinte de la valeur (sha256 de la forme pliée), et la garde après la passe. Tout chargement ultérieur écarte donc la personne. Une table aval recalculée répond 410 jusqu'au recalcul. Le worker ne prend aucun run d'une org qui a un effacement en attente.

La passe cherche la personne dans les fichiers de toutes les versions encore lisibles. Si elle la trouve, aucune version passée ne reste lisible : une lecture à une date antérieure répond 410 `dataset-version-purged` (D1313). Une Table sans la personne garde toutes ses versions.

Les empreintes appartiennent à l'org. Chaque effacement garde une empreinte par valeur de l'objet, même si aucune Table ne déclare encore la propriété (choix de Shan, 2026-12-03). Une Table supprimée les laisse. Une Table qui déclare plus tard la même propriété les reçoit en file : la passe retire ses lignes déjà chargées, et chaque chargement écarte ensuite la personne. Une colonne lue par une conversion `digits` ou `concat` est déclarée avec le champ du mapping. L'effacement convertit alors la cellule de la même façon avant la comparaison. Une autre conversion ne déclare rien.

Une valeur personnelle lue par `left:n` est refusée à l'enregistrement (`identity_truncated`) : deux personnes peuvent avoir la même valeur tronquée, et effacer l'une retirerait les lignes de l'autre. Une empreinte écrite avant la migration 178 n'a pas de propriété. Elle protège encore sa Table d'origine, mais aucune Table nouvelle ne la reçoit.

Deux limites restent, écrites dans le dialogue d'effacement :

- Une Table sans déclaration ni lignage garde la personne.
- Un titre déclaré retire aussi les lignes des homonymes.

### 3.12 Envoi par parties

```mermaid
sequenceDiagram
  participant C as Client
  participant A as API
  participant S as S3
  C->>A: POST /datasets/{id}/uploads
  loop chaque partie, 64 Mio au plus
    C->>A: PUT …/parts/{n}
    A->>S: un objet par partie
  end
  C->>A: POST …/complete (nombre de parties)
  A-->>C: 409 si une partie manque
  A->>A: conversion en tâche de fond
  C->>A: GET jusqu'à done ou failed
```

Un proxy limite une requête à 100 Mo et coupe une réponse lente. Un fichier entre donc en parties de 64 Mio au plus, dans n'importe quel ordre. Le budget de l'org (`large-volume.md` §3.18) borne la somme des envois en cours de l'org. Un envoi a 1 000 parties au plus, ou le nombre de parties pleines du budget s'il est plus grand. Un fichier Parquet fait 56 Gio au plus : au-delà, envoyez plusieurs fichiers. L'interface et `pnex dataset load` envoient des parties de 32 Mio. Les parties sont retirées à la fin, réussie ou non. Inachevées, elles partent après 24 h. Une conversion perdue avec son pod repart après 10 min sans battement, trois fois au plus (`dataset-upload-lost`). Les médias utilisent le même mécanisme (`media.md`).

### 3.13 Arrêt propre

```mermaid
stateDiagram-v2
  [*] --> queued
  queued --> running: prise par un serveur
  running --> done
  running --> failed: refus codé
  running --> queued: 11 min sans battement, 2 essais au plus
  running --> failed: 11 min sans battement au dernier essai (pipeline-worker-lost)
```

Une exécution bat toutes les 30 s (`heartbeat_at`). Seul le battement fait foi, jamais le démarrage d'un pod. Sur SIGTERM, le pod ne lance plus d'exécution enchaînée ni d'envoi par parties (`services::stop`). `terminationGracePeriodSeconds` vaut 300 pour l'API et le flow-worker. Un bail de singleton porte la version de son porteur : la page Système passe en `degraded` si deux versions tournent.

### 3.14 Veille : pack `watch`

```mermaid
classDiagram
  class news_item {
    ref
    date
    state
  }
  class news_source {
    url
    format
  }
  class show {
    start_on
    end_on
  }
  class organization
  news_item --> news_source : from_source
  news_item --> organization : item_about
  news_source --> organization : source_of
  organization --> show : exhibits_at
  show --> organization : organized_by
```

Le pack `watch` est neutre (D972). Il ne livre aucun thème, source, salon ni société suivie. Les flows de l'org décident ce qui compte. Un rapprochement certain lie directement. Un rapprochement douteux passe par une proposition (`link_upsert propose: true`). `state` est la décision humaine : un flow peut écarter, seule une personne retient. L'application lit ces données par `POST /api/v1/ontology/query`, sans route dédiée (D974).

Un pipeline peut déclarer `object_hosts` : des adresses tenues par les objets de l'org, ici `news_source.url` (D975). `fetch` joint leurs hôtes en plus des `hosts` du document. Les pipelines livrés sont `watch/rss` (RSS 2.0, Atom) et `watch/sitemap`.

**Danger :** n'envoyez jamais une clé du coffre ou un jeton vers un hôte d'`object_hosts`. Un membre choisit cette adresse (SEC-89, R9).

### 3.15 Observation des pipelines

Voir `pipeline-observation.md` §3.15.

### 3.16 Graphes : étapes d'un pipeline et lignage de l'org

Voir `pipeline-observation.md` §3.16.

### 3.17 Compaction des Tables

Voir `large-volume.md` §3.17.

### 3.18 Grand volume : plusieurs To à ressources fixes

Voir `large-volume.md` §3.18.

### 3.19 Pipeline continu (D1607–D1614)

Un pipeline continu sert quand un résultat à la minute ne suffit pas. Il a deux étapes : `stream`, puis `write` vers une Table avec une clé. Sinon, un pipeline incrémental fréquent reste plus simple (D578).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  src[Lignes reçues<br/>pour une Table] --> tab[(Table)]
  tab -->|écriture validée| srv[Serveur]
  srv --> flux[Flux de Table<br/>Iggy]
  flux --> arr[Arroyo<br/>lancé par le worker]
  arr <--> etat[(État sur S3)]
  arr --> res[Résultats<br/>Iggy]
  res --> cons[Lecture des résultats<br/>serveur]
  cons --> out[(Table résultat)]
  out -->|dataset_trigger| flow[Flow]
```

L'auteur écrit seulement un `SELECT`. PNeX écrit lui-même les déclarations de la source et de la sortie. Une requête libre peut en effet ouvrir un fichier local ou un hôte interne.

Le worker lance `arroyo run` dans un groupe de processus à lui. Il surveille le dernier point de reprise terminé.

```mermaid
stateDiagram-v2
  [*] --> Demarrage: démarré par une personne
  Demarrage --> EnMarche: point de reprise terminé
  Demarrage --> Reprise: 3 min sans point de reprise
  EnMarche --> Reprise: processus mort, bloqué ou trop gros
  Reprise --> EnMarche: point de reprise terminé
  Reprise --> EnEchec: 5 arrêts de suite
  EnMarche --> Arrete: arrêté par une personne
  EnMarche --> EnEchec: droit perdu
  EnEchec --> Demarrage: démarré par une personne
  Arrete --> Demarrage: démarré par une personne
```

**Le serveur** fait une passe par seconde. Un seul serveur à la fois tient la passe.

- Il publie les lignes de chaque Table suivie, à partir du premier démarrage. Un remplacement complet de la Table n'est pas publié.
- Il lit les résultats et les ajoute à la Table résultat, toutes les 10 secondes au plus. La position de lecture avance dans la même transaction que les lignes.
- Il revérifie chaque minute les droits et les habilitations de la personne qui a démarré le pipeline.
- Il prévient l'org une fois quand un pipeline échoue ou perd des lignes.

**Le worker** réserve un pipeline, lance Arroyo et note chaque point de reprise terminé. Sans signe de lui pendant 60 secondes, un autre worker reprend le pipeline. Un worker coupé de la base arrête Arroyo après 40 secondes : deux processus n'écrivent jamais dans le même état.

- La sortie d'Arroyo garantit « au moins une fois ». Le serveur garde donc la clé de chaque résultat écrit, et écarte une clé déjà vue. Il oublie une clé quand aucune ligne gardée ne peut la redonner.
- Une fenêtre se ferme quand un lot de lignes plus récentes arrive. Arroyo prend l'heure de la ligne la plus ancienne du lot : un lot qui couvre deux fenêtres n'en ferme aucune. Si la source se tait, la dernière fenêtre attend.
- Le pipeline ignore une ligne sans heure, ou datée à plus d'une heure dans le futur. Sinon, une seule horloge fausse bloque toutes les fenêtres jusqu'à cette date, car Arroyo compare chaque lot à la date la plus récente déjà lue.
- La même requête reprend là où elle s'est arrêtée. Une requête changée relit les lignes encore gardées, sans récrire un résultat déjà écrit.
- Un pipeline arrêté ne perd rien : au démarrage, le serveur publie les lignes écrites entre-temps, relues dans la Table.
- **Attention :** si un autre pipeline continu suit la même Table, l'arrêt sans perte dure 24 heures au plus. Au-delà, Arroyo saute des lignes sans le signaler. Le serveur compare la position du dernier point de reprise à la plus ancienne ligne gardée, et note la perte (`pipeline-stream-lost`).
- Un effacement de lignes d'une personne arrête Arroyo, puis supprime le flux et son état. La Table des résultats est vidée. Le pipeline repart avec les lignes suivantes. L'état et une notification nomment la période à recalculer avec un pipeline normal.

Mesures : `docs/journal/streaming-sql-bench-2026-12-30.md`.

## 4. Exigences

### 4.1 Moteur et données

1. Le moteur ne doit contenir aucun hôte ni nom de source en littéral hors test. `tests/engine_genericity.rs` refuse tout hôte public (D951).
2. Un pipeline livré doit porter `tests:`. Un seul test Rust rejoue tous les pipelines livrés, sans réseau (D945).
3. Un fichier d'exemple de test doit faire 64 Ko au plus.
4. Un pipeline doit lister ses `hosts`. Une valeur venue d'une ligne ne doit jamais changer l'hôte (D942).
5. Une écriture `proposals` doit rester une proposition, jamais une écriture directe (D941).
6. Un intermédiaire doit être une table de travail. Une colonne ne doit jamais porter d'octets (D935).
7. Un run qui casse doit relire sa tranche : un curseur avance après le commit seulement (D794, D937).
8. Une étape `sql` ne doit lire que les tables déclarées dans `tables:` et ses tables de travail (D572).
9. Le journal d'une écriture d'ontologie doit partir après le commit (D350).
10. Une édition humaine doit survivre tant que la source ne change pas cette valeur (D577).
11. Un contrôle bloquant doit annuler la transaction et laisser l'aval sur sa dernière version valide (D576).
12. Une décision d'organisation dans un pipeline doit avoir sa ligne au tableau des écarts de D998.

### 4.2 Sécurité (grille `security.md` §6)

1. L'org doit venir du principal, du pipeline, du job ou du connecteur. Jamais d'une ligne ni d'un paramètre (R1).
2. Chaque route doit avoir sa permission au registre IAM et son test 403 : `pipelines:read|write|run`, `datasets:read|write`, `connectors:read|write|use|test|delete`, et `named-requests:run` à la livraison de D1167 (R2).
3. Un run doit écrire avec le rôle de l'auteur, revérifié au début de chaque run (D303). `connectors:use` est revérifié sur l'auteur de la version.
4. Un secret ne doit jamais apparaître dans un document, une table de travail, un journal, une sonde, une réponse ni une erreur (R4, R16). Un document d'org nomme un connecteur, jamais une clé du coffre. Un connecteur déplacé (hôte ou port) doit redemander son mot de passe.
5. Chaque adresse appelée doit passer l'egress (R8). Une redirection ne doit jamais sortir des hôtes déclarés. Un proxy (`fetch.proxy`) refusé par l'egress fait échouer l'appel, sans repli direct.
6. Une entrée hostile doit rester bornée : octets, entrées d'archive (10 000), taille décompressée, profondeur XML et JSON (128), `for_each`, `binary` et `lzma`.
7. Starlark doit tourner dans un processus enfant du worker, sans réseau ni environnement (R5, R6).
8. Une page lue ne doit jamais être rendue sur l'origine de l'application. La sonde rend du texte (R11–R13).
9. `browse` doit suivre D254–D258 et D789 : pas de connexion, pas de formulaire hors champ de recherche. Un `fetch` en `POST` de formulaire ne renvoie que les champs lus sur la page du même hôte.
10. Une table doit se protéger en entier, par permission d'org, tant qu'OP3 (droits par ligne) n'est pas livré. Une synchro vers un type à colonnes sensibles (D442) exige le même niveau d'accès sur la table.
11. Le MCP doit garder `EXCLUDED` le lancement, l'écriture en masse, tout connecteur (motif secret) et la route webhook (entrant machine).
12. L'assistant peut proposer un mapping ou un SQL sur la version lue. Il ne doit jamais lancer un run ni toucher un connecteur.
13. Une valeur de paramètre ne doit jamais devenir du texte SQL envoyé à un connecteur : le pilote la lie (D1162).
14. Un pipeline ne doit jouer qu'une requête nommée `read`. Le MCP et l'assistant ne doivent jamais jouer une requête `write` (D1164, D144).
15. Le bouton Tester doit passer par le même egress et les mêmes plafonds que le nœud `named_request` (D1166).
16. Un pack ne doit jamais porter un secret. Un pack dont un connecteur porte un secret doit être refusé au chargement (D1232, R16).
17. L'installation ou la montée de version d'un pack ne doit jamais modifier un connecteur présent. Créer le connecteur doit demander `connectors:write`, comme la route de création, à la personne qui installe (D1232, R2).
18. Un changement de dossier ne doit créer aucune version de la requête, et ne doit toucher aucun flow (D1233).
19. Une requête `write` ne doit jamais être paginée (D1234).
20. Un résultat coupé doit le dire par `truncated`. Le nœud ne doit jamais couper une page (D1235).
21. Une suite `next` doit rester sur l'hôte du connecteur. Le backend doit la revérifier à chaque appel (D1235, R8).

### 4.3 Observation, parallélisme et graphes

Voir `pipeline-observation.md` §4.3.

### 4.4 Compaction

Voir `large-volume.md` §4.4.

### 4.5 Lire une Table depuis un flow (D1240–D1242)

1. Un `table_consumer` doit être une source : aucune entrée câblée.
2. Le déploiement doit refuser plus de 20 `table_consumer` dans une org (`table-consumer-limit`).
3. Un consommateur ne doit avoir qu'une page en vol.
4. Le curseur doit avancer seulement quand le flow a fini de traiter la page.
5. Le runtime de flows ne doit jamais lire un fichier Parquet.
6. Les droits de qui déploie doivent être relus à chaque page. Une perte de droit doit arrêter la lecture et mettre une erreur visible sur le nœud.
7. Une question bornée (D1240) ne doit jamais rendre de `next`.
8. Les pages d'un consommateur ne doivent jamais passer devant les événements temps réel.

### 4.6 Grand volume

Voir `large-volume.md` §4.6.

### 4.7 Pipeline continu (D1607–D1614)

1. L'enregistrement doit refuser toute requête qui n'est pas un seul `SELECT`, et toute table ou fonction hors de la liste fermée (D572).
2. Une requête continue doit lire seulement les flux des Tables de son org que l'auteur a le droit de lire.
3. Arroyo doit écouter seulement sur `127.0.0.1`, sans télémétrie.
4. Arroyo doit recevoir un compte Iggy limité aux messages des Tables, et une clé S3 pour son état. Il ne doit recevoir aucun accès à la base.
5. Un arrêt brutal ne doit produire ni ligne perdue, ni ligne en double dans la Table résultat.
6. Un arrêt doit viser tout le groupe de processus d'Arroyo.
7. Une lecture qui reprend après la durée de garde doit écrire une perte dans le journal des exécutions.
8. La perte d'un droit par la personne qui a démarré le pipeline doit l'arrêter en deux minutes au plus.
9. Un pipeline continu en panne doit prévenir comme un pipeline bloqué (`live-monitoring.md` D1394).

## 5. Décisions

Ces décisions ont leur propre document :

| Décisions | Document |
|---|---|
| D791 à D797, D1160 à D1170, D1232 à D1239, D1290 à D1293 | `connectors.md` §5 |
| D1058, D1060, D1116 à D1118, D1125 à D1127, D1297 à D1313, D1333 | `large-volume.md` §5 |
| D1076 à D1090, D1114 | `pipeline-observation.md` §5 |

### D317–D322, D344–D358 — Premières décisions d'ingestion

Le moteur de pipelines (D934) a repris ou remplacé la plupart de ces décisions.

| Dn | Titre | État |
|---|---|---|
| D317 | Un nœud `ingest`, une étape par nœud | Nœud retiré par D359 (`web-presence.md`). Les étapes vivent dans le moteur (D936). |
| D318 | Zone de transit S3, journal `ingest_steps` | Le journal reste. La zone de transit est retirée avec D344 (2026-11-22), la zone brute de D1297 la remplace. |
| D319 | `archive_extract` | Repris par `unpack` (D936) : zip, tar, tar.gz, gz, sans rar. Chemin hors du dossier refusé. |
| D320 | `table_inspect` | Repris par la sonde (D944). `expected_columns` absente = `import-schema-changed`. |
| D321 | `rows_filter` | Repris par `sql` (D936). |
| D322 | `ontology_import` | Absorbé : c'est la fin de tout import. `max_closures_pct` (20 %) protège tout import snapshot (`ingest-suspicious-closures`). |
| D344 | Le pipeline est un import étendu | Remplacée par D571 puis D934, retirée (Shan, 2026-11-22). La migration 000168 retire les `steps:` des imports et arrête leur planification. |
| D345 | Exécution par un worker de jobs, file Postgres | Remplacée par `pipeline_jobs` (D573) et les exécutions enchaînées (D575). |
| D346 | Reprise par étape | Remplacée par la reprise par tranche (D1303). |
| D347 | Écriture en bloc | En vigueur : `create_many_with`, `update_many_with`, lots de 5 000 lignes, `ROWS_MAX` à 250 000. |
| D348 | L'aperçu est le même calcul, sans commit | Remplacée par D577 : le delta est l'aperçu. |
| D349 | Ne rien refaire si la source n'a pas changé | En vigueur : `skip_if_unchanged` par empreinte, `ETag` et date de la source (D1304, D1305). |
| D350 | Journal de provenance après le commit, par lots | En vigueur : `changes::deferred` et `flush`, lots O2 de 1 000, `history_retention_days` à 3 650 jours. |
| D351 | Upload : zip, mapping à l'upload, carto | Proposée, non codée (§7) : écran de correspondance prérempli et conversion `geocode`. |
| D352 | Sources connectées, identifiants au coffre | Remplacée par D791 : ressource `connectors`. Liste d'hôtes privés par org, posée par l'admin plateforme (Q-P2). |
| D353 | Transformations : le mapping d'abord, un moteur SQL plus tard | Levée par D557 (`operational-platform.md`) : DataFusion (D572). |
| D354 | Mapping versionné, migration par rejeu | Non codée pour les imports. Les pipelines de transformation ont leurs versions, avec auteur. |
| D355 | Studio du pipeline | Amendée par §6.3 : studio `/pipelines/:id` en graphe SVG en lecture seule, coquille D222, tiroir Versions D221. |
| D356 | Événement `import.applied` vers les flows | Remplacée par D578 : `dataset.committed`, `dataset.synced` et `dataset_trigger`. |
| D357 | Ce qu'on garde de D317–D322 | D317 retiré, D318 gardé en partie, D319–D321 repris par le moteur, D322 absorbé. |
| D358 | Lexique dédié | Pipeline, Étape, Exécution, Connecteur et Table sont dans `design-system.md` §7. Origine, Correspondance, Aperçu et Rejeu n'y sont pas. |

### D569 — Table versionnée par transactions
Parquet sur S3, `datasets` et `dataset_transactions` dans PostgreSQL. Pas d'`update`. La liste des fichiers vient des métadonnées Iceberg (D1311, D1312). Un fichier envoyé par parties est un CSV ou un Parquet, reconnu à ses premiers octets. Un Parquet garde ses types : le serveur lit seulement son pied de fichier (16 Mio au plus), et le worker de pipelines écrit ses lignes dans la Table.

### D570 — Une ligne n'est pas forcément un objet
Une entité utile monte dans l'ontologie, le reste demeure dans une table lue en SQL.

### D571 — Le pipeline devient le contenant, l'import sa dernière étape
Remplace D344. La forme du document est remplacée par D934. Les traitements SQL sont devenus des étapes `sql` puis `write` (migration 000166).

### D572 — Moteur : DataFusion, SQL seul
SQL hostile : session limitée, refus sur le plan logique, liste blanche, mémoire bornée (§3.8).

### D573 — Deux jobs, deux zones de confiance
Serveur pour les origines et la synchro, `pnex-pipeline-worker` pour le calcul, sans secret ni réseau externe.

### D574 — Lignage écrit par l'exécution
`dataset_transaction_inputs` donne amont, aval, péremption et saut. « Pas de lignage par colonne » est levé, et une arête externe peut être déduite ou déclarée avec son origine (`catalog.md` D1192, D1193, proposées, à coder). Un `write` reçoit les seules Tables d'où viennent ses lignes, à travers les tables de travail (`catalog.md` D1221).

### D575 — Ordonnanceur à dépendances
On planifie une cible. L'amont périmé est recalculé dans l'ordre, un cycle est refusé.

### D576 — Contrôles au commit
Un contrôle bloquant annule la transaction. L'aval garde sa dernière version valide. Étendue par `catalog.md` D1194 (sept familles, horaire, incident), à coder.

### D577 — Synchro ontologie : delta par propriété
Delta entre deux transactions, par entité planifiée (Q-P8). Une édition survit tant que la source ne change pas.

### D578 — Batch, puis incrémental ; les flows reçoivent un événement
`snapshot` à chaque run. Pas de streaming. `dataset.committed` et `dataset_trigger` remplacent D356.

### D934 — Un seul document : le pipeline
Toute ingestion est un pipeline YAML. Bornée par D998 : pas de lien déduit dans un pipeline sans ligne d'écart. Choix de Shan (2026-11-21) : une seule sorte. `/api/v1/pipelines` sert le pipeline d'org : versionné, `tests:` facultatifs mais joués avant l'enregistrement, réponses écrites dans le document. Il lit tout hôte public derrière la garde R8, la cadence D938 et le quota de l'org. `share` et `schedule` lui sont refusés. Son `after` nomme des pipelines de l'org. Son horaire reste hors du document (D575). Choix de Shan (2026-11-22, Q-PE2) : il peut naviguer (`browse`) aux conditions de D782, avec le droit `browse:use`. Son `call` nomme une fonction Starlark de l'org (`<nom>`, version courante, `def handle(rows)`) ou d'un pack (`<pack>/<nom>`).

### D935 — Tout intermédiaire est une table de travail
Une table de travail vit le temps du run, en mémoire ou dans un fichier temporaire. Amendée par D1300 (Parquet sur S3, codé).

### D936 — Étapes fermées
`enumerate`, `fetch`, `browse`, `extract`, `unpack`, `read`, `sql`, `call`, `write`. `model` s'y ajoute (D841). Choix de Shan (2026-11-22) : `connector` s'y ajoute. Elle lit un connecteur de l'org (requête, REST ou boîte d'un webhook) en un fichier CSV, pour un `read`. Son curseur avance seulement quand l'exécution réussit (`pipeline_cursors`). Remplace les étapes de D317–D321.

### D937 — État par élément, un seul registre
`track: true`, `pipeline_items`, états `done`, `empty`, `failed`, `waiting`, `retry_after`.

### D938 — Cadence par hôte
`every` et `pause` par hôte. Sur `connector`, `every` compte par connecteur (D1379). Un refus arrête la passe et met l'hôte en pause. Amendée par D975 (`object_hosts`).

### D939 — Des lecteurs de format, jamais de fournisseur
`csv`, `json`, `xml`, `html`, `ical`, `lines`, `binary`, `xlsx`, `parquet`, `git`, `code`. Fuseau IANA, conversions dans le pipeline seulement.

### D940 — Starlark en dernier recours
`call` dans le worker, sans réseau ni secret. Un `call` répété devient un lecteur.

### D941 — Cibles d'écriture
`table`, `objects`, `time_ranges`, `proposals`, `media`, `ask`, `detections` (règles de détection, `detection-rules.md` D1471). Pas de cible `series` (choix de Shan, 2026-11-23) : une série s'écrit en `table` et se lit en `sql`. Les champs du mapping par source sont supprimés.

### D942 — Hôtes déclarés, secrets par connecteur
`hosts` obligatoires, egress par adresse. Un pipeline de pack peut nommer une clé du coffre, envoyée à ses seuls hôtes.

### D943 — Deux zones de confiance, inchangées
Le serveur va chercher, le worker calcule (§3.2).

### D944 — Une sonde sur toute étape
Lecture jusqu'à une étape, sur un élément, sans écriture : `POST /pipelines/probe`. Les écritures sont retirées, rien n'est gardé. Une navigation (`browse`) avant l'étape est refusée. Le studio la lance sur le brouillon, enregistré ou non : le contrôle rend les étapes où elle peut s'arrêter (`probes`).

### D945 — Tests en YAML
`tests:` avec `given` et `expect`, rejoués sans réseau. Un pipeline livré sans test échoue.

### D946 — Un ordonnanceur
Les balayages par domaine disparaissent. Les pipelines des packs gardent leur balayage par minute, qui applique `after` et l'ordre des tables (§3.9). Ils n'entrent pas dans les exécutions enchaînées (choix de Shan, 2026-11-23).

### D947 — Un pack est un dossier
`packs/<pack>.yaml`, `packs/<pack>/pipelines/`, `packs/<pack>/fixtures/`. Requêtes et fonctions restent dans le YAML du pack.

### D948 — Requêtes nommées
`queries:` d'un pack, jouées par `POST /analysis/named/{pack}/{key}` sous les droits de l'appelant.

### D949 — Méthodes d'analyse génériques
Mesure autour d'événements et chaînes candidates vont vers `/analysis`. Les séances anormales sont un `sql`.

### D950 — Sources poussées
Un terminal ou un modèle externe qui envoie des lignes est un webhook (D795). Les routes `/mt5/*` sont gardées (choix de Shan).

### D951 — La garde voit les fournisseurs
`engine_genericity` refuse un hôte public en littéral. La dette `HOST_DEBT` est vide depuis PE9 (2026-11-23). Choix de Shan (2026-11-23) : les réseaux de profil vont dans le pack. Un fichier `packs/<pack>/networks/<clé>.yaml` déclare les domaines, les formes d'une page de profil et d'une liste d'employés, et les mots réservés. Pour une plateforme vidéo, il déclare aussi les pages lues d'un compte, les sites autorisés et les adresses d'un post. Seuls les packs livrés comptent : une org ne peut pas élargir ce qu'est un profil (D779, D976). Il déclare enfin le lecteur des posts : réponses lues, formes, sous-titres (`browser-agents.md` §3.7). Le serveur envoie ce plan à l'agent avec la mission.

### D952 — Remise à zéro
Tables des anciens chargeurs supprimées et rechargées par les pipelines. Routes retirées = `feat(api)!`.

### D953 — Décisions remplacées
D317–D322, D344, D571 (forme), D540, D780 (format séparé), D807–D809, D889, D847–D849 (routes MT5).

### D972 — Un pack neutre : actualités, sources, salons
Types `news_item`, `news_source`, `show`. Aucun thème ni source livré.

### D973 — La prospection et le CRM s'appuient dessus
La presse GDELT écrit des `news_item`. `crm` 4.0.0 étend `show` et supprime les chiffres de salon.

### D974 — Lecture : la requête d'ontologie, pas de route dédiée
`POST /api/v1/ontology/query`. Route dédiée seulement si une mesure le demande.

### D975 — Les hôtes des sources de l'org
`object_hosts` ouvre les hôtes des objets de l'org, jamais pour un secret.

### D995 — Une étape `browse` met le run en pause
Ligne en `waiting`, reprise par la fin de la navigation, aucun worker bloqué. Choix de Shan (2026-11-23, PE5.5) : une règle de site est un pipeline d'org `key: site_rule`. Il contient un `enumerate` dont l'axe `asked` porte les paramètres, puis un `browse`, sans `write` : les extraits restent dans le journal. La règle garde son id. `/site-recipes` disparaît. Les exécutions passent sous `/navigations`. Les droits `site-recipes:*` laissent la place à `pipelines:*` et à `browse:use`. `POST /pipelines/{id}/runs` donne ses lignes à l'axe `asked` dans `rows` (100 au plus). Un document avec un axe `asked` exige `rows`. Un document sans cet axe les refuse.

### D996 — Les finalités deviennent des étapes génériques
Captures, liste d'employés, recherche et relations deviennent des pipelines. Amendée par D998 : score et rattachement vont aux flows.

### D997 — Une ligne peut redemander le pipeline (`write: ask`)
Lignes redemandées après le run, dans l'agent du même membre. Selon D998, un flow décide de la suite.

### D999 — Collecte en pipeline, tout le reste en flows
Nœuds `ontology_trigger` et `pipeline_ask`. `pipeline_ask` demande à un pipeline de pack, ou à un pipeline de l'org (D1379) avec les droits de la personne qui a déployé le flow. Le pipeline collecte, trois flows du pack scorent, rattachent ou relancent.

### D1000 — Lire une fois, ou relire tous les N jours
`again_days: N` sur une énumération suivie, 1 au moins.

### D1050 — Un import devient un pipeline d'org
Choix de Shan (2026-11-24). La table `object_imports` et les routes `/ontology/imports` disparaissent (`feat(api)!`). L'étape `write objects` reprend ce que faisait l'import :
- delta entre transactions de Table : une édition faite à la main tient tant que la source ne change pas la valeur. L'aperçu est la sonde (D944).
- `snapshot` et `close_missing`, avec la garde `max_closures_pct`.
- `observations:`, attachées à l'objet écrit (D941 reste vrai).
- droits de l'auteur, relus à chaque run (D303).

Chaque étape `write objects` garde une base : le dernier plan appliqué, dans `pipeline_object_bases` (org, pipeline, table d'entrée). Le run suivant compare ses lignes à cette base. Sans `snapshot`, la base garde aussi les objets absents du run : un run partiel ne perd rien. Sans base (premier run, mapping changé, base retirée par un effacement), le run compare ses lignes à l'ontologie : une édition faite à la main peut être écrasée une fois. Un pipeline de pack écrit avec le rôle Member. Le rôle d'une étape ne dépasse jamais le rôle du dernier membre qui a chargé une Table lue (SEC-93). Une Table chargée par un pack ou par un membre parti compte comme chargée par un Member.

Un fichier envoyé va dans une Table, puis un pipeline d'org la lit.

Au démarrage, le serveur convertit chaque import restant en pipeline d'org (choix de Shan, 2026-11-24) :
- Chaque import passe dans sa transaction, ligne verrouillée : deux pods ne convertissent jamais le même import. Un import qui échoue reste pour le démarrage suivant.
- Un import de pack devient la copie du pack. Si l'org l'a édité et que son mapping nomme un pipeline, la copie garde la version de l'org. Une édition de l'ancienne forme (URL lue par l'import) prend la version du pack.
- Un import d'org lit sa Table. Un import de fichier, d'URL ou d'API lit la Table au nom de l'import : l'adresse d'un import d'URL est perdue.
- La provenance `import:<id>@<n>` devient `pipeline:<id>` (objets, liens, versions de liens, observations). La Table est libérée. Les runs, leur journal et les builds de l'import sont supprimés.
- Un import sur Table sème la base de son pipeline depuis son dernier run appliqué, si le mapping n'a pas changé depuis.
- Un nom déjà pris par un pipeline de l'org reçoit le suffixe « (import) ».

La migration 000173 supprime les tables `object_imports` et `object_import_runs` seulement si `object_imports` est vide (choix de Shan, 2026-11-25). Sinon les tables restent, et la conversion au démarrage les vide : un release suivant les supprime. Sans table, la conversion ne fait rien. La migration supprime aussi les exécutions enchaînées qui nomment un import. La colonne `datasets.import_id` reste : la garde `table_reserved` la lit encore.

Un pack copie chaque import en pipeline d'org (choix de Shan, 2026-11-24) :
- La copie reprend les étapes du pipeline de pack. Elle garde son `write table`, car d'autres pipelines lisent cette Table. Puis un `write objects` écrit le mapping de l'import depuis les mêmes lignes.
- Un import de fichier devient un pipeline qui lit la Table au nom de l'import. Le membre envoie son fichier dans cette Table.
- La copie ne garde ni les `tests:` du pack (ils lisent les fixtures du pack), ni son `schedule`. Elle prend la récurrence de l'import. Son `after` nomme les copies des imports que l'import attendait (choix de Shan, 2026-11-24).
- Un `call` de la copie nomme la fonction du pack en entier (`<pack>/<nom>`).
- Une exécution d'un pipeline d'org garde le journal de ses étapes, comme une exécution d'import (D944).
- `pipelines.pack` nomme le pack qui a écrit la copie. Une version sans auteur écrite par le pack écrit avec le rôle Member, à la main comme à l'horaire. Dès qu'un membre l'édite, elle écrit avec le rôle de ce membre.
- À la mise à jour du pack, une copie que l'org n'a pas éditée prend le nouveau document. Une copie éditée reste, sauf si l'org la reprend (D424). `pack_written` garde le dernier document écrit par le pack.
- Un `write objects` peut n'écrire que des `observations:` sur des objets déjà présents.
- Les objets écrits par un pipeline d'org portent les marquages des Tables que lit son `sql` (D802).

### D1240 — Question bornée sur les Tables, sans pagination
Choix de Shan (2026-12-14), codé. Un flow peut jouer une requête nommée sur les Tables (D948), par le moteur de `/analysis` et sous les droits de qui déploie. Un résultat de plus de 500 lignes ou 1 Mio est une erreur, jamais un résultat coupé (§3.7). La requête vient d'un pack, de l'org ou du nœud. Le droit d'analyse suffit pour l'écrire dans un nœud.

### D1241 — Consommateur de Table : `table_consumer`
Choix de Shan (2026-12-14, précisé le 2026-12-19), codé. Un nœud source parcourt une Table page par page. Son curseur suit les transactions. Il avance quand le flow a fini la page, par le jeton de livraison de D1294 : le nœud `table_ack` est abandonné. Le flow reçoit les ajouts et les remplacements, pas les suppressions. Le nœud affiche son retard. Une org déploie 20 consommateurs au plus. Le worker lit le Parquet, jamais le runtime (D573).

### D1242 — Protection du temps réel et droits
Choix de Shan (2026-12-14), codé. Les pages d'un consommateur passent derrière les événements des devices et des triggers. Les droits de qui déploie sont relus à chaque page. Un curseur sur une version purgée arrête le nœud, et un humain choisit la reprise. Un `table_consumer` déployé ajoute une arête Table → flow au lignage, comme `dataset_trigger` (D1089). Un pool de runtime séparé pour les flows de fond reste possible plus tard, sans changer le modèle.

### D1335 — L'année en cours de HistData vient des fichiers mensuels
Choix de Shan (2026-12-17). HistData publie le fichier d'une année après sa clôture. Il retire plus tard les fichiers mensuels de cette année. Le pipeline `histdata_m1_months` lit donc les mois clos des 12 derniers mois. Le pipeline `histdata_m1` lit toujours les années closes. Les deux écrivent dans `histdata_m1` avec `key: [instrument, ts]` : une bougie déjà présente n'est pas réécrite. Le fichier annuel ajoute seulement les bougies qui manquent.

### D1535 — Un élément suivi n'entre qu'une fois dans une Table
Codé (2026-12-26, O102). Une écriture et la marque « lu » de ses éléments sont deux transactions. Un serveur arrêté entre les deux faisait relire et ajouter les mêmes lignes. Une écriture garde donc les éléments qu'elle contient (`dataset_transactions.items`). L'exécution suivante reconnaît un élément déjà ajouté, le marque lu et n'ajoute rien. La règle vaut pour une Table sans `key`, `by` ni `replace`. Limite : un document qui ajoute le même élément à la même Table en deux étapes perd la seconde si le serveur s'arrête entre elles. Aucun pack livré ne le fait.

### D1536 — Un calendrier retire les dates que sa source retire
Codé (2026-12-26, O107). `write.time_ranges.withdraw` nomme un préfixe d'`external_id`. Après une lecture sans ligne refusée, les plages à venir de ce préfixe, écrites par un import et absentes de la source, sont supprimées. Une date passée reste. Si la source ne nomme aucune date à venir, rien n'est supprimé : la page a sans doute changé de forme. Les calendriers de la Fed, de la BCE, de la Banque d'Angleterre, de la Banque du Japon et du BLS l'emploient.

### D1538 — L'horloge de HistData suit l'Europe depuis 2019
Accord de Shan (2026-12-26, O106). Jusqu'en 2018, HistData écrit l'heure de New York. Depuis 2019, son horloge a cinq heures de retard sur Londres et change aux dates de l'Europe. Les trois pipelines HistData appliquent cette règle par une étape `sql`. Un mois publié incomplet se relit après 30 jours (`again_days`, O103).

**Attention :** réparez les lignes déjà chargées avant de livrer cette version. La Table écarte une ligne déjà vue par `[instrument, ts]`, donc elle garde l'ancienne heure à côté de la nouvelle.

### D1607 — Un pipeline continu est un pipeline
Choix de Shan (2026-12-30), codé. Même éditeur, mêmes droits, même suivi. Ni page à part, ni nœud de flow. Précise D578 : le batch reste la règle, le continu sert un résultat en secondes (`operational-platform.md` D1059).

### D1608 — La source est le flux d'une Table
Codée. Une tâche unique suit les écritures validées d'une Table, dans leur ordre, et publie leurs lignes dans Iggy. Elle tourne seulement si un pipeline continu lit la Table. Une ligne publiée est donc toujours dans la Table, même si Iggy était arrêté au moment de l'écriture. Chaque message porte la position de son écriture : après un arrêt, la tâche lit le dernier message et reprend après lui. Toute source qui remplit une Table devient ainsi une source continue, sans connecteur propre à Arroyo.

Choix de Shan (2026-12-30) : la première source est la Table qu'un outpost remplit. La télémétrie des appareils vient après. Un outpost n'envoie jamais les événements bruts (`live-monitoring.md` D1393) : le pipeline continu lit donc des séries déjà agrégées par pas de temps. Un flux garde ses lignes 24 heures : c'est l'arrêt le plus long sans perte.

### D1609 — L'auteur écrit un `SELECT`, PNeX écrit le reste
Codée. PNeX génère les déclarations de source et de sortie. Le SQL suit D572, avec les fenêtres en plus (`tumble`, `hop`, `session`).

**Danger :** Arroyo relit le texte avec son propre dialecte. Un texte que deux dialectes coupent autrement laisse passer des instructions de l'auteur (SEC-163). Le worker refuse donc un préfixe de guillemet (`Q'…'`, `r'…'`), une barre oblique inverse, un commentaire et un point-virgule hors des guillemets.

### D1610 — Le résultat passe par Iggy, puis s'écrit par clé
Codée. Arroyo n'écrit ni sur S3, ni dans PostgreSQL. Le serveur lit les résultats et les commite dans la Table, une fois par clé.

### D1611 — Le worker surveille par les points de reprise
Codée. Un point de reprise terminé est la seule preuve de marche. Sans lui à temps, le worker arrête le groupe et relance depuis l'état.

### D1612 — Arroyo vient du dépôt officiel, avec le connecteur Iggy de la PR #1259
Choix de Shan (2026-12-30). La version est figée par commit, sans modification du code. Le build retire tous les connecteurs sauf Iggy, et vérifie que les autres sont refusés (SEC-163). PNeX forke et propose sa propre PR seulement si ses essais échouent. Ils passent (journal du 2026-12-30).

### D1613 — Un pipeline continu se démarre et s'arrête
Codée. Un pipeline continu ne se lance pas, ne se planifie pas et n'entre pas dans une exécution enchaînée. Une personne le démarre, avec `pipelines:run`. Il ne compte pas dans le plafond d'exécutions de l'org (D1086), car il ne finit pas. L'assistant et MCP ne peuvent ni le démarrer ni l'arrêter.

### D1614 — Trois pipelines continus par org, 1 Go chacun
Provisoire, en attente du choix de Shan (§7). `STREAMS_MAX` borne le nombre, `PNEX_ARROYO_MEMORY_MB` borne la mémoire. Un processus trop gros s'arrête et reprend.

## 6. Interfaces

### 6.1 Document d'un pipeline du moteur

```yaml
key: histdata_m1
hosts: [www.histdata.com]
schedule: 5m
steps:
  - enumerate:
      as: parts
      track: true
      cross:
        - { setting: markets.histdata_pairs, as: pair }
        - { periods: year, from_setting: markets.histdata_from, closed_only: true, as: year }
  - fetch:   { for_each: parts, url: "https://www.histdata.com/…/{{pair}}/{{year}}", every: 5m, as: page }
  - extract: { from: page, form: "#file_down", as: form }
  - fetch:   { for_each: form, method: post, url: "https://www.histdata.com/get.php", form: "{{form}}", empty: settled, as: zip }
  - unpack:  { from: zip, entries: ["*.csv"], as: csv }
  - read:
      from: csv
      format: csv
      header: false
      delimiter: ";"
      columns:
        - { name: ts, type: timestamp, format: "%Y%m%d %H%M%S", timezone: America/New_York }
      as: bars
  - write: { from: bars, table: { name: histdata_m1 } }
tests:
  - given:
      "https://www.histdata.com/…/XAUUSD/2015": fixtures/page.html
    expect: { columns: [pair, ts, open, high, low, close], rows: 3 }
```

| Champ | Rôle |
|---|---|
| `requires` | Réglages qui doivent être remplis, sinon le run ne lit rien |
| `object_hosts` | Adresses des objets de l'org dont les hôtes sont joignables (D975) |
| `large` | Gros fichiers, seulement si un admin a fixé le quota de l'org (SEC-82) |
| `enumerate.cross[].periods` | Pas d'un axe de périodes : `hour`, `day`, `week`, `month`, `quarter`, `year` (D1087) |
| `enumerate.progress` | Axe de progression, si ce n'est pas l'axe de périodes au pas le plus large (D1087) |
| `concurrency` | `runs` et `items` simultanés, 1 et 1 par défaut, bornés par le plafond de l'org (D1086) |
| `enumerate.per_run` | Lignes prises par passage, 10 par défaut. Sans `per_run`, toutes les lignes demandées passent |
| `fetch.secret` | Clé du coffre (paramètre, en-tête ou jeton OAuth2), pipeline de pack seulement |
| `fetch.proxy` | Clé du coffre qui porte l'URL d'un proxy |
| `fetch.parts` | Parties d'un fichier, jointes dans l'ordre. Une partie absente après la première termine le fichier |
| `fetch.pages` | Numéro de page jusqu'à une page vide, `max` au plus |
| `write.table.key` | Colonnes qui nomment une ligne : une ligne déjà vue est écartée |
| `write.table.checks` | Contrôles de D576 sur les lignes à écrire. Un contrôle en échec n'écrit rien (`pipeline-check-failed`). `max_drop_pct` exige `replace` |
| `write.table.retain_days` | Jours de lecture d'une version remplacée par `as_of`, de 1 à 3 650. Le run écrit aussi le lignage des tables lues par ses étapes `sql` (D574) |
| `write.table.once_per_run` | Un seul commit par exécution pour tous les éléments suivis (D1333). Interdit avec `replace` et `key` |
| `write.time_ranges.withdraw` | Préfixe d'`external_id`. Une date à venir de ce préfixe que la source ne nomme plus est supprimée (D1536) |
| `sql.columns` | Colonnes d'une table absente, lue vide |
| `stream.tables` | Pipeline continu : nom SQL, Table suivie et sa colonne de temps (`time`), 4 au plus |
| `stream.late` | Attente des lignes en retard, `10s` par défaut, `1h` au plus |
| `stream.sql` | Un seul `SELECT`, avec les fenêtres `tumble`, `hop` et `session` |

```yaml
key: load_by_host
steps:
  - stream:
      as: loads
      tables: { m: { table: Mesures, time: at } }
      sql: "SELECT w.start AS at, host, n FROM (SELECT tumble(interval '1 minute') AS w, host, count(*) AS n FROM m GROUP BY 1, 2)"
  - write: { from: loads, table: { name: Charge par hôte, key: [at, host] } }
```

Réglages du pipeline continu :

| Réglage | Rôle |
|---|---|
| `PNEX_ARROYO_BIN` | Worker : chemin d'Arroyo. Vide : ce worker ne lance aucun pipeline continu |
| `PNEX_ARROYO_SLOTS`, `PNEX_ARROYO_MEMORY_MB` | Worker : pipelines à la fois (3) et mémoire de chacun (1 024) |
| `PNEX_ARROYO_IGGY_PASSWORD` | Serveur et worker : mot de passe du compte `pnex-arroyo`, que le serveur crée |

Tables : `pipeline_streams` (état et programme), `pipeline_stream_keys` (résultats déjà écrits), `dataset_streams` (dernière écriture publiée), `pipeline_stream_leftovers` (états d'Arroyo à supprimer). Objets : `org_<id>/pipeline-streams/<pipeline>/<epoch>/`. Iggy : flux `pnex-tables`, sujets `t-<Table>` et `r-<pipeline>`.

### 6.2 Routes

| Route | Effet |
|---|---|
| `GET/POST /api/v1/pipelines`, `…/{id}`, `…/{id}/versions` | Pipelines d'org et leurs versions |
| `POST /api/v1/pipelines/validate` | Vérifie un document, joue ses tests, rend `PipelineCheck` |
| `POST /api/v1/pipelines/probe` | Sonde : lit un document jusqu'à l'étape `step`, sur un élément, sans écriture. Rend le journal des étapes et 20 lignes en texte (`pipelines:run`) |
| `POST /api/v1/pipelines/{id}/runs` | Lance un run (job en file) |
| `PUT /api/v1/pipelines/{id}/schedule` | Horaire d'une cible |
| `GET /api/v1/pipelines/{id}/stream`, `POST …/stream/start`, `POST …/stream/stop` | État, démarrage et arrêt d'un pipeline continu (D1613) |
| `GET/POST /api/v1/data-builds`, `…/plan` | Exécutions enchaînées |
| `/api/v1/datasets…` | Tables, transactions, échantillon, profil, fraîcheur, identité, lignage, envoi par parties |
| `/api/v1/connectors…`, `POST …/{id}/secret`, `POST …/{id}/test` | Connecteurs |
| `POST /api/v1/hooks/{id}` | Entrée d'un webhook (`Public`, signature) |
| `GET /api/v1/analysis/named`, `POST …/{pack}/{key}` | Requêtes nommées |
| `PUT /api/v1/system/orgs/{org_id}/connector-hosts` | Hôtes privés d'une org (admin plateforme) |
| `PUT /api/v1/system/retention/history` | Rétention de `object_changes` (admin plateforme) |

Les routes d'observation et de graphe sont dans `pipeline-observation.md` §6.2.

### 6.3 Écrans

`/pipelines` a trois onglets : Pipelines, Tables, Connecteurs. La liste des pipelines montre les pipelines d'org et de pack, avec leur origine, leur état, leurs dernières fins, leur position en une ligne et leur prochain run. Un pipeline en échec ou en pause dit dans sa cellule d'état ce qu'il touche à un niveau (D1089). Les exécutions enchaînées passent dans la page de leur cible.

La page d'un pipeline a trois modes dans son en-tête :
- **Observer**, par défaut. Une carte de synthèse montre l'état, sa raison, l'élément en cours, la position selon sa sorte, le prochain run, la fin estimée et le débit. La couverture suit, sur toute la largeur, s'il y a un axe de progression. Puis les exécutions, avec une barre par run : la durée de chaque étape, à l'échelle du run le plus long de la page. À côté : horaire et parallélisme, erreurs groupées par code avec l'action « Reprendre les éléments en échec », Tables écrites, pause d'hôte. Sans `datasets:read`, Observer montre seulement le journal.
- **Modifier** : le graphe d'étapes et le texte (D1088), la sonde, les tests, l'horaire et le parallélisme. La colonne a trois onglets : Étape, Code et Planification. « Colonne », « Versions » et « Enregistrer » n'apparaissent que dans ce mode.
- **Lignage** : le graphe de l'amont, du pipeline et de son aval (`pipeline-observation.md` §3.16, D1089). L'aval montre 8 voisins par page. Un pipeline de l'aval ouvre son propre aval : 8 voisins, puis « et N autres ». Les voisins cachés sont comptés en bas. La troisième ligne d'un voisin dit son état : état du pipeline, « En retard » pour une Table, « Arrêté » pour un flow. L'état est aussi dans le point de couleur et l'infobulle. Chaque lien d'un pipeline dit la Table lue ou écrite (« lit erp_orders », « écrit ventes »), choix de Shan (2026-12-05). `LineageNode` porte `via`, la liste de ces Tables, sans compte de lignes. Deux pipelines sont voisins quand l'un écrit une Table que l'autre lit, d'après les arêtes enregistrées et les transactions. `via` nomme seulement les Tables que l'appelant peut lire, marquages compris. Une Table cachée garde le voisin et laisse `via` vide. La boîte centrale montre le nom, l'état, les sortes d'étapes dans l'ordre et la dernière exécution (« Dernière exécution 22:00, 214 lignes »), choix de Shan (2026-12-05). `ObjectLineage` porte `last_run`, pour un pipeline seulement.

L'état d'un pipeline s'affiche dans l'en-tête, à côté du nom, dans les trois modes (choix de Shan, 2026-12-05). La pastille est verte si le pipeline est à jour, rouge s'il est en échec, grise sinon. Son infobulle donne la raison. Elle lit `GET /pipelines/board?pipeline=<ref>`. Observer garde la raison et l'élément en cours, sans autre pastille. Une seconde pastille montre l'exécution enchaînée en cours (pipeline d'org) ou le pack et sa version (pipeline de pack). « Exécuter » apparaît dans tous les modes d'un pipeline d'org.

La page d'un pipeline de pack a la même coquille d'éditeur (D222). Ses modes sont Observer, Lire le document (le YAML livré, en lecture seule) et Lignage. Elle n'a pas « Exécuter ». L'en-tête montre le pack et sa version, et le bouton des étiquettes. `PackPipeline` donne `steps`, les sortes d'étapes dans l'ordre.

La page d'une Table, d'un type d'objet ou d'un flow a aussi un mode Lignage, avec le même graphe centré sur elle (D1089).

`/pipelines/tables/:id` montre une table. Pas de lecteur commun D220, pas de « Reprendre au traitement N ».

### 6.4 Compaction

Voir `large-volume.md` §6.4.

### 6.5 Requêtes nommées sur un connecteur

Voir `connectors.md` §6.5.

### 6.6 Consommateur de Table (D1241–D1242)

| Message de `table_consumer` (`topic`) | `payload` |
|---|---|
| `table.rows` | tableau de lignes, 500 lignes et 1 Mio au plus |
| `table.reset` | un `snapshot` remplace la vue, ses lignes suivent en `table.rows` |

| Code | Cas |
|---|---|
| `table-consumer-limit` | déploiement de plus de 20 `table_consumer` dans l'org |
| `table-cursor-purged` | le curseur pointe sur une version purgée |
| `table-page-stuck` | le runtime s'est arrêté 5 fois sur la même page |

Le nœud appelle `POST /internal/flow/events/table-page`, avec le jeton du runtime. `finished` nomme la page finie, `start` dit un démarrage, et `last` un arrêt.

### 6.7 Grand volume

Voir `large-volume.md` §6.7.

## 7. Reste à faire

Le reste à faire des connecteurs, du grand volume et de l'observation est au §7 de leur document.

**Lots du moteur non finis :**

- PE8 (choix de Shan, 2026-11-24) : fait le 2026-11-25.
  - La mesure autour d'événements et les chaînes candidates sont des routes génériques de `/analysis` (`analysis.md` §5). Chaque lecture garde son stockage. Les causes restent celles des paires des packs. `/markets/instruments/{id}/event-study` et `/markets/chains` sont retirées. market-advisor lit `/analysis/chains`.
  - La synthèse quotidienne (D814) est l'action `session_summary` d'une règle d'org (`analysis.md` D829). `session_summary` et `move_notify_channels` sont retirés.

**Écarts connus du moteur :**

- Un événement archivé par un membre peut être recréé au run suivant : clé d'unicité sur les archivés, générique.
- Les lignes passent au bac à sable Starlark en JSON : une table large de 200 000 lignes peut dépasser 64 Mo.
- Pas de fonctions JSON ni de tableaux dans la liste blanche du worker.
- Marchés de prédiction : formes des réponses non vérifiées en réel (hôtes bloqués depuis la France).
- LinkedIn : lecture du titre par heuristique, relations plafonnées à 1 000 personnes, état « je suis en relation » (D977) non posé par la collecte.
- Non vérifié : `read` + `sql` sans `call` pour un JSON très imbriqué, coût de `browse` depuis l'ordonnanceur, débit de `write objects` face à `PLANNED_MAX`, graine stable du tirage d'instants.

**Lire une Table depuis un flow (§3.7, D1240–D1242) :**

- Le worker fait un travail à la fois. Une longue étape de pipeline retient les questions des flows, qui échouent après 60 secondes. Elle retient aussi les pages des consommateurs, qui arrivent plus tard. Un second worker lève cette limite.
- Un déploiement ne vérifie pas que la Table nommée existe. Le premier appel le dit (`analysis-table-unknown`).
- Une question déployée n'ajoute pas d'arête Table → flow au lignage.
- `table_consumer` n'annonce ni suppression ni effacement. La transaction `delete` (D569) n'existe pas encore dans le code.
- Après `table-page-stuck`, un nouveau déploiement reprend la même page. Pour la sauter, changez `from`, ou recréez le nœud.
- Une page donne un message par lot de lignes. Un nœud `json_split` sans clé la découpe, ligne par ligne.

**Imports et tables :**

- D351 et D354 non codées. Statut de D351 (zip à plusieurs fichiers à l'upload) à vérifier dans `import_read`.
- Pas de transaction `delete`. Quota de 20 Go en constante, pas par tier.
- Un client arrêté recommence son envoi depuis le début.
- Une étape à la fois par exécution enchaînée.
- Retrait des imports (D1050) : fait (2026-11-25). Suites :
  - `dataset.synced` après une étape `write objects` (D578) : fait (2026-11-25).
  - Colonnes d'identité d'une Table lue par une étape `write objects` (§3.11) : fait (2026-11-25). L'enregistrement du pipeline les déclare.
  - Rôle d'écriture d'une étape `write objects` (SEC-93) : fait (2026-11-25). L'étape écrit avec le plus bas rôle entre l'auteur de la version et le dernier membre qui a chargé chaque Table lue.
  - Un pipeline d'org ne refuse pas à l'enregistrement un mapping qui nomme une propriété inconnue ou une valeur sensible.
  - La vérification (D431) d'un pipeline d'org porte l'id du pipeline, pas son nom.
  - Un release après le déploiement sur dev et en prod : supprimer `object_imports`, `object_import_runs`, `datasets.import_id`, la conversion au démarrage, la garde `table_reserved` et `ImportRow`.
  - Trois tests de `e2e/tests/pipelines.spec.ts` échouent déjà sur `main` : le studio n'a plus `pipe-transform` ni la clé `pipe-sql` depuis D934, et le test du flow déployé demande le runtime des flows. À réparer à part.
- Compteurs (choix de Shan, 2026-11-25) : l'étape `write objects` écrit dans son journal ses compteurs (créés, mis à jour, fermés, liens, observations, avertissements) et ses 20 premiers avertissements (`manifest.written`). Un refus pour lignes en erreur donne ses 20 premières erreurs dans ses arguments.
- `fc_rs_xml` : vérifier qu'il passe par la table et protège les éditions depuis son portage en pipeline.
- Chart `pipelineWorker`, `NetworkPolicy` et `images.yml` jamais essayés sur un cluster.
- Retirer à la main les anciens horaires des imports France Compétences de l'org 4 sur dev.pnex.io.
- Jointure réelle 44,5 M × 38 M à mesurer sur dev.

**Limites de structure (audit du 2026-12-04, choix de Shan : questions ouvertes) :**

- Pipeline continu (D1607–D1614). Choix de Shan :
  - Nombre de pipelines continus par org, et mémoire de chacun (D1614). Le banc donne 119 Mo pour un flux simple.
  - Revenir à une version publiée d'Arroyo dès que la PR #1259 y entre.
- Position d'une source en flux : le moteur de lots n'en a pas. La capture de changements d'une base est décidée (`catalog.md` D1200), à coder. Une source en flux a besoin d'une position `stream` (décalage lu, retard).
- Dépôt de fichiers du client : un dépôt SFTP ou un compartiment du client n'est pas encore lu. La décision est prise (`catalog.md` D1199, lot DC1). Pour des documents, la forme est le média externe (`media.md` §3.15, D1380–D1390).
- Une seule énumération suivie, en première étape. Une liste, puis la fiche de chaque élément de la liste, ne se suit qu'à un niveau.

**Veille (pack `watch`, §3.14) :**

- Actualités : `news_item` porte seulement la date de publication. Besoin générique :
  - Événement annoncé : son état (annoncé, confirmé, reporté, annulé), sa date et son lieu. Une date inconnue reste vide.
  - Un fait, une fois : plusieurs articles sur le même fait doivent se regrouper autour de la source primaire. La similarité des titres ne suffit pas.
- Salons : le pack a le type `show` et les liens `exhibits_at` et `organized_by`. Aucun pipeline livré ne les remplit. Besoin générique :
  - Calendrier : un pipeline livré lit l'agenda d'un organisateur ou d'un annuaire de salons (flux, page, plan de site) et écrit des `show` (titre, dates, lieu, ville, pays, site). La clé est l'adresse du salon. Une relecture tous les N jours (D1000) suit les changements de date.
  - Exposants : un pipeline livré lit la liste des exposants d'un `show` (page ou fichier du site du salon) et donne une ligne par exposant (nom, stand, site, pays). Un flow rapproche chaque exposant d'une `organization` (`org_resolve`). Un rapprochement certain écrit le lien `exhibits_at` avec son stand. Un rapprochement douteux donne une proposition (D972). Un exposant sans rapprochement ne crée pas d'`organization`.
  - Hôtes : les sites des salons sont des adresses tenues par les objets de l'org. `object_hosts` doit donc lire aussi `show.url` (D975).
  - Rencontre sur place : un membre rencontre une personne ou une société à un salon. Le lien `met_at` part seulement d'une piste ou d'une opportunité (pack `crm`). Choix de Shan : étendre `met_at` à `person` et `organization`, ou toujours passer par une piste.
  - Lecture par une application externe : par `POST /api/v1/ontology/query` (D974), sans route dédiée. Exemples : les salons à venir par pays ou par ville, les exposants d'un salon et leur stand.
