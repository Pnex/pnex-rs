# Observation des pipelines et lignage (D1076–D1090, D1114)

## 1. Résumé

L'observation dit si un pipeline tourne, quand il finit et si une Table est complète. Elle vaut pour toutes les sources, et pour les pipelines de pack et d'org. Elle règle aussi le parallélisme des exécutions. Le lignage montre, à partir d'un objet de données, ce qui l'alimente et ce qu'il alimente. Ce document est pour les développeurs du moteur et de l'UI.

Ce document vient de `pipelines.md`. Ses sections gardent leur numéro d'origine, car le code et les autres documents les citent.

## 2. Concepts

Les autres termes (Pipeline, Étape, Élément, Table) sont dans `pipelines.md` §2.

- **Journal des exécutions** : une ligne par exécution d'un pipeline, des deux sortes, dans `pipeline_runs` (D1077).
- **Position** : ce qu'un pipeline a déjà lu de sa source. Sa forme suit la sorte de la source : éléments suivis, curseur d'un connecteur, boîte d'un webhook (D1078).
- **Partition** : les valeurs des axes d'une énumération suivie qui ne sont pas des périodes (`instrument`, `region`). Un axe `asked` n'en fait pas partie : il donnerait une partition par ligne demandée. Une énumération sans de tels axes a une seule partition (D1078).
- **Axe de progression** : l'axe de périodes qui mesure l'avancement d'une partition, par défaut celui au pas le plus large (D1087).
- **Complet jusqu'à** : la dernière période de l'axe de progression avant laquelle chaque élément d'une partition est `done` ou `empty` réglé (`complete_through`, D1078).
- **Débit mesuré** : éléments, lignes et octets par heure, comptés dans le journal des exécutions sur 1 h et sur 24 h (D1079).
- **Couverture** : l'état de chaque élément, rangé par période de l'axe de progression et par partition (D1081).
- **Parallélisme** : le nombre de runs d'un pipeline et d'éléments d'un run qui tournent en même temps (D1086).
- **Lignage** : les voisins d'un objet de données, à un niveau : ce qui l'alimente (amont) et ce qu'il alimente (aval). Un objet de données est une source, un pipeline, une Table, un type d'objet ou un flow (D1089).

## 3. Fonctionnement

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
- la règle d'attente de `pipelines.md` §3.9 : `waiting_upstream`, avec le pipeline amont qui bloque.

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

## 4. Exigences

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

## 5. Décisions

### D1076 — Une observation pour les deux sortes de pipelines
Un pipeline de pack reçoit une référence de lecture : `packs/{pack}/{key}`. Ses routes d'observation reprennent celles d'un pipeline d'org, sous `/api/v1/pipelines/packs/{pack}/{key}/…`. La liste `/pipelines` montre aussi les pipelines des packs installés, avec leur origine. Un pipeline de pack reste en lecture seule pour l'org (D947).

Droits, choix de Shan (2026-12-04) :
- `…/progress`, `…/partitions` et `…/coverage` demandent `datasets:read` et l'accès aux marquages des Tables écrites. Elles disent la même chose que les données.
- `…/runs`, `…/errors` et la pause d'hôte demandent `pipelines:read`. Sans ce droit, `…/progress` omet `pause`, `reason` et `last_run` (garde de champ `org.can`).
- Une clé en lecture `as_of` seule reçoit `as-of-unsupported` sur ces routes (D1078).

### D1077 — Un journal des exécutions commun
`pipeline_runs` garde une ligne par exécution, pour les deux sortes (choix de Shan, 2026-12-04). Le job reste le véhicule d'un run d'org, mais l'observation lit seulement ce journal. `GET /pipelines/{ref}/runs` rend donc le journal pour les deux sortes, et remplace l'ancienne liste des jobs d'org (choix de Shan, 2026-12-04, rupture d'API). La ligne d'un run d'org garde l'id de son job (`job_id`), pour retrouver le détail de ses étapes. Un job en file n'a pas encore de ligne : l'état `due` de la position le dit. Un run de pack garde le détail de ses étapes comme un run d'org (choix de Shan, 2026-12-05). Une ligne (`PipelineRunLine`) garde aussi les refus par hôte (`pushbacks`) et la durée de chaque étape (`steps`). Le run écrit sa ligne au début, avec l'état `running`. Il met à jour l'élément en cours, ses compteurs et un battement au plus toutes les 5 s. À la fin, il écrit sa raison de fin. Les raisons sont `done`, `empty`, `throttled`, `failed`, `stopped` (`pipelines.md` §3.13) et `lost`. La ligne garde aussi :
- la version : version d'org, ou version du pack installé.
- `started_at`, `finished_at`, éléments pris, `done`, `empty`, `failed`, lignes, octets.
- les refus par hôte : `429`, `503` et coupures.
- la durée de chaque étape.
- `code` et `args` d'un échec.

La ligne `item = ''` de `pipeline_items` disparaît : le balayage lit la dernière fin dans le journal. Les compteurs par hôte et par heure se calculent depuis le journal, sans autre table. Le serveur efface les lignes plus vieilles que `PNEX_PIPELINE_RUNS_RETENTION_DAYS`, 90 jours par défaut (choix de Shan, 2026-12-04).

### D1078 — Une position par source, enregistrée à la fin du run
Choix de Shan (2026-12-04) : l'observation est générique. La position suit la sorte de la source, jamais un domaine (§3.15). Sortes : `items` (énumération suivie), `cursor` (étape `connector` à curseur), `inbox` (étape `connector` sur un webhook). Un pipeline sans ces sources n'a pas de position. Une sorte nouvelle s'ajoute sans changer les autres.

**`items`.** Un run énumère déjà toutes les clés pour choisir ses éléments (`pipelines.md` §3.4). À la fin, il enregistre donc les comptes par partition et par état dans `pipeline_progress`. Il enregistre aussi le total et, avec un axe de progression (D1087), la dernière période `done` et `complete_through` de chaque partition. `pipeline_items` reçoit deux colonnes, `partition` et `period`, écrites avec l'état de l'élément. Une partition se lit en deux formes : un objet des valeurs de ses axes et une chaîne d'affichage. L'élément en cours a la même forme, plus sa période.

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

### D1090 — Une lecture à curseur avance par tranches
Choix de Shan (2026-12-04). Avant, une lecture `connector` qui dépassait son plafond d'octets échouait. Un gros import initial n'avançait donc jamais. Maintenant, une lecture à curseur lit dans l'ordre du curseur jusqu'au plafond. Elle coupe seulement entre deux valeurs différentes du curseur, pour ne jamais perdre une ligne. Le run commite cette tranche et avance le curseur. Il finit avec `capped: true`. Le pipeline passe en `catching_up`, et D1084 enchaîne les tranches. Une lecture sans curseur qui dépasse le plafond échoue toujours.

Mise en œuvre (lot 2, 2026-12-04) :
- **PostgreSQL** : le moteur mesure la tranche avant le `COPY`, à 80 % du plafond (4 Go), dans le même instantané. Un `COPY` arrêté en route rend la connexion inutilisable. Si la tranche dépasse quand même le plafond, le run échoue (`too_large`).
- **MySQL** : la coupe se fait ligne à ligne, dans l'ordre du curseur.
- **REST** : la coupe se fait ligne à ligne, page après page. La limite de pages coupe comme le plafond. L'ordre d'une API n'est pas connu, donc le moteur le vérifie, choix de Shan (2026-12-05). Si une valeur du curseur est plus petite que la précédente, le run échoue (`connector-cursor-unordered`) et le curseur reste. Une ligne sans valeur du curseur reste avec les lignes voisines.
- **Pas de tranches avec `replace: true`** : chaque tranche remplacerait la précédente.
- **Une seule valeur du curseur plus grande que le plafond** : le run échoue (`too_large`).
- `pipeline_cursors.capped` garde l'arrêt au plafond. Un curseur arrêté au plafond met le pipeline en `catching_up`.

### D1114 — Graphe d'étapes de haut en bas
Choix de Shan (2026-12-06). Le graphe d'étapes d'un pipeline se lit de haut en bas, et le graphe d'un flow de gauche à droite. Le sens montre au premier regard le traitement par lots (pipeline) et le traitement en direct (flow), selon D998. Le graphe suit aussi l'ordre du document YAML, affiché à côté de lui. Le lignage garde le sens de gauche à droite : l'amont à gauche, l'aval à droite, une colonne par pipeline ouvert (D1089).

## 6. Interfaces

Les écrans sont dans `pipelines.md` §6.3.

### 6.2 Routes d'observation et de graphe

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

## 7. Reste à faire

**Observation, parallélisme et graphes (§3.15, §3.16, D1076–D1089) :**

Droit des routes `/lineage` : `lineage:read`, tenu par le plus bas rôle géré (Viewer), choix de Shan (2026-12-05). Chaque voisin demande en plus le droit de lecture de sa sorte (`pipelines:read`, `datasets:read` et marquages, `ontology:read`, `flows:read`). Une source connecteur demande `connectors:read`, une source hôte `pipelines:read`. Sans ce droit, il est compté comme caché. L'objet central demande son propre droit, sinon 404 : son existence ne fuit pas.
