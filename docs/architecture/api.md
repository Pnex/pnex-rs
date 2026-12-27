# API HTTP : contrat OpenAPI, serveur MCP et CLI `pnex` (D238–D253, D1350–D1356, D1410, D1526–D1533, D1569)

## 1. Résumé

Le spec OpenAPI `docs/contracts/openapi.json` est le contrat public de l'API HTTP de PNeX. Le code génère ce spec. Trois consommateurs partent de lui : les SDK, le serveur MCP pour les clients LLM et la CLI d'administration `pnex`. Le MCP expose seulement les opérations sûres, avec les droits de l'appelant. La CLI expose tout, mais une opération dangereuse exige `--yes`. Le serveur reste le seul juge des droits.

## 2. Concepts

- **Spec** : `docs/contracts/openapi.json`, généré depuis `#[utoipa::path]` sur chaque handler et `ToSchema` sur chaque DTO (`crates/pnex-backend/src/openapi.rs`).
- **`ErrorDetail`** : la seule forme d'erreur, `{"error": "<code>", "description": "<anglais canonique>", "errors": {…}}`.
- **`Paginated<T>`** : la seule forme de liste, `count`, `next`, `previous`, `results`, `limit`/`offset` (D14).
- **`CONTRACT`** : version du contrat, `pnex_api_contract::CONTRACT`. Le front et la CLI comparent cette version à celle du serveur.
- **Table d'exposition** : `crates/pnex-api-contract/src/exposure.rs`. Chaque opération est dans `EXPOSED` ou dans `EXCLUDED` sous un motif.
- **Outil MCP** : `search` ou `execute` (§8). Un script lancé par `execute` appelle les opérations de `EXPOSED`.
- **Manifeste** : fichier YAML qui décrit l'état voulu d'un objet de configuration (§3.5).
- **`kind`** : nature d'un objet dans un manifeste (`Flow`, `Dashboard`, `Agent`…), inscrite dans `KINDS`.
- **Motif dangereux** : un motif d'`EXCLUDED` listé dans `DANGEROUS` (`crates/pnex-cli/src/main.rs`). La CLI exige `--yes` pour lui.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  code[Handlers + DTO] -->|task openapi| spec[Spec OpenAPI]
  spec --> sdk[SDK TS + Rust]
  spec --> mcp[Serveur MCP]
  spec -->|include_str!| cli[CLI pnex]
  expo[Table d'exposition] --> mcp
  expo -->|DANGEROUS| cli
  mcp -->|rejeu interne| router[Routeur backend]
  cli -->|HTTP| router
  sdk -->|HTTP| router
```

## 3. Fonctionnement

### 3.1 Ajouter ou modifier une route

```mermaid
---
config:
  layout: elk
---
flowchart TD
  a[Annoter le handler] --> b[Ajouter à openapi du contrôleur]
  b --> c[task openapi]
  c --> d[Inscrire dans exposure.rs]
  d --> e[Inscrire dans iam.rs]
  e --> f{Forme rompue ?}
  f -->|oui| g[Bump CONTRACT + consommateurs]
  f -->|non| h[Gardes vertes]
  g --> h
```

Toutes ces étapes vont dans le même commit. Le spec n'est jamais écrit à la main. `tests/openapi.rs` vérifie que le spec est à jour et que chaque route est documentée. La liste d'attente de ce test est vide. Les routes `/ws/*` (WebSocket), `/internal/*` (serveur à serveur) et les sondes loco `/_*` restent hors du spec. Le serveur ne sert pas le spec en HTTP (pas de Swagger UI).

### 3.2 Appel d'une opération par le MCP

Un client LLM envoie un script à l'outil `execute`. Chaque `pnex.call` du script rejoue une opération (§8.3).

```mermaid
sequenceDiagram
  participant S as Script
  participant M as Serveur MCP
  participant R as Routeur backend
  S->>M: pnex.call (operationId, arguments)
  M->>M: Vérifier l'opération dans EXPOSED
  M->>R: Rejeu de l'opération + Authorization de l'appelant
  R-->>M: Réponse du handler
  M->>M: Masquer les secrets (REDACTED)
  M-->>S: Réponse, ou erreur avec code, status, description et args
```

Le rejeu passe par les mêmes extracteurs, gardes, validations et 409 que l'UI. Le MCP n'a aucun droit propre. Un script tourne dans une seule org. L'argument `org` la donne, sinon l'en-tête `X-Org-Id` de la connexion, sinon la seule org de l'appelant.

### 3.3 Connexion OAuth (MCP et CLI)

```mermaid
sequenceDiagram
  participant C as Client (MCP ou CLI)
  participant B as Backend
  participant N as Navigateur
  participant A as Rauthy
  C->>B: Appel sans jeton
  B-->>C: 401 + WWW-Authenticate resource_metadata
  C->>B: GET /.well-known/oauth-protected-resource/api/v1/mcp
  B-->>C: Serveur d'autorisation = Rauthy
  C->>N: Ouvrir la page de connexion (code + PKCE S256)
  N->>A: Connexion, client public pnex
  A-->>C: Code sur localhost:33418/callback
  C->>A: Échange du code
  A-->>C: Access token 1 h + refresh token 48 h
```

Le client rafraîchit seul l'access token dans sa dernière minute. Le refresh token vit 48 h et se renouvelle à chaque usage. L'utilisateur revoit le navigateur seulement après 48 h sans usage. La CLI suit le même schéma par les proxys de l'instance (`/api/v1/oauth2/sso`, `/token`), sans découverte. Sans edge HTTPS (dev nu), le MCP n'a pas de découverte : passer `--header "Authorization: Bearer <jeton>"`.

Rauthy exige que la ressource RFC 8707 du client figure dans `allowed_resources` du client `pnex`. Le jeton porte alors `aud = ["pnex", "<origine>/api/v1/mcp"]`, et le backend l'accepte. `deploy/edge/apply-edge.sh` pose les URI de retour (boucle locale, claude.ai) et la ressource à chaque `task app:up`.

**Attention :** Une installation `pnex-deploy` doit recevoir ces deux mêmes réglages. Sinon, la connexion MCP échoue.

Tout autre `/.well-known/*` répond 404, jamais l'`index.html` de la SPA. Un client sonde d'abord `/.well-known/oauth-authorization-server/auth/v1` (RFC 8414) et abandonne sur un 200 non JSON.

### 3.4 Commande de la CLI

```mermaid
---
config:
  layout: elk
---
flowchart TD
  cmd[pnex tag action] --> d{DELETE ou motif DANGEROUS ?}
  raw[pnex raw MÉTHODE chemin] --> g{GET ?}
  d -->|non| send[Appel HTTP]
  d -->|oui| y{--yes ?}
  g -->|oui| send
  g -->|non| y
  y -->|oui| send
  y -->|non| stop[Refus, sans invite]
  send --> ok{2xx ?}
  ok -->|oui| out[JSON sur stdout]
  ok -->|non| err[ErrorDetail sur stderr, sortie 1]
```

Une commande est `pnex <tag> <action>`. Le tag vient du spec. L'action est l'`operationId` sans le préfixe du tag, en kebab-case. Chaque paramètre est un flag (`--id`, `--limit`). Le corps passe par `--body <json|@fichier|->`. Une route ajoutée au spec devient une commande au build suivant. `pnex login` compare `CONTRACT` au serveur et refuse un écart. La CLI ne traduit pas l'`ErrorDetail` : c'est un outil d'admin, en anglais canonique.

### 3.5 Manifestes YAML

```mermaid
---
config:
  layout: elk
---
flowchart TD
  file[Fichiers YAML] --> check{kind et champs connus ?}
  check -->|non| stop[Refus, rien n'est écrit]
  check -->|oui| names[Noms remplacés par les id]
  names --> find{Objet trouvé par son nom ?}
  find -->|non| create[Route de création]
  find -->|oui| same{Écart avec le fichier ?}
  same -->|non| none[Inchangé]
  same -->|oui| update[Route de modification, version lue]
```

Un manifeste décrit l'état voulu d'un objet de configuration :

```yaml
apiVersion: pnex.io/v1
kind: Rule
metadata: { name: Cold room too warm, org: Atelier Nord }
spec:
  enabled: true
  channel_id: Ops mail
```

- `metadata.name` retrouve l'objet. C'est la clé, ou le nom si le nom est unique dans l'org. La colonne « nom » de `KINDS` le dit pour chaque `kind`.
- `spec` porte les champs que les routes de création et de modification acceptent. Le spec OpenAPI les donne : aucune liste de champs n'est tenue à la main.
- Un champ absent du fichier garde sa valeur. `apply` relit l'objet, pose les champs du fichier, puis écrit sur la version lue.
- Dans un objet imbriqué, un réglage absent prend sa valeur par défaut. `apply` et `diff` comparent les deux côtés dans la forme que le serveur enregistre. Une valeur par défaut n'est donc pas un écart.
- Une valeur que le serveur calcule à l'enregistrement n'est pas dans le manifeste. `COMPUTED` liste ces valeurs.
- Un champ qui désigne un autre objet porte son nom, pas son id. `REFS` liste ces champs. Les objets d'un même dossier peuvent se désigner entre eux, dans n'importe quel ordre.
- Un secret est une entrée du coffre : `{secret: <nom>}`. La CLI refuse une valeur en clair dans un champ secret.
- Un secret absent du fichier n'est pas renvoyé. Si l'hôte d'un connecteur ou d'un registre d'images change, le fichier doit donc nommer son secret. L'auteur doit aussi avoir `secrets:write` (R9).
- `diff` n'affiche pas les valeurs de la configuration d'un canal, ni celles d'un champ que son type refuse. Elles peuvent contenir un secret mal écrit.
- Le `kind: Secret` crée ou remplace une entrée du coffre. Il est le seul à porter une valeur, dans `spec.value`. Aucune lecture ne rend cette valeur (R4, R16). `apply` l'envoie donc à chaque fois, et `diff` ne l'affiche pas.
- Le manifeste d'un `Chart` ou d'un `Notebook` part tel qu'il est écrit, commentaires compris. Le serveur contrôle son `spec`, et `get` rend le même texte.
- Un champ secret posé dans un flow ou un canal accepte aussi `{value: …}` : le serveur range la valeur dans le coffre. `diff` ne l'affiche pas.
- `metadata.org` porte le nom de l'org de l'objet. Il l'emporte sur `--org` et sur l'org par défaut. Sans lui, `pnex` prend `--org`, puis l'org par défaut (D1410).
- Le fichier choisit l'org, il ne donne aucun droit. `pnex` cherche le nom parmi les orgs de l'appelant, puis envoie l'id dans `X-Org-Id`. Le serveur contrôle l'appartenance et les permissions à chaque appel (R1, R2).
- Des fichiers peuvent viser plusieurs orgs. `pnex` contrôle tous les documents avant la première écriture, puis écrit org par org.
- `get` et l'interface écrivent toujours `org`. Pour copier un objet vers une autre org, changer ou retirer cette ligne.
- Une clé d'accès n'a qu'une org. Le serveur refuse un document qui en nomme une autre (422 `manifest-invalid`). Avec une clé, `get` n'écrit pas `org`, car la clé ne lit pas ce nom.
- Le texte enregistré d'un `Chart` ou d'un `Notebook` ne porte pas `org`. Le moteur l'ajoute à la lecture et le retire à l'envoi.

Le moteur est dans `crates/pnex-manifests`, commun à la CLI et au serveur. Le serveur l'utilise pour `GET /api/v1/manifests/{kind}/{name}` (D1356) : il rejoue les routes de l'objet avec le jeton de l'appelant, donc avec ses droits. Le MCP n'expose pas cette route, car il ne peut pas masquer un champ dans un texte.

L'utilisateur chiffre ses fichiers `Secret` avec son propre outil. Il les déchiffre à la volée, sans copie en clair sur le disque :

```bash
sops -d secrets.enc.yaml | pnex apply -f -
ansible-vault view secrets.vault.yaml | pnex apply -f -
```

La CLI refuse un fichier que sops n'a pas déchiffré, car il porte un bloc `sops`.

**Danger :** Ne pas commiter un `kind: Secret` en clair. Sa valeur reste dans l'historique git.

Un objet livré par un pack n'est pas exporté : il appartient au pack. Un rôle géré par PNeX n'est pas exporté non plus. `apply` ne déploie aucun flow et ne fait aucune action physique (D123).

**Attention :** `apply` n'est pas une transaction. Si un objet est refusé, les objets déjà écrits restent écrits. Corriger le fichier, puis relancer `apply`.

**Une machine lance `apply` (D1355).** La CLI lit la clé d'un compte de service dans `PNEX_ACCESS_KEY`, et l'adresse dans `PNEX_URL`. Elle envoie alors les fichiers entiers à `POST /api/v1/manifests/apply`. Un lancement donne une proposition `manifest_apply`, acceptée ou refusée en entier.

```mermaid
---
config:
  layout: elk
---
flowchart TD
  ci[Machine : pnex apply] --> diff{Un écart ?}
  diff -->|non| none[unchanged, rien n'est déposé]
  diff -->|oui| may{Les rôles du compte suffisent, sans toucher aux accès ?}
  may -->|non| person[Une personne décide]
  may -->|oui| mode{Réglage du compte}
  mode -->|sans réglage, ou étapes| person
  mode -->|validateur| agent[Un agent validateur décide]
  mode -->|automatique| sa[Écrit avec les rôles du compte]
  agent -->|doute| person
  agent -->|accepte| sa
  person -->|accepte| own[Écrit avec les droits de la personne]
```

- Chaque compte de service a son réglage, dans `/access`, onglet « Comptes de service » (`GET` et `PUT /api/v1/manifests/approvals/{id}`, droit `manifests:manage`). En automatique, le compte écrit aussi les secrets, si ses rôles le permettent. Le réglage porte `automatic` et le routage des propositions (D1063, D1064).
- Les types `Role`, `Team` et `ServiceAccount` attendent toujours une personne. Il en va de même pour ce que les rôles du compte ne permettent pas.
- Le coffre chiffre le texte entier du lancement. Un déclencheur SQL l'efface dès que la proposition quitte l'état `proposed` : décision ou expiration (7 jours par défaut).
- La proposition nomme les objets. `GET /api/v1/manifests/launches/{id}` rend les différences, sans les valeurs des secrets. Il retire les lignes d'un type que le lecteur n'a pas le droit de lire.
- À l'acceptation, le serveur compare à nouveau. Si l'org a changé depuis, il répond `manifest-changed` et met les différences à jour. La personne les relit, puis décide. Les approbations déjà données par des personnes s'effacent. Celle d'un validateur reste, car une personne décide toujours après lui.
- Accepter renvoie dans `seen` l'empreinte (`digest`) des différences lues. Une autre empreinte donne `manifest-changed`.
- Un validateur ne décide jamais seul de ce qu'il ne voit pas. Une personne décide donc d'un lancement de plus de 64 Kio de différences, ou avec une valeur masquée. Elle décide aussi d'un lancement qui change un agent, un fournisseur d'IA ou une instruction.
- Un seul lancement s'applique à la fois par org.
- Avant la première écriture, le serveur contrôle que le décideur a tous les droits nécessaires.
- Les mêmes fichiers renvoyés pendant l'attente rendent la même proposition. Un compte a 20 lancements en attente au plus.
- Un lancement est borné : 1 Mio de texte, 200 documents, 64 Mio lus et 60 secondes pour écrire, deux à la fois par pod.

## 4. Exigences

1. Chaque handler public doit porter `#[utoipa::path]` avec une description anglaise qui dit l'effet et le rôle requis.
2. Chaque réponse non 2xx d'une route publique doit être un `ErrorDetail`. Cela vaut aussi pour le firmware et l'agent edge (`/api/v1/agent/*`, `/api/v1/ota/firmware/*`, `/api/v1/download/firmware/*`).
3. Une erreur de champ doit utiliser le code `field-invalid` et `errors.fields = {"<champ>": "<jeton>"}` (`required`, `max_length:255`).
4. Une violation de flow doit utiliser le code `flow-invalid` et `errors.violations`. L'interpolation passe par `errors.args`.
5. Une réponse ne doit contenir aucun texte français. Un message devient un code de `err_codes::ALL` en kebab-case, plus la clé `err-<code>` dans les deux `.ftl`.
6. Une réponse 2xx ne doit jamais être un tableau JSON nu. Une collection doit être `Paginated<T>`, même un petit catalogue fixe.
7. Un résultat calculé qui n'est pas une collection (chemin, graphe d'impact) doit être un objet nommé.
8. Une liste indisponible doit répondre 503 avec un code (`events-unavailable`, `telemetry-unavailable`, `memory-unavailable`…).
9. Un identifiant de chemin doit être `int64` ou `uuid` déclaré. Un champ `*_at` doit être `format: date-time`.
10. Un ensemble fermé (statut, mode, rôle, phase) doit être un `enum` Rust sérialisé en minuscules.
11. Une lecture doit être `GET`. Un `POST` de lecture est admis seulement pour un corps complexe, nommé `…/query` ou `…/search`.
12. `PATCH` doit faire une mise à jour partielle, `PUT` un remplacement complet.
13. Les résumés, descriptions et docs de champ des DTO exposés doivent être en anglais, y compris dans `pnex-core`.
14. Une rupture de forme doit augmenter `CONTRACT` et adapter le front, `e2e/` et le firmware ou l'agent dans le même commit.
15. Chaque opération du spec doit être dans `EXPOSED` ou `EXCLUDED`, une seule fois, dans le commit de son annotation.
16. Aucune opération `DELETE`, physique, de deploy ou de stop ne doit être dans `EXPOSED` (D123, D144).
17. Une sortie d'outil MCP doit masquer en `[redacted]` chaque champ de `REDACTED` (`services/mcp/mod.rs`), à toute profondeur (R4, R16).
18. Un nouveau motif d'`EXCLUDED` doit être classé dans `DANGEROUS` ou non, dans le même commit.
19. Une opération passe de `EXCLUDED` à `EXPOSED` seulement par une décision justifiée dans le commit, jamais pour faire taire une garde.
20. Une route qui crée un objet modifiable doit être dans `KINDS`, ou dans `NOT_CONFIG` sous son motif.
21. `apply` et `diff` ne doivent jamais supprimer un objet. `diff` doit signaler les objets de l'org qui ne sont dans aucun fichier.
22. Le même fichier appliqué deux fois ne doit rien écrire la seconde fois. Seule la valeur d'un `Secret` est renvoyée.
23. Tout champ qu'un manifeste écrit doit être relu par l'API, sauf la valeur d'un `Secret`. Sinon `apply` écrirait à chaque passage.
24. Un `kind` dont une route a un motif dangereux doit exiger `--yes`.
25. Une opération `PATCH` ou `PUT` de `EXPOSED` doit exiger la version lue : un champ `expected_*` du corps, ou le paramètre `expected_revision` (`services/item_revision.rs`). Un test le vérifie (`tests/mcp.rs`).
26. Un écran qui modifie un objet doit renvoyer la révision lue à l'ouverture du formulaire, pas une révision relue au moment d'enregistrer.

## 5. Décisions

| Dn | Décision |
|---|---|
| D238 | Le spec OpenAPI généré est le contrat public. `X-Org-Id` est un paramètre d'en-tête obligatoire, pas un schéma de sécurité. |
| D239 | Une seule forme d'erreur : `ErrorDetail`, sans exception pour le firmware ni l'agent. |
| D240 | Toute liste est paginée (D14 strict). Une liste indisponible répond 503 codée, plus de champ `available`. |
| D241 | Types précis : ids typés, `date-time`, enums en minuscules. Une colonne peut changer de type pour un DTO. |
| D242 | Lecture = `GET`, `POST` de lecture seulement en `…/query` ou `…/search`. `PATCH` partiel, `PUT` complet. |
| D243 | Les descriptions du contrat sont en anglais, y compris les commentaires publiés de `pnex-core`. |
| D244 | Rupture versionnée par `CONTRACT`. Le front bascule dans le même commit (porte de compatibilité au boot). Le spec porte la version du workspace. |
| D245 | Le MCP se génère du spec, avec les droits de l'utilisateur, et filtre l'exposition. |
| D246 | Le MCP est intégré au backend : `POST /api/v1/mcp`, Streamable HTTP en JSON, sans SSE ni session. |
| D247 | Un appel = une opération du spec, rejouée en interne sur le routeur. |
| D248 | La table d'exposition est explicite et gardée. |
| D249 | Aucun secret dans une sortie d'outil. |
| D250 | Le client MCP se connecte seul par OAuth 2.1 (découverte RFC 9728, code + PKCE). |
| D251 | Un binaire `pnex`, généré du spec embarqué, sans liste à maintenir. |
| D252 | La CLI se connecte une fois, sur toute instance, avec le retour en boucle locale du MCP. |
| D253 | `--yes` est obligatoire pour une opération dangereuse, sans invite interactive. |
| D1156 | Remplacée par D1533. Un jeu d'outils nommé (`?set=`) limitait `tools/list`. |
| D1157 | Les compétences actives de l'org (`ai_instructions`) se servent en prompts MCP (`prompts/list`, `prompts/get`). La recette d'un usage vit dans l'org, pas dans le client. Choix de Shan du 2026-12-10, codé. |
| D1174 | Les prompts de l'org se servent aussi en prompts MCP, leurs paramètres en arguments (`ai-instructions.md`). Choix de Shan du 2026-12-11, à coder. |
| D1158 | Le client public `pnex` admet le retour `https://claude.ai/api/mcp/auth_callback`. Pas d'enregistrement dynamique de client. Choix de Shan du 2026-12-10, codé. |
| D1350 | Un objet au nom libre a une `key` stable, unique dans l'org, donnée à la création et jamais changée. Sans clé, la base la tire du nom. |
| D1351 | Les manifestes YAML ont la forme de Kubernetes (`apiVersion`, `kind`, `metadata`, `spec`). La table `kind` → routes est en Rust, gardée par un test (`pnex-api-contract/src/kinds.rs`). |
| D1352 | `apply` ne supprime jamais. Un objet absent des fichiers est signalé par `diff`. La suppression passe par `pnex delete -f --yes`. |
| D1353 | Toute configuration a un `kind`. Les contenus, les fichiers, les données personnelles et les identités n'en ont pas. |
| D1354 | Un secret s'écrit par manifeste (`kind: Secret`), pour que l'org garde son propre chiffrement au repos (sops, Ansible Vault). La valeur s'écrit et ne se relit jamais. |
| D1355 | Un `apply` lancé par une machine suit les quatre modes de D563, réglés par compte de service (Shan, 2026-12-18). Sans réglage, il dépose une proposition dans « À valider ». Un lancement donne une seule demande, acceptée ou refusée en entier. Le coffre chiffre les valeurs `kind: Secret` de la demande, et PNeX les supprime après la décision. Une personne qui accepte applique avec ses propres droits. En mode automatique ou validé par un agent, le compte de service écrit avec ses rôles, par `apply` seul, jamais sur les accès ni les rôles. Un appel direct à l'API reste refusé à un compte de service (Shan, 2026-12-18). Livré (§3.5). |
| D1356 | L'interface montre le manifeste d'un objet et permet de le copier. L'écriture d'un manifeste reste dans la CLI (Shan, 2026-12-18). Route `GET /api/v1/manifests/{kind}/{name}`. |
| D1410 | `metadata.org` nomme l'org d'un objet, par son nom. Le fichier l'emporte sur `--org`. `get` et l'interface l'écrivent toujours (Shan, 2026-12-19). |
| D1569 | Un objet sans numéro de version a une `revision` : l'empreinte des valeurs que sa mise à jour peut changer. La lecture la donne, la mise à jour la renvoie dans `expected_revision`. Absente : 400 `item-revision-required`. Dépassée : 409 `item-version-conflict`, et rien n'est écrit. Une machine qui change une autre colonne ne crée pas de conflit. Vaut pour l'interface, l'API, la CLI et les scripts (choix de Shan, 2026-12-27). |

## 6. Interfaces

### 6.1 Exceptions au contrat

| Cas | Règle |
|---|---|
| `POST /oauth2/token`, `/oauth2/refresh` | Les refus de l'IdP gardent la forme RFC 6749 §5.2 (`{error, error_description}`). Nos erreurs de champ restent `field-invalid`. |
| `logout`, `native`, `sso` | Pages HTML ou redirection, hors JSON. |
| `/resources/{kind}/{id}` | `id` polymorphe (`int64` pour un device, UUID pour un média), déclaré `string`. |
| Rejets d'extracteur axum | `controllers::rejection_to_error_detail` les réécrit en `ErrorDetail` code `request-invalid`. La description est le message du parseur. |
| Disponibilité partielle d'un résultat calculé | Le champ `available` reste pour les requêtes multi-séries de dashboards, le résumé d'accueil et les pistes et signaux d'enquête. |
| Résultats classés | `GET /media/search` (`{hits}`) et la recherche globale (`{count, q, groups}`) sont des objets nommés. |

### 6.2 MCP

- Route : `POST /api/v1/mcp`. Méthodes : `initialize`, `ping`, `tools/list`, `tools/call`, `prompts/list`, `prompts/get`. Une notification répond 202.
- Protocole 2025-06-18. Le serveur accepte aussi 2025-03-26 et 2024-11-05.
- Une réponse interne est plafonnée à 4 Mio. Au-delà, le script reçoit une erreur qui demande de restreindre la requête.
- `tools/list` rend deux outils, `search` et `execute` (§8.6), en moins de 5 Ko.
- Flows exposés (D1427) : chaque route exposée que l'appelant peut appeler est une opération `flow_<operationId>`, avec les types du contrat de l'org. Un flow `async` appelé par MCP attend comme en mode `auto`.
- Prompts (D1157) : une compétence de l'org avec un texte actif devient un prompt du même nom. `prompts/get` rend ce texte en un message. Le serveur lit les compétences par leurs routes, avec les droits de l'appelant (`instructions:read`).
- claude.ai et Claude Desktop (D1158) : ajouter un connecteur personnalisé avec l'URL `https://<hôte>/api/v1/mcp` et l'id de client OAuth `pnex`, sans secret.
- Motifs d'`EXCLUDED` : `destructive`, `physical`, `runtime`, `firmware`, `credential`, `access`, `outward`, `sign-off`, `assistant`, `platform`, `bulk`, `binary`, `auth`, `mcp`, `per-flow`.

```sh
claude mcp add --transport http --client-id pnex --callback-port 33418 \
  pnex https://<hôte>/api/v1/mcp
```

### 6.3 CLI

- Motifs `DANGEROUS` : `destructive`, `physical`, `runtime`, `firmware`, `credential`, `access`, `outward`, `sign-off`, `platform`, `bulk`. Le test `dangerous_reasons_exist` refuse un motif listé qui n'existe plus.
- Session : `$XDG_CONFIG_HOME/pnex/session.json` (`%APPDATA%` sous Windows), mode `0600`. Elle contient l'URL, l'org par défaut et les jetons.
- `pnex org <id>` fixe l'org par défaut. `--org` la change pour un appel.
- `pnex dataset load <id> <fichier> --yes` envoie un CSV ou un fichier Parquet par parties de 32 Mio. La CLI retente chaque partie quatre fois sur une panne réseau ou un 5xx. Elle attend la conversion et sort en erreur si l'envoi ne devient pas une version. Options : `--delimiter`, `--append`. Ce découpage passe un proxy qui limite la taille d'une requête (Cloudflare : 100 Mo).
- `pnex media load <fichier>` envoie un média de la même façon (`/api/v1/media/uploads`). La CLI sort en erreur avec le `code` du refus si l'envoi ne devient pas une version. `--asset <id>` crée une nouvelle version, sinon un nouvel asset (`--name`, `--kind`). Pas de `--yes` : l'opération n'est pas dangereuse.
- Distribution : `task build:cli [TARGET=<triple>]` produit `target/dist/pnex-cli-<triple>.tar.gz` (`.zip` sous Windows). Le job `cli` d'`apps.yml` publie Linux x86_64 et aarch64 (musl, statique), Windows x86_64 et macOS aarch64 dans la release `nightly` et chaque tag `v*`. Depuis les sources : `cargo install --path crates/pnex-cli`.

```sh
pnex login https://pnex.example.org
pnex org 16
pnex devices list --limit 5 | jq '.results[].device_id'
pnex devices delete --id 42 --yes
pnex raw GET '/api/v1/flows?limit=1'
pnex logout
```
- `pnex apply -f <fichier|dossier|->` crée ou modifie les objets. `pnex diff -f` montre l'écart sans écrire. `pnex delete -f --yes` supprime les objets des fichiers.
- `pnex get <kind> [nom]` rend le manifeste d'un objet, ou de tous les objets du `kind`. `pnex describe <kind> <nom>` rend l'objet comme le serveur le lit, avec son état.

### 6.4 Gardes

| Garde | Vérifie |
|---|---|
| `tests/openapi.rs` | Spec à jour, toute route documentée, `no_bare_array_responses`, `error_responses_are_error_detail`, `ids_and_timestamps_are_typed`, `contract_text_is_english` (heuristique), `every_ref_resolves` |
| `task openapi:lint` | Réponses 2xx et 4xx documentées. Exceptions motivées dans `docs/contracts/.redocly.lint-ignore.yaml`. |
| `tests/error_codes.rs` | Tout code littéral est enregistré. |
| `tests/mcp.rs` | `every_operation_is_exposed_or_excluded_once`, `exposed_operations_are_safe_and_json`, `outside_content_is_marked`, `scripts_run_with_the_callers_rights` |
| `mcp_script.rs` de `pnex-flow-runtime` | Limites, sorties fermées et erreurs du bac à sable |
| Tests unitaires de `services/mcp` | `search` trouve l'opération attendue pour dix questions, chaque signature donne ses types, masquage en profondeur |
| `e2e/tests/mcp.spec.ts` | Parcours MCP à travers l'edge TLS, et `mcp oauth` (découverte, connexion, échange, rafraîchissement) |
| `tests/manifests.rs` | Un manifeste se lit avec les droits de l'appelant, sans valeur de secret |
| `tests` de `crates/pnex-manifests` | Toute création d'un objet modifiable a un `kind` ou un motif ; relecture, secrets, versions |

Les verbes (D242) et les enums restent à la revue humaine.

## 7. Reste à faire

- MCP pour les clients LLM du marché (P2.45) : connecter un vrai client claude.ai ou Claude Desktop à une instance, puis réécrire pour un LLM les descriptions d'opération que `search` trouve mal.
- Les codes de violation de documents (flow, visite, calque) restent en snake_case, hors `ALL`.
- `o2-not-configured` sert aussi à « OpenObserve injoignable » (502). Renommer ce code avec le chantier O2.
- Le rejeu MCP ne porte pas l'adresse du client. Sans effet aujourd'hui : les routes sous rate-limit sont exclues.
- `pnex logout` oublie la session locale, sans révoquer le refresh token chez Rauthy (48 h au plus).
- Le port 33418 est partagé par le MCP et la CLI : deux connexions simultanées se refusent (« port busy »).
- Le binaire macOS n'est pas signé. Contournement : `xattr -d com.apple.quarantine pnex`.
- Manifestes : un fichier `kind: Secret` est toujours un écart, car sa valeur n'est jamais relue. Une CI qui l'envoie à chaque passage dépose donc une demande à chaque passage. Le mettre dans un lancement à part.
- Manifestes : `pnex apply` avec une clé n'attend pas la décision. Une option d'attente viendra si un usage la demande.
- Manifestes : les types de nœud d'un flow gardent des id qui n'ont pas de `kind` (média, modèle, appareil du registre). Un manifeste qui les porte n'est bon que dans son org.
- Manifestes : le `spec` d'un `Pipeline` porte son document YAML dans un texte (`document`). Une forme imbriquée demande que le serveur garde les commentaires.
- Manifestes : l'action « Voir en YAML » manque pour `Chart`, `Folder`, `MapPoint`, `OutboxConsumer` et `Widget`, qui n'ont pas de table de liste. La CLI les lit.

## 8. Code Mode : l'API entière en deux outils (D1526–D1533)

### 8.1 Résumé

Le spec a plus de 936 opérations et grandit d'environ 35 opérations par semaine (`docs/journal/observations.md` O105). Un client LLM ne peut pas lire cette surface. Le MCP lui donne donc deux outils fixes : `search` trouve une opération, `execute` lance un script qui appelle l'API. Le script tourne sur le serveur, et seul son résultat entre dans le contexte du modèle. Le MCP reste le transport, l'OAuth et la découverte.

### 8.2 Concepts

- **Code Mode** : surface MCP de deux outils, `search` et `execute`, à coût fixe en contexte, quelle que soit la taille du spec.
- **Signature** : la forme TypeScript d'une opération, générée du spec : `operationId`, paramètres, corps, réponse, résumé.
- **Script** : un texte JavaScript écrit par le modèle et envoyé à `execute`.
- **Bac à sable** : le processus isolé qui exécute un script. Il n'a ni réseau, ni variable d'environnement, ni fichier. Sa seule sortie vers PNeX est `pnex.call`.
- **`pnex.call`** : la fonction du bac à sable qui rejoue une opération de `EXPOSED` sur le routeur, avec l'`Authorization` de l'appelant.
- **Appel interne** : un `pnex.call` fait pendant un script.
- **Contenu externe** : un texte écrit hors de l'org (mail, page web, document, transcription, réponse d'un flow). `EXTERNAL` d'`exposure.rs` marque les opérations qui en rendent.
- **Script contaminé** : un script qui a lu un contenu externe par un appel interne. L'état vaut pour ce script seul, pas pour les scripts suivants du même client.
- **Écriture retenue** : une écriture d'un script contaminé. Elle devient une proposition.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  client[Client MCP] -->|search| spec[Signatures du spec]
  client -->|execute| box[Bac à sable]
  box -->|pnex.call| mcp[Serveur MCP]
  mcp -->|EXPOSED, REDACTED| router[Routeur backend]
  mcp -->|écriture retenue| prop[(proposals)]
  mcp --> trace[Trace des appels internes]
  expo[Table d'exposition] --> spec
  expo --> mcp
```

### 8.3 Fonctionnement

```mermaid
sequenceDiagram
  participant C as Client LLM
  participant M as Serveur MCP
  participant B as Bac à sable
  participant R as Routeur backend
  C->>M: search ("create a link between two objects")
  M-->>C: signatures des opérations trouvées
  C->>M: execute (script)
  M->>B: script + limites
  loop chaque pnex.call
    B->>M: operationId + arguments
    alt écriture d'un script contaminé
      M->>M: Déposer une proposition
      M-->>B: held, proposal
    else
      M->>R: rejeu + Authorization de l'appelant
      R-->>M: réponse
      M-->>B: réponse masquée
    end
  end
  B-->>M: sortie du script
  M-->>C: sortie + trace
```

Le modèle cherche d'abord l'opération, puis il écrit le script. Le script filtre, compte et enchaîne les appels dans le bac à sable. Une page de 200 lignes ne passe donc jamais dans le contexte.

Une écriture se fait tout de suite, avec les droits de l'appelant. Les accords que l'org demande restent dus, une écriture à la fois. Après une lecture de contenu externe, chaque écriture devient une proposition `tool_call` dans « À valider ». Cinquante écritures font cinquante propositions. La personne qui accepte rejoue l'opération avec ses propres droits. Une écriture du compte de l'appelant (profil, création d'org) n'a pas de décideur dans l'org : elle est refusée avec `mcp-script-tainted`.

Le bac à sable est un processus `pnex-flow-runtime --mcp-script`, confiné par `pnex-confine` (seccomp, Landlock, limites). Le serveur et lui échangent des lignes JSON (`pnex_core::mcp_script`).

**Attention :** sans Landlock dans le noyau, seccomp et les limites restent seuls. Le script n'a toujours ni réseau ni fonction de lecture de fichier, et le serveur l'écrit dans son journal.

### 8.4 Exigences

1. Le coût de `tools/list` doit rester fixe quand le spec grandit.
2. `search` doit rendre seulement des opérations de `EXPOSED` que l'appelant peut appeler.
3. `execute` doit refuser un `operationId` hors de `EXPOSED`, avec un code machine et `args`.
4. Chaque appel interne doit passer par le rejeu de §3.2 : mêmes extracteurs, IAM, gardes et 409 que l'UI (R1, R2).
5. Chaque réponse d'un appel interne doit être masquée par `REDACTED` avant que le script la reçoive (R4, R16).
6. Le bac à sable ne doit avoir ni réseau, ni environnement, ni fichier, ni horloge précise (R5, R6, R8).
7. Un script doit avoir des limites : durée, calcul, mémoire, nombre d'appels internes, taille de sortie. Une limite atteinte arrête le script avec un code.
8. Chaque appel interne doit être journalisé, et la trace doit revenir au client avec l'`operationId`, le statut et l'id de l'objet écrit.
9. Après une lecture de contenu externe, un script doit déposer une proposition par écriture.
10. Une mise à jour doit porter ce que l'appelant a lu : `expected_version`, ou `expected_revision` (D1569). Sans lui, l'appel est refusé avec `mcp-version-required`.
11. Une écriture d'un script doit passer par la porte de D563, une écriture à la fois.
12. Aucune action physique, ni deploy, stop ou suppression ne doit être accessible au script. La table d'exposition reste la frontière.
13. Le Code Mode doit marcher avec tout fournisseur LLM (D119), sans fonction propre à un fournisseur.

### 8.5 Décisions

Shan a tranché ces décisions le 2026-12-27.

| Dn | Décision |
|---|---|
| D1526 | Le MCP garde son transport et son OAuth. Sa surface est deux outils, `search` et `execute`. |
| D1527 | `execute` lance un script JavaScript, et aucun autre langage, dans un processus isolé, avec `pnex.call` pour seule sortie. |
| D1528 | La surface du script est `EXPOSED`. `EXCLUDED` reste inaccessible, et `REDACTED` masque chaque réponse interne. |
| D1529 | Chaque appel interne est journalisé, et la trace revient avec la sortie du script. |
| D1530 | La table d'exposition marque les opérations qui rendent un contenu externe. Une écriture se fait tout de suite, sauf après une telle lecture : elle devient alors une proposition, une par écriture. La règle vaut pour un script, pas pour les suivants (choix de Shan) : un client qui lit un mail puis écrit garde son rythme. |
| D1531 | Acceptée, à coder : l'assistant intégré utilise le même `search` et le même `execute`. Ses outils écrits à la main deviennent des opérations du spec. |
| D1532 | `search` cherche dans le texte des signatures (nom, résumé, description), sans script. |
| D1533 | Le Code Mode remplace D1156 (`?set=`), `?tags=` et la liste d'un outil par opération, sans période de transition. |

### 8.6 Interfaces

- `search` : `{ "query": "<mots anglais ou operationId>", "limit": 5, "org": <id optionnel> }` → signatures TypeScript, puis les types qu'elles nomment.
- `execute` : `{ "script": "<JavaScript>", "org": <id optionnel> }` → un texte avec ce que le script imprime ou rend, puis un texte JSON `{ "trace": [{ "operation", "status", "times", "id" }], "error" }`. `status` est le statut HTTP, `proposed` ou `refused`.
- Une écriture retenue rend au script `{ "held": true, "proposal": "<id>", "notice" }`.
- Limites : 55 s en tout, 5 s de calcul, 64 Mio de mémoire JavaScript, 200 appels internes, 64 Kio imprimés, 16 Mio envoyés au serveur, 2 scripts à la fois par personne. `PNEX_MCP_SCRIPT_MAX_CONCURRENT` (8) limite les scripts d'un serveur.
- Codes : `mcp-operation-unknown`, `mcp-script-limit` (`args.limit` : `cpu`, `output`, `calls`, `time`, `memory`), `mcp-script-tainted`, `mcp-script-unavailable`, `mcp-version-required`.
- Code : `services/mcp/{mod,signatures,script}.rs`, `pnex-flow-runtime/src/mcp_script.rs`.

```js
const page = await pnex.call("ontology_query", { body: { type_key: "case", limit: 200 } });
const open = page.results.filter((c) => c.properties.status === "open");
console.log(open.length, open.slice(0, 3).map((c) => c.title));
```

Une URL de connecteur avec un ancien `?set=` ou `?tags=` marche encore : le serveur ignore ce paramètre.

### 8.7 Reste à faire

1. D1531, l'assistant intégré. Faire l'inventaire de ses outils (`services/ai/*_tools.rs`) : opération du spec équivalente, ou route à créer. Exemples sans route probable : `validate_flow_graph`, `search_knowledge`, `describe_node_types`. L'assistant et les agents n'ont pas de jeton HTTP à rejouer : ce point est à concevoir d'abord. La mesure est faite (`docs/journal/assistant-scripts-bench-2026-12-27.md`) : les deux côtés se valent avec le modèle le plus fort, et les outils actuels répondent mieux avec les trois autres. Shan décide de coder ou d'abandonner D1531.
2. Donner à chaque ligne de trace le lien de l'objet dans l'UI. Aujourd'hui, elle donne son id.
