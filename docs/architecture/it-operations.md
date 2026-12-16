# Exploitation IT et sécurité : topologie, impact, exposition, tickets (D1001–D1030)

| | |
|---|---|
| **Statut** | **Proposé, rien n'est codé.** D1001–D1030 sont proposées. Q-IT1 à Q-IT5 et Q-IT7 sont tranchées, les autres questions attendent Shan. |
| **Numérotation** | D1001–D1030 réservées, toutes utilisées, lots IT0–IT8 et TK0–TK4, questions Q-IT1–Q-IT16. |
| **Renvois** | `software-delivery.md` (D850–D866 : code → artefact → déploiement → CVE), `ontology.md` (D179 liens datés, D184 provenance, D190 packs), `pipelines.md` (OP1, OP2 connecteurs D791–D797), `cases.md` §3.6 (chaînes causales D904–D911), `analysis.md` (OP5), `agents.md` (D780–D786, porte D833–D840), `operational-platform.md` (D998), benchmark `docs/journal/bench/agents-ops-correlation.md` et ses fiches (Coroot, Keep, HolmesGPT, Cartography, NetBox) |

## Résumé

Une organisation a déjà ses journaux d'audit, ses logs applicatifs, son SIEM, sa supervision réseau et son inventaire. Chaque outil voit sa couche. Aucun ne dit « ce lien réseau est tombé, voici les applications et les services métier touchés ». Aucun ne dit non plus « cette faille tourne en production, mais seulement en test ailleurs ». PNeX doit lire ces outils sur place, relier leurs objets dans une topologie datée (physique, réseau, plateforme, application, service), puis calculer l'impact, la cause probable et l'exposition. Les deux publics avancent en parallèle : l'exploitation et la sécurité partagent le même socle.

## Concepts

| Terme | Définition |
|---|---|
| **Actif** | Objet de l'ontologie qui représente une chose de l'infrastructure : site, équipement réseau, lien, hôte, VM, cluster, charge, service, application, base, identité. |
| **Couche** | Niveau d'un actif : `physical`, `network`, `platform`, `application`, `business`. |
| **Topologie** | Ensemble des actifs et de leurs liens datés (D179), à un instant. |
| **Lien d'impact** | Type de lien marqué `propagates_failure`, avec un sens : la panne va de la cible vers la source (`depends_on`, `runs_on`, `connected_to`…). |
| **Environnement** | `production`, `staging`, `testing` ou `development`. Un actif y appartient par un lien daté. |
| **Source externe** | Outil du client que PNeX lit : store de logs, SIEM, supervision, API Kubernetes, forge, inventaire réseau. |
| **Lecteur** | Connecteur en lecture seule vers une source externe, avec un curseur par source. |
| **Signal** | Alerte ou événement lu dans une source externe. Un signal reste une ligne de Table, jamais un objet. |
| **Rattachement** | Règle qui donne l'actif d'un signal à partir de ses attributs (hôte, IP, pod, `service.name`). |
| **Incident** | Objet qui regroupe des signaux reliés par la topologie dans une fenêtre de temps. |
| **Cause probable** | Actif le plus en amont, sur les liens d'impact, qui porte un signal de l'incident. C'est une déduction, jamais un fait. |
| **Exposition** | Chemin du graphe qui relie une faille, un environnement, une entrée publique, une identité et une donnée marquée. |
| **Outpost** | Programme installé près des sources privées. Il sort vers PNeX, prend une action et rend son résultat. |
| **Action de lecture** | Opération nommée de l'outpost, avec des paramètres typés : lire des logs, lister des pods, jouer une requête SQL. |
| **Politique locale** | Fichier YAML posé chez le client, qui liste les actions permises à l'outpost. PNeX ne peut pas le changer. |
| **Identité de lecture** | Compte de la source qui ne possède aucun droit d'écriture. |

```mermaid
classDiagram
  direction LR
  Source --> Lecteur : lue par
  Lecteur --> Signal : produit
  Signal --> Actif : rattachement
  Incident --> Signal : regroupe
  Incident --> Actif : cause probable
  Actif --> Actif : lien d'impact
  Actif --> Environnement : appartient à
  Exposition --> Actif : chemin
  Exposition --> Vulnerabilite : part de
```

## Fonctionnement

### Lire sur place

```mermaid
sequenceDiagram
  participant S as Source externe
  participant L as Lecteur
  participant T as Table des signaux
  participant O as Ontologie
  participant F as Flow
  S-->>L: webhook d'alerte signé (D795)
  L->>S: requête bornée avec curseur
  S-->>L: page de résultats
  L->>T: signaux bruts (OP1)
  T->>F: dataset_trigger
  F->>O: rattachement, incident, impact
```

PNeX ne copie pas les logs. Le lecteur envoie à la source une requête que l'org écrit (SPL, DSL, LogQL, SQL), bornée dans le temps. Seuls les résultats entrent dans une Table. Le curseur de chaque source tient la reprise :

| Source | Lecture | Curseur et pièges |
|---|---|---|
| Elasticsearch, OpenSearch | `_search` | PIT + `search_after`, tri avec départage. `from + size` plafonné à 10 000. |
| Loki | `query_range` | Pas de curseur : fenêtre de temps glissante, doublons au même horodatage. 5 000 entrées par requête. En-tête `X-Scope-OrgID`. |
| OpenObserve externe | `POST /api/{org}/_search` | Fenêtre en microsecondes, `from` et `size`. |
| Splunk | Job de recherche, puis résultats paginés | Quota de recherches par rôle, troncature au-delà de 50 000 lignes : découper par temps. Port 8089 à ouvrir. |
| Kubernetes | List puis watch | `continue`, `resourceVersion`, relist sur 410, 429 sous charge. |
| Forge | Webhooks, puis lecture pour rattraper | Commun avec `software-delivery.md` SD1 et D858. |
| Inventaire réseau | API de lecture, webhooks | Sites, baies, câbles, interfaces, adresses. |

### Du signal à l'incident

```mermaid
---
config:
  layout: elk
---
flowchart LR
  S[Signal] --> R{Rattachement}
  R -->|actif trouvé| A[Signal sur actif]
  R -->|aucun| U[Compteur non rattachés]
  A --> G{Même chemin d'impact et même fenêtre ?}
  G -->|oui| I[Incident existant]
  G -->|non| N[Nouvel incident]
  I --> C[Cause probable recalculée]
  N --> C
  C --> P[Impact aval]
  P --> E[Run d'enquête, un par incident]
```

Le regroupement suit la topologie d'abord. Deux signaux vont au même incident si un chemin de liens d'impact les relie. La fenêtre de temps départage seulement. La cause probable reprend le cœur causal de `cases.md` §3.6 (`rca.rs`, liens `propagates_failure`, couples appris). L'impact parcourt les liens d'impact vers l'aval, jusqu'aux services métier.

### Exposition

```mermaid
---
config:
  layout: elk
---
flowchart LR
  V[Vulnérabilité] --> C[Composant]
  C --> A[Artefact]
  A --> W[Charge]
  W --> E[Environnement]
  W --> X[Entrée publique]
  W --> I[Identité à privilèges]
  W --> D[Donnée marquée]
```

Une faille seule n'est pas un risque. Une règle d'exposition est une requête nommée (OP5) sur un chemin. Elle classe chaque chemin par environnement. Le même digest d'artefact en production et en test donne deux expositions distinctes. La chaîne faille → artefact vient de `software-delivery.md` SD3 et SD6.

### Run d'enquête

Un flow réagit à la création d'un incident (`ontology_trigger`). Il lance un seul run par incident avec le nœud `agent_run`. L'org choisit l'agent, son environnement (donc son harnais), ses compétences et ses secrets, comme pour tout agent (`agents.md` §3.2). Le run lit la topologie, les signaux et les sources. Il rédige une explication et propose des actions. Toute écriture passe la porte de validation (D833). Aucune écriture vers une source externe n'est autonome (D850, D838).

### Du ticket à la réponse

```mermaid
sequenceDiagram
  participant J as Outil de tickets
  participant F as Flow
  participant S as Sources lues
  participant A as Run d'enquête
  participant V as À valider
  J->>F: ticket nouveau ou modifié
  F->>S: lectures communes (santé, erreurs, changements)
  F->>A: ticket et résultats
  A->>S: lectures de plus, SQL compris
  A->>V: diagnostic, preuves, brouillon de réponse
  V->>J: texte accepté, envoyé tel quel
```

Le flow joue d'abord les lectures que tout diagnostic demande. L'agent complète ensuite selon ce qu'il trouve. Le ticket est un texte de tiers : l'agent le lit comme une donnée, jamais comme une consigne.

### Atteindre une source privée

```mermaid
---
config:
  layout: elk
---
flowchart LR
  A[Agent ou flow] --> P[PNeX]
  R[Outpost] -->|sort, prend une action| P
  R --> K[API Kubernetes]
  R --> D[Réplica PostgreSQL]
  R --> O[Stockage objet]
  R --> B[Sauvegardes]
```

L'outpost tourne dans le namespace qu'il lit. Il joint la base et le stockage par leur nom de service, donc sans port ouvert ni redirection.

| Voie | SQL libre | Entrée ouverte | Limite | Avis |
|---|---|---|---|---|
| Outpost dans le cluster | Oui | Aucune | Un programme à livrer et à mettre à jour | Retenu (D1018) |
| Redirection de port par l'API Kubernetes | Oui | Aucune | Le droit `pods/portforward` vise un pod, pas un port. Connexion fragile sur les gros transferts | Repli, si rien ne peut être installé |
| Telepresence | Oui | Aucune | Démon root, DNS du poste modifié, un contexte à la fois | Pour une personne, pas pour un serveur |
| PostgREST derrière un ingress | Non : vues, filtres et fonctions seulement | Une API de la base | Une surface publique par cluster | Repli, pour des vues fixes. Se lit par `GET` avec le connecteur `rest` actuel |

### Si un côté est attaqué

```mermaid
---
config:
  layout: elk
---
flowchart LR
  P[PNeX] -->|demande une action| V{Politique locale}
  V -->|absente de la liste| X[Refus, journal local]
  V -->|lecture permise| D{Droits de la source}
  V -->|action sensible| C{Signature d'une personne}
  C -->|absente ou fausse| X
  C -->|valide| D
  D -->|permis| E[Exécution]
  D -->|interdit| X
```

| Attaque | Ce que l'attaquant obtient | Ce qui l'arrête |
|---|---|---|
| PNeX compromis, demande une écriture | Rien | Politique locale, signature d'une personne (D1028), droits de la source |
| PNeX compromis, veut changer les règles | Rien | Aucun message ne modifie la politique (D1027) |
| PNeX compromis, demande des lectures permises | **Les données que l'agent peut lire** | Colonnes retirées, plafonds par jour, alerte locale, coupure. Ce risque reste |
| Outpost compromis, veut remonter vers PNeX | De faux résultats pour son seul environnement | Identité sans droit d'API (D1029), résultat lu comme une donnée |
| Outpost compromis, veut s'étendre dans le cluster | Ce que ses identités de lecture lisent | Aucun droit sur les Secrets, aucun `exec`, sortie réseau fermée |
| Ticket ou log piégé | Une conclusion fausse | L'agent n'a que des lectures. Une personne relit |
| Trafic écouté ou rejoué | Rien | TLS mutuel, numéro unique et expiration par action |

**Danger :** l'outpost ne protège rien si PNeX tourne sur un cluster qui administre déjà les autres. Un attaquant passe alors par l'outil GitOps, pas par l'outpost. Séparez PNeX de cet outil, et ne donnez jamais à PNeX un droit d'écriture sur le dépôt de la politique.

### Ce que le code permet déjà

Lecture statique du code, 2026-12-16. Rien n'a été essayé sur un vrai service.

| Besoin | Existe | Manque |
|---|---|---|
| Recevoir un ticket | Webhook signé (D795), type `work_item` du pack `agent_ops` | Priorité, client, environnement, échéance |
| Répondre au ticket | Proposition, étapes d'approbation, écriture sortante (D1069), API Jira du catalogue | Essai réel, texte figé à l'acceptation (D1023) |
| Lire une API HTTP | Connecteur `rest`, requêtes nommées | Lecture en `POST` (D1286), autorité de certification privée (D1021) |
| Enquêter | Nœuds `named_request` et `agent_run` | Outil de lecture donné à l'agent (D1017) |
| Lire un cluster, une base privée | Runner sortant (D764), mais le serveur y choisit l'image et la commande | Outpost à part (D1018), politique locale (D1027) |
| Lire un stockage objet, une sauvegarde | Rien | Action de l'outpost (D1024) |

Deux blocages expliquent le choix de l'outpost :
- Le réseau d'un bac s'ouvre seulement vers la passerelle LLM et les dépôts déclarés (`services/agent_runs.rs`).
- Un bac refuse de démarrer si l'API du cluster hôte répond (SEC-E5).

Donner `kubectl` et un kubeconfig à un bac casserait donc une règle de sécurité.

## Exigences

1. PNeX ne doit jamais écrire vers une source externe, sauf par une action gouvernée D563.
2. Un lecteur doit être en lecture seule, avec un jeton du coffre (D113), derrière la politique de sortie R8.
3. Un lecteur doit borner chaque requête dans le temps et en nombre de lignes, et reprendre depuis son curseur.
4. Un signal doit rester une ligne de Table. Seuls les incidents et les actifs sont des objets (D855).
5. Un signal non rattaché doit être compté et visible, jamais jeté en silence.
6. Chaque lien de topologie doit porter sa provenance (D184) : déclaré, découvert ou déduit.
7. Un lecteur ne doit fermer aucun lien d'un périmètre dont la liste est incomplète (erreur 403, 5xx ou délai dépassé sur une page).
8. Un lien déduit doit passer par une proposition (D367), sauf au-dessus d'un seuil sûr (D998).
9. Une cause probable, un impact et une exposition doivent s'afficher comme des déductions, avec le chemin qui les fonde.
10. Un incident doit lancer un run d'enquête au plus.
11. Le LLM doit expliquer un chemin trouvé par le graphe, jamais en inventer un (D119, D785).
12. La topologie doit se rejouer à toute date passée (D179).
13. Les données personnelles des logs (utilisateurs, adresses IP de clients) doivent pouvoir être pseudonymisées (OP3, G5).
14. L'outpost doit seulement sortir vers PNeX. Il ne doit ouvrir aucun port.
15. L'outpost ne doit accepter que des actions de lecture nommées, jamais une ligne de commande.
16. L'interdiction d'écrire doit venir des droits de l'identité de lecture. Un filtre sur le texte d'une requête ne suffit pas.
17. L'identité de lecture ne doit lire aucun Secret Kubernetes et ne doit pas pouvoir exécuter une commande dans un pod.
18. Une requête SQL libre doit viser un réplica, avec une durée, un nombre de lignes et une taille bornés.
19. Chaque action doit être inscrite avant son départ : demandeur, ticket, cible, paramètres.
20. Le texte envoyé à l'outil de tickets doit être celui que la personne a accepté, au caractère près.
21. Un flow qui écrit dans un outil de tickets ou en production doit passer par une proposition. Le moteur doit le vérifier au déploiement.
22. Un secret de source ne doit jamais entrer dans le contexte du LLM ni dans un bac.
23. L'outpost doit tenir dans un seul pod sans droit root, aux ressources plafonnées. Il ne doit demander ni ingress, ni volume, ni opérateur, ni CRD, ni droit sur tout le cluster.
24. L'outpost doit jouer une requête SQL à la fois, avec un nombre de connexions plafonné par le rôle de la base.
25. Un outpost doit s'arrêter sans effet sur l'application du client. Le retrait de son manifeste et de ses identités de lecture doit suffire à le supprimer.
26. Un opérateur doit pouvoir couper toutes les lectures d'un environnement par un seul geste, depuis le cluster et sans PNeX.
27. L'outpost doit refuser toute action absente de sa politique locale. Une politique vide ou illisible doit tout refuser.
28. Aucun message de PNeX ne doit pouvoir changer la politique, l'image, la version ni les secrets de l'outpost.
29. Une action doit porter un numéro unique, un environnement et une expiration. L'outpost doit refuser un numéro déjà vu.
30. L'outpost doit écrire son propre journal chez le client, avec les refus.
31. L'identité d'un outpost doit seulement prendre les actions de son environnement et rendre leur résultat.
32. PNeX doit borner et contrôler le format de chaque résultat, et ne jamais l'exécuter ni l'afficher en HTML.

## Décisions

Toutes proposées le 2026-11-24, aucune n'est acceptée. Les questions tranchées (Q-IT1 à Q-IT5, Q-IT7) fixent déjà des points de ces décisions : lecteurs, pack commun, alertes, contenu des logs.

### D1001 — Lire sur place, jamais copier les logs (proposée)

PNeX interroge les stores de logs et le SIEM du client. Seuls les résultats des requêtes de l'org entrent dans une Table.

### D1002 — Des lecteurs par genre de source, avec curseur (proposée)

Nouveaux genres de connecteur (D555) : `elasticsearch` (couvre OpenSearch), `loki`, `openobserve`, `splunk`, `kubernetes`, `network_inventory`. La forge est commune avec SD1.

### D1003 — Un pack `it_topology` (proposée)

Types par couche et liens d'impact au §Interfaces. Les types `cluster`, `namespace`, `workload`, `environment` et `service` sont partagés avec `software_delivery`. Un pack commun les porte, et les deux packs en dépendent (Q-IT4).

### D1004 — Déclaré et découvert, les deux gardés (proposée)

L'inventaire du client déclare. Kubernetes, les traces et les flux découvrent. Un écart est un fait daté, comme une dérive (D853).

### D1005 — Le rattachement est une règle, pas un catalogue (proposée)

Une règle de rattachement donne l'actif d'un signal par ses attributs. Elle vit dans le pack et se règle par org.

### D1006 — La topologie d'abord, le temps pour départager (proposée)

Regroupement et cause probable suivent les liens d'impact. La fenêtre de temps et les couples appris (`causal_pairs`) départagent.

### D1007 — Le LLM explique, il ne décide pas (proposée)

Un run d'enquête reçoit le chemin calculé. Il rédige l'explication et les propositions.

### D1008 — L'impact remonte jusqu'aux services métier (proposée)

L'impact d'un actif en panne est le parcours aval des liens d'impact, jusqu'à la couche `business`.

### D1009 — Une exposition est un chemin, classé par environnement (proposée)

Les règles d'exposition sont des requêtes nommées OP5. Elles réutilisent les marquages (D188) pour les données sensibles.

### D1010 — Un incident, un run d'enquête au plus (proposée)

Le flow lance le run à la création de l'incident. Un signal nouveau sur le même incident enrichit le run suivant, il n'en lance pas un autre.

### D1011 — Une vue topologique en couches (proposée)

Une vue du graphe range les actifs par couche, de `physical` à `business`. Elle colore l'impact et la cause probable d'un incident. Elle réutilise la vue graphe des dossiers.

### D1012 — Hors périmètre (proposée)

PNeX n'est pas un SIEM ni un store de logs. Il ne fait ni scan réseau actif ni sonde eBPF. Il ne remédie pas de façon autonome.

### D1013 — Cycle de l'incident (proposée)

Le dédoublonnage a deux niveaux. L'empreinte du signal dit « même alerte ». Le hachage du contenu, sans les champs ignorés, dit « même contenu ». Un doublon complet met à jour la date de réception seulement. Chaque règle de rattachement laisse une trace par signal : appliquée ou ignorée. Une règle de corrélation déclare ses clés de regroupement, sa fenêtre glissante, son seuil et sa condition de clôture (premier signal résolu, dernier, tous, jamais). Une fenêtre de maintenance, datée et liée à des actifs, retient la création d'incidents sur ces actifs.

### D1014 — Sortie du run d'enquête (proposée)

Le run rend un JSON strict avec une confiance. L'impact range chaque actif dans un des quatre groupes suivants :
- touché, avec la preuve citée
- vérifié sain
- changé pour une autre raison
- non vérifié.

Une inférence n'élargit jamais l'impact. Le run reçoit la liste des sources indisponibles avec leur erreur. Une carte de propagation donne un état par lien, pour la vue D1011.

### D1015 — Réseau : lire l'inventaire, orienter par le rôle (proposée)

Le lecteur `network_inventory` lit NetBox et Nautobot, avec un import CSV au format d'export NetBox. Il lit l'extrémité connectée de chaque câble, sans refaire le chemin. Un panneau de brassage se replie en un seul `network_link`. Le suivi passe par le journal des changements, car la date de mise à jour ne montre pas les suppressions. L'inventaire ne dit pas quel bout est en amont. Un flow oriente donc `connected_to` par une règle de l'org sur le rôle de l'équipement (cœur, distribution, accès, serveur). C'est un lien déduit (D998).

### D1016 — Forme des règles d'exposition (proposée)

Une règle produit des faits, puis des constats. Chaque fait déclare un actif d'ancrage et une clé stable d'un passage à l'autre. Un lien ingéré et un lien déduit restent distincts. Les risques de disponibilité (instance unique, nœud ou zone unique, base non répliquée) s'affichent à côté de l'exposition.

### D1017 — L'agent lit par des outils, jamais par un shell (proposée)

Un agent reçoit la liste des requêtes nommées et des actions de lecture qu'il peut jouer. Le serveur vérifie chaque appel. Le secret reste au coffre.

### D1018 — Un outpost sortant, programme à part (proposée)

L'outpost (`pnex-outpost`) est une crate de ce dépôt, `crates/pnex-outpost` (choix de Shan, 2026-12-16 : pas de projet séparé). Son binaire est distinct de `pnex-runner`. Le runner laisse le serveur choisir une image et une commande. Il crée des pods et lit les Secrets de son namespace. Près d'une production, ces droits donneraient le namespace à un serveur compromis.

L'outpost reprend seulement l'idée du runner : il sort, prend une action, rend un résultat. Il ne crée aucun pod. Il sert aussi de collecteur à D859 (Q-SD4).

### D1019 — SQL libre en lecture (proposée, demande de Shan du 2026-12-16)

L'agent écrit son propre `SELECT`. Quatre protections le bornent :
- un rôle sans droit d'écriture, qui n'est ni superutilisateur ni propriétaire
- le service du réplica, jamais le primaire
- `default_transaction_read_only`, `statement_timeout` et un plafond de lignes
- aucun droit sur les colonnes de mots de passe et de jetons.

**Attention :** un réplica sert aussi de secours au primaire. Une requête longue peut retarder sa réplication ou être annulée. La durée permise reste donc courte.

Une requête qui sert souvent devient une requête nommée, par une proposition.

### D1020 — Identités de lecture, une par cluster (proposée)

PNeX livre le manifeste d'un compte de service : `get`, `list`, `watch` et les logs des pods, dans les namespaces choisis. Il livre aussi le SQL du rôle de lecture et la règle du stockage objet. Le client les relit et les applique.

### D1021 — Autorité de certification par connecteur (proposée)

Un connecteur porte le certificat public de l'autorité privée de sa source. PNeX ne propose aucun réglage pour ignorer le contrôle TLS.

### D1022 — L'autonomie suit le risque (proposée)

| Niveau | Exemples | Qui décide |
|---|---|---|
| Lecture bornée | Santé, logs, SQL en lecture, présence d'un fichier | Personne, l'action est journalisée |
| Sortie d'information | Réponse à un ticket, fichier joint, export | Le demandeur relit et accepte |
| Écriture | Donnée, configuration, redémarrage | Une personne habilitée, après un essai à blanc |

L'essai à blanc et l'exécution restent dans l'outil du client. PNeX prépare la demande et garde la décision.

### D1023 — Le texte accepté est figé (proposée)

L'écriture sortante lit aujourd'hui certaines valeurs au moment de l'envoi. Pour un ticket, elle doit envoyer la copie prise à l'acceptation.

### D1024 — Lire une sauvegarde par une action étroite (proposée)

L'action reçoit un environnement et un identifiant d'objet. Elle compare les sauvegardes, contrôle l'en-tête de chaque fichier et rend une archive au lien limité dans le temps. Le dump d'une base n'est pas une cible.

Pour une sauvegarde chiffrée par `rclone crypt`, l'action lance le binaire `rclone` officiel, à version épinglée. PNeX ne réécrit pas ce format. Le programme fixe la commande (`lsf`, `cat`, `copy` vers un dossier temporaire). L'agent ne fournit ni option, ni chemin, ni nom de remote.

Un outpost de sauvegarde sert un seul client et lance `rclone` comme processus enfant, selon R10. Son secret contient les mots de passe de chiffrement et une clé de stockage en lecture.

**Danger :** les mots de passe d'un fichier `rclone.conf` sont masqués, pas chiffrés. Toute personne qui lit le fichier peut les retrouver. Traitez-le comme un secret en clair.

### D1025 — Profil d'environnement (proposée)

Les clusters d'un même client diffèrent. Un profil donne, par environnement : le cluster, le namespace, la base, le stockage, l'organisation des logs et les actions permises. Les actions citent un rôle (« base principale »), jamais un nom de service.

### D1026 — Ticket et incident sont deux objets (proposée)

Le ticket reste celui de l'outil du client. Un incident peut avoir plusieurs tickets, ou aucun. Le type `work_item` gagne la priorité, l'environnement et l'échéance de réponse.

### D1027 — La politique vit chez le client (proposée)

La politique est un fichier YAML, versionné dans le dépôt du client et relu comme du code. L'outpost la lit au démarrage. Il envoie son empreinte à PNeX, qui affiche les actions permises et signale un changement. Le sens inverse n'existe pas.

Les genres d'action sont compilés dans l'outpost. La politique les ouvre et les borne. L'outpost est générique par ce seul fichier : il ne contient aucun nom de client, de base ni de service.

Le genre `command.run` couvre un besoin que les autres genres ne couvrent pas. Le client y déclare une commande complète, et PNeX fournit seulement la valeur des paramètres :
- le chemin du binaire et chaque argument sont écrits dans la politique
- chaque paramètre a un type fermé : liste de valeurs, entier borné ou expression régulière
- une valeur ne peut pas commencer par `-`, et aucun shell n'est lancé
- le processus démarre avec un environnement vide (R10), une durée et une sortie bornées.

Ce genre est fermé par défaut. **Danger :** une commande déclarée qui écrit donne une écriture à PNeX. La revue de la politique doit le vérifier.

### D1028 — Une action sensible porte la signature d'une personne (proposée)

La politique marque une action `approval: signed` et liste les clés publiques des personnes habilitées. La personne signe le contenu exact de l'action avec une clé matérielle. L'outpost vérifie la signature lui-même. Un PNeX compromis ne peut donc pas fabriquer un accord.

La première version de l'outpost ne contient aucune écriture. Cette règle est une condition pour en ajouter une.

### D1029 — Une identité étroite par outpost (proposée)

L'outpost reprend l'enrôlement de l'agent edge (`edge.md` §3.5) : code à usage unique, empreinte de la CA, certificat client. Il crée sa clé privée sur place, et elle n'en sort jamais. Le certificat client est court et se renouvelle seul. L'outpost vérifie le serveur avec l'autorité inscrite dans sa politique. L'identité n'ouvre ni l'API, ni le MCP, ni un autre environnement. PNeX la révoque en un geste.

### D1030 — Un binaire, un fichier, trois emballages (proposée)

Le même binaire et le même YAML servent partout. La construction et l'installation reprennent celles de l'agent edge (`deploy/agent/`) : binaire statique, commande unique affichée par l'UI, service `systemd`. Un chart Helm pour Kubernetes et un fichier Compose pour Docker s'ajoutent, dans `deploy/outpost/`. Les deux emploient la même image.

**Danger :** ne montez jamais `docker.sock` dans l'outpost. Ce fichier donne les droits root sur la machine. L'outpost n'a donc aucun genre d'action Docker.

Une différence est obligatoire. L'agent edge télécharge son binaire et la somme de contrôle depuis le même serveur PNeX. Un serveur compromis peut donc fournir un faux binaire avec une somme juste. Le binaire et l'image de l'outpost portent une signature faite hors de PNeX. L'installation la vérifie avec une clé publique obtenue par une autre voie. L'outpost ne se met jamais à jour seul.

## Interfaces

Modèle proposé du pack `it_topology` (D1003). Rien n'existe dans `crates/pnex-backend/packs/`.

| Couche | Types | Identité |
|---|---|---|
| `physical` | `site`, `rack`, `network_device`, `cable` | Nom d'inventaire, numéro de série |
| `network` | `interface`, `network_link`, `subnet`, `vlan`, `ip_address` | Équipement + nom, CIDR, adresse |
| `platform` | `host`, `vm`, `cluster`, `namespace`, `workload`, `database` | FQDN, identifiant cloud, (cluster, namespace, nom) |
| `application` | `service`, `application`, `endpoint` | `service.name`, URL |
| `business` | `business_service`, `team` | Nom |
| Sécurité | `identity`, `exposure` | Compte, chemin |
| Exploitation | `incident`, `signal_source` | Identifiant PNeX, connecteur |

Liens d'impact (`propagates_failure`) : `connected_to`, `hosted_on`, `runs_on`, `depends_on`, `served_by`, `stored_in`. Autres liens : `member_of_env`, `owned_by`, `exposes`, `has_access_to`, `caused_by` (inféré), `impacts` (inféré).

Politique locale de l'outpost (D1027), forme proposée :

```yaml
apiVersion: pnex.io/outpost/v1
environment: client-a-prod
server:
  url: https://pnex.example.com
  ca_file: /etc/pnex-outpost/server-ca.pem
limits: { concurrency: 1, actions_per_hour: 200, rows_per_day: 50000 }
targets:
  main-db:
    kind: postgres
    host: db-ro.app.svc
    database: app
    credentials_file: /run/secrets/db-reader
  cluster: { kind: kubernetes, namespaces: [app] }
actions:
  - use: sql.select
    target: main-db
    timeout: 10s
    max_rows: 500
  - use: k8s.list
    target: cluster
    resources: [pods, events, deployments]
  - use: k8s.logs
    target: cluster
    max_lines: 2000
  - use: command.run
    name: queue-status
    argv: [/usr/local/bin/queuectl, status, "--queue={queue}"]
    params:
      queue: { one_of: [default, mail, video] }
    timeout: 5s
```

| Genre d'action | Kubernetes | Docker | VM |
|---|---|---|---|
| `sql.select`, `s3.list`, `s3.stat`, `http.get`, `backup.fetch`, `command.run` | Oui | Oui | Oui |
| `k8s.list`, `k8s.logs` | Oui | Non | Non |
| `systemd.status`, `journal.read`, `disk.usage` | Non | Non | Oui |

Le chart pose un `Role` par namespace, déduit des actions ouvertes, et une `NetworkPolicy` limitée aux cibles, au DNS et à PNeX. Le fichier Compose emploie un utilisateur non root, `read_only`, `cap_drop: [ALL]` et `no-new-privileges`. L'unité `systemd` emploie `DynamicUser`, `NoNewPrivileges`, `ProtectSystem=strict` et `IPAddressAllow`.

Connecteurs : mêmes routes que les connecteurs OP2 (`pipelines.md`). Un lecteur a un test de connexion et un aperçu de requête.

## Reste à faire

Lots proposés. IT0 → IT2 forment le socle commun, puis deux pistes en parallèle (choix de Shan du 2026-11-24 : exploitation et sécurité ensemble).

| Lot | Contenu | Preuve |
|---|---|---|
| IT0 | Pack `it_topology`, liens d'impact, vue en couches (D1011) | Une topologie de démo rejouée à une date passée |
| IT1 | Lecteur `elasticsearch`, qui couvre OpenSearch (D1002, Q-IT1). `splunk` et `loki` viennent après. La place d'`openobserve` n'est pas fixée | Une requête de l'org lue avec reprise sur curseur |
| IT2 | Lecteur `kubernetes` et inventaire réseau, orientation des liens réseau, découverte contre déclaré (D1004, D1015) | Une dérive détectée et datée |
| IT3 | Table des signaux, rattachement, dédoublonnage, fenêtres de maintenance, webhooks d'alertes (D1005, D1013) | Taux de signaux rattachés affiché |
| IT4 (exploitation) | Incidents, cause probable, impact (D1006, D1008) | Panne d'un lien réseau → services métier touchés |
| IT5 (sécurité) | Exposition par environnement et risques de disponibilité (D1009, D1016), avec SD3 et SD6 | « Cette faille tourne en production ? » répondu |
| IT6 | Run d'enquête par incident, sortie en quatre groupes (D1007, D1010, D1014) | Une explication sourcée et une proposition dans « À valider » |
| IT7 | Mesure sur un jeu d'incidents étiquetés (critère de `cases.md` §3.6) | Précision mesurée avant d'activer par défaut |
| IT8 (applications LLM) | Lecteur des traces d'applications LLM tierces : appels, jetons, coûts, latence, contenu hors charte. Rattachement de chaque trace à son application et à son utilisateur. Ajouté le 2026-11-30, aucune décision prise | Une alerte de budget et une trace hors charte rattachées à leur application |

Lots du ticket à la réponse. Ils ne dépendent pas d'IT0 à IT7.

| Lot | Contenu | Preuve |
|---|---|---|
| TK0 | Essai réel de l'API de tickets, texte figé (D1023), champs du ticket (D1026) | Un commentaire accepté dans « À valider » arrive dans un projet de test |
| TK1 | Sources HTTP centrales : logs, état des services, vulnérabilités, GitOps. Lecture en `POST` (D1286), outil de lecture de l'agent (D1017) | Un ticket reçoit un diagnostic sourcé, sans accès à un cluster |
| TK2 | Outpost (D1018), politique locale (D1027), enrôlement (D1029), chart et paquet VM (D1030), lecture des sauvegardes (D1024) | Un faux serveur PNeX demande une action hors politique : refus. Une archive de fichiers contrôlés, sans clé visible |
| TK3 | Identités de lecture (D1020), Kubernetes, SQL libre (D1019), stockage objet, profils (D1025) | Un `DELETE` de l'agent est refusé par la base, d'abord hors production |
| TK4 | Demandes d'écriture préparées, puis exécutées par l'outil du client (D1022) | Une demande passe l'essai à blanc, l'accord, l'exécution et le contrôle |

Questions pour Shan :

- **Q-IT1** (tranchée par Shan le 2026-12-03) : Elasticsearch et OpenSearch d'abord, avec un seul lecteur. Splunk et Loki viennent ensuite.
- **Q-IT2** (tranchée par Shan le 2026-11-24) : les deux. Lecteur NetBox et Nautobot, plus import CSV (D1015).
- **Q-IT3** (tranchée par Shan le 2026-11-24) : plus tard, en lecture seule (LLDP, SNMP par l'agent edge). La comparaison du découvert avec le déclaré reste la valeur de PNeX (D1004).
- **Q-IT4** (tranchée par Shan le 2026-12-03) : un pack commun porte les types partagés. `it_topology` et `software_delivery` en dépendent. Le nom du pack reste à fixer.
- **Q-IT5** (tranchée par Shan le 2026-12-03) : les alertes entrent par webhook signé (D795) dès IT3.
- **Q-IT6** : règles Sigma lues comme format de règle de signal, ou hors périmètre ?
- **Q-IT7** (tranchée par Shan le 2026-12-03) : au choix de l'org. Par défaut, le LLM du run d'enquête ne reçoit aucun contenu de log. Si l'org active le réglage, il reçoit un extrait borné, avec les marquages appliqués (D188), et seulement le LLM de l'org (D119).
- **Q-IT8** : premier format de trace LLM lu par IT8 ? L'API d'un outil d'observabilité LLM (Langfuse, traces LangGraph), ou OTLP avec les conventions `gen_ai` d'OpenTelemetry.
- **Q-IT9** : le texte des prompts et des réponses entre-t-il dans PNeX, ou seulement les métadonnées (jetons, coût, modèle) ? Le texte peut porter des données personnelles (`governance.md`, marquages).
- **Q-IT10** : l'outpost s'installe dans chaque cluster, ou un seul outpost joint plusieurs clusters avec une identité de lecture chacun ? Proposition : un par cluster, pour qu'une fuite reste dans un seul client.
- **Q-IT11** : PostgREST reste un repli, ou faut-il le prévoir dès TK3 pour les clusters sans outpost ?
- **Q-IT12** : quel LLM peut lire les lignes SQL et les logs d'un client ? Sans réponse, Q-IT7 s'applique : le LLM ne reçoit aucun contenu.
- **Q-IT13** : `software-delivery.md` interdit toute écriture vers une source, sauf les branches d'agent (exigence 1). D850 admet les actions gouvernées. La réponse à un ticket demande la seconde lecture.
- **Q-IT14** : un flow déployé peut écrire au-dehors sans proposition. L'exigence 21 vaut-elle pour tous les flows, ou seulement pour les connecteurs marqués ?
- **Q-IT15** : où tourne PNeX pour ce produit ? Un cluster qui porte aussi un outil GitOps administrateur annule la protection de l'outpost.
- **Q-IT16** : quelle clé signe une action sensible (D1028) ? Clé matérielle FIDO2, ou clé SSH sur matériel.
