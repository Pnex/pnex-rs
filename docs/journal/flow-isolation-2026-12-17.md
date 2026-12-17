# Isolation des flows et très gros flux : constats et pistes (2026-12-17)

## Résumé

Shan demande deux choses. Un flow qui tombe ne doit pas casser les autres. PneX doit aussi tenir un très gros volume de flux : capteurs, véhicules, vidéo, audio. Les essais montrent un défaut grave : un worker tombe, avec toutes ses orgs, dès qu'il porte une cinquantaine de petits flows JS. Cette étude propose un process par flow. Elle propose aussi un journal durable à l'entrée des données. Shan a tranché le jour même : voir « Choix de Shan » et « Après le correctif » à la fin.

## Méthode

- Script : `benches/flow-isolation/run.py`. Binaire `pnex-flow-runtime` en release, sans backend.
- Machine : Intel Core Ultra 7 255H, 16 cœurs, 62 Go. Une exécution par cas, trois pour les cas de 25 à 45 flows.
- Plafond : `RLIMIT_AS` de 4 Gio, la valeur par défaut du superviseur (`PNEX_FLOW_RUNTIME_MAX_MEMORY_MB`).
- Flow d'essai : `inject`, `function` JS (`return msg;`), `debug`.
- Les tableaux des constats datent d'avant le correctif. Le script mesure maintenant la forme corrigée (modes `threads`, `memory`, `crash`, `cost`).
- Les essais sur `RLIMIT_DATA`, sur `MALLOC_ARENA_MAX` et sur 500 process ont utilisé des variantes du script, non gardées.

## Constat 1 : 50 petits flows JS arrêtent le worker

| Flows JS | Plafond actuel (`RLIMIT_AS`, 4 Gio) | `RLIMIT_DATA`, 4 Gio | Sans plafond, mémoire réelle |
|---|---|---|---|
| 40 | tous répondent | non mesuré | non mesuré |
| 45 | **43 répondent, 2 sont muets** | non mesuré | non mesuré |
| 50 | **process arrêté** | tous répondent | 102 Mo |
| 1 000 | **process arrêté** | tous répondent | 1 287 Mo |
| 1 500 | non mesuré | **process arrêté** | non mesuré |
| 2 000 | **process arrêté** | **process arrêté** | 2 520 Mo |

- **Cause** : depuis SEC-103 (2026-12-05), chaque nœud JS a son thread. La glibc réserve 64 Mio d'adresses par thread. `RLIMIT_AS` compte ces adresses, même vides. Avec `MALLOC_ARENA_MAX=2`, 1 000 flows passent sous le même plafond.
- **Seuil** : il dépend de la machine. Avec 2 ou 4 cœurs imposés au process, 50 flows passent et 200 l'arrêtent.
- **Flow muet** : si le thread ne démarre pas, le nœud écrit un log et s'arrête. Le runtime a pourtant envoyé `flow_started`. L'éditeur montre donc un flow sain.
- **Pré-vol** : `--check` ne démarre aucun nœud. Il ne peut pas voir ce défaut.

Le chiffre « 20 000 flows par worker de 16 Go » de `flow-engine.md` datait d'avant SEC-103. Il est faux aujourd'hui.

## Constat 2 : une org peut arrêter toutes les autres

Chaque nœud de cet essai garde 100 Mio, sous sa limite de 128 Mio. Aucun nœud n'est donc en faute.

| Flows qui gardent 100 Mio | `RLIMIT_AS` (aujourd'hui) | `RLIMIT_DATA` |
|---|---|---|
| 30 | le flow sain d'une autre org continue | continue |
| 40 | **process arrêté, flow sain compris** | continue, les nœuds de trop ont une erreur JS |
| 50 | **process arrêté** | continue, même erreur |

`RLIMIT_DATA` améliore le cas, mais ne garantit rien : une allocation Rust refusée arrête toujours le process.

## Constat 3 : après l'arrêt, le worker boucle (code lu, non reproduit)

- `flow_supervisor/mod.rs` remet le délai à sa valeur de départ à chaque relance réussie. Le délai ne croît donc pas : le runtime repart toutes les 5 s, sans fin. La doc annonce un délai exponentiel.
- `handle_deploy` écrit `flows.json` avant l'acquittement. Un deploy qui arrête le process laisse donc le nouvel artefact en place.
- Le chart `pnex-deploy` limite un worker dédié à 1 Gio et un pod serveur à 3 Gio. Le plafond du runtime vaut 4 Gio. Le noyau peut donc tuer le conteneur avant que le plafond serve.

## Constat 4 : ce qui est déjà corrigé

Les points 3 et 4 de l'audit du 2026-12-05 sont corrigés (SEC-104, SEC-103) : `context.set` est borné, et une boucle JS ne gèle plus les autres flows. Le correctif de SEC-103 a créé le constat 1.

## Piste pour l'isolation : un process par flow

| Forme | Mémoire privée par flow JS | Un flow qui tombe arrête |
|---|---|---|
| Aujourd'hui, 100 flows dans un process | 1,4 Mo | toutes les orgs du worker |
| Un process par org | entre les deux | les autres flows de l'org |
| **Un process par flow** | **4 Mo** | lui seul |

Essai avec 500 process et 2 threads tokio chacun : démarrage en 0,9 s, 2,5 Go pris au système. Après un `SIGKILL`, le flow répond de nouveau en 12 ms, et les 499 autres continuent. La mémoire résidente affichée (33 Mo) trompe : le code du binaire est partagé entre les process.

**Recommandation : un process par flow.** C'est la seule forme qui tient la demande, car un process par org laisse un flow casser ses voisins. Elle évite aussi une règle de regroupement et une quarantaine. Elle suit D1101, qui isole déjà Starlark.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  C[Contrôleur] -->|place chaque flow| W1[Worker A]
  C --> W2[Worker B]
  W1 --> P1[Process flow 1]
  W1 --> P2[Process flow 2]
  W2 --> P3[Process flow 3]
  P1 -->|écritures fencées| BE[Backend]
```

- **Limite** : chaque process a sa limite de mémoire. Le CPU se partage par un cgroup, si le pod permet d'en créer un. Ce point est à vérifier sur Kubernetes.
- **Panne** : chaque flow a son délai de relance, qui croît vraiment. Après plusieurs arrêts, le flow passe en erreur visible.
- **Placement par flow** : l'unité de D106 devient le flow. Une grosse org s'étale alors sur plusieurs workers. Le jeton de fencing passe de l'org au flow.
- **Capacité** : un worker refuse un flow qu'il ne peut pas porter. Il ne tombe pas.
- **Coût** : environ 3 fois la mémoire d'aujourd'hui. 1 000 flows demandent environ 5 Go. La mise en sommeil des flows inactifs reste le levier pour 20 000 flows.
- **Thread par nœud JS** : le réglage `function_thread` du fork peut le retirer. Dans un process par flow, une boucle JS ne gêne alors que son propre flow. Réduire tokio à un thread ne suffit pas : 200 flows JS arrêtent encore le process.
- **Non mesuré** : un vrai flow ouvre aussi des connexions Valkey et HTTP. Son coût réel est donc plus haut.

Les nœuds d'un même flow partagent encore leur sort. D1294 complète cette forme : l'événement en cours est rejoué, puis passé après 5 essais.

## Très gros flux : où PneX perd des données (code lu)

1. **Télémétrie** : toutes les orgs d'un pod partagent une file de 4 096 points vers OpenObserve (`openobserve/sink.rs`). File pleine, le point est perdu sans log ni compteur. Une seule tâche vide la file, un envoi à la fois.
2. **Reprise d'un site** : l'agent edge garde ses points sur disque, puis envoie des lots de 500. Le serveur acquitte après la mise en file, même si la file a refusé le point. L'agent efface alors sa copie. Le moment le plus risqué est donc le retour du réseau.
3. **Cache live** : chaque point crée une tâche et une écriture Valkey, sans limite.
4. **Flow** : `device_read` lit la dernière valeur quand un message arrive. Un flow ne voit donc pas chaque point.
5. **Images** : les JPEG passent par Valkey et y restent 15 s, avec une file de 64 images pour toutes les caméras du pod.
6. **File sans limite avant le premier nœud** : les déclencheurs et `camera_source` lisent Valkey par la bibliothèque `redis` 1.8.3. Elle garde les messages reçus dans une file sans limite (`aio/pubsub.rs`, `unbounded_channel`). La file de 16 messages de chaque nœud ne protège donc pas le process. Le banc du 2026-12-15 est cohérent avec ce point : 148 Mo avec un consommateur lent et 20 000 événements de 5 Ko. D1294 règle les déclencheurs qu'elle couvre, car ils lisent 100 événements au plus. La caméra et les contrôles restent à borner.

## Ordres de grandeur

Shan n'a pas de débit réel. **Ces débits sont des hypothèses**, pour situer le problème :

| Source | Hypothèse | Débit |
|---|---|---|
| 100 000 appareils | 5 valeurs toutes les 10 s | 50 000 points/s |
| 3 000 véhicules | 20 signaux par seconde | 60 000 points/s |
| 1 000 caméras, vidéo | 2 Mbit/s | 2 Gbit/s, 21,6 To par jour |
| 1 000 caméras, JPEG vers les flows | 2 images/s de 100 Ko | 200 Mo/s, 3 Go dans Valkey |

Une autre session a mesuré 5 000 à 6 000 messages JSON par seconde et par thread, sur le moteur seul (à confirmer). Un message par point demanderait donc environ 20 cœurs. Des messages par lot et un calcul fait avant les flows évitent ce coût.

## Piste pour les flux : un journal durable à l'entrée

D1128 a déjà choisi Apache Iggy pour les messages entre process. Le code n'a pas commencé. Iggy a des partitions, des groupes de consommateurs et une durée de rétention. D1128 fixe une seule instance. Iggy propose la réplication depuis sa version 0.9.0, donc ce choix est à revoir pour 20 sites.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  DEV[Appareils, véhicules] --> AG[Agent edge du site]
  CAM[Caméras, audio] --> AG
  AG -->|lots de points| IN[Serveur]
  IN --> J[(Journal Iggy, par appareil)]
  AG -->|segments| S3[(S3)]
  AG -->|événements et références| IN
  J --> O2[OpenObserve]
  J --> T[Tables]
  J --> CA[Calcul par fenêtre]
  CA -->|événements| F[Flows]
```

- **Acquittement** : le serveur acquitte un lot après son écriture dans le journal. Sinon, l'agent garde sa copie.
- **Partition par appareil** : l'ordre reste juste pour un appareil, et le débit croît avec les partitions.
- **Calcul lourd hors des flows** : le calcul continu va à Arroyo (D1059) ou à un pipeline. Le flow reçoit l'événement utile, selon D998.
- **Vidéo et audio** : les octets vont du site vers S3. La détection tourne sur le site si possible. Un flow reçoit un événement et une référence.

Règle de perte proposée, par type :

| Type | Sous surcharge |
|---|---|
| Mesure | garder la dernière valeur en direct, l'historique attend dans le journal |
| Alarme, compteur, événement métier | ne jamais perdre, ralentir l'émetteur |
| Image en direct | jeter les plus vieilles |
| Enregistrement vidéo ou audio | garder sur le site, envoyer plus tard |
| Ordre vers un appareil | ne jamais rejouer un ordre ancien |

Toute perte doit être comptée et visible.

## Ordre proposé

1. **Arrêter la panne** : plafond par `RLIMIT_DATA`, déduit de la limite du conteneur. `flow_error` si un thread ne démarre pas. Délai de relance qui croît. Tests : 200 flows JS et un flow sain à côté de 40 flows gourmands. Ce correctif repousse le seuil, il ne le supprime pas.
2. **Pertes silencieuses** : compter chaque point perdu, et ne plus acquitter un lot refusé.
3. **Un process par flow**, puis le placement par flow.
4. **D1294**, sur cette base.
5. **Iggy à l'entrée** (D1128), puis le calcul par fenêtre (D1059).
6. **Banc de charge** : 100 000 appareils simulés, une coupure de site et son retour.

## Choix de Shan (2026-12-17)

- **Un process par flow**, même à 10 fois la mémoire (D1338). Les étapes 1 et 3 se font donc ensemble.
- **Contenu lourd** : au-delà d'un seuil, le message porte une référence S3 (D1339).
- **Perte selon le type de donnée** (D1340).
- **Iggy** : une instance, réplication en option (D1341).
- **Détection vidéo** : sur le site par défaut (D1342).

## Après le correctif

| Essai | Avant | Après |
|---|---|---|
| 50 flows JS | process arrêté | tous répondent |
| 2 000 flows JS | process arrêté | tous répondent, prêts en 2,6 s, 8,6 Go |
| 40 flows qui gardent 100 Mio | process arrêté | tous répondent, flow sain compris |
| 100 flows qui gardent 100 Mio | non mesuré | tous répondent, 10,5 Go |
| Un flow tué 4 fois, 99 autres à côté | sans objet | les 99 continuent, le flow revient après 1, 2, 4 puis 8 s |
| Conteneur de 1 Gio, 15 flows qui veulent chacun 100 Mio | non mesuré | le conteneur vit pendant les 30 s de l'essai, et le flow sain ne s'interrompt jamais plus de 0,9 s |

**Limite de l'essai en conteneur** : la garde du runtime arrête les flows les plus gros à 85 % de la mémoire. Quand tous partent en même temps, le noyau en arrête encore une partie avant elle (13 sur 59, puis 25 sur 58). Docker tue un seul process. Kubernetes peut tuer le conteneur entier, sauf avec l'option `singleProcessOOMKill` du kubelet. L'essai sur Kubernetes reste à faire.

**Mémoire d'un pod** : chaque flow demande environ 4,3 Mo, au lieu de 1,3 Mo. La limite de 1 Gio d'un worker dédié dans le chart est à relever avant de porter plus de 150 flows.
## Pertes de télémétrie, corrigées le même jour (D1340)

Le constat « Télémétrie » ci-dessus ne vaut plus. Deux causes de plus sont apparues à la lecture :

- après deux envois refusés, le lot entier était perdu ;
- les orgs étaient envoyées l'une après l'autre, donc une org lente remplissait la file commune.

La forme corrigée est dans `runtime.md` D1340 et `edge.md` §3.5. Les tests coupent OpenObserve trois fois de suite, remplissent une file de 100 000 points et refusent un lot d'agent. Aucun essai n'a encore eu lieu à 100 000 appareils.

## Rechargement reçu au démarrage, corrigé le même jour

La CI de `49aba541` a échoué sur `swap_failure_preserves_the_last_good`. Le process lançait les flows avant d'écouter `SIGUSR1`. Un déploiement juste après un démarrage arrêtait donc tous les flows. Le défaut existait avant le process par flow, qui a élargi la fenêtre. Le commit `fix(flows): listen for the reload signal before any flow starts` installe l'écoute en premier. Un signal reçu pendant le démarrage attend et provoque le rechargement. Preuve : avec un démarrage ralenti de 1,5 s, l'ancienne version échoue sur 2 tests sur 3, la nouvelle les passe tous.

## Sources

- https://iggy.apache.org/docs/introduction/concepts/
- https://iggy.apache.org/docs/clustering/vsr/
- https://iggy.apache.org/blogs/
