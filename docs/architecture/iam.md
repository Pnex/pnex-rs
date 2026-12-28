# Gestion des accès (IAM) : moteur, rôles, comptes de service (D285–D299)

| | |
|---|---|
| Statut | Lots I0–I3 livrés. I6 livré en lecture seule, I7 livré sans simulateur ni « Gérer l'accès ». I5 en partie (droits par ligne D1442 et « Voir comme »). I4 à faire (§16) |
| Numérotation | **D285…D299**. Rouvre D188 (`ontology.md`) |
| Repose sur | D117 (rôles d'org), D72 (admin plateforme), `security.md` (R1–R23), `api.md` (D238–D245), `ontology.md` (D183, D185, D187, D190), `design-system.md` §7 (lexique) |
| Sécurité | Chaque changement passe `security.md` §6 |

## Résumé

L'IAM de PNEX décide qui peut faire quoi sur quelle ressource, dans une org. Un moteur unique refuse
par défaut. Il couvre l'UI, le SDK, la CLI `pnex`, le serveur MCP, l'assistant et les applications
externes. Les rôles, les équipes et les attributions donnent les droits. Les comptes de service
donnent une identité aux applications externes, avec une clé d'accès côté serveur.

## 1. Périmètre

Dans le périmètre :
- le moteur d'autorisation, le registre des actions, les rôles gérés et personnalisés, les équipes,
  les attributions à portée.
- l'application de la décision à l'API HTTP, à l'assistant, aux WebSockets, à la recherche, aux
  notifications temps réel.
- les accès fins sur l'ontologie : type, objet, propriété, lien, action.
- les comptes de service et les clés d'accès (usage serveur).
- la page Accès et l'audit.

Hors périmètre :
- les principaux machine : device, agent edge, extension navigateur, runtime de flows (§5.4).
- une clé utilisable depuis un navigateur (pas de CORS).
- une autorisation venue de Rauthy : Rauthy authentifie, PNEX autorise (§14).
- un partage hors org : l'org reste la frontière (R1).

## 2. Principes

- Le moteur refuse tout ce qu'aucun énoncé n'autorise.
- La frontière plateforme, puis la frontière org, passent avant le moteur. L'org vient toujours du
  principal (R1). Le moteur restreint seulement à l'intérieur de l'org.
- Le serveur décide. Le front masque ce qu'un droit ne permet pas, mais il ne décide jamais (R2).
- Un changement de droit s'applique à l'appel suivant, sur tous les pods.

## 3. Concepts

Le lexique (`design-system.md` §7) et la garde `lexicon_guard.rs` portent ces termes.

| Notion | FR | EN | N'est pas |
|---|---|---|---|
| Ensemble nommé de permissions, attribuable | Rôle | Role | le rôle d'un acteur dans un dossier (`case-role`) |
| Liaison principal × rôle × portée | Attribution | Assignment | un partage public, une « affectation » |
| Ce que couvre une attribution (org, type, objets, étiquettes) | Portée | Scope | — |
| Regroupement de membres de l'org | Équipe | Team | un « groupe » (groupe froid, groupe de sociétés, groupe de nœuds) |
| Identité non humaine d'une org | Compte de service | Service account | un device, un agent |
| Secret d'authentification d'un compte de service | Clé d'accès | Access key | une « clé d'API » (fournisseur tiers), un « jeton » (device) |
| Unité d'autorisation (`service:verbe`) | Permission | Permission | une permission du navigateur ou du device |
| Écran « qui peut faire quoi » | Accès | Access | « Partager » (lien public d'un tour) |
| Vérification d'un accès hypothétique | Simulateur d'accès | Access checker | — |

Autres termes :
- **Principal** : celui qui appelle. Utilisateur, équipe ou compte de service (D286).
- **Rôle géré** : rôle livré par la plateforme. Propriétaire, Administrateur, Membre, Lecteur (D117).
- **Rôle personnalisé** : rôle qu'une org écrit. C'est une liste d'énoncés (D287).
- **Énoncé** : `{effet, permissions, ressources, conditions}`. L'effet est « autoriser » ou « refuser ».
- **Droits effectifs** (`Grants`) : le rôle d'adhésion, plus les rôles attribués au principal et à
  ses équipes.
- **Registre des actions** : la table `operationId` → permission de `pnex-api-contract/src/iam.rs` (D289).
- **Permission de champ** : permission qu'un handler teste dans une opération (`GATES` du registre).

```mermaid
classDiagram
  direction LR
  Utilisateur "*" --> "*" Equipe : membre de
  Attribution --> Role : donne
  Attribution --> Portee : bornée par
  Attribution --> Utilisateur : à
  Attribution --> Equipe : à
  Attribution --> CompteDeService : à
  CompteDeService "1" --> "0..2" CleAcces : actives
  Role "1" --> "*" Enonce : contient
  Enonce --> Permission : nomme
```

## 4. Fonctionnement : la décision d'accès

### 4.1 Points d'application (D291)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  reg[(Registre des actions)] --> eng{{Moteur}}
  gr[(Attributions, rôles, équipes)] --> eng
  eng --> ext[Extracteur OrgContext]
  eng --> tools[Outils de l'assistant]
  eng --> ws[WebSockets]
  eng --> sql[Prédicat SQL des listes]
  eng --> aud[(O2 iam_decisions)]
```

Le moteur a trois points d'application. L'extracteur `OrgContext` couvre toute l'API HTTP. Le MCP
rejoue les opérations par le routeur avec les identifiants de l'appelant : il hérite de la même
décision. Les outils de l'assistant et les WebSockets appellent le moteur hors HTTP. Le prédicat SQL
des listes est le lot I4 (à faire).

### 4.2 Une requête HTTP

```mermaid
sequenceDiagram
  participant C as Client
  participant X as OrgContext
  participant S as iam::store
  participant M as Moteur
  participant H as Handler
  C->>X: requête + X-Org-Id
  X->>S: adhésion + grants (sans cache)
  X->>M: permission de l'opération
  alt refusé
    M-->>X: Deny
    X-->>C: 403 access-denied + permission
  else autorisé
    X->>H: OrgContext
    H-->>C: réponse
  end
  X--)S: refus journalisé (D294)
```

L'extracteur lit l'adhésion et les droits effectifs en une requête par appel, sans cache. La table
`operation_of(méthode, route)` vient du spec, construite une fois. Le handler peut tester une
permission de champ avec `org.can("service:verb")`. Il ne teste jamais un rôle.

### 4.3 Évaluation

```mermaid
---
config:
  layout: elk
---
flowchart TD
  p[Permission demandée] --> d{Un énoncé refuse ?}
  d -- oui --> no[Refus explicite]
  d -- non --> a{Un énoncé autorise ?}
  a -- oui --> yes[Autorisé]
  a -- non --> imp[Refus implicite]
```

Un motif d'énoncé peut être `svc:verb`, `svc:*` ou `*`. Un rôle personnalisé n'accorde ni ne retire
jamais `iam:*` (D293). Ainsi, aucun rôle personnalisé ne peut verrouiller un propriétaire.

### 4.4 Droits effectifs

```mermaid
---
config:
  layout: elk
---
flowchart LR
  m[Rôle d'adhésion] --> g[Grants]
  d[Attributions directes] --> g
  t[Attributions des équipes] --> g
  g --> eng{{Moteur}}
```

Un membre reçoit son rôle d'adhésion, puis ses attributions directes et celles de ses équipes. Un
compte de service n'a pas de rôle d'adhésion : il reçoit ses attributions seules. Le rôle géré
Propriétaire reste un rôle d'adhésion et n'est jamais attribuable. Quand un membre quitte l'org,
ses attributions directes et ses adhésions d'équipe de l'org partent avec lui.

### 4.5 Observation (lot I1)

`services/iam/observe.rs` compare la décision du moteur à la réponse du handler. Il a servi à
prouver l'équivalence D287 avant la bascule. Il reste disponible :
- `PNEX_IAM_OBSERVE=strict` : une divergence donne un 500 qui la nomme.
- `PNEX_IAM_OBSERVE_LOG=<fichier>` : une ligne par divergence.

## 5. Application par surface

### 5.1 API HTTP

- Chaque opération d'org déclare sa permission au registre. L'extracteur l'applique avant le handler.
- Le spec documente sur chaque 403 d'org la permission exigée (`openapi.rs`).
- Restent dans les handlers : la propriété d'un objet (auteur d'un commentaire), le `write_role` des
  types d'ontologie (`ontology-write-forbidden`) et les règles propriétaire de `orgs/{id}/…`.
- Les routes `orgs/{id}/…` passent par `OrgContext`, sauf `leave` (opération `User`). L'org du
  chemin doit être celle de `X-Org-Id`, sinon 403 `org-path-mismatch` (SEC-75).

### 5.2 Assistant IA

`execute` appelle `tools::authorize_tool` avant chaque outil. L'outil déclare sa permission dans
`TOOLS` du registre. `ToolDeps.grants` porte les droits complets du membre. Les consignes D142–D145
restent : l'assistant n'écrit jamais d'IAM et n'agit jamais physiquement. Il peut expliquer un refus.

### 5.3 Temps réel et caches

```mermaid
sequenceDiagram
  participant B as Navigateur
  participant W as Socket /ws/*
  participant S as iam::store
  B->>W: ouverture + ticket
  W->>S: member_grants(org, user)
  alt permission absente
    W-->>B: fermeture 4006
  else permission présente
    W-->>B: session ouverte
  end
```

Les sockets n'ont pas d'`OrgContext`. Ils lisent les droits avec `iam::store::member_grants` (SEC-74).
`/ws/notify` exige `notify:read`, la caméra `cameras:read`, `/ws/doc` `docs:read`. `/ws/doc` relit
`docs:write` à chaque battement.

Le lot I4 doit fermer deux fuites :
- `notify::publish` diffuse une trame à toutes les sessions de l'org. Chaque session doit filtrer la
  trame par sa ressource.
- Les caches de visualisation (`services/visualization.rs`) ont une clé `org|requête`. Le filtre doit
  s'appliquer à la construction de la requête, jamais après la lecture du cache.

### 5.4 Principaux machine

Ces principaux gardent leur mécanisme. Le registre les marque `Machine`.

| Principal | Mécanisme | Portée |
|---|---|---|
| Device (jeton, X.509) | `device_link`, `device_pki` | son device |
| Agent edge, extension navigateur | enrôlement, ticket Noise | son agent |
| Runtime de flows | jeton de service `/internal/*`, `org_id` du corps | le flow déployé |
| Tour public | jeton du lien, SHA-256 et copie chiffrée en base | le tour (SEC-47) |

## 6. Ontologie : accès fins (lot I5)

État actuel : trois contrôles bornent la lecture d'un objet.

- Une règle « Objets visibles » compare un attribut du membre à une propriété de l'objet (`ontology-evolution.md` D1442, `services/ontology/row_policies.rs`). Les listes, les requêtes, le graphe, la recherche et les comptes l'appliquent.
- Un marquage cache un objet à qui n'a pas l'habilitation (`governance.md` D801).
- Les propriétés `personal` et `sensitive` sont masquées sans `ontology.personal:read` ou `ontology.sensitive:read` (`crm.md` D443).

Sans règle ni marquage, un membre lit tous les objets de l'org. L'écriture teste encore `write_role` sur le rôle d'adhésion (objets, liens, actions, purge, plages).

### 6.1 Où vit le filtre (D295)

Le prédicat de visibilité vit dans `services/ontology/` (`redact.rs`, `row_policies.rs`). Chaque
lecture d'`objects` ou de `resource_edges` doit passer par ces modules. Une garde par grep, sur le modèle d'`i18n_guard`, doit interdire tout autre accès (R21).

### 6.2 Granularités (D296)

| Niveau | Exemple de règle | Application | Fuites à fermer |
|---|---|---|---|
| **Type** | lire `Pompe`, écrire `Intervention` | `type_key IN (…)` dans le prédicat | schéma exporté, contexte de l'assistant, comptes par type |
| **Objet** | par id, par étiquette (`site=lyon`), par propriété indexée | prédicat SQL (jointure `resource_labels`) | totaux de pagination, plafond d'arêtes du graphe, titres dans la recherche |
| **Propriété** | masquer `salaire` ou toute propriété `personal` | masquage dans `objects::view` | filtre ou tri sur propriété masquée (oracle) ; historique, séries, agrégats, exports, gels |
| **Lien** | traverser `possède` mais pas `finance` | prédicat sur `relation` | lien vers un objet invisible : supprimé ou bout caviardé |
| **Action D183** | proposer sans invoquer | `actions::invoke`, `propose_action` | — |

La règle par propriété du niveau **Objet** compare un attribut de la personne à l'objet. `ontology-evolution.md` D1442 donne sa forme. Un propriétaire ou un administrateur pose cet attribut par `PUT /api/v1/iam/members/{user_id}/attributes`, jamais sur lui-même (`iam-own-attributes`).

### 6.3 Graphe (D297)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  a[Objet A] --> b[Objet B visible]
  a --> h[Objet C invisible]
  h --> d[Objet D]
  b --> e[Objet E]
```

Le graphe, l'impact et le plus court chemin se calculent sur le sous-graphe visible. Le prédicat
s'applique dans la CTE récursive, pas après. Dans l'exemple, le chemin A → D n'existe pas pour un
principal qui ne voit pas C.

### 6.4 Cas particuliers

- **Gel de dossier** (`case_snapshots`) : geler, dégeler et ouvrir un gel sont des permissions du
  service `cases`. À l'ouverture, un élément refusé devient « accès non accordé », sans donnée.
  C'est une exception assumée à D297 : l'existence de l'élément est connue, pas son contenu.
- **Dashboard de type** (D187) : la liaison objet → série de device exige aussi la lecture de
  télémétrie du device.
- **Historique** (`object_changes`) : caviardé propriété par propriété.
- **Page générée depuis un objet** : elle garde le texte que son auteur pouvait lire (SEC-53). Le
  masquer pour un lecteur suivant exige la visibilité par objet.

## 7. Comptes de service et clés d'accès

Un compte de service est une ligne `users` marquée `is_service`, liée à une org
(`iam_service_accounts`). Il n'est jamais membre, jamais invité par email, jamais lié à l'IdP. Il a
une identité pour l'historique et l'audit (D299). Seuls Propriétaire et Administrateur le gèrent.

### 7.1 Cycle de vie d'une clé

```mermaid
stateDiagram-v2
  [*] --> Active : créer (secret montré une fois)
  Active --> Active : appel (last_used_at)
  Active --> Expiree : expires_at dépassé
  Active --> Revoquee : révoquer
  Expiree --> [*]
  Revoquee --> [*]
```

- Le secret est `pnex_sk_` + 32 octets aléatoires en hex. La base garde son sha256 et un préfixe
  d'affichage (R15, R16, R23).
- L'expiration est obligatoire, 366 jours au plus.
- Un compte a deux clés actives au plus. Ainsi, la rotation se fait sans coupure.
- Chaque appel relit la clé : une révocation s'applique à l'appel suivant.
- `last_used_at` reçoit une écriture par minute au plus.

### 7.2 Appel par clé

```mermaid
---
config:
  layout: elk
---
flowchart TD
  r[Bearer pnex_sk_…] --> k{Clé valide ?}
  k -- non --> e401[401]
  k -- oui --> o{X-Org-Id = org du compte ?}
  o -- non --> nm[403 org-not-member]
  o -- oui --> op{Opération d'org au registre ?}
  op -- non --> kn[403 access-key-not-allowed]
  op -- oui --> rw{Lecture, ou dans SERVICE_WRITES ?}
  rw -- non --> ad[403 access-denied]
  rw -- oui --> pit{Clé point-in-time ?}
  pit -- non --> eng[Moteur]
  pit -- oui --> asof{as_of fourni ?}
  asof -- non --> ar[400 as-of-required]
  asof -- oui --> eng
```

- `X-Org-Id` est facultatif. L'org est celle du compte.
- Un compte de service lit (`*:read`, jamais `iam`). Il écrit seulement les permissions de
  `SERVICE_WRITES` : `market-decisions:write` (`markets-research.md` D891), `manifests:apply` et
  `ontology.actions:ask`.
- `ontology.actions:ask` dépose une proposition qu'une personne accepte (`ontology-evolution.md` D1438). Elle
  n'écrit aucun objet et ne lance aucun flow.
- `manifests:apply` dépose un lancement de manifestes (`api.md` D1355). Si le compte est réglé ainsi, le
  serveur rejoue lui-même les écritures au nom du compte, avec ses rôles, jamais sur `iam`. Le
  rejeu porte l'extension `ManifestWriter`, que rien de reçu du réseau ne peut poser. Il relit la
  clé : une clé révoquée n'applique plus rien.
- Les extracteurs humains (`AuthUser`, `PlatformAdmin`) refusent une clé : profil, liste d'orgs, MCP,
  plateforme.
- Une clé point-in-time (`point_in_time`, `markets-research.md` D898) exige l'instant de chaque
  lecture et refuse toute écriture.
- Attribuer le rôle géré Administrateur à un compte de service est refusé (`not_for_service_account`).
- Le MCP refuse les clés d'accès.
- Les quotas sont ceux de l'org (§14).

Usage cible : un serveur seulement. Exemples : Route Handler Next.js avec une variable
d'environnement jamais `NEXT_PUBLIC_`, server function Dioxus fullstack. Une clé dans un navigateur
est publique.

### 7.3 Auteur dans l'historique (D299)

```mermaid
stateDiagram-v2
  [*] --> Actif
  Actif --> Parti : quitte l'org
  Parti --> Actif : revient
  Actif --> PierreTombale : compte supprimé
  Parti --> PierreTombale : compte supprimé
  note right of PierreTombale
    « Utilisateur supprimé · a3f9 · date »
  end note
```

- Toute version, tout commentaire et toute trace d'audit doit porter un `author_user_id` (ou l'id du
  compte de service), tamponné par le serveur. Aucun nom ni email recopié, en base comme dans O2.
- Le nom s'affiche par résolution à la lecture.
- Un départ d'org ne change rien : le nom reste.
- Un compte supprimé devient une pierre tombale. La ligne `users` reste, avec email, nom et
  `idp_sub` effacés, `deleted_at` posé et une empreinte courte (HMAC de l'id, clé plateforme).
  Deux auteurs supprimés restent distincts.

État : pas encore codé. Les versions de flows, dashboards, tours et calques d'annotations gardent une
colonne `author` texte envoyée par le client (SEC-48).

## 8. API

Routes sous `/api/v1/iam`. Le contrat suit D238–D245. Toutes les routes `iam` sont `EXCLUDED` au MCP
(motif `access`, et `credential` pour la création de clé). La CLI `pnex` les génère et exige `--yes`.

| Route | Opérations | Permission |
|---|---|---|
| `me/permissions` | droits effectifs du principal courant | `account:read` |
| `permissions` | catalogue paginé du registre | `iam:read` |
| `roles`, `roles/{id}` | lister (gérés + personnalisés), lire, créer, modifier (`expected_version`), supprimer | `iam:read\|write\|delete` |
| `teams`, `teams/{id}`, `teams/{id}/members[/{user_id}]` | CRUD, membres | `iam:*` |
| `assignments`, `assignments/{id}` | lister, créer (doublon → 409), supprimer | `iam:*` |
| `service-accounts`, `service-accounts/{id}` | CRUD | `iam:*` |
| `service-accounts/{id}/keys[/{key_id}]` | créer (secret dans la réponse, une fois), lister sans secret, révoquer | `iam:*` |

Erreurs :
- `access-denied` (403), `args.permission` = `service:verb`. L'UI la rend par service et verbe
  (`iam-service-<s>`, `iam-verb-<v>`).
- `access-key-not-allowed` (403) : une clé sur une opération hors org.
- `iam-escalation` : création, modification ou attribution d'un rôle que l'appelant ne détient pas.
- Jetons de champ : `unknown_permission`, `iam_permission`, `not_a_member`, `not_for_service_account`.

Registre (`crates/pnex-api-contract/src/iam.rs`, partagé backend et front) :
- `PERMISSIONS` : chaque permission `service:verb` avec le plus bas rôle géré qui la détient.
- `OPERATIONS` : chaque `operationId` du spec, `Org(permission)` ou `User`, `Platform`, `Public`,
  `Machine`.
- `GATES` : les permissions de champ.
- `TOOLS` : chaque outil de l'assistant avec sa permission (`None` = aucune donnée d'org).
- `SERVICE_WRITES` : les seules écritures d'un compte de service.

Verbes : `read`, `write`, `delete`, `deploy` (flows), `operate` (commande device, OTA, écriture de
contrôle), `enroll`, `test` (sonde qui coûte ou sort), `build`, `download`, `connect`. Un service
qui mélange deux niveaux a des sous-services : `ai.conversations`, `ai.providers`, `ontology.schema`,
`orgs.members`, etc.

## 9. Page Accès

Route `/access`, menu Réglages › Accès, visible avec `iam:read`. Six onglets sur le socle CRUD
(`ListLayout`, `DataTable`, `FormDialog`) :

| Onglet | Contenu |
|---|---|
| Rôles | rôles gérés en lecture ; rôle personnalisé édité dans une grille services × verbes (un clic permet, deux refusent, trois effacent ; motifs `*` et `svc:*` gardés tels quels) |
| Équipes | membres cochés, ajout et retrait immédiats ; unité organisationnelle correspondante, sans effet sur les droits (`catalog.md` §3.1) |
| Attributions | « Donner un rôle » à un membre, une équipe ou un compte de service ; « Retirer » |
| Comptes de service | clés : expiration, secret montré une fois avec copie et avertissement « côté serveur », révocation |
| Applications | applications externes (`external-apps.md` D433) |
| Gouvernance | marquages et habilitations (`governance.md` D798–D803) |

Le front lit les droits dans un seul module, `state/access.rs` (`can("service:verb")`). Il le
recharge à chaque changement d'org, à partir de `me/permissions`.

## 10. Assistant, i18n, documentation

- Fiches `assistant-kb` : `access.md`, `roles.md`, `troubleshooting-access-denied.md`. Une fiche ne
  cite jamais `/api/v1`. L'usage d'une clé depuis une application externe se documente sur le site.
- Les libellés de service et de verbe existent dans les deux `.ftl` (garde de parité
  `iam_permission_labels_en_fr`).
- `lexicon_guard` refuse « groupe d'utilisateurs », « user group » et « affectation ».

## 11. Sécurité

- **R2** : chaque opération déclare sa permission au registre, l'extracteur l'applique. Test : un
  principal sans la permission reçoit 403.
- **R21** (réservée) : aucune lecture d'objet ou d'arête d'ontologie hors des modules filtrés (D295).
- **R22** : aucune permission `iam:*` ni plateforme n'est attribuable à un compte de service.
- **R23** : secret de clé d'accès en CSPRNG, hash seul en base, montré une fois, expiration
  obligatoire.
- Registre `security.md` §7 : SEC-47 (jeton des tours, corrigé), SEC-48 (auteur fourni par le client),
  SEC-53 (page générée), SEC-74 (sockets, corrigé).

**Danger :** ne mettez jamais une route d'org sous `/_*`, `/ws/*` ou `/internal/*` sans contrôle
propre. Ces routes passent l'extracteur sans entrée au registre (`services::iam::off_spec`). Toute
autre route absente du registre reçoit 403 `access-denied` (SEC-80).

## 12. Exigences

1. Chaque `operationId` du spec doit figurer dans `OPERATIONS`, dans le même commit que la route.
2. Chaque outil de l'assistant doit figurer dans `TOOLS`, avec sa permission.
3. Une permission doit exister dans `PERMISSIONS` avant qu'un rôle, un `can("…")` ou une opération la nomme.
4. Un `POST`, `PUT` ou `PATCH` ne doit pas porter un verbe `read`, sauf `…/query` et les essais.
5. Un `DELETE` doit porter le verbe `delete` ou `operate`.
6. Aucune opération `iam_*` ne doit être exposée au MCP. L'assistant ne doit détenir aucune permission `iam`.
7. Un handler ne doit jamais tester un rôle. Il doit tester une permission avec `org.can`.
8. Le front doit lire un droit avec `state::access::can`, jamais avec un rôle.
9. Un changement d'attribution, de rôle ou d'équipe doit s'appliquer à l'appel suivant.
10. Un appelant ne doit jamais attribuer un rôle dont il ne détient pas toutes les permissions.
11. Le dernier propriétaire d'une org ne doit jamais perdre son rôle.
12. Un secret de clé ne doit jamais être relu. Une clé expirée ou révoquée doit recevoir 401.
13. Une liste filtrée doit calculer ses totaux de pagination après le filtre (I4).
14. Un filtre ou un tri sur une propriété masquée doit être refusé (I5).

## 13. Tests

| Test | Couvre |
|---|---|
| `crates/pnex-backend/tests/iam.rs` | exigences 1 à 6 ; garde `every_checked_permission_exists` |
| `custom_roles_teams_and_assignments` | rôle donné à un lecteur, refus explicite par équipe (même pour un admin), anti-escalade, conflit de version, départ |
| `service_accounts_and_access_keys` | clé montrée une fois, lecture seule, expiration, révocation |
| `tests/notify.rs` | socket refusé sans `notify:read` |
| `e2e/tests/access.spec.ts` | grille de rôle, équipe, compte de service, clé qui lit exactement son rôle |

Le lot I4 doit ajouter les tests de fuite : objet invisible absent des listes, totaux, recherche,
graphe, chemin, historique, notifications et contexte de l'assistant.

## 14. Décisions

| # | Décision |
|---|---|
| D285 | Un moteur unique, refus par défaut. Les frontières plateforme puis org passent avant lui. Rouvre D188 |
| D286 | Principaux : utilisateur, équipe (sans imbrication), compte de service, admin plateforme (D72, à part) |
| D287 | Rôle = document de permissions. Les 4 rôles gérés traduisent D117, prouvé par équivalence. `write_role` doit devenir un énoncé de rôle |
| D288 | Attribution = principal × rôle × portée (org, types, objets, étiquettes D218, types d'ontologie) |
| D289 | Registre des actions gardé : `operationId` → `service:verbe`, ressource, lecture ou écriture |
| D290 | Ressource `prn:<type>:<id>` + attributs (nom, étiquettes, type, propriétés indexées). `resource_labels` fournit l'adressage |
| D291 | Trois points d'application : extracteur, prédicat SQL des services, chemins hors HTTP |
| D292 | Évaluation compilée en mémoire, invalidée par Valkey. Aujourd'hui : une requête par appel, sans cache |
| D293 | Anti-escalade. `iam:*` réservé aux rôles gérés Propriétaire et Administrateur, jamais à un compte de service |
| D294 | Audit O2 `iam_decisions` : chaque refus, chaque écriture `iam`, chaque appel par clé. Historique des rôles par D221 |
| D295 | Le filtre ontologique vit dans les modules objets, liens, graphe. Tout accès direct est interdit |
| D296 | Cinq granularités ontologiques : type, objet, propriété, lien, action |
| D297 | Graphe, impact et chemin sur le sous-graphe visible |
| D298 | Classification des propriétés : `public`, `internal`, `personal`, `sensitive` (liste fermée, livrée par `crm.md` D442) |
| D299 | Historique : auteur = identité tamponnée par le serveur. Compte supprimé = pierre tombale pseudonyme |
| D1143 | Permissions `skills:read` (lecteur) et `skills:write` (membre) pour lire, modifier, activer et rejeter une compétence. Les agents restent sous `agents:*`. Lève la permission de D774 (`agents.md`). Acceptée le 2026-12-10, à coder |
| D1177 | `instructions:read` et `instructions:write` remplacent `skills:read` et `skills:write`, avec les mêmes rôles (`ai-instructions.md`). Acceptée et codée le 2026-12-11 |
| D1115 | Invitation par lien à usage unique, envoyé par le serveur de mail choisi ou copié. Inscription par déploiement : sur invitation ou ouverte. Le compte Rauthy est créé à l'ouverture du lien. Proposé le 2026-12-07, à coder |
| D1573 | Chaque org expose un serveur SCIM 2.0 (RFC 7643, RFC 7644) pour son annuaire. Choix de Shan du 2026-12-28 (§17) |
| D1574 | L'annuaire est un principal machine de l'org, avec un jeton. Il applique seulement la correspondance des groupes qu'une personne a écrite. Il ne détient aucune permission `iam` (D293) |
| D1575 | Un ajout est une proposition, décidée par une personne par défaut (D563). L'org peut choisir `autonomous`. Choix de Shan du 2026-12-28 |
| D1576 | Un retrait (`active: false` ou `DELETE`) s'applique tout de suite : il resserre. Les données de la personne restent, son nom d'auteur aussi (D299) |
| D1577 | Un groupe de l'annuaire donne un rôle par la correspondance de l'org, jusqu'à Administrateur. Propriétaire reste un geste d'une personne (D838). Choix de Shan du 2026-12-28 |

Choix tranchés (2026-10-19) :
- **MCP et assistant** : ni gestion des accès, ni clé d'accès.
- **Ordre** : la CLI `pnex` d'abord (usage admin), la page Accès ensuite.
- **Équipes** : retenues pour donner un rôle à plusieurs membres d'un coup. Un rôle donné à une
  personne seule reste permis.
- **Refus explicites** : permis dans un rôle personnalisé (« tout sauf le site Paris »).
- **Clés côté navigateur** : non. Une application externe passe par son serveur.
- **Quotas** : par org, jamais par compte de service ni par clé. Ils suivent le niveau d'abonnement
  (`organizations.subscription_tier_id`). Quota et autorisation restent séparés.
- **Flow déployé** : il tourne sous une identité propre (compte de service, V2), jamais sous les droits
  de son auteur. Le départ de l'auteur ne l'arrête pas.
- **Rauthy authentifie, PNEX autorise.** Une équipe appartient à une org, Rauthy est commun à la
  plateforme. Un groupe Rauthy ne change qu'au renouvellement du jeton, ce qui casse la révocation
  immédiate. Aucune liaison de groupes Rauthy n'est prévue.

Invitations (D1115, actée le 2026-12-07, à coder) :
- **Lien à usage unique.** Une invitation (SEC-72) porte un lien `/join/<jeton>`, valable 14 jours,
  consommé à l'usage. L'admin le copie pour le transmettre lui-même, ou le fait envoyer par mail.
  Il choisit le serveur : mail système ou canal `smtp` de l'org. Le modèle est un modèle de notice,
  en français et en anglais. La CLI affiche le lien. Régénérer le lien annule l'ancien.
- **L'adresse reste la preuve.** Le lien guide, il n'autorise pas : on rejoint l'org avec l'adresse
  invitée, vérifiée par Rauthy, comme aujourd'hui.
- **Inscription par déploiement.** `sur invitation` : l'inscription Rauthy est fermée, un compte
  naît seulement d'un lien. `ouverte` (SaaS) : l'inscription Rauthy est ouverte, un compte sans
  invitation crée sa propre org et en devient propriétaire. La fermeture se fait dans Rauthy. Le
  réglage PNeX ne règle que l'affichage et le premier parcours.
- **Compte créé à l'ouverture du lien.** Si l'adresse n'a pas de compte, PNeX le crée par l'API
  admin de Rauthy, dans la langue de l'invité. Une clé Rauthy limitée à la création de comptes
  suffit, rangée dans les secrets de la plateforme. Une invitation jamais ouverte ne crée aucun
  compte. Sans cette clé, l'invité doit déjà avoir un compte.
- **Les mails de sécurité restent à Rauthy.** Mot de passe, vérification et alerte de connexion.
  Rauthy 0.38 envoie toujours le mail « nouveau mot de passe » à la création, et ne rend pas le
  lien. Un invité sans compte reçoit donc deux mails : l'invitation de PNeX, puis celui de Rauthy.
  On règle ce dernier par `[[templates]]` (sujet, titre, texte, en français), et
  `post_reset_redirect_uri` ramène dans PNeX. La mise en page des mails Rauthy ne change qu'en
  recompilant Rauthy. La voie propre est de proposer des modèles au projet Rauthy.
- **À côté.** Les alertes de connexion de Rauthy montrent une IP interne (`100.64.x`) : l'ingress ne
  transmet pas l'IP réelle. Elle est à corriger côté proxy.

## 15. Mise en œuvre

| Élément | Emplacement |
|---|---|
| Registre | `crates/pnex-api-contract/src/iam.rs` |
| Moteur (`evaluate`, `Grants`, `operation_of`) | `crates/pnex-backend/src/services/iam/mod.rs` |
| Rôles, équipes, attributions, `grants`, `member_grants` | `services/iam/store.rs` (migration `m20261019_000035_iam_roles_teams`) |
| Comptes de service, clés | `services/iam/service.rs` (migration `m20261019_000036_iam_service_accounts`) |
| Audit | `services/iam/audit.rs` |
| Observation | `services/iam/observe.rs` |
| Extracteur | `crates/pnex-backend/src/auth/mod.rs` (`OrgContext`) |
| API | `crates/pnex-backend/src/controllers/iam.rs` |
| Droits côté front | `crates/pnex-frontend/src/state/access.rs` |
| Page Accès | `crates/pnex-frontend/src/pages/access/` |

## 16. État et reste à faire

```mermaid
---
config:
  layout: elk
---
flowchart LR
  i0[I0 registre ✔] --> i1[I1 moteur ✔]
  i1 --> i2[I2 droits exposés, partiel]
  i1 --> i3[I3 rôles, équipes ✔]
  i3 --> i4[I4 lectures filtrées]
  i4 --> i5[I5 ontologie fine]
  i3 --> i6[I6 comptes de service, lecture ✔]
  i3 --> i7[I7 page Accès, partielle]
```

Tant qu'une opération n'a pas son filtre de liste (I4), une portée d'attribution reste « org
entière ».

Reste à faire :
- **I2** : `allowed: [verbes]` dans les DTO de détail.
- **I4** : prédicat de visibilité sur toutes les listes, les `…/query`, les recherches, les exports,
  l'assistant, `notify::publish` et les caches. Portées d'attribution par type, objet et étiquette
  (D288).
- **I5** : la règle par propriété est livrée (D1442). Restent la lecture par type, par id et par
  étiquette (D296), la garde par grep (D295, R21), les gels, et `write_role` replié dans les rôles
  (D287). L'assistant lit encore `write_role` sur le rôle d'adhésion (`Actor.role`).
- **I6** : limite de permissions par clé, quotas d'org appliqués aux clés, doc du site (exemples
  Next.js et Dioxus fullstack, dépôt `pnex-website`).
- **I7** : « Voir comme » d'un membre est livré (D1442). Restent le simulateur d'accès (`check`), « Gérer l'accès » depuis une fiche d'objet
  (`resources/{prn}/access`), historique des versions de rôle (D221 : seulement `version`
  aujourd'hui), équipes et attributions sur la page Organisations.
- **D292** : cache compilé avec invalidation Valkey, si la latence l'exige.
- **D294** : écran de consultation de `iam_decisions`.
- **SCIM** (D1573–D1577) : proposé, à coder (§17).
- **D299** : pierre tombale de l'auteur. L'auteur tiré du principal est livré par D1066 (SEC-48).
- `case-role` (« Rôle dans le dossier ») doit être renommé, par exemple « Fonction » (§3).

Questions ouvertes (choix de Shan) :
- **Compte de service qui écrit pour un SaaS tiers** (`partners.md` D300) : objets, liens et
  actions bornés aux types d'un pack, sans IAM, suppression, deploy ni action physique. Aujourd'hui,
  un compte de service demande une action (`ontology.actions:ask`), mais n'écrit aucun objet.

## 17. Provisioning par annuaire (SCIM, D1573–D1577)

L'**annuaire** d'une entreprise (Entra ID, Okta, Keycloak, authentik) tient la liste de ses
personnes et de ses groupes. Avec SCIM, il crée, modifie et retire les membres d'une org PNeX. Une
personne quitte l'entreprise : elle perd l'accès à l'org dans la minute. La connexion reste OIDC, par
le fournisseur que Rauthy fédère. SAML attend (`governance.md` §7).

Concepts :
- **Annuaire de l'org** : principal machine, avec un jeton SCIM par org (D1574). Il ne lit ni n'écrit
  aucune donnée de l'org.
- **Correspondance des groupes** : table de l'org, groupe de l'annuaire → rôle PNeX. Un Propriétaire
  ou un Administrateur l'écrit. L'exigence 10 s'applique à ce moment : il ne donne pas un rôle qu'il
  ne détient pas.
- **Membre provisionné** : adhésion qui porte l'`externalId` de l'annuaire. Sa clé est l'email
  vérifié. Le compte PNeX se lie à la première connexion OIDC (§4.2).

```mermaid
sequenceDiagram
  participant A as Annuaire
  participant S as Serveur SCIM de l'org
  participant V as À valider
  participant O as Org
  A->>S: POST /Users (jeton SCIM)
  S->>V: proposition « ajouter un membre »
  V->>O: une personne accepte, ou mode autonomous
  A->>S: PATCH /Groups (membres)
  S->>O: rôle par la correspondance
  A->>S: PATCH /Users active false
  S->>O: adhésion désactivée tout de suite
```

Un ajout attend une décision, car une machine change qui entre dans l'org (D1575, D563). Un retrait
ne l'attend jamais (D1576). L'appel suivant de la personne reçoit 403 dans cette org. Ses autres orgs
ne changent pas. Un groupe sans correspondance ne donne aucun rôle. Chaque écriture de l'annuaire va
au flux `iam_decisions` (D294).

Exigences :
1. Le jeton SCIM doit valoir pour une seule org. Il doit se révoquer comme une clé (§7.1).
2. L'annuaire ne doit jamais attribuer Propriétaire, ni un rôle absent de la correspondance.
3. Un retrait doit refuser l'appel suivant de la personne dans l'org (403).
4. Un ajout doit passer par une proposition, sauf si l'org a choisi `autonomous`.
5. Le dernier propriétaire ne doit jamais perdre son rôle par l'annuaire (exigence 11).
6. Une réponse SCIM ne doit porter ni secret ni identifiant interne d'un autre principal (R4, R16).

Interfaces (livrées) :

| Route | Opérations | Permission |
|---|---|---|
| `/scim/v2/Users`, `/scim/v2/Users/{id}` | lister, filtrer `userName eq`, créer, lire, `PATCH`, `PUT`, supprimer | jeton SCIM (`Machine`) |
| `/scim/v2/Groups`, `/scim/v2/Groups/{id}` | idem, membres par `PATCH` | jeton SCIM (`Machine`) |
| `/scim/v2/ServiceProviderConfig` | découverte (`ResourceTypes` et `Schemas` ne sont pas servis) | jeton SCIM |
| `/api/v1/iam/directory`, `…/token`, `…/groups` | lire l'état, choisir l'ajout sans décision, émettre ou révoquer le jeton, écrire le rôle d'un groupe | `iam:read\|write\|delete` |

Une personne acceptée entre comme Lecteur, le rôle par défaut d'une adhésion. Elle entre à sa
connexion suivante avec cet email vérifié par le fournisseur d'identité. Un compte dont personne n'a
vérifié l'email ne reçoit jamais l'adhésion. Le jeton s'émet et se révoque dans Accès > Annuaire, et
seul son hash est gardé. Un retrait d'un propriétaire est refusé (409 `mutability`) : un propriétaire
le retire dans PNeX. La trace de l'annuaire porte l'identifiant de la personne, jamais son email
(D299).

Un groupe ne donne aucun rôle tant qu'une personne ne l'a pas choisi dans Accès > Annuaire. Dès qu'un
groupe de l'org donne un rôle, l'annuaire décide du rôle de ses personnes : le plus haut de leurs
groupes, Lecteur sans aucun. Avant, il ne change aucun rôle. Un propriétaire garde le sien. Chaque
changement de rôle va au flux `iam_decisions`.

Reste à faire :
- Le serveur est prouvé contre un vrai authentik en CI (2026-12-28) : ajout, groupe et départ. Entra ID,
  Okta et Keycloak ne sont pas essayés.
- Choix de Shan : un propriétaire qui quitte l'annuaire reste propriétaire jusqu'au geste d'une
  personne. Faut-il plutôt le retirer, sauf s'il est le dernier ?
- La chaîne de personnes et l'agent validateur ne s'appliquent pas encore à un ajout (D563).
