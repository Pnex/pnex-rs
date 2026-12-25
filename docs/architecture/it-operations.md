# Exploitation IT et sécurité : topologie, impact, exposition, demandes (D1001–D1030)

| | |
|---|---|
| **Statut** | **L'outpost est codé et sur `main` : lectures, outil isolé, accord et règles d'accord avec agent validateur, demande par l'IA, comparaison des deux journaux, écran de gestion (§ Interfaces). La topologie, les tickets et les incidents sont proposés, rien n'est codé.** De D1001 à D1030, seules D1017 à D1019, D1027, D1029 et D1030 ont du code, et D1028 en partie (modes `mfa` et `signed` à coder). D1325–D1345 (sauf celles d'autres documents) suivent les demandes et les choix de Shan. Q-IT8, Q-IT9, Q-IT20 et Q-IT21 attendent Shan, les autres questions sont tranchées. |
| **Numérotation** | D1001–D1030 réservées, toutes utilisées, plus D1325–D1331, D1334, D1336, D1337, D1344, D1345, D1490, D1500, D1512 et D1513, lots IT0–IT8, TK0–TK5 et OT1–OT6, questions Q-IT1–Q-IT22. |
| **Renvois** | `software-delivery.md` (D850–D866 : code → artefact → déploiement → CVE), `ontology.md` (D179 liens datés, D184 provenance, D190 packs), `pipelines.md` (OP1), `connectors.md` (OP2, D791–D797), `cases.md` §3.6 (chaînes causales D904–D911), `analysis.md` (OP5), `agents.md` (D780–D786, porte D833–D840), `operational-platform.md` (D998), benchmark `docs/journal/bench/agents-ops-correlation.md` et ses fiches (Coroot, Keep, HolmesGPT, Cartography, NetBox) |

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
| **Demande** | Ce qui déclenche une enquête : ticket, mail, alerte ou saisie. |
| **Outpost** | Programme installé près des sources privées. Il sort vers PNeX, prend une action et rend son résultat. |
| **Action de lecture** | Opération nommée de l'outpost, avec des paramètres typés : lire des logs, lister des pods, jouer une requête SQL. |
| **Requête nommée** | Requête au texte fixe, avec un nom, une version et des paramètres typés. Même notion que dans `connectors.md` §3.10, mais son texte vit ici dans la politique locale. |
| **Sonde** | Commande de vérification au texte fixe, jouée dans une VM, un conteneur ou un pod quand aucune API ne donne l'information. |
| **Constat** | Résultat daté d'une sonde ou d'une lecture, gardé dans le dossier d'enquête. |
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

Un flow réagit à la création d'un incident (`ontology_trigger`). Il lance un seul run par incident avec le nœud `agent_run`. L'org choisit l'agent, son environnement (donc son harnais), ses compétences et ses secrets, comme pour tout agent (`agents.md` §3.2). Le run lit la topologie, les signaux et les sources. Il rédige une explication et propose des actions. Toute écriture passe la porte de validation (D833). Une écriture vers une source externe suit le mode réglé par l'org (D1327), `human` par défaut.

### De la demande à la réponse

```mermaid
sequenceDiagram
  participant J as Origine de la demande
  participant F as Flow
  participant S as Sources lues
  participant A as Run d'enquête
  participant V as À valider
  J->>F: demande nouvelle ou modifiée
  F->>S: lectures communes (santé, erreurs, changements)
  F->>A: demande et résultats
  A->>S: autres requêtes nommées
  A->>V: diagnostic, preuves, brouillon de réponse
  V->>J: texte accepté, ou autonome selon D1327
```

Le flow joue d'abord les lectures que tout diagnostic demande. L'agent complète ensuite selon ce qu'il trouve. La demande est un texte de tiers : l'agent la lit comme une donnée, jamais comme une consigne.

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

L'outpost est la seule voie de PNeX vers une source privée (choix de Shan, 2026-12-16). Une source sans outpost reste hors d'atteinte. Une source qui a déjà une URL publique avec authentification garde son connecteur.

| Voie | Requête SQL complète | Entrée ouverte | Limite | Avis |
|---|---|---|---|---|
| Outpost dans le cluster | Oui | Aucune | Un programme à livrer et à mettre à jour | Retenu (D1018) |
| Redirection de port par l'API Kubernetes | Oui | Aucune | Le droit `pods/portforward` vise un pod, pas un port. Connexion fragile sur les gros transferts | Pour une personne, pas pour un serveur |
| Telepresence | Oui | Aucune | Démon root, DNS du poste modifié, un contexte à la fois | Pour une personne, pas pour un serveur |
| PostgREST derrière un ingress | Non : vues, filtres et fonctions seulement | Une API de la base | Une surface publique par cluster | Écarté (choix de Shan, 2026-12-16) |

### Faire le tour d'une panne

Une panne se comprend en croisant des lectures prises au même moment. Ce tableau donne les questions d'un SRE, dans l'ordre conseillé. « Public » désigne une source qui a déjà une URL : elle garde son connecteur.

| Question | Lecture | Voie | État |
|---|---|---|---|
| Qu'est-ce qui a changé juste avant ? | Déploiements, commits, version d'image, migrations jouées | GitOps et forge (public), `sql.select` | SQL codé |
| Le programme a-t-il redémarré, et pourquoi ? | État, code de sortie, `OOMKilled`, événements, sondes de vie | `k8s.list` | Codé |
| Que disait-il avant de mourir ? | Logs du conteneur précédent | `k8s.logs`, logs centraux (public) | Codé |
| Manque-t-il de mémoire, de processeur ou de disque ? | Limites et usage, volumes, inodes | Métriques (public), `k8s.list`, `command.run` | Limites et sondes codées |
| La base souffre-t-elle ? | Connexions, verrous, requêtes longues, retard du réplica, `autovacuum`, taille | `sql.select` sur `pg_stat_*` | Codé |
| Le cache souffre-t-il ? | Mémoire, évictions, commandes lentes, réplication | `redis.inspect` | Codé |
| Une file déborde-t-elle ? | Longueur, retard des consommateurs | `redis.inspect`, `sql.select`, API du courtier | Codé pour Redis et SQL |
| La sauvegarde est-elle arrivée, avec une taille normale ? | Dernier objet, taille, date | `s3.list` | Codé |
| Le fichier du client existe-t-il ? | Présence, taille, date | `s3.stat` | Codé |
| Le lecteur du client sait-il lire ce fichier ? | Type réel, chiffrement, conteneur, codec, dimensions, durée, fichier abîmé | `s3.probe` | Codé |
| Le service répond-il de l'intérieur ? | Code HTTP, durée, état de santé | `http.get` | Codé |
| Le réseau, le DNS ou le certificat sont-ils en cause ? | Résolution, port ouvert, date de fin du certificat | `net.check` | Codé |
| La configuration en place est-elle la bonne ? | Empreinte d'un fichier, nom et version des Secrets, jamais leur valeur | `file.stat` | Codé, sauf les Secrets |
| Un travail planifié a-t-il manqué son heure ? | Dernier succès des `CronJob`, des minuteurs `systemd` | `k8s.list`, `systemd.status` | Codé pour Kubernetes |
| Un tiers est-il en panne ? | Page d'état du fournisseur | Connecteur (public) | Existe |

Un flow peut jouer ces lectures ensemble dès l'ouverture du dossier. Chaque constat porte sa date, donc une frise montre ce qui a bougé en premier. Deux horloges décalées faussent cette frise : l'outpost doit aussi rendre l'écart entre son heure et celle de la source.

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
  V -->|mode mfa ou signed| C{Preuve d'une personne}
  C -->|absente ou fausse| X
  C -->|valide| D
  D -->|permis| E[Exécution]
  D -->|interdit| X
```

| Attaque | Ce que l'attaquant obtient | Ce qui l'arrête |
|---|---|---|
| PNeX compromis, demande une écriture | Rien | Politique locale, signature d'une personne (D1028), droits de la source |
| PNeX compromis, veut changer les règles | Rien | Aucun message ne modifie la politique (D1027) |
| PNeX compromis, demande des lectures permises | **Le résultat des requêtes déjà approuvées** | Texte fixe (D1019), colonnes retirées, plafonds par jour, alerte locale, coupure. Ce risque reste |
| Outpost compromis, veut remonter vers PNeX | De faux résultats pour son seul environnement | Identité sans droit d'API (D1029), résultat lu comme une donnée |
| Outpost compromis, veut s'étendre dans le cluster | Ce que ses identités de lecture lisent | Aucun droit sur les Secrets, commandes fermées par une règle d'admission (D1330), sortie réseau fermée |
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
| Lire un stockage objet, une sauvegarde | Présence, taille et date (D1329) | Contenu d'une sauvegarde (D1024) |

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
15. L'outpost ne doit accepter que des actions de lecture nommées. PNeX ne doit jamais envoyer une ligne de commande : le texte d'une sonde vit dans la politique locale.
16. L'interdiction d'écrire doit venir des droits de l'identité de lecture. Un filtre sur le texte d'une requête ne suffit pas.
17. L'identité de lecture ne doit lire aucun Secret Kubernetes. Elle ne doit exécuter dans un pod que les commandes déclarées, et le cluster doit refuser lui-même toutes les autres (D1330).
18. Toute lecture doit passer par une requête nommée. Une requête SQL doit viser un réplica, avec une durée, un nombre de lignes et une taille bornés.
19. Chaque action doit être inscrite avant son départ : demandeur, dossier, cible, requête, version. Sans ligne au journal, l'action ne part pas.
20. Le texte envoyé en réponse à une demande doit être celui que la personne a accepté, au caractère près. En mode autonome, il doit être celui que les contrôles ont lu.
21. Un connecteur doit pouvoir exiger un accord pour ses écritures. Le serveur doit alors refuser toute écriture sans proposition acceptée, flow compris. Aucun agent ne doit pouvoir changer ce réglage ni son propre mode.
22. Un secret de source ne doit jamais entrer dans le contexte du LLM ni dans un bac.
23. L'outpost doit tenir dans un seul pod sans droit root, aux ressources plafonnées. Il ne doit demander ni ingress, ni opérateur, ni CRD, ni droit sur tout le cluster. Son seul volume est un petit dossier pour son identité (choix de Shan, 2026-12-16).
24. L'outpost doit jouer une requête SQL à la fois, avec un nombre de connexions plafonné par le rôle de la base.
25. Un outpost doit s'arrêter sans effet sur l'application du client. Le retrait de son manifeste et de ses identités de lecture doit suffire à le supprimer.
26. Un opérateur doit pouvoir couper toutes les lectures d'un environnement par un seul geste, depuis le cluster et sans PNeX.
27. L'outpost doit refuser toute action absente de sa politique locale. Une politique vide ou illisible doit tout refuser.
28. Aucun message de PNeX ne doit pouvoir changer la politique, l'image, la version ni les secrets de l'outpost.
29. Une action doit porter un numéro unique, un environnement et une expiration. L'outpost doit refuser un numéro déjà vu.
30. L'outpost doit inscrire chaque demande dans son propre journal avant de la jouer, refus compris. Si le journal ne s'écrit pas, l'outpost doit tout refuser.
31. L'identité d'un outpost doit seulement prendre les actions de son environnement et rendre leur résultat.
32. PNeX doit borner et contrôler le format de chaque résultat, et ne jamais l'exécuter ni l'afficher en HTML.
33. Un diagnostic doit séparer les faits vérifiés, les hypothèses et ce qui n'a pas été vérifié.
34. « Tout fonctionne, voici ce qui a été contrôlé » doit être un résultat admis.
35. Une demande sans client, date ni utilisateur doit recevoir une demande d'informations, pas une enquête.
36. Chaque environnement doit avoir ses propres accès de lecture. Une fuite doit rester dans un seul environnement.
37. L'org doit pouvoir interdire à une même personne de préparer et d'accepter une écriture.
38. PNeX doit mesurer la part des brouillons envoyés sans retouche, le délai du premier diagnostic et la part des diagnostics confirmés à la clôture.
39. L'outpost ne doit jamais modifier la topologie qu'il observe (choix de Shan, 2026-12-16). Il ne doit créer, modifier ni supprimer aucun objet du cluster. Il est le seul service ajouté, et son retrait ne laisse rien (exigence 25).

## Décisions

D1001 à D1030 datent du 2026-11-24 au 2026-12-16. Le titre de chacune dit son état. Les questions tranchées fixent déjà des points des décisions proposées : lecteurs, pack commun, alertes, contenu des logs.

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

### D1017 — L'agent lit par des outils, jamais par un shell (codée)

Un agent reçoit la liste des requêtes nommées et des actions de lecture qu'il peut jouer. Le serveur vérifie chaque appel. Le secret reste au coffre.

### D1018 — Un outpost sortant, programme à part (codée)

L'outpost (`pnex-outpost`) est une crate de ce dépôt, `crates/pnex-outpost` (choix de Shan, 2026-12-16 : pas de projet séparé). Son binaire est distinct de `pnex-runner`. Le runner laisse le serveur choisir une image et une commande. Il crée des pods et lit les Secrets de son namespace. Près d'une production, ces droits donneraient le namespace à un serveur compromis.

L'outpost reprend seulement l'idée du runner : il sort, prend une action, rend un résultat. Il ne crée aucun pod. Il sert aussi de collecteur à D859 (Q-SD4).

### D1019 — Toute lecture est une requête nommée (choix de Shan, 2026-12-16)

Cette décision remplace le SQL libre. Une requête a un nom, une version, un texte fixe et des paramètres typés. Son texte vit dans la politique locale (D1027). PNeX envoie seulement le nom, la version attendue et les valeurs. Un PNeX compromis ne peut donc pas écrire sa propre requête.

```mermaid
stateDiagram-v2
  [*] --> proposee : l'agent écrit un SELECT
  proposee --> refusee : une personne refuse
  proposee --> relue : une personne accepte
  relue --> active : fusion dans le dépôt du client
  active --> active : jouée et journalisée
  active --> retiree : retrait de la politique
```

L'agent peut toujours écrire du SQL, mais comme une proposition. Rien ne s'exécute avant la fusion.

Les valeurs passent en paramètres liés, jamais par collage dans le texte. La base garde ses propres protections :
- un rôle sans droit d'écriture, qui n'est ni superutilisateur ni propriétaire
- le service du réplica, jamais le primaire
- `default_transaction_read_only`, `statement_timeout` et un plafond de lignes
- aucun droit sur les colonnes de mots de passe et de jetons.

Chaque exécution est auditée selon D1325. Le numéro d'action va aussi dans `application_name`, donc les logs de la base le montrent.

**Attention :** un réplica sert aussi de secours au primaire. Une requête longue peut retarder sa réplication ou être annulée. La durée permise reste donc courte.

### D1020 — Identités de lecture, une par cluster (proposée)

PNeX livre le manifeste d'un compte de service : `get`, `list`, `watch` et les logs des pods, dans les namespaces choisis. Il livre aussi le SQL du rôle de lecture et la règle du stockage objet. Le client les relit et les applique.

### D1021 — Autorité de certification par connecteur (proposée)

Un connecteur porte le certificat public de l'autorité privée de sa source. PNeX ne propose aucun réglage pour ignorer le contrôle TLS.

### D1022 — L'autonomie suit le risque (proposée)

| Niveau | Exemples | Qui décide |
|---|---|---|
| Lecture bornée | Santé, logs, requête nommée, présence d'un fichier | Personne, l'action est journalisée |
| Sortie d'information | Réponse à un ticket, fichier joint, export | Le mode réglé par l'org (D1327), une personne par défaut |
| Écriture | Donnée, configuration, redémarrage | Une personne habilitée, après un essai à blanc |

L'essai à blanc et l'exécution restent dans l'outil du client. PNeX prépare la demande et garde la décision.

### D1023 — Le texte accepté est figé (proposée)

L'écriture sortante lit aujourd'hui certaines valeurs au moment de l'envoi. Pour une réponse, elle doit envoyer la copie prise à l'acceptation.

### D1024 — Lire une sauvegarde par une action étroite (proposée)

L'action reçoit un environnement et un identifiant d'objet. Elle compare les sauvegardes, contrôle l'en-tête de chaque fichier et rend une archive au lien limité dans le temps. Le dump d'une base n'est pas une cible.

`rclone`, qui lit une sauvegarde chiffrée, est un outil isolé comme un autre (D1344). PNeX ne réécrit pas son format. Un outpost de sauvegarde sert un seul client. Son secret contient les mots de passe de chiffrement et une clé de stockage en lecture.

**Danger :** les mots de passe d'un fichier `rclone.conf` sont masqués, pas chiffrés. Toute personne qui lit le fichier peut les retrouver. Traitez-le comme un secret en clair.

### D1025 — Profil d'environnement (proposée)

Les clusters d'un même client diffèrent. Un profil donne, par environnement : le cluster, le namespace, la base, le stockage, l'organisation des logs et les actions permises. Les actions citent un rôle (« base principale »), jamais un nom de service.

### D1026 — Ticket et incident sont deux objets (proposée)

Le ticket reste celui de l'outil du client. Un incident peut avoir plusieurs tickets, ou aucun. Le type `work_item` gagne la priorité, l'environnement et l'échéance de réponse.

### D1027 — La politique vit chez le client (codée)

La politique est un fichier YAML, versionné dans le dépôt du client et relu comme du code. L'outpost la lit au démarrage. Il envoie son empreinte à PNeX, qui affiche les actions permises et signale un changement. Le sens inverse n'existe pas.

Les genres d'action sont compilés dans l'outpost. La politique les ouvre et les borne. L'outpost est générique par ce seul fichier : il ne contient aucun nom de client, de base ni de service.

Le genre `command.run` couvre un besoin que les autres genres ne couvrent pas. Le client y déclare une commande complète, et PNeX fournit seulement la valeur des paramètres :
- le chemin du binaire et chaque argument sont écrits dans la politique
- chaque paramètre a un type fermé : liste de valeurs, entier borné ou expression régulière
- une valeur ne peut pas commencer par `-`, et aucun shell n'est lancé
- le processus démarre avec un environnement vide (R10), une durée et une sortie bornées.

Ce genre sert aussi aux vérifications rares : certificat, DNS, port, file de messages, outil d'un éditeur. Une vérification ajoute ces règles :
- le client fournit l'outil, par une image dérivée ou un binaire de la machine. PNeX n'envoie jamais de programme ni de script
- la politique porte l'empreinte SHA-256 du binaire. Une empreinte différente refuse l'action
- un secret vient d'un fichier local nommé dans la politique. Il n'entre ni dans les arguments ni dans le journal
- la politique traduit le code de sortie : `ok`, `failed` ou `unknown`. Un code non prévu donne `unknown`
- le processus tourne sans droit root, sur un disque en lecture seule.

Une vérification fréquente devient un genre compilé, plus simple à borner.

Ce genre est fermé par défaut. **Danger :** un interpréteur (`sh`, `python`, `psql`) ne doit pas recevoir de paramètre dans son code ou sa requête. L'outpost ne peut pas le détecter, la revue doit le refuser. **Danger :** une commande déclarée qui écrit donne une écriture à PNeX. La revue de la politique doit le vérifier.

### D1028 — Préparer, valider, exécuter (codée en partie, demande de Shan du 2026-12-16)

L'agent ou une personne prépare une action : requête nommée, valeurs, cible, dossier et raison. L'action devient une proposition dans « À valider ». Après l'accord, PNeX l'envoie telle quelle à l'outpost. Une valeur corrigée crée une nouvelle proposition.

```mermaid
sequenceDiagram
  participant A as Agent
  participant V as À valider
  participant H as Personne
  participant O as Outpost
  A->>V: action préparée, raison, dossier
  V->>H: texte, valeurs, cible
  H->>V: accepte ou refuse avec un motif
  V->>O: action acceptée, inchangée
  O->>O: contrôle la politique
  O->>V: résultat et numéro d'audit
```

La politique locale fixe le mode de chaque action :

| `approval` | Qui décide | Usage |
|---|---|---|
| `none` | Personne, l'action est auditée | Lecture courante et sans donnée sensible |
| `pnex` | Une personne ou plusieurs, dans « À valider » | Lecture sensible ou lourde |
| `mfa` | Une personne, qui se reconnecte avec sa MFA pour cette action | Requête inédite, lecture très sensible |
| `signed` | Une personne, avec sa clé matérielle | Plus tard, pour les écritures |

Le mode se règle par action, par cible ou pour tout l'environnement (choix de Shan, 2026-12-16). Le réglage le plus précis gagne. Sans mode écrit, l'outpost applique `pnex`. PNeX peut demander un mode plus strict, jamais un mode plus souple.

**Attention :** l'outpost ne peut pas vérifier un accord `pnex`, car PNeX le déclare. Ce mode protège d'une erreur de l'agent, pas d'un serveur compromis.

En mode `mfa`, l'outpost vérifie lui-même un jeton d'identité OIDC, sans croire PNeX :

```mermaid
sequenceDiagram
  participant H as Personne
  participant P as PNeX
  participant I as Fournisseur d'identité
  participant O as Outpost
  H->>P: accepte l'action
  P->>I: nouvelle connexion, nonce = empreinte de l'action
  I->>H: demande la MFA
  I-->>P: jeton signé
  P->>O: action et jeton
  O->>O: contrôle signature, nonce, date, MFA, personne
```

- Le `nonce` est l'empreinte de l'action exacte. Le jeton ne vaut pour aucune autre action.
- `prompt=login` force une connexion nouvelle. `auth_time` date de 5 minutes au plus.
- `amr` contient une valeur permise par la politique. `aud` est un client OIDC réservé aux accords.
- La politique liste les personnes par `sub` et donne l'émetteur. L'outpost lit les clés publiques chez l'émetteur, jamais par PNeX.

Tout fournisseur OIDC convient. Rauthy, déjà livré avec PNeX, donne ces champs (code 0.38.0 lu le 2026-12-16, la version livrée est 0.36.2, à contrôler).

**Attention :** chez Rauthy, `amr = mfa` dit que le compte possède une clé d'accès. Ce champ ne dit pas qu'elle a servi à cette connexion. Réglez `force_mfa` sur le client réservé, et prouvez par un test que la connexion forcée demande bien la clé.

**Danger :** le mode `mfa` ne protège plus si PNeX et le fournisseur d'identité tombent ensemble. Un PNeX compromis peut aussi afficher un texte et en faire approuver un autre. Le mode `signed` couvre ces deux cas, car la personne lit et signe hors de PNeX. Il reste donc la condition d'une future écriture.

Une nouvelle requête nommée suit le même écran. Une fois acceptée, PNeX rend le bloc YAML à fusionner dans le dépôt du client. L'accord dans PNeX ne la rend pas active.

La première version de l'outpost ne contient aucune écriture. Le mode `signed` est une condition pour en ajouter une.

### D1029 — Une identité étroite par outpost (codée)

L'outpost reprend l'enrôlement de l'agent edge (`edge.md` §3.5) : code à usage unique, empreinte de la CA, certificat client. Il crée sa clé privée sur place, et elle n'en sort jamais. Le certificat client dure 30 jours et se renouvelle chaque jour. L'ancien cesse de marcher dès que le nouveau est vu. L'outpost garde sa clé et son certificat dans un petit dossier à lui (choix de Shan, 2026-12-16). L'outpost vérifie le serveur avec l'autorité inscrite dans sa politique. L'identité n'ouvre ni l'API, ni le MCP, ni un autre environnement. PNeX la révoque en un geste.

### D1030 — Un binaire, un fichier, trois emballages (codée)

Le même binaire statique et le même YAML servent partout. `deploy/outpost/build-dist.sh` le construit, avec les outils de l'agent edge. Chaque emballage est essayé contre le vrai serveur sur le banc local (`deploy/outpost/bench/run.sh`) :

| Lieu | Emballage | Essai |
|---|---|---|
| Kubernetes | `deploy/outpost/chart` | `run.sh test`, `cluster`, `stores`, `cnpg` |
| Docker | `deploy/outpost/compose.yaml`, même image | `run.sh docker` |
| VM | `deploy/outpost/pnex-outpost.service` | `run.sh vm`, sur Debian 12 |

**Danger :** ne montez jamais `docker.sock` dans l'outpost. Ce fichier donne les droits root sur la machine. L'outpost n'a donc aucun genre d'action Docker.

Une différence est obligatoire. L'agent edge télécharge son binaire et la somme de contrôle depuis le même serveur PNeX. Un serveur compromis peut donc fournir un faux binaire avec une somme juste. Le binaire et l'image de l'outpost portent une signature faite hors de PNeX. L'installation la vérifie avec une clé publique obtenue par une autre voie. L'outpost ne se met jamais à jour seul. Aucun binaire n'est publié et aucune image ne reçoit de numéro de version avant l'accord d'une personne.

Le pipeline `.github/workflows/images.yml` publie et signe avec `cosign`, sur un tag `v*`, toutes les images et les binaires de l'outpost (choix de Shan du 2026-12-17).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  T[Tag v*] --> B[Images sans version]
  B --> A{Accord de Shan}
  A -->|oui| S[Signature et contrôle]
  S --> D[Image sur Docker Hub]
  S --> R[Binaires sur la release GitHub]
```

- Chaque CI verte de `main` publie aussi `main-<commit>`, `main` et `latest` par `images.yml`, comme les autres images (choix de Shan du 2026-12-17). Elles portent la signature automatique de D1343 (`security.md`), pas celle de la clé. **Attention :** elles servent aux essais, jamais à un client.
- La clé privée et son mot de passe sont dans l'environnement GitHub `outpost-release`. Seul un tag `v*` l'ouvre, après l'accord d'une personne.
- Le job qui lit la clé n'emploie aucune action d'un tiers. Il contrôle la somme de `cosign` avant de l'employer.
- La clé publique est dans `deploy/outpost/cosign.pub`. Le client la reçoit aussi par une autre voie.
- L'image s'appelle `docker.io/shanisma/pnex-outpost-rs:<version>`. La clé signe cette version.

```bash
# Chez le client, avant d'installer.
cosign verify-blob --key cosign.pub \
  --bundle pnex-outpost-SHA256SUMS.sigstore.json pnex-outpost-SHA256SUMS
sha256sum --check --ignore-missing pnex-outpost-SHA256SUMS
cosign verify --key cosign.pub docker.io/shanisma/pnex-outpost-rs@sha256:<empreinte>
```

`cosign` inscrit chaque signature dans un journal public. Ce journal reçoit l'empreinte et la clé publique, jamais le fichier.

**Danger :** si la clé fuit, ou si le compte GitHub d'un administrateur est volé, un tiers peut signer un faux outpost. Faites une nouvelle clé et donnez la nouvelle clé publique à chaque client.

### D1325 — Tout ce qui touche un outpost est audité (demande de Shan, 2026-12-16)

```mermaid
sequenceDiagram
  participant P as PNeX
  participant O as Outpost
  participant S as Source
  participant L as Logs du client
  P->>P: inscrit la demande
  P->>O: action numérotée
  O->>L: demande reçue, acceptée ou refusée
  O->>S: lecture
  O->>L: fin, durée, nombre de lignes
  O->>P: résultat
```

Deux journaux portent le même numéro d'action. PNeX tient le sien (`external_calls`, D1238, à compléter). L'outpost écrit le sien en JSON sur sa sortie standard, et le collecteur de logs du client l'emporte. PNeX n'a aucun droit d'écriture ni de suppression sur ce second journal.

| Famille | Événements |
|---|---|
| Actions | Demandée, refusée avec son motif, commencée, finie, en erreur, expirée |
| Politique | Chargée, changée, illisible, avec l'empreinte avant et après |
| Identité | Enrôlement, renouvellement, révocation, échec de connexion |
| Programme | Démarrage, arrêt, version, plafond atteint |

| Question | Champ d'une action |
|---|---|
| Qui | Personne, ou agent avec la personne ou le flow qui l'a lancé |
| Quoi | Genre, nom et version de l'action, empreinte du texte, paramètres |
| Quand | Réception, début et durée |
| Où | Outpost, environnement et cible |
| Pourquoi | Dossier et demande d'origine (D1326) |
| Résultat | État, nombre de lignes, taille |

- Un paramètre marqué `sensitive` dans la politique est masqué. Les données lues et les secrets n'entrent jamais au journal.
- Les plafonds et les numéros déjà joués survivent à un redémarrage (`usage.json`, à côté de l'identité). Un plantage en pleine lecture compte le maximum de lignes. Si ce fichier est illisible, l'outpost ne démarre pas. S'il ne peut pas l'écrire, il ne joue rien (`usage_not_kept`).
- Chaque ligne porte un rang et l'empreinte de la ligne précédente. Une ligne retirée ou changée se voit.
- PNeX compare les deux journaux chaque heure (choix de Shan, 2026-12-18). Le collecteur du client envoie le journal de l'outpost dans un flux OpenObserve de l'org. Un Admin donne le nom de ce flux (`journal_stream`).
- La comparaison a une heure de retard, pour laisser le collecteur livrer. Une action finie dans PNeX sans ligne au journal, ou une ligne pour une action inconnue de PNeX, prévient les Admins de l'org dans la cloche.
- La comparaison lit au plus 10 000 lignes par heure et par outpost. Elle ne vérifie pas encore la chaîne des empreintes.
- PNeX efface les lignes lues après une durée réglée par environnement : 24 heures par défaut, 30 jours au plus (choix de Shan, 2026-12-16). Le journal des demandes reste 90 jours.

**Attention :** l'outpost connaît la personne par ce que PNeX lui dit. Si PNeX est compromis, ce nom peut être faux. Seule une action en mode `mfa` ou `signed` (D1028) le prouve.

### D1328 — Le compte de lecture d'une base (demande de Shan, 2026-12-16)

Une base a souvent déjà un compte dans un Secret. CloudNativePG, par exemple, crée `<cluster>-app` avec `username` et `password`, et un service `<cluster>-ro` vers les réplicas. L'outpost peut employer ce Secret sans le copier.

| Compte | Réglage | Avis |
|---|---|---|
| Rôle de lecture dédié (`postgres-reader.sql`, D1020) | `username` et `password_file` | Conseillé : la base ferme elle-même les colonnes |
| Compte de l'application déjà présent | `username_file` et `password_file`, clés choisies dans le Secret | Accepté sur un réplica |
| Superutilisateur | Aucun | Refusé par l'outpost |
| Secret du coffre de PNeX | Aucun | Écarté (choix de Shan, 2026-12-16) : l'exigence 28 reste entière |

- L'outpost vise le service des réplicas. Un primaire est refusé sans `allow_primary: true`.
- Le chart monte seulement les clés nommées d'un Secret.
- Un superutilisateur peut lire les fichiers du serveur et lancer un programme, même sur un réplica.

**Attention :** le compte de l'application lit toutes les colonnes. Seul le texte fixe de la politique protège alors les mots de passe et les jetons. Relisez chaque requête avec ce point en tête.

### D1329 — Lire l'état du stockage objet et du cache (demande de Shan, 2026-12-16)

| Genre | Rend | Ne rend jamais |
|---|---|---|
| `s3.list` | Nom, taille et date des objets d'un dossier, les plus récents d'abord | Le contenu |
| `s3.stat` | Taille et date d'un objet. Aucune ligne si l'objet est absent | Le contenu |
| `s3.probe` | Type réel d'un fichier et fiche technique d'un média (D1513) | Le contenu, le titre, le lieu et les autres métadonnées |
| `redis.inspect` | Mémoire, réplication, latence, longueur d'une file, retard d'un groupe, nom des commandes lentes | Une valeur stockée, les arguments d'une commande lente |

- `redis.inspect` accepte une liste fermée de commandes, écrite dans le code (`crates/pnex-outpost/src/redis.rs`). `GET`, `KEYS` et `CONFIG` n'y sont pas.
- Chaque mot d'une commande reste séparé. Une valeur ne devient donc jamais une commande.
- Un primaire Redis ou Valkey est refusé sans `allow_primary: true`.
- Une valeur vide ou avec un `/` est refusée : elle listerait un autre dossier.
- Un dossier de plus de 50 000 objets est refusé (`prefix_too_wide`). Une liste coupée cacherait l'objet le plus récent.
- Le client doit créer une clé S3 limitée à `s3:ListBucket` et `s3:GetObject` sur un bucket, et un compte Valkey limité aux commandes ouvertes.

**Attention :** S3 n'a pas de droit séparé pour la taille et la date. La clé de `s3.stat` peut donc lire le contenu. L'outpost ne le demande jamais.

### D1513 — La fiche technique d'un média, sans le média (choix de Shan, 2026-12-23)

Une vidéo peut exister et rester illisible pour un lecteur : son codec est la cause. `s3.probe` donne ce codec sans envoyer la vidéo à PNeX.

```mermaid
sequenceDiagram
  participant P as PNeX
  participant O as Outpost
  participant S as Stockage objet
  participant F as ffprobe isolé
  P->>O: Lecture nommée, nom du fichier
  O->>S: Taille et date de l'objet
  O->>F: Adresse locale à usage unique
  F->>O: Demande une partie du fichier
  O->>S: Lit cette partie
  O-->>F: Octets
  F-->>O: Fiche technique
  O-->>P: Une ligne par piste
```

- L'outpost lit d'abord les 4 premiers Ko et donne le type réel (`type`), quel que soit le nom du fichier. Un PDF, un texte ou une archive s'arrête là. Une image, un son, une vidéo ou un type inconnu passe par `ffprobe`.
- La politique nomme un outil isolé (D1344) qui contient `ffprobe`. Cet outil ne reçoit ni la clé du stockage, ni son adresse.
- L'outil se connecte en TCP à un seul numéro de port : celui du relais local de l'outpost. UDP est fermé. Les `ports` de la politique ne comptent pas pour cette lecture.
- Le noyau contrôle le port, pas la machine. La règle réseau du client doit donc limiter les sorties de l'outpost, comme celle du chart.
- Le relais sert un seul objet, pendant la durée de la lecture, et seulement au compte de l'outpost. Un autre compte de la machine ne reçoit rien. Sur une VM, donnez donc à l'outpost un compte à lui.
- Au-delà de 64 Mo lus, la lecture s'arrête (`file_too_long`). Si l'objet change pendant la lecture, elle échoue (`changed_while_read`).
- L'outpost réécrit la réponse. Une ligne contient la clé, la taille, la date, le type, le conteneur, la durée, le genre de piste, le codec et les dimensions. Un mot inattendu devient vide.
- `encryption` sépare un fichier chiffré d'un fichier abîmé :

| Valeur | Sens |
|---|---|
| `declared` | Le format le dit : PDF, archive ZIP ou document bureautique protégé, piste protégée d'un MP4, OpenSSL, `age`, PGP, `rclone`, LUKS, Ansible Vault |
| `suspected` | Aucun type connu et des octets sans ordre. Le fichier est chiffré, ou compressé dans un format inconnu |
| vide | Aucun signe de chiffrement dans les parties lues |

- L'outpost ne déchiffre rien et ne reçoit aucune clé de déchiffrement.
- `readable` porte sur l'en-tête. Un fichier abîmé ou coupé après son en-tête reste `readable: true`, par exemple une vidéo dont l'envoi s'est arrêté.
- Un en-tête abîmé rend `readable: false`. Un type que `ffprobe` n'ouvre pas rend `readable` vide : l'outpost ne sait pas. Un objet absent ne rend aucune ligne.
- Une liste de lecture est refusée : elle nomme d'autres adresses.

**Danger :** la clé du stockage peut lire le contenu, comme pour `s3.stat`. Limitez-la au dossier des médias utiles, et écrivez ce dossier en dur dans `key`.

### D1330 — Les sondes (choix de Shan, 2026-12-16)

Un SRE garde dans sa tête, ou dans un script, des commandes que nulle API ne remplace. Une sonde donne à cette commande un nom, une version et une trace. Elle emploie le genre `command.run` et ses règles (D1027).

```yaml
- use: command.run
  name: config-hash
  version: 1
  target: cluster
  selector: app=api
  argv: [/usr/bin/sha256sum, /etc/app/config.yaml]
  timeout_secs: 5
```

- PNeX garde un constat : date, cible, nom et version de la sonde, code de sortie, empreinte de la sortie et texte borné.
- Deux constats se comparent : « ce fichier a changé entre hier et la panne ».
- La personne choisit les constats à garder dans le dossier. Les autres suivent la durée d'effacement de l'environnement (D1325).
- Un agent peut proposer une sonde à partir d'un script existant. Une personne la fusionne dans la politique, comme une requête (D1019).

**Danger :** une commande de lecture peut rendre un secret (`env`, `cat` d'une configuration). Une sonde doit rendre une empreinte ou des champs choisis, jamais un fichier de secrets.

**Danger :** ne calculez pas l'empreinte d'un fichier qui contient un mot de passe, ni par `file.stat`, ni par une commande. Qui connaît le reste du fichier peut deviner un mot de passe faible, essai après essai, avec la taille et l'empreinte.

| Lieu | Comment la sonde s'exécute | Droit nécessaire |
|---|---|---|
| VM | Processus enfant de l'outpost, sans root, système de fichiers en lecture seule | Lecture des dossiers ouverts par l'unité `systemd` |
| Docker | Dossiers du conteneur observé montés en lecture seule dans l'outpost | Aucun accès au socket Docker, qui vaut root sur l'hôte |
| Pod | `exec` de l'API Kubernetes, borné par une règle d'admission | `pods/exec` dans les namespaces de la politique, fermé par défaut |

Le genre est codé pour les pods. Les VM et Docker viennent ensuite.

Un droit `pods/exec` ouvre toutes les commandes : un `Role` ne connaît pas leur texte. Le chart pose donc une `ValidatingAdmissionPolicy` (Kubernetes 1.30 au moins), déduite de la politique. Elle compare le namespace, la commande entière et le conteneur nommé. Elle refuse aussi l'entrée standard, `attach` et la redirection de port.

```mermaid
sequenceDiagram
  participant P as PNeX
  participant O as Outpost
  participant K as API Kubernetes
  P->>O: sonde config-hash
  O->>K: commande témoin, jamais déclarée
  K->>O: refus : la règle est en place
  O->>K: commande déclarée
  K->>O: sortie et code de sortie
  O->>P: constat daté
```

- Sans refus de la commande témoin, l'outpost ne joue rien (`exec_not_locked`).
- Le cluster refuse donc une commande non déclarée, même si l'outpost est compromis. Une personne avec ses propres droits n'est pas touchée.
- Cette règle est un objet du cluster entier : un administrateur du client doit installer le chart. Il emploie `helm upgrade --install --atomic` : une installation à moitié faite laisserait le droit `exec` sans la règle.
- Dans un pod, `argv` n'accepte aucun paramètre. Seul le sélecteur en accepte, et une valeur ne nomme qu'une étiquette.
- La règle ne voit pas les étiquettes d'un pod. Un outpost compromis peut donc jouer une commande déclarée dans un autre pod du même namespace.
- Après le délai, l'outpost ferme la connexion, mais Kubernetes peut laisser la commande finir. Déclarez une commande qui se termine seule, au besoin avec `/usr/bin/timeout`.
- Une image sans la commande demandée ne peut pas la jouer (`command_not_started`).

La plupart des images durcies (`distroless`, Chainguard) ne contiennent ni shell ni outil (remarque de Shan, 2026-12-16). Une sonde dans un pod sert donc surtout à lancer un binaire que l'application livre déjà. Les autres vérifications sont compilées dans l'outpost et ne demandent aucun outil dans l'image observée :

| Besoin | Genre compilé | Rend | Ce qu'il faut |
|---|---|---|---|
| Le service répond-il ? | `http.get` | Code HTTP, durée, et les champs JSON nommés dans la politique | Une sortie réseau vers le service |
| DNS, port, certificat | `net.check` | L'étape qui échoue (`name`, `port`, `tls`), le motif, la date de fin du certificat même expiré | Une sortie réseau vers la cible |
| Un fichier a-t-il changé, existe-t-il ? | `file.stat` | Taille, date et empreinte, jamais le contenu | Le ConfigMap ou le volume monté en lecture seule dans l'outpost. Même principe pour Docker et une VM |

- Un échec de ces contrôles est une réponse, pas une erreur : la lecture réussit et sa ligne dit ce qui a échoué.
- `http.get` ne suit aucune redirection et n'envoie aucun identifiant.
- `file.stat` refuse un lien qui sort du dossier. Le noyau fait ce contrôle (Linux 5.6 au moins).
- `net.check` ne lit pas le certificat d'un service qui passe en TLS après un échange en clair, comme PostgreSQL.

Le débogage par conteneur éphémère (`kubectl debug`) est écarté (choix de Shan, 2026-12-16) : il modifie un pod qu'un outil GitOps gère (exigence 39).

### D1331 — Lire l'état d'un cluster (demande de Shan, 2026-12-16)

| Genre | Rend | Ne rend jamais |
|---|---|---|
| `k8s.list` | Pods, événements, déploiements, travaux, tâches planifiées, volumes, services : état, dernier code de sortie, motif (`OOMKilled`), images, limites, type, ports et adresses d'un service | Variables d'environnement, Secrets, ConfigMaps |
| `k8s.logs` | Dernières lignes d'un groupe de pods, ou celles du conteneur mort (`previous: true`) | Un fichier du pod |

Le chart déduit le `Role` de chaque namespace des actions de la politique. Sans action Kubernetes, le pod n'a ni compte de service ni jeton.

- Chaque pod d'un groupe reçoit la même part des lignes. Un premier pod bavard ne cache pas les autres.
- Si un pod a plusieurs conteneurs, la politique doit nommer le sien (`container_expected`).
- Une réponse trop grande est refusée (`answer_too_large`), pour tenir dans la mémoire de l'outpost.
- Kubernetes ne sait pas limiter un `Role` à des étiquettes ni à des champs. Un outpost compromis lit donc l'objet complet des pods du namespace, avec les variables écrites en clair. Mettez les secrets dans un Secret, jamais dans une variable en clair.

**Attention :** un log ou un message d'événement peut contenir une donnée personnelle ou un secret écrit par l'application. Le réglage de Q-IT7 décide si un LLM le reçoit.

### D1334 — L'outpost annonce ses lectures (choix de Shan, 2026-12-17)

L'outpost envoie à PNeX la liste des lectures que sa politique permet. Une personne choisit alors dans une liste, au lieu de taper un nom.

| Annoncé | Jamais annoncé |
|---|---|
| Nom et version de la lecture | Texte de la requête, commande, chemin |
| Paramètres : nom, type, valeurs d'un choix, description | Cible (son nom part avec une réponse, D1490), adresse, compte |
| Besoin d'un accord | Valeur par défaut : le paramètre devient seulement facultatif |

- L'outpost envoie la liste à son démarrage, jusqu'à la première réponse du serveur. Une politique modifiée demande un redémarrage.
- La liste ne donne aucun droit. La politique décide toujours, au moment de jouer la lecture.
- Toute personne qui a `outposts:read` voit la liste.

**Attention :** un nom de lecture, une valeur de choix et une description quittent le réseau privé. N'y écrivez ni client, ni serveur, ni donnée personnelle.

Dans un dossier, « Demander une lecture » ouvre le choix de l'outpost, puis de la lecture. La réponse se pose sur la ligne « Lectures » de la frise, à la date de sa fin. Le droit `outposts:run` est nécessaire.

Le graphe du dossier montre ce que les lectures ont regardé (D1490). Une ligne de la réponse n'y entre jamais seule. Une personne choisit des lignes de la réponse, puis « Retenir » en fait un événement. L'événement prend la date de ces lignes. Si elles n'ont pas de date, il prend celle de la lecture. Sa note cite la lecture et garde les lignes choisies, dans la limite de 4000 caractères.

**Danger :** une ligne retenue reste dans le dossier après l'effacement de la lecture. L'assistant peut la lire dans la note, même si l'outpost ferme ses lignes à l'IA (D1337). L'écran le dit à côté du bouton.

### D1490 — Le graphe montre ce que les lectures ont regardé (choix de Shan, 2026-12-21)

Chaque réponse d'un outpost dit ce que la lecture a regardé. C'est une liste de choses. Une chose a un identifiant, un genre, un nom et la chose qui la contient. Le graphe du dossier la dessine sous l'environnement. PNeX ne connaît aucun genre : une nouvelle source n'y demande aucun code.

```mermaid
---
config:
  layout: elk
---
flowchart TD
  E[Environnement] --> C[Cible kubernetes]
  E --> D[Cible postgres]
  E --> S[Cible s3]
  C --> N[Namespace]
  N --> W[Deployment]
  W --> P1[Pod]
  W --> P2[Pod]
```

- C'est un affichage seulement. Aucun objet n'est écrit dans l'ontologie, et aucun pack n'est nécessaire. Le pack `it_topology` (D1003) reste la cible pour une topologie suivie dans le temps.
- Une cible sans parties connues (`postgres`, `s3`, `redis`, `http`, `net`, `files`, `tool`) donne un seul nœud.
- Plusieurs lectures complètent le même arbre. Quand deux lectures donnent un contenant différent, le plus proche reste.
- Un clic sur un nœud ouvre la dernière lecture qui l'a vu.
- PNeX garde les choses avec la lecture, 90 jours au plus. Un pod supprimé reste donc visible après l'effacement des lignes. Le graphe ne dit pas qu'il a disparu.
- Le serveur refuse une liste de plus de 1000 choses, ou une chose dont le contenant n'est pas donné avant elle.
- L'assistant ne reçoit pas cette liste.

**Attention :** le nom de la cible dans la politique et le nom des objets du cluster quittent le réseau privé avec la réponse. L'adresse, le compte, la base et le bucket n'en font jamais partie. N'écrivez pas de donnée personnelle dans un nom de cible.

**Attention :** un outpost d'avant cette version n'envoie pas la liste. Le graphe reste vide pour ses lectures. Mettez à jour PNeX, puis l'outpost, et demandez la lecture de nouveau.

### D1336 — L'accord avant une lecture (mode `pnex` de D1028, 2026-12-17)

```mermaid
sequenceDiagram
  participant A as Demandeur
  participant V as À valider
  participant B as Autre personne
  participant O as Outpost
  A->>V: lecture, valeurs, dossier, raison
  B->>V: accepte ou rejette
  V->>O: lecture inchangée, numéro de la proposition
  O->>V: réponse, posée sur la frise du dossier
```

- Le demandeur n'accepte jamais sa propre demande. Une organisation d'une seule personne ne peut donc pas utiliser ce mode.
- La personne qui accepte doit avoir `proposals:decide` et `outposts:run`. Elle ne corrige pas les valeurs : une autre valeur est une autre demande.
- L'accord et la mise en file sont dans la même transaction. Deux accords simultanés envoient une seule lecture.
- Une demande sans décision expire après 24 heures, sauf si sa règle fixe une autre durée (D1345). Un rejet ne bloque pas une nouvelle demande.
- Les deux journaux gardent le numéro de la proposition.

### D1345 — Les règles d'accord par lecture (choix de Shan, 2026-12-17)

Une lecture d'outpost suit les mêmes modes qu'un outil d'agent (`agents.md`, D563). L'admin règle chaque lecture dans l'outpost (`approvals`). La clé `*` vaut pour toutes les lectures sans règle propre.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  L[Lecture demandée] --> P{Politique locale}
  P -->|accord exigé| E{Étapes de la règle}
  P -->|libre| R{Règle de PNeX}
  R -->|required| E
  R -->|aucune| A[Appel automatique]
  E -->|aucune| U[Une personne valide]
  E -->|plusieurs| C[Chaque étape valide, dans l'ordre]
  U & C --> A
```

| Mode | Réglage |
|---|---|
| Appel automatique | `approval: none` dans la politique, et aucune règle `required` |
| Validation | Accord exigé par la politique ou par `required: true` |
| Validation en chaîne | `routing.approval` : les étapes de `proposals.md` D1064 |
| Avis, rappel, relève, expiration | `routing` : `assignee`, `remind_in_s`, `due_in_s`, `escalate_to`, `expires_in_s` (D1063) |

- **PNeX ajoute, il n'enlève rien.** Une règle ne lève jamais un accord exigé par la politique locale. L'outpost refuse une lecture sans cet accord, même si PNeX est compromis.
- Une lecture soumise à une règle `required` et demandée sans accord est refusée (`outpost-approval-required`). Le contrôle est dans le serveur.
- Un destinataire qui a quitté l'org ne bloque pas la demande : elle attend dans « À valider », sans avis. Un approbateur d'une étape qui a quitté l'org bloque la demande : une étape ne disparaît jamais seule.
- Le droit de régler est `outposts:manage`. Être prévenu ne donne aucun droit de valider.
- **Doute** : un agent ou une personne peut demander un accord pour une lecture automatique, avec une raison. La demande suit alors les étapes de la règle.
- **Agent validateur** : la première étape d'une règle peut être un agent interne (D563, `agents.md` D836). Il lit la demande comme une donnée et répond `ACCEPT` ou `REJECT`. Un refus rejette la demande. Un accord sans étape suivante envoie la lecture. Sinon, l'étape suivante décide.
- La lecture part toujours au nom du demandeur. Le validateur n'a besoin d'aucun droit sur les outposts : un Admin l'a nommé dans la règle.
- Une personne décide à la place du validateur dans ces cas : réponse illisible, validateur disjoncté (D839), validateur demandeur ou dans la chaîne du demandeur (D837), run impossible.

### D1337 — L'outil de lecture de l'agent (D1017 et Q-IT7 appliquées aux outposts, 2026-12-17)

| Outil | Effet | Droit |
|---|---|---|
| `list_outpost_reads` | Liste les outposts et les lectures annoncées (D1334) | `outposts:read` |
| `ask_outpost_read` | Demande une lecture annoncée, pour un dossier, et attend 20 secondes au plus | `outposts:run` |
| `case_outpost_reads` | Liste les lectures d'un dossier, ou en rend une | `outposts:run` |

- L'assistant agit avec les droits de la personne. Un agent interne agit avec ceux de son compte, qui n'a pas `outposts:run` par défaut.
- L'agent choisit un nom et des valeurs. Il n'écrit jamais de requête ni de commande. La politique locale, les plafonds et les deux journaux s'appliquent comme pour une personne.
- `requested_by` dit qui demande : `assistant:<utilisateur>` ou `agent:<id>`.
- Une lecture en mode `pnex` passe par « À valider » (D1336). La personne qui utilise l'assistant ne peut pas accepter cette demande.
- Par défaut, le LLM reçoit l'état et le nombre de lignes, jamais les lignes. Les lignes d'une lecture s'ouvrent seulement si deux réglages le permettent (D1512) :
  - l'administrateur de l'org ouvre l'outpost, avec `llm_rows` ;
  - la ligne de la lecture, dans la politique, ouvre ses lignes : `rows: open`, ou la nature de la lecture si le champ manque.
- Les lignes ouvertes sont bornées à 16 000 caractères par lecture. Elles sont un contenu non fiable : après elles, une écriture de l'assistant attend la personne, et un agent interne perd son autonomie (D840).

**Danger :** avec `llm_rows`, les données lues partent chez le fournisseur LLM de l'org. Ce que la réponse de l'IA en cite reste dans la conversation ou dans le rapport après l'effacement des lignes. Ouvrir ce réglage seulement si la politique masque les données personnelles et les secrets.

### D1512 — Les lignes s'ouvrent lecture par lecture (choix de Shan, 2026-12-23)

La ligne d'une lecture, dans la politique de l'outpost, dit si l'IA et les flows peuvent recevoir ses lignes : `rows: open` ou `rows: closed`. Si le champ manque, la nature de la lecture décide (choix de Shan, 2026-12-23) :

| Défaut | Lectures | Raison |
|---|---|---|
| `open` | `k8s.list` sauf `events`, `s3.list`, `s3.stat`, `s3.probe`, `redis.inspect`, `net.check`, `file.stat` | Un état structuré, que l'outpost a déjà élagué |
| `closed` | `sql.select`, `k8s.list` de `events`, `k8s.logs`, `http.get`, `command.run`, `tool.run` | Des données métier ou du texte libre, donc une voie d'injection vers l'IA |
 La personne qui tient la source décide, et la revue de la politique voit ce choix. L'outpost annonce ce choix avec la lecture (`rows_open`). Le réglage `llm_rows` de l'org reste exigé : le second réglage resserre, il n'élargit jamais. Une personne voit toujours les lignes dans le dossier.

### D1500 — Un flow demande une lecture (choix de Shan, 2026-12-21)

Le nœud `outpost_read` demande une lecture annoncée, attend sa fin et donne la réponse au message suivant. La lecture se range dans le dossier d'une clé (D1326).

```mermaid
sequenceDiagram
  participant F as Flow
  participant P as PNeX
  participant V as À valider
  participant O as Outpost
  F->>P: valeurs, clé et titre du dossier
  P->>P: retrouve le dossier de la clé, ou l'ouvre
  alt lecture libre
    P->>O: lecture
    O->>P: réponse
    P->>F: état, nombre de lignes, dossier
  else accord exigé
    P->>V: demande
    P->>F: waiting_for_approval, sans attendre
  end
```

- L'outpost, la lecture et sa version sont écrits dans le nœud. Un message donne seulement les valeurs, la clé et le titre.
- La même clé retrouve toujours le même dossier, même archivé. Le nœud emploie la clé des dossiers de surveillance (`watch_key`, D429).
- `requested_by` nomme le flow : `flow:<id>@<version>:<nœud>`. La politique, les plafonds et les deux journaux s'appliquent comme pour une personne.
- La personne qui déploie doit avoir `outposts:run`. PNeX contrôle ce droit au déploiement, puis à chaque lecture.
- Le déploiement est refusé si aucun outpost de cet environnement n'annonce cette lecture à cette version.
- **Lignes** (choix de Shan) : le flow reçoit les lignes d'une lecture aux mêmes conditions que l'IA (`llm_rows` et `rows: open`, D1512). Sinon, il reçoit l'état, le nombre de lignes et le dossier, jamais les lignes. Il ne reçoit jamais la liste des choses regardées (D1490).
- **Dossier marqué** : si la personne qui a déployé ne voit pas le dossier de la clé (marquage, D801, ou lignes, D1442), le nœud refuse avec `access-denied`. Il ne rend jamais l'id du dossier. La même règle vaut pour une personne et pour l'assistant : un dossier qu'ils ne voient pas est un dossier inconnu, et les listes cachent ses lectures (SEC-144).
- **Accord** : une demande en attente n'est jamais déposée deux fois. Pendant 24 heures après la décision, la même lecture du même dossier rend cette décision. Le flow reçoit donc la réponse acceptée à son passage suivant. Si la lecture acceptée échoue, le passage suivant dépose une nouvelle demande.
- **Échec** : `msg.read.state` vaut `not_read`, et `msg.error.code` donne la raison. Une réponse vide vaut `succeeded` avec `row_count` à 0. Avec `on_error: reject`, le message s'arrête.
- PNeX attend 90 secondes au plus. Un outpost hors ligne donne une réponse immédiate, sans lecture en file.

| Code | Raison |
|---|---|
| `outpost-offline` | L'outpost n'a pas parlé depuis deux minutes |
| `outpost-read-timeout`, `outpost-read-expired`, `outpost-read-lost` | Aucune réponse à temps |
| `outpost-read-refused`, `outpost-read-failed` | L'outpost a refusé ou a échoué. Son propre code remplace celui-ci s'il existe |
| `outpost-read-rejected` | Une personne ou un agent validateur a rejeté la demande |
| `outpost-read-unknown`, `outpost-not-found` | La politique a changé, ou l'outpost est révoqué |
| `outpost-read-params`, `outpost-read-case-key` | Une valeur ou la clé du message n'est pas valide |
| `access-denied` | La personne qui a déployé n'a plus le droit |

**Danger :** avec `llm_rows`, les lignes entrent dans les messages du flow. Les nœuds suivants peuvent les écrire ailleurs, et l'effacement de la lecture ne les y efface pas.

### D1344 — L'outil isolé, une seule façon d'exécuter un programme tiers (idée de Shan du 2026-12-17, OT1 et OT2 codés)

Un **outil** est un programme tiers qu'une action lance sous isolation : `rclone`, `pg_restore`, `openssl`, un binaire de l'org. PNeX n'ajoute aucun code pour un outil de plus. Seule la déclaration change. Il y a une exception : `s3.probe` (D1513) écrit lui-même la commande de `ffprobe` et relit sa réponse.

PNeX isole un programme de cinq façons :

| Lieu | Isolation | Sert à l'outpost |
|---|---|---|
| `pnex-confine` : décodeur média, outil de l'outpost | seccomp, Landlock, limites | Oui : aucun droit spécial |
| Build de firmware | `bwrap` | Non : un conteneur durci refuse les espaces de noms |
| Flow, Starlark, ASR | Processus enfant, limite mémoire | Non |
| Run d'agent : pod, conteneur ou micro-VM | Bac créé par le runner | Non : l'outpost ne crée aucun objet (exigence 39) |
| Sonde dans un pod (D1330) | Celle du pod observé | Autre besoin : le programme est déjà là |

La décision sépare trois questions. Chacune a une seule réponse, commune aux agents et aux outposts quand la confiance le permet.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  D[Déclaration de l'outil] --> Q{Qui autorise}
  Q -->|outpost| P[Politique locale]
  Q -->|agent| F[Fiche et environnement]
  P --> K[Processus isolé]
  F --> R[Bac du runner]
  K & R --> S[Sortie bornée et audit]
```

**1. Déclaration.** Dans la politique de l'outpost, un outil est une cible, comme une base ou un bucket. Plusieurs actions peuvent l'employer.

```yaml
targets:
  backup-store:
    kind: tool
    path: /opt/tools/rclone/rclone
    sha256: { x86_64: <empreinte>, aarch64: <empreinte> }
    env: { RCLONE_CONFIG_BACKUP_TYPE: crypt }
    env_files: { RCLONE_CONFIG_BACKUP_PASSWORD: /run/secrets/backup/password }
    ca_file: /run/secrets/store/ca.pem
    read: []
    ports: [443]
    memory_mb: 256
actions:
  - use: tool.run
    name: encrypted-backups
    version: 1
    target: backup-store
    argv: [lsjson, "backup:{{day}}"]
    output: json
    params:
      - { name: day, type: date }
    timeout_secs: 30
    max_rows: 100
    approval: none
```

`output: json` rend une ligne par élément. `output: text` rend une ligne : date, code de sortie, texte, erreurs, empreinte.

**2. Autorisation, jamais commune.** Un runner exécute ce que PNeX demande. Un outpost exécute seulement ce que sa politique locale permet, même si PNeX est compromis. Les deux programmes restent donc séparés, avec leur identité et leur file. Les fusionner donnerait à PNeX le droit de lancer un programme à côté d'une base privée.

**3. Exécution, une bibliothèque commune.** Le crate `pnex-confine` porte l'isolation. Le décodeur média et l'outpost l'emploient. Les autres processus enfants y passent quand on les touche. Le runner garde ses bacs.

| Règle de l'outil dans l'outpost | Moyen |
|---|---|
| Il lit seulement `read` et `ca_file`, jamais l'identité de l'outpost ni ses variables | Landlock, `env_clear()` (R10). La politique refuse un dossier de secrets ou du système |
| Il n'écrit aucun fichier | Landlock, `RLIMIT_FSIZE` |
| Il lance seulement lui-même | Landlock |
| Il ouvre seulement ses ports TCP. Sans port, il n'a aucun réseau | Landlock et seccomp |
| Mémoire, durée, sortie et fichiers ouverts sont bornés | `rlimits`, délai, coupure du groupe de processus |
| Le programme lancé est celui de la politique | Empreinte contrôlée à chaque lecture sur le fichier ouvert, puis lancement de ce même fichier (`tool_changed`) |
| Une valeur reste une valeur | Pas de shell, premier mot fixe. Une valeur ne contient ni `/` ni `-` en tête (`param_invalid`) |
| Un secret ne va pas dans la commande et ne revient pas | `env_files`, et remplacement par `***` dans la réponse |

Si le noyau n'applique pas une règle, l'outpost refuse de jouer l'outil (`tool_not_confined`). Il faut Linux 6.2, ou 6.7 pour un outil avec un port.

**Fournir le programme : le catalogue d'images (idée de Shan, 2026-12-17).** PNeX maintient des images prêtes à l'emploi dans un dépôt git séparé et open source. Le catalogue a deux familles :

| Famille | Contenu | Sert à | Exemples |
|---|---|---|---|
| Outil | Un seul programme, sans shell | Outpost et agent | `rclone`, `jq`, `ffprobe` |
| Environnement | Un langage, son gestionnaire de paquets, `git` et un shell | Agent seulement, dans son bac | Node.js, Python, Rust |

Deux usages viennent en premier (choix de Shan, 2026-12-17) :

- **Agent de code** : une image par langage, pour construire et tester un projet.
- **Débogage** : une image avec les outils d'analyse courants (`curl`, `jq`, `openssl`, `psql`, `git`). L'agent y reproduit une panne et analyse les journaux et les lectures du dossier. Cette image reste dans le bac de l'agent. PNeX ne la lance jamais à côté d'un pod du client (exigence 39).

Le catalogue est un raccourci. Il ne remplace pas le build de PNeX (`agents.md` §3.4), qui reste complet (choix de Shan, 2026-12-17). Pour un environnement, la personne a trois voies :

- **Telle quelle** : PNeX contrôle la signature, fixe le digest et scanne l'image. La personne l'active. Il n'y a aucun build, donc l'agent peut servir tout de suite.
- **Avec ses paquets** : PNeX remplit un Dockerfile avec cette image comme base, puis le construit.
- **Son propre Dockerfile** : la personne part de la base de son choix, comme aujourd'hui. Le catalogue n'intervient pas.

Un outpost ne reçoit jamais une image d'environnement : un shell ou un interpréteur y lancerait n'importe quelle commande.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  E[Éditeur de l'outil] -->|version et empreinte| G[Dépôt du catalogue]
  G -->|build, scan, signature| I[Image du catalogue]
  I -->|outil seul| O[Outpost]
  I -->|copie ou base du Dockerfile| A[Environnement d'agent]
```

- Une entrée du catalogue contient la famille, la version, l'empreinte de chaque architecture, la licence et un exemple d'emploi.
- Le pipeline du dépôt construit pour `amd64` et `arm64`, puis publie l'image avec sa signature (D1343) et son SBOM.
- Un robot propose les nouvelles versions. Une personne fusionne. Un scan quotidien signale une faille.
- Le catalogue aide, il n'autorise rien. La politique locale de l'outpost fixe l'empreinte. Une nouvelle version ne tourne donc jamais sans un changement de cette politique.
- L'org peut employer sa propre image, sous les mêmes règles. Le catalogue n'est pas obligatoire.
- Une licence qui interdit de redistribuer le programme l'exclut du catalogue.
- Le dépôt ne contient aucun nom de client, aucun secret et aucun code de PNeX.

**Danger :** une image du catalogue tourne près de bases privées chez chaque client. Un dépôt compromis les touche tous. Le catalogue prend donc chaque programme chez son éditeur, contrôle son empreinte, et une release attend un accord humain.

L'outpost ne télécharge rien. Il contrôle l'empreinte du programme, quel que soit le moyen :

| Lieu | Moyen |
|---|---|
| Kubernetes avec le volume d'image (1.36, ou 1.33 avec `ImageVolume`) | Image du catalogue montée en volume, en lecture seule, déclarée dans le chart |
| Kubernetes plus ancien, Docker | Image dérivée de celle de l'outpost, qui copie l'outil depuis l'image du catalogue |
| VM | Fichier extrait de l'image, posé par l'outil d'installation du client |
| Environnement d'agent (`agents.md` §3.4) | Image d'environnement lancée telle quelle, ou base d'un Dockerfile qui copie aussi des outils |

**Essais du 2026-12-17.** Le banc (`run.sh stores`) lance `rclone` et `jq` dans l'outpost, sur Kubernetes 1.33, depuis deux volumes d'image. `rclone` liste une sauvegarde chiffrée. Un autre port, l'identité de l'outpost et un programme changé sont refusés. Un noyau plus ancien reste à essayer.

Le catalogue est le dépôt public [`Pnex/pnex-images`](https://github.com/Pnex/pnex-images) (choix de Shan, 2026-12-24). Ce dépôt-ci garde seulement l'outpost.

- **Outils :** `crane`, `ffprobe`, `grpcurl`, `helm`, `jq`, `kubectl`, `rclone`, `restic` et `yq`. Leur image s'appelle `shanisma/pnex-tool-<nom>` sur Docker Hub.
- **Environnements :** Node.js 26, Python 3.13 et `debug`, qui contient les outils courants d'un SRE. Leur image s'appelle `shanisma/pnex-env-<nom>`.
- **Tests :** la CI du dépôt joue `test.sh` sur `amd64` et sur `arm64`.
- **Publication :** une personne lance le pipeline `Publish`, une image à la fois. Il signe l'image sans clé (D1343), ajoute son SBOM et refuse une version déjà publiée.
- **État au 2026-12-24 :** seul `shanisma/pnex-tool-ffprobe:9.1` est publié. Le robot des nouvelles versions et le scan quotidien n'existent pas encore.

Dans un pod aux limites du bac d'un agent, un projet Node.js et un projet Python s'installent et passent leurs tests.

Limites :
- La première version accepte un binaire statique. Un outil en Python ou avec des bibliothèques attend.
- Landlock filtre un port, pas une adresse. La `NetworkPolicy` borne les adresses, mais elle vaut pour tout le pod de l'outpost.
- UDP reste ouvert à côté d'un port TCP, car la résolution d'un nom en a besoin. Seule la `NetworkPolicy` le borne.
- L'outil et l'outpost partagent la limite mémoire du pod. Le chart refuse de s'installer avec la limite par défaut si la politique contient un outil.
- Un outil et l'outpost partagent le noyau. Pour un programme non fiable, employez un bac de runner.

**Danger :** PNeX ne sait pas si une commande écrit. `rclone delete` est une commande comme une autre. La commande est donc fixe, et l'identifiant donné à l'outil doit être en lecture seule chez la source.

| Lot | Contenu | Preuve |
|---|---|---|
| OT3 | Publier le catalogue (pipeline, signature, scan) et lancer une image sans build | Une image d'outil signée sert à un outpost et à un agent. Un agent lance les tests d'un projet Node.js et d'un projet Python sans build |
| OT4 | Image dérivée pour Docker et fichier sur une VM | Le banc joue les deux, comme le volume d'image |
| OT5 | Dossier temporaire et fichier en sortie, remis au dossier d'enquête | Une sauvegarde chiffrée fictive relue depuis un dossier |
| OT6 | Même déclaration pour un outil d'agent chez un runner | Une déclaration jouée des deux côtés |

### D1326 — Une demande, un dossier d'enquête (demande de Shan, 2026-12-16)

Une demande est le point de départ, quelle que soit son origine. PNeX ouvre un dossier (`cases.md`) pour elle et y range tout ce qui sert l'enquête, jusqu'à la réponse. L'agent est un participant, au même titre qu'une personne.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  T[Demande] --> D[Dossier]
  D --> Q[Outpost]
  D --> L[Logs et outils]
  D --> F[Fichiers, sauvegardes]
  D --> M[Appels LLM]
  D --> H[Gestes d'une personne]
  Q & L & F & M & H --> P[Preuves]
  P --> C[Conclusion]
  C --> V[Accords]
  V --> R[Réponse publiée]
  R -.->|nouveau commentaire| D
```

Chaque origine a un adaptateur, qui rend la même forme : origine, clé stable, auteur, texte, pièces jointes, date et voie de réponse. La suite de l'enquête ne dépend jamais de l'origine.

| Origine | Clé stable | Voie de réponse |
|---|---|---|
| Outil de tickets (Jira, Redmine, GitLab…) | Adresse du ticket | Commentaire, par le connecteur |
| Mail | `Message-ID` et fil | Réponse dans le fil, par la boîte (`mail.md`) |
| Alerte de supervision | Empreinte de l'alerte (D1013) | Aucune, ou notification |
| Saisie dans PNeX | Identifiant du dossier | Dans PNeX |

Un connecteur ou une boîte mail suffit pour ajouter une origine. Le cœur ne contient aucun nom d'outil.

| Étape | Ce que le dossier garde |
|---|---|
| Demande | Origine, clé, auteur, texte lu et sa version. Un texte modifié ajoute une version |
| Requête d'outpost | Numéro d'action, nom, version, valeurs, état, nombre de lignes |
| Logs et outils | Source, requête, fenêtre de temps, nombre de résultats |
| Fichier | Nom, origine, empreinte SHA-256, qui l'a ouvert ou joint |
| Appel LLM | Modèle, version des consignes, pièces fournies, jetons, sortie |
| Geste humain | Auteur, note, accord, refus avec motif, correction |
| Réponse | Brouillon de l'IA, texte publié, identifiant du commentaire, pièces citées |

Règles :
1. Aucune lecture ne part sans dossier. Sans demande externe, une personne ouvre le dossier.
2. Chaque affirmation de la conclusion cite au moins une pièce. Sans pièce, elle s'affiche comme une hypothèse.
3. Une lecture vide, refusée ou en échec reste dans le dossier. Elle dit ce qui n'a pas été vérifié.
4. Le dossier garde l'extrait utile d'un résultat, borné et marqué (D188), jamais le résultat entier. Les journaux de D1325 ne gardent aucune donnée lue.
5. Le brouillon et le texte publié restent tous les deux (D1135).
6. À la clôture, le dossier est gelé avec son empreinte (`cases.md` §3.10). Il s'exporte pour un audit.
7. Si la demande rouvre ou reçoit un message, le même dossier continue.
8. Plusieurs demandes sur le même sujet peuvent rejoindre un dossier, sur proposition. Chacune reçoit sa réponse par sa propre voie.
9. Un incident (D1026) relie plusieurs dossiers.
10. L'auteur d'un mail n'est pas prouvé. Une demande par mail ne donne aucun droit à son auteur, et la réponse part après un accord, sauf cadre autonome (D1327).

À ajouter aux dossiers : l'ouverture depuis une demande, les pièces « requête » et « appel LLM », la durée de garde par client.

### D1327 — Une autonomie réglable et cadrée (choix de Shan, 2026-12-16)

L'org peut laisser un agent écrire seul vers une source externe, comme répondre à un ticket. Cette décision étend la porte existante (D563, D833) aux opérations des connecteurs. Elle ne crée pas de second système.

| Mode | Effet |
|---|---|
| `human` | Une personne accepte. Valeur par défaut |
| `validator` | Un autre agent accepte ou refuse |
| `chain` | Un autre agent, puis une personne |
| `shadow` | L'agent décide, rien ne part. PNeX compare avec la réponse de la personne |
| `autonomous` | L'écriture part seule si tous les contrôles passent |

Le mode se règle par opération, agent, origine et environnement. Le connecteur fixe le maximum d'autonomie. Un réglage plus précis peut seulement choisir un mode permis par ce maximum.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  A[Écriture demandée] --> M{Mode}
  M -->|human, validator, chain| V[À valider]
  M -->|shadow| S[Comparaison, sans envoi]
  M -->|autonomous| C{Contrôles du serveur}
  C -->|tous bons| E[Envoi et audit]
  C -->|un échec| V
```

```yaml
operation: ticket.comment
mode: autonomous
origins: [ticket]
limits:
  per_hour: 10
  per_case: 2
require:
  every_claim_cited: true
  no_failed_read: true
  same_client: true
  attachments: false
undo_delay: 5m
```

Contrôles faits par le serveur, hors du LLM :
1. L'opération est dans la liste ouverte. Tout le reste passe à une personne.
2. La réponse part seulement vers la demande d'origine. Le LLM ne choisit jamais le destinataire.
3. Les lectures du dossier portent toutes sur le client de la demande. Le serveur déduit ce client de l'origine, jamais du texte.
4. Chaque affirmation cite une pièce, et aucune lecture utile n'a échoué (D1326).
5. Le texte ne contient ni secret, ni valeur marquée sensible.
6. Les plafonds par heure et par dossier tiennent.

Un contrôle qui échoue envoie la demande à une personne. Il ne bloque pas l'enquête.

**Lecture non fiable.** D840 retire l'autonomie à un run qui a lu un texte extérieur. Une demande est toujours un texte extérieur, donc D840 interdirait toute réponse autonome. D1327 ouvre une exception pour une opération nommée, si les contrôles 1 à 6 passent. D840 reste entière pour les autres écritures.

**Arrêt :**
- le délai `undo_delay` laisse une personne annuler avant l'envoi
- un geste coupe toute l'autonomie de l'org
- le disjoncteur (D839) ramène à `human` après un dépassement ou une réponse corrigée par une personne
- seule une personne habilitée réarme.

**Ouverture :** un administrateur ouvre l'autonomie, avec sa MFA. L'opération passe d'abord par `shadow`. PNeX affiche le nombre de réponses comparées et la part jugée bonne, et l'administrateur décide.

Un mail garde le mode `human`, sauf si l'expéditeur est connu et si son domaine est vérifié (DMARC).

Restent hors de l'autonomie : les outils de D838, les suppressions, et toute écriture par l'outpost (D1028).

**Danger :** une demande piégée peut tromper l'agent malgré ces contrôles. Les contrôles bornent le dommage à une réponse fausse, adressée au demandeur. Une citation prouve que la pièce existe, pas que la phrase est juste.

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

Politique locale de l'outpost (D1027) :

```yaml
apiVersion: pnex.io/outpost/v1
environment: client-a-prod
server:
  url: https://pnex.example.com:4443
  ca_file: /etc/pnex-outpost/server-ca.pem
  identity_file: /var/lib/pnex-outpost/identity.pem
limits: { actions_per_hour: 200, rows_per_day: 50000 }
targets:
  main-db:
    kind: postgres
    host: db-ro.app.svc
    database: app
    username: pnex_reader
    password_file: /run/secrets/db-reader/password
  cluster: { kind: kubernetes, namespace: app }
actions:
  - use: sql.select
    name: licence-by-site
    version: 1
    target: main-db
    sql: >-
      SELECT id, start_date, end_date, is_active
      FROM licenses WHERE site_id = {{site_id}}
    params:
      - { name: site_id, type: integer }
    timeout_secs: 10
    max_rows: 20
    approval: none
  - use: k8s.logs
    name: logs-before-restart
    version: 1
    target: cluster
    selector: app={{app}}
    previous: true
    params:
      - { name: app, type: choice, values: [api, worker] }
    timeout_secs: 10
    max_rows: 200
    approval: none
  - use: command.run
    name: config-hash
    version: 1
    target: cluster
    selector: app=api
    argv: [/usr/bin/sha256sum, /etc/app/config.yaml]
    timeout_secs: 5
    max_rows: 1
    approval: none
```

Les paramètres ont la forme des requêtes nommées (`pnex_core::named_query`, D1162). Une requête sur un primaire est refusée, sauf `allow_primary: true` sur la cible.

Au premier départ, l'outpost lit le code d'enrôlement dans `PNEX_OUTPOST_CODE`. Le code sert une fois et dure une heure. Après une coupure, un nouveau code remplace l'identité refusée. L'adresse du serveur est le port des appareils (4443), le seul qui demande un certificat client.

| Route | Appelant | Droit |
|---|---|---|
| `GET /api/v1/outposts`, `GET /api/v1/outposts/{id}` | Personne | `outposts:read` |
| `POST /api/v1/outposts`, `PATCH /api/v1/outposts/{id}`, `POST /api/v1/outposts/{id}/enrolment-code` | Personne | `outposts:manage` |
| `DELETE /api/v1/outposts/{id}` | Personne | `outposts:delete` |
| `GET` et `POST /api/v1/outposts/{id}/actions`, `GET /api/v1/outpost-actions/{id}` | Personne | `outposts:run` |
| `POST /api/v1/outpost/enrol` | Outpost | Code d'enrôlement |
| `POST /api/v1/outpost/renew`, `POST /api/v1/outpost/actions/claim`, `POST /api/v1/outpost/actions/finish` | Outpost | Certificat client |

```mermaid
stateDiagram-v2
  [*] --> queued : une personne demande, le journal s'ouvre
  queued --> claimed : l'outpost prend la lecture, une seule fois
  queued --> expired : personne ne l'a prise en 5 minutes
  claimed --> succeeded
  claimed --> refused : hors politique
  claimed --> failed
  claimed --> lost : aucun résultat ne revient
```

État du code : `sql.select`, `s3.list`, `s3.stat`, `s3.probe`, `redis.inspect`, `k8s.list`, `k8s.logs`, `http.get`, `net.check`, `file.stat`, `command.run` dans un pod, `tool.run`, politique, contrôles, journal chaîné, enrôlement, renouvellement et routes du serveur existent. Une politique qui demande `mfa` ou `signed` est refusée. Une lecture en mode `pnex` passe par « À valider » (D1336). L'assistant et les agents internes demandent une lecture par trois outils (D1337). Le chart (`deploy/outpost/chart`) est essayé sur `kind`. La page `/outposts` (menu Sources) déclare un outpost, montre son code une fois avec le début de sa politique, change ses réglages, révoque, et liste les lectures avec leurs lignes. Un dossier demande une lecture et la montre sur sa frise (D1334). L'org règle l'accord de chaque lecture (D1345), dans la section « Approbations » de l'outpost. Un agent validateur peut décider en premier (D563). PNeX compare chaque heure son journal avec celui de l'outpost (D1325). Le § Reste à faire liste ce qui manque.

Le banc `deploy/outpost/bench/run.sh` lance les deux vrais programmes en local, avec un primaire et son réplica. `run.sh up`, puis `run.sh cnpg`, essaie les Secrets de CloudNativePG (D1328). `run.sh stores` essaie MinIO, RustFS, Valkey (D1329) et deux outils isolés (D1344), construits depuis le dépôt voisin `pnex-images`. `run.sh cluster` essaie les lectures du cluster et les sondes (D1330, D1331).

| Genre d'action | Kubernetes | Docker | VM |
|---|---|---|---|
| `sql.select`, `s3.list`, `s3.stat`, `s3.probe`, `redis.inspect`, `http.get`, `net.check`, `file.stat`, `tool.run` | Oui | Oui | Oui |
| `command.run` (D1330) | Oui | Oui | Oui |
| `k8s.list`, `k8s.logs` | Oui | Non | Non |
| `systemd.status`, `journal.read`, `disk.usage` | Non | Non | Oui |

Le chart pose un `Role` par namespace, déduit des actions ouvertes, et une `NetworkPolicy` limitée aux cibles, au DNS et à PNeX. Le fichier Compose emploie un utilisateur non root, `read_only`, `cap_drop: [ALL]` et `no-new-privileges`. L'unité `systemd` emploie un utilisateur système dédié, `NoNewPrivileges`, `ProtectSystem=strict` et `LoadCredential`. Elle n'emploie pas `DynamicUser` : ce réglage bloque `openat2`, qui garde `file.stat` dans son dossier.

Connecteurs : mêmes routes que les connecteurs OP2 (`connectors.md`). Un lecteur a un test de connexion et un aperçu de requête.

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

Lots de la demande à la réponse. Ils ne dépendent pas d'IT0 à IT7. Chaque lot se prouve d'abord en local : un cluster `kind`, un PostgreSQL avec réplica et un stockage S3, remplis de données fictives.

| Lot | Contenu | Preuve |
|---|---|---|
| TK0 | Essai réel de l'API de tickets, dossier ouvert depuis une demande (D1326), texte figé (D1023), champs du ticket (D1026) | Un commentaire accepté dans « À valider » arrive dans un projet de test |
| TK1 | Sources HTTP centrales : logs, état des services, vulnérabilités, GitOps. Lecture en `POST` (D1286), outil de lecture de l'agent (D1017) | Un ticket reçoit un diagnostic sourcé, sans accès à un cluster |
| TK2 | Outpost (D1018), politique locale (D1027), audit (D1325), enrôlement (D1029), chart et paquet VM (D1030), lecture des sauvegardes (D1024) | Un faux serveur PNeX demande une action hors politique : refus. Une archive de fichiers contrôlés, sans clé visible |
| TK3 | Identités de lecture (D1020), Kubernetes, requêtes nommées (D1019), stockage objet, profils (D1025) | Hors production d'abord : une requête absente de la politique est refusée, un `DELETE` glissé dans la politique est refusé par la base, les deux journaux concordent |
| TK4 | Demandes d'écriture préparées, puis exécutées par l'outil du client (D1022) | Une demande passe l'essai à blanc, l'accord, l'exécution et le contrôle |
| TK5 | Autonomie réglable (D1327) : `shadow`, contrôles, plafonds, arrêt | Une demande piégée qui vise un autre client part à une personne. Un plafond dépassé ramène à `human` |

Suite de l'outpost, dans cet ordre (état au 2026-12-18) :

1. Installer `pnex-outpost-rs:latest` dans un cluster hors production. L'image est signée par le pipeline de `main` : sa signature est contrôlée (2026-12-18).
2. Essayer les outils de l'agent (D1337) avec un vrai LLM. Les tests emploient un outpost simulé.
3. Essayer le job `release` de `images.yml` sur un premier tag `v*` (D1030). Ce pipeline n'a jamais tourné. Shan choisit la date, et reste sur `latest` d'ici là.
4. Offrir l'agent validateur dans l'écran « Approbations » de l'outpost (D1345). Le serveur l'accepte, le sélecteur propose seulement Membre, Équipe et Rôle.
5. Finir l'outil isolé (D1344, OT3 à OT6). Il porte la lecture d'une sauvegarde (D1024) et les commandes sur une VM.
6. Coder les modes `mfa` et `signed` (D1028).
7. Ajouter `s3.probe` au banc `run.sh stores` (D1513). Un essai manuel avec MinIO a réussi le 2026-12-23. L'image de `ffprobe` est publiée depuis le 2026-12-24. Sa version `arm64` démarre dans la CI, mais n'a encore lu aucun fichier.

Questions pour Shan :

- **Q-IT1** (tranchée par Shan le 2026-12-03) : Elasticsearch et OpenSearch d'abord, avec un seul lecteur. Splunk et Loki viennent ensuite.
- **Q-IT2** (tranchée par Shan le 2026-11-24) : les deux. Lecteur NetBox et Nautobot, plus import CSV (D1015).
- **Q-IT3** (tranchée par Shan le 2026-11-24) : plus tard, en lecture seule (LLDP, SNMP par l'agent edge). La comparaison du découvert avec le déclaré reste la valeur de PNeX (D1004).
- **Q-IT4** (tranchée par Shan le 2026-12-03) : un pack commun porte les types partagés. `it_topology` et `software_delivery` en dépendent. Le nom du pack reste à fixer.
- **Q-IT5** (tranchée par Shan le 2026-12-03) : les alertes entrent par webhook signé (D795) dès IT3.
- **Q-IT6** : règles Sigma lues comme format de règle de signal, ou hors périmètre ? Tranchée par Shan le 2026-12-20 : dans le périmètre, voir `detection-rules.md` D1453.
- **Q-IT7** (tranchée par Shan le 2026-12-03) : au choix de l'org. Par défaut, le LLM du run d'enquête ne reçoit aucun contenu de log. Si l'org active le réglage, il reçoit un extrait borné, avec les marquages appliqués (D188), et seulement le LLM de l'org (D119).
- **Q-IT8** : premier format de trace LLM lu par IT8 ? L'API d'un outil d'observabilité LLM (Langfuse, traces LangGraph), ou OTLP avec les conventions `gen_ai` d'OpenTelemetry.
- **Q-IT9** : le texte des prompts et des réponses entre-t-il dans PNeX, ou seulement les métadonnées (jetons, coût, modèle) ? Le texte peut porter des données personnelles (`governance.md`, marquages).
- **Q-IT10** (tranchée par Shan le 2026-12-16, réponse générale) : c'est un choix d'installation. Un outpost porte un environnement. Une org en installe autant qu'elle veut.
- **Q-IT11** (tranchée par Shan le 2026-12-16) : pas de PostgREST. L'outpost couvre toutes les liaisons privées et les vérifications particulières.
- **Q-IT12** (tranchée par Shan le 2026-12-16) : l'org fournit son LLM, PNeX n'en impose aucun. Le réglage de Q-IT7 dit si ce LLM reçoit du contenu.
- **Q-IT13** (tranchée par Shan le 2026-12-16) : la réserve est levée. Un agent peut écrire seul vers une source externe, si l'org l'ouvre et dans le cadre de D1327.
- **Q-IT14** (tranchée par Shan le 2026-12-16) : le réglage vit sur le connecteur. Un connecteur qui exige un accord refuse toute écriture sans proposition acceptée, et le serveur l'impose. Les flows existants ne changent pas.
- **Q-IT15** (tranchée par Shan le 2026-12-16) : PNeX se déploie où l'org le veut. Le développement et les essais tournent en local, sur `kind` avec PostgreSQL. L'avertissement sur l'outil GitOps reste un conseil d'installation.
- **Q-IT16** (tranchée par Shan le 2026-12-16) : la MFA du fournisseur d'identité d'abord (mode `mfa`). La clé matérielle attend la première écriture.
- **Q-IT17** (tranchée par Shan le 2026-12-16) : oui, en mode `mfa` sur le texte exact (D1028). Ce cas est fermé par défaut.
- **Q-IT18** (tranchée par Shan le 2026-12-16) : les sondes dans un pod sont permises, fermées par défaut, ouvertes par namespace, et seulement avec la règle d'admission de D1330.
- **Q-IT20** : `file.stat` rend-il une empreinte simple, ou une empreinte avec une clé locale ? La seconde protège un mot de passe faible, mais elle ne se compare plus à l'empreinte d'un fichier connu. Aujourd'hui : simple, avec un avertissement (D1330).
- **Q-IT21** : quel nom et quelle organisation GitHub pour le dépôt du catalogue d'images (D1344) ? Rien n'est créé.
- **Q-IT22** (tranchée par Shan le 2026-12-17) : le plus souple, comme pour les autres outils, soit appel automatique, validation ou chaîne (D1345).
