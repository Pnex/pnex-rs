# Pipelines : ingestion, tables versionnées, connecteurs (D317–D358, D569–D578, D791–D797, D934–D1000, D1076–D1090, D1116–D1118, D1160–D1170, D1232–D1242, D1290–D1293, D1297–D1310, D1333, D1335, D1379)

## 1. Résumé

Un pipeline fait entrer des données externes dans PNeX. Il lit une source (fichier, page web, API, base, appels poussés), transforme les lignes et les écrit dans une table versionnée, dans l'ontologie ou dans des propositions. Le moteur connaît des transports et des formats, jamais une source : une source nouvelle est un fichier YAML d'un pack, pas une release. Les pipelines servent à l'ingestion. Faire et défaire les liens déduits reste à un flow ou à un humain (D998, `operational-platform.md` §3). Ce document est pour les auteurs de packs, les développeurs du moteur et les relecteurs de sécurité.

## 2. Concepts

- **Pipeline** : document YAML du moteur. Il porte `key`, `hosts`, `steps`, `schedule` et `tests` (D934). Un pack le livre dans `packs/<pack>/pipelines/<clé>.yaml`.
- **Pipeline d'org** : pipeline écrit par une org, servi par `/api/v1/pipelines`, versionné. Ses `tests:` passent avant chaque enregistrement (D934).
- **Étape** : une opération fermée d'un pipeline du moteur : `enumerate`, `fetch`, `connector`, `browse`, `extract`, `unpack`, `read`, `sql`, `call`, `model`, `write` (D936).
- **Table de travail** : résultat nommé d'une étape (`as`), lu par l'étape suivante (`from`, `for_each`). Elle vit le temps de l'exécution (D935).
- **Élément** : une ligne d'une énumération suivie (`track: true`). Son état est gardé entre deux exécutions (D937).
- **Table** : lignes versionnées par transactions, fichiers Parquet sur S3 et catalogue PostgreSQL. Le nom technique est `datasets` (D569, lexique Q-P7).
- **Écriture d'objets** : l'étape `write objects` d'un pipeline. Elle applique un mapping D301 aux lignes d'une table et écrit objets et liens dans l'ontologie (D577, D1050). Un import est devenu un pipeline d'org avec cette étape (D1050).
- **Exécution enchaînée** : une cible et ce dont elle dépend, exécutés dans l'ordre (`data_builds`, D575).
- **Connecteur** : accès enregistré à une base, une API REST ou un point d'arrivée d'appels signés. Ses identifiants restent au coffre (D791). Un pack peut le livrer en YAML, sans secret (D1232).
- **Webhook** : connecteur qui reçoit les appels signés d'un autre système (D795).
- **Requête nommée** : une requête à paramètres typés, livrée par un pack ou écrite par une org. Elle vise les Tables (D948) ou un connecteur (D1160, §3.10).
- **Dossier de requêtes** : chemin texte qui range une requête nommée dans un arbre, pour l'affichage seulement (D1233).
- **Pagination** : la façon de demander les pages suivantes à une API : `page`, `offset`, `cursor` ou `link` (D793, D1234).
- **Suite** : la valeur opaque `next` d'un résultat coupé. Le nœud `named_request` la reçoit pour lire les pages suivantes (D1235).
- **Question bornée** : requête nommée sur les Tables, jouée dans un flow, sans suite. Un résultat qui dépasse le plafond est une erreur (D1240).
- **Consommateur de Table** : le nœud de flow `table_consumer`. Il parcourt une Table page par page (D1241).
- **Curseur d'un consommateur** : sa position dans les transactions de la Table. Il est persistant, rangé sous l'id du nœud.
- **Page** : un message de flow dont le `payload` est un tableau de lignes.
- **Sonde** : lecture d'un pipeline jusqu'à une étape, sur un élément, sans écriture (D944).
- **Journal des exécutions** : une ligne par exécution d'un pipeline, des deux sortes, dans `pipeline_runs` (D1077).
- **Position** : ce qu'un pipeline a déjà lu de sa source. Sa forme suit la sorte de la source : éléments suivis, curseur d'un connecteur, boîte d'un webhook (D1078).
- **Partition** : les valeurs des axes d'une énumération suivie qui ne sont pas des périodes (`instrument`, `region`). Un axe `asked` n'en fait pas partie : il donnerait une partition par ligne demandée. Une énumération sans de tels axes a une seule partition (D1078).
- **Axe de progression** : l'axe de périodes qui mesure l'avancement d'une partition, par défaut celui au pas le plus large (D1087).
- **Complet jusqu'à** : la dernière période de l'axe de progression avant laquelle chaque élément d'une partition est `done` ou `empty` réglé (`complete_through`, D1078).
- **Débit mesuré** : éléments, lignes et octets par heure, comptés dans le journal des exécutions sur 1 h et sur 24 h (D1079).
- **Couverture** : l'état de chaque élément, rangé par période de l'axe de progression et par partition (D1081).
- **Parallélisme** : le nombre de runs d'un pipeline et d'éléments d'un run qui tournent en même temps (D1086).
- **Lignage** : les voisins d'un objet de données, à un niveau : ce qui l'alimente (amont) et ce qu'il alimente (aval). Un objet de données est une source, un pipeline, une Table, un type d'objet ou un flow (D1089).
- **Version** : l'ensemble exact des fichiers d'une Table après un commit. C'est un snapshot Iceberg (D1311). Chaque commit en écrit une.
- **Vue** : la version qu'une lecture voit, la version courante ou celle d'une date passée.
- **Pointeur** : la clé S3 du fichier de métadonnées courant, dans `datasets.metadata`. Il dit quelle est la version courante (D1312).
- **Petit fichier** : un fichier de la vue d'une Table dont la taille est inférieure à `small_bytes`.
- **Compaction** : une transaction de Table de sorte `compact`. Elle remplace des petits fichiers par des fichiers plus gros qui contiennent les mêmes lignes (D1116).
- **Lot de compaction** : un groupe de petits fichiers dont la taille totale ne dépasse pas `target_bytes`. Il donne un seul fichier de sortie et un seul job de step.
- **Clé de tri** : la liste de colonnes que la Table déclare pour trier ses fichiers compactés (`compact_sort`). Elle est facultative.
- **Collecte** : copie des octets d'une source vers la zone brute, sans les décoder (D1297).
- **Objet brut** : les octets d'une source, sans changement, rangés dans une suite ordonnée de parties sur S3 (D1309). Il ne change plus une fois fini.
- **Zone brute** : préfixe S3 d'une org qui garde ses objets bruts.
- **Partie** : un objet S3 de 64 Mio au plus, qui porte une plage d'un objet brut. Dans un envoi depuis un client (§3.12), un morceau du fichier envoyé.
- **Empreinte par parties** : sha256 de la suite des sha256 des parties d'un objet brut (D1305).
- **Tranche d'étape** : groupe d'objets, ou plage d'un objet, qu'un seul job traite. Le §3.18 dit « tranche ». À ne pas confondre avec la tranche d'un curseur (D1090).
- **Source de format** : lecteur de format (D939) qui donne des lots Arrow en flux à DataFusion.
- **Format découpable** : format qu'un worker peut lire à partir du milieu, par exemple Parquet ou un CSV sans compression.
- **Fichier de travail** : fichier Parquet d'une table de travail, écrit sur S3 pour une exécution (D1300).
- **Budget** : octets qu'une exécution peut collecter, décompresser ou écrire dans une étape. Il suit le quota de Tables de l'org et remplace une constante du code (D1301).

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

Les liens marqués D1160 et D1232 sont décidés, pas encore codés.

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

Chaque étape lit une table de travail et en écrit une. Une colonne `file` porte une clé de fichier, jamais des octets. Un corps de plus de 4 Mio va sur S3 (D1309). Le worker exécute `extract`, `read` et `unpack` (§3.18). Le budget de l'exécution borne la collecte et la décompression. Les lignes typées vont dans des fichiers Parquet sur S3, que `write` relit.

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

Une étape `browse` met la ligne en `waiting` et rend la main (D995). La fin de la navigation reprend le run à l'étape suivante. `browse` suit directement l'`enumerate`, sinon refus `browse_position`. Un redémarrage du serveur ne perd rien : la navigation finie retrouve sa ligne en base. Une navigation trop longue fait échouer la ligne, jamais le run. `keep: false` efface les extraits dès la reprise. `browser` nomme l'agent navigateur de l'org qui joue la navigation. `captures` donne la durée de conservation des captures d'écran et des PDF (`none`, `days:N`, `keep`, 30 jours par défaut). Les autres `hosts` du document sont les hôtes d'où la navigation peut prendre un PDF (11 hôtes au plus).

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

Seul ce qui change va vers l'ontologie. Une édition humaine survit tant que la source ne change pas cette valeur (Q-P6). Avec `person_wins: true` sur la propriété, la nouvelle valeur de la source devient une proposition (`ontology.md` D1452). Sans base (premier run, mapping modifié, base retirée par un effacement), la comparaison se fait à l'ontologie. C'est le seul chemin qui écrase une édition. La sonde montre avant le run ce qu'il écrira (D944).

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

Le serveur prend les exécutions des pipelines d'org dans `pipeline_jobs` et joue leurs étapes, comme celles d'un pipeline de pack. Au début de l'exécution, il relit les droits de qui l'a lancée : chaque cible d'écriture demande le droit de sa route (`ontology:write` pour des objets). Un pipeline d'org n'écrit jamais la table d'un import pas encore converti (`table_reserved`). Une étape `browse` joue dans l'agent navigateur de qui a lancé l'exécution (D782) et demande `browse:use`. À la reprise de la ligne, le serveur relit ses droits. S'il en a perdu un, la ligne échoue (`access-denied`). Un pipeline d'org ne peut ni partager vers une autre org (`share`), ni porter son propre horaire (`schedule`) : la route de planification s'en charge. Il peut attendre les réglages d'un pack (`requires`). Il peut nommer dans `after` d'autres pipelines de son org : une exécution enchaînée les lance d'abord, dans cet ordre (D1050). Les réponses de ses tests sont écrites dans le document (`given:`, `tables:` en CSV), 64 Ko au plus.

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

```mermaid
---
config:
  layout: elk
---
flowchart LR
  pg[postgres] --> q[Étape connector]
  my[mysql sous TLS] --> q
  rest[rest] --> q
  wh[webhook] --> box[(connector_inbox)]
  box --> q
  q -->|fichier CSV| rd[read]
  rd --> w[write]
  w --> tab[(Table)]
  tab --> obj[write objects]
```

Un connecteur a un nom, une sorte, une cible et ses identifiants au coffre (D791). Les sortes sont `postgres`, `mysql`, `rest`, `webhook` et `git`. Un pipeline lit seulement. Seul un connecteur `rest` écrit, pour l'écriture retour (`ontology.md` D1069). L'étape `connector` d'un pipeline d'org porte la requête. Son exécution demande `connectors:use`. Le résultat suit le chemin de tout fichier : table, objets, planification, événements.

- **SQL** : session en lecture seule, une seule instruction préparée d'abord, délai et plafond d'octets (500 Mo par défaut, 2 Go au plus). MySQL exige TLS (D792).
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

#### Connecteur `git` (D1360)

Un connecteur `git` désigne un serveur git : un hôte, un port, TLS et un jeton au coffre. L'étape `connector` nomme les dépôts :

```yaml
- connector: { as: raw, name: forge, git: { repositories: [shop/api.git], refs: [main] } }
- read: { as: commits, from: raw, format: git, records: commits }
```

- Sans `refs`, PneX lit la branche par défaut.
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
- **Dépôt qui bouge** : sans `by`, une branche qui bouge fait télécharger tous les dépôts de l'étape. Avec `replace: true` et `by: repo`, le run télécharge les seuls dépôts qui ont bougé. Il garde dans la Table les lignes des autres. `by` nomme la colonne qui porte le dépôt. Le résultat est égal à une lecture complète, même après un historique réécrit. Si le document, la liste des dépôts ou la version de PneX change, le run relit tout. `by` demande une seule source, un connecteur `git`, et `by` ou `key` sur chaque écriture. Une ligne ne doit pas dépendre de deux dépôts : un total par auteur se calcule par dépôt.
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

- **Sortes** : `sql` sur un connecteur `postgres` ou `mysql`. `http` et `graphql` sur un connecteur `rest` (D1160).
- **Paramètres** : les types de D948 (`text`, `integer`, `number`, `date`, `timestamp`, `uuid`, `choice`), et `table` pour une question aux Tables (`code-map.md` D1374). Une question aux Tables accepte aussi `json` : le SQL reçoit son texte entre guillemets, par exemple une erreur trop longue pour `text`. Un paramètre s'écrit `{{nom}}`. Le modèle n'a ni boucle, ni condition, ni filtre (D1161).
- **Encodage par place** (D1162) :
  - SQL externe : le pilote lie la valeur (`$1`, `?`). Une valeur ne devient jamais du texte SQL.
  - URL : la valeur est encodée en pourcentage. Elle ne change jamais l'hôte.
  - Corps JSON et variables GraphQL : la valeur typée remplace le jeton entier. Un jeton au milieu d'une chaîne est refusé à l'enregistrement.
- **Versions** : chaque enregistrement crée une version, comme une fonction (D497). Un flow épingle sa version au deploy. Une requête d'un pack suit la version du pack (D1163).
- **Écriture** : la requête déclare `mode: read` ou `mode: write`. Le compte ou le jeton du connecteur porte les droits chez le tiers, pas PNeX. `read` ouvre une session SQL en lecture seule, un `GET` ou une `query` GraphQL. `write` ouvre une session en écriture, un `POST`, `PUT`, `PATCH` ou `DELETE`, ou une `mutation` GraphQL. Un pipeline joue seulement `read` (D791, D1164).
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

Un proxy limite une requête à 100 Mo et coupe une réponse lente. Un fichier entre donc en parties de 64 Mio au plus, dans n'importe quel ordre. Le budget de l'org (§3.18) borne la somme des envois en cours de l'org. Un envoi a 1 000 parties au plus, ou le nombre de parties pleines du budget s'il est plus grand. Un fichier Parquet fait 56 Gio au plus : au-delà, envoyez plusieurs fichiers. L'interface et `pnex dataset load` envoient des parties de 32 Mio. Les parties sont retirées à la fin, réussie ou non. Inachevées, elles partent après 24 h. Une conversion perdue avec son pod repart après 10 min sans battement, trois fois au plus (`dataset-upload-lost`). Les médias utilisent le même mécanisme (`media.md`).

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

Un utilisateur pose trois questions : le pipeline tourne-t-il, quand finit-il, ce que je lis est-il complet. Cette section répond pour toutes les sources et pour les deux sortes de pipelines : de pack et d'org (D1076). Le codage est en cours (§7).

```mermaid
stateDiagram-v2
  [*] --> due
  due --> running: balayage ou horaire
  due --> waiting_upstream: amont échu ou en échec
  waiting_upstream --> due: amont fini
  running --> catching_up: fin, la source a encore à donner
  running --> up_to_date: fin, rien à prendre
  running --> paused: 429, 503 ou coupure
  running --> failed: erreur
  paused --> due: pause finie
  catching_up --> running: pas de pause
  failed --> due: horaire échu
  up_to_date --> due: horaire échu
```

L'état d'un pipeline se calcule à la lecture, depuis quatre sources :
- le journal des exécutions : `running`, `failed` et la dernière fin (D1077).
- la position : `catching_up` tant que la source a encore à donner, sinon `up_to_date` (D1078).
- la pause de l'hôte : `paused`, avec l'hôte, la raison et l'heure de reprise (D1080).
- la règle d'attente de §3.9 : `waiting_upstream`, avec le pipeline amont qui bloque.

**Position selon la source (D1078).** La position dit ce que le pipeline a déjà lu. Sa forme suit la source, jamais un domaine :

| Source du pipeline | Position | La source a encore à donner quand |
|---|---|---|
| Énumération suivie (`track: true`) | Comptes par état et par partition | Un élément est `pending`, `waiting`, ou `failed` à reprendre |
| Énumération suivie avec un axe de périodes | En plus : `complete_through` par partition, couverture | Comme ci-dessus |
| Étape `connector` à curseur (D794) | Connecteur, colonne, dernière valeur, date d'avance, prochaine lecture complète | La lecture précédente s'est arrêtée à son plafond (tranche, D1090) |
| Étape `connector` sur un webhook (D795) | Dernier appel reçu, appels non lus, âge du plus ancien | Un appel reste non lu |
| Autre source (`fetch` simple, `sql` entre Tables) | Pas de position : dernier run et fraîcheur des Tables écrites (D576) | Jamais |

Un pipeline peut avoir plusieurs positions : une par étape `connector` et une pour son énumération suivie. La réponse les rend dans une liste, chacune avec sa sorte (`kind`). Une sorte de source nouvelle ajoute une sorte de position. Elle ne change pas les autres.

Un élément `waiting` (navigation D995) compte comme restant. Une file d'éléments demandés (axe `asked`) reçoit des éléments en continu : `catching_up` dit seulement qu'il en reste. `next_run_at` vient de l'horaire : la fin du dernier run plus `schedule` pour un pipeline de pack, l'horaire D575 pour un pipeline d'org. Un pipeline en rattrapage, de pack ou d'org, repart au balayage suivant (D1084).

```mermaid
sequenceDiagram
  participant C as Client
  participant A as API
  participant F as Flow de l'org
  C->>A: GET …/progress
  A-->>C: state, positions, eta
  alt la position couvre ce qu'il faut
    C->>C: lire la Table
  else la source a encore à donner
    C->>F: attendre pipeline.caught_up ou partition_completed
    F-->>C: webhook de l'org
  end
```

`GET …/progress` permet à un script de décider seul. `eta` dit quand le reste finit, au débit mesuré (D1079). Un client qui ne veut pas relire la route attend un événement (D1082).

**Couverture (D1081).** Pour une énumération suivie avec un axe de périodes, la couverture montre les trous d'un coup d'œil : une grille période × partition, une couleur par état. L'axe de progression donne les colonnes (D1087). Une case vide réglée (`empty`) n'est pas un trou. Sans axe de périodes, la couverture n'existe pas : la position suffit.

Le journal garde la durée de chaque étape. Il montre l'étape qui coûte. La qualité d'une Table (doublons, valeurs manquantes, valeurs aberrantes) n'est pas de l'observation de pipeline. Elle passe par les contrôles au commit (D576) et les requêtes nommées (D948). Le lignage D574 relie déjà une transaction à son pipeline et à sa version.

**Parallélisme (D1086).**

```mermaid
---
config:
  layout: elk
---
flowchart LR
  doc[Document : concurrency] --> eff[Parallélisme effectif]
  cap[Plafond de l'org] --> eff
  eff --> runs[Runs simultanés du pipeline]
  eff --> items[Éléments simultanés d'un run]
  pace[Cadence de l'hôte D938] --> items
```

Le document déclare `concurrency: { runs, items }`, 1 et 1 par défaut. Pour un pipeline de pack, une org peut seulement baisser la valeur du document. L'admin plateforme fixe pour chaque org un plafond de runs simultanés et un plafond d'éléments simultanés par run. Par défaut, ils valent 2 et 4. Le parallélisme effectif est le plus petit des deux valeurs. Aucune variable d'environnement ne le règle. Les runs de tous les pipelines d'une org, de pack et d'org, comptent dans son plafond.

Deux runs d'un même pipeline ne prennent jamais le même élément : un run réserve ses éléments avant de les lire. Une écriture `replace: true` ou une étape `connector` (curseur ou boîte d'un webhook) exige `runs: 1`, car elle lit dans l'ordre. Sinon, la validation refuse le document (`concurrency_conflict`). La cadence de l'hôte borne toujours les appels : huit éléments simultanés vers un hôte à `every: 10s` font un appel toutes les 10 s.

### 3.16 Graphes : étapes d'un pipeline et lignage de l'org

Deux graphes montrent les pipelines. Le graphe d'étapes édite un pipeline. Le lignage de l'org montre comment les données circulent, et où elles bloquent.

**Graphe d'étapes (D1088).** Le studio montre le document dans deux vues : un graphe d'étapes et le texte YAML. Les deux vues éditent le même document. Le document reste la seule source (D934).

```mermaid
---
config:
  layout: elk
---
flowchart TB
  e[enumerate] -->|years| f[fetch]
  f -->|gz| u[unpack]
  u -->|csv| r[read]
  r -->|sales| w[write]
  w --> t[(Table dvf_sales)]
```

- Un nœud est une étape. Une arête est une table de travail : le `as` d'une étape vers le `from` ou le `for_each` d'une autre.
- La palette propose les étapes fermées de D936. L'inspecteur montre les champs de l'étape choisie.
- Chaque nœud montre ce que le dernier run a fait à cette étape : lignes, durée, code d'erreur.
- Une modification dans le graphe change seulement la valeur du champ touché. Les commentaires et le reste du document restent tels quels.
- La sonde (D944) part du nœud choisi.
- Un pipeline de pack s'ouvre en lecture seule.

Le graphe d'étapes et le lignage suivent l'identité commune des graphes (`design-system.md` D1111) : mêmes nœuds, mêmes icônes, mêmes liens à angle droit que le graphe d'un flow. Le graphe d'étapes se lit de haut en bas (D1114).

L'éditeur utilise la coquille commune `EditorShell` (D222), comme l'éditeur de flows. Le partage du travail reste celui de D998 : le pipeline ingère le volume et les traitements lents, le flow réagit et organise les petites données. La palette d'un pipeline ne propose donc aucune décision d'organisation.

**Lignage (D1089).**

```mermaid
---
config:
  layout: elk
---
flowchart LR
  src[Source : hôte, connecteur, webhook] --> pl[Pipeline]
  pl --> tab[(Table)]
  tab --> pl2[Pipeline]
  pl2 --> typ[Type d'objet]
  tab -->|dataset_trigger| fl[Flow]
  typ -->|ontology_trigger| fl
  pl -->|pipeline_trigger| fl
  fl -->|pipeline_ask| pl
```

Le lignage se lit toujours à partir d'un objet, jamais pour toute l'org : une org peut avoir 10 000 pipelines. Il se lit un niveau à la fois, en quelques requêtes indexées. Les arêtes viennent de trois endroits, choix de Shan (2026-12-05) :
- les documents des pipelines : `hosts`, connecteurs, Tables lues et écrites, types écrits par `write objects`. Un pipeline d'org écrit ces arêtes à chaque version sauvée, dans des colonnes `text[]` indexées (GIN) de `pipelines` : `lineage_table_reads`, `lineage_table_writes`, `lineage_hosts`, `lineage_connectors`, `lineage_type_reads`, `lineage_type_writes`, avec `lineage_version`. La même transaction que l'écriture du pipeline les remplit. Au démarrage, le serveur remplit les pipelines dont `lineage_version` est en retard. Un pipeline de pack les calcule en mémoire depuis le document livré, pour les packs installés.
- le lignage des transactions (D574) et l'auteur de chaque transaction (D1085). Une Table montre ainsi les Tables dont ses versions viennent, même si aucun document actuel n'explique l'arête. Une arête vue des deux côtés ne compte qu'une fois.
- les flows déployés seulement, lus dans leur graphe : `dataset_trigger` (Table → flow), `ontology_trigger` (type → flow), `pipeline_trigger` (pipeline → flow) et `pipeline_ask` (flow → pipeline).

Chaque arête a une sorte : `data` (des données passent) ou `trigger` (un événement déclenche un flow).

Chaque voisin porte son état : l'état d'un pipeline (§3.15), une Table en retard (`max_age_hours`), un flow arrêté. Le lignage est un mode de la page de l'objet, à côté d'Observer et de Modifier, choix de Shan (2026-12-04). Ce mode montre un graphe plein écran :
- à gauche, l'amont de l'objet ;
- au centre, l'objet. Un pipeline y montre ses étapes à la suite.
- à droite, l'aval sur un niveau, paginé ;
- un clic sur un pipeline de l'aval ajoute une colonne avec son propre aval.

Une arête de données a un trait plein. Une arête de déclencheur a un trait pointillé.

Chaque voisin est une carte avec la tuile d'icône de sa sorte (D1111). Un voisin qui a une page s'ouvre au clic : flow, Table, type d'objet, pipeline. Une source n'a pas de page. Un clic sur un pipeline de l'aval montre son aval, et son lien d'angle ouvre sa page.

Un pipeline en échec ou en pause dit dans la liste ce qu'il touche à un niveau : « bloque 3 Tables, 1 flow ». Le compte vient du même calcul.

### 3.17 Compaction des Tables (D1116–D1118)

La compaction réunit les petits fichiers Parquet d'une Table en gros fichiers, et peut les trier au passage. Elle sert aux Tables qui reçoivent beaucoup d'ajouts, par exemple la télémétrie des devices. Elle réduit le nombre d'objets lus sur S3 et la taille du catalogue. Le tri permet aussi de sauter des fichiers à la lecture. Elle ne change aucune ligne. Elle utilise l'ordonnanceur `data_builds` (D575), la file `pipeline_step_jobs`, le worker (D573) et la purge des Tables (D569). Il n'y a ni Spark ni CronJob. L'état de l'art est dans `docs/journal/big-data-2026-12-07.md`.

```mermaid
classDiagram
  Table "1" --> "*" Version
  Version "1" --> "*" Fichier
  Transaction "1" --> "1" Version : écrit
  Transaction <|-- Append
  Transaction <|-- Snapshot
  Transaction <|-- Compaction
  Compaction "1" --> "1..*" Lot
  Lot "1" --> "1" JobStep : pipeline_step_jobs
```

```mermaid
sequenceDiagram
  participant T as Tick data_builds
  participant PG as PostgreSQL
  participant W as Worker
  participant S as S3
  T->>PG: chercher une Table éligible
  T->>PG: ouvrir la transaction compact et noter les clés des fichiers
  T->>PG: écrire un job compact par lot
  W->>PG: prendre le job (après requêtes et steps)
  W->>S: lire les fichiers du lot
  W->>S: écrire un fichier trié
  W->>PG: job terminé (lignes, octets, sha256)
  T->>PG: tous les lots finis : vérifier les conflits
  T->>PG: valider ou annuler la transaction
```

Le tick de `data_builds` tourne toutes les 15 s sur un seul pod (`singleton::my_turn`). À chaque tour, il fait au plus une planification. Il finit aussi les compactions dont tous les jobs sont terminés.

**Éligibilité.** Une Table est éligible si sa version courante contient au moins `min_files` petits fichiers. Elle ne doit avoir ni compaction ouverte, ni effacement en attente. La compaction prend tous les petits fichiers de cette version.

**Lots.** Le serveur range les petits fichiers dans l'ordre des commits. Il ferme un lot quand le fichier suivant dépasserait `target_bytes`. La taille Parquet sert d'estimation.

**Exécution.** Le worker lit les fichiers du lot comme une seule table `src`, puis exécute `SELECT * FROM src ORDER BY <clé de tri>`. Sans clé de tri, il n'y a pas d'`ORDER BY`. Il écrit le résultat en ZSTD sous le préfixe de la compaction. La mémoire bornée et le débordement sur disque du moteur s'appliquent (§3.8).

```mermaid
stateDiagram-v2
  [*] --> open : planification
  open --> committed : lots finis et aucun conflit
  open --> aborted : job en échec, conflit ou battement perdu
  committed --> purgée : plus de snapshot plus récent et rétention passée
  aborted --> purgée : purge du préfixe
```

**Conflits.** Avant de valider, le serveur relit la version courante sous le verrou de la Table. Il annule la compaction dans deux cas :

- un fichier lu n'est plus dans la version courante (un `snapshot` ou un effacement l'a remplacé) ;
- le total de lignes en sortie diffère du total en entrée.

Un `append` validé entre-temps n'est pas un conflit : la compaction ne touche pas ses fichiers.

Une compaction annulée ne laisse rien : la purge supprime le préfixe des transactions `aborted`.

| Sujet | Effet de la compaction |
|---|---|
| Vue et retour dans le temps | Une lecture « à la date X » voit la compaction seulement si elle a été validée avant X |
| Événements (D578) | Aucun. La validation écrit `published_at` : `publish_events` ne publie pas `DATASET_COMMITTED` |
| Aval et flows | Rien ne repart |
| Lignage (D574) | Aucune ligne dans `dataset_transaction_inputs` |
| Contrôles au commit (D576) | Non exécutés : les lignes sont les mêmes |
| Fraîcheur (`max_age_hours`) | La compaction ne rend pas une Table fraîche : le calcul de `stale` ignore `compact` |
| Effacement (§3.11) | Inchangé. L'effacement réécrit aussi les fichiers d'une compaction, comme ceux de toute transaction |
| Purge | Les fichiers remplacés partent quand leur rétention est passée, comme une version remplacée par un `snapshot` |

La validation est un snapshot Iceberg `Replace` (D1312).

### 3.18 Grand volume : plusieurs To à ressources fixes (D1297–D1313)

Un pipeline doit ingérer et traiter un fichier de plusieurs To avec un pod de taille fixe. Tout fichier va vers S3 dès son arrivée, sans être décodé. Le worker lit ensuite S3 par tranches. Le §7 dit quels lots sont codés.

Ce chantier **défait et refait** (D1303). Chaque lot retire le chemin du serveur qu'il remplace. Aucun drapeau ne garde deux chemins.

```mermaid
classDiagram
  class Execution["pipeline_runs"]
  class ObjetBrut["objet brut"]
  class Partie
  class Tranche["pipeline_step_jobs"]
  class FichierTravail["fichier de travail"]
  class Transaction["dataset_transactions"]
  Execution "1" --> "*" ObjetBrut : collecte
  ObjetBrut "1" --> "1..*" Partie : envoi
  Execution "1" --> "*" Tranche : étapes
  Tranche "*" --> "1..*" ObjetBrut : lit
  Tranche "1" --> "1" FichierTravail : écrit
  Transaction "1" --> "1..*" FichierTravail : valide
```

#### Trajet des octets

```mermaid
---
config:
  layout: elk
---
flowchart LR
  src[Source] -->|octets| col[Collecte, zone serveur]
  col -->|parties| raw[(Zone brute S3)]
  raw -->|tranches| rd[unpack, read, worker]
  rd -->|Parquet| wk[(Fichiers de travail S3)]
  wk --> sq[sql, call, worker]
  sq -->|Parquet| out[(Fichiers de la Table S3)]
  out --> cm[write : contrôles et commit, serveur]
  pg[(PostgreSQL)] --- col
  pg --- rd
  pg --- cm
```

Les octets ne passent jamais par le disque du serveur. PostgreSQL garde l'état : parties envoyées, tranches finies, transactions. La taille d'un pod ne dépend donc jamais de la taille d'un fichier.

Les deux zones de §3.2 restent (D943). Il n'y a pas de troisième zone.

| Zone | Fait | Ne fait jamais |
|---|---|---|
| Serveur | `enumerate`, `fetch`, `connector`, `browse`, `model`, collecte, contrôles et commit de `write` | Décoder un fichier d'une étape `unpack`, `read` ou `extract` |
| Worker | `unpack`, `extract`, `read`, `sql`, `call`, écriture des fichiers Parquet | Sortir du réseau interne, lire un secret |

Le serveur a l'egress et le coffre. Un octet non fiable se décode donc dans le worker, qui n'a ni l'un ni l'autre. La collecte s'exécute dans le processus qui prend les `pipeline_jobs`. Ce processus doit pouvoir tourner hors des pods API. Un déploiement de l'API ne coupe alors aucun transfert.

#### Collecte et reprise

```mermaid
stateDiagram-v2
  [*] --> ouverte: première partie écrite
  ouverte --> ouverte: partie écrite, notée en base
  ouverte --> ouverte: coupure, reprise par Range
  ouverte --> finie: dernière partie
  ouverte --> abandonnée: source changée, sans reprise, ou budget dépassé
  abandonnée --> ouverte: nouvelle collecte depuis zéro
  finie --> [*]
  abandonnée --> [*]: parties supprimées
```

- Après chaque partie, le serveur note en base son numéro, sa taille et son sha256.
- Après une coupure, il relit les parties notées. Il redemande la suite à la source avec `Range`.
- La reprise exige que la source accepte `Range` et garde le même `ETag` ou la même date. Sinon, la collecte repart de zéro.
- Une collecte abandonnée pour dépassement du budget ne repart pas seule.
- La garde d'egress (R8) et la cadence par hôte (D938) s'appliquent à chaque requête, reprise comprise.
- Une partie fait 64 Mio, sauf la dernière. Elle est un objet S3 entier, pas un morceau d'envoi multipart. Les limites du stockage (nombre de parties, taille d'un objet) ne s'appliquent donc pas, et une source sans taille connue passe aussi (D1309).
- La collecte garde en mémoire la partie en cours, 64 Mio au plus.
- Un corps de 4 Mio au plus reste en mémoire et ne va pas sur S3 (Q-GV3). Au-delà de 64 Mio gardés par l'exécution, les corps suivants vont aussi sur S3.
- Les petits fichiers et les petites archives se lisent par groupes : un job en prend 2 000 au plus, pour 256 Mio au plus.
- Un seul run tient une collecte ouverte. Il la perd après 3 min sans battement, et un autre run la reprend.
- L'empreinte par parties se calcule sans relire l'objet. Elle sert à `skip_if_unchanged` (D349), avec l'`ETag` et la date de la source.

L'envoi par parties depuis un client (§3.12) suit le même budget. Le serveur convertit un CSV en flux. Le worker lit un fichier Parquet. Les deux écrivent des fichiers de 1 Gio environ.

#### Lecture par tranches

```mermaid
sequenceDiagram
  participant S as Serveur
  participant PG as PostgreSQL
  participant W as Worker
  participant S3 as S3
  S->>S3: lire les métadonnées des objets (taille, pied Parquet)
  S->>PG: écrire un job par tranche
  loop chaque tranche
    W->>PG: prendre le job
    W->>S3: lire la tranche en flux
    W->>S3: écrire un fichier de travail Parquet
    W->>PG: job fini (lignes, octets, sha256)
  end
  S->>PG: toutes les tranches finies : étape finie
```

- Chaque lecteur de D939 devient une source de format. Il ne garde jamais le fichier entier en mémoire.
- Le schéma vient toujours du document du pipeline. Le worker ne déduit jamais un schéma (§3.8).
- Le serveur découpe un format découpable en tranches de taille cible. Un autre format donne une tranche par objet.
- Un groupe de petits objets forme une seule tranche. Dix mille pages ne font pas dix mille jobs.
- Un job écrit des fichiers de 1 Gio au plus, puis ouvre le suivant. `unpack` coupe aussi sa sortie en objets de 1 Gio. Une entrée d'archive peut traverser plusieurs objets.
- Le worker signale toutes les 20 s que son job avance. Après 2 min de silence, un autre worker prend le job. Un job qui perd trois workers échoue (`pipeline-timeout`).
- Après un arrêt du serveur, l'exécution suivante reprend les fichiers bruts et les jobs `read`, `unpack` et `sql` de l'exécution perdue. Un job se reconnaît à l'empreinte de son travail : étape, octets lus, versions des Tables. L'exécution suivante contrôle d'abord la taille de chaque fichier repris.
- Un job `sql` dont une entrée est en mémoire se refait. Un job `write` se refait aussi, car sa transaction a disparu avec le serveur.
- Chaque essai écrit sous ses propres clés. Un worker cru perdu ne peut donc pas abîmer la sortie du suivant.
- Une exécution n'a pas de délai global. Le nombre d'étapes du document et le délai de chaque job la bornent.
- Le délai de `PNEX_PIPELINE_TRANSFORM_TIMEOUT_SECS` (1 h par défaut) s'applique aux jobs `sql` et `call`. Les autres jobs déplacent des octets déjà bornés par le budget : leur délai est de 24 h.
- Le code de typage d'une colonne (type, format de date, fuseau, échelle) passe du serveur au worker sans changement de règle.

| Format | Découpable | Lecture |
|---|---|---|
| `parquet` | Oui, par groupe de lignes | Plages S3, colonnes demandées seulement |
| `csv`, `lines`, lignes JSON, sans compression | Oui, par plage d'octets | Le lecteur se recale sur la première ligne complète |
| `csv` avec retour à la ligne dans un champ | Non | Flux, une tranche par objet |
| Fichier compressé en gzip | Non | Flux sur un seul cœur |
| `json` (document), `xml` | Non | Flux, un enregistrement à la fois (64 Mo au plus chacun) |
| `html`, `ical`, `json` avec `columnar` | Non | Document entier, 64 Mo au plus |
| `xlsx` | Non | Copie locale bornée dans l'`emptyDir` du worker |
| Archive zip ou tar (`unpack`) | Par entrée | Index du zip lu par plages S3, chaque entrée en flux vers S3 |

#### Traitement SQL

- Une étape `sql` lit les fichiers de travail et les Tables comme aujourd'hui (D572). La liste blanche ne change pas.
- Un traitement par ligne (filtre, projection, conversion) s'exécute par tranches, sur autant de workers que la file en donne.
- Un traitement qui échange des lignes (grosse jointure, tri global, `GROUP BY` à forte cardinalité) reste sur un worker avec débordement sur disque (§3.8). Au-delà du disque, il passe par Ballista (D1058).
- Un déploiement de workers peut limiter les sortes de jobs qu'il prend (D1306). Une tranche longue ne retient alors plus une question d'un flow.

#### Écriture et commit

```mermaid
stateDiagram-v2
  [*] --> travail: tranches en cours
  travail --> travail: tranche finie, fichier noté
  travail --> travail: exécution reprise, tranches finies gardées
  travail --> contrôle: toutes les tranches finies
  contrôle --> committed: commit PostgreSQL
  contrôle --> aborted: contrôle bloquant
  committed --> [*]
  aborted --> [*]: fichiers purgés
```

La Table est une table Iceberg (D1311). Le crate `pnex-iceberg` lit et écrit ses métadonnées. Codé :

- Le commit écrit d'abord les métadonnées de la nouvelle version sur S3. Une seule transaction PostgreSQL change ensuite le pointeur et la ligne de `dataset_transactions`. Avant elle, personne ne voit la version.
- Le serveur tient la ligne `datasets` verrouillée pendant tout le commit. Deux écritures passent donc l'une après l'autre.
- Une lecture à une date prend la dernière transaction validée avant cette date, puis les fichiers de sa version. Une version expirée répond 410. Une date d'avant la migration 226 répond aussi 410 si la Table existait déjà : cette migration a vidé les Tables.
- Les métadonnées ne portent aucune borne de colonne : une borne peut être la valeur d'une personne.
- Une Table garde 2 000 versions au plus, même si sa rétention n'est pas passée.
- La purge expire les versions antérieures au dernier `snapshot` ou à la dernière compaction dont la rétention est passée. Elle supprime ensuite les fichiers qu'aucune version ne nomme.
- Un job `write` par fichier de travail : le worker écrit les fichiers Parquet finaux sous le préfixe de la Table, dans l'ordre des lignes. Il ouvre un nouveau fichier au-delà de 1 Gio. Il retire les personnes effacées (§3.11).
- Le serveur ne relit aucune ligne d'un fichier de travail. Un contrôle au commit (D576) est une requête que le worker exécute. Le serveur écrit encore lui-même les lignes qu'il a déjà en mémoire, par exemple la réponse d'une API.

- Une écriture `replace: true` fait un seul commit `snapshot` à la fin. Ce commit reste court : il ne lit aucune ligne.
- Une écriture en ajout fait aussi un seul commit. La Table montre donc les lignes à la fin de l'écriture.
- Une énumération suivie écrit par élément. Avec `once_per_run`, elle écrit une fois à la fin de l'exécution (D1333).

#### Budgets

Le budget d'une exécution est de quatre fois le quota de Tables de l'org. Un admin plateforme règle déjà ce quota (SEC-82) : un seul réglage fixe donc le stockage et le travail. Avec le quota par défaut de 20 Go, une exécution dispose de 80 Go.

| Mesure | Règle |
|---|---|
| Octets en attente des envois par parties de l'org | Comptés à part, tous les envois ensemble |
| Octets collectés et décompressés | Un seul compteur pour toutes les étapes de l'exécution |
| Octets écrits par une étape `sql` ou `read` | Comparés au budget entier, étape par étape |
| `fetch.max_bytes` | Limite d'un fichier, choisie par le document, sans plafond autre que le budget |
| Lecture de connecteur coupée en tranches (D1090) | 4 Go par exécution pour PostgreSQL, 500 Mo pour MySQL et REST, car les lignes d'une valeur du curseur attendent en mémoire |
| Page d'une API REST | 500 Mo : elle est lue en mémoire |

Un dépassement arrête l'exécution avec `pipeline-budget-exceeded`. Si la source annonce une taille trop grande, la collecte s'arrête avant le premier octet.

Limites encore en constantes :

| Limite | Valeur | Devient |
|---|---|---|
| `READ_MAX_BYTES` | 64 Mo | Taille d'un seul enregistrement `json` ou `xml`, d'une page `html`, d'un `ical` ou d'un JSON `columnar` |

**Danger :** ne supprimez jamais une limite sans son budget. Une org peut sinon remplir le stockage de toutes les autres.

#### Rétention et effacement du brut

- Un objet brut part à la fin de l'exécution qui l'a collecté. Garder le brut plus longtemps attend Q-GV2.
- Une collecte ouverte sans battement part après 24 h.
- Les fichiers de travail d'une exécution partent à sa fin, réussie ou non. Après un arrêt brutal, un nettoyage quotidien supprime ceux de plus de 48 h, sauf si l'exécution qui les tient est encore en cours (SEC-113).
- La tâche de rapprochement S3 (`storage_reconcile`) doit connaître la zone brute.

**Danger :** si le brut est gardé après l'exécution (Q-GV2), un effacement (§3.11) doit aussi supprimer les objets bruts de la Table visée. Un objet brut ne se réécrit pas sans la personne. Sinon, la valeur effacée reste lisible dans la zone brute.

#### Erreurs connues à ne pas refaire (D1302)

| Erreur | Effet constaté | Règle PneX |
|---|---|---|
| Une seule transaction pour toute une synchronisation | Un échec sur un fichier parmi un million annule tout le travail | La reprise se fait par tranche. Le commit ne décide jamais du travail à refaire |
| Aucune reprise au milieu d'un fichier | Une coupure à la sixième heure relance les six heures | Parties notées en base, reprise par `Range` |
| Relire la liste de tous les fichiers de la source à chaque passage | Le passage ralentit avec l'historique, puis ne finit plus | Un curseur par source (`pipeline_cursors`), jamais une liste de fichiers vus |
| Transformer pendant l'ingestion | La provenance se perd, et rien ne se rejoue | La collecte ne décode rien. Le brut reste tel quel |
| Déduire le schéma du fichier | Un changement de la source casse l'aval sans bruit | Le schéma vient du document. Un écart donne `import-schema-changed` |
| Un moteur par taille de donnée | L'auteur réécrit son traitement quand la donnée grossit | Un seul SQL. Le passage au calcul réparti est un champ du document (D1058) |
| Calcul réparti par défaut | Un petit traitement paie le démarrage et l'échange entre machines | Un worker seul d'abord. Le réparti seulement pour un échange de lignes |
| Flux réparti sans tolérance de panne | Un traitement de plusieurs heures repart de zéro à la première panne | Un traitement long écrit des tranches durables. Le flux sert aux questions courtes |
| Gros fichier gzip gardé comme format de travail | Un seul cœur le relit en entier à chaque étape | Une seule conversion en Parquet zstd, puis tout l'aval lit le Parquet |
| Petits fichiers sans compaction | Le stockage objet et le catalogue saturent avant le volume | Tranches de taille cible, et compaction continue (§3.17) |
| Fichiers écrits deux fois après un rejeu | Lignes en double, ou fichiers orphelins | Clé de sortie fixée par le rang de la tranche. Le commit liste seulement les jobs finis |
| Limites en constantes | Le plafond bloque un client, ou une org remplit le stockage commun | Budgets par org |
| Preuve d'échelle par un seul gros essai | Personne ne refait l'essai, et la régression passe | Le banc mesure une pente sur trois tailles, à chaque version |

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

### 4.3 Observation, parallélisme et graphes (D1076–D1089)

1. Chaque route d'observation doit servir les pipelines de pack et d'org avec la même forme de réponse (D1076).
2. La position doit suivre la sorte de la source, jamais un domaine. Un champ, un nom ou un exemple du contrat ne doit nommer aucun domaine (D1078).
3. Chaque exécution doit avoir sa ligne au journal dès son début, des deux sortes (D1077).
4. Une exécution perdue avec son pod doit passer `lost` après 2 min sans battement (D1077).
5. Lire la position ne doit jamais rejouer l'énumération, ni interroger un connecteur (D1078).
6. `eta` doit venir du débit mesuré. Sans mesure, `eta` doit être `null` avec sa raison (D1079).
7. La pause d'un hôte doit valoir pour tous les pods (D1080).
8. Une org doit voir la pause d'un hôte seulement si un de ses pipelines déclare cet hôte (D1080).
9. Une réponse ne doit jamais nommer une autre org, ni ses pipelines, ni ses comptes (R1).
10. `…/progress`, `…/partitions` et `…/coverage` doivent demander `datasets:read` et l'accès aux marquages des Tables écrites. `…/runs`, `…/errors` et la pause d'hôte doivent demander `pipelines:read`. Chaque route a son test 403 (R2, D1076).
11. Une route de lecture doit rester bornée : 366 cases de période et 200 partitions au plus par appel. Les autres partitions se lisent page par page (D1081).
12. Un événement de plus de 7 jours ne doit jamais partir, comme `dataset.committed` (D1082, D1294).
13. Une écriture de position ne doit jamais ralentir un run : battement et compteurs au plus toutes les 5 s (D1077).
14. Le parallélisme effectif ne doit jamais dépasser le plafond de l'org. Aucune variable d'environnement ne doit le régler (D1086).
15. Deux runs ne doivent jamais prendre le même élément. Une écriture `replace: true` ou une étape `connector` avec `runs` au-dessus de 1 doit être refusée à la validation (D1086).
16. Le graphe d'étapes et le texte doivent produire le même document, vérifié et testé de la même façon. Une modification dans le graphe ne doit changer que la valeur du champ touché (D1088).
17. Le lignage ne doit montrer que les voisins que l'appelant peut lire. Un voisin caché ne doit jamais être nommé, seulement compté (R1, R2, D1089).
18. Le lignage doit se lire à partir d'un objet, un niveau par appel. Aucune route ne doit rendre le graphe de toute l'org. Chaque groupe de voisins doit être paginé (D1089).

### 4.4 Compaction (D1116–D1118)

1. La compaction doit garder exactement les lignes des fichiers lus : même nombre, mêmes valeurs.
2. Une compaction ne doit remplacer que des fichiers entiers de la version courante.
3. Une Table doit avoir au plus une compaction `open`.
4. Une compaction `open` ne doit pas bloquer l'ouverture d'une transaction de pipeline.
5. Le worker doit prendre un job `compact` seulement s'il n'y a ni requête d'analyse ni step `sql` ou `call` en file.
6. Au plus `max_running` jobs `compact` doivent tourner en même temps sur l'ensemble du parc.
7. Le serveur doit annuler la compaction sur chacun des conflits du §3.17.
8. Une compaction validée ne doit publier aucun événement de Table.
9. Une compaction validée ne doit pas changer `stale` ni la date de dernière version affichée.
10. Toute lecture des fichiers d'une Table doit passer par le pointeur, y compris en lecture à une date passée. La fonction SQL `dataset_view(dataset)` sert seulement au lignage.
11. La purge doit supprimer les fichiers remplacés seulement après sa rétention (`retain_days`).
12. Un lot doit rester court pour un seul worker : `target_bytes` ne doit pas dépasser 512 MiB.
13. La page d'une Table doit montrer le nombre de fichiers, le nombre de petits fichiers et la date de la dernière compaction.
14. La liste des versions d'une Table doit montrer une compaction comme « Compaction », sans contrôles.

Tests attendus :

- une Table avec 50 `append` de 1 000 lignes donne une compaction avec le même total ;
- un effacement entre la planification et la validation donne une annulation ;
- une lecture à une date antérieure à la compaction voit les anciens fichiers ;
- aucun `DATASET_COMMITTED` n'est publié pour une compaction.

### 4.5 Lire une Table depuis un flow (D1240–D1242)

1. Un `table_consumer` doit être une source : aucune entrée câblée.
2. Le déploiement doit refuser plus de 20 `table_consumer` dans une org (`table-consumer-limit`).
3. Un consommateur ne doit avoir qu'une page en vol.
4. Le curseur doit avancer seulement quand le flow a fini de traiter la page.
5. Le runtime de flows ne doit jamais lire un fichier Parquet.
6. Les droits de qui déploie doivent être relus à chaque page. Une perte de droit doit arrêter la lecture et mettre une erreur visible sur le nœud.
7. Une question bornée (D1240) ne doit jamais rendre de `next`.
8. Les pages d'un consommateur ne doivent jamais passer devant les événements temps réel.

### 4.6 Grand volume (D1297–D1313)

Ressources :

1. La mémoire d'un worker doit rester sous sa limite pour un objet de 10 Go, de 100 Go et de 1 To.
2. Le disque local d'un worker doit servir seulement au débordement d'un tri ou d'une jointure, et à la copie d'un `xlsx`.
3. Le serveur ne doit écrire aucun octet d'un fichier collecté sur son disque local.
4. La mémoire d'une collecte ne doit jamais dépasser une partie (64 Mio), quelle que soit la taille de l'objet.

Collecte :

5. La collecte doit reprendre après une coupure sans renvoyer une partie déjà notée.
6. La collecte doit repartir de zéro si l'`ETag` ou la date de la source a changé.
7. La page d'une exécution doit dire qu'une source n'accepte pas la reprise.
8. La collecte doit passer la garde R8 à chaque requête, redirection et reprise comprises.
9. La collecte doit s'arrêter avec `pipeline-budget-exceeded` quand elle dépasse le budget de l'org.
10. Une collecte abandonnée ne doit laisser aucune partie après 24 h.

Lecture et traitement :

11. Une étape `unpack`, `read` ou `extract` doit s'exécuter dans le worker.
12. Un lecteur ne doit jamais charger un objet entier en mémoire, sauf `xlsx` sous son budget.
13. Le rejeu des tests de chaque pack (`tests:`, D945) doit donner les mêmes lignes avant et après le déplacement d'un lecteur.
14. Une tranche rejouée doit écrire le même contenu, sous la clé de son essai.
15. Une exécution qui suit une exécution perdue ne doit refaire aucune tranche de lecture finie.
16. Un job d'analyse d'un flow ne doit pas attendre une tranche de pipeline quand deux déploiements de workers existent.

Écriture :

17. Le serveur ne doit lire aucune ligne d'un fichier de travail pour valider une transaction.
18. Un commit `snapshot` doit rester atomique : un lecteur voit l'ancienne vue ou la nouvelle, jamais un mélange.
19. Une exécution annulée ne doit laisser aucun fichier sous le préfixe de la Table.

Sécurité (grille `security.md` §6) :

20. Un job du worker doit lire les objets bruts de son org seulement, par des adresses signées (SEC-61, D1310).
21. Un effacement doit supprimer les objets bruts de la Table visée.
22. Une archive doit s'arrêter au budget décompressé, avant d'écrire l'entrée qui le dépasse.
23. Un code d'erreur nouveau doit avoir sa ligne dans `err_codes` et dans les deux `.ftl`.

Observation :

24. La page d'une exécution doit montrer les octets collectés, et le total quand la source le donne.
25. La page d'une exécution doit montrer les tranches finies et le nombre de tranches données aux workers.

## 5. Décisions

### D317 — Un nœud `ingest`, une étape par nœud
Nœud de flow retiré par D359 (`web-presence.md`). Les étapes vivent dans le moteur (D936).

### D318 — Zone de transit S3, journal `ingest_steps`
Le journal `ingest_steps` reste : il garde les étapes d'un pipeline joué pour un import. La zone de transit est retirée avec D344 (2026-11-22). D1297 la remplace par une zone brute.

### D319 — `archive_extract`
Zip, tar, tar.gz, gz, sans rar. 10 000 entrées, 200 Mo décompressés, chemin hors du dossier refusé. Repris par `unpack` (D936).

### D320 — `table_inspect`
Format, encodage, séparateur, remplissage et exemples par colonne. `expected_columns` absente = `import-schema-changed`. Repris par la sonde (D944).

### D321 — `rows_filter`
`equals`, `in`, `in_objects` + `only`, avant le plafond. `FILTER_VALUES_MAX` reste à 1 000. Repris par `sql` (D936).

### D322 — `ontology_import`
Absorbé : c'est la fin de tout import. `max_closures_pct` (20 %) protège tout import snapshot (`ingest-suspicious-closures`).

### D344 — Le pipeline est un import étendu
`steps:` dans le YAML d'un import. Remplacée par D571 puis par D934. Choix de Shan (2026-11-22) : retirée. Un import lit une Table que remplit un pipeline d'org. La lecture d'un connecteur devient l'étape `connector` (D936). La migration 000168 retire les `steps:` des imports existants et arrête leur planification.

### D345 — Exécution par un worker de jobs, file Postgres
File `import_jobs` jamais codée. Remplacée par `pipeline_jobs` (D573) et les exécutions enchaînées (D575).

### D346 — Reprise par étape
Non codée. La reprise relance ce qui n'a pas de transaction valide (D573). D1303 propose la reprise par tranche.

### D347 — Écriture en bloc
Codée : `create_many_with`, `update_many_with`, lots de 5 000 lignes, `ROWS_MAX` à 250 000.

### D348 — L'aperçu est le même calcul, sans commit
Remplacée par D577 : le delta est l'aperçu. Aperçu périmé = `import-run-stale`.

### D349 — Ne rien refaire si la source n'a pas changé
`skip_if_unchanged` par sha256. `ETag` et `Last-Modified` non codés.

### D350 — Journal de provenance après le commit, par lots
Codée : `changes::deferred` et `flush`, lots O2 de 1 000, `history_retention_days` à 3 650 jours.

### D351 — Upload : zip, mapping à l'upload, carto
Proposée : écran de correspondance prérempli et conversion `geocode`. Aucune trace dans le code (§7).

### D352 — Sources connectées, identifiants au coffre
Remplacée par D791 : ressource `connectors`. Liste d'hôtes privés par org, posée par l'admin plateforme (Q-P2).

### D353 — Transformations : le mapping d'abord, un moteur SQL plus tard
Levée par D557 (`operational-platform.md`) : DataFusion retenu par la mesure de D572.

### D354 — Mapping versionné, migration par rejeu
Non codée pour les imports (ni `rekey` ni versions de mapping). Les pipelines de transformation ont leurs versions, avec auteur.

### D355 — Studio du pipeline
Amendée par §6.3 : studio `/pipelines/:id` en graphe SVG en lecture seule, coquille D222, tiroir Versions D221.

### D356 — Événement `import.applied` vers les flows
Remplacée par D578 : `dataset.committed`, `dataset.synced` et `dataset_trigger`.

### D357 — Ce qu'on garde de D317–D322
D317 retiré, D318 gardé, D319–D321 repris par les étapes du moteur, D322 absorbé.

### D358 — Lexique dédié
Pipeline, Étape, Exécution, Connecteur et Table sont dans `design-system.md` §7 (« Traitement » retiré avec D934). Origine, Correspondance, Aperçu et Rejeu n'y sont pas.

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

### D934 — Un seul document : le pipeline
Toute ingestion est un pipeline YAML. Bornée par D998 : pas de lien déduit dans un pipeline sans ligne d'écart. Choix de Shan (2026-11-21) : une seule sorte. `/api/v1/pipelines` sert le pipeline d'org : versionné, `tests:` facultatifs mais joués avant l'enregistrement, réponses écrites dans le document. Il lit tout hôte public derrière la garde R8, la cadence D938 et le quota de l'org. `share` et `schedule` lui sont refusés. Son `after` nomme des pipelines de l'org. Son horaire reste hors du document (D575). Choix de Shan (2026-11-22, Q-PE2) : il peut naviguer (`browse`) aux conditions de D782, avec le droit `browse:use`. Son `call` nomme une fonction Starlark de l'org (`<nom>`, version courante, `def handle(rows)`) ou d'un pack (`<pack>/<nom>`).

### D935 — Tout intermédiaire est une table de travail
Une table de travail vit le temps du run, en mémoire ou dans un fichier temporaire. Amendée par D1300 (Parquet sur S3, pas codé).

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

### D1058 — Ballista pour les gros traitements
Choix de Shan (2026-12-03). Certains traitements de plus d'un To demandent un échange de lignes entre machines : grosse jointure, `GROUP BY` à forte cardinalité, tri global. Ces traitements passent par Ballista, la forme répartie de DataFusion (Apache-2.0). Le SQL, la liste blanche et les règles de D572 restent les mêmes. Le worker seul (D573) garde les autres traitements, même au-delà d'un To : lecture, filtre et agrégat à peu de groupes. PNeX n'utilise pas Spark (D553). La version de Ballista suit celle de DataFusion dans le worker. L'auteur du pipeline choisit le moteur réparti dans le document du pipeline. Le serveur ne bascule jamais seul (choix de Shan, 2026-12-03).

### D1060 — Iceberg devient le catalogue des Tables
Choix de Shan (2026-12-03), codé le 2026-12-15 (lot GV3, D1311). Une Table devient une table Iceberg native. Son catalogue Iceberg vit dans PostgreSQL. Une transaction de Table devient un snapshot Iceberg. Un moteur externe lit alors les Tables sans copie. Le worker, Ballista et Arroyo lisent le même format. Cette décision remplace la partie « catalogue maison » de D569. Le reste de D569 tient : pas d'`update`, effacement, purge. La décision dépend de la mesure d'`iceberg-rust` (Q-O1).

### D1076 — Une observation pour les deux sortes de pipelines
Un pipeline de pack reçoit une référence de lecture : `packs/{pack}/{key}`. Ses routes d'observation reprennent celles d'un pipeline d'org, sous `/api/v1/pipelines/packs/{pack}/{key}/…`. La liste `/pipelines` montre aussi les pipelines des packs installés, avec leur origine. Un pipeline de pack reste en lecture seule pour l'org (D947).

Droits, choix de Shan (2026-12-04) :
- `…/progress`, `…/partitions` et `…/coverage` demandent `datasets:read` et l'accès aux marquages des Tables écrites. Elles disent la même chose que les données.
- `…/runs`, `…/errors` et la pause d'hôte demandent `pipelines:read`. Sans ce droit, `…/progress` omet `pause`, `reason` et `last_run` (garde de champ `org.can`).
- Une clé en lecture `as_of` seule reçoit `as-of-unsupported` sur ces routes (D1078).

### D1077 — Un journal des exécutions commun
`pipeline_runs` garde une ligne par exécution, pour les deux sortes (choix de Shan, 2026-12-04). Le job reste le véhicule d'un run d'org, mais l'observation lit seulement ce journal. `GET /pipelines/{ref}/runs` rend donc le journal pour les deux sortes, et remplace l'ancienne liste des jobs d'org (choix de Shan, 2026-12-04, rupture d'API). La ligne d'un run d'org garde l'id de son job (`job_id`), pour retrouver le détail de ses étapes. Un job en file n'a pas encore de ligne : l'état `due` de la position le dit. Un run de pack garde le détail de ses étapes comme un run d'org (choix de Shan, 2026-12-05). Une ligne (`PipelineRunLine`) garde aussi les refus par hôte (`pushbacks`) et la durée de chaque étape (`steps`). Le run écrit sa ligne au début, avec l'état `running`. Il met à jour l'élément en cours, ses compteurs et un battement au plus toutes les 5 s. À la fin, il écrit sa raison de fin. Les raisons sont `done`, `empty`, `throttled`, `failed`, `stopped` (§3.13) et `lost`. La ligne garde aussi :
- la version : version d'org, ou version du pack installé.
- `started_at`, `finished_at`, éléments pris, `done`, `empty`, `failed`, lignes, octets.
- les refus par hôte : `429`, `503` et coupures.
- la durée de chaque étape.
- `code` et `args` d'un échec.

La ligne `item = ''` de `pipeline_items` disparaît : le balayage lit la dernière fin dans le journal. Les compteurs par hôte et par heure se calculent depuis le journal, sans autre table. Le serveur efface les lignes plus vieilles que `PNEX_PIPELINE_RUNS_RETENTION_DAYS`, 90 jours par défaut (choix de Shan, 2026-12-04).

### D1078 — Une position par source, enregistrée à la fin du run
Choix de Shan (2026-12-04) : l'observation est générique. La position suit la sorte de la source, jamais un domaine (§3.15). Sortes : `items` (énumération suivie), `cursor` (étape `connector` à curseur), `inbox` (étape `connector` sur un webhook). Un pipeline sans ces sources n'a pas de position. Une sorte nouvelle s'ajoute sans changer les autres.

**`items`.** Un run énumère déjà toutes les clés pour choisir ses éléments (§3.4). À la fin, il enregistre donc les comptes par partition et par état dans `pipeline_progress`. Il enregistre aussi le total et, avec un axe de progression (D1087), la dernière période `done` et `complete_through` de chaque partition. `pipeline_items` reçoit deux colonnes, `partition` et `period`, écrites avec l'état de l'élément. Une partition se lit en deux formes : un objet des valeurs de ses axes et une chaîne d'affichage. L'élément en cours a la même forme, plus sa période.

**`cursor`.** Le run enregistre la dernière valeur du curseur, sa date d'avance, et s'il s'est arrêté à son plafond (`capped`, D1090). `full_every` donne la prochaine lecture complète (D794). Sans horaire à pas fixe, comme une récurrence D575 en jours, `next_full_read_at` vaut `null`.

**`inbox`.** La lecture compte les appels non lus de la boîte et l'âge du plus ancien. Elle lit `connector_inbox`, jamais le système externe.

La position nomme l'état de Table qu'elle compte. Pour chaque Table écrite, elle donne la dernière transaction comptée (`transaction_id`, `committed_at`). Elle vaut au moment de la lecture, jamais à une transaction passée. Aucune copie de la position par run n'est gardée (choix de Shan, 2026-12-04). Un client garde lui-même `transaction_id` avec sa copie des données.

Le total d'une position `items` vaut à la fin du dernier run. Un réglage changé compte au run suivant :
- Une valeur ajoutée ajoute ses partitions. Le total et `eta` changent, et `total_changed_at` le dit.
- Une valeur retirée garde ses partitions avec l'état `retired`, hors du total. Ses éléments et ses lignes de Table restent.

### D1079 — Débit et fin estimée mesurés
Le débit vient du journal : éléments, lignes et octets par heure, sur 1 h et sur 24 h. `eta` divise les éléments restants par le débit sur 24 h. La cadence théorique (`every`, `per_run`, `concurrency`) ne sert jamais à l'estimer. Sans run fini en 24 h, `eta` est `null` avec la raison `no_measure`. Si aucun élément n'est lu depuis une heure et si le dernier run n'en a lu aucun, `eta` est `null` avec la raison `stalled`. Une position sans éléments comptés (`cursor`, `inbox`) n'a pas d'`eta`.

Chaque partition a aussi son `order` et son `eta`. L'ordre suit celui de `track::due` : les éléments jamais demandés d'abord, dans l'ordre de l'énumération. Le `eta` d'une partition compte les éléments restants des partitions avant elle, plus les siens. Un élément à redemander passe après tous les éléments jamais demandés : il n'entre pas dans cet ordre.

### D1080 — La pause d'un hôte est partagée et visible
La cadence et la pause d'un hôte (D938) passent dans Valkey, pour tous les pods. Cette décision lève l'écart « par processus » de §7. La pause se lit : hôte, refus d'affilée, heure de reprise. Elle vaut pour toute la plateforme, car la cadence se compte par hôte. Une org voit la pause d'un hôte seulement si un de ses pipelines le déclare (`hosts`, `object_hosts`). La réponse ne nomme jamais l'org qui a reçu le refus.

### D1081 — Couverture par période et par partition
La couverture existe pour une position `items` avec un axe de progression (D1087). Elle lit `pipeline_items` par `partition` et `period`. Chaque case porte un état : `done`, `empty` réglé, `failed`, `waiting` ou `pending` (jamais demandé). Chaque case porte aussi ses lignes écrites (`rows`, déjà gardé par élément). Une case à 0 ligne ou à peu de lignes se voit sans lire la Table.

Une case `pending` doit exister dans `pipeline_items`, sinon elle ne se distingue pas d'une période que l'énumération n'a pas. Le run garde donc l'empreinte de l'ensemble énuméré dans la ligne `@enumerated`, comme les lignes `@sha:<fetch>`. Quand l'empreinte change, le run :
- insère chaque élément énuméré en `pending`, avec sa partition et sa période, s'il n'existe pas ;
- supprime les lignes `pending` qui ne sont plus énumérées.

Les lignes `done`, `empty`, `failed` et `waiting` ne changent jamais. Une ligne `pending` compte comme jamais demandée dans l'ordre de prise (D1079). Une énumération sans `track` n'écrit rien. `ENUMERATE_MAX` borne l'ensemble.

`step` regroupe les périodes, au pas de l'axe ou plus large : `hour`, `day`, `week`, `month`, `quarter`, `year`. Une semaine ISO se regroupe seulement en année ISO, car elle chevauche deux mois. Un jour et une heure se regroupent aussi en semaine. Une case regroupée donne le compte par état et la somme des lignes. Un appel rend 366 cases de période et 200 partitions au plus. Les partitions suivantes se lisent par `partition_offset`. Un pipeline ne déclare pas de nombre de lignes attendu. Une période partielle se juge par un contrôle de Table (D576), choix de Shan (2026-12-04) : seule la source sait quelles périodes sont ouvertes.

### D1082 — Des événements d'avancement vers les flows
Le serveur publie trois événements, choix de Shan (2026-12-04, noms neutres) :
- `pipeline.run_finished` : fin d'un run, avec sa raison.
- `pipeline.partition_completed` : une partition est complète. Il porte la partition (objet et chaîne), son `complete_through` et la dernière transaction de chaque Table écrite.
- `pipeline.caught_up` : la source n'a plus rien à donner, pour toutes les positions du pipeline.

Une partition est complète quand aucun élément n'est `pending`, `waiting` ni `failed` à reprendre. Un élément `empty` réglé compte comme fini. Un client peut donc lancer sa synchro sans lire `…/progress`. La publication suit la forme de `dataset.committed` : l'événement reste 7 jours dans `flow_events` (D1294). Un flow de l'org reçoit l'événement par un nouveau nœud `pipeline_trigger` (choix de Shan, 2026-12-04). `dataset_trigger` garde les seuls événements de Table. Un webhook vers un client externe est un nœud HTTP de ce flow, sans nouveau canal sortant (D998).

Mise en œuvre (lot 4, 2026-12-05) :
- **File** : le run met ses événements dans `flow_events` à sa fin (D1294, `flow-engine.md` §3.12).
- **Charges** : `run_finished` porte `run`, `reason`, `items`, `rows` et `code`. `partition_completed` porte `partition`, `axes`, `complete_through` et `tables` (nom de Table vers dernière transaction). `caught_up` porte `run`.
- **Élément ouvert** : `pending`, `waiting`, ou `failed` avec une reprise prévue (`retry_after`). Un `failed` sans reprise prévue compte comme fini.
- **Sur transition seulement** : `partition_completed` part quand une partition touchée par le run devient complète. `caught_up` part une fois, quand `pipeline_runs.source_left` passe de vrai (ou absent) à faux. Un run en échec ne dit rien de la source.
- **Nœud** : `pipeline_trigger` prend `pipeline` (uuid d'org ou `<pack>/<key>`) et `on` (vide pour tous, ou `run_finished`, `partition_completed`, `caught_up`). Comme pour `dataset_trigger`, `msg.topic` porte le nom complet (`pipeline.run_finished`). Le serveur relit le nœud dans la version déployée : il donne seulement les événements de l'org du flow (R1, R5). Le déploiement vérifie que le pipeline existe (`pipeline-not-found`). Violations : `pipeline_trigger_unset`, `pipeline_trigger_invalid`.

### D1083 — Reprendre les éléments en échec
`POST …/items/retry` remet à prendre les éléments `failed` d'un pipeline, avec un filtre facultatif par `code` et par partition. La route demande `pipelines:run`. Elle ne lance pas de run : le prochain run prend ces éléments. Le MCP la garde `EXCLUDED` (motif sortant).

### D1084 — Un pipeline en rattrapage enchaîne ses runs
Choix de Shan (2026-12-04), étendu aux deux sortes le même jour. Un pipeline en `catching_up` (§3.15), de pack ou d'org, est relancé au balayage suivant si aucune pause d'hôte n'est active. Il n'attend pas `schedule` ni l'horaire D575. `every`, la pause D938 et le parallélisme D1086 bornent toujours la cadence. Un pipeline à jour revient à son horaire. Raison : `schedule` se compte depuis la fin du run. Une reprise de plusieurs milliers de fichiers plafonnait sinon à un run par période d'horaire.

### D1085 — La version du pack entre au lignage
Choix de Shan (2026-12-04). Une transaction écrite par un pipeline de pack garde la version du pack installé dans son lignage (D574). Un pipeline d'org garde déjà sa version. Un client relie ainsi chaque transaction au YAML qui l'a écrite. Forme : l'auteur va sur la transaction elle-même, car un pipeline qui ne lit aucune Table n'a pas de ligne dans `dataset_transaction_inputs`. `dataset_transactions` gagne `pipeline_ref` (uuid d'un pipeline d'org, ou `<pack>/<key>`) et `pipeline_version` (version d'org, ou version du pack installé). `DatasetTransaction` les expose en `pipeline: TransactionWriter {ref, version, run_id}`, `null` hors pipeline. `run_id` nomme le run qui a écrit (`catalog.md` D1229). `commit()` les écrit pour toute transaction d'un pipeline, avec ou sans Table en entrée, `replace` et tranches compris. Cette arête « pipeline écrit Table » sert aussi le lignage (D1089).

### D1090 — Une lecture à curseur avance par tranches
Choix de Shan (2026-12-04). Avant, une lecture `connector` qui dépassait son plafond d'octets échouait. Un gros import initial n'avançait donc jamais. Maintenant, une lecture à curseur lit dans l'ordre du curseur jusqu'au plafond. Elle coupe seulement entre deux valeurs différentes du curseur, pour ne jamais perdre une ligne. Le run commite cette tranche et avance le curseur. Il finit avec `capped: true`. Le pipeline passe en `catching_up`, et D1084 enchaîne les tranches. Une lecture sans curseur qui dépasse le plafond échoue toujours.

Mise en œuvre (lot 2, 2026-12-04) :
- **PostgreSQL** : le moteur mesure la tranche avant le `COPY`, à 80 % du plafond (4 Go), dans le même instantané. Un `COPY` arrêté en route rend la connexion inutilisable. Si la tranche dépasse quand même le plafond, le run échoue (`too_large`).
- **MySQL** : la coupe se fait ligne à ligne, dans l'ordre du curseur.
- **REST** : la coupe se fait ligne à ligne, page après page. La limite de pages coupe comme le plafond. L'ordre d'une API n'est pas connu, donc le moteur le vérifie, choix de Shan (2026-12-05). Si une valeur du curseur est plus petite que la précédente, le run échoue (`connector-cursor-unordered`) et le curseur reste. Une ligne sans valeur du curseur reste avec les lignes voisines.
- **Pas de tranches avec `replace: true`** : chaque tranche remplacerait la précédente.
- **Une seule valeur du curseur plus grande que le plafond** : le run échoue (`too_large`).
- `pipeline_cursors.capped` garde l'arrêt au plafond. Un curseur arrêté au plafond met le pipeline en `catching_up`.

### D1086 — Parallélisme par pipeline, plafond par org
Choix de Shan (2026-12-04). Le verrou d'un run par org (`PIPELINE_RUN`) disparaît. Le document déclare `concurrency: { runs, items }`, 1 et 1 par défaut. L'admin plateforme fixe le plafond de chaque org (`PUT /system/orgs/{org_id}/pipeline-concurrency`), 2 runs et 4 éléments par défaut, comme le quota de Tables (SEC-82). Le plus petit l'emporte. Aucune variable d'environnement. Raison : un petit serveur et un grand cluster ne débitent pas pareil, et le code d'une org est non fiable : sans plafond, une org sature les pods et l'egress partagés. Un run réserve ses éléments. `replace: true` et une étape `connector` (curseur ou boîte d'un webhook) exigent `runs: 1` (`concurrency_conflict`).

Pipeline de pack, choix de Shan (2026-12-04) : l'auteur du pack déclare `concurrency` dans le document, car il connaît ce que la source tolère. Une org peut seulement baisser cette valeur pour elle (`PUT /pipelines/packs/{pack}/{key}/concurrency`). Le plafond de l'org borne le tout.

Mise en œuvre (lot 2, 2026-12-04) :
- **Admission** : un run ouvre sa ligne de journal sous un verrou court de l'org, si l'org et le pipeline ont un créneau libre. Sans créneau, le balayage des packs passe le pipeline jusqu'au tour suivant, un job d'org revient en file, et un run demandé par une route attend 30 s au plus.
- **Écriture d'une Table** : une Table n'a qu'une transaction ouverte à la fois. Les lectures et les collectes tournent donc en parallèle, mais l'ajout et le commit dans une même Table prennent un verrou de cette Table, commun à tous les pods.
- **Réservation** : `pipeline_reservations` garde l'élément et son run. La réservation d'un run fini ou perdu est ignorée et remplacée.
- **Plafond de l'org** : il est stocké comme le quota de Tables, dans `system_settings`, par org.
- **File des jobs d'org** : un pipeline a au plus un job en file. `POST /pipelines/{id}/runs` refuse (`pipeline-run-active`) quand les jobs en file et en cours atteignent le parallélisme effectif. Un job refusé à l'admission revient en file sans compter de tentative.
- **Par serveur** : 8 travailleurs pour les jobs d'org, et 16 runs de pack au plus lancés par balayage. Le plafond de l'org et le parallélisme du pipeline les bornent encore. Plus de pods donnent donc plus de débit.
- **Tour d'écriture d'une Table** : un verrou consultatif `TABLE_WRITE` sur l'id de la Table. Une écriture attend son tour 600 s au plus.

### D1087 — Semaine, trimestre et axe de progression
Choix de Shan (2026-12-04). Les périodes d'un axe sont `hour`, `day`, `week` (semaine ISO, `2026-W49`), `month`, `quarter` (`2026-Q4`) et `year`. L'axe de progression est l'axe de périodes au pas le plus large. Les autres axes de périodes entrent dans la case : une case jour compte ses heures. Le document peut nommer un autre axe par `progress: <as>` sur l'énumération. Une partition est faite des axes qui ne sont pas des périodes.

### D1088 — Un document, deux vues : graphe d'étapes et texte
Choix de Shan (2026-12-04). Le studio édite le même document YAML dans un graphe d'étapes et dans le texte (§3.16). Le graphe utilise `EditorShell` (D222) : palette des étapes de D936, inspecteur par étape, état du dernier run par nœud. Une modification dans le graphe réécrit seulement la valeur du champ touché, choix de Shan (2026-12-05). Une fonction pure de `pnex-core` trouve son emplacement avec les marques du parseur `saphyr`, et remplace ces octets. Le reste du document garde ses octets, commentaires compris. La fonction `pipeline::edit::set` garde le style de la valeur remplacée : nue, entre guillemets simples ou doubles, ou bloc `|` avec son indentation. Une valeur nue qui se lirait comme un autre type (`yes`, `null`, `a: b`) passe entre guillemets doubles. Après la modification, la fonction relit le document. Si le chemin ne donne pas la valeur demandée, rien ne change. Un champ absent s'ajoute après la dernière entrée de sa table : une ligne à part dans une table en blocs, `, clé: valeur` dans une table `{…}`. La palette ajoute une étape par `pipeline::edit::add_step`, avec ses champs requis vides : le document reste refusé tant que le formulaire ne les remplit pas. Le formulaire de l'inspecteur vient des types des étapes : un schéma JSON (`schemars`) et un seul formulaire générique, choix de Shan (2026-12-05). Ses libellés et aides sont les clés `pipe-step-<kind>-<field>` et `pipe-step-<kind>-<field>-help` des deux `.ftl`. `<field>` est le chemin du champ dans le corps de l'étape, éléments de liste omis : `pipe-step-write-objects-objects-key`. Un même nom peut avoir deux sens dans une étape (`name` d'une Table, `name` d'un lien), donc le chemin entier sert de clé. `pipeline::form::step_fields` lit le schéma et donne la liste des champs, avec leur forme : texte, nombre, booléen, choix, ou autre. Une liste ou une table de valeurs se modifie dans la vue texte. Un test vérifie qu'aucune ne manque. Vérification et tests restent ceux de D934 et D945. Un pipeline de pack s'ouvre en lecture seule : son mode Lire montre le même graphe, et le formulaire sans champ modifiable. Remplace le graphe de tables en lecture seule du studio. Choix de réalisation (2026-12-05) :

- Une flèche relie une étape à la dernière étape avant elle qui produit (`as`) la table de travail qu'elle lit (`from`, `for_each`). Une étape `sql` lit les noms de tables de travail que cite son texte.
- Chaque nœud montre les lignes de son étape au dernier run. La n-ième étape d'une sorte prend la n-ième ligne du journal de cette sorte. Une étape en échec est marquée.
- Un clic sur un nœud ouvre l'onglet Étape de la colonne, avec le formulaire. La Table que l'étape lit ou écrit, si l'org la tient, montre ses premières lignes sous le graphe.
- L'onglet Code sélectionne les lignes de l'étape choisie (`pipeline::edit::step_ranges`).
- La palette ajoute la nouvelle étape après l'étape choisie, ou en tête si aucune n'est choisie.

### D1089 — Lignage à partir d'un objet, flows compris
Choix de Shan (2026-12-04). Le lignage se lit à partir d'un objet de données, un niveau à la fois, jamais pour toute l'org : un graphe de 10 000 pipelines ne se lit pas (§3.16). `GET /lineage/{node}` rend l'amont et l'aval de l'objet, groupés par sorte, avec leur état et un compte par groupe. `GET /lineage/{node}/neighbors` pagine un groupe. Les flows en font partie, pour montrer où passe le volume (pipelines) et où passe le réactif (flows), selon D998. L'UI montre le lignage dans un mode Lignage de la page de l'objet, à côté d'Observer et de Modifier : un graphe plein écran, aval paginé. L'appelant voit seulement les voisins qu'il peut lire. Les autres sont comptés, jamais nommés.

### D1114 — Graphe d'étapes de haut en bas
Choix de Shan (2026-12-06). Le graphe d'étapes d'un pipeline se lit de haut en bas, et le graphe d'un flow de gauche à droite. Le sens montre au premier regard le traitement par lots (pipeline) et le traitement en direct (flow), selon D998. Le graphe suit aussi l'ordre du document YAML, affiché à côté de lui. Le lignage garde le sens de gauche à droite : l'amont à gauche, l'aval à droite, une colonne par pipeline ouvert (D1089).

### D1116 — Compaction : une transaction `compact` sur une plage d'`append`
Validée par Shan le 2026-12-08. Une compaction remplace une plage de transactions `append` par des fichiers qui portent les mêmes lignes (§3.17). Elle ne réécrit jamais toute la Table. Pour une réécriture complète, un `snapshot` reste la voie normale.

### D1117 — Compaction déclenchée par l'état de la Table, pas par un horaire
Validée par Shan le 2026-12-08. Le tick de `data_builds` décide, d'après le nombre de petits fichiers de la vue. Il n'y a ni CronJob ni Spark. Un admin d'org peut aussi demander une compaction tout de suite (« Compacter maintenant », choix de Shan, 2026-12-08). Le seuil `min_files` ne s'applique pas à cette demande.

### D1118 — Une compaction est invisible pour l'aval
Validée par Shan le 2026-12-08. Une compaction ne publie aucun événement, n'écrit pas de lignage, ne lance pas de contrôles et ne change pas la fraîcheur.

### D1125 — Clé de tri : défaut du pipeline, réglage de la page Table
Choix de Shan (2026-12-08). L'étape `write` d'un pipeline peut déclarer `compact_sort`, comme `retain_days`. Un pack donne ainsi le défaut de ses Tables, par exemple device puis temps pour la télémétrie. L'écriture pose la clé seulement si la Table n'en a pas. L'auteur peut la changer dans la page de la Table, et le pipeline ne l'écrase pas ensuite.

### D1126 — Télémétrie froide : un writer dans le serveur, rien à côté
Choix de Shan (2026-12-08). La télémétrie des devices peut aller dans une Table dès l'arrivée, en plus d'OpenObserve (revoit D86). Cette écriture doit vivre dans le serveur pnex-rs. PNeX ne déploie aucun composant à côté pour elle (ni Arroyo, ni autre service). La spécification reste à écrire.

### D1127 — Catalogue Iceberg REST : dans un second lot
Choix de Shan (2026-12-08). La migration vers Iceberg (D1060) garde le catalogue dans PostgreSQL, pour l'usage interne seulement. Un catalogue REST pour les moteurs externes vient ensuite, quand le mode d'accès externe respecte les droits, les marquages et l'effacement.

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

### D1240 — Question bornée sur les Tables, sans pagination
Choix de Shan (2026-12-14), codé. Un flow peut jouer une requête nommée sur les Tables (D948), par le moteur de `/analysis` et sous les droits de qui déploie. Un résultat de plus de 500 lignes ou 1 Mio est une erreur, jamais un résultat coupé (§3.7). La requête vient d'un pack, de l'org ou du nœud. Le droit d'analyse suffit pour l'écrire dans un nœud.

### D1241 — Consommateur de Table : `table_consumer`
Choix de Shan (2026-12-14, précisé le 2026-12-19), codé. Un nœud source parcourt une Table page par page. Son curseur suit les transactions. Il avance quand le flow a fini la page, par le jeton de livraison de D1294 : le nœud `table_ack` est abandonné. Le flow reçoit les ajouts et les remplacements, pas les suppressions. Le nœud affiche son retard. Une org déploie 20 consommateurs au plus. Le worker lit le Parquet, jamais le runtime (D573).

### D1242 — Protection du temps réel et droits
Choix de Shan (2026-12-14), codé. Les pages d'un consommateur passent derrière les événements des devices et des triggers. Les droits de qui déploie sont relus à chaque page. Un curseur sur une version purgée arrête le nœud, et un humain choisit la reprise. Un `table_consumer` déployé ajoute une arête Table → flow au lignage, comme `dataset_trigger` (D1089). Un pool de runtime séparé pour les flows de fond reste possible plus tard, sans changer le modèle.

### D1290 — Collection de requêtes
Une requête d'org est dans une seule collection d'org. Les requêtes d'un pack forment la collection du pack. La collection remplace le premier niveau du dossier. La migration a converti ce niveau, sinon le connecteur, sinon `Tables`.

### D1291 — Le nœud choisit l'instance
Le nœud `named_request` garde le connecteur de la requête, en choisit un autre, ou donne une adresse à lui. Le choix est dans la version du flow, et le deploy le vérifie (`named_request_invalid`).

### D1292 — Un connecteur sert une collection
`connectors.collection` vaut l'id d'une collection d'org, la clé d'un pack installé, ou rien. Un connecteur livré par un pack sert la collection du pack.

### D1293 — Filtres du journal des appels
La ligne du journal garde la requête et sa collection. `GET /external-calls` filtre par appelant, connecteur, collection, requête, action, résultat et période.

### D1297 — Zone brute : tout fichier collecté va tel quel sur S3
Choix de Shan (2026-12-15), codé. La collecte écrit en flux, sans décoder. Revoit le retrait de la zone de transit (D318).

### D1298 — Le serveur ne décode aucun fichier
Choix de Shan (2026-12-15), codé. `unpack`, `extract` et `read` vont au worker. Applique D943.

### D1299 — DataFusion est le seul chemin des données
Choix de Shan (2026-12-15), pas codé. Un lecteur de D939 est une source de format.

### D1300 — Une table de travail est un ensemble de fichiers Parquet sur S3
Choix de Shan (2026-12-15), codé. Amende D935.

### D1301 — Une constante de taille devient un budget par org
Choix de Shan (2026-12-15), codé pour la collecte, la décompression et l'écriture d'une étape : quatre fois le quota de Tables de l'org.

### D1302 — Pas de copie d'une autre plateforme
Choix de Shan (2026-12-15). Le §3.18 tient la liste des erreurs à ne pas refaire.

### D1303 — Défaire et refaire, reprise par tranche
Choix de Shan (2026-12-15), pas codé : chaque lot retire l'ancien chemin, sans drapeau ni double voie. Proposé : la reprise se fait par tranche et remplace D346. Le mode de commit suit le mode d'écriture (§3.18).

### D1304 — La collecte reprend par `Range`
Proposé. `ETag` et date de la source servent à D349.

### D1305 — L'identité d'un objet brut est son empreinte par parties
Proposé. Ce n'est pas un sha256 du flux entier.

### D1306 — Un déploiement de workers peut limiter ses sortes de jobs
Proposé.

### D1307 — Ballista et DataFusion vivent dans `vendor/`
Choix de Shan (2026-12-15), pas codé. PNeX écrit lui-même un correctif ou une fonction qui manque, dans `vendor/patches`. Un correctif générique part aussi vers le projet d'origine. Précise D1058.

### D1308 — Le catalogue des Tables reste celui de D569 pour ce chantier
Levée par D1311 le jour même.

### D1309 — Un objet brut est une suite de parties de 64 Mio
Retenu pour le code le 2026-12-15, sur la délégation de Shan (Q-GV8), à confirmer. S3 exige la taille d'une partie multipart avant son envoi : une source sans taille connue ne peut donc pas annoncer une grande partie. Chaque partie devient un objet S3. En échange, un lecteur traduit une plage du fichier en plages de parties.

### D1310 — Le worker lit le brut par des adresses signées
Retenu pour le code le 2026-12-15, sur la délégation de Shan (Q-GV9), à confirmer. Les identifiants S3 du worker lisent les Tables de toutes les orgs (SEC-61), et le worker va décoder des octets non fiables. Le serveur signe donc une adresse par partie à lire, limitée aux fichiers du job et à sa durée. Les identifiants du worker ne doivent pas ouvrir la zone brute.

### D1311 — Iceberg fait partie du grand volume, sans migration douce
Choix de Shan (2026-12-15). Le lot GV3 remplace le catalogue de D569 par Iceberg (D1060). Le grand volume et Iceberg doivent être prêts pour janvier 2027. Aucun code ne convertit les Tables existantes : une instance en service se sauvegarde puis se reconstruit. Cette décision lève D1308.

### D1312 — La bibliothèque Iceberg officielle, avec notre étape de commit
Proposé. PneX emploie le crate officiel `iceberg` pour le format. PneX écrit lui-même l'action de commit qui ajoute et remplace des fichiers. Le pointeur vers les métadonnées vit dans la ligne `datasets` de PostgreSQL. Il change dans la même transaction que `dataset_transactions`. L'essai est dans `docs/journal/iceberg-rust-2026-12-15.md`. Un fork n'est pas nécessaire.

### D1313 — Un effacement expire les versions qui contiennent la personne
Proposé, codé. L'effacement (§3.11) remplace les fichiers visés dans la version courante. Si une version, courante ou passée, contenait la personne, la Table perd toutes ses versions passées (Q-GV10).

### D1333 — Un commit par exécution pour les petits fichiers
Accord de Shan (2026-12-17). Une Table garde 2 000 versions au plus. Un pipeline qui lit un petit fichier toutes les 10 s les use en 14 h. L'étape `write` peut donc déclarer `once_per_run`. Les lignes des éléments lus en entier partent dans une seule transaction, à la fin de l'exécution. Si elle échoue, aucun élément n'est marqué et une exécution suivante les relit. La page de la Table affiche la date la plus ancienne encore lisible (`readable_since`).

### D1335 — L'année en cours de HistData vient des fichiers mensuels
Choix de Shan (2026-12-17). HistData publie le fichier d'une année après sa clôture. Il retire plus tard les fichiers mensuels de cette année. Le pipeline `histdata_m1_months` lit donc les mois clos des 12 derniers mois. Le pipeline `histdata_m1` lit toujours les années closes. Les deux écrivent dans `histdata_m1` avec `key: [instrument, ts]` : une bougie déjà présente n'est pas réécrite. Le fichier annuel ajoute seulement les bougies qui manquent.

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
| `sql.columns` | Colonnes d'une table absente, lue vide |

### 6.2 Routes

| Route | Effet |
|---|---|
| `GET/POST /api/v1/pipelines`, `…/{id}`, `…/{id}/versions` | Pipelines d'org et leurs versions |
| `POST /api/v1/pipelines/validate` | Vérifie un document, joue ses tests, rend `PipelineCheck` |
| `POST /api/v1/pipelines/probe` | Sonde : lit un document jusqu'à l'étape `step`, sur un élément, sans écriture. Rend le journal des étapes et 20 lignes en texte (`pipelines:run`) |
| `POST /api/v1/pipelines/{id}/runs` | Lance un run (job en file) |
| `PUT /api/v1/pipelines/{id}/schedule` | Horaire d'une cible |
| `GET/POST /api/v1/data-builds`, `…/plan` | Exécutions enchaînées |
| `/api/v1/datasets…` | Tables, transactions, échantillon, profil, fraîcheur, identité, lignage, envoi par parties |
| `/api/v1/connectors…`, `POST …/{id}/secret`, `POST …/{id}/test` | Connecteurs |
| `POST /api/v1/hooks/{id}` | Entrée d'un webhook (`Public`, signature) |
| `GET /api/v1/analysis/named`, `POST …/{pack}/{key}` | Requêtes nommées |
| `PUT /api/v1/system/orgs/{org_id}/connector-hosts` | Hôtes privés d'une org (admin plateforme) |
| `PUT /api/v1/system/retention/history` | Rétention de `object_changes` (admin plateforme) |

Routes d'observation et de graphe (D1076–D1089). `{ref}` vaut `{id}` pour un pipeline d'org, `packs/{pack}/{key}` pour un pipeline de pack. Les droits suivent D1076. Le MCP expose les lectures (JSON). La CLI `pnex` les reçoit du spec (D251).

| Route | Effet |
|---|---|
| `GET /api/v1/pipelines/packs/{pack}/{key}` | Pipeline de pack installé : document livré, horaire, version du pack (`PackPipeline`). 404 `pipeline-not-found` si le pack n'est pas installé |
| `GET /api/v1/pipelines/packs/{pack}/{key}/runs/{run_id}` | Détail d'un run de pack (`PipelineRunDetail`) : la ligne du journal et `journal`, ses étapes (choix de Shan, 2026-12-05) |
| `GET /api/v1/pipelines/board?state=&q=&origin=&pipeline=&limit=&offset=` | Liste des pipelines d'org et de pack : `Paginated<PipelineBoardRow>` (état, raison, 20 dernières fins, position, prochain run, Tables écrites), comptes par état, pauses d'hôte actives. Calculée en requêtes ensemblistes, jamais un appel par pipeline (`pipelines:read`, choix de Shan, 2026-12-05). Filtre `label` (D218). Un pipeline de pack porte ses étiquettes sous la sorte `pipeline` et l'id `<pack>/<key>`, tant que son pack est installé. Une ligne porte aussi `last_rows` et `position.complete_through`. La valeur d'un curseur est une donnée de la source : elle vaut `null` sans `datasets:read` et les marquages des Tables écrites. `counts` compte les lignes de `q`, `origin` et `label`, avant le filtre d'état. Le filtre `pipeline=<id|pack/key>` rend la ligne d'un seul pipeline, pour l'en-tête de sa page |
| `GET /api/v1/pipelines/{ref}/progress` | État, dernier run, prochain run, positions, débit, `eta`, pause d'hôte. 200 partitions au plus |
| `GET /api/v1/pipelines/{ref}/partitions` | Partitions d'une position `items`, `Paginated<PartitionProgress>`, dans l'ordre de prise |
| `GET /api/v1/pipelines/{ref}/runs` | Journal des exécutions, `Paginated<PipelineRunLine>`, filtres `reason` et `run_id` |
| `GET /api/v1/pipelines/{id}/runs/{run_id}` | Détail d'un run d'org : le job et ses étapes (`PipelineRun`). `{run_id}` vaut l'id d'une ligne du journal ou l'id du job rendu par `POST …/runs` |
| `GET /api/v1/pipelines/{ref}/coverage?from=&to=&step=&partition_offset=` | Couverture période × partition (`PipelineCoverage`). `step` vaut `hour`, `day`, `week`, `month`, `quarter` ou `year`, au pas de l'axe ou plus large, sinon `field-invalid`. `from` et `to` sont des libellés de période (`2024-03-05`, `2024-W09`, `2024-03`, `2024-Q1`, `2024`). Sans `from`, les 366 dernières périodes. Cases creuses : une période sans élément n'a pas de case. `step` vaut `null` sans axe de périodes |
| `GET /api/v1/pipelines/{ref}/errors` | Échecs groupés par `code`, le plus gros groupe d'abord, 20 éléments au plus par groupe (`PipelineErrors`) |
| `POST /api/v1/pipelines/{ref}/items/retry` | Remet à prendre les éléments en échec. Corps `{code?, partition?}`, réponse `{items}` (`pipelines:run`, MCP `EXCLUDED`) |
| `GET /api/v1/lineage/{node}` | Amont et aval d'un objet, un niveau. Chaque groupe porte `direction`, `kind`, `count`, `hidden` et les 20 premiers voisins par nom. Chaque voisin porte son état (`pipeline_state`, `late` pour une Table au-delà de `max_age_hours`, `stopped` pour un flow) la sorte d'arête (`data` ou `trigger`) et `via`, les Tables lisibles par où passe l'arête. L'objet central porte `last_run` s'il est un pipeline. 404 `lineage-node-not-found` si l'objet est absent ou illisible. `{node}` vaut `source:host:<host>`, `source:connector:<uuid>`, `pipeline:{ref}`, `table:{id}`, `type:{key}` ou `flow:{id}`. Le `/` d'une référence de pack s'encode : `pipeline:markets%2Fhistdata_m1` |
| `GET /api/v1/lineage/{node}/neighbors?direction=&kind=` | Un groupe de voisins, `Paginated<LineageNode>`. `direction` vaut `upstream` ou `downstream`, `kind` vaut `source`, `pipeline`, `table`, `type` ou `flow` |
| `GET /api/v1/pipelines/packs/{pack}/{key}/concurrency` | Parallélisme d'un pipeline de pack : valeur du document, valeur baissée par l'org, valeur effective (`pipelines:read`) |
| `PUT /api/v1/pipelines/packs/{pack}/{key}/concurrency` | Baisse le parallélisme d'un pipeline de pack pour l'org, jamais au-dessus du document (`pipelines:write`) |
| `GET /api/v1/system/orgs/{org_id}/pipeline-concurrency` | Plafond de parallélisme d'une org (admin plateforme) |
| `PUT /api/v1/system/orgs/{org_id}/pipeline-concurrency` | Plafond de parallélisme d'une org (admin plateforme) |

Forme de `GET …/progress` (schéma de travail, noms à figer au codage). Trois exemples, un par sorte de position :

```yaml
# Énumération suivie avec un axe de périodes (DVF, une année par élément)
state: catching_up        # due | running | paused | waiting_upstream | catching_up | up_to_date | failed
reason: null
last_run: { started_at, finished_at, reason: done, items: 1, rows: 3480112, bytes: 412000000 }
next_run_at: 2026-12-04T23:00:00Z
current_item: null        # { partition, label, period } during a run
pause: null               # { host, pushes, until }
positions:
  - kind: items
    total: 12
    by_state: { done: 9, empty: 0, failed: 0, waiting: 0, pending: 3 }
    progress_axis: year                # null without a period axis
    complete_through: 2022             # null without a period axis
    total_changed_at: null
    partitions_count: 1
    partitions:                        # 200 at most, then …/partitions
      - partition: {}
        label: ""
        order: 0
        state: active                  # active | retired
        total: 12
        by_state: { done: 9, empty: 0, failed: 0, waiting: 0, pending: 3 }
        complete_through: 2022
        eta: { at: 2026-12-05T02:00:00Z, reason: null }
tables:
  - { table: dvf_sales, transaction_id: 4812, committed_at: 2026-12-04T22:14:00Z }
throughput: { h1: { items, rows, bytes }, h24: { items, rows, bytes } }
eta: { at: 2026-12-05T02:00:00Z, reason: null }   # at null + reason no_measure or stalled
```

```yaml
# Pipeline d'org qui lit un ERP par un connecteur à curseur
state: up_to_date
positions:
  - kind: cursor
    connector: erp
    column: updated_at
    value: "2026-12-04T21:58:03Z"
    advanced_at: 2026-12-04T22:00:12Z
    capped: false                      # true: the last read stopped at its cap
    next_full_read_at: 2026-12-07T02:00:00Z
eta: { at: null, reason: no_items }
```

```yaml
# Pipeline d'org qui lit la boîte d'un webhook
state: catching_up
positions:
  - kind: inbox
    connector: shop_orders
    last_received_at: 2026-12-04T22:13:40Z
    unread: 1840
    oldest_unread_at: 2026-12-04T21:40:02Z
```

### 6.3 Écrans

`/pipelines` a trois onglets : Pipelines, Tables, Connecteurs. La liste des pipelines montre les pipelines d'org et de pack, avec leur origine, leur état, leurs dernières fins, leur position en une ligne et leur prochain run. Un pipeline en échec ou en pause dit dans sa cellule d'état ce qu'il touche à un niveau (D1089). Les exécutions enchaînées passent dans la page de leur cible.

La page d'un pipeline a trois modes dans son en-tête :
- **Observer**, par défaut. Une carte de synthèse montre l'état, sa raison, l'élément en cours, la position selon sa sorte, le prochain run, la fin estimée et le débit. La couverture suit, sur toute la largeur, s'il y a un axe de progression. Puis les exécutions, avec une barre par run : la durée de chaque étape, à l'échelle du run le plus long de la page. À côté : horaire et parallélisme, erreurs groupées par code avec l'action « Reprendre les éléments en échec », Tables écrites, pause d'hôte. Sans `datasets:read`, Observer montre seulement le journal.
- **Modifier** : le graphe d'étapes et le texte (D1088), la sonde, les tests, l'horaire et le parallélisme. La colonne a trois onglets : Étape, Code et Planification. « Colonne », « Versions » et « Enregistrer » n'apparaissent que dans ce mode.
- **Lignage** : le graphe de l'amont, du pipeline et de son aval (§3.16, D1089). L'aval montre 8 voisins par page. Un pipeline de l'aval ouvre son propre aval : 8 voisins, puis « et N autres ». Les voisins cachés sont comptés en bas. La troisième ligne d'un voisin dit son état : état du pipeline, « En retard » pour une Table, « Arrêté » pour un flow. L'état est aussi dans le point de couleur et l'infobulle. Chaque lien d'un pipeline dit la Table lue ou écrite (« lit erp_orders », « écrit ventes »), choix de Shan (2026-12-05). `LineageNode` porte `via`, la liste de ces Tables, sans compte de lignes. Deux pipelines sont voisins quand l'un écrit une Table que l'autre lit, d'après les arêtes enregistrées et les transactions. `via` nomme seulement les Tables que l'appelant peut lire, marquages compris. Une Table cachée garde le voisin et laisse `via` vide. La boîte centrale montre le nom, l'état, les sortes d'étapes dans l'ordre et la dernière exécution (« Dernière exécution 22:00, 214 lignes »), choix de Shan (2026-12-05). `ObjectLineage` porte `last_run`, pour un pipeline seulement.

L'état d'un pipeline s'affiche dans l'en-tête, à côté du nom, dans les trois modes (choix de Shan, 2026-12-05). La pastille est verte si le pipeline est à jour, rouge s'il est en échec, grise sinon. Son infobulle donne la raison. Elle lit `GET /pipelines/board?pipeline=<ref>`. Observer garde la raison et l'élément en cours, sans autre pastille. Une seconde pastille montre l'exécution enchaînée en cours (pipeline d'org) ou le pack et sa version (pipeline de pack). « Exécuter » apparaît dans tous les modes d'un pipeline d'org.

La page d'un pipeline de pack a la même coquille d'éditeur (D222). Ses modes sont Observer, Lire le document (le YAML livré, en lecture seule) et Lignage. Elle n'a pas « Exécuter ». L'en-tête montre le pack et sa version, et le bouton des étiquettes. `PackPipeline` donne `steps`, les sortes d'étapes dans l'ordre.

La page d'une Table, d'un type d'objet ou d'un flow a aussi un mode Lignage, avec le même graphe centré sur elle (D1089).

`/pipelines/tables/:id` montre une table. Pas de lecteur commun D220, pas de « Reprendre au traitement N ».

### 6.4 Compaction (D1116–D1118)

Migration :

```sql
ALTER TABLE dataset_transactions DROP CONSTRAINT dataset_transactions_kind_check;
ALTER TABLE dataset_transactions ADD CONSTRAINT dataset_transactions_kind_check
  CHECK (kind IN ('snapshot', 'append', 'compact'));

-- A compaction must not block a pipeline (requirement 4.4.4).
DROP INDEX dataset_transactions_one_open;
CREATE UNIQUE INDEX dataset_transactions_one_open
  ON dataset_transactions (dataset_id) WHERE state = 'open' AND kind <> 'compact';
CREATE UNIQUE INDEX dataset_transactions_one_compaction
  ON dataset_transactions (dataset_id) WHERE state = 'open' AND kind = 'compact';

ALTER TABLE datasets ADD COLUMN compact_sort jsonb;  -- ordered column names, or NULL

ALTER TABLE pipeline_step_jobs DROP CONSTRAINT pipeline_step_jobs_kind_check;
ALTER TABLE pipeline_step_jobs ADD CONSTRAINT pipeline_step_jobs_kind_check
  CHECK (kind IN ('sql', 'call', 'compact'));
```

Les deux contraintes `CHECK` existantes ont le nom par défaut de PostgreSQL (`<table>_kind_check`), car elles sont déclarées sur la colonne.

Le catalogue Iceberg ajoute ces colonnes (migration 226) :

| Colonne | Contenu |
|---|---|
| `datasets.metadata` | Le pointeur. `NULL` : la Table n'a aucune version lisible |
| `datasets.rows`, `bytes`, `files`, `small_files` | Comptes de la version courante, écrits avec le pointeur |
| `datasets.expired_seq` | Les versions antérieures à cette transaction ont expiré |
| `dataset_transactions.snapshot_id` | La version que la transaction a écrite |
| `dataset_transactions.sha256` | Empreinte du fichier d'un chargement. Le même fichier ne fait pas de nouvelle version |

Sous `org_<n>/datasets/<table>/`, chaque transaction a son dossier `<transaction>/`. Les métadonnées sont dans `metadata/`.

La migration 226 vide toutes les Tables et la mémoire des pipelines (éléments suivis, curseurs). Elle ne convertit aucun fichier (D1311).

Job `compact` (`pipeline_step_jobs`, `kind = 'compact'`) :

| Champ | Contenu |
|---|---|
| `settings.files` | Clés S3 du lot, dans l'ordre des commits |
| `settings.sort` | Clé de tri de la Table, ou absent |
| `output_key` | `<préfixe de la Table>/<id de la transaction compact>/<n>.parquet` |
| `compaction_id` | La transaction `compact` du lot |
| `rows`, `bytes`, `sha256` | Écrits par le worker à la fin du job |

Le worker ordonne sa file ainsi : `ORDER BY (kind = 'compact'), created_at` (exigence 4.4.5). Il compte les jobs `compact` en cours avant d'en prendre un (exigence 4.4.6).

Seuils (constantes de `pnex_core::datasets`, valeurs de départ de Q-C1) :

| Constante | Valeur |
|---|---|
| `COMPACT_SMALL_BYTES` | 64 MiB |
| `COMPACT_TARGET_BYTES` | 512 MiB, au plus (exigence 4.4.12) |
| `COMPACT_MIN_FILES` | 16 |
| `COMPACT_MAX_RUNNING` | 2 |

Routes :

| Route | Droit | Effet |
|---|---|---|
| `PUT /api/v1/datasets/{id}/compact-sort` | `datasets:write` | Remplace la clé de tri (D1125) |
| `POST /api/v1/datasets/{id}/compactions` | `datasets:compact` (Admin) | Ouvre une compaction tout de suite, dès 2 petits fichiers à la suite (D1117). Réponse 202 |

Le `write` d'un pipeline accepte `table.compact_sort` (D1125). Une compaction ouverte reçoit un battement à chaque tick. Si ses jobs ne sont pas tous finis au bout d'une heure, le serveur l'annule (`pipeline-timeout`) : un effacement de la Table attend tant qu'elle est ouverte.

La purge des Tables supprime aussi, une fois par jour, les fichiers orphelins de plus de 7 jours. Un fichier est orphelin si sa Table ou sa transaction n'existe plus, si sa transaction est purgée, ou si sa transaction est validée sans lui. `storage_reconcile` reste en lecture seule pour les autres domaines.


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
- `path` commence par `/`. Il ne contient ni schéma, ni hôte, ni segment `.` ou `..` (§4.2, exigence 4). Une valeur vide, `.` ou `..` y est refusée.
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
- Codes : `named-request-not-found`, `named-request-name-taken`, `named-request-version-conflict`, `named-request-connector-missing`, `named-request-page-too-large`, `named-request-in-use`. Au deploy : `named_request_unset`, `named_request_invalid`, `named_request_unresolved`.
- Tester une écriture `http` ou `graphql` exige `confirm: true`.
- Tester une écriture SQL l'annule par `ROLLBACK`. Une table MySQL sans transaction (MyISAM) garde l'écriture : PNeX ne peut pas l'annuler.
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

### 6.7 Grand volume (D1297–D1310, proposé)

| Préfixe S3 | Contenu | Fin de vie |
|---|---|---|
| `org_<id>/datasets/_raw/<objet>/<rang>` | Parties d'un objet brut | Fin de l'exécution |
| `org_<id>/pipeline-steps/<exécution>/<étape>/<rang>.parquet` | Fichiers de travail | Fin de l'exécution |

Le worker a déjà accès à `pipeline-steps/` (SEC-61). Il lit `_raw/` par des adresses signées (D1310) : la règle S3 de ses identifiants doit exclure ce préfixe. `pipeline-steps/` porte déjà les entrées et sorties des étapes `sql` et `call`.

PostgreSQL :

- `pipeline_raw_objects` : org, pipeline, adresse de la source, taille annoncée, `ETag` et date de la source, état, run qui tient la collecte, battement.
- `pipeline_raw_parts` : objet, rang, taille, sha256.
- `pipeline_step_jobs` : sortes `read`, `unpack`, `extract` et `write`, à côté de `sql`, `call` et `compact`. Le rang de la tranche et sa plage vont dans `settings`.

| Réglage | Rôle |
|---|---|
| `PNEX_PIPELINE_WORKER_KINDS` | Sortes de jobs qu'un déploiement de workers prend, séparées par des virgules : `question`, `sql`, `call`, `read`, `extract`, `unpack`, `write`, `compact`. Vide : toutes |

Code d'erreur : `pipeline-budget-exceeded`. `args.max` porte le budget.

Document du pipeline : aucun champ nouveau. Le champ `fetch.stream` n'existe plus : un document qui l'écrit est refusé.

## 7. Reste à faire

**Grand volume (§3.18, D1297–D1310) — priorité de Shan (2026-12-15) :**

Ordre (choix de Shan, 2026-12-15) : le code d'abord, avec des essais de petite taille en local. Le banc GV0 passe ensuite, sur la VM et le bucket que Shan fournit.

| Lot | Contenu | Vérification |
|---|---|---|
| GV1 | Collecte vers la zone brute, reprise par `Range`, envoi par parties du client sur la même voie | Coupure réseau et arrêt du pod au milieu : l'objet fini a la même empreinte |
| GV2 | Codé le 2026-12-15 : `read` et `unpack` au worker, par tranches pour `csv`, `lines`, lignes JSON et `parquet`. Retrait des fichiers temporaires du serveur et de `fetch.stream` | Test `a_worker_reads_a_file_in_slices_and_unpacks_an_archive`, rejeu des tests des packs |
| GV3 | Codé le 2026-12-15 : écriture par le worker, commit Iceberg (D1311, D1312), compaction, purge, effacement. Codé le 2026-12-16 : reprise d'un job dont le worker tombe, et reprise par tranche après un arrêt du serveur | Exigences 17 à 19, arrêt du worker au milieu, relecture par un moteur externe |
| GV4 | Codé le 2026-12-16 : `json` et `xml` en flux, sans plafond de document, puis `extract` au worker (pages de 64 Mo au plus) | Exigences 3 et 11 |
| GV5 | Budgets par org codés le 2026-12-16. Sortes de jobs par déploiement de workers codées le même jour, puis l'envoi par parties | Exigences 9, 16 et 22 |
| GV0 | Phase A passée à 7,5 Go et 75 Go le 2026-12-16 (`docs/journal/grand-volume-2026-12-15.md`). Reste : 750 Go, essais 2, 5 et 6 (worker tué : fait), phase B | Voir « Banc GV0 » |
| GV6 | Ballista dans `vendor/`, aligné sur le DataFusion du worker | Points « Calcul réparti (D1058) » ci-dessous |

**Banc GV0.** Le worker a 4 Go de mémoire et 20 Go d'`emptyDir` (`PNEX_PIPELINE_SPILL_MAX_GB` à 20, car son défaut est 50). Le build, la stack et le banc tournent sur une VM dédiée, jamais sur le poste de Shan (choix de Shan, 2026-12-15).

| Élément | Valeur | Raison |
|---|---|---|
| Processeur | 16 vCPU | Build et worker en parallèle |
| Mémoire | 32 Go | `scripts/guarded.sh` réserve 16 Go et refuse un build sous 8 Go |
| Disque | 3 To, SSD | Sert les deux phases. La phase A seule demande 1 To |
| Emplacement | Même région que le bucket de la phase A | Sinon le banc mesure le réseau, pas PNeX |
| Système | Linux avec systemd, Docker | `scripts/guarded.sh` crée un scope systemd |

| Phase | Stockage S3 | Place | Ce qu'elle prouve |
|---|---|---|---|
| A, en premier | Object Storage de Scaleway, un bucket dédié | VM : fichier source et débordement. Bucket : 1,3 To environ à 750 Go | Le moteur tient le volume sur un S3 réel, avec ses vraies limites d'envoi |
| B | RustFS sur la VM | VM : 2 To environ | Le stockage livré avec PNeX tient le même volume (Q-O5) |

Préparation de la phase A :

1. Créez des clés S3 limitées au bucket du banc. Ne les mettez jamais dans le dépôt.
2. Videz le bucket après chaque essai.

Le test `crates/pnex-backend/tests/large_volume.rs` joue l'essai complet à la taille demandée. Il fabrique le CSV à la volée, sans le garder sur disque. Il refuse un résultat faux et affiche les pics de mémoire :

```bash
docker compose up -d postgres valkey rustfs rustfs-init   # la stack de test
scripts/guarded.sh cargo build --release -p pnex-pipeline-worker
export TEST_DATABASE_URL=postgres://pnex:pnex@localhost:5432/pnex_test
export PNEX_WORKER_BIN=$PWD/target/release/pnex-pipeline-worker
export PNEX_PIPELINE_SPILL_MAX_GB=20
# Phase A seulement. Les clés viennent de la console S3, limitées à ce bucket.
export PNEX_BENCH_S3_ENDPOINT=… PNEX_BENCH_S3_REGION=… PNEX_BENCH_S3_BUCKET=…
export PNEX_BENCH_S3_ACCESS_KEY=… PNEX_BENCH_S3_SECRET_KEY=…
PNEX_TRIAL_MB=7500,75000,750000 scripts/guarded.sh cargo test --release -p pnex-backend \
  --test large_volume -- --ignored --nocapture
```

Essais :

1. Lancez le test aux trois tailles : 7,5 Go, 75 Go et 750 Go.
2. Refaites l'essai à 7,5 Go avec une source sans `Range`, puis en gzip.
3. Mesurez le pic de mémoire, le pic de disque et la durée, pour la collecte, la lecture et un `GROUP BY`.
4. Refaites l'essai à 7,5 Go avec `PNEX_TRIAL_EVERY_ROW=1`. Ce regroupement crée un groupe par ligne et déborde sur disque.
5. Coupez le réseau, puis arrêtez le pod, au milieu de chaque phase. Comparez le résultat à celui d'un essai sans coupure.
6. Refaites l'essai sur une source à beaucoup de petites archives (GDELT), pour `unpack` et les tranches groupées.

Le banc réussit si le pic de mémoire et le pic de disque ne montent pas entre les trois tailles.

Un regroupement avec un groupe par ligne fait exception : son débordement suit la taille du fichier. Il fait 0,76 fois le CSV dans les essais locaux. Avec 20 Go de débordement, cette forme s'arrête donc vers 25 Go de CSV. Le calcul réparti (GV6) ou un disque plus grand lève cette limite.

Un essai du code d'avant GV1 (`main` au 2026-12-15), à 3 Go, sert de référence : ce code refuse un CSV de plus de 4 Go. Le rapport va dans `docs/journal/`.

**Attention :** en phase B, l'essai à 750 Go demande 2 To environ sur le disque de la VM. Vérifiez la place avant de le lancer, et purgez l'essai précédent.

Constat du banc : la collecte envoie une partie à la fois. Une confirmation lente du stockage S3 l'arrête. Plusieurs envois en parallèle lèvent cette limite, au prix de 64 Mio de mémoire par partie.

Questions pour Shan :

- Q-GV1 : `enumerate`, `browse` et `model` lisent encore des réponses dans le serveur. Les garder là (petites pages, secrets du fournisseur d'IA), ou les déplacer aussi ?
- Q-GV2 : valeur par défaut de `raw_retain_days`. Une valeur longue aide le rejeu et l'audit. Elle double le volume et élargit l'effacement.
- Q-GV3 : petits corps de moins de 4 Mio. Ils restent en mémoire pour l'instant. Au passage des lecteurs dans le worker (GV2, GV4) : un objet S3 par corps, ou un objet par tranche qui les regroupe ? Le banc mesure les deux.
- Q-GV4 : lecteur `sqlite`. Il demande une copie locale et une bibliothèque C. L'ajouter à D939, ou demander une conversion avant l'ingestion ?
- Q-GV5 : la collecte chez le client par un agent dans son réseau (`catalog.md` D1199, lot DC1). À rattacher à ce chantier, ou à DC1 ?
- Q-GV7 : montée vers `object_store` 0.14. Elle lève l'exception `quick-xml` de `deny.toml`. Avant GV2, ou après ?
- Q-GV8 : confirmer D1309 (suite de parties de 64 Mio).
- Q-GV9 : confirmer D1310 (adresses signées par le serveur).
- Q-GV10 : confirmer D1313 (un effacement expire les versions passées), ou garder ces versions au prix d'une réécriture de tout l'historique.
- Q-GV11 : confirmer D1312 (crate officiel et commit de PneX), à la place du fork de Q-BD2.

Hors du chantier : le flux continu (D1059), la capture de changements d'une base (`catalog.md` D1200), le catalogue REST pour les moteurs externes (D1127), l'écriture d'objets d'ontologie en grand nombre (`ROWS_MAX`, D347).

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

**Requêtes nommées sur un connecteur (§3.10, D1160–D1170, D1232–D1239, en cours) :**

- Q-NQ1 à Q-NQ4 : tranchées par Shan le 2026-12-11 (D1167–D1170). Interfaces : §6.5.
- Q-NQ5 : tranchée par Shan le 2026-12-13 (D1236).
- Une étape `connector` de pipeline exige encore le connecteur que la requête nomme. Elle ne peut pas choisir une autre instance (D1291 vaut pour le nœud seul). Q-NQ6 : faut-il le même choix pour l'étape ?
- La migration inverse de D1290 remet la collection en tête du dossier. Une requête sans dossier y reçoit le nom de sa collection.
- Avec le code, dans le même lot :
  - Page du guide utilisateur : écrire, tester et jouer une requête, par l'interface et par la CLI.

**Lire une Table depuis un flow (§3.7, D1240–D1242) :**

- Le worker fait un travail à la fois. Une longue étape de pipeline retient les questions des flows, qui échouent après 60 secondes. Elle retient aussi les pages des consommateurs, qui arrivent plus tard. Un second worker lève cette limite.
- Un déploiement ne vérifie pas que la Table nommée existe. Le premier appel le dit (`analysis-table-unknown`).
- Une question déployée n'ajoute pas d'arête Table → flow au lignage.
- `table_consumer` n'annonce ni suppression ni effacement. La transaction `delete` (D569) n'existe pas encore dans le code.
- Après `table-page-stuck`, un nouveau déploiement reprend la même page. Pour la sauter, changez `from`, ou recréez le nœud.
- Une page donne un message par lot de lignes. Un nœud `json_split` sans clé la découpe, ligne par ligne.

**Imports et tables :**

- D346, D351, D354 non codées. D345 et D348 sont remplacées (D573, D577). Statut de D351 (zip à plusieurs fichiers à l'upload) à vérifier dans `import_read`.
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

**Calcul réparti (D1058) :**

- Sécurité : le serveur doit refuser le SQL sur le plan logique avant de l'envoyer au scheduler Ballista. Les executors restent sans secret ni réseau externe, avec un accès S3 seulement (D573).
- Mémoire : chaque executor doit reprendre les réglages de §3.8.
- Bascule : nommer le champ du document qui choisit le moteur réparti (D1058).
- Déploiement : chart du scheduler et des executors, mise à l'échelle.
- Dépendances : passer `cargo deny` sur l'arbre de Ballista avant l'ajout.
- Banc : mesurer une jointure réelle de plusieurs To avant le premier usage.

**Format des Tables (D1060) :**

- Droits : un moteur externe qui lit le catalogue ne doit jamais contourner les droits de l'org, les marquages (D802) ni l'effacement. Le mode d'accès externe reste à définir.
- La migration et le catalogue (D1311–D1313) sont codés.

**Compaction et grand volume (§3.17, D1116–D1118, `docs/journal/big-data-2026-12-07.md`) :**

- D1116–D1118 et D1125 : codés. Reste un contrôle dans le navigateur et un banc avec une Table de télémétrie.
- Q-C1 : valeurs de départ (`small_bytes` 64 MiB, `target_bytes` 512 MiB, `min_files` 16), choix de Shan du 2026-12-08. Les mesurer ensuite sur le banc OP1 avec une Table de télémétrie, puis les ajuster. Des seuils par Table restent possibles si le banc le demande.
- Q-C5 : compacter aussi plusieurs petits `snapshot` successifs. Hors du lot : un `snapshot` remplace déjà toute la vue.
- Q-BD2 : la mesure d'`iceberg-rust` vient d'abord (choix de Shan, 2026-12-08). Son rapport va dans `docs/journal/`. Shan choisit ensuite entre `iceberg-rust` officiel et le fork vendoré.
- D1126 : spécifier le writer de télémétrie froide dans le serveur.
- D1126 exclut un composant déployé à côté. D1059 suit la même règle depuis le 2026-12-08 : Arroyo tourne en `arroyo run`, lancé par le worker. La règle ne touche ni D1058 (Ballista) ni Iggy (`runtime.md` D1128) : ils restent des composants à part (choix de Shan, 2026-12-08).
- Manques face aux grandes plateformes, par priorité proposée : `docs/journal/big-data-2026-12-07.md` §6.

**Observation, parallélisme et graphes (§3.15, §3.16, D1076–D1089) :**

Droit des routes `/lineage` : `lineage:read`, tenu par le plus bas rôle géré (Viewer), choix de Shan (2026-12-05). Chaque voisin demande en plus le droit de lecture de sa sorte (`pipelines:read`, `datasets:read` et marquages, `ontology:read`, `flows:read`). Une source connecteur demande `connectors:read`, une source hôte `pipelines:read`. Sans ce droit, il est compté comme caché. L'objet central demande son propre droit, sinon 404 : son existence ne fuit pas.


**Limites de structure (audit du 2026-12-04, choix de Shan : questions ouvertes) :**

- Flux continu : le moteur lit par lots (D578, pas de streaming). Kafka et MQTT entrent seulement par un webhook. La capture de changements d'une base est décidée (`catalog.md` D1200), à coder. Une source en flux a besoin d'une position `stream` (décalage lu, retard).
- Dépôt de fichiers du client : un dépôt SFTP ou un compartiment du client n'est pas encore lu. La décision est prise (`catalog.md` D1199, lot DC1). Pour des documents, la forme est le média externe (`media.md` §3.15, D1380–D1390).
- Une seule énumération suivie, en première étape. Une liste, puis la fiche de chaque élément de la liste, ne se suit qu'à un niveau.

**Connecteurs :**

- TLS sans vérification du certificat (SEC-64) : `sslrootcert` par connecteur à la première demande.
- Elasticsearch : admis par `catalog.md` D1199, sans lot à ce jour.
- Q-CN2 : un `POST` en lecture (API de recherche), drapeau à ouvrir au premier besoin.
- Jeton OAuth2 non rafraîchi pendant un run. Erreur de statut REST sans le code HTTP dans `args`.

**Veille (pack `watch`, §3.14) :**

- Salons : le pack a le type `show` et les liens `exhibits_at` et `organized_by`. Aucun pipeline livré ne les remplit. Besoin générique :
  - Calendrier : un pipeline livré lit l'agenda d'un organisateur ou d'un annuaire de salons (flux, page, plan de site) et écrit des `show` (titre, dates, lieu, ville, pays, site). La clé est l'adresse du salon. Une relecture tous les N jours (D1000) suit les changements de date.
  - Exposants : un pipeline livré lit la liste des exposants d'un `show` (page ou fichier du site du salon) et donne une ligne par exposant (nom, stand, site, pays). Un flow rapproche chaque exposant d'une `organization` (`org_resolve`). Un rapprochement certain écrit le lien `exhibits_at` avec son stand. Un rapprochement douteux donne une proposition (D972). Un exposant sans rapprochement ne crée pas d'`organization`.
  - Hôtes : les sites des salons sont des adresses tenues par les objets de l'org. `object_hosts` doit donc lire aussi `show.url` (D975).
  - Rencontre sur place : un membre rencontre une personne ou une société à un salon. Le lien `met_at` part seulement d'une piste ou d'une opportunité (pack `crm`). Choix de Shan : étendre `met_at` à `person` et `organization`, ou toujours passer par une piste.
  - Lecture par une application externe : par `POST /api/v1/ontology/query` (D974), sans route dédiée. Exemples : les salons à venir par pays ou par ville, les exposants d'un salon et leur stand.
