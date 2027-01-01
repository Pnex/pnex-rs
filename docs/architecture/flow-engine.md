# Moteur de flows

## 1. Résumé

Un flow est un graphe de nœuds qu'une personne dessine dans l'éditeur `/flows`. Il porte les petites données et l'organisation de l'ontologie : il fait et défait les liens déduits, sur les données du moment (D998). L'ingestion en volume reste aux pipelines. Le moteur exécute les flows déployés dans `pnex-flow-runtime`, un binaire maison qui lie `pnex-flow-core` (D18). Le backend ne lie jamais ce moteur : il projette les flows en artefact, supervise le process et acquitte chaque déploiement.

## 2. Concepts

- **Flow** : graphe typé de nœuds (`pnex_core::flow`), stocké en base. Statut `draft`, `deployed` ou `stopped`.
- **Version** : état enregistré d'un flow (`flow_versions`, ajout seul). Enregistrer crée une version. Déployer publie une version.
- **Kind** : type d'un nœud du graphe (`inject`, `device_read`, `calc`, `function`…). La liste et la doc de chaque kind vivent dans `crates/pnex-core/src/flow/node_docs.rs`.
- **Projection** : traduction des flows déployés d'une org en tableau Node-RED (`flows.json`). Un flow donne un tab `pnexflow{id}`.
- **Runtime** : process `pnex-flow-runtime`, enfant du serveur. Il lit l'artefact et lance un process par flow. Il n'exécute aucun flow lui-même.
- **Process de flow** (§3.3) : le même binaire, relancé avec `--flow`. Il exécute un seul flow.
- **Engine** : instance `pnex-flow-core` qui exécute un seul tab, dans le process de son flow.
- **Superviseur** : tâche du backend qui lance le runtime, lui envoie `SIGUSR1` et lit ses événements.
- **Worker** : un superviseur et son runtime. Il exécute les flows des orgs placées chez lui.
- **Contrôleur** : rôle élu qui place chaque org sur un worker. Il n'exécute aucun flow.
- **Fonction** : code utilisateur versionné (JS, Starlark ou Luau) de la page `/functions`, appelé par un nœud `function`.
- **Enfant Starlark** (§3.10) : processus enfant du runtime ou du worker de pipelines. Il évalue le code Starlark ou Luau d'un utilisateur sous une limite mémoire.
- **Consommation** (§3.9) : temps CPU de tous les nœuds d'un flow, appels de ses fonctions et pic mémoire de ses fonctions, sur une fenêtre de 7 jours.
- **Point de consommation** (§3.9) : valeurs d'un flow pour 60 s, écrites dans le stream O2 `flow_usage` de l'org.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  ED[Éditeur /flows] -->|API| BE[Backend]
  BE --> DB[(flows + flow_versions)]
  CT[Contrôleur] -->|place l'org| WK[Worker]
  BE --> WK
  WK --> SUP[Superviseur]
  SUP -->|flows.json + SIGUSR1| RT[Runtime]
  RT --> EN[Process par flow]
  EN -->|écritures fencées| BE
  RT -->|événements stdout| SUP
```

## 3. Fonctionnement

### 3.1 Déploiement

```mermaid
sequenceDiagram
  participant UI as Éditeur
  participant BE as Backend
  participant RT as Runtime
  UI->>BE: POST /flows/{id}/deploy
  BE->>BE: projette l'org dans flows.json.candidate
  BE->>RT: pnex-flow-runtime --check
  alt un tab invalide
    RT-->>BE: rapport check_flow en échec
    BE-->>UI: 400 engine_load
  else candidat vert
    BE->>BE: renomme en flows.json
    BE->>RT: SIGUSR1
    RT-->>BE: flow_started ou flow_error
    BE->>BE: marque deployed_version_id
    BE-->>UI: 200
  end
```

La projection lit la base en lecture seule. Elle prend tous les flows `deployed` de l'org, plus la version candidate, moins les flows arrêtés. Le pré-flight construit chaque engine sans le démarrer. La base change seulement après l'acquittement du flow. Un échec d'acquittement laisse donc l'état antérieur intact.

La projection estampille `pnex_flow_id`, `pnex_version`, `pnex_org_id` et `pnex_o2_org` dans l'artefact (`FlowArtifactMeta`). L'identifiant O2 réel vient de `provisioned_credentials`. Si l'org n'a pas encore d'O2, les nœuds device et metric sautent leur lecture ou écriture avec un warn. Le provisioning O2 relance la projection, et seuls les flows avec un tel nœud redémarrent.

Un nœud appelé pendant un déploiement peut voir la base en retard. Le serveur relit alors la base tant qu'un déploiement de l'org est en cours, 5 s au plus (`flow_nodes::deployed`). Hors déploiement, un nœud périmé est refusé sans attente.

### 3.2 Contrôles runtime

```mermaid
stateDiagram-v2
  [*] --> draft
  draft --> deployed: deploy (ack flow_started)
  deployed --> deployed: deploy d'une autre version / rollback
  deployed --> stopped: stop (ack flow_stopped)
  stopped --> deployed: start ou deploy
  deployed --> draft: pin passé en sortie
  deployed --> [*]: delete
```

- **Stop** retire le tab de l'artefact. La base garde `deployed_version_id`, donc la reprise ne reconstruit rien.
- **Start** redéploie `deployed_version_id`. **Restart** chaîne stop et start, car un tab identique ne change pas d'engine.
- **Deploy sur un flow arrêté** démarre la nouvelle version.
- **Dé-déploiement automatique** : un `set_mode` in↔out sur un pin arrête les flows déployés qui lisent ce pin. Le flow repasse en `draft` et `deployed_version_id` devient NULL. La réponse porte `flow_impacts`, que la page Pins affiche.
- L'acquittement d'un stop porte toujours la meta du flow arrêté, jamais une meta vide.

### 3.3 Un process par flow (D1338)

```mermaid
---
config:
  layout: elk
---
flowchart TD
  SIG[SIGUSR1] --> READ[Relit flows.json]
  READ -->|illisible| RF[reload_failed, process gardés]
  READ --> DIFF[Diff par tab, SHA-256]
  DIFF -->|tab inchangé| KEEP[Process gardé]
  DIFF -->|tab modifié| CHECK[Contrôle du nouveau tab]
  CHECK -->|ok| SWAP[Ancien process arrêté, nouveau lancé]
  CHECK -->|échec| ERR[flow_error, ancien process gardé]
  DIFF -->|tab retiré| STOP[Process arrêté, flow_stopped]
```

Le runtime lance un process par flow (`crates/pnex-flow-runtime/src/flows.rs`). Un flow qui tombe, qui dépasse sa mémoire ou qui boucle s'arrête donc seul (SEC-114). Le contexte « global », le `link call` et le registre `http-response` sont intra-flow. `parse_tabs` regroupe les entrées par `z` et jette les entrées sans `z`.

```mermaid
stateDiagram-v2
  [*] --> Lance
  Lance --> Actif: flow_started
  Lance --> Refuse: le tab ne peut pas tourner
  Actif --> Attente: le process tombe (flow_error)
  Attente --> Lance: après 1 s, puis 2, 4… 60 s au plus
  Actif --> [*]: stop
```

- **Refus** : un tab refusé n'est pas retenté. Il faut redéployer ce flow ou redémarrer le runtime.
- **Délai de relance** : il revient à 1 s quand le process a vécu 60 s.
- **Mémoire d'un flow** : `RLIMIT_DATA`, la moitié de la mémoire du conteneur par défaut, 4 Gio sans conteneur. `PNEX_FLOW_RUNTIME_MAX_MEMORY_MB` la fixe. `RLIMIT_AS` est interdit : la glibc réserve 64 Mio d'adresses par thread.
- **Mémoire du conteneur** : au-dessus de 85 %, le runtime arrête le flow qui en prend le plus. Sinon, le noyau peut arrêter le conteneur entier.
- **Fin du runtime** : chaque process de flow reçoit `PR_SET_PDEATHSIG=SIGKILL`. Aucun flow ne survit à son runtime, ce que le fencing de D106 exige.
- **Threads** : 2 threads tokio par process, plus un par nœud JS (`TOKIO_WORKER_THREADS` change la première valeur).

Le runtime transmet les événements des flows en JSON-lines sur stdout (`flow_started`, `flow_error`, `flow_stopped`, `debug`, `flow_usage`) et ajoute les siens (`started`, `redeployed`, `stopped`). Les logs JSON vont sur stderr. `runtime.json` donne la santé du runtime (`pid`, `running`, `flow_rev`, `redeploys`), jamais une version. Si le runtime lui-même échoue, le superviseur le relance avec un délai qui double jusqu'à une borne.

### 3.4 Cluster d'exécution (D106)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  L[(flow_leases)] -->|bail flow-placement| C[Contrôleur]
  C -->|lit| W[(flow_workers)]
  C -->|écrit| P[(flow_placements)]
  P -->|epoch, revision| W1[Worker A]
  P --> W2[Worker B]
  W1 -->|heartbeat| W
  W2 -->|heartbeat| W
  API[Pod API] -->|HTTP interne| W2
```

L'unité de placement est l'org. Un deploy projette seulement l'org concernée. Un nœud unique forme un cluster d'un seul worker, avec le même code.

- `flow_workers` : un `boot` neuf à chaque démarrage. Une ancienne incarnation du même id est supplantée et s'arrête.
- `flow_placements` : `epoch` augmente à chaque déplacement (jeton de fencing). `revision` augmente à chaque changement des flows de l'org.
- **Worker** (`services/flow_cluster/worker.rs`) : le heartbeat tourne dans sa propre tâche. Le worker reprojette seulement les orgs dont la révision a changé. Un resync complet passe toutes les 5 min. Au boot, tout part de la base.
- **Contrôleur** (`controller.rs`, planificateur pur `placement.rs`) : il bascule les workers morts ou en drain. Il rééquilibre au plus `max_moves` orgs par tour. Il libère une org sans flow déployé après `release_grace_ms` et un recomptage à zéro.
- **Transport** : in-process si le worker vit dans le même process, sinon `/internal/flow-cluster/*`. Le jeton est `x-pnex-cluster-token`, le worker cible `x-pnex-cluster-worker`.
- **Sweeps** : une tâche périodique prend le bail `task:<nom>` (`services/singleton.rs`). Un seul pod l'exécute.

```mermaid
sequenceDiagram
  participant RT as Runtime (worker A)
  participant BE as Backend
  participant C as Contrôleur
  Note over RT: heartbeat en échec pendant self_fence_ms
  RT->>RT: runtime tué (auto-fencing)
  Note over C: worker_ttl_ms dépassé
  C->>C: org placée sur B, epoch +1
  RT->>BE: écriture avec x-pnex-flow-worker
  BE-->>RT: 409 fenced
```

Le runtime reçoit `PNEX_FLOW_WORKER_FENCE=<id>:<boot>`. Il pose cet en-tête sur device-write, event, video-segment, video-annotations et notify. Le backend refuse l'écriture si le worker ne possède plus l'org (cache 1 s). Un appel sans en-tête passe, car le jeton de service authentifie. Les canaux notify externes (ntfy, SMTP) partent en direct : seul l'auto-fencing les couvre.

Le runtime reçoit `PR_SET_PDEATHSIG=SIGKILL`. Si le serveur meurt, son runtime meurt avec lui. Au shutdown, le worker passe `draining=true`, le contrôleur déplace ses orgs, puis le runtime s'arrête. Un rolling update n'exécute donc jamais un flow deux fois.

### 3.5 Bus de commandes device (D107)

```mermaid
sequenceDiagram
  participant RT as Runtime (pod B)
  participant PB as Pod B
  participant V as Valkey
  participant I as Iggy
  participant PA as Pod A (session du device)
  PA->>V: SET pnex:devroute:v1:{device} = A, EX 90
  RT->>PB: device-write
  PB->>V: GET route, puis présence du pod A
  PB->>I: message sur pnex:devcmd:v1:{A}
  I-->>PA: commande
  PA->>PA: envoi au device
```

Chaque pod a une seule souscription, quel que soit le nombre de devices. La session rafraîchit la route toutes les 30 s et seul son propriétaire la supprime. Le pod écrit sa présence dans `pnex:devpod:v1:{pod}` (TTL 30 s, écrite toutes les 10 s). Une présence absente supprime la route périmée : le device est hors ligne. Le pod jette une commande de plus de 10 s : un ordre n'est jamais rejoué (D1340).

### 3.6 Éditeur de flows

L'éditeur (`crates/pnex-frontend/src/components/flow_editor/`) parle seulement à l'API du backend, jamais au runtime.

- **Canevas** : SVG pur Dioxus, sans `view_box`. Le zoom va de 0.4 à 2.0 vers le curseur. Le drag se cale sur une grille de 20 px.
- **Validation** : `pnex_core::validate_graph` tourne dans le navigateur avant chaque save. Le serveur renvoie les mêmes violations en 400 `{"violations": [...]}`. Aucun type-check global et aucune détection de cycle.
- **Versions** : le save envoie `expected_version_number`. Un 409 ouvre le choix « Recharger » ou « Écraser ». Charger une ancienne version la rend éditable. « Déployer cette version » fait un rollback sans nouvelle version.
- **Deploy** : le bouton exige `can_write` et un graphe enregistré. Le chip runtime interroge `GET /flows/{id}/runtime` toutes les 5 s. Il distingue `stopped` (ardoise) et `error` (rouge).
- **Staleness** : un pin en sortie, un pin disparu, un device supprimé, inactif ou hors ligne colorent le nœud et le fil en rouge.
- **Palette (D109)** : chaque kind a une seule catégorie (`kind_category`, `match` exhaustif). Les sections suivent `PALETTE_CATEGORIES`. La recherche reste transverse.
- **Types sur le canevas** : le fil reste neutre (D1111). Le type émis s'affiche au survol du fil et du port de sortie. Un nœud de passage prend le type de son entrée.
- **Rejets visibles** : `calc` et `Device (écriture)` publient un statut. Un rejet affiche un badge ambre « Nothing written · N ok / M rejected » avec la raison.

### 3.7 Nœuds PNeX

Les nœuds custom vivent dans `crates/pnex-node-*`. Ils s'enregistrent par `inventory` (`#[flow_node]`). Le runtime enregistre seulement les builtins que la projection émet et les types `pnex-*` (`runtime_type_allowed`). Un graphe enregistré avec `pnex_sql` échoue au parse avec un message explicite.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  I[inject / ontology_trigger / dataset_trigger] --> D[device_read]
  D -->|clé device_pin| C[calc]
  C --> M[metric]
  M -->|remote-write etl_*| O2[(OpenObserve)]
  CS[control-source] --> W[device_write]
  C --> W
```

- **device_read** (`pnex-node-device`) : lit la dernière valeur des pins dans le cache live Valkey. Si le cache est absent, en panne ou sans valeur pour un pin, le nœud lit ce pin par PromQL `last_over_time`, sur la même série que l'ingestion. La clé du payload est `device_payload_key`. Une lecture sans donnée omet la clé, jamais un zéro inventé.
- **calc** : évaluateur maison de `pnex-core` (`calc.rs`). La même fonction valide l'expression dans l'éditeur et l'exécute au runtime. Les clés non numériques du payload sont ignorées.
- **metric** : écrit la série `etl_<nom>` avec `device_id="flow_{id}"`, `pred_dev="virtual_device"`, `source_type="etl"`. La série apparaît comme un capteur.
- **device_write** : une seule source d'écriture par pin (D128). La config `values` `{pin: valeur}` déclare une valeur fixe par sortie. La validation refuse une valeur fausse (`device_bad_fixed_value`).
- **control-source** (D127, D133) : souscrit à `pnex:ctl:v1:{org}` et sort un port par contrôle. `emit_on_start` relit les dernières valeurs après l'abonnement. Le deploy refuse un contrôle absent (`control-unknown`). Un contrôle écouté ne peut pas être supprimé (`control-in-use`).
- **display** (`pnex-node-display`) : sonde de passage qui publie la valeur brute au canal debug. L'éditeur l'affiche en badge sous le nœud.

**Exécuter maintenant** : `POST /flows/{id}/nodes/{node}/run` publie un `RunNowEvent` sur `pnex:run-now:v1:{org}`. La projection donne à chaque `inject` un compagnon `pnex-inject-now` qui émet son message.

**Panneau Debug** : seulement en mode dev (`settings.flow.debug_tools`). En mode run, `GET /flows/{id}/debug` répond 403 `flow-debug-disabled` et l'éditeur cache les boutons. Le runtime attribue chaque événement à son flow (`src/attrib.rs`). Le superviseur garde un anneau par flow : 200 entrées, 64 flows, TTL 5 min. Une entrée sans attribution est jetée.

### 3.8 Fonctions (D497)

```mermaid
sequenceDiagram
  participant UI as Page /functions
  participant BE as Backend
  participant RT as pnex-flow-runtime --test-function
  UI->>BE: POST /functions/{id}/test
  BE->>RT: spawn, env vidé, kill à 10 s
  RT-->>BE: une ligne FunctionTestResponse
  BE-->>UI: résultat + logs
```

Le code définit `handle(inputs, msg)`. L'interface est une donnée de la version (`FunctionSignature`, colonnes `function_versions.inputs/outputs`), jamais du texte dans le code. Les packs la déclarent en `inputs:` et `outputs:`.

- **Mode message** : aucune sortie déclarée. Une entrée, une sortie. `None` jette le message, un dict avec `payload` fusionne, une autre valeur devient `payload`.
- **Mode ports** : au moins une sortie. Un port par sortie, dans l'ordre. Un dict est routé par clé, une liste par position.
- **JS** : la projection génère un wrapper (`build_js_wrapper`) et l'inline dans le builtin `function` (QuickJS). Le budget du fork borne chaque appel (SEC-67, voir `vendor/README.md`). Le pré-flight ne voit pas les erreurs de syntaxe JS : le test en live les montre.
- **Starlark** : nœud `pnex-starlark`, sans I/O. Le module est évalué au build du nœud, donc le pré-flight attrape les erreurs (400 `engine_load`). L'évaluateur borne les ticks, le tas, la pile et la durée. Le code tourne dans un processus enfant (§3.10).
- **Luau** (D1630) : même nœud `pnex-starlark`, avec `language: luau`. Même processus enfant, même contrat et mêmes erreurs au build du nœud. Chaque appel a une VM neuve. Un nombre Luau est un double : un entier au-delà de 2^53 perd ses derniers chiffres. Un long identifiant doit donc passer en texte.
  - Limites : 64 Mio de mémoire, et la durée de l'appel. Un signal du système arrête l'enfant 5 s après cette durée, si la VM ne répond plus.
  - Le code arrive en texte seulement : un bytecode fabriqué peut prendre le contrôle de la VM. `require`, `loadstring` et `collectgarbage` sont retirés. Il n'y a ni fichier, ni réseau, ni compilation JIT.
  - `print` écrit dans les logs du test (200 lignes au plus), jamais sur stdout : l'enfant y rend ses réponses.
  - `null` devient `nil`. Une table vide créée dans le code sort comme un objet vide. Une liste vide reçue reste une liste.
- **Artefact autonome** : la projection inline le code de la version épinglée. Modifier une fonction ne change pas un flow déployé avant son redeploy. Une référence non résolue au deploy donne 400 `function_unresolved`.
- **Parité** : le test en live lance le même binaire que le superviseur. Starlark et Luau utilisent le même exécuteur. JS évalue le même texte de wrapper dans un miroir rquickjs.

### 3.9 Consommation d'un flow (D1100)

Une personne qui conçoit un flow veut savoir ce que ce flow consomme. PNeX mesure, pour chaque flow, le temps CPU de tous ses nœuds, les appels de ses fonctions et le pic mémoire de ses fonctions, sur 7 jours.

- **Temps CPU** : temps de calcul lu sur l'horloge CPU du thread (`CLOCK_THREAD_CPUTIME_ID`). L'attente I/O n'en fait pas partie.
- **Tâche d'un nœud** : le fork entoure la tâche de chaque nœud (`usage::measured`). Chaque poll ajoute son temps CPU au flow. La mesure reste juste quand des tâches de plusieurs flows alternent sur un même thread.
- **Calcul hors de la tâche** : un nœud JS calcule sur son propre thread système, et un nœud Starlark ou Luau dans un processus enfant (§3.10). Chacun mesure son appel et l'envoie avec `report_call`. Un appel en erreur est aussi compté.
- **Pic mémoire** : seul le tas d'une fonction est isolé, donc mesurable. Le tas Starlark (`allocated_bytes`) est neuf à chaque appel, sa valeur est donc le pic de l'appel. Pour Luau, la valeur est la mémoire de la VM à la fin de l'appel. Le nœud JS lit la taille de son runtime QuickJS au plus une fois par 60 s, car la lecture parcourt le tas. La mémoire des autres nœuds n'est pas mesurée.
- **Accumulateur** : compteur du fork par flow (`pnex_flow_core::runtime::usage`), vidé toutes les 60 s par le runtime.

```mermaid
sequenceDiagram
  participant N as Nœud
  participant A as Accumulateur
  participant RT as Runtime
  participant S as Superviseur
  participant O2 as OpenObserve de l'org
  N->>A: CPU de chaque poll, report_call, report_mem
  loop toutes les 60 s
    RT->>A: drain()
    RT->>S: un flow_usage par flow sur stdout
    S->>S: contrôle l'org, borne les valeurs
  end
  loop toutes les 60 s
    S->>O2: un lot par org (stream flow_usage)
  end
```

- **Attribution** : la tâche d'un nœud connaît l'`ElementId` de son tab. Le runtime traduit cet id en `flow_id` avec la table de la ferme d'engines. Un id inconnu est jeté.
- **Contrôle** : le superviseur garde la table flow → org de l'artefact qu'il a écrit. Il refuse un point pour un flow hors de cette table.
- **Stockage** : un événement JSON par flow et par fenêtre, dans le stream de logs O2 `flow_usage` de l'org. C'est le même mécanisme que la consommation LLM (`ai-assistant.md` §3.2). Un flow qui change de worker reste juste, car chaque worker écrit ses propres points.
- **Lecture** : le backend somme le CPU et les appels sur 7 jours, et prend le maximum de la mémoire, en SQL. La liste des flows lit tous les flows de l'org en une seule requête, groupée par `flow_id`.
- **Rétention** : le stream suit la rétention effective de l'org (30 jours par défaut, D72). L'indicateur affiche 7 jours.
- **Org sans O2** : il n'y a pas de consommation. Les routes répondent `null`.
- **Limite** : un nœud d'un sous-flow compte sous l'id de l'instance du sous-flow, et le runtime jette ce point. Aujourd'hui, la projection ne produit aucun sous-flow.

### 3.10 Processus Starlark isolé (D1101)

Le tas Starlark est contrôlé entre deux étapes seulement. Une seule fonction intégrée (`join`, `replace`, `%`, `str`, `json.encode`) peut donc demander une très grande taille d'un coup. Le projet `starlark` ne garantit pas son bac à sable face à du code malveillant. Pour cette raison, le code Starlark d'un utilisateur tourne dans un processus enfant, sous une limite mémoire. Le code Luau suit la même règle, car sa VM est écrite en C++.

```mermaid
sequenceDiagram
  participant N as Nœud ou pas call
  participant P as Pool
  participant E as Enfant Starlark
  N->>P: requête (une ligne JSON)
  P->>E: enfant libre, ou nouvel enfant
  E->>E: évalue sous RLIMIT_DATA
  alt appel normal
    E-->>P: réponse (une ligne JSON)
    P-->>N: résultat, l'enfant retourne au pool
  else limite dépassée
    E->>E: allocation refusée, arrêt
    P-->>N: erreur « memory limit », l'enfant est jeté
  end
```

- **Enfant** : le même binaire, relancé avec la variable interne `PNEX_STARLARK_CHILD`. Il pose sa limite, puis sert les requêtes sur stdin. S'il ne peut pas poser sa limite, il s'arrête.
- **Limite mémoire** : un quart de la limite du conteneur (`memory.max` du cgroup), 512 Mio sans limite. La limite porte sur le tas et les zones anonymes (`RLIMIT_DATA`), pas sur le binaire.
- **Priorité OOM** : chaque enfant a `oom_score_adj = 1000`. Si le conteneur manque quand même de mémoire, le noyau tue d'abord un enfant.
- **Pool** : un enfant par CPU, 8 au plus. Les enfants servent plusieurs appels. Un enfant mort est remplacé au prochain appel.
- **Points d'entrée** : l'exécution du nœud, l'évaluation du module au build du nœud, le Test de `/functions` (`--test-function`) et le pas `call` des pipelines. La validation de l'éditeur (`check`) lance aussi un enfant pour Luau. Pour Starlark, elle reste dans le processus de la commande `--check-function`.
- **Erreur** : le message rejeté porte `starlark: the call was stopped, it went over the memory limit of <N> MiB`. Le runtime l'écrit dans ses logs (niveau WARN).
- **CPU** : pas de limite propre. Les ticks et la durée d'un appel arrêtent une boucle. Un worker chargé tourne plus lentement, sans arrêt.

Pourquoi un processus enfant, et pas seulement la limite du pod :

- Sur un nœud Kubernetes, `vm.overcommit_memory` vaut 1 : le système accepte une demande de plusieurs To, puis la mémoire monte vraiment pendant l'écriture.
- Le conteneur atteint alors sa limite. Le noyau tue tout le conteneur (`memory.oom.group`), backend compris.
- Au redémarrage, le flow refait le même appel. Le pod redémarre en boucle, avec toutes les orgs du worker.
- Augmenter la limite du pod ne règle rien : le code peut demander 10 fois plus.

Exploitation :

- Aucune variable d'environnement à poser. `PNEX_STARLARK_CHILD` est interne au binaire.
- Le seul réglage est la limite mémoire du pod (`resources.limits.memory`). La limite d'un enfant en découle.
- L'image doit permettre au processus de lancer des processus enfants (seccomp, limite de PID).
- Un binaire qui appelle `pnex_core::starlark_isolated` doit appeler `serve_if_child()` au début de `main`. Sinon, chaque appel échoue avec `this binary does not call serve_if_child`.

### 3.11 Lisibilité de l'éditeur (D1111–D1113)

L'éditeur suit l'identité commune des graphes (`design-system.md` D1111, `components/graph_style.rs`). Un fil est un lien à angle droit, neutre. Son type s'affiche au survol du fil et du port de sortie. Chaque nœud montre l'icône de son kind dans une tuile teintée par sa famille.

Le bouton « Réorganiser » (D1112, `flow_editor/layout.rs`) range le graphe ainsi :

- Une colonne par étape, de gauche à droite, sans bandes.
- Une chaîne simple reste sur une ligne droite.
- Les sorties d'un nœud gardent leur ordre de haut en bas : `oui`, puis `non`.
- Un groupe de nœuds se range comme un seul bloc.
- Les positions tombent sur une grille de 8 px.
- Un flow long reste long. Le bouton « Ajuster » cadre la vue et ne plie jamais le graphe.

**Groupes de nœuds (D1113).** Un groupe de nœuds est un cadre nommé autour de nœuds. Il n'a aucun effet sur l'exécution.

```mermaid
stateDiagram-v2
  [*] --> Deplie: grouper la sélection
  [*] --> Deplie: ajout rapide
  Deplie --> Replie: replier
  Replie --> Deplie: déplier
  Deplie --> [*]: dégrouper
```

- Le bouton « Grouper » crée un groupe autour du nœud sélectionné, ou un groupe vide.
- L'utilisateur glisse un nœud dans un cadre pour le mettre dans le groupe. Le centre de la carte décide.
- Un nœud reste dans son groupe s'il est lâché dans le cadre dessiné au début du glisser. Sinon, il sort, même le dernier nœud. Le groupe vide garde alors sa place.
- Pour agrandir un cadre, l'utilisateur lâche le nœud sur son bord. Le cadre entoure alors tous ses nœuds.
- Une carte lâchée sur une autre carte glisse sous elle, sur la grille.
- L'utilisateur glisse le cadre pour déplacer tout le groupe.
- L'inspecteur du groupe change son nom et sa teinte : une des six familles, ou le neutre. Il replie le groupe ou le dégroupe. La touche Suppr dégroupe aussi. Les nœuds restent.
- L'ajout rapide pose trois groupes vides déjà nommés : « Entrées », « Traitement », « Sorties ». Ce sont des groupes ordinaires : l'utilisateur les renomme, les supprime ou en ajoute.
- Aucun nœud n'entre seul dans un groupe : l'éditeur ne range jamais un nœud d'après sa famille. Un « Calcul » peut être une sortie.
- Un groupe replié devient un seul bloc, de la taille d'un nœud. Les fils entrent et sortent par ce bloc.
- Un nœud appartient à un seul groupe au plus. Un groupe ne contient pas d'autre groupe.

Un flow s'écrit en YAML dans un pack (`flows[].graph`). Ses groupes s'y écrivent aussi, sous `graph.groups`, et nomment leurs nœuds par id. La position d'un groupe sert seulement à un groupe vide. Exemple réel : le flow « Web presence · find websites » de `packs/web_presence.yaml`.

```yaml
graph:
  nodes:
    - { id: tick, kind: inject, config: { cron: "0 4 * * *" }, outputs: [{ port: 0, targets: [orgs] }] }
    # ...
  groups:
    - { id: find, name: "Find candidates", tone: source, nodes: [tick, orgs, prep] }
    - { id: link, name: "Link", nodes: [site, linked], collapsed: true }
```

Le groupe vit dans le graphe PNeX (`FlowGraph.groups`), jamais dans `flows.json`. La projection (`red_flows.rs`) l'ignore. Raison : pnex-flow lit déjà le type Node-RED `group` (`runtime/group.rs`, `model/json/deser.rs`) et lui donne un sens à l'exécution. Un groupe Node-RED porte des variables d'environnement, un état désactivé et la portée `group` des nœuds `status`, `catch` et `complete`. Un groupe projeté changerait donc l'exécution d'un flow. Le champ est `#[serde(default)]` : une version enregistrée avant D1113 se lit sans migration.

### 3.12 Livraison au moins une fois (D1294)

Le serveur garde chaque événement de flow jusqu'à la fin de son traitement. Avant D1294, un arrêt du runtime perdait les messages en attente : 33 % des événements d'un flow en retard au banc du 2026-12-15 (`docs/journal/flow-durability-2026-12-15.md`).

Termes de cette section :

- **Événement de flow** : une ligne de la table `flow_events`. Il réveille les déclencheurs d'une org.
- **Position** : le numéro d'ordre d'un événement de flow. Un seul publieur la donne, donc un lecteur ne saute aucune ligne.
- **Curseur de flow** : la position avant laquelle un nœud a fini tous ses événements (`flow_cursors`).
- **Acquittement** : le message du runtime qui avance le curseur.
- **Jeton de livraison** : une référence partagée par toutes les copies d'un message. L'événement est fini quand la dernière copie disparaît.

```mermaid
sequenceDiagram
  participant S as Serveur
  participant DB as PostgreSQL
  participant I as Iggy
  participant T as Déclencheur
  participant F as Suite du flow
  S->>DB: écrit l'événement de flow
  S->>DB: donne la position
  S->>I: réveille l'org
  I-->>T: réveil
  T->>DB: lit après son curseur, par le serveur
  DB-->>T: événements, 100 au plus
  T->>F: message avec son jeton
  F-->>T: dernière copie finie
  T->>DB: acquitte, par le serveur
```

Iggy porte seulement le réveil. Le déclencheur lit toujours ses événements dans PostgreSQL : la lecture normale et le rejeu suivent donc le même chemin. Un réveil perdu ne perd rien, car le déclencheur lit aussi à son démarrage et toutes les 30 s.

**Fin d'un message.** Les copies d'un message partagent son jeton. Un nœud qui crée un message pendant qu'il en traite un autre transmet le jeton. Une erreur de nœud termine le message : le nœud `catch` la reçoit, et le rejeu ne la répète pas. Un arrêt du flow ne termine aucun message.

Le jeton ne couvre pas trois cas :
- un message envoyé par un `setTimeout` d'une fonction ;
- une donnée gardée par une fonction dans son contexte, puis envoyée avec un autre message ;
- un message retenu dans la fenêtre de `media_fuse`.

**Écriture de l'événement.** Le producteur écrit l'événement dans la transaction du changement. Pour l'ontologie, `changes::write` l'écrit sur la connexion du changement. Un changement annulé ne laisse donc aucun événement. Le serveur garde seulement les types d'objet qu'un `ontology_trigger` de l'org suit (`flow_cursors.object_type`) : un import massif d'un autre type n'écrit rien.

**Reprise.** Au démarrage d'un nœud, les événements remis et pas finis partent un par un. Le compteur d'essais vise ainsi l'événement fautif.

**Événement qui arrête le runtime.** Sans limite, le rejeu de cet événement arrêterait le runtime en boucle, avec toutes les orgs du worker. Le curseur compte donc les essais de l'événement qu'il attend. Après 5 essais, le serveur passe à l'événement suivant et le nœud affiche une erreur. Un arrêt normal compte aussi comme un essai, si l'événement n'est pas fini. Un acquittement remet le compteur à zéro.

**Périmètre.** D1294 couvre `dataset_trigger`, `pipeline_trigger`, `agent_run_finished` et `ontology_trigger`. `mail_received` garde son rejeu (D464) dans un premier lot, puis utilise le même curseur. Pour une synchro sans perte des objets, la boîte d'envoi reste la voie (`ontology.md` D1061). Les contrôles et les valeurs de device restent en direct : un ordre ancien ne doit pas être rejoué.

## 4. Exigences

1. Le backend ne doit jamais lier `pnex-flow-core`.
2. La base doit marquer un déploiement, un stop ou un start seulement après l'acquittement du runtime.
3. Un flow invalide, ou dont le process tombe, doit produire un `flow_error` isolé, sans arrêter les autres flows.
4. Un save avec une version périmée doit répondre 409 et ne créer aucune version.
5. Un `msg` malformé doit être rejeté à la frontière du nœud, sans panic (`pnex_core::flow::payload`).
6. Chaque flow déployé doit tourner sur exactement un worker (`tests/flow_cluster.rs`).
7. Un worker qui ne possède plus l'org doit recevoir 409 `fenced` sur ses écritures.
8. Les secrets doivent passer par l'env de l'enfant (`apply_runtime_env`), jamais par `flows.json`.
9. Le runtime ne doit enregistrer que les types de `runtime_type_allowed`.
10. Un nouveau kind doit avoir une catégorie de palette et une entrée `NodeDoc`.
11. Une fonction référencée par un flow `deployed` ne doit pas être supprimée (409 `function-in-use`).

Exigences de la consommation (§3.9, D1100) :

12. Le runtime doit mesurer le temps CPU de la tâche de chaque nœud, et de chaque appel de fonction calculé hors de la tâche, dans tous les langages de fonction.
13. Le runtime doit envoyer au plus un `flow_usage` par flow toutes les 60 s, et aucun pour un flow sans CPU ni appel.
14. Un nœud JS ne doit pas appeler `memory_usage()` plus d'une fois par 60 s.
15. Le superviseur doit refuser un `flow_usage` dont le flow n'appartient pas à une org placée sur son worker.
16. Le superviseur doit borner chaque valeur : non négative, `cpu_ms` ≤ 60 000 × nombre de CPU, `mem_peak_bytes` ≤ limite mémoire du runtime.
17. Le superviseur doit écrire les points dans O2 par lots, jamais un appel par ligne stdout.
18. `GET /api/v1/flows` et `GET /api/v1/flows/{id}/usage` doivent servir seulement les flows de l'org du principal (R1).
19. Un flow sans point sur 7 jours, ou une org sans O2, doit répondre `usage_7d: null`, jamais des zéros.
20. `GET /api/v1/flows` doit lire la consommation de tous les flows en une requête SQL, jamais une requête par flow.
21. Le surcoût de la mesure doit rester sous 1 µs par poll et par appel.

Exigences de l'isolation Starlark (§3.10, D1101) :

22. Le code Starlark ou Luau d'un utilisateur ne doit jamais tourner dans le processus du runtime ni du worker de pipelines.
23. Un enfant doit poser sa limite mémoire avant de lire une requête, et s'arrêter s'il ne peut pas la poser.
24. Un appel qui tue son enfant doit échouer seul : le runtime et les appels suivants continuent.

Exigences de la refonte visuelle (§3.11, D1112, D1113) :

25. La projection `flows.json` ne doit contenir aucun élément de type `group`.
26. Un graphe sans champ `groups` doit se lire comme un graphe sans groupe.
27. Le serveur doit refuser un groupe qui cite un nœud absent, ou un nœud cité par deux groupes (400, violation codée).
28. Après « Réorganiser », chaque fil doit aller de gauche à droite, sauf un fil de cycle.
29. Après « Réorganiser », deux nœuds ne doivent pas se chevaucher, et un groupe ne doit chevaucher aucun nœud hors de lui.
30. L'assistant doit garder les groupes d'un flow qu'il modifie (`FLOW_AUTHORING_RULES`).
31. Après un glisser, une carte ne doit couvrir aucune autre carte.
32. Un nœud lâché hors du cadre dessiné de son groupe doit quitter le groupe, même s'il en est le dernier nœud.

Exigences de la livraison (§3.12, D1294) :

33. Après un `SIGKILL` du runtime, chaque événement de flow doit atteindre la fin du flow au moins une fois.
34. Un événement écrit pendant l'arrêt d'un flow doit partir au redémarrage, s'il a moins de 7 jours.
35. Le premier déploiement d'un déclencheur doit poser son curseur à la dernière position : un flow neuf ne reçoit pas l'historique.
36. Un curseur ne doit jamais reculer, ni dépasser un événement qui n'est pas fini.
37. Le serveur doit relire le nœud dans la version déployée et refuser un worker qui ne possède plus l'org (409 `fenced`).
38. Un événement qui échoue 5 fois par arrêt du runtime doit être passé, avec une erreur visible sur le nœud.
39. Un déclencheur doit avoir 100 événements non finis au plus.
40. La fiche `NodeDoc` de chaque déclencheur, et de chaque nœud qui écrit hors de PNeX, doit dire qu'un événement peut arriver deux fois.
41. `benches/flow-durability/run.py` doit montrer zéro événement perdu dans ses trois scénarios.

Exigences de l'isolation des flows (§3.3, D1338) :

42. Le runtime doit exécuter chaque flow dans son propre process, et aucun flow dans le sien.
43. Un flow dont le process tombe doit repartir seul, avec un délai qui double jusqu'à 60 s.
44. Aucun process de flow ne doit survivre à son runtime.

Tests de référence : `tests/flows.rs::deploy_edit_rollback_cycle_with_runtime`, `pnex-flow-runtime/tests/inject_debug.rs`, `pnex-flow-runtime/tests/process_isolation.rs`, `pnex-flow-runtime/tests/starlark_isolation.rs`, `pnex-pipeline-worker/tests/starlark_child.rs`, `tests/flow_cluster.rs`, `tests/flow_cluster_e2e.rs` (`--ignored`, deux vrais `pnex-server`).

## 5. Décisions

- **D18** : moteur de flows sur `pnex-flow-core`, binaire maison supervisé (mode B), rechargement à chaud par `SIGUSR1` (`docs/journal/inventory.md`).
- **D13, D17** : frontière d'écriture device. D17 est amendé : `device_write` écrit depuis un flow déployé.
- **D102** : la demande caméra est tenue par worker source. La poussée `CameraConfig` passe par le bus D107.
- **D106** : plan de contrôle et plan d'exécution séparés, sharding par org, contrôleur élu (§3.4).
- **D107** : bus de commandes device inter-pods, adressé par pod (§3.5). Révisée par D1128 (`runtime.md`) : les messages passent par Iggy. La route du device et la présence du pod restent en Valkey.
- **D109** : chaque kind a une catégorie unique de palette (§3.6).
- **D127** : nœud `control-source`, source d'événements des contrôles d'org.
- **D128** : une seule source d'écriture par pin.
- **D130** : revue de sécurité. SEC-1, SEC-2 (liste blanche des types) et SEC-3 (env du process absent du moteur) en découlent.
- **D131, D133** : une surface enregistrée apparaît dans l'inspecteur de `control-source`. Ce nœud n'a pas d'entrée.
- **D497** : la signature d'une fonction est une donnée de sa version (§3.8).
- **D998** : les flows organisent, les pipelines ingèrent (`operational-platform.md`).
- **D1137** (acceptée le 2026-12-10, codée) : le nœud `llm_text` peut nommer une compétence de l'org (`skill`, nom ou uuid). Chaque appel lit sa version active et l'ajoute aux consignes, avant la tâche du flow. La sortie ajoute `payload.skill = {id, number}` et `msg.ai = {model, skill}`. Le nœud `object_upsert` lit `msg.ai` et marque chaque propriété écrite avec ce modèle et cette version (provenance de la retouche, `proposals.md` §3.5). `msg.ai` reste quand un nœud réécrit le payload. Il n'y a pas d'épingle de version : l'activation humaine après lecture du diff est la seule porte. Une compétence absente ou sans version active est une erreur du nœud, jamais un repli sur la consigne seule.
- **D1174** (`ai-instructions.md`, acceptée le 2026-12-11, codée) : `llm_text` et `vision_caption` peuvent citer un prompt d'org (`prompt_ref`) et relier ses paramètres au message (`params`). Le nœud garde son prompt écrit sur place.
- **D1240–D1242** (2026-12-14, choix de Shan, codées) : un flow lit une Table par une question bornée (`named_request`) ou par un consommateur (`table_consumer`). Les pages d'un consommateur passent derrière les événements des devices et des triggers (`pipelines.md` §3.7).
- **D1111** (2026-12-06, choix de Shan) : le graphe d'un flow suit l'identité commune des graphes (`design-system.md` D1111). Liens à angle droit, une icône par kind, six teintes par famille.
- **D1112** (2026-12-06, choix de Shan) : « Réorganiser » range une colonne par étape, de gauche à droite, sans bandes. « Ajuster » cadre la vue (§3.11).
- **D1113** (2026-12-06, choix de Shan) : un groupe de nœuds est visuel, créé à la main ou par l'ajout rapide « Entrées / Traitement / Sorties ». Il vit dans `FlowGraph.groups` et n'est jamais projeté dans `flows.json` (§3.11).
- **D1101** (2026-12-05, choix de Shan) : le code Starlark d'un utilisateur tourne dans un processus enfant, sous une limite mémoire déduite de celle du pod. Pas de réglage par flow ni par org : la limite du pod est le seul réglage (§3.10).
- **D1630** (2027-01-01, choix de Shan, codée) : Luau est le troisième langage de `/functions`, par la crate `mlua`. Il sert au nœud de flow et à l'étape `call` des pipelines, dans l'enfant de D1101. Le SQL continu reste dans l'étape `stream` (`pipelines.md` D1607) : pas de fonction SQL.
- **D1100** (acceptée le 2026-12-06, choix de Shan) : la consommation d'un flow est le CPU de tous ses nœuds, les appels de ses fonctions et le pic mémoire de ses fonctions. La fenêtre dure 7 jours. Le runtime l'envoie par le canal stdout du superviseur. Le superviseur la contrôle, puis l'écrit dans le stream de logs O2 `flow_usage` de l'org, comme la consommation LLM (D1109). Ce stream remplace le stream de métriques choisi le 2026-12-05. La rétention est celle de l'org (D72). Une org sans O2 n'a pas de consommation.

- **D1294** (acceptée le 2026-12-15, codée le 2026-12-19) : un événement de flow reste dans PostgreSQL jusqu'à la fin de son traitement. Un curseur par nœud remplace la publication sans retour (§3.12). La table `flow_events` remplace les files `pipeline_events` et `dataset_syncs`. Shan a délégué les trois choix suivants. Un événement se garde 7 jours, ce qui remplace la limite d'une heure de D1082. Un flow arrêté par une personne reçoit les événements manqués à sa reprise. Un nœud qui écrit hors de PNeX peut agir deux fois après un arrêt : sa fiche le dit, sans dédoublonnage.
- **D1338** (2026-12-17, choix de Shan, codée) : un process par flow (§3.3). Shan accepte jusqu'à 10 fois la mémoire pour la robustesse. Un process par org est écarté : un flow y casse encore ses voisins.
- **D1339** (2026-12-17, choix de Shan, pas codée) : au-delà d'un seuil, le contenu d'un message va sur S3, et le message porte sa référence. La mémoire d'un flow reste ainsi stable, quelle que soit la taille des données.

## 6. Interfaces

Routes (`crates/pnex-backend/src/controllers/flows/mod.rs`, préfixe `/api/v1/flows`) :

| Route | Effet |
|---|---|
| `GET /`, `POST /` | Liste, création |
| `GET/PATCH/DELETE /{id}` | Détail, save (nouvelle version), suppression |
| `GET /{id}/versions`, `/{id}/versions/{n}` | Historique |
| `POST /{id}/deploy`, `/{id}/rollback` | Publie une version |
| `POST /{id}/stop`, `/{id}/start`, `/{id}/restart` | Contrôles runtime |
| `GET /{id}/runtime`, `/{id}/node-status` | Santé (`engine_status`, `last_error`) |
| `GET /{id}/debug` | Feed debug (mode dev seulement) |
| `POST /{id}/nodes/{node}/run` | Exécuter maintenant un `inject` |

Contrat runtime :

| Élément | Valeur |
|---|---|
| Artefact | `<state_dir>/flows.json`, un tab `pnexflow{flow_id}` par flow déployé de l'org |
| Pré-flight | `pnex-flow-runtime --check <fichier>`, exit 0/1 |
| Erreurs deploy | 400 `engine_load`, 400 `graph_unreadable`, 400 `{"violations": [...]}`, 503 `flow-runtime` |
| Env enfant | `PATH`, `HOME`, `PNEX_FLOW_LOG`, `env_allowlist`, identifiants OpenObserve |
| Mémoire d'un flow | `PNEX_FLOW_RUNTIME_MAX_MEMORY_MB`, la moitié du conteneur par défaut (4096 sans conteneur), 0 = sans limite (SEC-67, SEC-114) |
| Moteur | `vendor/pnex-flow` (fork `Pnex/pnex-flow`), features `["core", "js"]` : `core` seul ne compile pas |
| Rust | `rust-version` 1.88 (let-chains de `pnex-flow-core` edition 2024) |
| Tables | `flows`, `flow_versions`, FK circulaire `flows.deployed_version_id` (`ON DELETE SET NULL`) |

Configuration du cluster (`settings.flow.cluster`) : un nœud unique n'a rien à régler. Pour plusieurs pods :

- `PNEX_FLOW_ADVERTISE_URL=http://$(POD_IP):5150` et le même `PNEX_FLOW_CLUSTER_TOKEN` partout.
- Valkey et Iggy configurés (D107, D1128).
- `PNEX_FLOW_RUN_WORKER=false` pour un pod API seul, `PNEX_SERVES_API=false` pour un pod worker dédié.
- `worker_id` vaut `HOSTNAME` par défaut.

| Délai | Défaut |
|---|---|
| `heartbeat_ms` | 2 000 |
| `worker_ttl_ms` | 10 000 |
| `self_fence_ms` | 6 000 (doit rester sous `worker_ttl_ms`) |
| `controller_tick_ms`, `lease_ttl_ms` | 2 000, 10 000 |
| `full_resync_ms` | 300 000 |
| `release_grace_ms` | 120 000 |
| `drain_timeout_ms` | 20 000 |

Coût mesuré (`benches/flow-isolation/run.py`, runtime release, 2026-12-17, mémoire de tous les process) :

| Flows | Variante | Mémoire | Par flow | Prêts en |
|---|---|---|---|---|
| 100 | inject → debug | 401 Mo | 4,0 Mo | non relevé |
| 500 | inject → function JS → debug | 2 185 Mo | 4,4 Mo | 0,5 s |
| 2 000 | inject → function JS → debug | 8 627 Mo | 4,3 Mo | 2,6 s |

Un worker de 16 Go tient donc environ 3 000 petits flows. Un flow avec des connexions Valkey ou HTTP coûte plus, et ce coût n'est pas mesuré.

### Consommation (D1100)

Événement runtime (stdout, JSON-lines). `cpu_ms` est un nombre décimal. `mem_peak_bytes` est absent si aucune lecture mémoire n'a eu lieu dans la fenêtre :

```json
{"event":"flow_usage","flow":12,"cpu_ms":420.5,"calls":1300,"mem_peak_bytes":12582912,"window_s":60}
```

Le superviseur écrit l'événement contrôlé dans le stream de logs `flow_usage`, avec `_timestamp` et `flow_id` à la place de `event` et `flow`. Lectures :

```sql
SELECT flow_id, sum(cpu_ms) AS cpu_ms, sum(calls) AS calls,
       max(mem_peak_bytes) AS mem_peak_bytes FROM "flow_usage" GROUP BY flow_id
SELECT _timestamp / 3600000000 AS hour, sum(cpu_ms) AS cpu_ms, sum(calls) AS calls,
       max(mem_peak_bytes) AS mem_peak_bytes FROM "flow_usage"
       WHERE flow_id = 12 GROUP BY hour ORDER BY hour
```

Routes. L'ajout de `usage_7d` à `FlowSummary` est une rupture (choix de Shan) : `feat(api)!` et `pnex_api_contract::CONTRACT` = 19.

| Route | `operation_id` | IAM | MCP | Effet |
|---|---|---|---|---|
| `GET /api/v1/flows` (existante) | `flows_list` | `Org("flows:read")` | `EXPOSED` | Chaque `FlowSummary` porte `usage_7d` (une requête groupée, pas de N+1) |
| `GET /api/v1/flows/{id}/usage` | `flows_usage` | `Org("flows:read")` | `EXPOSED` | Totaux sur 7 jours et points horaires. 404 `ErrorDetail` pour un flow d'une autre org |

Schémas (`crates/pnex-core/src/flow/dto.rs`) :

```rust
pub struct FlowUsageTotals {
    pub cpu_seconds: f64,
    pub core_percent: f64,          // cpu_seconds / (7 × 86 400) × 100
    pub calls: i64,
    pub mem_peak_bytes: Option<i64>, // null = never measured
    pub since: String,               // date-time
}

pub struct FlowUsagePoint {
    pub hour: String,                // date-time
    pub cpu_seconds: f64,
    pub calls: i64,
    pub mem_peak_bytes: Option<i64>,
}

pub struct FlowUsage {
    pub window_days: i32,                 // 7
    pub totals: Option<FlowUsageTotals>,  // null = no data
    pub points: Vec<FlowUsagePoint>,      // hours with data, oldest first
}

// FlowSummary gains:
#[serde(default)]
pub usage_7d: Option<FlowUsageTotals>,
```

## 7. Reste à faire

1. **Mise en sommeil des flows inactifs** : seuls les flows actifs résident, l'état des nœuds est gardé en Valkey. C'est le levier principal au-delà d'environ 3 000 flows par worker de 16 Go.
2. **Coût par engine** (environ 250 Ko par nœud) : à profiler dans le fork.
3. **Livraison au moins une fois** (§3.12, D1294) : `mail_received` garde son rejeu (D464). Il doit passer sur le curseur de flow.
4. **`LAST_VALUES` des pins** reste local à un pod : à servir depuis le cache live Valkey.
5. **Manifests k8s** dans `pnex-deploy` (`POD_IP`, secret du jeton cluster, `terminationGracePeriodSeconds` ≥ `drain_timeout`). Exigences opérationnelles : `runtime.md` §3.6.
6. **Mesure mémoire sur le serveur de référence** (`runtime.md`) : manuelle. Le job CI `arm-check` couvre seulement la compilation arm64.
7. **Nœuds `join`, `csv`, `file`** : cassés en partie en amont, non projetés. À réévaluer.
8. **Starlark** : pas de capture de `print` dans `logs`.
9. **Éditeur lisible, suite** (§3.11, D1111–D1113) :
    - Grouper plusieurs nœuds d'un geste : l'éditeur n'a pas de sélection multiple. Aujourd'hui, un groupe se crée autour d'un nœud, puis les autres y glissent.
    - Glissement des nœuds en 200 ms après « Réorganiser ».
    - Trait `signal` sur le fil du dernier message.
    - Pastille de valeur : une broche de `device_write` à valeur déclarée montre « ON », « OFF » ou un nombre suivi de `%` (rapport cyclique). Le `%` est provisoire. La pastille doit montrer l'unité de la broche quand le canevas la connaît.
10. **Consommation d'un flow** (§3.9, D1100) : livrée, avec son affichage (colonne de `/flows`, pastille de l'éditeur). Un nœud VRL, s'il existe, doit faire le même appel à `report_call` (exigence 12). Option non codée : un repère « flow gourmand ».
11. **Langage de fonction VRL** : à ajouter à `/functions` (choix de Shan du 2026-12-05), dans un sandbox borné comme Starlark et Luau.
12. **Isolation des flows, suite** (D1338, étude : `docs/journal/flow-isolation-2026-12-17.md`) :
    1. Placement par flow : D106 place encore une org entière sur un worker. Le jeton de fencing doit passer de l'org au flow. Une grosse org s'étale alors sur plusieurs workers.
    2. Capacité : un worker doit refuser un flow qu'il ne peut pas porter. `PNEX_FLOW_WORKER_CAPACITY` compte des flows, pas de la mémoire.
    3. Partage du CPU entre les process d'un worker : à étudier (cgroup dans un pod).
    4. Mémoire sur Kubernetes : la limite du worker est de 4 Gio (chart `pnex-deploy` 0.9.1). Reste à essayer `singleProcessOOMKill` du kubelet. Sans cette option, une rafale peut encore faire tuer le conteneur entier.
    5. File sans limite de la bibliothèque `redis` avant le premier nœud : à borner pour la caméra et les contrôles.
13. **Contenu lourd par référence** (D1339) : fixer le seuil, les nœuds qui déposent et lisent un contenu, sa durée de vie sur S3 et les droits de lecture.
