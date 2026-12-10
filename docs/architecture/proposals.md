# Propositions et décisions (D367, D371–D377)

| | |
|---|---|
| **Statut** | Codé : lots P0 à P4. Reste : acceptation automatique pour `object_upsert` et les imports, proposition d'objet dans un mapping. |
| **Décision mère** | D367 (`ontology.md` §11) : la proposition est un objet du noyau. |
| **Renvois** | `ontology.md` (D176–D191, provenance D184, packs D190, réglages D368), `cases.md` (détections), `media.md` (D275 voix), `operational-platform.md` (D563, D998), `agents.md` (porte de validation), `crm.md` (D445), `governance.md` (D804) |

## 1. Résumé

Une proposition est une écriture que la plateforme ne fait pas seule, parce qu'elle n'est pas sûre que la donnée soit vraie. Une machine la produit : import, flow, détecteur, modèle, agent. Un humain l'accepte ou la rejette depuis une seule boîte, « À valider ». Accepter écrit par les mêmes services que l'UI. Chaque décision reste dans un journal complet, et une valeur rejetée ne revient jamais.

Un lien déduit passe par une proposition, posée par un flow ou un humain. Un pipeline de collecte ne fige jamais un lien déduit (D998).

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

Exemples de propositions : un lien de groupe tiré de Wikidata, le site web d'une organisation, une société retrouvée par son nom, la voix d'une personne, un événement détecté, une extraction par LLM. Un constat d'écart d'une règle déterministe est un fait daté, et son suivi est un workflow (Q-P1).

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

L'écriture se fait sous l'utilisateur qui décide. L'origine machine reste lisible sur la proposition. « Corriger et accepter » remplace les valeurs proposées, et la correction reste sur la décision (Q-P5). Un rejet peut porter un motif de 500 caractères au plus.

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
  voix[speech_attributions origine voice] -.lecture.-> boite[Boîte « À valider »]
  T --> boite
```

Le pack ne déclare plus d'état `to_validate`. Il déclare qui propose.

- **Import** : une entrée de lien d'un mapping peut porter `propose: true`. Le diff l'indique. L'écriture crée la proposition dans la même transaction. Premier cas : les liens Wikidata de `companies_fr`.
- **`link_upsert`** : l'option `propose` garde `msg.payload.confidence` et `evidence`. La réponse est `{proposed, proposal_id}`. Premier cas : le flow de présence web écrit à partir de 80 et propose de 40 à 79.
- **`object_upsert`** : l'option `propose` crée `object_create` pour un objet absent. Pour un objet présent, elle crée `object_update` avec les seules propriétés et le titre qui diffèrent, sur `base_version`. Si rien ne diffère, rien n'est proposé. La réponse est l'objet tel qu'il est (`null` s'il n'existe pas) et `msg.proposed = true`. Un objet absent peut porter `msg.links` (`[{link_type, target_id}]`, 10 au plus) : ces liens partent de lui et se créent à l'acceptation (D1147). Le nœud vérifie tout de suite le type de lien et la cible vivante de l'org.
- **Dossiers** : une détection est une proposition `case_event`. `target_id` est le dossier. L'empreinte est `case_event|<dossier>|<key>`, donc un recalcul ne repropose rien. Accepter crée l'événement. Les routes du dossier passent par la décision commune.
- **Voix** : la boîte lit `speech_attributions` d'origine `voice` (`kind = voice_span`) en lecture seule. La décision reste dans la relecture du média, et la décision commune répond 404. La voix est lue sur place, elle n'est pas copiée dans la table des propositions.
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

## 4. Exigences

1. Une empreinte rejetée ne doit jamais produire une nouvelle proposition ouverte.
2. Accepter doit écrire par les services de l'UI, avec les mêmes validations, cardinalités et 409.
3. L'écriture acceptée doit porter la provenance `proposal:<id>` (D184).
4. Décider doit exiger `proposals:decide` et le droit d'écrire le type visé. Un test vérifie le 403 (R2).
5. L'org doit venir du principal ou du nœud déployé (R1).
6. `decided_by` doit s'afficher par le nom, jamais par l'e-mail (R4).
7. Une preuve citée doit s'afficher en texte, jamais en HTML (R11).
8. L'assistant et le MCP ne doivent jamais décider. La lecture leur est ouverte.
9. Une acceptation automatique doit rester écrite comme proposition `accepted`, avec la règle citée.
10. Une source déclarée fiable (registre officiel) doit écrire directement, sans proposition.
11. Un destinataire doit être un membre, une équipe ou un rôle de l'org. Sinon, la proposition est refusée (`field-invalid`).
12. Une escalade doit exiger une échéance. Un délai doit rester entre 1 s et 1 an. L'expiration ne doit pas précéder l'échéance.
13. Le balayage de l'échéance et de l'expiration doit rester idempotent, même avec plusieurs serveurs.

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
message (`notify_templates`). PneX livre quatre modèles par défaut : demande, relance, escalade et
expiration. L'org peut les modifier comme ses autres modèles. Un modèle reçoit la sorte, le titre,
l'échéance et le lien vers la proposition, jamais une valeur proposée. La proposition garde chaque avis :
destinataire, canal, heure d'envoi et heure de lecture. Le panneau de détail montre ces avis. Une proposition peut porter
`expires_at`. Passée cette date, elle prend le statut `expired`. Q-P4 change pour les propositions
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
  `agent` désigne un agent validateur. Seule la porte D563 le met, sur une proposition `tool_call`.
- Un approbateur détient `proposals:decide`, appartient au `who` de l'étape courante et n'a pas
  encore approuvé la proposition. Le serveur refuse les autres (`proposal-not-approver`). Un rôle
  géré est un minimum : un admin approuve une étape `rôle member`. Un rôle de l'org, une équipe
  ou un membre est exact. L'auteur n'approuve jamais (`proposal-own`).
- Un rejet vient d'un approbateur d'une des étapes. Un seul rejet rejette la proposition.
- Une étape finie passe la proposition au `who` de l'étape suivante, avec un avis.
- Les modes `validator` et `chain` de D563 s'écrivent en étapes : `[agent]` et `[agent, rôle member]`.
  Un validateur hors service (disjoncteur, chaîne du demandeur) devient une étape `rôle member`.

#### D1065 — Trace durable des transitions

Une transition déclarée (D1062) écrit une ligne en base, dans la transaction de l'écriture : objet,
`from`, `to`, auteur, date, motif, proposition éventuelle. L'historique d'étape au mieux dans O2
(D722) reste pour les énumérations sans `transitions`.

Codé le 2026-12-04 : la table `object_transition_trace` garde l'objet, la propriété, les deux
valeurs, l'auteur, `source_ref` et la proposition. Le motif est celui de la décision de la
proposition. Un changement écrit par un pipeline a aussi sa ligne : son `source_ref` nomme la
source.

## 6. Interfaces

| Route | Effet | Permission | MCP |
|---|---|---|---|
| `GET /api/v1/proposals` | liste, filtres `status`, `kind` (liste à virgules), `origin` (préfixe), objet, `assigned` | `proposals:read` | exposé |
| `GET /api/v1/proposals/{id}` | une proposition, avec `approval` (étapes), `approvals` (approbations données), `changes` (clé, avant, après), `writes_to` et `write_backs` (`ontology.md` D1069) | `proposals:read` | exposé |
| `POST /api/v1/proposals/{id}/decision` | `decision` (`accept` / `reject`), `reason`, `values` | `proposals:decide` | exclu (sign-off) |
| `PATCH /api/v1/proposals/{id}/routing` | `assignee` (`{kind, ref}`), `due_at` ; un champ absent reste | `proposals:decide` | exclu (sign-off) |

- **Filtre `assigned`** : `me` (au membre appelant), `my_teams` (aussi à ses équipes et à ses rôles).
- **Routage d'un producteur** : `routing` = `{assignee, due_in_s, remind_in_s, expires_in_s, escalate_to, approval}`, dans `ProposalInput` et dans la configuration des nœuds `object_upsert` et `link_upsert` (avec `propose`). Le service `proposal_routing` balaie la relance, l'échéance et l'expiration chaque minute. Chaque étape, l'envoi et une réassignation mettent un avis dans la cloche du destinataire (`notifications.md` D1067). Un avis à une équipe ou à un rôle part à chaque membre.

- **Écriture retour (`ontology.md` D1069)** : une proposition `object_update` garde à sa création les valeurs qu'elle remplace (colonne `before`). `changes` donne, pour une création ou une modification d'objet, chaque clé avec sa valeur avant et après. `writes_to` nomme les systèmes externes où une proposition ouverte sera écrite. `write_backs` donne l'état de chaque écriture d'une proposition acceptée : `waiting`, `sending`, `written`, `conflict` ou `failed`, avec un code de motif.
- **Kinds** : `object_create`, `object_update`, `link_create`, `link_update`, `link_close`, `case_event`, `voice_span` (lu, jamais stocké), `object_erase`, `tool_call`, `dataset_mark`.
- **Statuts** : `proposed`, `accepted`, `rejected`, `superseded`, `expired`.
- **Origines** : `import:<id>@<run>`, `flow:<id>@<version>:<node>`, `detector:<clé>`, `llm:<modèle>`, `agent:<id>`, `assistant`, `manual:<membre>` et `assistant:<membre>` (une transition à approbation, D1062).
- **Codes d'erreur** : `proposal-decided`, `proposal-own`, `proposal-not-approver`,
  `ontology-transition-refused`, `ontology-transition-forbidden`.
- **Transitions** : `PUT /api/v1/ontology/objects/{id}` répond 202 (`ProposalFiled`) quand la
  transition demande des approbations. Code : `objects::check_transitions`,
  `objects::trace_transitions`, migration 000198.
- **Code** : `pnex_core::ontology::proposal`, `services/ontology/proposals.rs`, `controllers/proposals.rs`, `services/ontology/proposal_routing.rs`, migrations 000046 (table), 000047 (D376), 000049 (détections des dossiers), 000187 (D1063 lot 1), 000197 (D1064, table `proposal_approvals`). Étapes : `services/ontology/approvals.rs`.
- **UI** : page « À valider » (`/proposals`, menu Connaissance) : onglets par statut avec leur nombre, filtre par sorte, origine passée par l'adresse, panneau de détail (avant/après d'une modification, preuves, origine), décision en lot, clavier J/K/A/R ; colonne et section « Demandée à » (destinataire, échéance, expiration, escalade), filtre « À moi » / « Mes équipes », dialogue « Réassigner » ; section des propositions ouvertes en tête de la page d'un objet. Fiche `assistant-kb/proposals.md`. Lexique : « Proposition » (`design-system.md` §7).
- **Tests** : `tests/proposals.rs`, `ontology` `case_detections_are_proposed_and_reviewed_by_a_human`, `media_review` `voice_proposals_respect_what_people_decided`, `partner_watch`, e2e `proposals.spec.ts` (avec les étapes d'une transition, D1062 et D1064) et `notices.spec.ts`.

## 7. Reste à faire

- Acceptation automatique (D377) pour `object_upsert` et pour les imports.
- Entrée d'objet d'un mapping qui propose : à faire quand un cas réel le demande.
- Choix de Shan : les défauts appliqués restent à confirmer.
  - **Q-P1** : un statut de tri reste une propriété métier, pas une proposition. Défaut appliqué.
  - **Q-P2** : les données communautaires (Wikidata) entrent en propositions. Défaut appliqué.
  - **Q-P4** : une proposition sans réponse n'expire pas. Défaut appliqué, sans filtre d'ancienneté dans la boîte.
  - **Q-P5** : « Corriger et accepter » vaut pour les propriétés. Défaut appliqué.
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
