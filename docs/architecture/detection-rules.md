# Règles de détection sur les événements (D1453–D1472)

| | |
|---|---|
| **Statut** | DR1 est codé le 2026-12-20 : moteur, objet, versions, page, manifeste, outils de l'assistant. Une règle activée ne lit encore aucun flux (DR3). Shan a fixé D1453 à D1459 et D1471 le même jour, et le périmètre de D1463 à D1466. Les autres décisions sont proposées. |
| **Numérotation** | D1453–D1472, lots DR1–DR8, questions Q-DR1–Q-DR4. |
| **Repose sur** | `live-monitoring.md` (D1391–D1399), `pipelines.md` (connecteur `git`, D1360), `api.md` (manifestes, D1351–D1356), `proposals.md` (D563), `cases.md` (K30), `it-operations.md` (D1001, D1018, D1027) |
| **Étude** | `../journal/sigma-study-2026-12-20.md` : mesures, licence, projets lus |

## 1. Résumé

Une règle de détection décrit un événement suspect, par exemple une commande qui efface des journaux. PNeX applique ces règles aux événements d'un client pendant leur passage, puis jette les événements. Seul un constat reste : la règle, l'objet, l'heure et le nombre de fois.

PNeX reprend le format public Sigma et toutes les règles du projet SigmaHQ. Une org en active, en crée, en importe et en corrige. Un constat grave devient une proposition dans un dossier d'enquête.

## 2. Concepts

| Terme | Définition |
|---|---|
| **Événement** | Une ligne de journal du client, au format JSON. PNeX ne la garde pas (D1001). |
| **Règle de détection** | Description d'un événement suspect, au format Sigma. À ne pas confondre avec une règle (`Rule`, D829), qui lit des objets ou une série. |
| **Catalogue de règles** | Table de l'org qui contient les règles d'un dépôt git. Une règle du catalogue est inactive. |
| **Source d'événements** | Produit, catégorie et service d'un flux : `windows` et `process_creation`, par exemple. Une règle nomme la source qu'elle lit. |
| **Correspondance de champs** | Liste qui relie les noms de champs d'un flux aux noms que les règles lisent. |
| **Modèle** | Règle qui porte une valeur à fournir, écrite `%nom%`. Exemple : la liste des comptes d'administration. |
| **Exception** | Objet séparé qui écarte des événements connus pour une ou plusieurs règles. La règle ne change pas. |
| **Cas de test** | Événement réel, avec la règle qu'il doit déclencher ou non. |
| **Constat** | Résultat d'une règle pour un objet et un pas : la règle, sa version, les champs de groupe et le compte. |
| **Enchaînement** | Règle qui relie plusieurs règles dans le temps. Exemple : dix échecs, puis un succès. |
| **Couverture** | Techniques d'attaque MITRE ATT&CK que les règles actives savent voir. |

```mermaid
---
config:
  layout: elk
---
flowchart LR
  G[(Dépôt git)] -->|pipeline| C[(Catalogue)]
  C -->|activer| R[Règle de détection]
  H[Écran, CLI, API, assistant] -->|créer| R
  X[Exception] --> R
  M[Correspondance de champs] --> E
  R --> E[Moteur]
  F[Flux du client] --> E
  E --> K[(Constats)]
  K -->|grave| P[Proposition]
  P --> D[Dossier d'enquête]
```

## 3. Fonctionnement

### 3.1 Obtenir les règles

Un pipeline lit le dépôt git des règles et remplit le catalogue. PNeX n'embarque aucune règle dans son programme.

```mermaid
sequenceDiagram
  participant G as Dépôt git
  participant P as Pipeline
  participant C as Catalogue
  participant O as Personne
  P->>G: la version a-t-elle changé ?
  G-->>P: non : rien à faire
  G-->>P: oui : fichiers de la version
  P->>C: remplace les règles et les cas de test
  P->>P: compare avec les règles actives
  P->>O: proposition : règles actives changées ou retirées
  O->>C: accepte, règle par règle ou en bloc
```

- **Un pack livre le pipeline.** Le pack `detection` pointe vers le dépôt public SigmaHQ. Une org sans accès à internet pointe vers sa copie.
- **Le même pipeline lit un dépôt de l'org.** Ses règles privées suivent donc la même voie.
- **Une seule étape manque.** Le connecteur `git` télécharge déjà les fichiers (`contents: true`) et ne fait rien si aucune branche n'a bougé. Aucun lecteur ne rend encore le texte entier d'un fichier. Il faut ajouter `records: contents` (`repo`, `ref`, `sha`, `path`, `text`). Cette lecture est générique.
- **Suivre une version publiée.** SigmaHQ publie une version par trimestre environ, sous un tag `r2026-07-01`. Le pipeline lit la dernière version publiée, jamais la branche `master`. Le connecteur `git` suit des branches : DR2 lui ajoute les tags.
- **Aucun effet silencieux.** Une règle nouvelle arrive inactive. Une règle active garde sa version jusqu'à une décision (D563).

### 3.2 Versions et copies

Chaque enregistrement crée une version, avec son auteur et sa date. Une personne relit une ancienne version et la reprend. C'est le mécanisme des autres objets de PNeX.

Une règle du catalogue suit sa source. L'activer crée une copie dans l'org, qui garde le lien vers la source et le dernier texte reçu. C'est le mécanisme des pipelines livrés par un pack (`partners.md` §3.4, D1050).

```mermaid
---
config:
  layout: elk
---
flowchart TD
  up[Nouvelle version de la source] --> q{Copie identique<br/>au dernier texte reçu ?}
  q -->|oui| p[Proposer la nouvelle version]
  q -->|non| d[Montrer les deux écarts :<br/>source et org]
  d --> c{Une personne choisit}
  c -->|garder| k[La copie reste]
  c -->|reprendre| p
  p -->|acceptée| v[Version suivante de la copie]
```

- **Rien n'est écrasé** : une règle que l'org a modifiée garde son texte. L'écran dit que la source a changé.
- **Réglages de l'org** : `enabled` et `values` appartiennent à l'org. Une nouvelle version de la source change seulement `spec.rule`.
- **Copier pour modifier** : une personne peut aussi détacher la copie. Elle devient une règle de l'org, et l'auteur d'origine reste cité.

### 3.3 Activer, créer, importer

| Voie | Geste |
|---|---|
| Écran | Filtrer le catalogue par source, gravité, état ou technique, puis activer un groupe entier |
| Écran | Coller une règle Sigma, ou écrire la sienne avec un événement d'exemple |
| CLI et CI | `pnex apply -f regles/`, avec des documents `kind: DetectionRule` |
| API | Les routes de l'objet, comme pour une règle |
| Pipeline | Un dépôt git de l'org |
| Pack | Des règles livrées avec un métier |
| Assistant et MCP | L'assistant écrit un brouillon. Une personne l'active |

Le manifeste a la forme de tous les objets de PNeX (D1351). `spec.rule` porte le document Sigma tel qu'il est écrit, commentaires compris, comme un `Chart` :

```yaml
apiVersion: pnex.io/v1
kind: DetectionRule
metadata: { name: security_log_cleared }
spec:
  enabled: true
  values: { comptes_admin: [svc-backup] }
  rule: |
    title: Security Eventlog Cleared
    id: 00000000-0000-4000-8000-000000000001
    author: Équipe sécurité
    logsource: { product: windows, service: security }
    detection:
      selection: { EventID: 1102 }
      known: { SubjectUserName|expand: '%comptes_admin%' }
      condition: selection and not known
    level: high
```

- **Clé** : `metadata.name` ne change plus après la création. Le nom affiché est le titre de la règle Sigma.
- **Flux** : une règle ne nomme aucun flux. Chaque flux déclare sa source (`product`, `category`, `service`), et les règles activées compatibles s'y appliquent (D1472).
- **Modèle** : Sigma définit déjà les valeurs `%nom%` avec `expand`. Dans SigmaHQ, 27 règles en demandent. Une valeur vient du manifeste ou d'une requête sur les objets de l'org. Sans valeur, la règle ne s'active pas et l'écran dit laquelle manque.
- **Fichier Sigma nu** : l'écran et la route de création acceptent une règle Sigma sans enveloppe. PNeX ajoute l'enveloppe, et la règle reste désactivée. `pnex apply` refuse ce fichier : un second `apply` désactiverait une règle activée entre-temps. Pour un dossier de fichiers nus, utiliser le pipeline git.
- **Essai** : une personne essaie le texte à l'écran sur un événement. La réponse donne les valeurs qui ont déclenché la règle et les champs absents. L'événement n'est pas gardé.
- **Refus lisible** : une règle que le moteur ne lit pas donne l'endroit et la raison. Les autres règles du lot passent.

### 3.4 Appliquer les règles

Le moteur tourne là où l'événement passe : dans l'outpost pour un broker, sur le serveur pour un webhook.

```mermaid
sequenceDiagram
  participant P as PNeX
  participant O as Outpost
  participant K as Broker du client
  O->>P: abonnement, règles acceptées : oui
  P-->>O: règles activées, source et correspondance
  K->>O: événement
  O->>O: applique les règles, puis jette l'événement
  O->>P: pas fini : constats et position
  P->>P: écrit les constats, une seule fois
  P-->>O: gardé
  O->>K: valide la position
```

- **Accord du client** : la politique de l'outpost dit, par abonnement, si elle accepte des règles (`detections: true`). Sans cette ligne, l'outpost n'applique aucune règle. PNeX choisit ensuite les règles.
- **Même chemin que les séries** : un constat suit la mécanique de D1392. La transaction qui l'écrit avance aussi la position. Un pas renvoyé ne compte donc pas deux fois.
- **Contenu d'un constat** : la règle, sa version, l'heure, les champs de groupe de l'abonnement et le compte. L'événement et les champs qui ont déclenché la règle restent chez le client.
- **Entité absente ou en trop** : un événement sans entité donne un constat sans entité. Au-delà de 10 000 constats par pas, PNeX compte les suivants sous la règle seule. Noyer un flux ne cache donc aucune règle.
- **Changement de règle** : l'outpost demande les règles toutes les 60 secondes. Le serveur ne les renvoie que si leur empreinte change. Si le serveur ne répond pas, l'outpost garde les règles qu'il a.
- **Part du serveur** : sur un webhook comme dans un essai, les règles d'une org prennent un cœur au plus. Les règles activées d'une org prennent 32 Mo de texte au plus, et un événement 256 Ko. Un appel qui demande plus de 5 secondes est refusé (`hook-rules-slow`), et l'émetteur garde ses événements. Les expressions régulières d'un flux prennent 128 Mo au plus.
- **Démarrage** : l'outpost n'ouvre pas le flux avant d'avoir reçu les règles. Aucun événement ne passe donc sans elles.
- **Correspondance de champs** : un flux sans correspondance perd des détections sans erreur visible. L'écran montre donc les champs que les règles actives lisent et que le flux n'a jamais portés.
- **Auteur** : la licence demande de citer l'auteur de la règle dans chaque message. Le constat, la proposition et la notification portent ce nom.

### 3.5 Après un constat

```mermaid
---
config:
  layout: elk
---
flowchart TD
  K[Constat] --> T[(Table des constats)]
  K --> L{Gravité}
  L -->|élevée ou critique| O{Objet connu ?}
  L -->|autre| W[Un flow peut le suivre]
  O -->|oui| E{Dossier ouvert<br/>avec l'objet ?}
  O -->|non| N[Proposer un<br/>nouveau dossier]
  E -->|oui| P[Proposer dans<br/>ce dossier]
  E -->|non| N
```

La suite reprend D1399 : une proposition par épisode, une personne décide. L'org change le seuil de gravité. Elle peut aussi demander un flow pour toutes les gravités.

### 3.6 Exceptions et réglage prouvé

Une exception est un objet à part (`kind: DetectionException`), au format des filtres Sigma. Une nouvelle version de la règle ne l'efface donc pas.

```mermaid
sequenceDiagram
  participant H as Personne
  participant A as Agent
  participant S as Serveur
  H->>S: rejette des constats, avec un motif
  A->>S: lit les rejets et propose une exception
  S->>S: rejoue les cas de test de la règle
  S-->>A: refus si une attaque connue n'est plus vue
  S->>H: proposition, avec les cas rejoués
  H->>S: accepte, corrige ou rejette
```

- **Preuves** : l'exception cite 3 rejets au moins, de 2 personnes au moins, comme une compétence apprise (D1135).
- **Fin de vie** : une exception porte une date de fin. Sans date, une personne écrit pourquoi.
- **Limite** : PNeX n'a pas l'événement rejeté (§3.4). L'agent lit seulement les champs du constat. Un cas de test plus précis vient du client, qui colle l'événement.

### 3.7 Enchaînements

Sigma définit sept types d'enchaînement : compte, valeurs distinctes, proximité, proximité ordonnée, somme, moyenne et centile. Le dépôt SigmaHQ n'en contient aucun : l'org écrit les siens.

- **Heure de l'événement** : les fenêtres suivent l'heure de l'événement, jamais celle de la lecture. Un rejeu donne donc les mêmes constats.
- **État** : l'outpost garde les enchaînements ouverts avec la position du flux. Un arrêt brutal ne perd aucun enchaînement.
- **Seuil bas** : une condition « moins de » ou « moyenne » attend la fin de la fenêtre. Une fenêtre incomplète donnerait une fausse alerte.

### 3.8 Couverture

La page montre les techniques ATT&CK par tactique. Chaque technique a un état :

| État | Sens |
|---|---|
| Couverte | Une règle active, et sa source a envoyé des événements depuis 24 heures |
| Aveugle | Une règle active, mais sa source se tait ou un champ manque |
| Disponible | Une règle du catalogue, inactive |
| Sans règle | Aucune règle connue |

L'état « aveugle » réutilise la règle d'absence (D1394). Un cas de test rejoué avec succès s'affiche comme preuve.

### 3.9 Règles pour les agents IA

Les agents de PNeX lisent des textes venus de tiers. Les mêmes règles peuvent surveiller leurs appels d'outil et leurs textes : injection d'instructions, outil piégé, fuite de secrets.

- **Source** : le journal des runs d'agents devient une source d'événements interne, `pnex` et `agent`.
- **Règles** : le projet ATR (licence MIT) en publie plus de 600 selon son README. Son format n'est pas Sigma. Q-DR3 porte sur sa lecture.
- **Effet** : un constat ne bloque aucun appel seul. Il met l'action en attente d'une personne : le doute va à une personne (D563).

## 4. Exigences

1. Le moteur doit lire 100 % des règles de la version suivie. Une règle refusée doit apparaître avec sa raison. Contrôle : `cargo run -p pnex-detect --example corpus -- <dépôt>`.
2. Chaque cas de test du catalogue doit déclencher sa règle. Un écart bloque la mise à jour du moteur.
3. Aucune règle ne doit s'activer sans un geste ou un réglage explicite de l'org.
4. Une règle active doit garder sa version jusqu'à une décision.
5. Un événement ne doit jamais quitter l'outpost. Le serveur doit jeter le corps d'un webhook après l'évaluation.
6. Un outpost sans `detections: true` ne doit appliquer aucune règle, même si PNeX en envoie.
7. Un constat doit porter l'identifiant, la version et l'auteur de la règle.
8. Un pas renvoyé ne doit pas compter un constat deux fois.
9. L'évaluation de règles d'une org ne doit pas ralentir une autre org : nombre de règles, taille des expressions et temps de calcul ont une limite.
10. Un outpost doit tenir 100 000 événements par seconde avec les règles actives d'un client (Q-SV1). La mesure doit utiliser un mélange réel d'événements.
11. Une exception ne doit pas passer si un cas de test de la règle échoue.
12. Aucune réponse automatique ne doit partir d'un constat (D1012).
13. L'assistant et un client IA, par le MCP ou par son jeton, ne doivent ni activer une règle, ni modifier une règle activée.
14. Chaque règle reprise doit garder son auteur, son lien d'origine et sa licence.

## 5. Décisions

Décidées par Shan le 2026-12-20 :

- **D1453** — PNeX applique les règles au passage, dans l'outpost et à la réception d'un webhook. D1453 remplace D1401 : nos Tables n'ont aucun événement brut à interroger en SQL.
- **D1454** — Le moteur est `rsigma` (Rust, MIT), à une version figée.
- **D1455** — PNeX reprend toutes les règles de SigmaHQ dans un catalogue. Aucune n'est active au départ. Une org active, remplit un modèle, crée et importe par toutes les voies de PNeX.
- **D1456** — Les règles arrivent par un pipeline git, pas par le build de PNeX.
- **D1457** — PNeX reçoit un constat, jamais l'événement.
- **D1458** — La suite dépend de la gravité : proposition pour élevée et critique, Table seule pour le reste. L'org change ce réglage.
- **D1471** — Une règle se versionne et se copie comme tout objet de PNeX. Une copie garde le lien vers sa source, et une nouvelle version de la source n'écrase jamais un texte de l'org.
- **D1459** — PNeX choisit les règles d'un outpost, si la politique du client l'ouvre.

Dans le périmètre choisi par Shan, forme proposée :

- **D1463** — Les enchaînements suivent le format Sigma, avec l'heure de l'événement et un état repris après un arrêt.
- **D1464** — La couverture distingue « aveugle » de « couverte ».
- **D1465** — Les agents de PNeX sont une source d'événements surveillée.
- **D1466** — Un agent propose une exception. Les cas de test prouvent qu'elle ne cache aucune attaque connue.

Proposées :

- **D1460** — Une règle de détection et une exception sont des objets à manifeste (`DetectionRule`, `DetectionException`). La correspondance est un réglage du flux (D1472).
- **D1461** — Le document Sigma reste mot pour mot dans l'objet. PNeX n'invente pas de format.
- **D1462** — Les noms de champs vivent dans la correspondance, jamais dans une règle modifiée.
- **D1467** — Le lecteur `code` gagne `records: contents`, utile à tout fichier texte d'un dépôt.
- **D1468** — Un constat est une série avec une colonne `rule` (D1393). Aucune seconde mécanique d'envoi.
- **D1472** — Le flux déclare sa source Sigma, sa correspondance de champs et sa Table des constats. Une règle qui demande une autre source ne tourne pas sur ce flux. Une règle qui demande une précision que le flux ne donne pas tourne quand même : PNeX préfère un constat de trop à un angle mort. D1472 remplace la liste de flux dans la règle et l'objet `FieldMapping`.
- **D1469** — Une règle retirée par SigmaHQ reste active chez l'org, avec un avis et sa remplaçante si elle existe.
- **D1470** — Le pack `detection` porte les techniques ATT&CK comme objets, reliés aux règles et aux dossiers.

Réglage selon D563 :

| Action d'une machine | Mode par défaut |
|---|---|
| Le pipeline remplit le catalogue | `autonomous` : rien ne s'active |
| Changer ou retirer la version d'une règle active | `human` |
| Constat élevé ou critique vers un dossier | `human` (K30) |
| Exception écrite par un agent | `human` |
| Règle écrite par l'assistant ou un client MCP | `human` : le serveur refuse `enabled: true` et toute retouche d'une règle activée |

## 6. Interfaces

| Interface | Rôle |
|---|---|
| `/api/v1/detection-rules` | Liste, création, lecture, nouvelle version, suppression, versions. Droits `detections:read`, `write` et `delete` |
| `POST /api/v1/detection-rules/test` | Essai d'un texte sur un événement, sans rien garder |
| Outils `list_`, `get_`, `test_`, `create_` et `update_detection_rule` | L'assistant écrit un brouillon |
| `kind: DetectionRule`, `DetectionException` | Manifestes, donc `pnex apply`, `diff` et `get` |
| `detections: true` dans `subscriptions` | Accord du client, dans la politique de l'outpost |
| `detections` dans `PATCH /api/v1/outposts/{id}` | Source, correspondance et Table des constats d'un abonnement. Droits `outposts:manage`, `detections:write` et `datasets:write` |
| `webhook.series.detection` dans un connecteur | Le même réglage pour un webhook |
| `POST /api/v1/outpost/rules` | L'outpost lit les règles d'un abonnement. Réponse 204 si elles n'ont pas changé |
| Table des constats | `at`, `series`, `entity` (JSON), `rule`, `title`, `level`, `author`, `rule_version`, `count`, `stream`, `environment` |
| Correspondances fournies par `rsigma` | `ecs_windows`, `ecs_linux`, `sysmon`, `fibratus_windows`. Le flux ajoute ses propres champs |

## 7. Reste à faire

| Lot | Contenu | Vérification |
|---|---|---|
| **DR1** ✅ | Moteur, objet, versions, manifeste, page avec un essai sur un événement, outils de l'assistant | 3 807 règles lues sur 3 807, 470 cas vus sur 474 |
| **DR2** | Pack `detection`, lecteur `contents`, tags dans le connecteur `git`, catalogue, copies et propositions de mise à jour (D1471) | Une seconde lecture sans changement ne fait rien |
| **DR3** ✅ | Moteur dans l'outpost et le webhook, correspondances, champs manquants, constats | Une ligne coupée ne perd ni ne double un constat. Moteur seul, sur 16 cœurs : 118 000 événements par seconde avec 1 815 règles, 95 000 avec 3 048. Reste à mesurer : la chaîne Kafka entière, avec un mélange réel d'événements |
| **DR4** | Gravité vers proposition, exceptions | Une attaque jouée donne un seul dossier |
| **DR5** | Couverture ATT&CK | Une source coupée passe à « aveugle » |
| **DR6** | Enchaînements | Dix échecs puis un succès, avec un arrêt au milieu |
| **DR7** | Réglage assisté et prouvé | Une exception trop large est refusée |
| **DR8** | Règles pour les agents IA | Une injection connue met l'action en attente |

Ordre conseillé : DR3, DR2, DR4, puis DR5 à DR8. DR3 passe avant DR2, car quelques règles collées à la main suffisent à éprouver le live.

Questions :

- **Q-DR1** (retenue le 2026-12-20, Shan peut la changer) : le pipeline suit les versions publiées, pas la branche `master`.
- **Q-DR2** : `rsigma` a 10 mois et un auteur principal. Si le projet s'arrête, PNeX reprend-il le code (MIT) ou écrit-il les 13 opérateurs utilisés ? Les cas de test servent de filet dans les deux cas.
- **Q-DR3** : lire le format ATR tel quel, ou convertir ses règles en Sigma ? La liste de SigmaHQ annonce un export vers Sigma, mais la documentation d'ATR ne le décrit pas. À vérifier avant DR8.
- **Q-DR4** : fouiller le passé chez le client avec la même règle (Elasticsearch, OpenSearch) ? Cette voie attend le lecteur IT1 et un convertisseur. `rsigma-convert` existe, il n'est pas mesuré.

**Attention :** un flux mal nommé ne donne aucune erreur, seulement moins de constats. Vérifier les champs manquants avant de croire une couverture.
