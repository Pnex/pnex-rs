# Règles de détection sur les événements (D1453–D1477)

| | |
|---|---|
| **Statut** | DR1 à DR8 sont codés le 2026-12-21 : moteur, objet, versions, flux d'un outpost et d'un webhook, règles d'un dépôt git, propositions, exceptions, couverture ATT&CK, enchaînements, réglage prouvé et règles pour les agents IA. Shan a fixé D1453 à D1459 et D1471 le même jour, et le périmètre de D1463 à D1466. Les autres décisions sont proposées. |
| **Numérotation** | D1453–D1477, lots DR1–DR8, questions Q-DR1–Q-DR4. |
| **Repose sur** | `live-monitoring.md` (D1391–D1399), `connectors.md` (connecteur `git`, D1360), `api.md` (manifestes, D1351–D1356), `proposals.md` (D563), `cases.md` (K30), `it-operations.md` (D1001, D1018, D1027) |
| **Étude** | `../journal/sigma-study-2026-12-20.md` : mesures, licence, projets lus |

## 1. Résumé

Une règle de détection décrit un événement suspect, par exemple une commande qui efface des journaux. PNeX applique ces règles aux événements d'un client pendant leur passage, puis jette les événements. Seul un constat reste : la règle, l'objet, l'heure et le nombre de fois.

PNeX reprend le format public Sigma et toutes les règles du projet SigmaHQ. Une org en active, en crée, en importe et en corrige. Un constat grave devient une proposition dans un dossier d'enquête.

## 2. Concepts

| Terme | Définition |
|---|---|
| **Événement** | Une ligne de journal du client, au format JSON. PNeX ne la garde pas (D1001). |
| **Règle de détection** | Description d'un événement suspect, au format Sigma. À ne pas confondre avec une règle (`Rule`, D829), qui lit des objets ou une série. |
| **Catalogue de règles** | Les règles désactivées de l'org, venues d'un dépôt git ou écrites par elle. |
| **Source d'une règle** | Le dépôt git dont elle vient. |
| **Source d'événements** | Produit, catégorie et service d'un flux : `windows` et `process_creation`, par exemple. Une règle nomme la source qu'elle lit. |
| **Correspondance de champs** | Liste qui relie les noms de champs d'un flux aux noms que les règles lisent. |
| **Modèle** | Règle qui porte une valeur à fournir, écrite `%nom%`. Exemple : la liste des comptes d'administration. |
| **Exception** | Entrée de `spec.exceptions` qui écarte des événements attendus. Le texte Sigma de la règle ne change pas. |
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

Un pipeline lit le dépôt git des règles et les écrit dans l'org, désactivées. PNeX n'embarque aucune règle dans son programme.

```mermaid
sequenceDiagram
  participant G as Dépôt git
  participant P as Pipeline
  participant R as Règles de l'org
  participant O as Personne
  P->>G: la version a-t-elle changé ?
  G-->>P: non : rien à faire
  G-->>P: oui : fichiers de la version
  P->>R: règle nouvelle : créée désactivée
  P->>R: règle désactivée et non modifiée : version suivante
  P->>O: règle activée ou modifiée : proposition
  O->>R: accepte, une par une ou en lot
```

- **Un pack livre le pipeline.** Le pack `detection` crée le connecteur `sigma_rules`, qui pointe vers le dépôt public SigmaHQ, et un pipeline hebdomadaire. Une org sans accès à internet fait pointer ce connecteur vers sa copie.
- **Un dépôt de l'org suit la même voie.** Son pipeline lit les fichiers avec `records: contents`, puis les écrit avec `write: { detections: {} }`.
- **Suivre une version publiée.** SigmaHQ publie une version par trimestre environ, sous un tag `r2026-07-01`. Le pipeline lit la dernière version publiée (`latest_tag: "r*"`), jamais la branche `master`.
- **Identité** : l'`id` Sigma de la règle la relie à sa source. Un fichier déplacé garde donc sa règle. Sans `id`, le chemin du fichier en tient lieu.
- **Fichiers laissés de côté** : un identifiant en double, un fichier qui ne contient pas une seule règle, une règle illisible. L'historique du pipeline donne chaque fichier avec sa raison.
- **Secret masqué** : la lecture d'un dépôt remplace un secret par `***` (`code-map.md`). Dans une règle, `***` déclenche sur tout événement. PNeX refuse donc ce fichier. SigmaHQ en a 6 sur 4 561.

**Attention :** les lignes écrites doivent être toutes les règles voulues du dépôt. Une règle absente des lignes est signalée comme retirée.

### 3.2 Versions et copies

Chaque enregistrement crée une version, avec son auteur et sa date. Une personne relit une ancienne version et la reprend. C'est le mécanisme des autres objets de PNeX.

Une règle venue d'un dépôt garde le lien vers sa source : dépôt, version, chemin et empreinte du texte reçu. Elle est la copie de l'org. Il n'y a pas de second objet (D1473).

```mermaid
---
config:
  layout: elk
---
flowchart TD
  up[La source a un autre texte] --> q{Activée, ou modifiée<br/>par l'org ?}
  q -->|non| v[Version suivante, seule]
  q -->|oui| p[Proposition, avec l'écart]
  p -->|acceptée| w[Version suivante]
  p -->|rejetée| k[Le texte reste]
  g[La source retire la règle] --> a{Activée ?}
  a -->|non| m[Règle marquée retirée]
  a -->|oui| o[Proposition de la désactiver]
```

- **Rien n'est écrasé** : une règle que l'org a modifiée garde son texte. L'écran dit que la source a changé.
- **Réglages de l'org** : `enabled` et `values` appartiennent à l'org. Une nouvelle version de la source change seulement `spec.rule`.
- **Même question une seule fois** : un rejet vaut pour ce texte. Un texte plus récent pose une nouvelle question.
- **Reprendre plus tard** : la page de la règle met le texte de la source dans l'éditeur. La personne l'enregistre.
- **Proposition dépassée** : si l'org a changé le texte depuis la comparaison, accepter est refusé. La page de la règle reste la voie.
- **Copier pour modifier** : une personne copie la règle dans une règle nouvelle, sans lien avec la source. L'auteur d'origine reste cité.
- **Supprimer** : une règle supprimée revient, désactivée, avec la prochaine version de sa source.

### 3.3 Activer, créer, importer

| Voie | Geste |
|---|---|
| Écran | Filtrer par source, gravité, état, étiquette ou technique ATT&CK, puis activer ou désactiver toutes les règles filtrées |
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

La suite reprend D1399 : une personne décide. L'org change le seuil de gravité sur chaque flux (`cases.from`), jusqu'à « jamais ». Elle peut aussi demander un flow pour toutes les gravités.

- **Objet connu** : le flux dit le type d'objet, la propriété unique et la partie de l'entité qui le nomment (`cases.object_type`, `cases.key`, `cases.by`). Sans ce réglage, la proposition porte l'entité en texte.
- **Une question par entité** (D1474) : une règle qui se déclenche ensuite rejoint la proposition ouverte. Après une décision, les règles déjà nommées restent muettes un jour pour cette entité. Une règle nouvelle pose une nouvelle question, dans le dossier de la première si elle est acceptée.
- **Afflux** : un pas pose 20 questions au plus, les plus graves d'abord. Les autres entités partagent une seule question, qui nomme chaque règle et son compte. La Table garde toutes les lignes.
- **Échec** : si l'objet ou sa clé n'existe plus, la proposition part avec l'entité en texte.

### 3.6 Exceptions et réglage prouvé

Une exception est une entrée de `spec.exceptions`, dans le manifeste de la règle (D1475). Son contenu est la section `filter` d'un filtre Sigma, sans `rules`. Une nouvelle version de la source change seulement `spec.rule`, donc elle n'efface pas l'exception.

```yaml
spec:
  enabled: true
  exceptions:
    - reason: Sauvegarde de nuit
      until: 2027-03-20
      filter:
        selection: { SubjectUserName: svc-backup }
        condition: not selection
```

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

- **Cas de test** (D1476) : `spec.tests` porte 20 cas de test au plus. Un cas donne un événement et `matches`, qui dit si la règle doit le trouver. Chaque enregistrement rejoue les cas, quel que soit l'auteur. Une exception qui écarte un cas à trouver est refusée (`excepted`). Une règle qui ne trouve plus un cas est refusée (`missed`), de même qu'une règle qui trouve un cas à écarter (`found`). Une règle qui porte des cas de test ne prend jamais seule le nouveau texte de sa source : une personne l'accepte, et les cas le prouvent.
- **Preuves** : l'exception cite 3 rejets au moins, de 2 personnes au moins, comme une compétence apprise (D1135).
- **Fin de vie** : une exception porte une date de fin (`until`, en UTC). Sans date, une personne écrit pourquoi (`reason`). Le lendemain de la date, la règle voit de nouveau ces événements.
- **Essai** : l'essai d'un texte dit si la règle se déclenche et si une exception écarte l'événement.
- **Limite** : une règle porte 50 exceptions au plus. Une exception vaut pour sa règle seule.
- **Limite** : PNeX n'a pas l'événement rejeté (§3.4). L'agent lit seulement les champs du constat. Un cas de test plus précis vient du client : il colle l'événement dans l'essai, puis le garde comme cas de test.

### 3.7 Enchaînements

Sigma définit sept types d'enchaînement : compte, valeurs distinctes, proximité, proximité ordonnée, somme, moyenne et centile. Le dépôt SigmaHQ n'en contient aucun : l'org écrit les siens. Un enchaînement est une règle de détection : son texte est une section `correlation` de Sigma. Sa liste `rules` donne le `metadata.name` des règles qu'il lit.

```mermaid
sequenceDiagram
  participant F as Flux
  participant R as Règles
  participant E as Enchaînements
  participant P as PNeX
  F->>R: événement
  R-->>E: détection et champs de groupe, gardés jusqu'à la fin du pas
  Note over E: le pas se ferme
  E->>E: lit les détections du pas, dans l'ordre de leur heure
  E->>P: constats du pas et état des enchaînements
  P->>P: garde l'état avec la position
```

- **Heure de l'événement** : les fenêtres suivent l'heure de l'événement, jamais celle de la lecture. Un rejeu donne donc les mêmes constats.
- **Fin du pas** : un enchaînement lit les détections d'un pas seulement quand ce pas se ferme. Son état correspond donc toujours à la position du flux.
- **État** : chaque pas envoyé porte l'état des enchaînements à sa fin, et PNeX le garde (`detection_chain_states`, les 100 derniers). Au démarrage, l'outpost demande les règles avec le début du premier pas non gardé. La réponse porte l'état de ce moment. Un arrêt brutal ne perd ni ne double aucun événement.
- **Webhook** : chaque appel lit l'état et l'écrit dans sa transaction. Un appel envoyé deux fois compte une seule fois.
- **Ce que l'enchaînement garde** : la détection et les champs de `group-by` et de la condition. L'événement reste chez le client. Un pas garde 1 000 000 de détections au plus, et l'état prend 8 Mo au plus.
- **Règles lues** : un enchaînement activé lit des règles activées. L'enregistrement refuse les autres et les nomme (`chain_rules`). Comme dans Sigma, un enchaînement lu par un autre ne donne pas de constat seul, sauf si l'autre porte `generate: true`.
- **Seuil bas** : `rsigma` vérifie la condition à chaque événement. Une condition « moins de » ou « égal », une moyenne, une médiane ou un centile donneraient donc un constat avant la fin de la fenêtre. PNeX les refuse (`chain_window`).
- **Essai** : un essai lit un événement seul. Il refuse donc un enchaînement : l'auteur essaie les règles qu'il lit.

### 3.8 Couverture

La page montre les techniques ATT&CK par tactique. Chaque technique a un état :

| État | Sens |
|---|---|
| Couverte | Une règle active, et sa source a envoyé des événements depuis 24 heures |
| Aveugle | Une règle active, mais sa source se tait ou un champ manque |
| Disponible | Une règle du catalogue, inactive |
| Sans règle | Aucune règle connue |

Les techniques et les tactiques viennent du fichier STIX public de MITRE ATT&CK, par l'import « Techniques ATT&CK » du pack `detection`. Cet import tourne chaque semaine. Une technique est un objet `attack_technique`, reliée à ses tactiques par le lien `in_tactic`.

Une règle nomme une technique par un tag : `attack.t1059.001`. ATT&CK retire parfois un identifiant au profit d'un autre. La propriété `replaces` garde l'ancien identifiant : une règle qui le porte compte pour la nouvelle technique.

Une source est « vivante » si son flux a écrit un pas depuis 24 heures. Un champ manque si le flux le signale dans ses champs jamais vus. La page compte une technique avec ses sous-techniques.

### 3.9 Règles pour les agents IA

Les agents de PNeX lisent des textes venus de tiers. Les mêmes règles surveillent ce qu'ils lisent et ce qu'ils demandent : injection d'instructions, outil piégé, fuite de secrets.

```mermaid
sequenceDiagram
  participant A as Agent ou assistant
  participant W as Règles de l'org
  participant O as Outil
  participant H as Personne
  A->>O: lecture
  O-->>W: texte rendu
  W-->>A: constat
  A->>W: écriture demandée
  W->>H: proposition, avec la règle et son auteur
  H->>O: accepte : l'écriture s'exécute
```

- **Source** : une règle pour les agents porte `product: pnex` et `service: agent`. Elle ne se règle sur aucun flux : une règle activée surveille l'assistant et chaque agent interne de l'org.
- **Événements** : la tâche d'un agent, chaque appel d'outil et chaque texte rendu par un outil. Les champs portent les noms d'ATR : `content`, `user_input`, `tool_name`, `tool_args`, `tool_input` et `tool_response`. PNeX essaie aussi le texte sans ses caractères invisibles.
- **Effet** : un constat ne bloque aucune lecture. Chaque écriture suivante du run attend une personne, quel que soit le mode de l'agent (D563). La réponse d'un validateur ne compte plus si une règle a trouvé quelque chose pendant son run.
- **Panne** : si PNeX ne peut pas lire ou faire tourner toutes les règles activées, les écritures attendent aussi une personne.
- **Règles** : le projet ATR (licence MIT) publie ses règles dans son format. Le pipeline « Règles pour les agents IA » du pack `detection` suit sa dernière version. PNeX réécrit chaque règle en Sigma, puis rejoue les cas de test de son auteur. Une règle qui rate un cas n'entre pas, et l'historique du pipeline donne la raison.

| Raison | Sens |
|---|---|
| `sigma` | Une expression que le moteur refuse, souvent parce qu'elle regarde avant ou après le texte trouvé |
| `atr_field` | La règle lit une mesure propre à ATR, pas un texte |
| `atr_cases` | La règle réécrite rate un cas de son auteur |
| `atr_unproved` | Aucun cas à trouver n'est lisible |
| `atr_condition`, `atr` | Une forme inconnue |

**Attention :** ces règles cherchent des mots. Un texte qui parle d'une attaque peut déclencher une règle. Activer d'abord les règles `stable`, avec le filtre `atr.stable`, puis lire les propositions.

**Attention :** les expressions des règles activées pour les agents partagent 128 Mo. Les 47 règles `stable` tiennent ensemble, mais 149 règles sur 749 seulement si toutes sont activées. Si une règle activée ne peut pas tourner, chaque écriture d'un agent attend une personne, et la proposition le dit.

Un enchaînement ne lit pas les agents. Un agent `hosted` et un client MCP ne passent pas par cette surveillance : leurs textes ne traversent pas la boucle d'agent du serveur.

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

- **D1460** — Une règle de détection est un objet à manifeste (`DetectionRule`). La correspondance est un réglage du flux (D1472).
- **D1461** — Le document Sigma reste mot pour mot dans l'objet. PNeX n'invente pas de format.
- **D1462** — Les noms de champs vivent dans la correspondance, jamais dans une règle modifiée.
- **D1467** — Le lecteur `code` donne `records: contents`, utile à tout fichier texte d'un dépôt.
- **D1468** — Un constat est une série avec une colonne `rule` (D1393). Aucune seconde mécanique d'envoi.
- **D1472** — Le flux déclare sa source Sigma, sa correspondance de champs et sa Table des constats. Une règle qui demande une autre source ne tourne pas sur ce flux. Une règle qui demande une précision que le flux ne donne pas tourne quand même : PNeX préfère un constat de trop à un angle mort. D1472 remplace la liste de flux dans la règle et l'objet `FieldMapping`.
- **D1473** — Le catalogue est l'ensemble des règles désactivées de l'org, pas une Table à part. Une seule liste, un seul droit et un seul historique suffisent.
- **D1474** — Une entité d'un flux porte une seule question ouverte. Les règles suivantes la rejoignent, et une règle décidée reste muette un jour.
- **D1475** — Une exception vit dans le manifeste de sa règle, pas dans un objet à part. Elle hérite des versions, des droits, de l'historique et de la proposition de mise à jour. Une exception commune à plusieurs règles se répète dans chacune. Un objet commun se justifie si une org en répète beaucoup.
- **D1476** — Les cas de test d'une règle vivent dans son manifeste (`spec.tests`), comme ses exceptions. Chaque enregistrement les rejoue, et toutes les exceptions comptent, même celles dont la date est passée.
- **D1477** — Une règle ATR est réécrite en Sigma à l'import, et ses propres cas de test la prouvent (réponse de Shan à Q-DR3, 2026-12-21). Un seul moteur lit toutes les règles. Un constat dans un run d'agent envoie chaque écriture suivante à une personne.
- **D1469** — Une règle retirée par SigmaHQ reste active chez l'org. Une proposition demande de la désactiver.
- **D1470** — Le pack `detection` porte les techniques ATT&CK comme objets, reliés aux règles et aux dossiers.

Réglage selon D563 :

| Action d'une machine | Mode par défaut |
|---|---|
| Le pipeline crée une règle, ou met à jour une règle désactivée et non modifiée | `autonomous` : rien ne s'active |
| Changer ou retirer la version d'une règle active | `human` |
| Constat élevé ou critique vers un dossier | `human` (K30) |
| Exception écrite par un agent | `human` |
| Écriture d'un agent après un constat dans son run | `human`, quel que soit le mode de l'agent |
| Règle écrite par l'assistant ou un client MCP | `human` : le serveur refuse `enabled: true` et toute retouche d'une règle activée |

## 6. Interfaces

| Interface | Rôle |
|---|---|
| `/api/v1/detection-rules` | Liste, création, lecture, nouvelle version, suppression, versions. Droits `detections:read`, `write` et `delete` |
| `POST /api/v1/detection-rules/enable` | Activer ou désactiver toutes les règles des filtres. `expected_count` évite d'agir sur une autre liste que celle lue |
| `write: { detections: {} }` | Cible d'un pipeline : des fichiers Sigma deviennent des règles. Droit `detections:write` |
| Proposition `detection_rule_update` | Nouveau texte ou retrait d'une règle activée ou modifiée |
| `POST /api/v1/detection-rules/test` | Essai d'un texte sur un événement, sans rien garder |
| Outils `list_`, `get_`, `test_`, `create_` et `update_detection_rule` | L'assistant écrit un brouillon |
| `kind: DetectionRule` | Manifeste, donc `pnex apply`, `diff` et `get` |
| `detections: true` dans `subscriptions` | Accord du client, dans la politique de l'outpost |
| `detections` dans `PATCH /api/v1/outposts/{id}` | Source, correspondance, Table des constats et suite (`cases`) d'un abonnement. Droits `outposts:manage`, `detections:write` et `datasets:write` |
| `webhook.series.detection` dans un connecteur | Le même réglage pour un webhook |
| `POST /api/v1/detection-rules/{rule}/exception-proposals` | Une machine propose une exception (`exception`, `rejected`). Réponse 201, ou 422 `detection-exception-unproven` (args `found`, `people`, `cases`) |
| `POST /api/v1/outpost/rules` | L'outpost lit les règles d'un abonnement. Réponse 204 si elles n'ont pas changé. Avec `before`, la réponse porte aussi l'état des enchaînements (`chains`) à ce moment |
| `GET /api/v1/detection-rules/coverage` | Chaque technique, ses tactiques, son état et ses règles activées ou désactivées. Droit `detections:read` |
| Table des constats | `at`, `series`, `entity` (JSON), `rule`, `title`, `level`, `author`, `rule_version`, `count`, `stream`, `environment` |
| Correspondances fournies par `rsigma` | `ecs_windows`, `ecs_linux`, `sysmon`, `fibratus_windows`. Le flux ajoute ses propres champs |

## 7. Reste à faire

| Lot | Contenu | Vérification |
|---|---|---|
| **DR1** ✅ | Moteur, objet, versions, manifeste, page avec un essai sur un événement, outils de l'assistant | 3 807 règles lues sur 3 807, 470 cas vus sur 474 |
| **DR2** ✅ | Pack `detection`, lecteur `contents`, tags dans le connecteur `git`, lien vers la source, propositions de mise à jour (D1471), activation en lot | Une seconde lecture sans changement ne fait rien |
| **DR3** ✅ | Moteur dans l'outpost et le webhook, correspondances, champs manquants, constats | Une ligne coupée ne perd ni ne double un constat. Moteur seul, sur 16 cœurs : 118 000 événements par seconde avec 1 815 règles, 95 000 avec 3 048. Reste à mesurer : la chaîne Kafka entière, avec un mélange réel d'événements |
| **DR4** ✅ | Gravité vers proposition, exceptions | Une attaque jouée donne un seul dossier |
| **DR5** ✅ | Couverture ATT&CK : pack, page, `GET /api/v1/detection-rules/coverage` | Une source coupée passe à « aveugle » |
| **DR6** ✅ | Enchaînements dans l'outpost et le webhook, état gardé avec la position | Dix échecs puis un succès, avec un arrêt au milieu. Un arrêt après deux pas gardés : le 25ᵉ événement donne un seul constat, jamais un 26ᵉ |
| **DR7** ✅ | Cas de test dans le manifeste, rejoués à chaque enregistrement. Exception proposée par une machine à partir des rejets, vérifiée par le serveur, acceptée par une personne | Une exception trop large est refusée. Deux rejets, ou une seule personne, ne suffisent pas |
| **DR8** ✅ | Règles ATR réécrites en Sigma, surveillance de l'assistant et des agents internes | Une injection connue met l'écriture en attente, même en mode automatique. 749 règles ATR reprises sur 849. Sur 103 pages d'aide sans attaque, 7 déclenchent une règle si toutes tournent, 1 avec les seules règles `stable` |

Les validations encore ouvertes (mesure en charge, essais sur une vraie org) ont leur méthode et leur suivi dans `docs/journal/detection-rules-validation-2026-12-21.md`.

Reste : les agents `hosted` et les clients MCP (§3.9). Les cas de test de SigmaHQ (`regression_data`) n'arrivent pas encore dans `spec.tests` : le pipeline doit relier chaque fichier d'événements à sa règle. Une preuve rejouée sur une technique (§3.8) reste à faire. Un seuil bas qui attend la fin de sa fenêtre (§3.7) reste à faire.

Questions :

- **Q-DR1** (retenue le 2026-12-20, Shan peut la changer) : le pipeline suit les versions publiées, pas la branche `master`.
- **Q-DR2** : `rsigma` a 10 mois et un auteur principal. Si le projet s'arrête, PNeX reprend-il le code (MIT) ou écrit-il les 13 opérateurs utilisés ? Les cas de test servent de filet dans les deux cas.
- **Q-DR4** : fouiller le passé chez le client avec la même règle (Elasticsearch, OpenSearch) ? Cette voie attend le lecteur IT1 et un convertisseur. `rsigma-convert` existe, il n'est pas mesuré.

**Attention :** un flux mal nommé ne donne aucune erreur, seulement moins de constats. Vérifier les champs manquants avant de croire une couverture.
