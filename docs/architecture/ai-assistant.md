# Assistant IA intégré

## Résumé

L'assistant est un chat présent sur toutes les pages de l'UI. Il aide l'utilisateur à lire l'état de son org et à écrire des brouillons (flows, dashboards, objets, fonctions). Il appelle le LLM que l'org a configuré : par défaut, la plateforme n'a pas de LLM propre (D119). Un déploiement géré peut fournir des modèles, désactivés par défaut (D565). Le LLM agit seulement par un registre fermé d'outils. L'assistant n'agit jamais sur le monde physique et ne déploie, n'arrête ni ne supprime rien (D143).

## 1. Concepts

- **Fournisseur LLM** : le service LLM d'une org (`llm_providers`), avec sa clé dans le coffre.
- **Tour d'agent** : un message de l'utilisateur, puis 6 appels LLM au plus, puis une réponse.
- **Outil** : une opération du registre fermé (`services/ai/tools::dispatch`). Le LLM n'a pas d'autre chemin d'exécution.
- **Fiche** : un fichier `crates/pnex-backend/assistant-kb/*.md`, compilé dans le binaire.
- **Conversation** : l'historique privé d'un utilisateur dans une org (D145).
- **Trace** : la liste des outils appelés pendant un tour, affichée dans le panneau.
- **Tour contaminé** : un tour qui a lu un contenu externe (mail, page web, document). Ses écritures attendent la confirmation humaine (SEC-71).
- **Conversation figée** : une conversation où chaque outil répond à un instant donné (D902, `markets-research.md`).
- **Widget couplé** : un widget de contrôle dont le contrôle alimente un `control-source` d'un flow déployé (D144).

```mermaid
classDiagram
  Org "1" --> "0..*" FournisseurLLM
  Org "1" --> "0..*" Conversation
  Utilisateur "1" --> "0..*" Conversation
  Conversation "1" --> "1..*" Message
  Message "1" --> "0..1" Trace
  Trace --> "0..*" Outil
  Outil ..> Fiche : décrit par
  Outil ..> ServicePartagé : écrit par
```

## 2. Fonctionnement

### 2.1 Tour d'agent

```mermaid
sequenceDiagram
  participant UI as Panneau
  participant C as controllers/ai.rs
  participant A as agent.rs
  participant L as LLM de l'org
  participant T as tools::execute
  UI->>C: POST …/conversations/{id}/messages
  C->>C: bail du tour, historique reconstruit
  C->>A: prompt système + historique
  loop 6 appels au plus
    A->>L: messages + outils
    L-->>A: appels d'outils
    A->>T: permission IAM, puis outil
    T-->>A: résultat ou refus codé
  end
  A-->>C: réponse + trace
  C->>C: messages en base, audit O2
  C-->>UI: answer, tool_trace
```

Le serveur reconstruit l'historique : le client envoie seulement le nouveau message. Un client ne peut donc pas forger un faux résultat d'outil. Chaque appel LLM a `max_tokens` = 4096 et le délai du fournisseur. Au 6ᵉ appel, l'agent force une réponse sans outil.

**Tour suivi (D1072).** Le tour tourne détaché de la requête. À la prise du bail, `ai_conversations.pending` reçoit `{started_at, tool_trace: []}`. Chaque appel d'outil y ajoute sa trace. La libération du bail vide la colonne. `GET …/conversations/{id}` rend `pending` tant que le bail tient. Un client distant interroge cette route après une coupure : quand `pending` disparaît, la réponse est le dernier message.

`tools::execute` appelle d'abord `tools::authorize_tool`. Cette garde vérifie la permission de l'outil au registre IAM (`pnex_api_contract::iam::TOOLS`). Un viewer peut converser, mais un outil d'écriture lui répond `access-denied` + `args.permission`.

### 2.2 Écritures retenues (tour contaminé)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  R["Outil de UNTRUSTED_TOOLS"] --> Tc["Tour contaminé"]
  Tc --> W{"Outil d'écriture ?"}
  W -->|oui| H["Retenu : ai-confirm-required"]
  W -->|non| X["Exécuté"]
  H --> B["Bouton Confirmer"]
  B --> E["Exécuté tel quel, sans LLM"]
  B -->|action absente| S["409 ai-confirm-stale"]
```

`agent::UNTRUSTED_TOOLS` liste les outils qui rendent un contenu externe : mails, pages web, documents. Après un de ces outils, le tour retient ses outils d'écriture. Un outil `propose_*` n'est pas retenu : il dépose une proposition et n'exécute rien.

### 2.3 Conversation figée

Une conversation créée avec `frozen_at` est figée à cet instant (D902). Le harnais, pas le modèle, pose l'instant de chaque outil (`services/ai/frozen.rs`). Un instant plus tardif demandé par le modèle revient à `frozen_at`, et la réponse le signale. Un outil absent de `frozen::TOOLS` est retiré : il répond `ai-frozen-tool`.

## 3. Fournisseurs LLM (D116, D119)

Table `llm_providers` :

| Colonne | Rôle |
|---|---|
| `org_id` | org propriétaire (toujours renseignée, D119) |
| `name` | unique par org |
| `kind` | `anthropic` ou `openai_compat` |
| `base_url` | requise pour `openai_compat` : racine `…/v1`, sans slash final |
| `model` | modèle appelé |
| `secret_id` | clé API au coffre (secret dédié `llm/<nom>/api_key`, ou secret de l'org) |
| `is_default` | un seul défaut par org |
| `timeout_secs` | délai d'un appel |
| `images` | le modèle lit les images : `true`, `false`, ou vide si non renseigné (D1107) |
| `context_tokens` | taille de contexte du modèle, en jetons, optionnelle (D1107) |
| `price_in_micros`, `price_out_micros` | prix d'un million de jetons en entrée et en sortie, en millionièmes de la devise, optionnels (D1107). L'API les donne en unités : `capabilities.price_in`, `capabilities.price_out` |
| `currency` | devise ISO 4217 des prix, requise si un prix est renseigné (D1107) |

Un appel LLM choisit son fournisseur dans cet ordre :

1. le fournisseur nommé par l'objet : un agent (`provider_id`, D710) ou un nœud LLM de flow (`provider_id`, D1070, `vision.md` §3) ;
2. le fournisseur qui a l'usage de l'appel (`assistant`, `extraction`, `vision`, `agent`, D212) ;
3. le fournisseur par défaut de l'org.

Un fournisseur nommé qui n'existe plus donne `llm-provider-not-found`, sans repli. Sans fournisseur, l'appel est non configuré (`ai-not-configured`). Le serveur déchiffre la clé en mémoire à chaque appel. Le client HTTP passe par la garde de sortie `pnex_core::egress` (R8, SEC-14) et ne suit aucune redirection.

L'UI gère les fournisseurs à un seul endroit : le détail de l'org (D119). Aucune variable d'environnement ne configure un LLM. Seul le kill-switch `PNEX_AI_ENABLED=false` reste.

### 3.1 Capacités et choix du modèle (D1107, D1108)

L'humain déclare les capacités d'un fournisseur dans son formulaire. PneX n'a pas de liste de modèles. Une liste vieillit à chaque nouveau modèle. Un modèle local n'y est pas. Chaque capacité est optionnelle. Une capacité vide veut dire « non renseigné ».

Le sélecteur « Fournisseur LLM » d'un nœud de flow affiche, pour chaque fournisseur, son modèle, son contexte et ses prix. Un nœud qui envoie une image (`vision_caption`) masque un fournisseur déclaré `images: false`. Un fournisseur non renseigné reste visible, avec la mention « images : non renseigné ». Le serveur refuse aussi l'appel d'image sur un fournisseur déclaré `images: false` : `llm-provider-no-images`. Ce refus vaut aussi pour le fournisseur de l'usage `vision` et pour le défaut de l'org.

### 3.2 Consommation LLM (D1109, D1110)

Chaque appel LLM laisse un événement dans le stream O2 `llm_usage` de l'org. Un seul stream reçoit toutes les sources :

| Source | Contexte de l'événement |
|---|---|
| `assistant` | — |
| `flow` | `flow_id`, `node_id` |
| `agent` | `run_id` |
| `media_analysis` | — |
| `pipeline` | `pipeline_id` |
| `market_summary` | — |

Un événement contient `provider_id`, `provider`, `model`, `source`, `input_tokens`, `output_tokens`, `cost_micros` et `currency`, plus le contexte de la source. Il ne contient aucun contenu de requête ni de réponse. Le serveur calcule `cost_micros` à l'appel, avec les prix du fournisseur à cet instant. Sans prix, `cost_micros` est vide. Un changement de prix ne recalcule pas le passé. Le test d'un fournisseur n'est pas compté. Le runtime de flows envoie `flow_id` et `node_id`. Le serveur les écrit comme des étiquettes, jamais comme un droit : l'org vient de l'appelant fencé.

Les streams `agent_llm_calls` et `ai_audit` restent des journaux d'audit. Le stream `llm_usage` sert seulement la consommation. Une org sans O2 n'a pas de consommation : les routes de lecture répondent 503 `llm-usage-unavailable`, et l'UI affiche « indisponible ».

L'UI affiche la consommation à trois endroits :

- l'inspecteur d'un nœud LLM : jetons et coût du nœud sur 7 jours ;
- la page d'un flow : total LLM du flow sur 7 jours ;
- la liste des fournisseurs : jetons et coût de chaque fournisseur sur 30 jours, toutes sources.

Un coût s'additionne par devise, jamais d'une devise à l'autre. Un total avec deux devises s'affiche en deux montants.

## 4. Outils (registre fermé)

Le registre est le `match` de `tools::dispatch`. La garde `registry_contains_only_allowed_tools` refuse un nom qui contient `deploy`, `delete`, `remove`, `command`, `write_gpio`, `http` ou `sql_exec`. `execute` refuse un nom hors registre.

| Famille | Outils | Fichier |
|---|---|---|
| Devices, télémétrie | `list_devices`, `get_device_pins`, `query_telemetry`, `list_notifications` | `tools.rs` |
| Flows | `list_flows`, `get_flow`, `describe_node_types`, `validate_flow_graph`, `validate_calc_expression`, `create_flow`, `update_flow` | `tools.rs` |
| Connaissance, diagnostic | `search_knowledge`, `read_knowledge`, `diagnose_device`, `diagnose_flow` | `knowledge.rs`, `diagnose.rs` |
| Dashboards | `list_dashboards`, `get_dashboard`, `validate_dashboard_layout`, `create_dashboard`, `update_dashboard` | `dashboard_tools.rs` |
| Templates de notification | `get_`, `preview_`, `create_`, `update_notification_template` | `more_tools.rs` |
| Fonctions JS/Starlark | `list_functions`, `get_function`, `validate_function`, `test_function`, `create_function`, `update_function` | `more_tools.rs` |
| Lectures diverses | `list_annotation_sets`, `list_tours`, `list_pois`, `list_controls`, `read_memory` | `more_tools.rs` |
| Taxonomies | `list_taxonomies`, `get_taxonomy`, `create_taxonomy_version` | `more_tools.rs` |
| Ontologie | `describe_ontology`, `query_ontology`, `aggregate_objects`, `get_object`, `create_object`, `update_object`, `open_link`, `close_link`, `propose_action`, `save_object_type` | `ontology_tools.rs` |
| Dossiers | `case_workspace`, `case_signals`, `case_board`, `case_proposals` | `ontology_tools.rs` |
| Calendrier | `list_calendar`, `propose_occurrence_change` | `calendar_tools.rs` |
| Marchés | `market_figures`, `market_rule_test`, `market_session` | `market_tools.rs` |
| Documents | `search_docs`, `read_chunk`, `open_page` | `doc_tools.rs` |
| Règles de sites | `list_site_recipes`, `get_site_recipe`, `try_site_recipe`, `get_site_recipe_run`, `propose_site_recipe` | `site_tools.rs` |
| Mail | `list_mailboxes`, `list_mails`, `read_mail` | `mail_tools.rs` |

Limites de portée :
- `preview_notification_template` rend le template et n'envoie rien. Les canaux restent hors de portée : ils portent des identifiants, et leur test envoie un vrai message.
- `list_tours` dit seulement si un lien public existe. Il ne rend jamais le jeton de partage.
- L'écriture d'annotations et de visites est écartée. Une annotation peut porter des contrôles (même couplage que D144).
- `try_site_recipe` accepte seulement un `recipe_id` enregistré. Un brouillon passe par `propose_site_recipe` (SEC-71).

**Trace.** Chaque appel réussi porte une clé `ai-trace-*` + `args`. L'UI la rend dans la langue de l'utilisateur. Le résumé anglais sert de repli et d'historique rejoué au modèle. Un refus porte `code` + `args`, rendu `err-<code>`. Une erreur base ne sort jamais : `tools::internal` journalise le détail et rend `ai-tool-internal` (R4, R16).

## 5. Contexte du modèle

`context.rs` reconstruit le prompt système à chaque tour :
- le rôle et les interdits (pas de deploy, de suppression ni de commande) ;
- les règles de graphe générées (`FLOW_AUTHORING_RULES`) ;
- le schéma de l'ontologie de l'org ;
- un état de l'org : 50 devices, 30 séries O2 et 20 flows au plus ;
- le résumé de la fiche de la page courante (`knowledge::card_for_page`) ;
- l'objet d'ontologie ouvert chez le client, `page.object_id` (D1074) : un uuid seulement, que `get_object` lit avec les droits de l'appelant ;
- la langue du dernier message, sinon celle de l'UI.

Le schéma de l'ontologie cite `aggregate_objects` pour compter, sommer et faire une moyenne. Le prompt interdit de dire « pas d'accès aux données » avant un appel d'outil (D1073).

**Compétence (D1071).** `skill_id` nomme une compétence de l'org (`agents.md` §3.13). Le texte actif de la compétence s'ajoute au prompt de ce tour, après les interdits. Une compétence inconnue ou sans texte actif rend 400 `field-invalid` (`skill_id` : `not_found`, `not_active`), sans appel LLM. L'assistant et les agents partagent donc les mêmes compétences, et la même activation humaine.

Le protocole OpenAI envoie le prompt système comme premier message `system`. Le protocole Anthropic l'envoie dans le champ `system` (SEC-100).

## 6. UI (Dioxus)

| Composant | Rôle |
|---|---|
| `components/assistant.rs` | bouton flottant et drawer : conversations, bulles, trace repliable, bouton Confirmer, carte « Ouvrir dans l'éditeur » (`state::flows::OPEN_FLOW`), mention du fournisseur tiers |
| `components/llm_providers.rs` | liste et formulaire, monté seulement dans `OrgDetail` (D119). Clé = `SecretField` |
| `components/llm_usage.rs` | consommation LLM : ligne du nœud, chip du flow, colonne des fournisseurs (D1110) |
| `components/ai_retention.rs` | carte de rétention : /system pour l'org, /admin/status pour la plateforme |

Le bouton est visible si `enabled && configured`. Les clés `ai-*`, `ai-trace-*`, `err-ai-*` et `err-llm-*` existent dans les deux `.ftl`.

## 7. Interfaces

| Route | Accès | Effet |
|---|---|---|
| `GET /api/v1/ai/status` | membre | `{enabled, configured, provider_name, provider, model}` |
| `GET /api/v1/ai/providers` | membre | fournisseurs de l'org, sans référence de clé |
| `POST /api/v1/ai/providers`, `PUT`/`DELETE …/{id}` | owner/admin | clé `{"value"}` ou `{"secret_id"}` ; `PUT` sans `api_key` garde la clé ; 409 `llm-provider-name-taken` |
| `POST /api/v1/ai/providers/{id}/test` | owner/admin | ping, `{ok, latency_ms, error, code, args}` |
| `GET /api/v1/ai/usage?days=` | membre (`ai.providers:read`) | consommation LLM de l'org par fournisseur et devise, 30 jours par défaut, 90 au plus (§3.2) |
| `GET /api/v1/flows/{id}/llm-usage?days=` | membre (`flows:read`) | consommation des nœuds LLM du flow par nœud, fournisseur et devise, 7 jours par défaut (§3.2) |
| `/api/v1/ai/conversations*` | membre | §9.4 |
| `GET`/`PUT /api/v1/ai/retention` | membre / owner-admin | rétention de l'org (§9.4) |
| `PUT /api/v1/ai/retention/default` | admin plateforme | rétention plateforme, 1 à 3650 jours |

Erreurs du fournisseur (`services/ai/error.rs`), toujours code + description anglaise :

| Code | Statut |
|---|---|
| `ai-disabled` | 403 |
| `ai-not-configured` | 400 |
| `ai-auth-rejected`, `ai-timeout`, `ai-bad-response` | 502 |
| `ai-upstream` (`args.status`), `ai-network` (`args.detail`, verbatim) | 502 |
| `ai-rate-limited` | 429 |
| `llm-provider-no-images` (nœud de flow) | 409 |
| `llm-usage-unavailable` | 503 |

Le test d'un fournisseur rend les mêmes codes, plus `llm-provider-no-key` et `llm-provider-key-unreadable` avant l'appel.

| Variable | Rôle | Défaut |
|---|---|---|
| `PNEX_AI_ENABLED` | kill-switch : chat 403, UI masquée, sans requête en base | `true` |

## 8. Tests

- **Unitaires** (`services/ai`) : protocoles Anthropic et OpenAI (fixtures JSON), registre == ensemble autorisé, refus hors registre, gardes des fiches (§9.1).
- **Intégration** (`crates/pnex-backend/tests/ai.rs`, mock LLM local) : kill-switch, CRUD fournisseurs, tour complet (flow créé en brouillon, 0 deploy), refus `access-denied`, `ai-auth-rejected`, `ai-not-configured`, borne d'appels, conversations, dashboards, rétention, templates.
- **Client distant** (`tests/ai_remote_client.rs`) : compétence refusée puis active, `pending` suivi jusqu'à la réponse, `object_id` et règle de comptage dans le prompt envoyé.
- Tests nommés : `update_flow_only_on_a_stopped_flow`, `coupled_dashboard_widget_is_frozen_while_its_flow_runs`, `assistant_works_the_ontology_through_the_ui_services`.

## 9. Règles de l'assistant (D142–D145)

### 9.0 Décisions

| # | Décision |
|---|---|
| A1 | Tranche v1 (D20b, `docs/journal/inventory.md`) : chat, fournisseur par org, lecture O2, flows en brouillon |
| A2 | UI = panneau flottant global, monté dans `pages/shell.rs` |
| A3 | Levée. Remplacée par D116 puis D119 : défaut de l'org, sinon non configuré. Le kill-switch `PNEX_AI_ENABLED` reste |
| A4 | Devices en lecture seule : l'assistant n'envoie aucune commande (frontière D17, étendue par D143) |
| A5 | Levée. La table `ai_connectors` a disparu avec la migration de base (D120) |
| D116 | Fournisseurs LLM en CRUD, `PNEX_AI_*` retirées (`security.md`) |
| D119 | Pas de LLM plateforme : fournisseur de l'org seulement. Amendée par D565 : un déploiement géré peut fournir des modèles, désactivés par défaut |
| D142 | Base de connaissance embarquée et autoportante, sans RAG vectoriel, avec gardes anti-dérive |
| D143 | Édition de flow seulement à l'arrêt. Jamais de deploy, d'arrêt, de suppression ni d'action physique |
| D144 | Outils dashboards par le service de l'UI, concurrence optimiste. Règle d'extension du registre (§9.3) |
| D145 | Conversations privées utilisateur × org en base, audit sans contenu dans O2 |
| D1071 | Compétences de l'assistant = compétences de l'org (`agent_skills`), choisies par message avec `skill_id` (Shan, 2026-12-04) |
| D1072 | Suivi d'un tour par lecture de `pending`, sans SSE (Shan, 2026-12-04) |
| D1073 | Règle de comptage dans le prompt, avec test (Shan, 2026-12-04) |
| D1074 | `page.object_id` : objet ouvert chez le client (Shan, 2026-12-04) |
| D1107 | Capacités d'un fournisseur (images, contexte, prix, devise) saisies par l'humain, sans catalogue de modèles (Shan, 2026-12-06) |
| D1108 | Un nœud d'image masque un fournisseur déclaré sans images. Le serveur refuse l'appel : `llm-provider-no-images` (Shan, 2026-12-06) |
| D1109 | Consommation LLM : un événement par appel dans le stream O2 `llm_usage`, toutes sources, coût calculé à l'appel (Shan, 2026-12-06) |
| D1110 | Consommation affichée dans l'inspecteur du nœud (7 j), la page du flow (7 j) et la liste des fournisseurs (30 j) (Shan, 2026-12-06) |
| D1120 | Assistant vocal intégré à PneX, sans serveur ni cloud extérieur. Proposé le 2026-12-08 |
| D1121 | TTS = nouvelle tâche `tts` du registre `ml_models`. Piper par défaut, Pocket TTS en option, choix par org. Proposé le 2026-12-08 |
| D1122 | Runtime TTS dans la famille de processus `pnex-asr` (sherpa-onnx, ou Candle pour Pocket TTS). Proposé le 2026-12-08 |

### 9.1 D142 : base de connaissance

```mermaid
---
config:
  layout: elk
---
flowchart LR
  ND["NODE_DOCS"] --> DN["describe_node_types"]
  ND --> FR["FLOW_AUTHORING_RULES"]
  KB["assistant-kb/*.md"] --> BM["BM25 en mémoire"]
  BM --> SK["search_knowledge"]
  KB --> RK["read_knowledge"]
  KB --> PG["fiche de la page"]
  DG["diagnose_device, diagnose_flow"] --> F["faits de l'org"]
  FR --> P["prompt système"]
  PG --> P
```

La connaissance a trois couches :
1. **Doc des nœuds** : `pnex_core::flow::node_docs` (`NODE_DOCS`, `FLOW_AUTHORING_RULES`, `FLOW_EXAMPLE`). Chaque kind de nœud a son entrée, sans liste manuelle ailleurs.
2. **Fiches** : en anglais, compilées par `include_dir`. L'en-tête porte `id`, `title`, `kind` (`feature`, `howto`, `troubleshooting`), `tags`, `pages`, `nodes`, `err_codes`, `tools`. Une fiche `troubleshooting` suit symptôme → cause → geste dans l'UI.
3. **Outils** : `search_knowledge` (5 résultats au plus) et `read_knowledge`, en lecture seule.

Les fiches donnent la cause type. Les faits viennent de `diagnose_device` (présence D108, pins, firmware, OTA) et de `diagnose_flow` (version sauvegardée et déployée, `last_error`, statuts des nœuds). Une sortie cite un secret seulement par son nom (R4, R16).

Le corpus est petit, donc une recherche lexicale suffit. Un index vectoriel dépendrait du fournisseur de l'org et mélangerait produit et org (R1). Ce choix se revoit si le corpus dépasse quelques centaines de fiches, ou s'il faut indexer du contenu de l'org.

Gardes bloquantes :

| Garde | Vérifie |
|---|---|
| `every_kind_is_documented` (`pnex-core`) | kinds acceptés par `FlowNodeKind` == kinds de `NODE_DOCS` |
| `every_card_parses_and_is_well_formed` | en-tête valide, `id` = nom du fichier |
| `cards_only_reference_existing_things` | pages ∈ routes du routeur, nœuds ∈ `NODE_DOCS`, codes ∈ `err_codes::ALL` |
| `every_ui_route_has_a_feature_card` | chaque route de premier niveau a une fiche `feature` |
| `every_tool_is_described_by_a_card` | chaque outil du registre est cité par une fiche |
| `cards_never_send_users_to_a_cli_or_the_api` | aucun corps de fiche ne cite une CLI ou l'API |
| `typical_questions_find_their_card` | pertinence sur des questions types |

### 9.2 D143 : édition de flow et frontière physique

```mermaid
stateDiagram-v2
  [*] --> Brouillon: create_flow (version 1)
  Brouillon --> Brouillon: update_flow (expected_version)
  Brouillon --> Déployé: deploy (humain)
  Déployé --> Déployé: update_flow refusé, ai-flow-running
  Déployé --> Arrêté: stop (humain)
  Arrêté --> Arrêté: update_flow (expected_version)
  Arrêté --> Déployé: deploy (humain)
```

`update_flow` exige `expected_version` = `latest_version_number` lu par `get_flow`. Une version plus récente rend un conflit, et le modèle recharge. `services::flow::append_version_if_stopped` relit le statut dans la transaction, après le verrou de ligne. Un deploy entre la lecture et l'écriture rend donc `ai-flow-running`. Le serveur fait le contrôle, jamais le modèle.

Ce gel évite le piège « sauvegardé ≠ déployé » : l'éditeur montrerait la version de l'assistant pendant que le moteur exécute l'ancienne. L'humain redéploie une version qu'il voit.

Interdits structurels :
- deploy, stop ou suppression de flow ;
- commande device, OTA ou flash ;
- écriture de contrôle (D123) ou de mémoire Valkey ;
- lecture de la valeur d'un secret.

L'assistant peut lire l'état d'un contrôle et la valeur d'une mémoire (`list_controls`, `read_memory`). Selon D123, une surface lit et un flow agit.

### 9.3 D144 : dashboards et règle d'extension

`create_dashboard` fixe le format (`pc` ou `mobile`) à la création. Créer un widget de contrôle déclare une source et n'actionne rien (D131). Un widget ajouté par l'assistant perd toute liaison fournie par le modèle : il reçoit un contrôle neuf. `update_dashboard` exige `expected_version`, car une sauvegarde de dashboard est live. Aucun outil ne supprime un dashboard.

Un widget couplé est gelé tant que ses flows tournent :

| Changement par l'assistant | Widget couplé | Sinon |
|---|---|---|
| ajout, déplacement, redimensionnement | libre | libre |
| widget d'affichage | libre | libre |
| retrait, re-liaison (`control_id`), type, spec, renommage | refus `ai-flow-running` + flows | libre |

Le serveur détecte le couplage au moment de l'outil, par le balayage de `release_surface` (D131). Le refus liste les flows (id + nom) dans `args`. `get_dashboard` marque chaque widget couplé (`coupled_flows`), et `validate_dashboard_layout` signale le conflit à blanc. Le renommage est gelé, car l'humain lit le libellé au moment d'appuyer.

**Règle d'extension du registre** (opposable à tout nouvel outil) :
1. Un outil d'écriture doit passer par le **service partagé avec le contrôleur HTTP de l'UI** : mêmes validations, mêmes 409. Jamais d'écriture directe en base.
2. La permission de l'outil doit être inscrite dans `pnex_api_contract::iam::TOOLS` (garde `tests/iam.rs`). L'org vient du principal (R1, R2).
3. Un outil ne doit ni supprimer ni agir sur le monde physique (§9.2).
4. Une fiche doit décrire l'outil (§9.1).
5. Une écriture doit laisser une trace UI (`summarize`) et un deep-link vers la ressource.
6. Un outil qui rend un contenu externe doit entrer dans `UNTRUSTED_TOOLS` (§2.2).

Ontologie (D189) : écriture par les services de `/api/v1/ontology`, `expected_version` → 409. Le schéma est réservé aux admins d'org, et le rôle d'écriture du type est re-vérifié (D188). Aucun outil n'archive ni ne supprime : un lien fermé reste dans l'historique. Les outils de dossier sont en lecture seule.

### 9.4 D145 : conversations

```mermaid
stateDiagram-v2
  [*] --> Active: POST conversations
  Active --> Occupée: POST messages (bail 300 s)
  Occupée --> Active: réponse stockée
  Occupée --> Occupée: 2ᵉ tour, 409 ai-conversation-busy
  Active --> Effacée: DELETE, ou purge de rétention
  Active --> Effacée: compte, org ou membre retiré
  Effacée --> [*]
```

**Modèle.** `ai_conversations` (`id` uuid, `org_id`, `user_id`, `title`, `frozen_at`, `busy_until`, dates) et `ai_messages` (`seq`, `role`, `content`, `tool_trace` borné, `page`, tokens). Les clés étrangères vers l'utilisateur et l'org cascadent. Le départ d'une org efface les conversations dans la transaction du retrait. Supprimer un fournisseur ne touche pas l'historique.

**Strictement privé.** Seul l'auteur voit une conversation, dans l'org où il l'a créée. Ni l'owner de l'org ni l'admin plateforme n'y ont accès. Une ressource d'un autre rend 404, pas 403.

**Historique.** Le serveur rejoue les 24 derniers messages en texte. Il remplace les outils d'un ancien tour par leur résumé. La trace stockée garde 16 entrées au plus, des arguments de 2 000 caractères au plus et un résumé de 500 caractères au plus. Le titre vient du premier message, sans appel LLM.

**Rétention.** Une conversation inactive est purgée après N jours. Le défaut plateforme est `ai_conversation_retention_days` dans `system_settings` (D72, 180 jours). Une org peut seulement le réduire (`organizations.ai_retention_days`) : effective = min(org, plateforme). Une purge horaire tourne sur un seul pod. Refus : `ai-retention-forbidden`, `ai-retention-above-platform` + `args.max`.

**Audit.** Le stream O2 `ai_audit` reçoit un événement par tour : org, utilisateur, conversation, fournisseur, modèle, tokens, noms d'outils et résultat, ressources écrites, latence. Il ne reçoit jamais le texte ni les arguments d'outils. O2 n'efface pas un enregistrement seul, donc le contenu reste en base relationnelle.

Le contenu part chez le fournisseur de l'org. Le drawer et la fiche `assistant` le disent.

| Route | Effet |
|---|---|
| `GET /api/v1/ai/conversations` | mes conversations dans l'org, paginées (D14) |
| `POST /api/v1/ai/conversations` | nouvelle conversation, `title` et `frozen_at` facultatifs |
| `GET /api/v1/ai/conversations/{id}` | messages (reprise), `pending` pendant un tour (D1072) |
| `PATCH /api/v1/ai/conversations/{id}` | renommer |
| `DELETE /api/v1/ai/conversations/{id}` | effacer |
| `DELETE /api/v1/ai/conversations` | effacer toutes mes conversations de l'org |
| `GET /api/v1/ai/conversations/export` | export JSON |
| `POST /api/v1/ai/conversations/{id}/messages` | `{content, page, language, confirm?, skill_id?}` → `{answer, tool_trace}` |

Lire, effacer et exporter restent permis kill-switch coupé.

### 9.5 Exigences

1. Le LLM doit exécuter seulement les outils du registre fermé (`tools::dispatch`).
2. Aucun outil ne doit envoyer de commande device, OTA ou flash, ni écrire un contrôle ou une mémoire Valkey (D123, D143).
3. Aucun outil ne doit déployer, arrêter ou supprimer (D143).
4. `update_flow` doit refuser un flow déployé avec `ai-flow-running`, vérifié sous le verrou d'écriture.
5. Un widget couplé doit refuser retrait, re-liaison, changement de spec et renommage tant que ses flows tournent (D144).
6. Toute écriture doit porter la version lue (`expected_version`, ou `expected_updated_at` pour les templates). Un conflit rend 409.
7. Un refus d'outil doit porter un code machine + `args`, avec la clé `err-<code>` dans les deux `.ftl`.
8. Une sortie d'outil ne doit contenir ni secret ni identifiant (R4, R16).
9. Une conversation doit être visible de son auteur seulement, dans son org (D145).
10. L'audit O2 ne doit contenir aucun contenu de message ni d'outil.
11. Le LLM doit être un fournisseur de l'org (D119). Seul un déploiement géré peut fournir des modèles, désactivés par défaut (D565).
12. Un tour contaminé doit retenir ses écritures jusqu'à la confirmation humaine (SEC-71).
13. Chaque outil, nœud et route de premier niveau doit avoir sa doc ou sa fiche (§9.1).

## 10. Résiduels acceptés

- **Dashboards.** Le couplage d'un widget dépend des versions déployées d'autres flows. Aucun verrou commun ne sérialise un deploy et une sauvegarde de dashboard. La fenêtre dure de l'ordre de la milliseconde, et le 409 protège la version du dashboard. Le deploy reste un geste humain sur un layout visible. Un verrou commun n'est pas justifié (`security.md` §7).
- **Traces anciennes.** Les traces stockées sans clé `ai-trace-*` s'affichent verbatim.

## 11. Assistant vocal (proposé)

L'assistant vocal permet de parler à l'assistant et d'entendre sa réponse. Il s'adresse à tout membre qui a l'assistant. Il réutilise la chaîne audio locale de `media.md` : VAD, transcription et registre des modèles. Il ajoute deux pièces : la synthèse vocale et une boucle de conversation en temps réel. Tout tourne dans le déploiement PneX, sur CPU d'abord, sans serveur ni service cloud extérieur. Le seul appel sortant reste le LLM de l'org (D119, D565).

### 11.1 Concepts

- **Session vocale** : une connexion WebSocket entre le panneau de l'assistant et le serveur, ouverte pendant une conversation à l'oral. Elle porte l'audio dans les deux sens.
- **Tour de parole** : un énoncé de l'utilisateur, puis la réponse parlée de l'assistant. Un tour de parole contient un tour d'agent (§2.1).
- **Fin de parole** : le moment où le serveur juge que l'utilisateur a fini son énoncé. La VAD le détecte après un silence.
- **Interruption** : l'utilisateur parle pendant la réponse parlée. Le serveur arrête la synthèse et le client coupe la lecture.
- **Modèle TTS** : un modèle de synthèse vocale du registre (`ml_models`, tâche `tts`). Il transforme du texte en audio.
- **Runtime TTS** : le code Rust qui charge un modèle TTS et produit l'audio. Le runtime et le modèle sont deux pièces distinctes.
- **Voix** : un modèle TTS d'une langue et d'un locuteur. Piper livre une voix par fichier `.onnx`, avec son fichier de config JSON.

```mermaid
classDiagram
  Conversation "1" --> "0..*" SessionVocale
  SessionVocale "1" --> "0..*" TourDeParole
  TourDeParole "1" --> "1" TourDAgent
  SessionVocale ..> ModèleASR : transcrit avec
  SessionVocale ..> ModèleVAD : découpe avec
  SessionVocale ..> ModèleTTS : parle avec
  ModèleTTS ..> RuntimeTTS : chargé par
```

### 11.2 Fonctionnement

#### 11.2.1 Ce qui existe déjà

| Pièce | Où | État |
|---|---|---|
| Transcription (ASR) | `crates/pnex-asr`, processus `pnex-asr` chauds (`services/media_ingest/asr`) | livrée, sherpa-onnx CPU ou whisper.cpp Vulkan |
| VAD Silero | `pnex-asr`, tâche `vad` | livrée |
| Registre des modèles audio | `ml_models`, check `check_asr_model` (`media.md` D167) | livré, tâches `asr`, `vad`, `diarization_segmentation`, `speaker_embedding` |
| Assistant IA | `services/ai`, `components/assistant.rs` | livré, texte seulement |
| Synthèse vocale | — | absente |
| Micro du navigateur vers l'assistant | — | absent |
| Boucle temps réel | — | absente. La transcription travaille aujourd'hui par segments, pour l'ingestion |

#### 11.2.2 Tour de parole

```mermaid
sequenceDiagram
  participant N as Panneau (navigateur)
  participant S as Session vocale
  participant V as VAD + ASR (pnex-asr)
  participant A as Tour d'agent
  participant T as TTS (pnex-asr)
  N->>S: trames audio du micro (PCM 16 kHz)
  S->>V: trames
  V-->>S: texte partiel, puis fin de parole
  S->>A: texte final
  A-->>S: réponse, phrase par phrase
  S->>T: une phrase
  T-->>S: audio de la phrase
  S-->>N: audio, lu au fil de l'eau
```

La session envoie la réponse à la synthèse phrase par phrase. La première phrase part dès qu'elle est complète. Ainsi, le premier son ne doit pas attendre la fin de la réponse.

Le texte de l'utilisateur et la réponse s'écrivent dans la conversation, comme un tour au clavier (D145). L'audio n'est pas gardé.

#### 11.2.3 États d'une session

```mermaid
stateDiagram-v2
  [*] --> Écoute
  Écoute --> Réflexion : fin de parole
  Réflexion --> Parole : première phrase synthétisée
  Parole --> Écoute : fin de la réponse
  Parole --> Écoute : interruption
  Réflexion --> Écoute : interruption
  Écoute --> [*] : fermeture
```

Pendant `Parole`, la VAD continue d'écouter le micro. Si elle détecte de la parole pendant au moins 300 ms, la session passe en interruption :

- le serveur arrête la synthèse en cours et vide sa file de phrases,
- le client coupe la lecture tout de suite,
- la conversation garde seulement le texte déjà prononcé.

L'annulation d'écho du navigateur (`echoCancellation` de `getUserMedia`) empêche l'assistant de s'interrompre avec sa propre voix.

### 11.3 Choix du modèle TTS

#### 11.3.1 Mesures publiées

Ces chiffres viennent de mesures publiques. Ils ne sont pas encore mesurés sur le matériel de PneX. RTF < 1 = plus rapide que le temps réel.

| Modèle | Matériel | Résultat |
|---|---|---|
| Piper (VITS) | 2 cœurs ARM | plus de 8 × le temps réel |
| Kokoro-82M | 2 cœurs ARM | environ 0,9 × le temps réel : trop lent pour une conversation |
| Kokoro-82M | GPU RTX 3090 | RTF 0,03, environ 33 × le temps réel |
| Pocket TTS (Kyutai) | 2 cœurs MacBook Air M4 | environ 200 ms avant le premier son, environ 6 × le temps réel |

Source du banc CPU : [Kokoro, Supertonic, Pocket TTS sur CPU](https://heyneo.com/blog/kokoro-supertonic-inflect-nano-pocket-tts-cpu-benchmark).

#### 11.3.2 Choix

- **Piper par défaut.** C'est le plus rapide sur CPU, serveur de référence compris. Il a des voix françaises. sherpa-onnx lit ses voix directement. PneX a déjà sherpa-onnx (`pnex-asr`, feature `sherpa`).
- **Pocket TTS en option.** La voix est plus naturelle, sur un CPU plus fort. Son format n'est peut-être pas ONNX. Il peut alors passer par Candle, la bibliothèque Rust de Kyutai.
- **Kokoro sur GPU seulement.** Sur un petit CPU, il est trop lent.

Les deux modèles vivent dans le registre. Chaque org choisit son modèle TTS, comme son profil ASR.

**Attention :** n'embarquez pas le code du projet Piper lui-même. Sa suite active (`piper1-gpl`) est sous GPL-3.0. Utilisez seulement les fichiers de voix avec le runtime sherpa-onnx (Apache-2.0). Vérifiez la licence de chaque voix : la licence SPDX est obligatoire au registre.

#### 11.3.3 Runtime

Le runtime TTS tourne dans la famille de processus `pnex-asr`, comme la transcription. Il hérite donc du cache des modèles, du confinement (`PNEX_ASR_SANDBOX`) et de la borne mémoire. Aucun serveur extérieur n'est nécessaire.

Le processus reste chaud : le modèle se charge une fois, pas à chaque phrase.

### 11.4 Références open source

Ces projets servent de modèle pour la logique des tours de parole. PneX ne les intègre pas.

| Projet | Langage | Intérêt |
|---|---|---|
| Unmute (Kyutai) | serveurs STT et TTS en Rust (Candle) | streaming autour d'un LLM texte, gestion des interruptions. Référence principale |
| Moshi (Kyutai) | Rust (Candle) et Python | conversation full-duplex. Plus lourd, demande un GPU |
| sherpa-onnx | C++, bindings Rust | TTS (Piper, Kokoro), VAD, ASR. Déjà dans PneX |
| Pipecat, LiveKit Agents | Python | détection de tour de parole et interruption : à lire, pas à intégrer (D553) |
| Home Assistant, protocole Wyoming | Python | assistant vocal local et simple |

### 11.5 Exigences

1. L'assistant vocal doit tourner sans service cloud. Le seul appel sortant est le LLM de l'org (D119, D565).
2. La synthèse et la transcription doivent tourner sur CPU. Le GPU est une option.
3. Le runtime TTS doit être en Rust ou dans une bibliothèque native liée à Rust. Aucun processus Python (D553).
4. Le modèle TTS doit venir du registre `ml_models`, avec une licence SPDX.
5. Un modèle TTS doit passer un check au tag : chargement, `load_ms`, RTF et délai avant le premier son.
6. Le premier son doit partir avant la fin de la réponse du LLM.
7. Une interruption doit couper la lecture en moins de 300 ms après la détection.
8. Le serveur ne doit garder aucun audio d'une session vocale. Il garde seulement le texte, dans la conversation.
9. Un tour de parole doit respecter les règles d'un tour d'agent : registre fermé d'outils, IAM, tour contaminé (§9.5).
10. Une session vocale doit tourner sur le serveur de référence (`runtime.md`) avec Piper.

### 11.6 Décisions

D1120, D1121 et D1122 (§9.0).

### 11.7 Interfaces

Formes proposées, pas encore codées.

| Élément | Forme |
|---|---|
| Session vocale | `GET /api/v1/ai/conversations/{id}/voice` (upgrade WebSocket), membre |
| Trames montantes | binaire : PCM 16 bits, 16 kHz, mono |
| Trames descendantes | binaire : audio synthétisé. Texte JSON : `{"event": "partial" \| "final" \| "speaking" \| "interrupted" \| "done", ...}` |
| Registre | `ml_models.task = "tts"`, constante `pnex_asr::protocol::TASK_TTS` |
| Réglage de l'org | modèle TTS par défaut et voix, à côté du profil ASR |

| Variable | Rôle | Défaut |
|---|---|---|
| `PNEX_TTS_THREADS` | threads du runtime TTS | `2` |

Codes d'erreur prévus : `voice-no-tts-model`, `voice-no-asr-model`, `voice-session-busy`.

### 11.8 Reste à faire

- **Conflit avec D1072.** Le suivi d'un tour d'agent se fait par lecture de `pending`, sans SSE. La voix demande la réponse du LLM phrase par phrase. Shan décide : streaming du LLM dans la session vocale, ou découpage de la réponse complète.
- **Latence du tour d'agent.** Un tour peut faire 6 appels LLM. À l'oral, l'attente peut être longue. Shan décide : moins d'appels pour un tour de parole, ou une phrase d'attente parlée.
- Vérifier que Pocket TTS parle bien français, et sa licence.
- Vérifier s'il existe un export ONNX de Pocket TTS. Sinon, chiffrer l'ajout de Candle à `pnex-asr`.
- Mesurer Piper et Pocket TTS sur le serveur de référence, avec le check du registre.
- Choisir les voix françaises Piper par défaut, avec leur licence.
- Choisir le transport audio : PCM brut ou Opus. L'Opus réduit le débit mais ajoute un codec.
- Fixer le seuil d'interruption (300 ms) par mesure réelle, pas par conversation synthétique (`media.md` §3.6).
- Transcription en streaming : la transcription actuelle travaille par segments. Vérifier qu'un modèle du registre donne des résultats partiels assez vite.
