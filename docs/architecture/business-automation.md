# Automatisation d'entreprise : processus humain + IA, expositions, kits FDE (D1411–D1436)

| | |
|---|---|
| **Roadmap** | P2.62 |
| **Statut** | Proposé le 2026-12-19 (demande de Shan). Shan a tranché les 13 questions le même jour (§5.1). Codés : BA-L0 à BA-L3, BA-L5, BA-L7, et BA-L4 en partie. L'état de chaque lot est au §7. |
| **Numérotation** | D1411–D1436 (BA1–BA20 dans la demande), lots BA-L0–BA-L10, questions Q-BA1–Q-BA13 (tranchées). |
| **Prérequis** | D1294 codée : les événements de flow restent dans PostgreSQL (`flow-engine.md` §3.12). |
| **Repose sur** | `proposals.md` (D1062–D1065), `operational-platform.md` (D556, D563, D998), `flow-engine.md` (D1100, D1294, D1339), `hub.md`, `connector-catalog.md`, `ontology.md`, `governance.md` (D801, D805), `iam.md`, `api.md` (D1156, D1355), `notifications.md` |

## 1. Résumé

PNeX doit pouvoir automatiser toute tâche d'une organisation, de la TPE au grand groupe. Des ingénieurs de déploiement (FDE) montent les cas d'usage chez un client et les réutilisent chez le suivant. Le noyau a déjà les briques : ontologie, transitions, aiguillage, porte de validation, paire IA / humain, flows et connecteurs. Ce document ajoute ce qui les relie : les processus, les expositions, les kits FDE et un socle commun. Le noyau reste générique : il ne contient aucun cas d'usage d'un client.

## 2. Concepts

| Terme | Définition |
|---|---|
| **Processus** | Énumération d'un type d'objet qui déclare ses transitions (D1062). L'objet porte l'état. |
| **Exécutant** | Qui fait une transition : `human`, `agent` ou `flow`. |
| **Déclencheur sur état** | Départ d'un flow quand un objet entre dans un état. |
| **Exposition** | Flow qu'un appelant lance par l'API ou par MCP, grâce à son nœud d'entrée `api_in`. |
| **Mapping d'appel** | Règles de `api_in` qui relient les paramètres d'un appel (chemin, query, corps, en-têtes) au message. |
| **Agent spécialisé** | Nœud agent dont le périmètre est une partie de l'ontologie : types et actions permis. |
| **Run** | Une exécution d'un flow exposé, avec un `run_id` et un statut. |
| **Kit** | Lot versionné qui livre un cas d'usage (`hub.md`) : slots, besoins, paramètres. |
| **Ontologie commune** | Petit jeu de types partagés. Les slots des kits s'y rattachent. |
| **Tap** | Dépôt Git de kits, public ou privé à un client. |
| **FDE** | *Forward deployed engineer* : ingénieur qui déploie des kits chez un client et en écrit de nouveaux. |

```mermaid
---
config:
  layout: elk
---
flowchart LR
    ext[Système externe ou agent MCP] -->|POST run| fx[Flow exposé, api_in]
    fx --> obj[Objet de l'ontologie, état]
    obj -->|entrée dans un état| trig[Flow déclenché]
    trig -->|transition| gate{Porte D563}
    gate -->|autonomous| obj
    gate -->|human ou chain| prop[Proposition, À valider]
    prop -->|décision| obj
    fx -.->|callback, waiting_human| ext
    kit[Kit] -.->|livre| obj
    kit -.->|livre| trig
    kit -.->|livre| fx
```

## 3. Fonctionnement

### 3.1 Exécutant d'une transition

Chaque transition déclarée (D1062) dit qui la fait. La porte D563 dit qui décide (exemple : §6.1).

- `by: human` : seule une personne peut faire la transition. Elle s'applique directement. Le serveur refuse une machine.
- `by: agent` : l'agent propose. Le mode D563 dit si la transition s'applique seule.
- `by: flow` : le flow demande la transition avec les droits du membre qui l'a déployé. Le mode D563 dit si elle s'applique seule. Un flow exposé suit `run_as` (§3.4).
- Sans `by`, la transition reste ouverte à tout auteur qui a les droits.

L'org peut nommer le seul agent d'une transition `by: agent`, ou le seul flow d'une transition `by: flow` (D1411, choix de Shan du 2026-12-24). Elle le règle sur la page du processus, à côté du mode, ou dans le manifeste `Process` par son nom (§6.4). Un autre agent ou un autre flow reçoit alors `ontology-transition-performer`. Le nom ne lance rien : un flow qui réagit à l'état (BA-L2) lance l'agent.

Le serveur refuse un mauvais exécutant avec `ontology-transition-performer` :
- Une personne peut remplacer un agent ou un flow. Ainsi, une panne de la machine ne bloque pas le processus.
- Une machine ne remplace jamais une personne, ni une autre sorte de machine.
- L'assistant et un client MCP comptent comme des agents. Une clé d'accès n'est aucun des trois exécutants.
- Le jeton d'un client MCP compte comme un agent sur toutes les routes, même sans passer par le MCP.
- Une propriété avec un `by` doit déclarer une valeur initiale (une transition sans `from`). Une création ne peut donc pas écrire une étape réservée.
- Seule une personne change les transitions d'une propriété qui a un `by`. L'installation d'un pack livré remet les transitions du pack.
- Une personne qui accepte une proposition compte comme l'exécutante. Un agent validateur ne peut pas accepter une transition `by: human`.
- Un pipeline passe outre, car la source affirme l'état (D998).

Un accord se demande par `approval` (D1062, D1064), quel que soit l'exécutant. La transition crée alors une proposition. `role` garde son sens actuel : le rôle minimal de l'auteur.

Le mode est un réglage de l'org (D1412). Il n'est écrit ni dans le pack, ni dans le flow (`proposals.md` §7). Sans réglage, une personne décide. Le doute d'une machine va toujours à une personne.

La première étape peut nommer un agent validateur, un agent interne de l'org. Il lit la demande dans la minute. Il refuse avec sa raison, ou il accepte. S'il est seul à décider, le changement s'écrit avec les droits de son compte de service. Un membre décide à sa place dans quatre cas : l'agent ne peut pas répondre, il n'a pas le droit d'écrire, il n'a pas le droit de lire toute la demande, ou il est dans la chaîne du demandeur.

L'org règle le mode sur la page du processus (§3.3) ou en YAML, pour chaque transition `by: agent` ou `by: flow` :

- **Automatique** : la transition s'écrit tout de suite, avec les droits de son auteur.
- **Une personne** : la transition devient une proposition. Ce mode est le défaut.
- **Chaîne** : la proposition demande plusieurs approbations, dans l'ordre (D1064), avec ses délais (D1063).

Règles du mode :

- Une transition avec un `approval` du pack n'a pas de réglage : le pack dit déjà qui décide.
- Les étapes d'une chaîne valent aussi pour une proposition que la machine dépose elle-même. Les étapes choisies par un flow ne les remplacent jamais.
- En mode « une personne », le membre qui a demandé la transition à l'assistant peut l'accepter. Dans une chaîne, l'auteur n'approuve jamais, même si l'org a réglé la chaîne après sa demande.
- Les étapes choisies par un flow ne remplacent pas non plus le rôle qu'une transition exige.
- Si un changement fait deux transitions, la proposition reçoit toutes leurs étapes en une fois.
- Si un approbateur a quitté l'org, la machine reçoit `field-invalid`. Une personne doit alors corriger le réglage.
- Une personne qui fait la transition à la main ne passe pas par le mode.
- Seule une personne change le réglage. Elle doit avoir `ontology.schema:write`.
- Une nouvelle version du pack garde le réglage. La suppression du type le supprime.
- Une création qui écrit une valeur initiale réservée à une machine demande le mode automatique. Sinon, la machine doit proposer la création.
- Le mode d'un agent interne (`agents.md` §3.12) s'applique avant celui de la transition. Le plus strict des deux décide.

### 3.2 Déclencheur sur état

Le nœud `ontology_trigger` a une option : l'objet entre dans un état. Il n'y a pas de nœud nouveau.

| Champ | Sens |
|---|---|
| `properties` | La propriété suivie. Avec `states`, il y en a exactement une. |
| `states` | Les états attendus, 16 au plus. Vide : tout changement déclenche. |
| `include_pipelines` | `true` : une écriture de pipeline déclenche aussi. `false` par défaut. |

- La propriété est une énumération, avec ou sans transitions déclarées.
- Un objet créé dans un état y entre. Un changement qui garde l'état ne déclenche rien.
- Un pipeline recopie l'état d'une source (D998). Cette copie ne déclenche donc rien par défaut. Un déclencheur sans `states` garde son comportement : il entend aussi les pipelines.
- L'événement passe par `flow_events` (D1294) : il ne se perd pas. Le serveur y garde l'état pour le comparer, puis le retire avant la remise au flow. Le flow relit l'objet.
- Le déploiement refuse un état absent du type (`ontology-node-unknown`). Il refuse aussi une propriété `personal` ou `sensitive`, car l'événement garderait sa valeur 7 jours.

### 3.3 Vue processus

Une seule vue sert à régler le processus et à le piloter :

- Elle montre les états de haut en bas. Sous chaque état, elle montre les étapes qui en partent, leur exécutant et qui décide.
- Chaque état montre le nombre de ses objets, ceux en retard et le délai. Un clic sur le nombre ouvre ces objets dans l'explorateur.
- Une liste donne les 50 objets en retard depuis le plus longtemps. Un clic ouvre l'objet.
- La section « Processus réel » compare les changements vus aux transitions prévues (`ontology-evolution.md` D1450).
- Un objet que le lecteur ne peut pas lire n'est pas compté.

Un processus est une propriété à choix dont les transitions sont déclarées. La vue ne crée pas de deuxième modèle. Les états et les transitions se changent dans le pack ou dans le YAML du type.

La vue est dans le menu Automatisation, entrée « Processus » (D1480). Elle liste les processus de l'org, puis elle ouvre celui que la personne choisit.

**Tout processus s'écrit en YAML (D1481).** PNeX ne contient aucun processus propre à une tâche. Un processus relie des objets qui existent déjà dans le système. Chacun a son manifeste (`api.md` §3.5) :

| Manifeste | Ce qu'il dit | État |
|---|---|---|
| `ObjectType` | États, transitions, exécutants, délai proposé | codé |
| `Process` | Réglages de l'org : qui décide, délai de chaque état | codé |
| `Flow`, `Agent`, `Instruction` | Ce que fait chaque machine | codé |

Le manifeste `Process` n'ajoute pas de modèle : il écrit les réglages de D1412 et les délais (exemple : §6.4). L'interface et le YAML écrivent le même réglage. Seule une personne l'applique, ou une proposition qu'une personne accepte (D1355).

**Retard (D1482).** Le pack propose un délai par état. L'org peut le changer, et sa valeur reste quand le pack change de version. Un état sans délai n'est jamais en retard. La valeur `0` de l'org enlève le délai du pack.

Le retard se compte depuis l'entrée dans l'état (`object_transition_trace`, D1065). Un objet plus ancien que cette trace compte depuis sa création.

**Rappel d'un retard (D1483).** L'org nomme qui est prévenu, pour chaque état avec un délai : une personne, une équipe ou un rôle. Sans choix, le retard s'affiche seulement. Un pack ne nomme personne.

- Le serveur cherche les retards toutes les dix minutes. Il prévient une seule fois par entrée dans l'état (`process_reminders`).
- Un passage envoie un seul avis par état. Un objet seul est nommé, et l'avis l'ouvre. Plusieurs objets donnent leur nombre, et l'avis ouvre le processus.
- L'avis `process_late` suit la voie des avis de « À valider » : la cloche, l'e-mail du membre, le canal de l'équipe.
- Un objet compte seulement pour une personne qui peut le lire : habilitée s'il est marqué (D801), dans ses lignes si son type a une règle de visibilité (D1442). Le canal d'une équipe compte seulement les objets que chacun de ses membres peut lire, et jamais un objet marqué. Le nom d'un objet n'apparaît pas si son type classe ce nom comme personnel.
- Le serveur refuse un rappel sur un état sans délai, et sur une propriété personnelle ou sensible.
- Si personne ne peut recevoir l'avis, les objets attendent. L'org choisit alors quelqu'un d'autre.

### 3.4 Exposition d'un flow

Le flow est le seul objet exposable. Une requête, un modèle et un agent spécialisé sont des nœuds dans ce flow. Il y a donc un seul runtime, une seule trace et un seul passage par D563. Si un besoin dépasse les nœuds actuels (modèle lourd, Iceberg), un nœud évolue ou s'ajoute. PNeX n'ajoute jamais un second mécanisme d'exposition.

L'exposition se déclare sur le nœud `api_in` (exemple : §6.2) :

- **Entrée** : `api_in` porte la route, la méthode, le mapping d'appel, les appelants et le mode d'appel.
- **Mapping d'appel** : il emploie des filtres déclarés (`default`, `max`, `min`, `enum`, `format`). Il ne contient pas de code.
- **Réponse** : `api_out` donne la réponse.
- **Droits** : `run_as` vaut `caller` par défaut, donc les droits de l'appelant. Il peut nommer un compte de service (`service_account:<nom>`). Un admin de l'org crée ce compte pour une seule exposition, avec ses propres rôles. Le run ne prend jamais en silence les droits du membre qui a déployé.
- **Compte de service** : un run qui agit comme un compte de service a les droits de ce compte, comme par l'API. Ce cas couvre `run_as` et un appelant qui est un compte de service. Le compte lit. Ses écritures `object_upsert` et `link_upsert` deviennent toujours des propositions qu'une personne décide, et le run attend (§3.6). Le compte doit avoir `ontology.actions:ask`. Il ne ferme ni ne change aucun lien. Une règle d'acceptation automatique ne s'applique pas à ses propositions.
- **Contrat** : les schémas d'entrée et de sortie se déduisent de `api_in` et de `api_out`. `GET /api/v1/x/openapi.json` publie ce contrat en OpenAPI 3.1. Il liste seulement les routes que le lecteur peut appeler (`flows:call` et les rôles `callers`).

| Besoin | Nœud derrière `api_in` |
|---|---|
| Lire une base ou une Table | `named_request` : paramètres liés, aucun SQL construit depuis l'appel. L'auteur du flow choisit une Table synchronisée ou la source en direct |
| Lire des objets | Lecture d'objets, avec les droits et les marquages de l'appelant (D801) |
| Appliquer un modèle | `text_decide` avec le modèle livré. Les modèles de l'org viennent avec DM1 (`decision-models.md`) |
| Agent spécialisé | `agent_run`, puis `agent_run_finished` vers `api_out`. Le run d'agent a les droits de l'agent et de l'appelant à la fois. L'agent ne garde aucune mémoire entre deux appels : ce qui dure va dans un objet |
| Écrire | `object_upsert`, transition ou connecteur externe, toujours par D563 |
| Étape humaine | Transition à approbation, ou mode `human` ou `chain` : le run passe en `waiting_human` |

**Nœuds permis.** Un flow exposé contient seulement des nœuds qui agissent avec les droits de l'appelant ou ne touchent aucune donnée : `api_in`, `api_out`, `calc`, `json_split`, `json_merge`, `pnex_function`, `debug`, `ontology_query`, `ontology_aggregate`, `object_upsert`, `link_upsert`, `named_request`, `text_decide`, `agent_run` et `agent_run_finished`. Le déploiement refuse tout autre nœud (`flow-api-node-not-allowed`). La liste s'allonge quand un nœud sait agir avec les droits de l'appelant.

**Droits de l'appelant.** Chaque message d'un run porte `msg.run_id`. Un nœud de données envoie ce `run_id` au serveur, et le serveur applique les rôles, les marquages et les règles de visibilité de l'appelant. Dans un flow exposé, un message sans run vivant est refusé (`flow-api-outside-run`) : le flow ne prend jamais les droits de la personne qui a déployé. Un nœud `pnex_function` doit donc garder `msg.run_id`.

**Agent exposé.** Un nœud `agent_run` dans un run démarre un run d'agent lié à ce run et à son appelant. Ce run d'agent agit avec les droits communs aux deux :

- **Permissions** : seulement celles que l'agent et l'appelant ont tous les deux. Pour un compte de service appelant, celles qu'il a par l'API.
- **Lecture** : un objet caché pour l'un des deux reste caché, et les règles de lignes des deux s'appliquent.
- **Outils** : seulement ceux qui cachent aussi ce que l'appelant ne peut pas lire (`EXPOSED_TOOLS` : lectures d'ontologie). Un agent hébergé n'a aucun outil PNeX dans ce cas.
- **Fin** : `agent_run_finished` reçoit la fin seulement dans le flow qui a lancé le run, avec `msg.run_id`. Il la passe à `api_out`. Après la purge du run du flow, aucun flow ne la reçoit.

**Périmètre d'un nœud agent.** Le champ `types` d'un nœud `agent_run` donne les seuls types d'ontologie que le run lit, dans tout flow. Les autres types sont cachés aux outils du run, comme une règle de lignes sans valeur permise : lecture, parcours et écriture s'arrêtent. Chaque appel d'outil reste dans la trace du run. Le serveur lit `types` dans le graphe déployé, jamais dans le message. Un agent hébergé n'a pas d'outil d'ontologie : `types` ne change rien pour lui.

Le nœud `agent_run` hors d'un run d'un flow exposé est refusé (`flow-api-outside-run`). L'appelant suit l'exécution comme toute exécution `async` : le run d'agent dure plusieurs minutes.

**Déploiement.** Seul un admin ou un owner de l'org déploie un flow exposé (permission `flows:expose`). Une route et une méthode appartiennent à un seul flow de l'org (`flow-api-route-taken`). Le compte de `run_as` doit exister (`flow-api-run-as-unknown`) et servir une seule exposition (`flow-api-run-as-taken`). Un compte supprimé après le déploiement fait refuser l'appel (`409`). Appeler un flow exposé demande `flows:call` (owner, admin, member, et un compte de service).

**MCP (D1427).** Un client MCP voit chaque route exposée qu'il peut appeler comme une opération de l'outil `search`, `flow_` suivi de l'id d'opération du contrat. L'opération a les types d'entrée du contrat et le nom du flow pour résumé. Le serveur relit le contrat à chaque recherche, avec les droits de l'appelant. Un appel rejoue la route, donc il a les mêmes droits, le même mapping et la même trace. Un flow `async` attend comme en mode `auto` : le modèle reçoit la réponse, ou le run et son id. Il lit la suite avec l'opération `flows_runs_get`.

**Action physique.** L'exposition d'un flow qui agit sur un device est refusée jusqu'au lot OP10. Ensuite, l'exploitant règle les accès et le mode, comme pour tout flow. Les protections de D564 (enveloppe, fraîcheur, acquittement, classes) restent obligatoires.

**Raccourcis de l'UI** : « Exposer cette requête », « Exposer ce modèle » et « Exposer cet agent » créent un flow minimal `api_in → nœud → api_out`. L'utilisateur peut ensuite l'enrichir comme tout flow. Le bouton « Exposer en API » d'une requête nommée crée ce flow en brouillon : chaque paramètre vient de la query (du corps si un paramètre est en JSON), vérifié selon son type. Un paramètre Table reste à écrire dans le nœud (D1374). Le bouton « Exposer en API » d'un agent crée `api_in` (POST, `async`) → `agent_run`, puis `agent_run_finished` → `api_out`. Chaque entrée de l'agent vient du corps de l'appel. La réponse donne l'état, les sorties et leurs textes. Le raccourci du modèle attend DM1.

### 3.5 Modes d'appel

| Mode | Réponse |
|---|---|
| `sync` | `200` et la sortie. Après `sync_timeout` : `504`, et PNeX annule le run. |
| `async` | `202`, `run_id` et `Location: /runs/{id}`. |
| `auto` (défaut) | Attend `sync_timeout`. Puis `200` si le run a fini, sinon `202`. |

Un run qui passe en `waiting_human` répond tout de suite `202` et son `run_id`, même en mode `sync`. PNeX ne l'annule pas.

### 3.6 Cycle d'un run

```mermaid
stateDiagram-v2
  [*] --> queued
  queued --> running
  running --> waiting_human : étape humaine
  waiting_human --> running : acceptée
  waiting_human --> failed : rejetée ou expirée
  running --> succeeded
  running --> failed
  queued --> cancelled
  running --> cancelled
```

**Attente.** Un nœud `object_upsert` ou `link_upsert` d'un run peut faire une proposition : option `propose`, ou transition à approbation. Le run passe alors en `waiting_human`. Les nœuds suivants du même passage n'agissent plus, car le run n'est plus vivant. En `waiting_human`, le run donne l'id de la proposition, son `assignee_kind` et son `due_at`. Il ne dit jamais qui décide.

**Reprise.** La proposition acceptée fait l'écriture. Puis le même message revient à `api_in` dans les 15 s, avec le même `msg.run_id` et `msg.decision` (`proposal_id`, `status`, `reason`). Le flow doit aiguiller sur `msg.decision` : ce message saute le nœud d'écriture, sinon il propose de nouveau. Une proposition rejetée ou expirée fait échouer le run (`proposal rejected`, `proposal expired`). Une proposition déjà acceptée par une règle fait reprendre le run tout de suite. Un run qui demande un changement déjà proposé attend cette proposition. Si une personne l'a déjà rejetée, le run échoue tout de suite.

**Suivi.** L'appelant lit la suite par `GET /runs/{id}`, ou en direct par le flux SSE `GET /runs/{id}/events`. Le flux envoie un évènement `run` à chaque changement d'état. Il se ferme quand le run est fini, ou après 10 minutes.

**Callback.** L'appelant peut donner l'en-tête `Callback-Url` à l'appel. PNeX y envoie le run à chaque état qu'il n'a pas encore envoyé : `waiting_human`, puis l'état final. Le corps est celui de `GET /runs/{id}`. Ces règles s'appliquent :

- L'adresse est en `http` ou `https`, sans identifiants, de 2048 caractères au plus. Sinon, l'appel répond `422` sur `header.callback-url`.
- La garde de sortie (R8) vérifie l'adresse à l'appel, puis à chaque essai.
- La signature est dans `x-pnex-signature` : `sha256=<hex>`, HMAC-SHA256 de `<x-pnex-timestamp>.<corps>`. C'est la forme des webhooks de notification.
- La clé est propre à chaque flow exposé. Le premier déploiement la crée dans le coffre de l'org et la montre une fois. Un admin la renouvelle dans l'inspecteur de `api_in` (`flows:expose`). L'ancienne clé cesse tout de suite.
- Un échec réessaie 8 fois au plus, après 30 s, puis un délai qui double. Une adresse refusée par la garde ne réessaie pas. Le compte repart à zéro à chaque nouvel état du run.
- Un passage envoie 100 callbacks au plus, dont 20 par org. Une adresse lente ne retarde donc pas les autres orgs.

**Conservation.** PNeX garde un run fini 90 jours, avec ses entrées et sa réponse, puis le supprime (choix de Shan, 2026-12-23). L'effacement d'une personne supprime aussi les runs qui la nomment.

### 3.7 Kits FDE

Un kit livre un cas d'usage complet. Il peut contenir :

- des types d'ontologie, ou des extensions de types communs
- des pipelines, des flows, des déclencheurs et des transitions
- des expositions et des écrans d'application
- des compétences et des prompts
- des fixtures et des tests.

Le format, les slots, les besoins et les paramètres sont ceux de `hub.md` : un dossier de manifestes YAML avec un `kit.yaml` (D1514). Les expositions d'un kit forment son interface publique. Un kit ne dépend pas d'un autre kit. Il dépend seulement de l'ontologie commune et d'une plage de versions de PNeX.

**Ontologie commune.** Les types candidats sont : Organisation, Personne, Équipe, Site, Actif, Article, Commande, Facture, Paiement, Ticket, Document, Contrat. Un client les étend sans les casser. Un type entre dans le pack commun seulement si trois kits en ont besoin (D1431). Avant, un kit nomme les packs qui portent ses types : `investigation` (organisation, personne), `maintenance` (site), `crm` (facture), `contracts` (contrat). Aucun type n'est déplacé (D1515).

**Catalogue.** Chaque kit déclare son secteur, son processus, ses connecteurs requis, sa maturité (`draft`, `deployed`, `verified`) et sa plage de versions de PNeX. Le catalogue ajoute le nombre d'installations. Il cherche sur ces champs et signale les doublons probables. Les kits payants (D562) sont dans le même catalogue, avec une marque et un filtre.

**Retour vers le noyau.** Ce que trois kits refont devient un type commun, un nœud natif ou un kit officiel.

### 3.8 Connecteurs vérifiés

`connectors/inventory.csv` liste 1 862 services. 23 services auto-hébergeables sont vérifiés (2026-12-28). Les outils courants en font partie : Zulip et Mattermost pour la messagerie, Nextcloud pour la suite bureautique, Dolibarr et Odoo pour l'ERP et la comptabilité, Invoice Ninja pour la facturation, EspoCRM pour le CRM, Firefly III pour les comptes bancaires de l'organisation. Leurs piles sont dans `connectors/`, et la CI les joue. Un flux bancaire en direct demande le bac à sable d'un agrégateur : il n'est pas vérifié. Chaque connecteur doit passer la preuve contre un vrai serveur (`connector-catalog.md` §3.5), en lecture et en écriture. Une écriture vers une source externe passe par D563 (D1327).

### 3.9 Petite et grande organisation

| | Petite organisation | Grande organisation |
|---|---|---|
| **Déploiement** | SaaS, en un clic | Auto-hébergé |
| **Création** | « Décris ta tâche » : un agent génère le kit, dépose une proposition, une personne valide | FDE, kits et taps privés |
| **Identité** | Comptes locaux, OIDC | SSO SAML, provisioning SCIM |
| **Cycle de vie** | Une seule instance | Promotion de dev vers prod par les branches (D556) |
| **Audit** | Dans PNeX | Export vers le SIEM du client |

### 3.10 Travail d'un FDE chez un client

L'accès du FDE est tracé et limité dans le temps. Il développe sur des données pseudonymisées (D805). Chaque client a son tap privé. Le code d'un client ne passe chez un autre que par une publication explicite.

### 3.11 Processus de l'ordre de travail

Le pack Maintenance livre le premier processus complet (choix de Shan, 2026-12-21).

```mermaid
stateDiagram-v2
  [*] --> requested
  [*] --> planned
  [*] --> in_progress
  [*] --> done : saisie après coup
  requested --> planned : agent
  requested --> in_progress
  planned --> in_progress
  in_progress --> on_hold
  on_hold --> in_progress
  in_progress --> done
  done --> in_progress : admin
  requested --> cancelled
  planned --> cancelled
  on_hold --> cancelled
```

- Un agent planifie, ou une personne à sa place. L'org règle qui décide (D1412). Sans réglage, une personne accepte. L'échéance (`due_on`) est obligatoire.
- Une personne fait toutes les autres transitions. Une machine reçoit `ontology-transition-performer`.
- Un ordre terminé porte un compte rendu (`report`) et une date de fin (`done_on`). Cela vaut aussi à la création.
- Une création accepte tout auteur : un flow, une règle ou un import crée un ordre demandé, planifié, en cours ou terminé.
- Un ordre est en retard après 48 h dans `requested` et après 7 jours dans `on_hold`. L'org peut changer ces délais.
- Toute autre transition répond `ontology-transition-refused`. Un ordre déjà enregistré garde son état.

Limite : un ordre rouvert garde sa date de sortie des pièces. Le flow des pièces sorties ne traite donc pas une pièce ajoutée après la réouverture. Une personne ajoute alors le mouvement de stock.

### 3.12 « Décris ta tâche »

Dans l'interface, la page Kits porte le cadre « Décrivez votre tâche ». Une personne décrit sa tâche en quelques phrases. L'assistant de l'org écrit les manifestes qui la font. Il dépose une demande dans « À valider ». Une personne lit les différences, puis accepte ou refuse (D1436, D1583).

```mermaid
sequenceDiagram
  actor P as Personne
  participant K as Page Kits
  participant A as Assistant de l'org
  participant S as Serveur
  actor D as Qui décide
  P->>K: Décris ta tâche
  K->>A: ouvre la conversation avec le texte
  A->>S: lit les packs, les types, les objets
  A->>S: propose_manifests(documents, missing)
  S->>S: compare avec les droits de P
  S-->>D: une demande dans « À valider »
  D->>S: accepte, avec ses droits
  S->>S: écrit les objets, ne déploie aucun flow
```

- L'assistant emploie le modèle de l'org (D119). Sans modèle réglé, l'assistant ne s'ouvre pas.
- Les différences se calculent avec les droits de lecture de la personne qui décrit la tâche.
- Une personne décide toujours : pas d'accord automatique, pas d'agent validateur (D1584). Elle écrit avec ses propres droits, comme pour une demande d'un compte de service (D1355).
- L'assistant écrit seulement des objets de processus : flow, fonction, règle, requête nommée, tableau de bord, graphique, carnet, pipeline, processus, modèle de notification, règle de détection, ensemble d'objets (D1585). Un type, un accès, un secret, un connecteur ou un objet physique se refuse avec `manifest-kind-refused`.
- Il bâtit seulement sur les packs installés. Un type ou un connecteur qui manque va dans `missing`. La demande le montre, et l'assistant ne l'écrit pas (D1586).
- L'assistant lit un objet de l'org en YAML avec l'outil `get_manifest`, avec les droits de la personne. Il lit les sortes qu'il écrit, plus les connecteurs.
- La personne ne retouche pas une demande. Elle la refuse avec son motif, puis l'assistant propose de nouveau. Le texte de l'IA et le motif restent (D1135).
- Une demande acceptée s'exporte ensuite en kit avec `pnex kit export` (`hub.md` §3.2).

## 4. Exigences

1. Un run accepté (`202`) et un événement de déclencheur ne doivent jamais se perdre (D1294).
2. La même `Idempotency-Key` pendant 24 h doit rendre le même `run_id`.
3. Une entrée hors schéma doit répondre `422` sans créer de run.
4. Aucun chemin (API, MCP, déclencheur, agent) ne doit contourner la porte D563.
5. Une lecture derrière une exposition doit appliquer les droits et les marquages de l'appelant (D801).
6. Chaque transition, run et décision doit avoir une trace : qui, quoi, preuves, version du flow et de la compétence.
7. Le quota et la consommation doivent se compter par appelant et par kit (D1100 étendue).
8. Un contenu au-delà du seuil doit passer par S3 (D1339).
9. Un kit doit refuser de s'installer sur une version de PNeX hors de sa plage.
10. La CI des taps doit rejouer les tests de chaque kit à chaque release de PNeX.
11. Un kit ne doit contenir ni ID local, ni secret, ni nom de client.
12. Le serveur doit refuser d'exposer un flow à action physique avant OP10, par l'API comme par MCP.
13. Un callback doit passer la garde de sortie (R8, `security.md`), car l'appelant choisit son adresse.

## 5. Décisions

Statut : proposées le 2026-12-19. D1411 à D1414 et D1480 à D1483 sont codées. L'état des autres suit leur lot (§7). Les réponses de Shan (§5.1) les précisent. La colonne « Demande » garde le numéro d'origine.

| Décision | Demande | Contenu |
|---|---|---|
| **D1411** | BA1 | L'exécutant (`by`) se déclare sur la transition, dans le pack. L'org peut nommer le seul agent ou le seul flow qui la fait. |
| **D1412** | BA2 | Le mode D563 d'une transition est un réglage de l'org. |
| **D1413** | BA3 | L'entrée dans un état est une option de `ontology_trigger` (`states`). Elle passe par `flow_events`. |
| **D1414** | BA4 | L'état écrit par un pipeline ne déclenche rien par défaut (D998). |
| **D1415** | BA5 | Une seule vue processus sert à la conception et au pilotage. |
| **D1416** | BA6 | Le flow est le seul objet exposable. Requête, modèle et agent sont des nœuds. |
| **D1417** | BA6b | L'exposition se déclare sur `api_in`, versionnée avec le flow. `api_out` donne la réponse. |
| **D1418** | BA6c | Le mapping d'appel est déclaratif, sans code. Les paramètres d'une requête restent liés. |
| **D1419** | BA6d | Un nœud agent a un périmètre d'ontologie (types, actions). Tout ce qui en sort est refusé et tracé. |
| **D1420** | BA6e | Un nouveau besoin fait évoluer un nœud, jamais un second mécanisme d'exposition. |
| **D1421** | BA6f | Les raccourcis « Exposer cette requête », « ce modèle », « cet agent » créent un flow minimal. |
| **D1422** | BA6g | `run_as` se déclare sur `api_in` : `caller` par défaut, ou un compte de service dédié, créé par un admin. |
| **D1423** | BA7 | Il y a trois modes d'appel. `auto` est le défaut. |
| **D1424** | BA8 | `waiting_human` fait partie du contrat public. |
| **D1425** | BA9 | Le callback est signé. Seul l'appelant fixe sa cible. |
| **D1426** | BA10 | Il n'y a pas de route anonyme. |
| **D1427** | BA11 | MCP sert les mêmes expositions, avec les mêmes schémas et les mêmes droits (`api.md` D1526). |
| **D1428** | BA12 | Un changement de schéma incompatible crée une nouvelle version de route. |
| **D1429** | BA13 | Le kit est l'unité de livraison d'un cas d'usage. |
| **D1430** | BA14 | Les expositions d'un kit forment son interface publique. |
| **D1431** | BA15 | L'ontologie commune reste courte, selon la règle des trois kits. |
| **D1432** | BA16 | Chaque client a son tap privé. |
| **D1433** | BA17 | La maturité d'un kit est `draft`, `deployed` ou `verified`. |
| **D1434** | BA18 | Un connecteur compte seulement s'il est vérifié. |
| **D1435** | BA19 | SSO SAML et SCIM ouvrent l'entrée des grands comptes. |
| **D1436** | BA20 | « Décris ta tâche » produit une proposition, jamais un déploiement direct. |
| **D1583** | BA20 | « Décris ta tâche » passe par l'assistant de l'org, depuis la page Kits ou sa conversation. L'outil `propose_manifests` dépose une demande `manifest_apply` (Shan, 2026-12-28). |
| **D1584** | BA20 | Une demande écrite par l'assistant se décide toujours par une personne, avec ses droits. Ni accord automatique ni agent validateur. |
| **D1585** | BA20 | L'assistant propose une liste fermée de sortes d'objets : les objets de processus. Types, accès, secrets, connecteurs et objets physiques restent écrits par une personne. |
| **D1586** | BA20 | L'assistant bâtit sur les packs installés. Il nomme le type ou le connecteur qui manque, et ne l'écrit pas (Shan, 2026-12-28, D1159). |
| **D1480** | — | La vue processus est une entrée du menu Automatisation (Shan, 2026-12-20). |
| **D1481** | — | Un processus est générique et s'écrit en YAML, avec les objets du système (Shan, 2026-12-20). |
| **D1482** | — | Le pack propose le délai d'un état, l'org peut le changer (Shan, 2026-12-20). |
| **D1483** | — | L'org nomme par état qui est prévenu d'un retard : un avis par entrée dans l'état, groupé (Shan, 2026-12-21). |

### 5.1 Réponses de Shan (2026-12-19)

| Question | Réponse |
|---|---|
| **Q-BA1** Attente d'une personne | `202` immédiat, même en mode `sync` |
| **Q-BA2** Flux SSE d'un run | Oui, livré avec les nœuds `api_in` et `api_out` (BA-L4) |
| **Q-BA3** Route publique sans compte | Seulement si un client réel la demande |
| **Q-BA4** Dépendance entre kits | Non |
| **Q-BA5** Premiers connecteurs | Les services auto-hébergeables |
| **Q-BA6** Kits payants | Même catalogue |
| **Q-BA7** Base externe | Table synchronisée ou source en direct, au choix de l'auteur du flow |
| **Q-BA8** Mémoire d'un agent par appelant | Non |
| **Q-BA9** Compte de service de `run_as` | Un par exposition, créé par un admin de l'org |
| **Q-BA10** `mode` dans le pack | Retiré : seule l'org règle le mode |
| **Q-BA11** Sens de `by: human` | Transition réservée à une personne. Un accord se demande par `approval` |
| **Q-BA12** Déclencheur sur état | Extension de `ontology_trigger` |
| **Q-BA13** Action physique exposée | Permise avec OP10, sous les protections de D564. Refusée avant |

## 6. Interfaces

### 6.1 Transitions avec exécutant

Le pack écrit `by`. `approval` est le champ codé de D1062. Le pack ne nomme ni agent, ni flow, ni personne : l'org les choisit (§6.4). Le délai et le rappel d'un retard sont sur l'état (D1482, D1483).

```yaml
transitions:
  - from: requested
    to: qualified
    by: agent
  - from: qualified
    to: approved
    by: human
    approval:
      - { who: { kind: role, ref: manager }, count: 1 }
  - from: approved
    to: ordered
    by: flow
```

### 6.2 Flow exposé

```yaml
nodes:
  - id: in
    kind: api_in
    route: orders/{customer_id}        # GET /api/v1/x/orders/{customer_id}
    method: get
    mode: sync
    map:
      customer_id: path.customer_id
      since: query.since | default("30d")
      limit: query.limit | max(500)
    callers: [role:portal]
    run_as: caller                     # caller | service_account:<name>
  - id: q
    kind: named_request                # D1240, bound parameters
    request: open_orders_by_customer
  - id: out
    kind: api_out
    body: { orders: payload.rows }
```

### 6.3 CLI des kits

Ces commandes complètent celles de `hub.md` §6.

| Commande | Effet |
|---|---|
| `pnex kit new` | **Codé** : crée un squelette (`hub.md` §3.9). Une description passe par l'assistant (§3.12), sans commande `pnex` |
| `pnex kit test` | **Codé** : installe le kit dans une org jetable avec ses fixtures, relit chaque objet, puis supprime l'org (D1525, `hub.md` §3.9) |
| `pnex kit publish` | **Codé** : contrôle le kit, puis le copie dans le clone d'un hub, avant la demande de fusion (`hub.md` §3.5) |
| `pnex kit export`, `pnex kit check` | **Codé** : écrit le kit d'objets de l'org, contrôle qu'il ne nomme rien d'une org (`hub.md` §3.2, §3.3) |
| `pnex kit install` | **Codé** : lie les slots (`--bind`), règle les paramètres (`--set`), puis applique les manifestes (`hub.md` §3.4) |

### 6.4 Réglages d'un processus

| Route | Permission | MCP |
|---|---|---|
| `GET /api/v1/ontology/processes`, `/{key}` | `ontology.schema:read` | exclu |
| `POST`, `PUT`, `DELETE` sur les mêmes | `ontology.schema:write`, `ontology.schema:delete` pour `DELETE`, une personne seulement | exclu |
| `GET /api/v1/ontology/processes/{key}/status` | `ontology:read` | exposé |

Le pack écrit `due_hours` à côté de `transitions`, sur la propriété.

```yaml
apiVersion: pnex.io/v1
kind: Process
metadata:
  name: purchase_request.status      # type et propriété de l'état
spec:
  decisions:
    - { from: requested, to: qualified, automatic: true, agent_id: purchase-qualifier }
    - from: approved
      to: ordered
      routing:
        approval:
          - { who: { kind: role, ref: admin } }
          - { who: { kind: role, ref: owner } }
  due_hours: { qualified: 48 }       # remplace le délai du pack
  remind:                            # prévenu une fois par objet en retard
    qualified: { kind: role, ref: admin }
```

## 7. Reste à faire

| Lot | Contenu | Dépend de |
|---|---|---|
| BA-L0 | **Codé** (2026-12-19) : D1294 | — |
| BA-L1 | **Codé** : `by` sur une transition (D1411), mode par transition en réglage de l'org (D1412) : automatique, une personne, agent validateur en première étape, chaîne. Seul agent ou seul flow d'une transition, nommé par l'org (2026-12-24). `due` et `escalate_to` sont retirés : le délai et le rappel sont sur l'état (D1482, D1483, choix de Shan du 2026-12-24) | D1062 |
| BA-L2 | **Codé** (2026-12-21) : `states` et `include_pipelines` sur `ontology_trigger` (D1413, D1414) | BA-L0 |
| BA-L3 | **Codé** (2026-12-21) : processus de l'ordre de travail dans le pack Maintenance 1.13.0 (§3.11) | BA-L1, BA-L2 |
| BA-L4 | **Codé** (2026-12-23) : nœuds `api_in` et `api_out`, table `flow_runs`, modes, `GET /runs/{id}`, `Idempotency-Key`, `422`, nœuds permis, droits de l'appelant, `waiting_human` et reprise par `api_in`, callback signé par une clé de flow, flux SSE, `run_as` par un compte de service qui propose seulement, « Exposer cette requête », contrat OpenAPI de l'org. Reste « Exposer ce modèle » et « Exposer cet agent » (BA-L4b). Limites : un run `async` sans réponse reste `running`, et les exigences 7 et 8 ne sont pas codées | BA-L0 |
| BA-L4b | **En cours** : `agent_run`, `agent_run_finished` et `text_decide` permis dans un flow exposé, droits communs à l'agent et à l'appelant, fin rendue au run (2026-12-23). Bouton « Exposer en API » d'un agent. Périmètre `types` et `actions` du nœud agent : l'outil `ask_action` dépose une proposition, qu'une personne accepte avec ses droits (2026-12-29). « Exposer ce modèle » attend DM1 (choix de Shan, 2026-12-23) | BA-L4 |
| BA-L5 | **Codé** (2026-12-20), avant BA-L2 au choix de Shan : vue processus, manifeste `Process`, délai par état (D1480–D1482), puis rappel d'un retard et objets d'un état en un clic (D1483, 2026-12-21) | BA-L1 |
| BA-L6 | **Codé** (2026-12-25) : P1 à P3 de `hub.md` : format `kit.yaml` + manifestes (D1514), `pnex kit new`, `export`, `check`, `test` (D1525), `publish`, `install`, dépôt `Pnex/hub` (D1516), page « Kits » et source du hub (D1517–D1520). Ontologie commune selon la règle des trois kits (D1515). P4 et P5 de `hub.md` sont codés (2026-12-29) | BA-L3 |
| BA-L7 | **Codé** (2026-12-24) : une opération MCP par flow exposé, attente du mode `auto` | BA-L4 |
| BA-L8 | **Fait** (2026-12-28) : Gotify, Forgejo, Grafana, Vikunja, Meilisearch, listmonk, Qdrant, Grist, Metabase, Baserow, OpenProject, authentik, Chatwoot, OpenSearch, MISP, Zulip, Nextcloud, Mattermost, Dolibarr, Odoo, Invoice Ninja, EspoCRM et Firefly III sont `verified` (`connector-catalog.md` §3.5), les outils courants (§3.8) compris. Airflow n'est pas fait et STAC reste `generated` (`connector-catalog.md` §3.5) | — |
| BA-L9 | **En cours** (2026-12-28) : SCIM par org (`iam.md` §17, D1573–D1577) livré et prouvé contre un vrai authentik (2026-12-28). Piste d'audit livrée : téléchargement, SIEM en HTTP ou syslog, bucket S3 (`governance.md` §2.6, D1579–D1582), envoi `elastic_bulk` prouvé contre un vrai OpenSearch (2026-12-28). SAML attend : OIDC suffit pour le moment | — |
| BA-L10 | **En cours** (2026-12-28) : « Décris ta tâche » (§3.12, D1583–D1586) | BA-L6 |

Une personne peut faire à la main une transition `by: agent` ou `by: flow` (choix de Shan, 2026-12-20). L'historique garde qui l'a faite.
