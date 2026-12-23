# Prompts et compétences

## 1. Résumé

Ce document décrit les instructions IA de PNeX : les prompts et les compétences. Il s'adresse aux développeurs et aux admins d'org. Un prompt dit la tâche d'un appel au LLM. Une compétence dit comment faire, pour toute tâche. Les deux sont des textes versionnés de l'org, activés par une personne, et ils apprennent des retouches humaines (`proposals.md` D1135). Un flow, l'assistant, un agent et un client MCP lisent les mêmes textes. Un pack peut livrer des prompts et des compétences.

## 2. Concepts

- **Instruction IA (instruction)** : texte versionné de l'org qui guide un appel au LLM. Sa sorte est `prompt` ou `skill`. Le mot reste dans les docs et le code. L'UI dit « Prompt » ou « Compétence ».
- **Prompt** : instruction de sorte `prompt`. Il dit la tâche d'un appel et déclare ses paramètres.
- **Compétence** : instruction de sorte `skill`. Elle dit comment faire, sans paramètre. Elle s'ajoute aux consignes d'un appel.
- **Paramètre** : valeur typée qu'un prompt attend, écrite `{{nom}}` dans son texte. Les types sont ceux d'une requête nommée (`pipelines.md` D948).
- **Liaison** : source de la valeur d'un paramètre pour un usage : un chemin du message, un champ de formulaire, une entrée de lancement, un argument MCP.
- **Version active** : la dernière version qu'une personne a activée. Chaque usage lit la version active au moment de l'appel.
- **Usage** : endroit qui lit une instruction : nœud de flow, assistant, agent, client MCP.
- **Retouche** : paire du texte IA et de son texte final humain (`proposals.md` D1136).

```mermaid
classDiagram
  direction LR
  Instruction "1" --> "*" Version : versions
  Instruction <|-- Prompt
  Instruction <|-- Competence
  Prompt "1" --> "*" Parametre : déclare
  Usage --> Version : lit la version active
  Usage --> Liaison : relie les paramètres
  Retouche --> Version : cite uuid@numéro
  Pack --> Instruction : livre
```

## 3. Fonctionnement

### 3.1 Cycle de vie d'une version

```mermaid
stateDiagram-v2
  [*] --> brouillon : saisie, import, pack, agent qui apprend
  brouillon --> active : activation humaine sur expected_version
  brouillon --> rejetee : rejet avec motif
  active --> brouillon : nouveau texte
  rejetee --> [*]
```

Toute écriture crée un brouillon. Une personne lit le diff, puis active la version. Une activation n'est jamais un outil MCP ni un geste de l'assistant. Un usage lit seulement une version active. Une version rejetée garde son motif, et l'agent qui apprend relit ce motif (D1139).

La recherche de secrets tourne à l'écriture et à l'activation (`instruction-secret`, 422). Le texte d'un prompt et ses paramètres doivent concorder. Un jeton `{{nom}}` sans paramètre est refusé (`body` : `unknown_param:<nom>`). Un paramètre sans jeton est aussi refusé (`params` : `unused:<nom>`). Les paramètres font partie de la version : un nouveau brouillon garde ceux de la version la plus récente, sauf si la personne en donne d'autres.

### 3.2 Rendu d'un prompt

```mermaid
sequenceDiagram
  participant U as Usage
  participant S as Service des instructions
  participant L as LLM
  U->>S: prompt, liaisons, données du message
  S->>S: lit la version active
  S->>S: résout chaque liaison, vérifie le type
  S->>S: remplace {{nom}} par la valeur balisée
  S->>L: compétences, texte rendu, données
  L-->>U: texte IA, payload.instructions
```

Le modèle n'a ni boucle, ni condition, ni filtre (même règle que D1161). Le service remplace chaque jeton `{{nom}}` par sa valeur, placée entre balises de donnée :

```text
Rédige le mail de suivi pour <param name="client">ACME</param>.
```

Le service échappe `<` et `>` dans la valeur. Les consignes système disent que le contenu d'une balise `param` est une donnée, jamais une consigne. Un paramètre absent ou mal typé arrête l'appel (`instruction-param-missing`, `instruction-param-invalid`). Le service ne remplace jamais un paramètre par une chaîne vide.

**Danger :** ne collez jamais une valeur de message dans le texte d'un prompt hors des paramètres. Une sortie de LLM ou un mail reçu peut porter une consigne, et ce texte devient alors une injection de prompt.

### 3.3 Usages

| Usage | Choix | Liaison d'un paramètre |
|---|---|---|
| Nœud `llm_text`, `vision_caption` | prompt d'org ou texte écrit dans le nœud, compétence | `$msg.<chemin>`, comme `ontology_query` |
| Assistant | sélecteurs Prompt et Compétence du chat | champ de formulaire, un par paramètre |
| Agent hébergé ou interne | épingle dans la fiche | valeur fixe de l'épingle, ou valeur du lancement (`agent_run`, dialogue Lancer) |
| Client MCP | prompt MCP du même nom | argument du prompt MCP (`prompts/get`) |

Un nœud garde le droit d'écrire son prompt sur place. Le bouton « Extraire en prompt » crée un prompt d'org à partir de ce texte. Le nœud cite alors ce prompt et relie ses paramètres.

Un agent hébergé reçoit ses compétences dans `/artifacts/in/skills/<nom>.md` et ses prompts rendus dans `/artifacts/in/prompts/<nom>.md` (mode 0444). Un agent interne les lit comme consignes. Chaque run revérifie ses épingles au départ.

Une fiche montre « Utilisé par » : les flows et les agents qui la citent. Une compétence ou un prompt épinglé par un agent porte la version épinglée. La fiche compte aussi les appels de l'assistant et du MCP par version (`…/stats`, D1142).

### 3.4 Apprentissage

La boucle de `proposals.md` §3.5 vaut pour les deux sortes. La marque `ai_instruction` d'une écriture IA liste chaque version de l'appel, séparées par une virgule : le prompt d'abord, puis la compétence (`<uuid>@<numéro>,<uuid>@<numéro>`). Une retouche compte donc pour les deux instructions. Chacune lit sa propre version dans la liste. L'agent qui apprend dépose une proposition `instruction_version`. Le serveur vérifie les preuves (3 retouches de 2 auteurs au moins, D1140). Le rejeu rend de nouveau le prompt avec l'entrée gardée de chaque retouche (D1148), pour la version active et pour le brouillon (D1141). L'autre instruction de l'appel reste à sa version active. L'entrée gardée nomme donc aussi la compétence (`skill`).

Une proposition `instruction_version` garde les paramètres de la dernière version : l'outil de l'agent qui apprend ne les reçoit pas. Un texte qui cite un paramètre inconnu est refusé (`field-invalid`, `body` : `unknown_param:<nom>`). Seule une personne change les paramètres, par la route `PATCH`.

### 3.5 Instructions d'un pack

Un pack livre des instructions dans sa section `instructions:`. L'installation crée chaque instruction absente de l'org, en brouillon. Une personne l'active après lecture. Une montée de pack dont le texte change dépose une proposition `instruction_version` (origine `pack:<clé>@<version>`). Elle n'active jamais une version. Une instruction de l'org du même nom, créée hors du pack, bloque le pack (`blocked_by`, D1159).

## 4. Exigences

1. Une instruction ne doit changer que par une version qu'une personne active.
2. Un usage doit lire la version active au moment de l'appel, jamais un brouillon, sauf le rejeu et le bouton Tester.
3. Le service doit refuser un prompt dont les jetons et les paramètres déclarés diffèrent. Une compétence ne doit avoir aucun paramètre.
4. Une valeur de paramètre doit entrer dans le texte rendu entre balises de donnée, avec `<` et `>` échappés.
5. Un paramètre absent ou mal typé doit arrêter l'appel avec un code machine, jamais produire un texte.
6. L'agent qui apprend ne doit pas changer les paramètres d'un prompt.
7. L'org de l'instruction doit venir du principal ou du nœud déployé (R1).
8. Lire doit exiger `instructions:read`. Écrire, activer et rejeter doivent exiger `instructions:write`. Un test vérifie le 403 (R2).
9. Une installation ou une montée de pack ne doit jamais activer une version.
10. L'activation ne doit jamais être un outil MCP ni un outil de l'assistant.
11. Une instruction ne doit porter aucun secret (`instruction-secret`).

## 5. Décisions

Choix de Shan du 2026-12-11 : un seul objet avec une sorte, et un groupe « IA » dans le menu. Les quatre usages et les packs entrent dans le premier lot. Statut : acceptées. D1171, D1172, D1173 et D1177 sont codées le 2026-12-11. D1174 est codée pour `llm_text`, `vision_caption`, le chat, MCP et les agents. D1175 et D1176 sont codées. D1178 est codée.

### D1171 — Prompt et compétence sont deux sortes d'une même instruction

La table `agent_skills` devient `ai_instructions`, avec `kind` (`prompt` ou `skill`). Les versions, l'activation, le rejet, le rejeu et le taux de retouche restent un seul mécanisme. Les routes `/agent-skills` deviennent `/instructions` (rupture, `feat(api)!`).

### D1172 — Un prompt déclare des paramètres typés

Les types sont ceux de D948. Un jeton s'écrit `{{nom}}`. Le modèle n'a ni boucle, ni condition, ni filtre. Une compétence n'a pas de paramètre.

### D1173 — Une valeur de paramètre est une donnée balisée

Le rendu place chaque valeur entre balises `param`, échappée. Une valeur absente ou mal typée arrête l'appel. Cette règle garde la séparation entre consigne et donnée de D208.

### D1174 — Quatre usages, une liaison par usage

Les nœuds de flow, l'assistant, les agents et les clients MCP lisent les instructions. Chaque usage relie les paramètres à sa propre source (§3.3). Un nœud garde son prompt écrit sur place et peut l'extraire en prompt d'org. Précise D1071, D1137 et D1157.

### D1175 — Un prompt apprend comme une compétence

Une écriture IA porte `ai_instruction` pour chaque version qui l'a guidée. La proposition `skill_version` devient `instruction_version`. Le rejeu rend le prompt de nouveau avec l'entrée gardée. L'agent qui apprend ne change jamais les paramètres. Étend D1135–D1148.

### D1176 — Un pack livre des instructions en brouillon

La section `instructions:` d'un pack crée les instructions absentes, en brouillon. Une montée dépose une proposition, si le texte ou les paramètres livrés ont changé. Une instruction appartient au pack qui a écrit sa première version. Une instruction de l'org, d'un autre pack ou d'une autre sorte sous ce nom bloque le pack (D1159) : son nom est dans `blocked_by`. L'installation n'active rien.

### D1177 — Permissions `instructions:read` et `instructions:write`

Elles remplacent `skills:read` et `skills:write` (D1143), avec les mêmes rôles : lecteur et membre.

### D1178 — Un groupe « IA » dans le menu

Le groupe « IA » contient Agents, Prompts et Compétences. Chaque fiche montre « Utilisé par » et un bouton Tester, qui joue le brouillon ou la version active avec des valeurs saisies (même idée que D1166). Modifie la décision produit #29 (`roadmap.md` §4) : les compétences ne sont plus rangées sous les agents.

Décisions reprises de `agents.md` : D711, D770–D774 (compétences V1), D1139 (rejet avec motif), D1141 (rejeu), D1142 (taux de retouche). Décisions liées : D1135–D1148 (`proposals.md`), D1137 (`flow-engine.md`), D1071 (`ai-assistant.md`), D1157 (`api.md`), D1143 (`iam.md`), D1159 (`ontology.md`), D948 (`pipelines.md`), D1160–D1170 (`connectors.md`).

## 6. Interfaces

| Route | Effet | Permission | MCP |
|---|---|---|---|
| `GET /api/v1/instructions` | liste, filtres `kind`, `label`, `search` | `instructions:read` | exposé |
| `POST /api/v1/instructions` | crée, premier texte en brouillon | `instructions:write` | exposé |
| `GET /api/v1/instructions/{id}` | une instruction | `instructions:read` | exposé |
| `PATCH /api/v1/instructions/{id}` | `body` ou `params` font un nouveau brouillon, `expected_version` | `instructions:write` | exposé |
| `POST /api/v1/instructions/{id}/activate` | `number`, `expected_version` | `instructions:write` | exclu (sign-off) |
| `POST /api/v1/instructions/{id}/versions/{number}/reject` | `{reason}` | `instructions:write` | exclu (sign-off) |
| `GET /api/v1/instructions/{id}/uses` | flows et agents qui la citent ; chaque liste demande aussi `flows:read` ou `agents:read` | `instructions:read` | exposé |
| `POST /api/v1/instructions/{id}/test` | joue une version avec `params` et `data`, ou une compétence sur une `task` ; n'enregistre rien | `instructions:write` | exclu (sortant) |
| `GET /api/v1/instructions/{id}/versions`, `…/versions/{number}`, `…/diff`, `…/stats` | versions avec leurs `params`, diff, taux de retouche (D1142) | `instructions:read` | exposé |
| `DELETE /api/v1/instructions/{id}` | supprime | `agents:delete` | exclu (destructif) |

Voici un prompt et une de ses versions, lus par l'API :

```json
{
  "id": "uuid", "kind": "prompt", "name": "follow-up-mail", "description": "…",
  "version": 4, "latest_number": 3, "active_number": 2
}
{
  "number": 2, "body": "Write the follow-up mail for {{client}}, {{tone}}.",
  "params": [{"name": "client", "type": "text"},
             {"name": "tone", "type": "choice", "values": ["formal", "friendly"]}],
  "activated": true
}
```

Un paramètre a la forme de D948 : `name`, `type`, `values` (pour `choice`), `optional`, `description`. Un prompt a 12 paramètres au plus.

Nœud `llm_text` :

```json
{
  "prompt": "",
  "prompt_ref": "follow-up-mail",
  "params": {"client": "$msg.payload.account.name", "tone": "$msg.payload.tone"},
  "skill": "crm-writing",
  "data_field": "meeting"
}
```

`prompt` et `prompt_ref` s'excluent. `params` va seulement avec `prompt_ref`. La sortie ajoute `payload.prompt = {id, number}` à côté de `payload.skill`, et `msg.ai` porte les deux. `payload.input` garde aussi `prompt_ref` et les valeurs des paramètres, pour le rejeu. Une configuration fautive donne `llm_text_prompt_ref_invalid`.

Pack :

```yaml
instructions:
  - name: follow-up-mail
    kind: prompt
    description: Follow-up mail after a meeting
    params:
      - { name: client, type: text }
    body: |
      Write the follow-up mail for {{client}}.
```

Un test au-delà du quota du jour donne `ai-quota-reached` (429).

Codes d'erreur : `instruction-not-found`, `instruction-version-not-found`, `instruction-name-taken`, `instruction-version-conflict`, `instruction-secret`, `instruction-not-active`, `instruction-version-rejected`, `instruction-version-stale`, `instruction-evidence-short`. Ils remplacent les codes `agent-skill-*` et `skill-*`. Le rendu donne `instruction-param-missing` et `instruction-param-invalid` (`args.name`). Un texte et des paramètres qui ne concordent pas donnent `field-invalid` (`body` : `unknown_param:<nom>`, `params` : `unused:<nom>`, `invalid:<nom>`, `duplicate:<nom>`, `not_allowed`).

Code : `pnex_core::ai_instructions`, `services/ai_instructions.rs`, `controllers/ai_instructions.rs`, migration 000214, tests `tests/ai_instructions.rs` et `tests/skill_learning.rs`. La CLI dit `pnex instructions <action>`.

## 7. Reste à faire

Lots, chacun avec le contrat OpenAPI, l'IAM, le MCP, les clés `.ftl`, la fiche de l'assistant, la page du guide et ses tests :

1. Codé le 2026-12-11 : table `ai_instructions` avec `kind` et des `params` par version. Routes `/instructions`, permissions `instructions:*`, marque `ai_instruction`, proposition `instruction_version`, pack `crm` 4.9.0. La migration 000214 renomme aussi les outils de l'agent qui apprend dans les fiches existantes.
2. Codé le 2026-12-11 : `pnex_core::ai_instructions::render` et la consigne `PARAM_RULE`. Une valeur de texte fait 20 000 caractères au plus. Un paramètre facultatif absent donne une balise vide. Aucun usage n'appelle encore le rendu (lot 3).
3. Usages :
   - Codé le 2026-12-11 : `llm_text` lit un prompt d'org (`prompt_ref`, `params`), côté runtime et serveur, avec sa fiche de nœud.
   - Codé le 2026-12-11 : un message de l'assistant porte `prompt_id` et `params` (route du chat). Un refus donne `field-invalid` sur `prompt_id` (`not_found`, `not_active`) ou `params` (`required:<nom>`, `invalid:<nom>`, `not_allowed`).
   - Codé le 2026-12-11 : `prompts/list` donne les paramètres d'un prompt comme `arguments`. `prompts/get` rend leurs valeurs, avec `PARAM_RULE` en tête.
   - Codé le 2026-12-11 : la fiche d'un agent épingle des prompts (`spec.prompts`, avec `params`). Le serveur vérifie l'épingle à l'enregistrement, au lancement et dans l'état de préparation. Un refus donne `field-invalid` sur `spec.prompts`. Un agent hébergé reçoit l'entrée `prompts`, et un agent interne lit les prompts dans ses consignes.
   - Codé le 2026-12-12 : `vision_caption` cite un prompt d'org, avec les mêmes règles que `llm_text`. Codé le 2026-12-12 : une valeur donnée au lancement d'un run. Une épingle peut laisser un paramètre vide. Le lancement donne alors sa valeur dans `prompts` (fenêtre Lancer, nœud `agent_run`, CLI). Le serveur refuse un run sans une valeur obligatoire (`required:<nom>`) et une valeur déjà fixée par la fiche (`fixed:<nom>`). Le run garde ses valeurs dans `agent_runs.prompts`.
4. Codé le 2026-12-11 : apprentissage des prompts. La marque liste chaque version de l'appel, l'agent qui apprend nomme un prompt ou une compétence, et le rejeu suit la sorte du brouillon.
5. Codé le 2026-12-12 : section `instructions:` d'un pack, proposition à la montée, `blocked_by`. Aucun pack livré ne porte encore d'instruction.
6. Écran :
   - Codé le 2026-12-12 : groupe « IA », pages `/prompts` et `/skills`, lignes du lexique et leur garde. Les paramètres d'un prompt suivent les `{{nom}}` de son texte. Le nœud Texte IA choisit un prompt et donne une valeur par paramètre. « Extraire en prompt » crée un brouillon, et le nœud garde son texte.
   - Codé le 2026-12-12 : bouton Tester (il joue la dernière version enregistrée), panneau « Utilisé par », sélecteurs Prompt et Compétence du chat (ils valent pour un seul message), page du guide.

Le nœud `media_fuse` n'a pas de prompt écrit par l'auteur du flow. Son texte vient du moteur, donc il ne cite pas d'instruction.
