# Grand volume et compaction des Tables (D1058, D1060, D1116–D1118, D1125–D1127, D1297–D1313, D1333)

## 1. Résumé

PNeX ingère et traite un fichier de plusieurs To avec des pods de taille fixe. Tout fichier va d'abord vers S3, sans être décodé. Le worker le lit ensuite par tranches et écrit la Table, au format Iceberg. Une compaction regroupe les petits fichiers d'une Table sans changer ses lignes. Ce document est pour les développeurs du moteur et les administrateurs de la plateforme.

Ce document vient de `pipelines.md`. Ses sections gardent leur numéro d'origine, car le code et les autres documents les citent.

## 2. Concepts

Les autres termes (Pipeline, Étape, Table, Version, Vue) sont dans `pipelines.md` §2.

- **Pointeur** : la clé S3 du fichier de métadonnées courant, dans `datasets.metadata`. Il dit quelle est la version courante (D1312).
- **Petit fichier** : un fichier de la vue d'une Table dont la taille est inférieure à `small_bytes`.
- **Compaction** : une transaction de Table de sorte `compact`. Elle remplace des petits fichiers par des fichiers plus gros qui contiennent les mêmes lignes (D1116).
- **Lot de compaction** : un groupe de petits fichiers dont la taille totale ne dépasse pas `target_bytes`. Il donne un seul fichier de sortie et un seul job de step.
- **Clé de tri** : la liste de colonnes que la Table déclare pour trier ses fichiers compactés (`compact_sort`). Elle est facultative.
- **Collecte** : copie des octets d'une source vers la zone brute, sans les décoder (D1297).
- **Objet brut** : les octets d'une source, sans changement, rangés dans une suite ordonnée de parties sur S3 (D1309). Il ne change plus une fois fini.
- **Zone brute** : préfixe S3 d'une org qui garde ses objets bruts.
- **Partie** : un objet S3 de 64 Mio au plus, qui porte une plage d'un objet brut. Dans un envoi depuis un client (`pipelines.md` §3.12), un morceau du fichier envoyé.
- **Empreinte par parties** : sha256 de la suite des sha256 des parties d'un objet brut (D1305).
- **Tranche d'étape** : groupe d'objets, ou plage d'un objet, qu'un seul job traite. Le §3.18 dit « tranche ». À ne pas confondre avec la tranche d'un curseur (D1090).
- **Source de format** : lecteur de format (D939) qui donne des lots Arrow en flux à DataFusion.
- **Format découpable** : format qu'un worker peut lire à partir du milieu, par exemple Parquet ou un CSV sans compression.
- **Fichier de travail** : fichier Parquet d'une table de travail, écrit sur S3 pour une exécution (D1300).
- **Budget** : octets qu'une exécution peut collecter, décompresser ou écrire dans une étape. Il suit le quota de Tables de l'org et remplace une constante du code (D1301).

## 3. Fonctionnement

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

**Exécution.** Le worker lit les fichiers du lot comme une seule table `src`, puis exécute `SELECT * FROM src ORDER BY <clé de tri>`. Sans clé de tri, il n'y a pas d'`ORDER BY`. Il écrit le résultat en ZSTD sous le préfixe de la compaction. La mémoire bornée et le débordement sur disque du moteur s'appliquent (`pipelines.md` §3.8).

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
| Effacement (`pipelines.md` §3.11) | Inchangé. L'effacement réécrit aussi les fichiers d'une compaction, comme ceux de toute transaction |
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

Les deux zones de `pipelines.md` §3.2 restent (D943). Il n'y a pas de troisième zone.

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

L'envoi par parties depuis un client (`pipelines.md` §3.12) suit le même budget. Le serveur convertit un CSV en flux. Le worker lit un fichier Parquet. Les deux écrivent des fichiers de 1 Gio environ.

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
- Le schéma vient toujours du document du pipeline. Le worker ne déduit jamais un schéma (`pipelines.md` §3.8).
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
- Un traitement qui échange des lignes (grosse jointure, tri global, `GROUP BY` à forte cardinalité) reste sur un worker avec débordement sur disque (`pipelines.md` §3.8). Au-delà du disque, il passe par Ballista (D1058).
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
- Un job `write` par fichier de travail : le worker écrit les fichiers Parquet finaux sous le préfixe de la Table, dans l'ordre des lignes. Il ouvre un nouveau fichier au-delà de 1 Gio. Il retire les personnes effacées (`pipelines.md` §3.11).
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

**Danger :** si le brut est gardé après l'exécution (Q-GV2), un effacement (`pipelines.md` §3.11) doit aussi supprimer les objets bruts de la Table visée. Un objet brut ne se réécrit pas sans la personne. Sinon, la valeur effacée reste lisible dans la zone brute.

#### Erreurs connues à ne pas refaire (D1302)

| Erreur | Effet constaté | Règle PNeX |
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

### D1058 — Ballista pour les gros traitements
Choix de Shan (2026-12-03). Certains traitements de plus d'un To demandent un échange de lignes entre machines : grosse jointure, `GROUP BY` à forte cardinalité, tri global. Ces traitements passent par Ballista, la forme répartie de DataFusion (Apache-2.0). Le SQL, la liste blanche et les règles de D572 restent les mêmes. Le worker seul (D573) garde les autres traitements, même au-delà d'un To : lecture, filtre et agrégat à peu de groupes. PNeX n'utilise pas Spark (D553). La version de Ballista suit celle de DataFusion dans le worker. L'auteur du pipeline choisit le moteur réparti dans le document du pipeline. Le serveur ne bascule jamais seul (choix de Shan, 2026-12-03).

### D1060 — Iceberg devient le catalogue des Tables
Choix de Shan (2026-12-03), codé le 2026-12-15 (lot GV3, D1311). Une Table devient une table Iceberg native. Son catalogue Iceberg vit dans PostgreSQL. Une transaction de Table devient un snapshot Iceberg. Un moteur externe lit alors les Tables sans copie. Le worker, Ballista et Arroyo lisent le même format. Cette décision remplace la partie « catalogue maison » de D569. Le reste de D569 tient : pas d'`update`, effacement, purge. La décision dépend de la mesure d'`iceberg-rust` (Q-O1).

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

### D1297 — Zone brute : tout fichier collecté va tel quel sur S3
Choix de Shan (2026-12-15), codé. La collecte écrit en flux, sans décoder. Revoit le retrait de la zone de transit (D318).

### D1298 — Le serveur ne décode aucun fichier
Choix de Shan (2026-12-15), codé. `unpack`, `extract` et `read` vont au worker. Applique D943.

### D1299 — DataFusion est le seul chemin des données
Choix de Shan (2026-12-15), codé (GV2, GV4). Un lecteur de D939 est une source de format (`pnex-pipeline-read`).

### D1300 — Une table de travail est un ensemble de fichiers Parquet sur S3
Choix de Shan (2026-12-15), codé. Amende D935.

### D1301 — Une constante de taille devient un budget par org
Choix de Shan (2026-12-15), codé pour la collecte, la décompression et l'écriture d'une étape : quatre fois le quota de Tables de l'org.

### D1302 — Pas de copie d'une autre plateforme
Choix de Shan (2026-12-15). Le §3.18 tient la liste des erreurs à ne pas refaire.

### D1303 — Défaire et refaire, reprise par tranche
Choix de Shan (2026-12-15), codé (GV3) : chaque lot retire l'ancien chemin, sans drapeau ni double voie. La reprise se fait par tranche et remplace D346. Le mode de commit suit le mode d'écriture (§3.18).

### D1304 — La collecte reprend par `Range`
Codé (GV1, `raw.rs`). `ETag` et date de la source servent à D349.

### D1305 — L'identité d'un objet brut est son empreinte par parties
Codé (GV1, `raw.rs`). Ce n'est pas un sha256 du flux entier.

### D1306 — Un déploiement de workers peut limiter ses sortes de jobs
Codé (GV5) : `PNEX_PIPELINE_WORKER_KINDS` (§6.7).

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
Proposé. PNeX emploie le crate officiel `iceberg` pour le format. PNeX écrit lui-même l'action de commit qui ajoute et remplace des fichiers. Le pointeur vers les métadonnées vit dans la ligne `datasets` de PostgreSQL. Il change dans la même transaction que `dataset_transactions`. L'essai est dans `docs/journal/iceberg-rust-2026-12-15.md`. Un fork n'est pas nécessaire.

### D1313 — Un effacement expire les versions qui contiennent la personne
Proposé, codé. L'effacement (`pipelines.md` §3.11) remplace les fichiers visés dans la version courante. Si une version, courante ou passée, contenait la personne, la Table perd toutes ses versions passées (Q-GV10).

### D1333 — Un commit par exécution pour les petits fichiers
Accord de Shan (2026-12-17). Une Table garde 2 000 versions au plus. Un pipeline qui lit un petit fichier toutes les 10 s les use en 14 h. L'étape `write` peut donc déclarer `once_per_run`. Les lignes des éléments lus en entier partent dans une seule transaction, à la fin de l'exécution. Si elle échoue, aucun élément n'est marqué et une exécution suivante les relit. La page de la Table affiche la date la plus ancienne encore lisible (`readable_since`).

## 6. Interfaces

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

### 6.7 Grand volume (D1297–D1313)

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
| GV1 | Codé le 2026-12-15 : collecte vers la zone brute, reprise par `Range`, envoi par parties du client sur la même voie | Coupure réseau et arrêt du pod au milieu : l'objet fini a la même empreinte |
| GV2 | Codé le 2026-12-15 : `read` et `unpack` au worker, par tranches pour `csv`, `lines`, lignes JSON et `parquet`. Retrait des fichiers temporaires du serveur et de `fetch.stream` | Test `a_worker_reads_a_file_in_slices_and_unpacks_an_archive`, rejeu des tests des packs |
| GV3 | Codé le 2026-12-15 : écriture par le worker, commit Iceberg (D1311, D1312), compaction, purge, effacement. Codé le 2026-12-16 : reprise d'un job dont le worker tombe, et reprise par tranche après un arrêt du serveur | Exigences 17 à 19, arrêt du worker au milieu, relecture par un moteur externe |
| GV4 | Codé le 2026-12-16 : `json` et `xml` en flux, sans plafond de document, puis `extract` au worker (pages de 64 Mo au plus) | Exigences 3 et 11 |
| GV5 | Budgets par org codés le 2026-12-16. Sortes de jobs par déploiement de workers codées le même jour, puis l'envoi par parties | Exigences 9, 16 et 22 |
| GV0 | Phase A passée à 7,5 Go et 75 Go le 2026-12-16 (`docs/journal/grand-volume-2026-12-15.md`). Reste : 750 Go, essais 2, 5 et 6 (worker tué : fait), phase B | Voir « Banc GV0 » ci-dessous |
| GV6 | Ballista dans `vendor/`, aligné sur le DataFusion du worker | Points « Calcul réparti (D1058) » ci-dessous |

**Banc GV0.** Le protocole, les essais et les mesures sont dans `docs/journal/grand-volume-2026-12-15.md`. Le banc réussit si le pic de mémoire et le pic de disque ne montent pas avec la taille du fichier. Deux limites sont connues :

- Un regroupement avec un groupe par ligne déborde sur disque selon la taille du fichier (0,76 fois le CSV). Avec 20 Go de débordement, il s'arrête vers 25 Go de CSV. GV6 ou un disque plus grand lève cette limite.
- La collecte envoie une partie à la fois. Une confirmation lente du stockage S3 l'arrête. Plusieurs envois en parallèle lèvent cette limite, au prix de 64 Mio de mémoire par partie.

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
- Q-GV11 : confirmer D1312 (crate officiel et commit de PNeX), à la place du fork de Q-BD2.

Hors du chantier : le flux continu (D1059), la capture de changements d'une base (`catalog.md` D1200), le catalogue REST pour les moteurs externes (D1127), l'écriture d'objets d'ontologie en grand nombre (`ROWS_MAX`, D347).

**Calcul réparti (D1058) :**

- Sécurité : le serveur doit refuser le SQL sur le plan logique avant de l'envoyer au scheduler Ballista. Les executors restent sans secret ni réseau externe, avec un accès S3 seulement (D573).
- Mémoire : chaque executor doit reprendre les réglages de `pipelines.md` §3.8.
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
- Q-BD2 : la mesure est faite (`docs/journal/iceberg-rust-2026-12-15.md`), et le code emploie le crate officiel (D1312). Q-GV11 demande la confirmation de Shan.
- D1126 : spécifier le writer de télémétrie froide dans le serveur.
- D1126 exclut un composant déployé à côté. D1059 suit la même règle depuis le 2026-12-08 : Arroyo tourne en `arroyo run`, lancé par le worker. La règle ne touche ni D1058 (Ballista) ni Iggy (`runtime.md` D1128) : ils restent des composants à part (choix de Shan, 2026-12-08).
- Manques face aux grandes plateformes, par priorité proposée : `docs/journal/big-data-2026-12-07.md` §6.
