# Propositions et décisions (D367, D371–D377, D1135–D1146, D1148)

| | |
|---|---|
| **Statut** | Codé : lots P0 à P4. Reste : acceptation automatique pour `object_upsert` et les imports, proposition d'objet dans un mapping. Paire IA / humain (D1135–D1146) : acceptée le 2026-12-10, lots 1 à 3 codés (§7). |
| **Décision mère** | D367 (`ontology.md` §11) : la proposition est un objet du noyau. |
| **Renvois** | `ontology.md` (D176–D191, provenance D184, packs D190, réglages D368), `cases.md` (détections), `media.md` (D275 voix), `operational-platform.md` (D563, D998), `agents.md` (porte de validation, compétences §3.13, évaluation D1033), `flow-engine.md` (D1137), `iam.md` (D1143), `crm.md` (D445, D1146), `governance.md` (D804) |

## 1. Résumé

Une proposition est une écriture que la plateforme ne fait pas seule, parce qu'elle n'est pas sûre que la donnée soit vraie. Une machine la produit : import, flow, détecteur, modèle, agent. Un humain l'accepte ou la rejette depuis une seule boîte, « À valider ». Accepter écrit par les mêmes services que l'UI. Chaque décision reste dans un journal complet, et une valeur rejetée ne revient jamais.

Un lien déduit passe par une proposition, posée par un flow ou un humain. Un pipeline de collecte ne fige jamais un lien déduit (D998).

Chaque écriture de l'IA garde son pendant humain : la décision, la correction ou le texte final. Cette paire IA / humain fait partie de l'ADN de PNeX (D1135). L'écart entre les deux textes nourrit une compétence versionnée, qu'une personne active après lecture du diff (§3.5).

## 2. Concepts

| Terme | Définition |
|---|---|
| **Proposition** | Écriture en attente d'un humain, dans la table `proposals`. |
| **Producteur** | Ce qui crée la proposition : import, nœud de flow, détecteur, modèle, agent, assistant. Son `origin` le nomme. |
| **Empreinte** | Clé calculée par le producteur (type, extrémités, clé, valeurs). Elle est unique par org. |
| **Décision** | Acceptation ou rejet, avec qui, quand et le motif. |
| **Règle d'org** | Seuil qui accepte une proposition sans humain (D377). |
| **Destinataire** | Membre, équipe ou rôle de l'org à qui la proposition est demandée (`assignee`, D1063). |
| **Échéance** | Date `due_at` après laquelle la proposition passe à `escalate_to`, une seule fois. |
| **Statut de tri** | Choix métier sur une donnée vraie (signal retenu ou écarté). Ce n'est pas une proposition. |
| **Paire IA / humain** | Une valeur écrite par l'IA et la valeur qu'une personne a validée, corrigée ou envoyée à sa place. Les deux restent en base (D1135). |
| **Retouche** | Paire IA / humain de deux textes, avec son diff au niveau des mots, son auteur et la version de compétence qui a écrit le texte IA (D1136). |
| **Paire déclarée** | Propriété d'un type qui déclare `final_of` : elle porte le texte final d'une autre propriété, écrite par l'IA (D1136). |

Exemples de propositions : un lien de groupe tiré de Wikidata, le site web d'une organisation, une société retrouvée par son nom, la voix d'une personne, un événement détecté, une extraction par LLM. Un constat d'écart d'une règle déterministe est un fait daté, et son suivi est un workflow (D1150).

```mermaid
classDiagram
  class Producteur {
    origin
  }
  class Proposition {
    kind
    fingerprint
    status
    confidence
  }
  class Decision {
    decided_by
    reason
  }
  class Ecriture["objet ou lien écrit"]
  Producteur --> Proposition : propose
  Proposition --> Decision : 0..1
  Decision --> Ecriture : applied, provenance proposal:id
```

## 3. Fonctionnement

### 3.1 Cycle de vie d'une proposition

```mermaid
stateDiagram-v2
  [*] --> proposed : producteur
  proposed --> accepted : humain ou règle d'org
  proposed --> rejected : humain
  proposed --> superseded : version plus récente de la même cible
  proposed --> expired : expires_at atteint, empreinte libérée
  proposed --> proposed : même empreinte reçue, preuves et confiance mises à jour
  accepted --> [*]
  rejected --> [*] : empreinte bloquée à jamais
  superseded --> [*]
  expired --> [*]
```

Une nouvelle valeur (une autre mère, un autre site) fait une autre empreinte. Accepter et rejeter sont idempotents. Une décision contraire à une décision passée répond `proposal-decided` (409).

### 3.2 Accepter

```mermaid
sequenceDiagram
  participant H as Humain
  participant B as Boîte « À valider »
  participant P as services ontology::proposals
  participant S as Services objets et liens
  H->>B: Accepter, ou Corriger et accepter
  B->>P: POST /proposals/{id}/decision
  P->>P: proposals:decide et droit d'écrire le type (D188)
  P->>S: même écriture que l'UI, base_version
  alt objet modifié depuis base_version
    S-->>P: 409
    P-->>H: rejeter ou relancer le producteur
  else
    S-->>P: objet ou lien écrit
    P-->>H: accepted, provenance proposal:<id>
  end
```

L'écriture se fait sous l'utilisateur qui décide. L'origine machine reste lisible sur la proposition. « Corriger et accepter » remplace les valeurs proposées, et la correction reste sur la décision (D1153). Un rejet peut porter un motif de 500 caractères au plus.

### 3.3 Producteurs

```mermaid
---
config:
  layout: elk
---
flowchart LR
  imp[Import : lien propose true] --> T[(proposals)]
  lu[Nœud link_upsert propose] --> T
  ou[Nœud object_upsert propose] --> T
  det[Détecteur de dossier : case_event] --> T
  ag[Agent interne : tool_call] --> T
  ret[File de rétention : object_erase] --> T
  gov[Gouvernance : dataset_mark] --> T
  op[Lecture à accorder : outpost_read] --> T
  mf[Manifestes d'une machine : manifest_apply] --> T
  dr[Source d'une règle de détection : detection_rule_update] --> T
  ex[Exception d'une machine : detection_exception] --> T
  voix[speech_attributions origine voice] -.lecture.-> boite[Boîte « À valider »]
  T --> boite
```

Le pack ne déclare plus d'état `to_validate`. Il déclare qui propose.

- **Import** : une entrée de lien d'un mapping peut porter `propose: true`. Le diff l'indique. L'écriture crée la proposition dans la même transaction. Premier cas : les liens Wikidata de `companies_fr`.
- **`link_upsert`** : l'option `propose` garde `msg.payload.confidence` et `evidence`. La réponse est `{proposed, proposal_id}`. Premier cas : le flow de présence web écrit à partir de 80 et propose de 40 à 79.
- **`object_upsert`** : l'option `propose` crée `object_create` pour un objet absent. Pour un objet présent, elle crée `object_update` avec les seules propriétés et le titre qui diffèrent, sur `base_version`. Si rien ne diffère, rien n'est proposé. La réponse est l'objet tel qu'il est (`null` s'il n'existe pas) et `msg.proposed = true`. Un objet absent peut porter `msg.links` (`[{link_type, target_id}]`, 10 au plus) : ces liens partent de lui et se créent à l'acceptation (D1147). Le nœud vérifie tout de suite le type de lien et la cible vivante de l'org.
- **Dossiers** : une détection est une proposition `case_event`. `target_id` est le dossier. L'empreinte est `case_event|<dossier>|<key>`, donc un recalcul ne repropose rien. Accepter crée l'événement. Les routes du dossier passent par la décision commune. Une détection sur une série peut n'avoir aucun dossier : `values.new_case` vaut alors `true`, et accepter ouvre le dossier (`live-monitoring.md` D1399).
- **Voix** : la boîte lit `speech_attributions` d'origine `voice` (`kind = voice_span`) en lecture seule. La décision reste dans la relecture du média, et la décision commune répond 404. La voix est lue sur place, elle n'est pas copiée dans la table des propositions.
- **Lecture d'une source privée** : `outpost_read`, demandée par une personne ou un agent depuis un dossier (`it-operations.md` D1336). Une règle d'org ne l'accepte jamais. Seul un agent validateur nommé dans la règle d'accord de l'outpost peut l'accepter seul (D1345).
- **Manifestes d'une machine** : `manifest_apply`, déposée par un compte de service (`api.md` D1355). Accepter applique tous les fichiers avec les droits du décideur. Une règle d'org ne l'accepte jamais.
- **Règle de détection** : `detection_rule_update`, déposée par le pipeline qui suit un dépôt (`detection-rules.md` D1471). Accepter demande `detections:write`. Une règle d'org ne l'accepte jamais.
- **Exception d'une machine** : `detection_exception`, déposée par un agent, l'assistant ou un client MCP (`detection-rules.md` D1466). Le serveur vérifie d'abord les rejets cités et les cas de test. Accepter demande `detections:write`. Une règle d'org ne l'accepte jamais.
- **Autres kinds** : `tool_call` (écriture d'un agent interne, `agents.md` D785, porte D563), `object_erase` (effacement de données personnelles, `crm.md` D445), `dataset_mark` (marquage d'une Table, `governance.md` D804). Une règle d'org ne les accepte jamais.

### 3.4 Acceptation automatique (D377)

```mermaid
sequenceDiagram
  participant F as Fonction du pack
  participant N as Nœud link_upsert
  participant P as services proposals
  F->>F: lit le seuil par pack_setting (D368)
  F->>N: msg.payload.accept = texte de la règle
  N->>P: proposer
  alt empreinte déjà rejetée
    P-->>N: reste rejetée (D372)
  else
    P->>P: accepter, decided_by vide, motif = règle
    alt écriture refusée (cardinalité, validation)
      P-->>N: proposition ouverte pour un humain
    end
  end
```

L'UI affiche « Automatique : <règle> », par exemple `web_presence.confirm_threshold >= 80 (score 92)`. Le code du flow peut déjà écrire sans proposer : `accept` n'ouvre donc aucun droit nouveau.

### 3.5 Paire IA / humain : apprendre des corrections (D1135–D1146)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  ia[llm_text + compétence active] --> brou[Propriété IA]
  pers[Personne : corrige, envoie] --> fin[Propriété finale]
  corr[Proposition acceptée corrigée] --> ret
  brou --> ret[Retouche]
  fin --> ret
  ret --> diff[Diff des mots changés]
  diff --> ag[Agent hebdomadaire]
  ag --> sv[Proposition instruction_version]
  sv --> rej[Rejeu sur les cas]
  rej --> box[Boîte « À valider »]
  box -->|accepter| act[Nouvelle version active]
  box -->|rejeter avec motif| mot[Motif relu par l'agent]
  act --> ia
```

Une retouche a trois sources :
- **Paire déclarée** : un type déclare qu'une propriété finalise une autre (`content` finalise `draft` dans `crm`, D1146). La retouche existe dès que les deux propriétés ont une valeur.
- **Proposition corrigée** : une proposition acceptée avec d'autres valeurs que les valeurs proposées. Les valeurs proposées sont le texte IA, les valeurs acceptées sont le texte final.
- **Même propriété réécrite** : une valeur marquée IA (D1066), puis réécrite par une personne. Cette source demande l'historique du pack (`history: true`). Elle reste à faire (§7).

Le moteur calcule le diff au niveau des mots. Le producteur du texte final retire d'abord le fil cité et la signature. Ce nettoyage dépend de la source, donc il reste dans le pipeline ou le flow de l'org, jamais dans le moteur. L'auteur d'une retouche est le membre dont un identifiant e-mail correspond à l'auteur du texte final. Une retouche sans membre reste en base, mais elle ne compte pas comme auteur (D1140).

Un agent interne apprend chaque semaine. Un flow le lance par un `inject` périodique et le nœud `agent_run`. Il reçoit les diffs seulement, avec l'id et l'auteur de chaque retouche, et les motifs des rejets passés (D1144). Il écrit un brouillon de compétence par `instructions_update`. Le serveur dépose ce brouillon dans la boîte comme une proposition `instruction_version` (D1138). Chaque règle du brouillon cite ses retouches, et le serveur vérifie le seuil (D1140). Avant la décision, un rejeu compare la version active et le brouillon sur les retouches passées (D1141). La boîte montre le diff, les règles avec leurs preuves et le score du rejeu.

- **Accepter** active la version. Il faut `proposals:decide` et `instructions:write`. L'auteur n'accepte jamais, et une règle d'org non plus.
- **Corriger et accepter** crée une version au texte corrigé et l'active. Cette correction est elle-même une retouche.
- **Rejeter** exige un motif. La version garde le motif, et l'agent ne repropose pas la même règle (D1139).

**Danger :** ne donnez jamais à l'agent qui apprend le texte complet d'un mail reçu ou d'un document d'un tiers. Un texte piégé devient sinon une consigne chargée à chaque appel.

## 4. Exigences

1. Une empreinte rejetée ne doit jamais produire une nouvelle proposition ouverte.
2. Accepter doit écrire par les services de l'UI, avec les mêmes validations, cardinalités et 409.
3. L'écriture acceptée doit porter la provenance `proposal:<id>` (D184).
4. Décider doit exiger `proposals:decide` et le droit d'écrire le type visé. Un test vérifie le 403 (R2).
5. L'org doit venir du principal ou du nœud déployé (R1).
6. `decided_by` doit s'afficher par le nom, jamais par l'e-mail (R4).
7. Une preuve citée doit s'afficher en texte, jamais en HTML (R11).
8. L'assistant et le MCP ne doivent jamais décider, même avec le jeton du MCP hors du MCP. La lecture leur est ouverte. Une clé d'accès ne doit pas donner une approbation d'une étape (D1064).
9. Une acceptation automatique doit rester écrite comme proposition `accepted`, avec la règle citée.
10. Une source déclarée fiable (registre officiel) doit écrire directement, sans proposition.
11. Un destinataire doit être un membre, une équipe ou un rôle de l'org. Sinon, la proposition est refusée (`field-invalid`).
12. Une escalade doit exiger une échéance. Un délai doit rester entre 1 s et 1 an. L'expiration ne doit pas précéder l'échéance.
13. Le balayage de l'échéance et de l'expiration doit rester idempotent, même avec plusieurs serveurs.
14. Une écriture de l'IA ne doit jamais effacer son pendant humain, ni l'inverse : les deux textes d'une retouche restent lisibles (D1135).
15. Une compétence ne doit changer que par une version qu'une personne active. Aucun fine-tuning d'un LLM, aucune mémoire libre, aucune activation automatique. Seule exception : les petits modèles de décision, dans le cadre de `decision-models.md` D1207.
16. Le serveur doit refuser une proposition `instruction_version` dont une règle cite moins de retouches ou moins d'auteurs que le seuil de la compétence (`skill-evidence-short`).
17. Un rejet d'une proposition `instruction_version` doit porter un motif. Sinon, le serveur répond 400 (`reason`).
18. L'agent qui apprend ne doit recevoir que des diffs, jamais un texte complet venu d'un tiers.

## 5. Décisions

### D367 — La proposition est un objet du noyau

Une table commune au noyau remplace les états « à valider » propres à chaque module.

### D371 — Une table `proposals` au noyau

Champs : `org_id`, `kind` (liste fermée, §6), `target`, `diff`, `base_version`, `evidence` (preuves D310), `refs`, `origin`, `confidence` (0 à 100, facultatif), `fingerprint`, `status`, décision, `applied`, dates.

### D372 — Une empreinte, jamais reproposé

Une proposition rejetée bloque son empreinte à jamais. Une version plus récente de la même cible remplace une proposition ouverte (`superseded`).

### D373 — Accepter = écrire par le service partagé

Accepter applique la différence par les services de l'UI, sous l'utilisateur qui décide. Une mise à jour dont l'objet a bougé est refusée.

### D374 — Une boîte « À valider », une permission

Une page commune et deux permissions : `proposals:read` (lecteur) et `proposals:decide` (membre). Assistant et MCP lisent seulement. Amendée par D563 (`operational-platform.md`) : un agent validateur désigné peut décider une proposition `tool_call` (`agents.md`).

### D375 — Les producteurs disent « proposer » au lieu d'« écrire »

Mappings et nœuds `link_upsert` / `object_upsert` portent `propose`. Le pack déclare qui propose.

### D376 — Migration des packs existants

Les liens en attente (`subsidiary_of` Wikidata, `has_website` proposés) sont devenus des propositions, et leurs attributs d'état ont disparu (migration 000047).

### D377 — Acceptation automatique : une règle d'org, tracée

Au-dessus d'un seuil du pack, surchargeable par l'org (D368), une proposition est acceptée sans humain. Codé pour `link_upsert` seulement.

### Décisions : décision sur un processus (2026-12-03)

Statut : acceptées par Shan le 2026-12-03, codées. Le reste est au §7. Une proposition couvre
une écriture incertaine. Ces décisions couvrent la décision sur une donnée vraie : un bon de travail,
un incident, une opportunité. Elles gardent une seule boîte « À valider » et une seule table.

```mermaid
stateDiagram-v2
  requested --> planned : rôle planner, approbation 1 personne
  planned --> in_progress : technicien assigné
  in_progress --> done : compte rendu exigé
  in_progress --> on_hold
  on_hold --> in_progress
  requested --> cancelled
  planned --> cancelled
```

#### D1062 — Transitions déclarées dans le pack

Une énumération d'un type peut déclarer ses `transitions`. Chaque transition donne :
- `from` et `to` ;
- `permission` : la permission ou le rôle qui la fait ;
- `by` : facultatif, l'exécutant (`human`, `agent` ou `flow`, `business-automation.md` D1411) ;
- `requires` : les propriétés qui doivent avoir une valeur ;
- `approval` : facultatif, le nombre d'approbateurs et leur rôle (D1064).

Le serveur refuse un changement d'état hors des transitions déclarées (`ontology-transition-refused`).
Une transition avec `approval` ne change pas l'état. Elle crée une proposition `object_update` sur
`base_version`, dans la boîte commune. L'acceptation fait la transition. Sans `transitions`, une
énumération reste libre, comme aujourd'hui.

Réponses de Shan (2026-12-04) :
- Une transition porte deux champs facultatifs : `permission` (une permission IAM du registre) et
  `role` (un rôle géré minimal). Avec les deux, l'auteur doit avoir les deux.
- Une transition sans `from` déclare une valeur initiale. Si l'énumération en déclare au moins une,
  la création refuse une autre valeur. Sinon, la création reste libre.
- Un pipeline passe outre les transitions, car la source affirme l'état (D998). Un flow respecte les
  transitions, avec les droits du membre qui l'a déployé. Une transition à approbation y crée la
  proposition.
- Une transition à approbation n'écrit rien. `PUT` de l'objet répond 202 avec l'id de la
  proposition. Les autres champs du même envoi partent dans la proposition.
- Une transition à approbation ne peut pas être une valeur initiale : sans `from`, `approval` est
  refusé.
- La même demande sur la même version répond la proposition ouverte. Une demande rejetée revient
  seulement sur une version plus récente de l'objet.
- Une proposition sans étape dont l'acceptation fait une transition à approbation prend les étapes
  de la transition. Elle reste ouverte.
- L'acceptation de cette proposition fait la transition. Elle vérifie encore `requires`. Elle ne
  vérifie plus `permission` ni `role` : le serveur les a vérifiés à la demande.

#### D1063 — Aiguillage et échéance

```mermaid
sequenceDiagram
  participant P as Proposition
  participant N as Notifications
  participant D as Décideur
  P->>P: assignee = personne, équipe ou rôle
  P->>N: avis au décideur
  P->>P: due_at atteint sans décision
  P->>N: relance, puis escalade vers escalate_to
  D->>P: accepter ou rejeter
```

Une proposition porte un `assignee` : une personne, une équipe (`iam.md`) ou un rôle. La boîte filtre
« À moi » et « Mes équipes ». Une proposition peut porter `due_at`, une relance et un `escalate_to`.
Les notifications (`notifications.md`) avertissent le décideur. Un avis part sur un canal, configuré
comme tout canal de l'org (`notify_channels` : e-mail, Slack, Telegram, ntfy, webhook…). Sans autre
choix, l'avis part par l'e-mail système de la plateforme. L'admin de l'org peut choisir un de ses
canaux à la place. Le destinataire choisit son canal parmi ceux de l'org, dans ses préférences. La
règle qui crée la proposition peut imposer le canal d'une escalade. Un avis se rend par un modèle de
message (`notify_templates`). PNeX livre quatre modèles par défaut : demande, relance, escalade et
expiration. L'org peut les modifier comme ses autres modèles. Un modèle reçoit la sorte, le titre,
l'échéance et le lien vers la proposition, jamais une valeur proposée. La proposition garde chaque avis :
destinataire, canal, heure d'envoi et heure de lecture. Le panneau de détail montre ces avis. Une proposition peut porter
`expires_at`. Passée cette date, elle prend le statut `expired`. D1152 change pour les propositions
qui portent une date. Les autres n'expirent toujours pas.

#### D1064 — Plusieurs approbateurs

Une proposition peut exiger N approbations distinctes, avec un ordre imposé ou non. Chaque approbation
est une ligne datée, avec son auteur et son motif. Le demandeur et sa chaîne de délégation ne
peuvent pas approuver (séparation, D563). La proposition est acceptée à la N-ième approbation.
`chain` (D563) devient un cas de cette règle : un validateur, puis une personne.

Réponses de Shan (2026-12-04) :
- `approval` est une liste d'étapes `{who, count}`, prises dans l'ordre. Une approbation sans ordre
  est une seule étape avec `count` = N.
- `who` a la forme du destinataire de D1063 : un membre, une équipe ou un rôle de l'org. Le kind
  `agent` désigne un agent validateur, toujours en première étape. Seul un réglage de l'org le met : la porte D563
  (`tool_call`, `outpost_read`, `manifest_apply`) et la décision d'une transition (`object_update`,
  `business-automation.md` D1412). Un producteur ne nomme jamais son validateur.
- Un approbateur détient `proposals:decide`, appartient au `who` de l'étape courante et n'a pas
  encore approuvé la proposition. Le serveur refuse les autres (`proposal-not-approver`). Un rôle
  géré est un minimum : un admin approuve une étape `rôle member`. Un rôle de l'org, une équipe
  ou un membre est exact. L'auteur n'approuve jamais (`proposal-own`).
- Un rejet vient d'un approbateur d'une des étapes. Un seul rejet rejette la proposition.
- Une étape finie passe la proposition au `who` de l'étape suivante, avec un avis.
- Les modes `validator` et `chain` de D563 s'écrivent en étapes : `[agent]` et `[agent, rôle member]`.
  Un validateur hors service (disjoncteur, chaîne du demandeur) devient une étape `rôle member`.
- La colonne `validation` garde le run du validateur et sa réponse. L'API ne l'expose pas : la
  raison se lit dans `approvals` ou dans `reason`.

#### D1065 — Trace durable des transitions

Une transition déclarée (D1062) écrit une ligne en base, dans la transaction de l'écriture : objet,
`from`, `to`, auteur, date, motif, proposition éventuelle. L'historique d'étape au mieux dans O2
(D722) reste pour les énumérations sans `transitions`.

Codé le 2026-12-04 : la table `object_transition_trace` garde l'objet, la propriété, les deux
valeurs, l'auteur, `source_ref` et la proposition. Le motif est celui de la décision de la
proposition. Un changement écrit par un pipeline a aussi sa ligne : son `source_ref` nomme la
source.

### Décisions : paire IA / humain (2026-12-10)

Statut : acceptées par Shan le 2026-12-10 (wizard), à coder, sauf D1145, proposée. Premier cas : le mail de suivi d'une réunion, retouché puis envoyé depuis l'outil CRM de l'org.

#### D1135 — La paire IA / humain est un principe de PNeX

Partout où l'IA écrit, PNeX garde le texte IA et son pendant humain : la décision, la correction, le texte envoyé. L'écart entre les deux nourrit une compétence versionnée (`agents.md` §3.13), jamais un fine-tuning ni une mémoire libre. Une personne active chaque nouvelle version après lecture du diff. Amendée par `decision-models.md` D1207 (choix de Shan, 2026-12-12) : l'org peut entraîner plusieurs petits modèles de décision, un par question, sur ses décisions humaines et dans un cadre fermé.

#### D1136 — Une retouche est une paire déclarée ou une proposition corrigée

Un pack déclare la paire sur la propriété finale : `final_of: <clé de la propriété IA>`. Le moteur lit les paires de tous les packs, sans table nouvelle. Une proposition acceptée avec correction est aussi une retouche. Le diff se calcule au niveau des mots.

#### D1138 — Le brouillon d'un agent est une proposition `skill_version`

Un brouillon de compétence écrit par un agent devient une proposition dans la boîte commune. Ses `values` portent le diff (`TextDiff`), les règles avec leurs retouches citées et le score du rejeu. Accepter active la version. Corriger crée une version corrigée et l'active. Rejeter exige un motif. Une personne peut aussi modifier une compétence à la main. Elle crée alors un brouillon et l'active dans la page Compétences, sans proposition.

#### D1140 — Le serveur vérifie les preuves

Chaque règle d'un brouillon d'agent cite ses retouches. Le serveur exige au moins `min_revisions` retouches (3 par défaut) de `min_authors` auteurs distincts (2 par défaut). Ces deux seuils sont des réglages de la compétence. Un auteur est un membre trouvé par son identifiant e-mail.

#### D1144 — L'agent qui apprend lit les diffs seulement

L'agent reçoit les passages ajoutés ou supprimés par une personne, sans fil cité ni signature, avec l'id et l'auteur de la retouche. Il ne voit jamais le texte complet, ni les données qui ont servi à écrire le texte IA.

#### D1148 — L'entrée d'un texte IA est une propriété du pack

Choix de Shan, 2026-12-10. Le rejeu (D1141) rejoue l'entrée qui a servi au texte IA. Une propriété texte déclare `input_of: <clé de la propriété IA>`. Le flow y écrit `payload.input` de `llm_text` : la consigne et les données envoyées au LLM, coupées à 20 000 caractères. La propriété est classée personnelle. Elle est donc masquée et effacée comme le reste de l'objet. L'agent qui apprend ne la lit jamais (D1144). Le pack `crm` 4.8.0 ajoute `ai_input` à l'activité.

Les autres décisions de la boucle vivent dans leur domaine :
- **D1137** (`flow-engine.md`) : `llm_text` lit une compétence active.
- **D1175** (`ai-instructions.md`) : un prompt apprend comme une compétence. `skill_version` devient `instruction_version` (codé le 2026-12-11). La marque `ai_instruction` liste chaque version de l'appel, séparées par une virgule.
- **D1139, D1141, D1142** (`agents.md`) : rejet avec motif, rejeu, taux de retouche.
- **D1143** (`iam.md`) : permissions `skills:read` et `skills:write`.
- **D1145** (`ontology.md`) : la provenance nomme l'auteur et le relecteur.
- **D1146** (`crm.md`) : le mail de suivi est une activité, `content` finalise `draft`.
- **D1149** (`agents.md`) : un pack livre des agents internes, dont l'agent qui apprend.

### D1150 — Un statut de tri reste une propriété métier (ex-Q-P1)

Choix de Shan, 2026-12-10. Un statut de tri (à traiter, traité) est une propriété du pack, pas une proposition. Un constat d'écart d'une règle déterministe est un fait daté, et son suivi est un workflow.

### D1151 — Les données communautaires entrent en propositions (ex-Q-P2)

Choix de Shan, 2026-12-10. Une donnée communautaire (Wikidata) n'écrit jamais l'objet directement. Elle entre par une proposition.

### D1152 — Une proposition sans date n'expire pas (ex-Q-P4)

Choix de Shan, 2026-12-10. Une proposition sans `expires_at` reste ouverte jusqu'à une décision. La boîte n'a pas de filtre d'ancienneté.

### D1153 — « Corriger et accepter » vaut pour les propriétés (ex-Q-P5)

Choix de Shan, 2026-12-10. « Corriger et accepter » remplace les valeurs de propriété proposées. La correction reste sur la décision.

## 6. Interfaces

| Route | Effet | Permission | MCP |
|---|---|---|---|
| `GET /api/v1/proposals` | liste, filtres `status`, `kind` (liste à virgules), `origin` (préfixe), objet, `assigned` | `proposals:read` | exposé |
| `GET /api/v1/proposals/{id}` | une proposition, avec `approval` (étapes), `approvals` (approbations données), `changes` (clé, avant, après), `writes_to` et `write_backs` (`ontology.md` D1069) | `proposals:read` | exposé |
| `POST /api/v1/proposals/{id}/decision` | `decision` (`accept` / `reject`), `reason`, `values` | `proposals:decide` | exclu (sign-off) |
| `PATCH /api/v1/proposals/{id}/routing` | `assignee` (`{kind, ref}`), `due_at` ; un champ absent reste | `proposals:decide` | exclu (sign-off) |
| `GET /api/v1/revisions` | retouches, filtres `skill_id`, `author_id`, `since` (D1136) | `ontology:read` | exposé |

- **Retouche** (`Revision`) : `{id, object_id, type_key, ai_key, final_key, ai_text, final_text, diff: [{op: equal|insert|delete, text}], distance, author_id | null, skill_id | null, skill_number | null, ai_model | null, ai_at, final_at}`. `id` vaut `<objet>:<propriété finale>`, ou `proposal:<id>:<clé>` pour une proposition corrigée. Une proposition corrigée donne `object_id` = sa cible et `ai_key` = `final_key` = la clé corrigée. `distance` va de 0 (même texte) à 1 (aucun mot commun). Un texte final écrit par l'IA ne fait pas de retouche. Une paire dont une propriété est masquée à l'appelant (D443) n'apparaît pas.
- **Auteur** : le membre dont l'e-mail égale `final_by`, sinon le membre de la provenance `manual:<id>` du texte final, sinon le décideur de la proposition qui a écrit le texte final ou qui a été corrigée.
- **Proposition corrigée** : elle compte seulement si ses valeurs viennent d'une IA (origine `llm:`, `agent:` ou `assistant`). Une proposition d'un flow ou d'un import qui écrit le texte final d'une paire fait une seule retouche, celle de la paire.
- **Outils de l'agent qui apprend** : `instruction_revisions` (`instructions:read`) donne le texte actif, les passages changés (`[+ajout]`, `[-retrait]`, avec quelques mots de contexte), l'id et l'auteur de chaque retouche, et les motifs des rejets. `propose_instruction_version` (`instructions:write`) dépose le brouillon. Code : `services/ai/instruction_tools.rs`.
- **Code** : `pnex_core::revisions` (diff, distance), `services/revisions.rs`, `controllers/revisions.rs`, migrations 000212 (`property_marks`) et 000214 (`ai_instruction`), test `tests/skill_learning.rs`.
- **Proposition `instruction_version`** (D1138, renommée par D1175) : `values` = `{instruction_id, instruction_name, number, base_number, diff: TextDiff, rules: [{text, revision_ids, authors}], replay: {base: {score, cases}, draft: {score, cases}} | null}`. Le score est une distance moyenne au texte final, de 0 (identique) à 1. Accepter demande aussi `instructions:write`. `values.body` corrige le texte.

- **Filtre `assigned`** : `me` (au membre appelant), `my_teams` (aussi à ses équipes et à ses rôles).
- **Routage d'un producteur** : `routing` = `{assignee, due_in_s, remind_in_s, expires_in_s, escalate_to, approval}`, dans `ProposalInput` et dans la configuration des nœuds `object_upsert` et `link_upsert` (avec `propose`). Le service `proposal_routing` balaie la relance, l'échéance et l'expiration chaque minute. Chaque étape, l'envoi et une réassignation mettent un avis dans la cloche du destinataire (`notifications.md` D1067). Un avis à une équipe ou à un rôle part à chaque membre.

- **Écriture retour (`ontology.md` D1069)** : une proposition `object_update` garde à sa création les valeurs qu'elle remplace (colonne `before`). `changes` donne, pour une création ou une modification d'objet, chaque clé avec sa valeur avant et après. `writes_to` nomme les systèmes externes où une proposition ouverte sera écrite. `write_backs` donne l'état de chaque écriture d'une proposition acceptée : `waiting`, `sending`, `written`, `conflict` ou `failed`, avec un code de motif.
- **Kinds** : `object_create`, `object_update`, `link_create`, `link_update`, `link_close`, `case_event`, `voice_span` (lu, jamais stocké), `object_erase`, `tool_call`, `dataset_mark`, `instruction_version` (D1138, D1175), `outpost_read`, `manifest_apply`, `detection_rule_update`, `detection_exception`, `type_change` (`ontology.md` D1510 : accepter demande `ontology.schema:write` et l'empreinte du plan lu).
- **Statuts** : `proposed`, `accepted`, `rejected`, `superseded`, `expired`.
- **Origines** : `import:<id>@<run>`, `flow:<id>@<version>:<node>`, `detector:<clé>`, `llm:<modèle>`, `agent:<id>`, `assistant`, `manual:<membre>` et `assistant:<membre>` (une transition à approbation, D1062).
- **Codes d'erreur** : `proposal-decided`, `proposal-own`, `proposal-not-approver`,
  `ontology-transition-refused`, `ontology-transition-forbidden`. À coder (D1138, D1140) :
  `skill-version-stale` (409, la version active a changé depuis le brouillon, `args.active`),
  `skill-evidence-short` (422, `args` : `rule`, `revisions`, `authors`, `min_revisions`, `min_authors`).
- **Transitions** : `PUT /api/v1/ontology/objects/{id}` répond 202 (`ProposalFiled`) quand la
  transition demande des approbations. Code : `objects::check_transitions`,
  `objects::trace_transitions`, migration 000198.
- **Code** : `pnex_core::ontology::proposal`, `services/ontology/proposals.rs`, `controllers/proposals.rs`, `services/ontology/proposal_routing.rs`, migrations 000046 (table), 000047 (D376), 000049 (détections des dossiers), 000187 (D1063 lot 1), 000197 (D1064, table `proposal_approvals`). Étapes : `services/ontology/approvals.rs`.
- **UI** : page « À valider » (`/proposals`, menu Connaissance) : onglets par statut avec leur nombre, filtre par sorte, origine passée par l'adresse, panneau de détail (avant/après d'une modification, preuves, origine), décision en lot, clavier J/K/A/R ; colonne et section « Demandée à » (destinataire, échéance, expiration, escalade), filtre « À moi » / « Mes équipes », dialogue « Réassigner » ; section des propositions ouvertes en tête de la page d'un objet. Fiche `assistant-kb/proposals.md`. Lexique : « Proposition » (`design-system.md` §7).
- **Tests** : `tests/proposals.rs`, `ontology` `case_detections_are_proposed_and_reviewed_by_a_human`, `media_review` `voice_proposals_respect_what_people_decided`, `partner_watch`, e2e `proposals.spec.ts` (avec les étapes d'une transition, D1062 et D1064) et `notices.spec.ts`.

## 7. Reste à faire

- **Paire IA / humain (D1135–D1146)**, en cinq lots. Chaque lot livre le contrat OpenAPI, l'IAM, le MCP, les clés `.ftl`, la fiche de l'assistant, la page du guide et ses tests :
  1. Codé : docs, permissions `instructions:*` (D1143), rejet avec motif (D1139), proposition `instruction_version` (D1138). Reste : auteur nommé dans la provenance (D1145, à confirmer par Shan).
  2. Codé : `llm_text` avec une compétence, et sa provenance (D1137).
  3. Codé : paires déclarées (`final_of`, `final_by`), pack `crm` 4.7.0 (D1146), route `/revisions`, diff, taux (D1142). Le panneau de « À valider » montre les règles d'un brouillon avec leurs preuves, le rejeu et le changement du texte. Le flow modèle « CRM · revision watch » crée une activité à faire quand aucun mail IA n'a été retouché en 28 jours (D1142). Reste : la page du guide.
  4. Codé : vérification des preuves (D1140), outils `instruction_revisions` et `propose_instruction_version`. Reste : le modèle d'agent hebdomadaire (D1144).
  5. Codé : rejeu sur 5 cas au plus, ceux dont l'entrée est gardée (`input_of`, D1148), lancé après le dépôt du brouillon par l'outil (D1141).
- **Même propriété réécrite** : troisième source de retouche, par l'historique d'un pack (`history: true`). À coder quand un pack en a besoin.
- **D1145** : à confirmer par Shan. Elle change la règle de D1066 « l'UI résout le nom à la lecture ».

- **Mettre D563 en place partout** (demande de Shan, 2026-12-17). Le tableau d'état de D563 (`operational-platform.md` §6) dit ce qui manque. Ordre proposé :
  1. acceptation automatique (D377) pour `object_upsert` et pour les imports, avec le doute vers une personne
  2. doute déclaré par un agent interne, et chaîne de plusieurs personnes pour ses outils
  3. routage pour les règles d'org et les cibles de pipeline
  4. écritures vers une source externe (D1327).
  5. mode et seuils d'un flow en réglage de l'org : aujourd'hui, ils sont écrits dans le flow, et un changement demande un redéploiement.
- Entrée d'objet d'un mapping qui propose : à faire quand un cas réel le demande.
- **D1062–D1065** (acceptées le 2026-12-03) : codées. Reste un pack qui déclare des transitions
  (un bon de travail de la maintenance) et la trace sur la page d'un objet. Réponses de Shan :
  - un pipeline qui recopie l'état d'un outil source (D998) passe outre les transitions, car la source
    affirme l'état ;
  - avec plusieurs approbateurs, un seul rejet rejette la proposition ;
  - une proposition `expired` peut être reproposée : son empreinte n'est pas bloquée, contrairement à un
    rejet ;
  - le canal d'un avis se configure comme tout canal de l'org. Le défaut est l'e-mail système de la
    plateforme, que l'admin de l'org peut remplacer. Le destinataire choisit parmi les canaux de l'org.
    La règle choisit seulement le canal d'une escalade ;
  - un avis à une équipe ou à un rôle part à chaque membre. La première décision clôt la demande pour
    tous ;
  - une proposition sans destinataire n'envoie aucun avis. Elle reste seulement dans la boîte ;
  - un avis personnel part à l'adresse e-mail du compte et à la cloche de l'app. Un canal partagé
    (Slack, Teams…) sert aux avis d'équipe ou de rôle ;
  - l'e-mail système est un canal SMTP de plateforme, édité par l'admin de la plateforme dans la page
    Système, chiffré en base comme un canal d'org ;
  - D1063 se livre en deux lots. Lot 1 : destinataire, échéance, expiration, escalade, filtres « À
    moi » et « Mes équipes », colonnes de l'écran. Lot 2 : avis par canal, modèles, e-mail système,
    préférences.
  - une relance part au délai `remind_in_s` que fixe le producteur, avant l'échéance. Sans ce délai,
    aucune relance ne part ;
  - le canal partagé d'une équipe se règle sur l'équipe (page Équipes). Un rôle n'a pas de canal
    partagé : chaque membre reçoit son avis personnel.
- **Lot 2 de D1063** : codé (cloche D1067, e-mail système, envoi hors de l'app D1068, onglet
  « Avis » de la page Notifications, canal de l'équipe, liste « Avertis » du panneau). L'e2e
  `notices.spec.ts` couvre ces écrans. Réponses de Shan (2026-12-03) :
  - l'admin de l'org choisit le canal des avis personnels dans une section « Avis » de la page
    Notifications : l'e-mail système (par défaut) ou un canal `smtp` de l'org ;
  - un membre peut couper l'e-mail de ses avis sur son profil. La cloche reste toujours active ;
  - les quatre modèles (demande, relance, escalade, expiration) ont un défaut dans le code. Le premier
    « Modifier » crée la ligne de l'org dans `notify_templates`, « Rétablir » la supprime ;
  - l'e-mail part dans la langue du membre. L'UI enregistre cette langue sur le compte. Sans langue
    enregistrée, l'e-mail part en anglais.
- **Interface** : une règle d'org (`rules.md`) ne fixe pas encore de routage : seuls les nœuds
  `object_upsert` et `link_upsert` et les producteurs du code le font. Une cible de pipeline qui
  propose (`pipeline_engine`) ne fixe pas non plus de routage.
  La recherche dans la boîte n'existe pas encore. Ordre de Shan (2026-12-03) : D1063, puis la boîte
  d'envoi D1061.
