# Surveillance par abonnement : flux live, deux horizons, absence (D1391–D1401)

| | |
|---|---|
| **Statut** | SV1 (D1394), SV3 (D1395) et le crate d'agrégation `pnex-aggregate` (D1392) codés le 2026-12-19. SV0 est mesuré : la cible est tenue. SV2a (Kafka, l'outpost, la Table et les métriques) est codé le même jour. SV1 couvre les séries et les appareils. SV1b (pipeline bloqué), SV2b (`table_consumer`) et SV2c (webhook, JetStream) sont codés le 2026-12-20. SV2e (RabbitMQ, D1591), SV2f (MQTT, D1592), SV2g (Kinesis et SQS, D1593), SV2h (Pub/Sub, D1594), SV2i (AMQP 1.0, D1595) et SV2j (Pulsar, D1596) sont codés le 2026-12-30. Le reste est proposé. Shan a tranché toutes les questions sauf Q-SV2 le même jour. |
| **Numérotation** | D1391–D1401, lots SV0–SV6, questions Q-SV1–Q-SV9. |
| **Repose sur** | `it-operations.md` (D1001, D1002, D1012, D1018), `flow-engine.md` (§3.12, D1294), `runtime.md` (D1128), `connectors.md` (D795), `pipeline-observation.md` (D1078), `notebooks.md` (NB2), `vision.md` §3.10, `cases.md` (K30), `analysis.md` (D829, D830) |

## 1. Résumé

PNeX ne devient pas un SIEM (D1012). Il s'abonne au flux live d'un client, agrège les événements en séries par entité et garde seulement ces séries (D1001). Il surveille chaque série sur deux horizons : une normale apprise sur l'historique, et une rupture récente. Une série qui se tait est une alerte en soi. Une détection devient une proposition dans un dossier d'enquête, qu'une personne retient ou rejette.

Le même mécanisme sert à la sécurité d'un cloud, aux pompes d'un industriel et aux prix d'un marché.

## 2. Concepts

| Terme | Définition |
|---|---|
| **Broker** | Serveur de messages du client : Kafka, NATS JetStream, RabbitMQ, MQTT, Amazon Kinesis, SQS, Google Pub/Sub, Azure Service Bus, ActiveMQ ou Apache Pulsar. |
| **Stream RabbitMQ** | Journal que RabbitMQ garde. Une lecture n'y retire rien. |
| **File RabbitMQ** | Liste d'événements en attente. Un événement confirmé quitte la file. |
| **Abonnement** | Lecture continue d'un sujet d'un broker. PNeX valide sa position seulement après l'écriture du résultat. |
| **Série d'entité** | Compte ou somme par entité et par pas de temps. Exemple : échecs de connexion par compte et par minute. |
| **Court terme** | Nœud `anomaly` sur la fenêtre récente de la série. Il voit les ruptures brutales. |
| **Normale apprise** | Modèle entraîné dans un carnet sur l'historique, par entité et par heure de la semaine. Il voit les dérives lentes. |
| **Absence** | Aucun point d'une série depuis N minutes. |

```mermaid
---
config:
  layout: elk
---
flowchart LR
  B[(Broker du client)] -->|abonnement| A[Agrégation par entité]
  A --> S[(Séries)]
  S --> C[Court terme]
  S --> N[Normale apprise]
  S --> R[Règle d'absence]
  C & N & R --> P[Proposition]
  P --> D[Dossier d'enquête]
  D -->|retenu ou rejeté| N
  H[(Historique du client)] -->|pipeline| T[(Table)]
  T -->|carnet| N
```

## 3. Fonctionnement

### 3.1 Règle d'absence (SV1)

Une règle (D829) a un troisième genre : `silence`. Toutes les 5 minutes, le passage cherche un point de la série sur les `silent_minutes` dernières minutes. Sans point, la règle se déclenche. Elle se déclenche une seule fois tant que la série reste muette. Le retour d'un point termine le déclenchement.

- **Appareil** : sans mesure, la règle surveille le dernier contact de l'appareil (`device_liveness`).
- **Série jamais reçue** : elle compte comme une absence. Une faute de frappe dans un nom se voit donc au premier passage.
- **Panne du stockage des séries** : la règle garde son état et n'envoie rien.
- **Rejeu** : il donne l'instant exact de chaque absence d'une série. PNeX ne garde pas les contacts passés d'un appareil, donc ce rejeu répond `complete: false`.

**Pipeline bloqué (SV1b)** : ses runs finissent bien, mais il ne lit plus rien depuis une heure et des éléments attendent. PNeX prévient l'org une fois par blocage. Un pipeline en pause, en cours ou retenu par un autre ne déclenche rien.

### 3.2 Entrée des événements (SV2)

Les SIEM et les stores de logs n'offrent pas d'abonnement avec reprise. PNeX accepte donc trois modes, par ordre de préférence :

| Mode | Sources | Dans PNeX |
|---|---|---|
| **Broker en amont** | Kafka, JetStream, RabbitMQ, MQTT, Kinesis, SQS, Pub/Sub, Service Bus, ActiveMQ ou Pulsar, placé par le client avant son SIEM | Outpost, cible `kafka` (SV2a), `nats` (SV2c), `rabbitmq` (SV2e), `mqtt` (SV2f), `kinesis` ou `sqs` (SV2g), `pubsub` (SV2h), `amqp` (SV2i), `pulsar` (SV2j) de sa politique |
| **Envoi par la source** | SIEM ou store de logs qui sait envoyer ses événements ou ses alertes par HTTP | Connecteur `webhook` et sa boîte `connector_inbox` (D795), ou agrégation à la réception (D1393) |
| **Lecture avec curseur** | SIEM ou store de logs interrogeable par une API, historique | Proposé : D1002, lot IT1 d'`it-operations.md` |

Les trois modes passent par la même agrégation.

- L'outpost lit le broker et agrège chez le client. Les événements bruts ne quittent pas le client. Seules les séries partent vers PNeX.
- Un flow ne lit jamais le broker : le runtime interdit les nœuds socket (`node_types.rs`, SEC-1).
- Avec Kafka, l'outpost valide la position après l'écriture des séries dans PNeX. Un crash rejoue des événements et n'en perd aucun.
- Un rejeu ne doit pas compter un événement deux fois. L'agrégation est donc idempotente par entité et par pas.
- L'agrégation est déclarée (groupement, pas, mesure). Elle n'est pas un script. Un crate Rust la calcule sur des fenêtres fixes : compte, somme, minimum, maximum.
- PNeX écrit chaque série à deux endroits. Les métriques servent au live, aux règles et aux tableaux de bord. La Table sert à l'entraînement et au SQL. Elle fait foi : un point que les métriques refusent ne repart pas.

```mermaid
sequenceDiagram
  participant K as Kafka du client
  participant O as Outpost
  participant P as PNeX
  participant T as Table
  O->>P: annonce l'abonnement (colonnes seulement)
  Note over P: une personne choisit la Table
  K->>O: événements
  O->>O: additionne par entité et par pas
  O->>P: un pas fini
  P->>T: lignes et position, en une transaction
  P->>P: métriques, avec un identifiant
  P-->>O: gardé
  O->>K: valide la position
```

- **Table choisie par une personne** : l'outpost annonce le nom, les colonnes, le pas et le plafond de l'abonnement. Il n'annonce ni le sujet, ni les champs des événements. Sans Table, le pas reste chez l'outpost, qui le propose de nouveau toutes les 10 secondes.
- **Une seule fois** : la transaction qui ajoute les lignes avance aussi `kept_until`. Un pas renvoyé est donc ignoré.
- **Noms** : la Table garde les noms, sous ses marquages et ses effacements. Les métriques portent un identifiant dérivé par HMAC, avec une clé propre à l'org. La colonne `series` de la Table relie les deux.
- **Premier démarrage** : `from: now` saute le pas en cours, qui serait incomplet. `from: beginning` lit tout ce que la source garde.
- **Trou dans la source** : si la source a purgé des événements non lus, l'outpost écrit `events_lost` dans son journal. Kafka donne leur nombre. JetStream ne le donne pas.

**JetStream.** L'outpost n'écrit rien dans NATS, donc un compte en lecture suffit. PNeX garde la position (`kept_until`).

```mermaid
sequenceDiagram
  participant N as JetStream du client
  participant O as Outpost
  participant P as PNeX
  O->>P: où reprendre ?
  P-->>O: début du premier pas non gardé
  O->>N: événements reçus depuis cet instant, moins 60 s
  N->>O: événements
  O->>N: dernier événement du flux ?
  O->>P: un pas fini
```

- **Reprise** : l'outpost saute les événements des pas déjà gardés. La marge couvre l'écart des horloges et un pas.
- **Flux inactif** : un pas se ferme sans événement plus récent, si l'outpost a lu le dernier événement du flux. Une coupure du réseau ne ferme donc aucun pas.
- **Compte** : un nom et un mot de passe, sous TLS. Les fichiers `.creds` attendent une version de `nkeys` sans RUSTSEC-2026-0620.
- **Événement reçu avant sa date** : au-delà de la marge, une reprise ne le relit pas.

**RabbitMQ (SV2e, D1591).** Un abonnement lit un stream ou une file. Un stream se relit par date, comme JetStream. Une file donne chaque événement une seule fois : l'outpost confirme donc un événement après l'écriture de son pas.

```mermaid
sequenceDiagram
  participant E as Exchange du client
  participant F as File dédiée
  participant O as Outpost
  participant P as PNeX
  E->>F: copie des événements
  F->>O: événements, non confirmés
  O->>P: un pas fini
  P-->>O: gardé
  O->>F: confirme les événements du pas
  Note over F,O: une coupure rend les événements non confirmés
```

- **File dédiée** : le client crée une file pour l'outpost et la lie à son exchange. La politique la déclare avec `queue: true`.
- **Danger :** ne déclarez jamais la file d'une application. L'outpost retire les événements qu'il lit, donc l'application les perd.
- **Deux contrôles** : l'outpost refuse une file que la politique déclare comme un stream. Il refuse aussi une file qu'un autre programme lit déjà.
- **Attention :** la file grossit chez le client quand l'outpost est arrêté. Le client doit fixer sa taille maximale.
- **Attention :** une file `quorum` retire un événement après 20 livraisons, par défaut depuis RabbitMQ 4.0. Le client doit surveiller les coupures répétées.
- **Limites d'une file** : `step_secs` et `grace_secs` font 600 secondes au plus ensemble, car RabbitMQ reprend un événement non confirmé après 30 minutes. Les pas ouverts contiennent 1 million d'événements au plus. Au-delà, l'abonnement échoue avec sa raison, et le client doit choisir un stream.
- **Super stream** : l'outpost ne le lit pas en une fois. Chaque partition demande son abonnement.

**MQTT (SV2f, D1592).** Un broker MQTT ne garde pas d'historique. Il limite aussi les événements non confirmés, souvent à 20. L'outpost confirme donc un événement dès sa lecture.

- **Attention :** une coupure ou un redémarrage de l'outpost laisse un trou dans les séries. Les pas touchés manquent, et l'outpost écrit `events_lost` dans son journal. Un pas présent est toujours complet.
- **Sans perte** : si le client ne tolère aucun trou, il doit relier son broker MQTT à Kafka, JetStream ou RabbitMQ.
- **PNeX absent** : l'outpost garde 200 000 événements ou 64 Mio en avance. Au-delà, il coupe la ligne, car un broker jette en silence ce qu'un lecteur lent ne prend pas.
- **Flux inactif** : un pas se ferme quand un `PINGREQ` revient du broker. Une ligne coupée ne ferme donc aucun pas.
- **Valeur retenue** : l'outpost ignore les messages `retain`, car ils montrent un événement ancien.
- **Contenu** : le message doit être un objet JSON avec sa date, comme pour les autres sources. Une valeur seule (`21.5`) et le nom du sujet ne sont pas lus.
- **Protocole** : MQTT 3.1.1 sur TCP ou TLS. MQTT sur WebSocket n'est pas pris en charge.

**Amazon Kinesis et SQS (SV2g, D1593).** Kinesis se relit par date, comme JetStream. SQS est une file, comme celle de RabbitMQ : la politique la déclare avec `queue: true`, et l'outpost la vide.

- **Partitions de Kinesis** : l'outpost fusionne les événements de toutes les partitions par heure d'arrivée. Une partition en retard retient les autres, donc aucun de ses événements n'arrive après la fin de son pas. L'outpost suit aussi une division ou une fusion de partitions.
- **Reprise de SQS** : SQS rend un événement non supprimé après un délai. L'outpost attend donc deux pas, deux `grace_secs` et 10 secondes avant de relire la file.
- **Ordre de SQS** : une file standard ne garantit pas l'ordre. L'outpost ne ferme donc aucun pas tant qu'il lit un arriéré, c'est-à-dire des événements envoyés depuis plus de 5 secondes. Ensuite, un pas se ferme 5 secondes plus tard qu'avec Kinesis.
- **Attention :** un événement qui arrive encore plus tard ne compte pas. Le client doit alors augmenter `grace_secs`.
- **File FIFO refusée** : SQS ne donne plus rien d'un groupe dont les événements attendent la fin de leur pas.
- **Limites de SQS** : `step_secs` et `grace_secs` font 600 secondes au plus ensemble. L'outpost garde 100 000 événements non supprimés au plus, car SQS s'arrête à 120 000. Cette limite compte aussi l'arriéré : après un arrêt qui laisse plus d'événements, l'abonnement reste en erreur et le client doit vider la file. Pour un gros volume, le client doit choisir Kinesis.
- **SNS** : l'abonnement SNS vers SQS doit activer la livraison brute (`RawMessageDelivery`). Sinon l'événement arrive dans une enveloppe, et ses champs sont introuvables.
- **Compte** : une clé d'accès et son secret, dans deux fichiers. Droits Kinesis : `ListShards`, `GetShardIterator`, `GetRecords`, `DescribeStreamSummary`. Droits SQS : `GetQueueUrl`, `ReceiveMessage`, `DeleteMessage`, `GetQueueAttributes`.

**Google Pub/Sub (SV2h, D1594).** `topic` est le nom d'un abonnement Pub/Sub créé pour l'outpost. L'outpost le vide, comme une file SQS : même reprise, même règle d'ordre, et `queue: true` est obligatoire.

- **Limites** : `step_secs` et `grace_secs` font 295 secondes au plus ensemble, car Google attend une réponse 10 minutes au plus. L'outpost garde 1 000 000 d'événements sans réponse au plus, arriéré compris.
- **Ordre refusé** : l'outpost refuse un abonnement Pub/Sub avec l'ordre activé, car Google ne donne plus rien d'une clé dont les événements attendent.
- **Source au repos** : Google ne dit pas combien d'événements restent. L'outpost ferme un pas sans nouvel événement quand ses demandes restent 3 secondes sans réponse et qu'un autre appel réussit.
- **Compte** : la clé JSON d'un compte de service, dans un fichier, avec le rôle `roles/pubsub.subscriber` et le droit `pubsub.subscriptions.get` sur cet abonnement.

**Broker AMQP 1.0 (SV2i, D1595).** La cible `amqp` couvre Azure Service Bus, ActiveMQ et tout broker de ce protocole. La cible `rabbitmq` garde son protocole propre (AMQP 0.9.1). `topic` est une file, ou `<sujet>/Subscriptions/<abonnement>` sur Service Bus. L'outpost la vide, donc `queue: true` est obligatoire.

- **Verrou de Service Bus** : Service Bus cache un événement lu pendant la durée de verrouillage de la file. `lock_secs` doit être égal à cette durée. L'outpost attend `lock_secs` après une coupure, puis il relit la file.
- **Attention :** si `lock_secs` est plus petit que la durée réelle, les pas qui suivent une coupure sont incomplets. La politique refuse une adresse Service Bus sans `lock_secs`.
- **Pas courts sur Service Bus** : deux pas, deux `grace_secs` et 10 secondes doivent tenir dans le verrou. Avec le verrou le plus long (300 secondes), `step_secs` et `grace_secs` font 145 secondes au plus ensemble.
- **Fin de l'arriéré sur Service Bus** : Service Bus se tait quand il limite le débit, et il rend dans le désordre les événements dont le verrou a expiré. L'outpost lui demande donc la liste des événements restants (`peek`). Il ne ferme aucun pas tant qu'un événement de la liste n'est pas lu.
- **File partitionnée refusée** : chaque partition a ses propres numéros et son propre ordre.
- **Attention :** si l'arriéré est plus long à lire que le verrou, Service Bus rend plusieurs fois les mêmes événements. Au-delà de `MaxDeliveryCount`, il les place dans sa file des messages rejetés. Le client doit donner une valeur haute à ce réglage.
- **Horloge** : l'outpost compare la date d'envoi de Service Bus à sa propre horloge. Si l'écart dépasse 5 secondes, les pas ne se ferment plus tant que des événements arrivent. L'hôte doit donc suivre un serveur de temps.
- **ActiveMQ** : le broker rend les événements dès la coupure, donc `lock_secs` reste à 0. ActiveMQ peut créer une file absente : un nom faux donne une file vide, sans erreur.
- **Compte Service Bus** : `username` est le nom d'une clé d'accès partagé avec le droit d'écoute, et `password_file` contient la clé.

**Azure Event Hubs.** Event Hubs parle le protocole de Kafka : la cible est `kafka`, sur le port 9093, avec le mécanisme `PLAIN`. `username` vaut `$ConnectionString`, et `password_file` contient la chaîne de connexion. Cette voie est essayée sur l'émulateur de Microsoft, avec une coupure.

**Apache Pulsar (SV2j, D1596).** L'outpost lit le sujet avec son propre abonnement Pulsar, `pnex-outpost-<environnement>-<abonnement>`. Pulsar garde un événement pour cet abonnement tant que l'outpost n'a pas répondu. Les autres lecteurs du sujet gardent tous leurs événements, donc `queue` ne sert pas.

- **Réponse par groupe** : un producteur envoie souvent les événements par groupes, et Pulsar prend la réponse à un événement pour la réponse au groupe entier. L'outpost répond donc quand le serveur a gardé les pas de tous les événements du groupe.
- **Un seul lecteur** : l'abonnement est exclusif. Un deuxième outpost avec le même nom est refusé.
- **Sujet partitionné** : l'outpost lit toutes les partitions. Il ne ferme aucun pas avant la fin de l'arriéré.
- **Attention :** la durée de vie des messages (TTL) de Pulsar supprime aussi les événements non lus. Elle doit dépasser le plus long arrêt prévu, sinon les pas concernés sont incomplets sans avertissement.
- **Compte** : `token_file` contient un jeton JWT avec le droit de consommer le sujet. Avec TLS, l'outpost accepte les autorités publiques, et celle de `ca_file`.

**Webhook d'événements (SV2c).** Une personne choisit, dans le formulaire du connecteur `webhook`, d'additionner les événements. Sans ce choix, la boîte `connector_inbox` garde les appels (D795).

```mermaid
sequenceDiagram
  participant S as Source
  participant P as Serveur
  participant D as Sommes ouvertes
  participant T as Table
  S->>P: appel signé (un événement, une liste, ou un par ligne)
  P->>D: ajouter les sommes du pas et de l'entité
  P-->>S: 202, le corps est jeté
  loop toutes les 5 s
    P->>D: fermer les pas finis
    P->>T: écrire les lignes du pas, une seule fois
    P->>P: écrire les points des métriques
  end
```

- **Même suite que l'outpost** : la même table des abonnements, le même format de Table, le même identifiant dans les métriques.
- **Appel répété** : le serveur garde l'empreinte de chaque appel tant qu'un de ses pas est ouvert. Le même appel compte donc une fois.
- **Crash** : les sommes ouvertes vivent dans PostgreSQL, sans aucun événement. Un redémarrage ne perd rien de ce qui a reçu `202`.
- **Retardataires** : un pas attend `grace_secs` après sa fin. Un événement plus tardif ne compte pas.
- **Premier démarrage** : les séries commencent au pas suivant. Changer un champ ou une mesure repart aussi au pas suivant.
- **Table absente ou en refus** : le serveur répond `503 hook-inbox-full` si la Table a disparu, ou si elle refuse un pas depuis une heure. La source garde alors ses événements.
- **Champs introuvables** : si aucun événement n'a les champs attendus, la source reçoit `400 hook-events-unreadable`. Le connecteur affiche la même raison.
- **Débit** : les appels d'un même webhook s'ajoutent l'un après l'autre, et le limiteur commun accepte 600 appels par minute et par adresse. La source doit donc grouper ses événements, 1 Mio par appel au plus. Pour 100 000 événements par seconde, la voie est l'outpost.
- **Signature** : chaque appel porte une signature HMAC. Il reste à vérifier que les SIEM visés savent signer.

### 3.3 Deux horizons (SV3, SV4, SV5)

- **Démarrage à chaud (SV3)** : `anomaly` et `forecast` acceptent une liste de lignes `{topic, at, value}` comme historique. Les lignes entrent avant les points live, sans score ni sortie. Un historique déjà reçu ne change rien. Au déploiement, un nœud `inject` déclenche un nœud `named_request`, qui lit la Table (D1240) et donne la liste. Une question rend 500 séries et 1 Mio au plus. Au-delà, le flow pose plusieurs questions.
- **Plafond de séries (SV3)** : il dépend de la fenêtre. Un nœud suit 10 000 séries avec une fenêtre de 200 points, et 419 avec 5 000 points.
- **Normale apprise (SV4)** : un carnet entraîne la normale par entité, sur une version de Table. L'entraînement exclut les incidents connus. L'algorithme est non supervisé. `linfa` 0.9 n'a pas de forêt d'isolation : il faut l'ajouter.
- **Détection (SV5)** : le nœud `case_detection` se branche après `anomaly`. Il porte le nom « Signaler dans un dossier ». Il dépose une proposition `case_event` (D1399).
- **Score combiné (après SV4)** : le flow compare chaque point aux deux horizons. Le score combine la rupture récente et l'écart à la normale. Le seuil par défaut est haut. L'org le règle, et le rejeu montre l'effet sur le passé. Les décisions humaines servent au réglage des seuils et au prochain entraînement.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  A[anomaly] -->|valeur anormale, début| N[case_detection]
  N --> O{Objet connu ?}
  O -->|oui| E{Dossiers ouverts<br/>avec l'objet ?}
  O -->|non| W[Proposer un<br/>nouveau dossier]
  E -->|oui| P[Proposer dans<br/>chaque dossier]
  E -->|non| W
  P & W --> H[Une personne décide]
```

- **Épisode** : il commence à la première valeur anormale et finit à la valeur normale suivante. `anomaly` donne son début dans `since`. Ce début vit dans Valkey avec la série, donc un redémarrage ne crée pas un autre épisode.
- **Une proposition par épisode** : le serveur reconnaît un épisode au nœud, au nom de l'entité et au début. Le rejet d'un épisode ne touche pas le suivant.
- **Objet** : `msg.topic` porte une propriété unique du type, ou l'identifiant de l'objet dans un système externe. La proposition montre l'objet par son lien, jamais par ce nom, qui peut être une propriété masquée. Un nom inconnu donne aussi une proposition, et son titre montre ce nom.
- **Nouveau dossier** : accepter ouvre le dossier et y écrit l'événement, dans une seule transaction. Ce dossier n'a pas encore de base légale, donc une personne n'y entre pas (K38). La note de l'événement garde sa référence.
- **Deux détecteurs** : deux nœuds `anomaly` qui suivent la même entité donnent deux débuts, donc deux propositions.

### 3.4 Ce que le code permet déjà

| Besoin | Existe | Manque |
|---|---|---|
| Court terme | `anomaly` (z robuste, bande de prévision, rupture), `forecast` (ETS, linéaire) | Plafonds : 10 000 séries par nœud, 5 000 points par série |
| Fenêtres persistées | Valkey, 30 jours (`series.rs`) | — |
| Règles | Seuil sur une série ou filtre d'objets, absence (D1394), passage de 5 minutes, rejeu (D830) | — |
| Échec de pipeline | Échec et blocage notifiés (`notified_at`, `pipeline_stalls`) | — |
| Entraînement | Carnets (NB1), registre `ml_models` | `ml.train` (NB2, bloqué par Q-NB9 et Q-NB10) |
| Enquête | Dossiers, détecteurs, propositions `case_event`, aussi depuis une série (D1399) | — |
| Abonnement | Outpost sur Kafka, JetStream, RabbitMQ, MQTT, Kinesis, SQS, Pub/Sub, AMQP 1.0 ou Pulsar, webhook (boîte ou agrégation) | Lecteur avec curseur (IT1) |
| Durabilité | Livraison au moins une fois (D1294) | — |

## 4. Exigences

1. Un crash de l'outpost pendant un abonnement ne doit perdre aucun événement confirmé par le broker, sauf avec MQTT (D1592). Le banc suit le modèle de `benches/flow-durability`.
2. PNeX ne doit garder aucun événement brut (D1001).
3. Aucun flow ne doit ouvrir de socket (SEC-1).
4. Une règle d'absence doit se déclencher 5 minutes au plus après `silent_minutes`, et une seule fois par silence.
5. Une série doit avoir une fenêtre remplie dès que le nœud a reçu son historique, même si un point live est arrivé avant (SV3).
6. Un entraînement doit garder la version de la Table, les paramètres, les métriques et la liste des incidents exclus.
7. Aucune détection ne doit entrer dans un dossier sans geste humain (K30).
8. Une proposition rejetée ne doit jamais revenir (K30). Un épisode doit donner une seule proposition par dossier.
9. Une org doit lire seulement ses propres séries. Les propriétés masquées doivent rester masquées (`redact.rs`).

## 5. Décisions

Sauf D1591 à D1596, toutes datent du 2026-12-19. D1391 à D1395 et D1399 sont codées. Shan a fixé le contenu de D1392, D1393, D1395 et D1399. Les autres sont proposées.

- **D1391** — PNeX s'abonne, il ne collecte pas. La collecte et le stockage des logs restent chez le client.
- **D1392** — L'outpost porte l'abonnement, agrège chez le client et valide la position après l'écriture (D1018). L'agrégation est un crate Rust, sans Arroyo. Le client Kafka est `rdkafka`, le client NATS est `async-nats`. Une personne choisit la Table de chaque abonnement. Un flow reçoit les lignes par `table_consumer` (D1241). Choix de Shan.
- **D1393** — PNeX garde seulement les séries agrégées, en métriques et dans une Table. Un webhook d'événements agrège à la réception et jette le corps. Les métriques portent un identifiant, jamais un nom (choix de Shan).
- **D1394** — La règle d'absence est un genre de règle (`RuleKind::Silence`), sur le passage existant.
- **D1395** — `anomaly` et `forecast` démarrent à chaud depuis une Table, par un nœud `named_request`, sans lecteur propre. Un nœud suit 10 000 séries au plus. `msg.at`, en secondes Unix, date une valeur lue dans une Table. Sans `msg.at`, la valeur porte l'heure de réception.
- **D1396** — Deux horizons : le court terme dans le flow, la normale apprise dans un carnet.
- **D1397** — La normale se calcule par entité et par heure de la semaine.
- **D1398** — L'entraînement exclut les incidents connus.
- **D1399** — Une détection donne une proposition `case_event`, jamais une action directe. Elle va dans chaque dossier ouvert qui contient l'objet. Sans un tel dossier, elle propose un nouveau dossier. Un épisode donne une seule proposition, et un rejet vaut pour cet épisode seulement (choix de Shan, 2026-12-20).
- **D1400** — PNeX garde les décisions humaines sur les propositions, pour le réglage et le réentraînement.
- **D1591** (2026-12-30) — PNeX couvre toutes les sources en flux courantes, chacune comme une cible de l'outpost (demande de Shan). RabbitMQ est la première, par `lapin`, avec ses streams et ses files. Une seule boucle (`feed.rs`) sert à toutes les sources, sauf Kafka.
- **D1592** (2026-12-30) — L'abonnement MQTT accepte un trou, jamais un compte faux. Le client MQTT est écrit dans l'outpost : `rumqttc` 0.25 impose un `rustls-webpki` avec des avis de sécurité ouverts, et son successeur est en version alpha.
- **D1593** (2026-12-30) — Kinesis et SQS passent par leur API HTTP, signée par `object_store`, sans le SDK d'AWS.
- **D1594** (2026-12-30) — Pub/Sub passe par son API HTTP, avec le jeton de `object_store`. Avec une source sans ordre (SQS, Pub/Sub), aucun pas ne se ferme avant la fin de l'arriéré.
- **D1595** (2026-12-30) — Azure Service Bus passe par une cible générique AMQP 1.0, avec `fe2o3-amqp`. Elle sert aussi ActiveMQ.
- **D1596** (2026-12-30) — Pulsar se lit avec un abonnement exclusif et durable de l'outpost, avec le crate `pulsar`. Sa compilation demande `protoc`.
- **D1401** — Les règles Sigma se compilent en SQL. Remplacée par D1453 (`detection-rules.md`) : elles s'appliquent au passage des événements.

**Hors périmètre** (D1012) : SIEM complet, stockage de logs bruts, nœuds socket dans les flows, remédiation autonome, scan réseau actif, sondes eBPF.

## 6. Interfaces

Condition d'une règle d'absence (`pnex-core/src/rules.rs`) :

| Champ | Sens |
|---|---|
| `kind` | `silence` |
| `device_id` | L'appareil surveillé, ou celui de la série |
| `metric` | La mesure surveillée. Vide : tout signe de vie de l'appareil |
| `silent_minutes` | Durée sans point avant le déclenchement, de 5 à 10 080 minutes |

Abonnement d'un outpost : la section `subscriptions` de sa politique (`deploy/outpost/policy.example.yaml`, vérifiée par un test).

| Interface | Rôle |
|---|---|
| `POST /api/v1/outpost/actions/claim`, `subscriptions` | L'outpost annonce ses abonnements |
| `PATCH /api/v1/outposts/{id}`, `tables` | Une personne choisit la Table. La lecture de l'outpost rend le même champ `tables`. Droits `outposts:manage` et `datasets:write` |
| `POST /api/v1/outpost/series` | L'outpost donne un pas fini |
| `POST /api/v1/outpost/series/start` | L'outpost demande où reprendre une source qui n'est pas Kafka |
| `POST` et `PUT /api/v1/connectors`, `webhook.series` | Une personne décrit les séries d'un webhook. Droits `connectors:write` et `datasets:write` |
| `POST /api/v1/hooks/{id}` | La source envoie ses événements |
| Table | `at`, `series`, une colonne par nom, une colonne par mesure |
| `POST /internal/flow/ontology/detection` | Le nœud `case_detection` donne un épisode |
| Métriques | `<abonnement>_<mesure>`, avec `device_id` = `series` et `environment` |

## 7. Reste à faire

| Lot | Contenu | Dépend de |
|---|---|---|
| **SV2d** | Lecteur IT1 sur la même agrégation | IT1 |
| **SV2g** | Essai de Kinesis et de SQS sur un vrai compte AWS : les émulateurs ne vérifient pas la signature | Un compte de test |
| **SV2h** | Essai de Pub/Sub sur un vrai projet Google : l'émulateur ne vérifie pas le jeton | Un projet de test |
| **SV2i** | Essai de Service Bus et d'Event Hubs sur un vrai compte Azure : les émulateurs n'ont pas TLS | Un compte de test |
| **SV4** | Normale apprise : entraînement par entité, saisonnalité hebdomadaire | NB2 |
| **SV5b** | Score combiné des deux horizons, seuils réglés par les décisions humaines | SV4 |

Ordre conseillé : SV4 dès que NB2 existe, puis SV5b. SV6 (règles Sigma) est codé : DR1 à DR8 de `detection-rules.md`.

**Attention :** une règle passe toutes les 5 minutes. Elle ne tient donc pas la détection en 1 minute. Seul un flow (`anomaly`) la tient, nourri par `table_consumer` (`pipelines.md` D1241).

Mesures, dont les deux premières sans fiche dans `docs/journal/` :

- VM de 12 vCPU, 2026-12-17 : 139 500 messages par seconde depuis Kafka (100 octets), 32 800 depuis JetStream, en entrée seule.
- Portable, une seule mesure : environ 10 000 messages JSON traités par seconde sur 1 thread, 19 800 sur 4 threads. La cible de 100 000 demande donc environ 5 fois plus. Ce chiffre mesure le moteur de flows.
- Crate `pnex-aggregate`, 2026-12-19 : 1,8 million d'événements par seconde sur 1 thread (`docs/journal/bench-aggregate-2026-12-19.md`).
- Même crate avec Kafka, 2026-12-19 (même fiche) : 100 000 événements par seconde, écart 0 après un crash, points connus 2,1 s après la fin du pas.

Questions :

- **Q-SV1** (tranchée par Shan le 2026-12-19) : 100 000 événements par seconde, détection en 1 minute.
- **Q-SV2** (ouverte, non bloquante) : les logs du client passent-ils par Kafka, par JetStream ou seulement par son SIEM ? Le client n'a pas répondu. Shan demande d'éprouver le système sans attendre. Hypothèse de travail : Kafka, alimenté par un générateur. Iggy (D1128) reste interne à PNeX.
- **Q-SV3** (tranchée par Shan le 2026-12-19) : les séries vivent dans les métriques et dans une Table.
- **Q-SV4** (tranchée par Shan le 2026-12-19) : 10 000 séries par org. Mesure du 2026-12-19 : 10 000 séries de 200 points prennent 50 Mo dans Valkey.
- **Q-SV5** (tranchée par Shan le 2026-12-19) : seuil par défaut haut, réglé par l'org.
- **Q-SV6** (tranchée par Shan le 2026-12-19) : le webhook agrège à la réception, sans garder le corps. La perte du pas en cours après un crash était admise : le code n'en perd aucun.
- **Q-SV7** (tranchée par Shan le 2026-12-19) : l'abonnement passe par l'outpost, avec l'agrégation chez le client.
- **Q-SV8** (tranchée par Shan le 2026-12-19) : un crate Rust propre, sans Arroyo.
- **Q-SV9** (tranchée par Shan le 2026-12-19) : une détection sans enquête ouverte propose un nouveau dossier.
