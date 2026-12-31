# Agents : runs, environnements, règles de navigation, porte de validation

## 1. Résumé

Ce document décrit les agents de PNeX et tout ce qui les exécute. Il s'adresse aux développeurs et aux admins d'org. Un agent est une identité de l'org qui mène une tâche : un run. Chaque run a le même état, le même journal, les mêmes entrées et sorties, quel que soit son moteur. Quatre moteurs existent : un bac à sable chez un runner, une boucle LLM dans le backend, le navigateur du serveur et l'extension Chrome. PNeX garde le contrôle : droits, budget, journal, arrêt, et une porte de validation sur les écritures.

## 2. Concepts

- **Agent** : identité de l'org (compte de service IAM) et sa fiche versionnée (`agents`, `agent_versions`). Il n'ouvre ni l'UI ni les routes `User`.
- **Niveau** : endroit où tourne la boucle d'un agent. `hosted` (bac à sable) ou `internal` (backend). Voir `AgentLevel`.
- **Fiche** : réglages d'un agent (`AgentSpec`) : environnement, commande, variables, entrées, sorties, dépôts, services, caches, fournisseur LLM, compétences, outils, porte.
- **Run** : une exécution, du lancement à la fin. C'est l'unité de journal, de budget et de nettoyage (`agent_runs` + `runner_jobs`).
- **Moteur** : genre du job d'un run : `sandbox`, `internal_llm`, `server_browser`, `extension`.
- **Runner** : processus installé chez l'exploitant, dans un namespace Kubernetes ou sur un hôte. Il prend des jobs en sortant et crée un bac par job.
- **Bac à sable (bac)** : pod durci ou micro-VM d'un seul run, détruit à la fin.
- **Environnement** : Dockerfile versionné en base, construit en image par BuildKit, épinglé par digest. Un build **actif** sert aux runs.
- **Harnais** : agent de code qui mène la boucle dans le bac (choix de l'org, D750).
- **Passerelle LLM** : seul point d'appel des modèles pour un bac. Elle compte, borne et trace.
- **Token de run** : jeton `pnagr_…` frappé au claim, valable tant que le job tourne.
- **Artefact** : fichier ou dossier déclaré en entrée ou en sortie d'un run, transporté par PNeX.
- **Chaîne** : suite de runs d'un même sujet, avec un budget et un sujet tenu.
- **Compétence** : texte versionné que l'agent lit à chaque run.
- **Règle de navigation (règle)** : YAML qui décrit un parcours de site web (`pnex_core::site_recipe`). Le code dit `recipe`.
- **Passage** : run d'une règle.
- **Porte de validation (porte)** : mode qui dit qui décide chaque écriture d'un agent interne.
- **Validateur** : agent interne qui accepte ou refuse les demandes d'un autre agent.
- **Session de site** : état de connexion d'un site (cookies et stockage local), gardé au coffre (§3.20).
- **Relais humain** : pause d'un passage pendant que son lanceur agit lui-même dans le navigateur du serveur (§3.20).
- **Passage connecté** : passage d'une règle qui porte une session de site (§3.20).

```mermaid
classDiagram
  direction LR
  Agent "1" --> "*" Version : fiche versionnée
  Agent --> CompteService : est
  Run --> Version : fige
  Run --> Job : runner_jobs
  Job --> Moteur : kind
  Run --> Environnement : build actif
  Run --> Chaine : appartient à
  Run --> Artefact : lit, produit
  Version --> Competence : épingle
  Environnement --> Build : versions construites
  Build --> Registre : digest
  Runner --> Job : claim
  Regle --> Run : passage
  Run --> Proposition : écritures internes
```

## 3. Fonctionnement

### 3.1 Run unifié et moteurs (D780–D786)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  h[humain] --> run[run]
  f[flow : nœud agent_run] --> run
  a[assistant] --> run
  run --> sb[sandbox : bac chez un runner]
  run --> il[internal_llm : boucle du backend]
  run --> sbw[server_browser : navigateur du serveur]
  run --> ext[extension : navigateur d'un membre]
  sb --> j[(runner_jobs + agent_runs)]
  il --> j
  sbw --> j
  ext --> j
```

Chaque exécution est un run du même type. Seul le moteur change. La paire `runner_jobs` + `agent_runs` porte l'état, les dates et le plan. `GET /agent-runs` liste tous les moteurs, avec un filtre `engine`. Un passage de règle porte `rule` et `site` et s'ouvre dans le studio du site.

Seul `sandbox` est loué à un runner. `internal_llm` et `server_browser` tournent dans le backend. `extension` est loué à une extension navigateur par sa WebSocket.

Le LLM vient en dernier (D785). Une tâche qu'une règle sait faire passe par une règle, pour une question de coût.

Un seul nœud de flow lance des runs : `agent_run`, qui joue un agent ou une règle (D786). Il rend l'identifiant du run aussitôt. Le nœud `agent_run_finished` reçoit la fin du run.

### 3.2 Agent : identité, fiche, droits (D378, D379, D757, D761)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  auteur[auteur, agents:write] -->|crée| ag[agent]
  ag -->|est| sa[compte de service, viewer par défaut]
  lanceur[lanceur, agents:run] -->|lance depuis la fiche| run[run]
  ag --> run
  run -->|droits| inter[intersection agent ∩ lanceur]
  run -->|claim| tok[token de run]
```

Créer un agent crée une identité IAM de service dans l'org. L'agent naît `viewer`. Son rôle peut monter jusqu'à celui de son auteur, jamais au-dessus. L'identité apparaît dans les membres et dans l'audit. Supprimer l'agent révoque l'identité. Ses runs gardent leur trace.

Un agent ne prend pas de siège humain. Le plafond `subscription_tiers.max_agents` limite leur nombre par palier.

Un agent hébergé peut être enregistré sans environnement. Le contrôle des prérequis `GET /agents/{id}/readiness` dit ce qui manque à un run (D1119) :

| Contrôle | Pour | Tient quand |
|---|---|---|
| `review` | tous | la fiche en vigueur n'attend pas l'approbation d'une personne (D1066) |
| `skills` | tous | chaque compétence épinglée existe |
| `environment` | hébergé | la fiche nomme un environnement de l'org |
| `active_build` | hébergé | cet environnement a un build actif |
| `scan` | hébergé | la politique de scan ne refuse pas ce build (D748) |
| `runner` | hébergé | un runner de l'org est en ligne avec la capacité du run (D763) |
| `llm` | interne | un fournisseur LLM résout l'usage `agent` ou celui de la fiche |

Les contrôles viennent dans l'ordre où l'on règle les manques. Sans environnement, la liste s'arrête là : les autres contrôles hébergés le lisent. Les `args` donnent à l'UI ce qu'il faut pour agir sur place, par exemple le dernier build prêt à activer. La fenêtre « Lancer » montre la liste et active son bouton quand tout tient.

Un run part de la fiche. La demande peut resserrer la fiche, jamais l'élargir (400 `above_agent`). Le run agit sous l'identité de l'agent, avec l'intersection des droits de l'agent et du lanceur.

Les droits viennent de la fiche, jamais du contenu lu (D381). Un texte lu par l'agent ne peut ni élargir ses outils, ni lever une porte, ni prolonger un budget.

### 3.3 Runner et file des jobs

```mermaid
sequenceDiagram
  participant R as Runner
  participant P as PNeX
  R->>P: POST /runner/register (join token à usage unique)
  P-->>R: identité du runner
  loop poll sortant
    R->>P: POST /runner/jobs/claim (capacités)
    P-->>R: job + secrets du run
    R->>P: POST /runner/jobs/{id}/heartbeat
    R->>P: POST /runner/jobs/{id}/logs
    R->>P: POST /runner/jobs/{id}/finish
  end
  Note over P: bail expiré : job remis en file
```

Le runner suit le modèle d'un runner de CI. PNeX ne détient aucun kubeconfig ni accès à un hyperviseur (D386). Le runner tourne avec un compte de service limité à son namespace : pods, Secrets, `NetworkPolicy`, lecture de `pods/log`. Un runner sert un namespace, car il range son jeton dans le Secret `pnex-runner-token`.

Le runner annonce ses capacités (`sandbox:pod`, `sandbox:vm`, `builder:buildkit`…). Le serveur prend un job par `FOR UPDATE SKIP LOCKED`. Un bail et un heartbeat détectent un runner mort. Un job dont le bail expire repart en file.

Un arrêt humain passe le job en `stopped`. Le runner l'apprend au heartbeat suivant (409) et détruit le bac.

Kinds de job (`RunnerJobKind`) : `probe`, `environment_build`, `environment_scan`, `sandbox`, `server_browser`, `internal_llm`, `extension`.

Installation (D706, D764) :

| Cible | Installation | Unité d'un job |
|---|---|---|
| Kubernetes | chart `pnex-runner` de `pnex-deploy`, ou `deploy/runner/runner.yaml` sans Helm | pod |
| Hôte Linux | service systemd `deploy/runner/pnex-runner.service`, Podman rootless | conteneur (build et sonde seulement, D749) |
| Hôte Linux KVM | exécuteur `firecracker` du runner | micro-VM (D762) |

### 3.4 Environnements : build, registre, scan (D700–D704, D720, D728, D748)

```mermaid
stateDiagram-v2
  [*] --> version : Dockerfile enregistré
  version --> building : build lancé par un humain
  building --> ready : digest poussé
  building --> failed
  ready --> scanné : job environment_scan
  scanné --> actif : activation humaine
  actif --> scanné : nouveau scan quotidien
  actif --> [*] : autre build activé
```

Le Dockerfile et ses fichiers de contexte texte vivent en PostgreSQL, plafonnés à 1 Mo (D702). Il n'y a pas de connecteur git pour un Dockerfile. L'éditeur utilise la coquille et l'historique de versions communs (D221, D222). Un secret détecté à l'enregistrement est refusé (`environment-secret-in-dockerfile`).

Un agent ou l'assistant peut écrire un brouillon. Lancer le build et activer restent des gestes humains.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  v[(version en base)] --> b[pod BuildKit rootless]
  c[(cache S3 de l'org)] <--> b
  b --> reg[(registre OCI)]
  reg --> s[pod Trivy du runner]
  s --> sbom[(O2 : SBOM et scans)]
  s --> ont[(ontologie : software_supply)]
```

- **Build (D700, D701)** : un pod BuildKit rootless par build (`deploy/docker/image-builder.Dockerfile`, Wolfi). Il exige `seccomp` et AppArmor `Unconfined` et `allowPrivilegeEscalation`. Ce sont deux écarts à D387, propres au pod de build, avec un risque accepté. Les identifiants du build restent bornés à l'org.
- **Registre (D703)** : API Distribution v2 seule. Deux secrets distincts : écriture pour le pod de build, lecture pour le runner. Un bac ne peut jamais pousser. On exécute un digest, jamais un tag.
- **Image du builder** : le serveur exige une image épinglée `@sha256:`. Sinon le build répond 409 `environment-build-unavailable`.
- **Scan (D720)** : Trivy 0.69.3 du paquet Wolfi, épinglé, dans un pod du runner, jamais dans `pnex-server`. Scan au build, puis chaque jour sur le build actif. V1 relit l'image dans le registre.
- **Seuil (D748)** : une faille critique corrigeable est signalée par défaut. L'org peut choisir `refuse` (`environment-scan-refused`) et un seuil `critical`, `high` ou `none`.
- **SBOM (D728)** : document CycloneDX de Trivy dans le stream O2 `environment_sboms`, scans dans `environment_scan_events`. Objets `software_image`, `software_bom`, `software_component` (clé `purl`), `software_vulnerability` dans le pack `software_supply`. 20 000 composants par image au plus.
- **Isolation (D763)** : un environnement porte `isolation` (`pod` par défaut, `vm`). Un run `vm` attend un runner VM libre, il ne retombe jamais sur un pod.

**Attention :** Trivy a subi une compromission de sa chaîne de publication en mars 2026 (CVE-2026-33634). Utilisez seulement le paquet Wolfi épinglé, jamais un tag mobile ni une publication de l'éditeur.

### 3.5 Bac à sable : préparation et run (D705, D712, D714, D717, D731, D758)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  g[egress-gate] --> c[clone-i, jeton de lecture]
  c --> ai[artifacts-in, jeton pnart]
  ai --> ao[artifacts-out, sidecar]
  ao --> sv[service-nom, sidecar]
  sv --> st[setup, sans secret]
  st --> ag[agent, secrets du run]
  ag -.->|fin| ao
  ag -.->|fin| pu[push-i, jeton d'écriture]
```

Un pod existe le temps d'un run, jamais plus (D712). Les init containers préparent le pod avant l'agent. Chaque secret va à un seul conteneur :

| Conteneur | Reçoit | Fait |
|---|---|---|
| `egress-gate` | rien | attend que la `NetworkPolicy` s'applique (SEC-E4) |
| `clone-<i>` | jeton de lecture du dépôt | `git clone` de la ref. Le jeton ne reste ni dans `.git/config` ni dans le workspace |
| `artifacts-in` | jeton `pnart_` | télécharge les entrées, compare leur SHA-256, restaure les caches |
| `artifacts-out` | jeton `pnart_` | sidecar natif : envoie les sorties à la fin de l'agent |
| `service-<nom>` | mot de passe généré | service de test (Postgres, Valkey…) sur `localhost` (D717) |
| `setup` | variables non secrètes | commande de préparation (`npm ci`, `cargo fetch`…) |
| agent | secrets du run, token de run | le travail, dans le volume `workspace` |
| `push-<i>` | jeton d'écriture du dépôt | sidecar : pousse la branche à la fin (§3.10) |

`setup` exécute du code du dépôt. Il tourne donc sans secret et avant l'agent.

Secrets (D705) : la fiche liste chaque secret. Le runner crée un Secret Kubernetes propre au run. Le pod le lit par `secretKeyRef`. Le runner le détruit à la fin. L'agent peut lire ses secrets, donc il peut les divulguer. L'egress en liste blanche et la durée de vie le bornent.

Trois environnements ne se mélangent jamais : serveur (secrets de la plateforme), runner (son identité), bac (secrets du run). Aucun secret de la plateforme n'entre dans un bac (R6).

Dépôts et services (D758) : `repos: [{url, ref, path, secret_id?, push_secret_id?}]` en `https` seul, sans identifiant dans l'URL. `services: [{name, image, env, ready_command, data_paths}]`, image épinglée par digest. `@generated` devient un mot de passe frais, livré à l'agent en `<SERVICE>_<CLÉ>`. **Jamais de données de prod** dans ces services.

Egress (D731, D754) : le serveur résout au claim l'adresse de la passerelle et des forges. Le runner ajoute ses propres réponses DNS (`resolve_here`). Une `NetworkPolicy` ne connaît que des adresses : une destination nommée passe par ses plages publiées. Un proxy par nom viendra seulement sur un cas réel, comme composant du runner.

#### Micro-VM Firecracker (D749, D762, D763)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  oci[image par digest] --> disk[disque ext4, mkfs.ext4 -d]
  host[runner sur l'hôte] -->|clone, entrées, caches| disk
  disk --> b1[boot 1 : setup sans secret]
  b1 --> b2[boot 2 : agent sur disque neuf]
  b2 --> dbg[ext4-view : sorties et caches lus]
  dbg --> host
```

Une VM partagée n'exécute que des builds et des sondes : Podman rootless ne tient pas l'egress d'un conteneur sans root. Le bac sur VM passe par une micro-VM Firecracker, détruite à la fin du job.

- Le runner clone et tire entrées et caches côté hôte. Aucun jeton (clone, artefacts) n'entre dans la VM.
- L'agent repart d'un disque neuf de l'image. Seuls l'espace de travail et les caches reviennent. `setup` ne peut rien changer à ce qui tourne avec les secrets.
- Réseau : une tap et une /30 par VM, une table nftables par VM côté hôte (destinations du claim et résolveur seuls).
- Le runner lit la console série comme `pods/log`. Il lit les sorties par `ext4-view`, un lecteur ext4 en Rust, sans montage ni root, sans suivre les liens (SEC-E6).
- Un job détruit envoie encore ses sorties pendant `COLLECT_GRACE_SECS` (5 min), en tâche de fond.

L'hôte doit porter `firecracker`, `mkfs.ext4`, `nft`, `ip`, `git`, `curl`, `tar`. Le service du runner doit avoir `CAP_NET_ADMIN`, `/dev/kvm` et `/dev/net/tun`. Sans `CAP_NET_ADMIN`, il prend seulement des jobs sans réseau.

### 3.6 Passerelle LLM (D383–D385, D709, D710, D732)

```mermaid
sequenceDiagram
  participant H as Harnais (bac)
  participant G as Passerelle PNeX
  participant F as Fournisseur de l'org
  H->>G: POST /agent-gateway/v1/messages (token de run)
  G->>G: job en cours ? budget ? modèle de l'org
  G->>F: requête, clé du fournisseur
  F-->>G: réponse ou flux SSE
  G-->>H: réponse telle quelle
  G->>G: tokens comptés, empreintes vers O2
```

La clé du fournisseur n'entre jamais dans le bac (D385). Le bac reçoit le token de run sous les noms qu'un harnais standard attend :

| Variable | Valeur |
|---|---|
| `PNEX_GATEWAY_URL`, `ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL` | adresse de la passerelle, en clair |
| `PNEX_RUN_TOKEN`, `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` | token de run, par le Secret du run |

- **Fournisseur** : clé propre de l'agent (`provider_id`, D710), sinon l'usage `agent`, sinon le défaut de l'org. La passerelle remplace le `model` du harnais par celui de l'org.
- **Protocoles** : Anthropic et OpenAI-compatible, sans traduction. Un écart rend `agent-gateway-protocol-mismatch`.
- **Budget** : `llm_calls_max` par run (200 par défaut, 10 000 au plus) et compteur quotidien `llm-agent` par org (`settings.ai.agent_daily_calls`, 5 000). Ce budget ne touche ni l'assistant ni les flows (D384).
- **Journal (D709)** : un événement par appel dans le stream O2 `agent_llm_calls` : run, fournisseur, modèle, statut, tokens, latence, empreintes SHA-256 de la requête et de la réponse. Jamais le contenu. Une question à PNeX va dans `agent_tool_calls` (`code-map.md` §3.4).
- **Limites** : corps de 8 Mo au plus, client HTTP sous la garde d'egress R8, sans redirection.
- **Adresse** : `PNEX_AGENT_GATEWAY_URL`, sinon `https://$PNEX_PROD_HOST`. Sans elle, le job échoue au claim.

PNeX ne livre aucun harnais et n'en propose aucun par défaut (D750). L'org installe le sien dans son Dockerfile, sous sa propre licence.

### 3.7 Artefacts et caches (D729, D730, D744)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  up[dépôt d'une personne] --> s3[(S3 : org_id/agent-artifacts)]
  prev[sortie d'un run précédent] --> s3
  s3 -->|via PNeX, empreinte vérifiée| ain[artifacts-in]
  ain --> ag[agent : /artifacts/in/nom]
  ag --> aout[artifacts-out : /artifacts/out/nom]
  aout -->|via PNeX| s3
```

S3 est le seul stockage entre deux runs. Aucun volume n'est partagé, aucune donnée ne reste sur un nœud. Le bac n'a jamais d'accès S3 : PNeX transporte tout, ce qui garde le journal complet et le même code sur pod et sur VM.

- **Déclaration** : `inputs: [{name, artifact_id}]`, `outputs: [{name, required}]`, 16 de chaque au plus, noms `[a-z0-9-]`. Les chemins sont fixes : `/artifacts/in/<nom>`, `/artifacts/out/<nom>` (`PNEX_ARTIFACTS_IN`, `PNEX_ARTIFACTS_OUT`).
- **Jeton `pnart_…`** : frappé au claim, distinct du token de run. Il va seulement aux conteneurs de transfert. Il ouvre `GET /agent-transfer/inputs/{nom}` et `PUT …/outputs/{nom}` des noms déclarés, tant que le job tourne. Une sortie s'envoie une fois (409 ensuite).
- **Forme** : un fichier tel quel, un dossier en tar de ses seuls fichiers réguliers. Un lien symbolique est ignoré.
- **Fin** : une sortie non envoyée passe `missing`. Une sortie `required` absente fait échouer le run (`agent-run-output-missing`). Un dépassement refuse l'artefact entier (`agent-artifact-too-large`).
- **Lecture** : métadonnées avec `agents:read`. Contenu en pièce jointe, `nosniff`, avec `agent-artifacts:read` (Member). Un artefact peut contenir un secret.

Caches de dépendances (D730) : `caches: [{name, path, key_files}]`. La clé est le SHA-256 des fichiers de verrou, après le clone. `artifacts-in` restaure l'archive de la clé, sinon la dernière du même nom. Le collecteur sauvegarde, sauf si la clé existe déjà. Chemin `org_<id>/depcache/<env>/<nom>/<clé>`.

Cache des couches d'image : `org_<id>/buildcache/<environnement>/`, mode `max`. Le serveur demande à S3 (STS `AssumeRole`) des identifiants temporaires limités à ce préfixe. Seul le pod de build parle à S3. Sans STS ou sans `PNEX_BUILD_CACHE_ENDPOINT`, le build tourne sans cache.

**Danger :** un cache écrit par du code non fiable est relu par le run suivant. Gardez un cache par org et par environnement, jamais partagé entre orgs.

### 3.8 Journal d'un job (D719, D733, D759)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  c[conteneurs du pod] -->|pods/log en fin de job| r[runner : masque les secrets livrés]
  r -->|POST /runner/jobs/id/logs| p[PNeX : masque les formes d'identifiant]
  p --> o2[(O2 : runner_job_logs)]
  o2 -->|GET /agent-runs/id/logs| ui[UI, MCP]
```

Le runner lit le journal à la fin du job, quelle qu'elle soit, avant la destruction. Il lit chaque conteneur dans l'ordre où il a tourné. Bornes : 4 000 dernières lignes et 256 Kio par conteneur, 32 conteneurs, ligne coupée à 16 Kio.

Le masquage se fait deux fois. Le runner remplace chaque secret livré au claim. PNeX remplace ensuite toute forme d'identifiant connue (`pnagr_`, `ghp_`, `sk-`, `AKIA`…) et les blocs de clé privée.

L'envoi se fait au mieux : un échec n'empêche jamais le résultat du job. Après un arrêt humain, le serveur prend encore les logs pendant dix minutes. Sans O2, la lecture rend 503 `agent-run-logs-unavailable`. Les logs d'un build se lisent sur `GET /environments/{id}/builds/{build}/logs`.

### 3.9 Chaînes de runs et flows (D713, D716, D718, D765–D768)

Deux niveaux de boucle existent. **Dans** le run, le LLM décide. **Entre** les runs, un flow déployé par un humain décide de façon déterministe. Le nœud `agent_run` lance un run et rend son id. Le nœud `agent_run_finished` reçoit la fin d'un run. Aucun flow n'attend en mémoire.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  t[signalement] --> tri[run : tri, sans prod ni code]
  tri -->|bug reconnu| enq[run : enquête, logs en lecture]
  tri -->|autre| h[humain]
  enq -->|cause trouvée| cor[run : correction, branche]
  enq -->|incertain| h
  cor -->|tests verts| mr[demande de fusion]
  cor -->|chaîne épuisée| h
  mr --> rev[revue humaine]
  rev -->|commentaire| cor
```

Chaque étape a son environnement et sa fiche, au plus juste. L'agent qui lit un ticket écrit par un tiers ne touche ni à la prod ni au code. Les objets de l'ontologie servent de mémoire entre les étapes, pas le contexte LLM.

Règles d'une chaîne :

- Toute exécution lancée par un flow appartient à une chaîne.
- Bornes fixées à l'ouverture : `runs_max` (10), `llm_calls_max` (500, toutes exécutions), `rounds_max` (3 passages d'un même agent). Une borne atteinte refuse le départ (`agent-chain-exhausted`, `args.reason`). La chaîne reste active et un humain reprend.
- Une exécution à la fois par chaîne (`agent-chain-busy`, 409).
- Le sujet est une clé libre de 200 caractères, tenue par la chaîne active (index unique partiel). Un départ sur un sujet tenu ne lance rien : le nœud répond `joined`, la route HTTP rend 409 `agent-subject-taken` avec `args.chain_id`.
- Un humain libère le sujet par `POST /agent-chains/{id}/close` (`agents:stop`).

Entrées d'une exécution lancée par un flow : `inputs` lit un id d'artifact dans le message. `texts` lit un texte du message (64 Kio au plus), par exemple la description d'un ticket. Le serveur garde ce texte comme artifact d'entrée, écrit au nom de la personne qui a déployé le flow (D1052). Dans l'autre sens, le message de fin d'exécution donne `texts` : le texte de chaque sortie UTF-8 de 64 Kio au plus. Un flow peut ainsi poster le rapport ou les questions d'un agent sans lire l'artifact (D1053). Le message donne aussi `merge_requests` : l'URL de chaque demande de fusion ouverte par l'exécution. Un flow peut ainsi relier la demande de fusion à son ticket. Le droit de lire un artifact est au niveau membre, comme le déploiement d'un flow : `texts` n'ouvre aucun accès nouveau.

Droits d'un flow (D768) : le déploiement retient `flows.deployed_by` et exige `agents:run` pour chaque nœud `agent_run`. À chaque message, le backend relit le graphe déployé et revérifie `agents:run` de cette personne. Si elle perd ce droit, le flow ne lance plus rien. La fin d'un run est publiée une fois (`agent_runs.finished_event_at`), après la projection `agent_ops`.

### 3.10 Sortie en branche (D388, D752, D775, D1054)

```mermaid
sequenceDiagram
  participant P as push-i (sidecar)
  participant A as Agent
  participant F as Forge
  participant S as Serveur PNeX
  P->>F: clone de la ref de base, dans son volume
  A->>A: travail dans workspace
  A-->>P: fin de l'agent
  P->>P: commit de l'arbre de l'agent (lecture seule)
  P->>F: push pnex/run-id
  S->>F: ouvre la demande de fusion
  S->>S: URL gardée dans agent_runs.merge_requests
```

Un dépôt peut porter `push_secret_id`, un jeton d'écriture limité à ce dépôt. Seul le sidecar `push-<i>` le reçoit. Git ne tourne jamais dans le `.git` de l'agent : hooks, `credential.helper` ou `url.insteadOf` pourraient détourner le jeton. Les liens symboliques sont stockés comme liens, jamais suivis.

La branche est toujours `pnex/run-<id>`, jamais la branche de base ni une branche choisie par l'agent. La fusion reste un geste humain.

Une chaîne peut porter un ticket `{ref, title, url}` de tout outil de tickets : Jira, GitLab ou GitHub (D1054). Le nœud `agent_run` le lit au chemin `ticket_from`. Une exécution lancée par l'API le donne dans `ticket`. Chaque exécution de la chaîne garde ce ticket. Le serveur écrit alors la référence partout où un outil de tickets la cherche :

| Élément | Sans ticket | Avec le ticket `PROJ-123` |
|---|---|---|
| Branche | `pnex/run-<id>` | `pnex/run-<id>-PROJ-123` |
| Titre de la demande de fusion | `Agent run <8 car.>` | `PROJ-123 <titre du ticket>` |
| Description | id de l'exécution | `Ticket: <ref> <url>` et l'id de l'exécution |

Si l'URL du ticket est dans le dépôt de la demande de fusion, la description commence par `Closes <ref>`. GitLab et GitHub relient alors la demande de fusion au ticket et le ferment à la fusion. Jira lit la clé dans la branche et le titre, si l'intégration GitLab ou GitHub de Jira est installée. Le préfixe `pnex/run-` reste : le sidecar refuse toute autre branche. `services/forge.rs` parle à GitHub sur `github.com` et à GitLab sur tout autre hôte `https` (D1051). Le jeton va seulement à l'hôte du dépôt, sous la règle de sortie de l'org (R8). Sur micro-VM, le runner lit l'arbre par `ext4-view` et lance le même script côté hôte.

### 3.11 Agent interne (D785)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  run[job internal_llm] --> loop[ai::agent::run_loop]
  loop -->|avant chaque appel| q[arrêt ? quota llm-agent ?]
  loop --> rd[outil de lecture : exécuté]
  loop --> wr[outil d'écriture : proposition tool_call]
  wr --> gate[porte, §3.12]
  loop -->|réponse finale| rep[sortie report]
```

Un agent `internal` tourne dans le backend (`services/internal_agents.rs`), jamais chez un runner. Le bail vaut la durée du run plus 2 min.

- **Fiche** : `tools` (noms du registre de l'assistant), `max_steps` (20 par défaut, de 1 à 50). Un agent lecteur ne reçoit aucun outil d'écriture (`write_needs_member`). Un champ du bac est refusé (`hosted_only`).
- **Boucle** : celle de l'assistant, sous une politique. Même outil et mêmes arguments trois fois : échec `agent-loop-detected`.
- **Entrées** : le texte des fichiers d'entrée (64 Kio chacun au plus, balisé comme donnée) est la tâche. Les compétences épinglées sont les consignes.
- **Journal** : envoyé dans O2 après chaque appel au modèle et chaque outil, donc lisible pendant le run.
- **Planification** : un flow avec un `inject` périodique et le nœud `agent_run`. La fiche n'a pas d'horaire propre.

Un backend tué rejoue le run depuis le début après l'expiration du bail : les étapes reprenables (D397) n'existent pas.

### 3.12 Porte de validation (D833–D840)

```mermaid
stateDiagram-v2
  [*] --> mode : écriture d'un agent interne
  mode --> execute : autonomous
  mode --> personne : human
  mode --> validateur : validator ou chain
  validateur --> execute : ACCEPT (validator)
  validateur --> personne : ACCEPT (chain)
  validateur --> rejet : REJECT
  validateur --> personne : illisible, échec, disjoncteur
  personne --> execute : acceptée
  personne --> rejet : refusée
  execute --> [*]
  rejet --> [*]
```

Chaque écriture reste une proposition `tool_call`, même en autonome, pour un journal complet des décisions. Un agent hébergé n'écrit pas dans PNeX : la porte ne le concerne pas.

- **Mode par outil (D833)** : `AgentSpec.gate` associe un outil d'écriture à `human` (défaut), `autonomous`, `validator` ou `chain`.
- **Droits (D834)** : une écriture autonome, ou acceptée par le validateur, s'exécute par `tools::execute` avec le compte de service de l'agent demandeur. Mêmes validations, mêmes 409. Une décision humaine s'exécute avec les droits de la personne.
- **État (D835, D1064)** : la porte vit dans les étapes d'approbation de la proposition (`proposals.md` D1064). `validator` = [agent], `chain` = [agent, rôle member], `human` = aucune étape. La colonne `proposals.validation` garde le run du validateur et sa réponse, que compte le disjoncteur.
- **Validateur (D836)** : `AgentSpec.validator_id` désigne un agent interne de l'org. La demande lui arrive en fichier d'entrée `request`, balisé comme donnée. La première ligne de sa réponse dit `ACCEPT` ou `REJECT`. Il ne modifie jamais la demande. La même porte décide aussi une lecture d'outpost, quand la règle d'accord de l'outpost nomme le validateur (`it-operations.md` D1345). Elle décide aussi une étape d'un processus (`business-automation.md` D1412).
- **Séparation (D837)** : le validateur n'est ni le demandeur, ni un agent de la chaîne du run demandeur. Sinon, la demande va à une personne.
- **Jamais délégable (D838)** : un outil dont la permission relève de `iam`, `secrets`, `governance`, `devices`, `controls` ou `ota`, ou dont le verbe est `delete` ou `purge`, prend seulement `human` (`not_delegable`).
- **Disjoncteur (D839)** : plus de 30 décisions dans l'heure, ou 20 acceptations d'affilée depuis le réarmement. Le validateur est alors déclenché (`agents.validator_tripped_at`). Ses demandes vont à une personne jusqu'au réarmement (`POST /agents/{id}/validator/rearm`).
- **Constat d'une règle (D1477)** : une règle de détection activée pour les agents trouve quelque chose dans le run. Chaque écriture suivante passe à une personne, même en mode `validator` ou `chain` (`detection-rules.md` §3.9).
- **Lecture non fiable (D840)** : un run qui a lu un contenu extérieur (`UNTRUSTED_TOOLS`) ne fait plus d'écriture `autonomous`. Elle passe à une personne. D1327 (`it-operations.md`, rien n'est codé) prévoit une exception pour une opération de connecteur nommée et contrôlée.

Une personne peut toujours décider avant le validateur. Une demande en attente n'expire jamais : le contrôle de version protège d'une écriture périmée.

### 3.13 Compétences (D711, D770–D774, D1139–D1143)

Cette section décrit le code actuel. D1171–D1178 font des compétences et des prompts une seule instruction IA, hors des agents (`ai-instructions.md`, rien n'est codé).

```mermaid
stateDiagram-v2
  [*] --> brouillon : création, texte, import
  brouillon --> active : activation humaine sur expected_version
  active --> brouillon : nouveau texte
  active --> epinglee : épingle dans une fiche
  epinglee --> run : entrée skills au claim
```

Une compétence est du texte stocké et versionné en base (`ai_instructions` de sorte `skill`, `ai_instruction_versions`, D1171). V1 couvre la saisie et l'import d'un fichier dans l'UI. Le navigateur lit le `.md` et l'envoie comme nouveau texte. Le format `SKILL.md` n'est pas analysé.

- Toute écriture crée un brouillon. `POST /instructions/{id}/activate` prend `number` et `expected_version` et exige `instructions:write` (D1177). L'activation n'est jamais un outil MCP.
- La recherche de secrets tourne à l'écriture et à l'activation (`agent-skill-secret`, 422).
- Une épingle `{ skill_id, version }` vit dans la fiche (`spec.skills`, 20 au plus). Le départ d'un run revérifie l'épingle.
- Le run reçoit les compétences épinglées comme entrée `skills`, forme tar : `/artifacts/in/skills/<nom>.md`, mode 0444. L'archive est relue en base, rien ne passe par S3. Cette entrée remplace le conteneur `bundle` prévu par D714.
- De même, le run reçoit les prompts épinglés (`spec.prompts`) comme entrée `prompts` : `/artifacts/in/prompts/<nom>.md`, rendus avec les valeurs de l'épingle (`ai-instructions.md` D1174).
- Un agent interne lit les compétences comme consignes, sans script.
- L'assistant lit le texte actif d'une compétence quand un message la nomme (`skill_id`, `ai-assistant.md` D1071).
- Un nœud `llm_text` lit la version active d'une compétence nommée (`flow-engine.md` D1137).

Une compétence apprend des retouches de ses textes (`proposals.md` §3.5, D1135). Ces règles sont à coder :
- **Rejet (D1139)** : une version peut être rejetée avec un motif obligatoire (500 caractères au plus). Elle garde `rejected_at`, `rejected_reason` et l'auteur du rejet. Une version rejetée ne s'active plus. L'agent qui apprend relit les motifs.
- **Rejeu (D1141)** : avant la décision sur un brouillon d'agent, une campagne D1033 minimale joue la version active et le brouillon sur les retouches passées. Une retouche est un cas : l'entrée est la donnée qui a servi au texte IA, l'attendu est le texte final. Le score est la distance moyenne au texte final. Les évaluateurs LLM-juge et humain de D1033 restent à faire.
- **Taux de retouche (D1142)** : pour chaque version, le moteur compte les textes produits, les retouches complètes et les retouches où le texte final diffère du texte IA. Le taux est le rapport des deux derniers. Une alerte « aucune retouche depuis N semaines » est un flow modèle du pack, jamais du moteur.
- **Seuils** : `min_revisions` (3) et `min_authors` (2) sont des réglages de la compétence (`proposals.md` D1140).

**Danger :** une compétence est chargée à chaque run. Un texte piégé devient une injection permanente. N'activez jamais une compétence sans lire son diff.

### 3.14 Règles de navigation (D323–D328, D789, D790)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  st[studio /web-sites/:site] -->|brouillon| run[passage]
  fl[flow : nœud agent_run] -->|dernière version| run
  run --> pre[préflight HTTP gardé : R8, robots, 2 s]
  pre --> cdp[navigateur CDP]
  cdp --> page[rule_page.js dans la page]
  page --> jr[journal : étapes, captures, extraits]
  jr -->|passage flow réussi| med[(médiathèque)]
```

Une règle est du YAML rangé sous un site (`site_recipes`, `version` incrémentée, 409 `site-recipe-version-conflict`). `pnex_core::site_recipe` la valide, côté client et côté serveur. Les violations rendent `{path, token}` sous `site-recipe-invalid`. Une règle n'est jamais livrée par un pack d'ontologie.

Format :

| Clé | Contenu |
|---|---|
| `name`, `site` | nom unique par site, hôte normalisé (schéma, port, `www.` et chemin retirés) |
| `allow_hosts` | 10 hôtes au plus |
| `params` | 10 au plus, `{{nom}}` dans les étapes |
| `browser` | navigateur nommé de l'org |
| `session: required` | la règle exige un utilisateur connecté (§3.15) |
| `captures` | rétention des fichiers : `none`, `days:N`, `keep` (défaut `days:30`) |
| `steps` | 60 au plus |

Actions fermées : `open`, `click`, `scroll`, `wait` (15 s au plus), `follow_pdf`, `extract` (`selector`, `between`, `all_text`, `cards`), `assert`, `type`, `press`, `for_each`. Une cible introuvable ou une vérification fausse arrête le passage, sauf avec `optional: true`.

- **`type` (D789)** : écrit seulement dans un champ de recherche. Un mot de passe, un champ d'identifiant ou d'adresse mail, ou un champ d'un formulaire avec mot de passe est refusé (`not-a-search-field`). `press` accepte `Enter`, `Tab`, `Escape`, `ArrowDown`, `ArrowUp`.
- **`cards` et `for_each` (D790)** : `cards` lit 50 cartes au plus, un sous-sélecteur par champ. `for_each` ouvre 10 liens au plus d'un extrait `cards`, sur le site seulement, avec 10 étapes au plus, sans `open` ni boucle. Les extraits s'appellent `<as>.<n>`.
- **Code de page unique** : `pnex-core/js/rule_page.js` porte toutes les fonctions qui tournent dans la page. Le navigateur du serveur l'évalue par CDP, l'extension l'importe. Les deux moteurs ne divergent pas sur l'effet d'une étape.

Navigateur du serveur (D325) : Chrome headless-shell (service `browser` du compose), piloté par un client CDP maison (`services/site_recipes/cdp.rs`). Résolution : navigateur nommé par la règle, puis défaut de l'org (`browser_endpoints`), puis navigateur de la plateforme (`PNEX_BROWSER_URL`, `PNEX_BROWSER_TOKEN`). Une adresse d'org passe la garde de sortie R8. Chaque passage a un contexte de navigation neuf. Chaque appel de mise en route est borné à 20 s : un navigateur muet donne `browser-unavailable`.

Studio (D324) : coquille d'éditeur commune et lecteur commun (D220). La capture de l'étape choisie occupe la scène. Une frise montre un couloir Étapes et un couloir Extraits. La colonne de droite porte les onglets Règle (blocs), Code (YAML) et Extraits (diff avec le passage précédent). Le studio offre aussi :

- **Versions** (`site_recipe_versions`) : ouvrir, comparer, rétablir.
- **Reprendre à l'étape N** : rejoue le brouillon depuis l'étape N, sur la page atteinte après l'étape N−1.
- **Vue en direct** : capture du navigateur toutes les 1,5 s dans Valkey (`pnex:site-recipe:live:<run>`, 20 s de vie), servie par `GET /navigations/{id}/live`.
- **Assistant** : outils `list_site_recipes`, `get_site_recipe`, `get_site_recipe_run`, `try_site_recipe`, `propose_site_recipe`. Les extraits arrivent au modèle entre balises `<data>` (D208). Une proposition s'ouvre en brouillon non enregistré.

Règle dans un flow (D327, D786) : le nœud `agent_run` porte `recipe_id` et `params` à la place d'un agent. Le backend lit la règle dans la version déployée du flow et joue sa dernière version enregistrée. Le nœud n'attend pas la fin : le port 0 rend le run, le port 1 rend un refus. À la fin du run, le nœud `agent_run_finished` reçoit son `outcome` :

- `passed` : le passage a réussi.
- `failed` : le passage a échoué.
- `broke` : le passage a échoué juste après un passage `flow` réussi.

Un filtre `recipe_id` et un filtre `outcome` choisissent les fins reçues. Une notification « une fois quand ça casse » se câble derrière un `agent_run_finished` filtré sur `broke`. Le message porte `extracts` (texte par extrait) et `outputs` (média par extrait). Un run de règle n'appartient à aucune chaîne. `GET /pipelines/{id}/flows` donne les 5 prochaines dates depuis les inject en amont.

À chaque passage `flow` réussi, chaque extrait devient un média `document`. Une nouvelle version naît seulement si le SHA-256 change. Un pruner horaire supprime captures et PDF au-delà de la rétention `captures`. Étapes, extraits texte et journal restent.

Journal (D326) : une vue `recipe_runs` présente les passages au studio, au nœud et à la reprise. Les étapes partent aussi dans `runner_job_logs` (conteneur `browser`). Un passage resté `running` au-delà de 11 min est montré `interrupted`.

### 3.15 Moteur extension et routage (D782, D783)

```mermaid
sequenceDiagram
  participant L as Lanceur
  participant S as Serveur
  participant E as Extension
  L->>S: passage (règle, paramètres)
  S->>S: valide, vérifie hôtes, D341, plafonds
  S->>S: scelle le plan (RulePlan)
  E->>S: bail (WebSocket)
  S-->>E: ServerMsg::Runs avec le plan
  loop étapes, au rythme d'un lecteur
    E-->>S: run_step, run_extract
  end
  E-->>S: run_done
  S->>S: revérifie chaque page contre le plan
```

L'extension n'a aucune configuration et ne fait aucun aller-retour de validation pendant un passage. Le serveur valide au lancement et revérifie au retour. Une étape hors du site et des hôtes permis termine le passage en `off-site`. Un extrait hors plan ou d'un profil opposé (D341) est écarté.

Routage : le lanceur peut forcer un moteur. Sinon une règle `session: required` part sur une extension, et les autres sur le navigateur du serveur. Un passage que le site bloque sur le serveur (429, ou 403 sur l'étape) repart en file pour une extension sous le même id, sauf si le lanceur a forcé `server_browser`.

- Un job `extension` attend 30 min en file. Il est loué au navigateur du lanceur, sinon à un navigateur commun de l'org (D550). Un passage à la fois par navigateur, bail de 2 min renouvelé par chaque message.
- Refus immédiat sans navigateur appairé (`site-recipe-no-agent`) ou au-delà de 100 passages par jour et par org (`site-recipe-daily-cap`).
- Le nœud de flow joue une règle à session sur un navigateur commun et attend 18 min au plus.
- L'assistant ne joue jamais une règle à session (`site-recipe-needs-session`).
- Un site non autorisé par l'utilisateur termine le passage en `permission-missing`. `follow_pdf` reste au navigateur du serveur.
- Pas de capture d'écran ni de fichier stocké pour un passage d'extension.

Les captures de profils et de listes de salariés passent par des règles jouées par les pipelines du pack `prospecting_b2b` (`pipelines.md`). La recherche d'une personne par la barre de recherche (D784, D788) suit D998 : le pipeline cherche, ouvre et extrait, les flows du pack scorent et écrivent (`operational-platform.md` D998, T3). Les types de mission restants de l'extension sont dans `browser-agents.md`.

### 3.16 Ontologie : packs `agent_ops` et `software_supply` (D708, D728)

```mermaid
classDiagram
  direction LR
  hosted_agent <-- agent_run : run_of_agent
  agent_environment <-- agent_run : run_in_environment
  agent_file --> agent_run : file_produced_by
  agent_run --> agent_file : run_read_file
  agent_merge_request --> agent_run : merge_request_of_run
  agent_run --> work_item : run_works_on
  agent_merge_request --> work_item : merge_request_for
  work_item_comment --> work_item : comment_on_work_item
  software_image <-- software_bom
  software_image --> software_vulnerability : image_exposed_to
  software_bom --> software_component
```

Les tables restent la source de vérité des états. Le service projette l'objet à la fin de chaque job et à l'arrêt. Les deux packs s'installent au premier usage. Une étape ou un appel d'outil n'est pas un objet : l'objet `agent_run` porte le résumé et renvoie au journal O2. Ce résumé donne le début, la fin, la durée, les appels au modèle et les tokens. Chaque demande de fusion ouverte par le run devient un objet `agent_merge_request`, relié au run. La demande de fusion est ouverte avant la projection, donc la projection la voit (pack 1.1.0).

Depuis le pack 1.2.0, le ticket d'une chaîne est un objet `work_item`, identifié par son URL, quel que soit l'outil de tickets (D1055). La projection crée le ticket s'il manque et relie l'exécution (`run_works_on`) et chaque demande de fusion (`merge_request_for`) à lui. L'objet `agent_merge_request` garde sa branche. Un flow qui lit l'outil de tickets tient à jour l'état, le type, l'étape agent et les commentaires (`work_item_comment`). La frise du ticket montre ainsi l'ouverture, les commentaires humains et agents, les exécutions et les demandes de fusion.

Depuis le pack 1.3.0, le compte qui a ouvert un ticket est un `identifier` du pack `investigation`, de nature `account`, dont la valeur est l'adresse du profil sur l'outil de tickets (choix de Shan, 2026-12-03). Le lien `work_item_opened_by` relie le ticket à ce compte. Une personne est reliée à son compte par `uses_identifier`. Le pack `agent_ops` dépend donc du pack `investigation`. Aucun pack ne crée de type de compte propre à un outil.

### 3.17 Recette locale (D760)

La chaîne complète tourne sur le poste, sans faux runner, par la CLI `pnex` seule.

| Pièce | Où |
|---|---|
| Cluster | `kind`, nommé `pnex-agents`. kindnet applique les `NetworkPolicy`, avec quelques secondes de délai |
| Registre | conteneur `registry:3` `kind-registry` sur le réseau `kind`, exposé en `127.0.0.1:5001` (HTTP, `hosts.toml` sur le nœud) |
| Runner | namespace `pnex-agents-test`, `deploy/runner/runner.yaml`, avec `PNEX_RUNNER_SERVER_URL`, `PNEX_RUNNER_ALLOW_HTTP=1`, `PNEX_RUNNER_BUILDS=true`, `PNEX_RUNNER_JOB_EGRESS` |
| Serveur | `pnex-server start --server-and-worker -b 0.0.0.0 -p 5160`, base `pnex_agents_dev`. La stack sur `:5150` n'est pas touchée |
| Images de test | `pnex/sandbox-init`, `pnex/image-builder`, épinglées par digest, jamais livrées |
| Fournisseur LLM | faux fournisseur Anthropic local, ou des clés de test (D751) |

Variables du serveur : `PNEX_AGENT_GATEWAY_URL` (joignable depuis les pods), `PNEX_SANDBOX_INIT_IMAGE`, `PNEX_IMAGE_BUILDER`, `OPENOBSERVE_ROOT_EMAIL`, `OPENOBSERVE_ROOT_PASSWORD`.

Procédure :

1. Obtenez un jeton par mot de passe auprès du Rauthy de la stack. Rangez la session dans un dossier à part (`XDG_CONFIG_HOME`).
2. Créez un join token (`pnex runners join-tokens-create`), puis le Secret `pnex-runner-join`, puis déployez le runner.
3. Créez le registre (`pnex image-registries create`), sans TLS, avec un secret d'écriture factice.
4. Créez l'environnement, une version, un build, puis activez le build (`pnex environments …`).
5. Déclarez le fournisseur LLM sur l'usage `agent` (`pnex ai providers-create`).
6. Déposez le ticket d'entrée (`agent-artifacts-upload --name ticket`).
7. Lancez le run avec `inputs` et `outputs` (`pnex agent-runs create`).
8. Lisez le run, son journal, ses artefacts et leur contenu.

L'agent de test n'embarque aucun harnais. Il doit prouver ces points :

- Son entrée a la même empreinte que le dépôt.
- Le jeton qu'il imprime apparaît `[masked]` dans le journal.
- L'appel au modèle passe par la passerelle, avec le modèle de l'org.
- Une sortie réseau interdite est refusée.
- Un fichier et un dossier remontent, même si l'agent échoue.
- Un lien symbolique vers `/etc/passwd` est absent du tar.
- Une sortie déclarée absente est `missing`.

La même procédure tourne sur le cluster, dans le namespace `pnex-agents-test` seul (D753).

### 3.18 Fabric de workers (proposition réduite le 2026-12-31)

La fabric généralise les workers : un seul binaire, des capacités annoncées, un routage par capacités, un enregistrement par join token. Le runner (§3.3) en est la seule partie construite. Les workers de file (`build_firmware`, `stitch_panorama`) tournent encore dans le serveur (`pnex-server start --worker`).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  cp[control plane] --> pg[(PostgreSQL : file, état)]
  w1[worker local, cpu] -->|poll sortant| cp
  w2[worker GPU voisin] -->|mesh WireGuard| cp
  w3[service de calcul managé] -->|API de job authentifiée| cp
  w2 --> s3[(endpoint S3)]
```

Principes retenus par la proposition :

- La localisation d'un worker est une configuration, pas une variante de code.
- Le mode de communication suit la frontière de confiance. Même propriétaire : mesh privé. Frontières différentes : API de job authentifiée, sans base partagée. Jamais de PostgreSQL exposé sur Internet.
- Le worker interroge le control plane en sortant, jamais l'inverse.
- PostgreSQL est la source de vérité. Le pilotage par fichiers (GitOps) et par l'UI écrivent par la même API.
- La progression d'un job passe par O2, pas par la file.
- Le plancher GPU est Vulkan, pas CUDA.
- Un outil isolé a la même déclaration chez un runner et dans un outpost, mais jamais la même autorisation (`it-operations.md` D1344).
- Un catalogue d'images open source fournit des environnements prêts (Node.js, Python, Rust) et des outils seuls (`it-operations.md` D1344).
- La fabric enregistre et route. Elle ne provisionne pas l'infrastructure (pas de fleet manager). La livraison logicielle est un produit distinct (D562).

### 3.19 Traces, évaluations, reprise, boucle, budget (proposition non construite, D1031–D1037)

Le benchmark du 2026-11-24 (`docs/journal/bench/agents-ops-correlation.md`) compare PNeX aux outils d'agents connus. Le lancement planifié avec harnais, compétences et secrets existe déjà : un flow avec `inject` périodique et le nœud `agent_run`. Les manques ci-dessous sont retenus par Shan le 2026-11-24, après dix fiches détaillées. Un organigramme d'agents a été écarté le même jour : un rôle n'est qu'une compétence, la délégation est un flow, le budget existe par chaîne et par run.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  run[run] --> tr[trace en arbre]
  tr --> o2[(O2)]
  tr --> otlp[export OTLP de l'org]
  cas[Table de cas] --> camp[campagne d'évaluation]
  camp --> run
  run --> ev[évaluateurs : règle, LLM-juge, humain]
  ev --> sc[scores par version]
  run --> ck[checkpoint par étape]
```

- **Trace en arbre (D1031)** : un run devient une trace. Chaque appel au modèle, chaque outil, chaque passage de la porte et chaque run enfant devient une étape. Les noms suivent les conventions OpenTelemetry GenAI. Le contenu reste hors du journal, comme D709. La page du run montre l'arbre, la durée et les tokens de chaque étape.
- **Export OTLP (D1032)** : une org peut envoyer ses traces vers son propre collecteur OTLP. L'adresse passe R8 et le jeton vient du coffre. Le contenu n'est jamais exporté sans un réglage explicite de l'org.
- **Évaluation (D1033, précise D399)** : un jeu de cas est une Table (entrée, attendu). Une campagne joue une version d'agent ou de compétence sur chaque cas. Il y a trois évaluateurs :
  - une règle, qui est une fonction JS ou Starlark existante
  - un LLM-juge, qui est un agent interne comme le validateur (D836)
  - un humain, par la boîte « À valider ».

  Les scores se comparent entre versions et entre modèles (taux de réussite, coût, latence P50 et P95, répétitions). Chaque résultat garde une copie de l'entrée et de l'attendu du moment, donc un ancien résultat reste lisible. L'échantillonnage est déterministe (empreinte de la cible), et l'identifiant d'une évaluation vient de (évaluateur, cible), donc rien n'est payé deux fois. Le juge rend un score typé et sa justification, en sortie structurée. Un juge ne juge jamais un autre juge. Une campagne peut rejouer des sorties d'outil enregistrées, en plus des runs réels. Une correction humaine peut ajouter un cas à la Table. Une activation de compétence peut exiger une campagne réussie.
- **Reprise (D1034, précise D397)** : le moteur `internal_llm` enregistre chaque étape avant de lancer la suivante, jamais en différé. Un bail empêche deux backends de reprendre le même run. Les règles sont les suivantes :
  - Chaque appel d'outil a un identifiant fixe : l'empreinte de (run, étape, rang). Une contrainte d'unicité sur les propositions empêche une double écriture.
  - Un outil coupé en cours n'est jamais rejoué. Il reçoit l'erreur « interrompu », puis le modèle décide de la suite.
  - Une pause humaine se place entre deux étapes. C'est une proposition en attente, et le run dort.
  - La décision nomme chaque appel (`call_id`). Une réponse incomplète, en double ou périmée est refusée.
  - Un refus revient au modèle avec sa raison, pour qu'il change d'approche.
  - Le moteur `sandbox` reste relancé depuis le début, car le harnais tient son propre état.
- **Boucle (D1035)** : la boucle interne suit les règles suivantes :
  - Au dernier pas, le modèle ne reçoit plus d'outils. Il doit conclure, et le run ne finit pas sur un simple dépassement.
  - Le deuxième appel identique est refusé comme une erreur d'outil. Le troisième garde l'échec `agent-loop-detected`.
  - D'autres motifs d'agent bloqué s'ajoutent : même erreur trois fois, alternance A-B, messages sans action.
  - Un résultat d'outil est plafonné à 15 % du contexte. Le reste devient un artefact du run, et le modèle reçoit un aperçu et l'ordre de filtrer.
  - À 85 % du contexte, la boucle résume les anciennes étapes. Le journal garde tout, seule la vue envoyée au modèle rétrécit.
  - Le modèle voit le nom et la description des compétences. Il lit le texte d'une compétence à la demande.
  - Une source indisponible est citée au modèle avec son erreur, pour qu'il dise « intégration absente » au lieu d'inventer.
- **Budget en argent et file (D1036)** : un run réserve son budget en argent avant de partir. La réservation est revérifiée avant le premier appel au modèle. Un modèle sans prix connu est refusé, il ne compte jamais comme gratuit. Une alerte part à 80 %. À 100 %, l'arrêt est dur, et reprendre demande une décision humaine. Un frein par org coupe les runs automatiques après trop d'échecs ou de refus du fournisseur. Il ne coupe jamais un run lancé par une personne. Dans la file, un run humain passe d'abord, et un départ sur quatre va au run qui attend depuis le plus longtemps.
- **Porte des agents hébergés (D1037)** : une demande de permission du harnais tiers devient une proposition de la porte, comme une écriture d'agent interne. Le runner branche cette demande sur PNeX quand le harnais l'accepte. Avant le validateur, un étage déterministe classe le risque par règles. Le risque déclaré par le modèle ne suffit jamais, car une injection peut le baisser.

### 3.20 Session de site, relais humain, identité (proposition non construite, D1091–D1099)

Une règle `session: required` part aujourd'hui seulement sur l'extension, dans le navigateur de l'utilisateur (§3.15). Cette section permet au navigateur du serveur (Chrome headless-shell ou Obscura) de jouer une règle connectée, sans navigateur ouvert chez l'utilisateur. Deux usages la motivent :

- jouer des règles connectées à heure fixe, poste éteint.
- jouer les tests de bout en bout d'une application web de l'org, derrière une connexion ou un SSO.

La veille du 2026-12-05 (`docs/journal/bench/browser-sessions.md`) montre quatre étages dans les outils d'automatisation. PNeX les suit dans cet ordre de préférence :

| Étage | Pratique du secteur | Réponse de PNeX |
|---|---|---|
| API | OAuth, jeton délégué | Un connecteur (`connectors.md`), jamais une session de navigateur |
| Session | Cookie jar rejoué (`storageState`, contextes persistants) | Session de site au coffre (D1091–D1095) |
| Relais humain | L'agent s'arrête au login, l'humain se connecte dans le navigateur de l'agent | Prise en main dans la vue en direct (D1097) |
| Identité | Requêtes signées (Web Bot Auth), droits délégués | Requêtes du navigateur du serveur signées (D1099) |

Le paiement reste hors de PNeX à tous les étages (D1098). Le secteur paie par des jetons à usage unique (carte virtuelle, mandat signé), émis hors de l'agent. PNeX ne garde aucun moyen de paiement et ne passe aucune commande.

**Danger :** une session de site donne l'accès complet au compte, sans mot de passe ni second facteur. Sur un site marchand, elle donne aussi la carte enregistrée sur le compte. N'importez une session que pour un compte dédié (D265), et supprimez-la quand elle ne sert plus.

#### Export et import (D1092)

```mermaid
sequenceDiagram
  participant U as Utilisateur
  participant X as Extension PNeX
  participant S as Serveur
  participant V as Coffre
  U->>X: « Envoyer ma session de ce site »
  X->>X: demande la permission cookies pour l'origine
  X->>X: cookies.getAll + stockage local de l'origine
  X->>S: état de stockage (canal signé D262)
  S->>S: filtre sur le site, valide le format
  S->>V: chiffre et range (secret dédié)
```

Trois voies créent une session, dans cet ordre de préférence :

1. **Relais humain** : l'utilisateur se connecte dans la vue en direct d'un passage (D1097). Le serveur garde la session à la fin. Aucun export n'a lieu.
2. **Extension PNeX** : la popup offre « Envoyer ma session de ce site » sur l'onglet actif. L'extension demande `cookies` en permission optionnelle, pour cette origine seulement. Elle lit les cookies par l'API `cookies` du navigateur, `httpOnly` et partitionnés compris. Elle lit aussi le stockage local de l'origine par `scripting`. L'envoi passe par le canal signé de l'extension (D262). Aucun fichier ne touche le disque. Le même code sert Chrome et Firefox (D264).
3. **Fichier** : pour un navigateur sans l'extension, l'utilisateur importe un fichier dans l'UI. Le serveur admet trois formats :
   - le `cookies.txt` Netscape, celui de curl et wget.
   - un tableau JSON de cookies, forme de CDP et des extensions d'édition de cookies.
   - un `storageState`, avec les cookies et le stockage local par origine.

   Le serveur lit le fichier en mémoire, garde la valeur normalisée et jette le fichier.

PNeX ne lit jamais la base de cookies d'un navigateur sur le disque. Chrome la chiffre par application depuis la version 127, et cette lecture est la technique d'un vol de cookies.

#### Stockage (D1091, D1093)

Une session de site est une ligne `site_sessions` de l'org : nom, site, propriétaire, `secret_id`, source (`takeover`, `extension` ou `file`), dates d'import, de dernier usage et d'expiration. La valeur est un `storageState` normalisé, rangé au coffre sous le secret dédié `site-session/<nom>/state`, de type `site_session` (`security.md` §9.9).

- Le serveur garde seulement les cookies dont le domaine couvre le site ou un de ses `allow_hosts`. Il écarte les autres et dit combien.
- Un SSO demande l'hôte de l'IdP dans `allow_hosts`. Les cookies de l'IdP sont alors gardés, et la redirection SSO revient connectée sans formulaire.
- La date d'expiration est la plus proche des cookies persistants gardés.
- La lecture rend le nombre de cookies, les domaines et les dates, jamais un nom ni une valeur de cookie (D117, R4).

#### Passage connecté (D1094, D1095, D1098)

```mermaid
stateDiagram-v2
  [*] --> contexte : contexte neuf, session injectée
  contexte --> etapes
  etapes --> relais : mur de connexion
  relais --> etapes : lanceur connecté
  relais --> echec : 10 min sans geste
  etapes --> ecriture : requête non GET vers le site
  ecriture --> etapes : étape déclarée et validée
  ecriture --> echec : non déclarée ou refusée
  etapes --> fin : dernière étape
  fin --> [*] : cookies relus, contexte fermé
  echec --> [*] : contexte fermé, rien réécrit
```

- **Isolation (D1094)** : le moteur ouvre un contexte de navigation neuf (`Target.createBrowserContext`). Il injecte les cookies (`Storage.setCookies`) et le stockage local avant la première étape. Il ferme le contexte à la fin, réussite ou échec. Le navigateur de la plateforme est partagé entre les orgs, donc un navigateur sans contextes isolés refuse un passage connecté (`browser-no-isolation`). Un navigateur à stockage persistant (`--storage-dir` d'Obscura) ne joue jamais un passage connecté.
- **Lecture seule (D1098)** : un passage connecté bloque toute requête non `GET` vers le site et ses `allow_hosts`, par l'interception `Fetch` de CDP. Une étape qui doit écrire porte `writes: true`. Chaque passage demande alors l'accord de son lanceur par la porte de validation (D833–D840). Une requête bloquée termine le passage en `write-blocked`. Un moteur sans interception refuse un passage connecté (`browser-no-interception`).
- **Paiement (D1098)** : PNeX ne garde aucun moyen de paiement, ni au coffre ni dans une règle. Une règle ne remplit jamais un champ de paiement (`autocomplete="cc-*"`), comme un champ de mot de passe (D789). Une étape `writes: true` vers une page de paiement ou de commande est refusée (`payment-forbidden`).
- **Rotation (D1095)** : à la fin d'un passage réussi, le serveur relit les cookies des domaines gardés. Si la valeur a changé, il réécrit le secret. Un passage échoué ne réécrit rien. Quand la date d'expiration passe, la session prend l'état `expired` et son propriétaire reçoit une notification.

#### Relais humain (D1097)

Un passage connecté peut rencontrer un mur de connexion : formulaire, SSO, popup, second facteur. Le passage se met alors en pause et notifie son lanceur. Le lanceur ouvre la vue en direct du studio et prend la main. La vue passe en flux continu (`Page.startScreencast`), et ses clics et touches vont au navigateur par CDP (`Input.dispatch*`). À la fin, le lanceur rend la main et le passage reprend à l'étape arrêtée. Le serveur range alors la session (source `takeover`).

Pendant le relais :

- Seul le lanceur du passage peut prendre la main. Un autre membre voit la pause, pas l'écran.
- Les touches traversent le serveur en mémoire seulement. Le journal, O2 et Valkey ne gardent aucune touche.
- Aucune capture n'est gardée. Le journal note seulement le début et la fin du relais.
- Aucun modèle ne reçoit d'image ni de texte de la page.
- Le passage échoue après 10 min sans geste (`takeover-timeout`).

Le relais remplace aussi l'onglet de l'extension pour un SSO avec second facteur ou une popup. `browser.rs` suit pour cela les onglets ouverts par la page (`Target.setDiscoverTargets`), sur le site et ses `allow_hosts` seulement.

#### Identité (D1099)

Le navigateur du serveur signe ses requêtes selon Web Bot Auth (RFC 9421 : en-têtes `Signature`, `Signature-Input`, `Signature-Agent`). La clé publique est servie à `/.well-known/http-message-signatures-directory`. Un site peut ainsi reconnaître PNeX et l'admettre, au lieu de le bloquer. La signature passe par l'interception `Fetch`, comme la lecture seule. Le mode furtif d'un moteur (empreinte masquée) reste coupé : il contredit D254.

#### Routage et droits (D1096)

Une session est personnelle à son importateur. Pour une règle `session: required`, un lanceur qui a une session valide du site joue la règle sur le navigateur du serveur. Sinon, le routage de §3.15 reste en vigueur. Les autres règles :

- Le nœud de flow et le partage d'une session à l'org attendent le choix de Shan (§7).
- L'assistant ne joue jamais une règle à session (`site-recipe-needs-session`), n'importe jamais une session et ne prend jamais la main.
- Les routes de session et de relais sont `EXCLUDED` du MCP (motif secret).
- Le journal et la vue en direct masquent les en-têtes `Cookie` et `Set-Cookie`.

#### Interfaces proposées

| Élément | Valeur |
|---|---|
| Routes | `GET/POST /site-sessions`, `GET/PUT/DELETE /site-sessions/{id}` (`PUT` = nouvel import), `POST /extension/site-sessions` (canal de l'extension), `POST /navigations/{id}/takeover`, `POST /navigations/{id}/release`, WebSocket `/ws/navigations/{id}/takeover` |
| IAM | `site-sessions:read`, `site-sessions:write` (sa propre session), `browse:use` pour le relais (lanceur seulement), `Machine` pour l'extension |
| Règle | `writes: true` sur une étape |
| Codes d'erreur | `site-session-format`, `site-session-site-mismatch`, `site-session-too-large`, `site-session-expired`, `browser-no-isolation`, `browser-no-interception`, `write-blocked`, `payment-forbidden`, `takeover-timeout` |
| Plafonds | 300 cookies et 256 Kio par session, relais de 10 min sans geste |
| Lecture | `{id, name, site, owner, source, cookie_count, domains, imported_at, last_used_at, expires_at, status}` |

## 4. Exigences

1. Un run doit avoir une seule forme (`runner_jobs` + `agent_runs`), quel que soit son moteur.
2. Un agent doit être un compte de service de l'org. Son rôle ne doit jamais dépasser celui de son auteur.
3. Une demande de run doit seulement resserrer la fiche de l'agent.
4. Les droits d'un run doivent venir de la fiche, jamais d'un contenu lu.
5. PNeX ne doit détenir aucun kubeconfig ni accès à un hyperviseur.
6. Un bac doit exécuter une image par digest, jamais par tag.
7. Un bac ne doit jamais recevoir la clé d'un fournisseur LLM ni un secret de la plateforme.
8. Chaque secret d'un bac doit aller à un seul conteneur, et `setup` ne doit recevoir aucun secret.
9. Le bac ne doit jamais accéder à S3. PNeX doit transporter les artefacts et les caches.
10. Le journal doit masquer les secrets livrés et les formes d'identifiant connues avant O2.
11. La passerelle doit imposer le modèle de l'org et compter chaque appel sur le budget du run et de l'org.
12. Le budget LLM des agents ne doit consommer ni celui de l'assistant ni celui des flows.
13. Un run `vm` ne doit jamais retomber sur un pod.
14. Lancer un build, activer un build, activer une compétence et fusionner une branche doivent rester des gestes humains.
15. Un agent ne doit pousser que `pnex/run-<id>`, par un conteneur qui ne partage pas le `.git` de l'agent.
16. Une chaîne doit tenir son sujet et ses bornes en base. Un doublon ne doit lancer aucun run.
17. Un flow ne doit lancer un run que si la personne qui l'a déployé garde `agents:run`.
18. Chaque écriture d'un agent interne doit passer par une proposition `tool_call` et par sa porte.
19. Un outil jamais délégable doit prendre seulement le mode `human`.
20. Une règle doit refuser toute saisie hors d'un champ de recherche, dans les deux moteurs.
21. L'extension doit jouer seulement le plan scellé par le serveur. Le serveur doit revérifier chaque page au retour.
22. Aucun agent ne doit agir sur le physique, déployer, arrêter ni supprimer (D123, D144, D391).
23. Les limites de la fabric doivent être des réglages globaux `settings.agents.*`, modifiables par un admin plateforme.
24. Un passage connecté doit tourner dans un contexte de navigation neuf, fermé à la fin (D1094).
25. Un passage connecté doit bloquer toute requête non `GET` vers le site, sauf une étape `writes: true` validée par son lanceur (D1098).
26. PNeX ne doit garder aucun moyen de paiement ni passer aucune commande (D1098).
27. Pendant un relais humain, aucune touche ni capture ne doit être gardée, et aucun modèle ne doit voir la page (D1097).
28. Aucune session de site ne doit sortir du coffre en lecture, ni servir un autre site que le sien (D1091, D1093).
29. Le contrôle des prérequis doit appliquer les mêmes règles que le départ d'un run, sans rien changer (D1119).

## 5. Décisions

État : ✅ codé, 🟡 en partie, ⬜ pas codé. Une décision levée dit ce qui l'a remplacée.

| # | Décision | État |
|---|---|---|
| D323 | Règle de navigation : YAML validé, rangé sous un site, versionné | ✅ |
| D324 | Studio `/web-sites/:site` : coquille, lecteur, versions, reprise, vue en direct, assistant | ✅ |
| D325 | Navigateur du serveur Chrome headless-shell par CDP maison, navigateurs d'org configurables | ✅ |
| D326 | Journal des passages. La table `site_recipe_runs` est remplacée par le run unifié (D781) | ✅ |
| D327 | Règle jouée par un flow, issue « cassé », dates à venir, extraits versés à la médiathèque | ✅ |
| D328 | Étape `llm_extract` optionnelle | ⬜ |
| D378 | Niveaux de confinement interne, hébergé, libre, affichés tels quels | 🟡 `hosted` et `internal` seuls |
| D379 | Agent = compte de service, token de run court, intersection des droits | ✅ (D757) |
| D380 | Politique versionnée, surcharge par run seulement en resserrant. Codée comme fiche d'agent | 🟡 |
| D381 | Les droits viennent de la fiche, jamais du contenu lu | ✅ |
| D382 | Run : états, heartbeat, journal O2, arrêt immédiat, interrupteur global | 🟡 pas d'interrupteur `PNEX_AGENTS_ENABLED` |
| D383 | Usage LLM `agent`, surchargeable par agent | ✅ (D710, D732) |
| D384 | Budgets LLM cloisonnés par usage et par run | ✅ (D732) |
| D385 | Passerelle unique, aucune clé de fournisseur dans un bac | ✅ |
| D386 | Runner par cluster, aucun identifiant de cluster dans PNeX | ✅ |
| D387 | Isolation pod durci ou VM, jamais privilégié. Écarts propres au pod de build (D701) | ✅ |
| D388 | Agent codeur : branche et demande de fusion, jamais de fusion | ✅ GitHub (D775), GitLab (D1051) |
| D389 | Provenance `agent_run_id`, TTL, purge par geste humain | ⬜ |
| D390 | Délégation atténuante, équipes à budget partagé | ⬜ (D716 borne les chaînes) |
| D391 | Frontière physique et gestes réservés inchangés, amendés par D563 et D564 | ✅ |
| D392 | Contrat, IAM, MCP et fiches de l'assistant dans le même commit | ✅ |
| D393 | Placement explicite, jamais de repli silencieux | ✅ (D763) |
| D394 | Catalogue de harnais par org. Absorbé par les environnements (D704, D750) | levée |
| D395 | Rôles = consignes versionnées sans droit | ⬜ aucune bibliothèque en V1 (D756) |
| D396 | Compétences versionnées par org, activées par un humain | ✅ (D770–D774) |
| D397 | Run reprenable par étapes, écritures idempotentes | ⬜ |
| D398 | Déclencheurs par événement, dont le nœud de flow | 🟡 nœuds `agent_run` et `agent_run_finished` seuls |
| D399 | Évaluation avant promotion, `draft → canary → active` | ⬜ |
| D400 | File à priorités, équité entre orgs, repli de fournisseur | ⬜ |
| D401 | Journal d'audit en ajout seul et chaîné, export | ⬜ |
| D700 | BuildKit remplace buildah, image du builder sur Wolfi | ✅ |
| D701 | Dockerfile = code non fiable : pod rootless par build, risque accepté, cache par org | ✅ |
| D702 | Dockerfile et contexte en base, sans connecteur git | ✅ |
| D703 | Registre OCI : secrets d'écriture et de lecture distincts, exécution par digest | ✅ |
| D704 | Environnement versionné, qui absorbe le catalogue de harnais | ✅ |
| D705 | Secrets du run en variables par un Secret Kubernetes par run, masqués dans les journaux | ✅ |
| D706 | Un contrat d'exécution pour Kubernetes et VM | ✅ |
| D707 | Entrées et sorties d'un run par PNeX. Seul git est un accès direct à un tiers | 🟡 pas de déclencheur Jira ni mail |
| D708 | Pack `agent_ops` pour les faits durables, étapes dans O2 | 🟡 sans version d'environnement, `started_by`, registre |
| D709 | Audit LLM : empreintes dès le départ, contenu chiffré plus tard | 🟡 niveau `metadata` seul |
| D710 | Une clé LLM par agent, au coffre | ✅ |
| D711 | Compétences stockées dans PNeX : build, dépôt git, saisie | 🟡 saisie seule (D770) |
| D712 | Un pod par run, aucun pod d'agent permanent | ✅ |
| D713 | Un flow enchaîne des runs courts, sans superviseur LLM | ✅ |
| D714 | Bac préparé par des init containers. `bundle` remplacé par l'entrée `skills` (D770) | ✅ |
| D715 | Première cible interne. Droits par objet et masquage bloquent l'ouverture à un client réel | en vigueur |
| D716 | Chaîne de runs : identifiant, budget, nombre de tours | ✅ (D765) |
| D717 | Services de test dans le pod, mots de passe générés, jamais de données de prod | ✅ |
| D718 | Une clé de travail par sujet, tenue par la chaîne | ✅ (D766) |
| D719 | Logs collectés par le runner vers O2 | ✅ (D733) |
| D720 | Scan Trivy des versions d'environnement, au build puis chaque jour | ✅ |
| D728 | SBOM tracé dans l'ontologie, pack `software_supply` | ✅ |
| D729 | Artefacts déclarés en entrée et en sortie, transportés par PNeX | ✅ (D744) |
| D730 | Cache S3 à deux niveaux : couches et dépendances | ✅ |
| D731 | Run = job `sandbox` sur le build actif, token frappé au claim | ✅ |
| D732 | Passerelle Anthropic et OpenAI, modèle de l'org imposé, budget, empreintes | ✅ |
| D733 | Journal d'un job en fin de job, masqué deux fois | ✅ |
| D744 | Artefacts V1 : chemins fixes, conteneurs de transfert, jeton `pnart_` | ✅ |
| D745 | Recette Scaleway : clés de lecture et d'écriture séparées, hors du dépôt | en vigueur |
| D746 | Reconstruction d'une version : geste humain en V1 | ✅ |
| D747 | Milieu fermé hors V1 | en vigueur |
| D748 | Seuil du scan : signaler par défaut, refuser en option | ✅ |
| D749 | Pas de bac sur une VM partagée | ✅ |
| D750 | Harnais au choix de l'org, aucun livré. Protocoles Anthropic et OpenAI garantis | ✅ |
| D751 | Clés LLM de test saisies dans l'UI, au coffre de l'org de recette | en vigueur |
| D752 | Démonstration : dépôt GitHub privé avec un test rouge. GitHub en V1 | ✅ |
| D1051 | Demande de fusion GitLab : tout hôte `https` autre que `github.com`, projet avec sous-groupes, jeton `PRIVATE-TOKEN` | ✅ |
| D1052 | Nœud `agent_run` : `texts` donne un texte du message comme artifact d'entrée | ✅ |
| D1053 | Fin d'exécution : `texts` donne le texte des sorties UTF-8 de 64 Kio au plus, et `merge_requests` les URL des demandes de fusion | ✅ |
| D1054 | Ticket d'une chaîne `{ref, title, url}`, tout outil de tickets : sa référence dans la branche, le titre et la description de la demande de fusion | ✅ |
| D1055 | Pack `agent_ops` 1.2.0 : `work_item`, `work_item_comment` et leurs liens aux exécutions et demandes de fusion | ✅ |
| D753 | Recette de bout en bout dans `pnex-agents-test` | ✅ |
| D754 | Egress : adresses au claim, plages publiées, proxy par nom plus tard | ✅ |
| D755 | Limites en réglages `settings.agents.*`, édités dans la page Système | ✅ |
| D756 | Questions du PRD agents closes : premier cas = agent correcteur, clusters de l'exploitant, tokens seuls | en vigueur |
| D757 | Agent = compte de service dès V1, fiche versionnée, intersection des droits | ✅ |
| D758 | Dépôts et services déclarés, jeton au seul `clone` | ✅ |
| D759 | Logs d'un run arrêté pris pendant dix minutes, logs de build lisibles | ✅ |
| D760 | Recette locale dans kind, par la CLI seule | ✅ |
| D761 | Création par Admin, quota à part, entrée « Agents », Firecracker pour la VM jetable | ✅ |
| D762 | Exécuteur Firecracker : disque ext4 de l'image, réseau nftables par VM | 🟡 sans services ni uid sans privilège |
| D763 | Isolation par environnement, run avec services en pod, envoi après arrêt | ✅ |
| D764 | Le runner a son propre chart `pnex-runner` | ✅ |
| D765 | Bornes d'une chaîne : exécutions, appels au modèle, tours | ✅ |
| D766 | Une exécution à la fois par chaîne, sujet tenu, doublon `joined` | ✅ |
| D767 | Sujet libéré par un geste humain | 🟡 sans fermeture à la fusion |
| D768 | `flows.deployed_by`, `agents:run` revérifié à chaque message | ✅ |
| D770 | Compétences V1 saisies à la main, remises au bac en entrée `skills` | ✅ |
| D771 | Toute écriture = brouillon, activation humaine sur `expected_version` | ✅ |
| D772 | Import d'un fichier lu par le navigateur | ✅ |
| D773 | Épingle `{ skill_id, version }` dans la fiche | ✅ |
| D774 | Aucune permission nouvelle pour les compétences, activation hors MCP | levée par D1143 pour la permission ; activation hors MCP gardée |
| D775 | Sortie en branche par un conteneur `push`, demande de fusion par le serveur | ✅ |
| D780 | Un seul format de règle, joué par le serveur et par l'extension | ✅ |
| D781 | Un run, plusieurs moteurs | ✅ |
| D782 | La règle déclare sa session, repli vers l'extension | ✅ |
| D783 | Tout est tenu côté serveur : plan scellé, contrôle au retour | ✅ |
| D784 | Profil d'une personne par son nom. Levée partielle de D254 et D333. Devenue D788 | levée |
| D785 | Le LLM en dernier recours : moteur `internal_llm` | ✅ |
| D786 | Un nœud de flow (`agent_run` joue un agent ou une règle, réponse immédiate, issue reçue par `agent_run_finished`), une page | ✅ |
| D787 | Canaux de communication d'un agent (mail, téléphone, messageries) | ⬜ plus tard |
| D788 | Identifier une personne saisie par un commercial. Collecte en pipeline, score et écriture en flow (D998) | ✅ |
| D789 | Une règle tape dans un champ de recherche, jamais dans un formulaire | ✅ |
| D790 | Liste de résultats (`cards`) et chacun de ses liens (`for_each`) | ✅ |
| D833 | Un mode par outil d'écriture, dans la fiche | ✅ |
| D834 | Écriture sans personne avec le compte de service de l'agent | ✅ |
| D835 | La proposition `tool_call` porte la porte. État dans les `values` | ✅ |
| D836 | Le validateur est un run d'un agent interne désigné | ✅ |
| D837 | Séparation du validateur et de la chaîne | ✅ |
| D838 | Liste serveur d'outils jamais délégables | ✅ |
| D839 | Disjoncteur du validateur et réarmement | ✅ |
| D840 | Après une lecture non fiable, pas d'écriture autonome | ✅ |
| D1031 | Un run = une trace en arbre, conventions OTel GenAI, sans contenu | ⬜ proposée |
| D1032 | Export OTLP vers le collecteur de l'org | ⬜ proposée |
| D1033 | Jeux de cas en Table, trois évaluateurs, scores par version (précise D399) | ⬜ proposée ; forme minimale acceptée par D1141 |
| D1034 | Reprise par étape du moteur `internal_llm`, pause humaine (précise D397) | ⬜ proposée |
| D1035 | Boucle interne : conclusion forcée, refus doux, sorties plafonnées, résumé du contexte | ⬜ proposée |
| D1036 | Budget en argent réservé, alerte, frein par org, file équitable | ⬜ proposée |
| D1037 | Porte de validation pour les harnais hébergés, étage déterministe avant le validateur | ⬜ proposée |
| D1091 | Session de site : état de stockage d'un site, au coffre, pour le navigateur du serveur | ⬜ proposée |
| D1092 | Session créée par relais humain, par l'extension PNeX ou par fichier (Netscape, JSON, `storageState`), jamais par lecture de la base du navigateur | ⬜ proposée |
| D1093 | Une session sert seulement son site et ses `allow_hosts`, IdP compris (R9), les autres cookies sont écartés à l'import | ⬜ proposée |
| D1094 | Contexte de navigation neuf par passage connecté, refus sans isolation | ⬜ proposée |
| D1095 | Rotation : un passage réussi réécrit la valeur si les cookies ont changé | ⬜ proposée |
| D1096 | Session personnelle à son importateur, jamais jouée, importée ni prise en main par l'assistant | ⬜ proposée |
| D1097 | Relais humain : au mur de connexion, le lanceur prend la main dans la vue en direct, sans touche ni capture gardée | ⬜ proposée |
| D1098 | Passage connecté en lecture seule par défaut, écriture déclarée et validée, aucun paiement ni commande | ⬜ proposée |
| D1099 | Requêtes du navigateur du serveur signées (Web Bot Auth), mode furtif coupé, connecteur OAuth avant navigateur | ⬜ proposée |
| D1139 | Version de compétence rejetée avec un motif obligatoire, relu par l'agent qui apprend | ✅ codé (`rejected_reason`) |
| D1141 | Rejeu avant décision : D1033 minimal, une retouche = un cas, score = distance au texte final | ✅ codé le 2026-12-10 (`services/instruction_replay.rs`, 5 cas au plus, entrée gardée par `input_of`) |
| D1142 | Taux de retouche par version, calculé par le moteur ; l'alerte d'absence est un flow de pack | ✅ codé le 2026-12-10 : taux par `…/stats`, flow modèle « CRM · revision watch » du pack `crm` (une activité à faire quand aucun mail IA n'a été retouché en 28 jours) |
| D1149 | Un pack livre des agents internes (`agents:`), créés à l'installation si l'org n'en a aucun de ce nom, jamais lancés par l'installation ; premier : l'agent qui apprend les compétences, avec son flow hebdomadaire en brouillon | ✅ codé le 2026-12-10 : pack `crm` 4.8.0, agent `skill-learner` et flow « CRM · skill learning » ; sans le droit `agents:write`, l'installation ne crée pas l'agent |
| D1119 | Agent hébergé enregistrable sans environnement. Contrôle des prérequis d'un run, montré dans la fenêtre « Lancer » avec l'action sur place | ✅ |

Décisions liées, définies ailleurs : D123, D144 (`ai-assistant.md`, `security.md`), D221, D222 (`design-system.md`), D254, D258, D333, D341, D550 (`browser-agents.md`, `crm.md`), D367 (`proposals.md`), D441 (`external-apps.md`), D563, D564, D998 (`operational-platform.md`).

## 6. Interfaces

### 6.1 Routes

| Groupe | Routes | Droit |
|---|---|---|
| Agents | `GET/POST /agents`, `GET/PUT/DELETE /agents/{id}`, `GET /agents/{id}/versions`, `GET /agents/tools`, `POST /agents/{id}/runs`, `GET /agents/{id}/readiness`, `POST /agents/{id}/validator/rearm` | `agents:read`, `agents:write`, `agents:delete`, `agents:run` |
| Runs | `GET/POST /agent-runs`, `GET /agent-runs/{id}`, `…/logs`, `…/artifacts`, `POST …/stop` | `agents:read`, `agents:run`, `agents:stop` |
| Chaînes | `GET /agent-chains/{id}`, `POST /agent-chains/{id}/close` | `agents:read`, `agents:stop` |
| Artefacts | `POST /agent-artifacts?name=`, `GET /agent-artifacts/{id}`, `GET …/content` | `agents:run`, `agents:read`, `agent-artifacts:read` |
| Compétences | `/instructions`, `…/{id}`, `…/activate`, `…/diff`, `…/versions`, `…/versions/{number}`, `…/versions/{number}/reject` (`{reason}`), `…/stats` (D1142, `{versions: [{number, uses, revised, changed, rate, mean_distance}]}`) | `instructions:read`, `instructions:write`, `agents:delete` (D1177) |
| Environnements | `/environments`, `…/versions`, `…/versions/{number}/builds`, `…/builds/{build}` (`activate`, `logs`, `sbom`, `scan`), `…/scans`, `…/isolation`, `/environments/scan-policy` | `environments:read`, `environments:write`, `environments:build`, `environments:delete` |
| Registres | `/image-registries`, `…/{id}`, `…/{id}/test` | `image-registries:*` |
| Runners (org) | `GET /runners`, `DELETE /runners/{id}`, `POST /runners/join-tokens`, `GET/POST /runner-jobs` | `runners:*` |
| Runner (machine) | `POST /runner/register`, `/runner/jobs/claim`, `…/{id}/heartbeat`, `…/logs`, `…/sbom`, `…/finish` | `Machine` |
| Bac (machine) | `POST /agent-gateway/v1/messages`, `…/v1/chat/completions`, `…/v1/tools/{name}` (`code-map.md` D1373), `/agent-transfer/inputs/{name}`, `/outputs/{name}`, `/caches/{name}` | `Machine` (token de run, jeton `pnart_`) |
| Règles | Une règle est un pipeline d'org (`/pipelines`, PE5.5). `/navigations`, `/navigations/{id}` (`files`, `live`), `GET /pipelines/{id}/flows`, `GET /web-sites` | `pipelines:read`, `browse:use` pour jouer |
| Navigateurs | `/browser-endpoints`, `…/{id}`, `…/{id}/test` | `browser-endpoints:*` |
| Système | `GET/PUT /system/agent-limits` | `Platform` |

Toutes les routes sont sous `/api/v1`. Le spec `docs/contracts/openapi.json` fait foi. MCP : lectures et brouillons `EXPOSED`. Lancer, arrêter, activer, fermer une chaîne, réarmer, lire un contenu binaire et créer un connecteur sont `EXCLUDED`. L'assistant ne lance ni n'arrête de run.

### 6.2 Réglages globaux `settings.agents.*` (D755)

| Réglage | Défaut |
|---|---|
| `artifacts.max_bytes` | 1 Gio |
| `artifacts.run_max_bytes` | 4 Gio |
| `artifacts.expires_days` | 30 |
| `depcache.max_bytes` | 8 Gio |
| `depcache.expires_days` | 14 |
| `build.memory` | 8 Gi |
| `build.ephemeral_storage` | 40 Gi |
| `retention.sbom_days` | 3 650 |
| `retention.scan_events_days` | 365 |
| `retention.job_logs_days` | 30 |

Un admin plateforme les remplace dans la carte « Limites des agents hébergés » (`system_settings`, `services/fabric_settings.rs`). La nouvelle valeur s'applique au prochain usage, sans redémarrage.

### 6.3 Variables d'environnement

| Variable | Côté | Rôle |
|---|---|---|
| `PNEX_AGENT_GATEWAY_URL` | serveur | adresse de la passerelle vue des bacs |
| `PNEX_SANDBOX_INIT_IMAGE`, `PNEX_IMAGE_BUILDER` | serveur | images d'init et de build, par digest |
| `PNEX_BUILD_CACHE_ENDPOINT` | serveur | S3 du cache de build (STS) |
| `PNEX_BROWSER_URL`, `PNEX_BROWSER_TOKEN` | serveur | navigateur de la plateforme |
| `PNEX_RUNNER_SERVER_URL`, `PNEX_RUNNER_ALLOW_HTTP`, `PNEX_RUNNER_BUILDS`, `PNEX_RUNNER_JOB_EGRESS` | runner | adresse du serveur, HTTP de recette, builds, egress des jobs |
| `PNEX_RUNNER_CONTAINER_CLI` | runner | CLI de conteneur sur un hôte (Podman) |
| `PNEX_RUNNER_VM_DNS` | runner | active `sandbox:vm` |

## 7. Reste à faire

- **Missions de l'extension** : `collect_value`, `collect_page`, `follow_account`, `watch_live`, `crawl_site`, `capture_proof` restent des types de mission (`MissionSpec`). Chacune doit devenir une étape ou une sortie déclarée d'une règle.
- **Niveau libre (D378)** : non codé. L'extension est un moteur, pas un niveau d'agent.
- **Non codé** : D389, D390, D395, D397, D399, D400, D401, l'interrupteur global de D382, D328 (`llm_extract`), le contenu LLM chiffré de D709.
- **Forge** : GitLab et Forgejo. Un push refusé laisse le run « réussi ». Le titre de la demande de fusion est générique. La fermeture du sujet à la fusion (D767) attend la forge.
- **D707** : déclencheurs de run sur un ticket Jira ou un mail entrant. Sorties gouvernées vers un tiers (D563).
- **D708** : objet `environment_version`, lien `started_by`, objets lus et produits, registre, demande de fusion et dépôt.
- **D720** : scanner depuis le SBOM stocké, sans relire le registre.
- **D762** : services dans la micro-VM, agent sous un uid sans privilège.
- **Recette** : un clone en délai dépassé sur 2 runs sur 8 dans kind, cause non établie.
- **Compétences** : import depuis un dépôt git et compétences intégrées au build (D711).
- **Porte** : la boîte « À valider » n'a pas été vue avec une vraie demande en attente du validateur. Un validateur se choisit parmi les 200 premiers agents.
- **D787** : canaux d'un agent. À décider avant de coder : envoi seul ou validé, quotas d'envoi, tenue de D123.
- **Fabric de workers** (§3.18) : réduite (choix de Shan, 2026-12-31, roadmap #34). Seul reste à faire : sortir les workers de file (`build_firmware`, `stitch_panorama`) du serveur vers le worker existant. Le routage par capacité et le join token général sont abandonnés. Le worker GPU, les pools et le mesh attendent un premier besoin réel (splat, `splat-reconstruction.md`).
- **Page des images** : statut et score de scan de chaque image (D728, non prioritaire).
- **§3.20 (D1091–D1099)**, à trancher par Shan avant de coder :
  - D1091 lève en partie D265 et l'exigence 3 de `browser-agents.md` (« aucun identifiant de plateforme stocké »). Amender D265 pour tous les sites, ou seulement pour un compte de test sur un site de l'org ?
  - Partage : une session reste-t-elle personnelle, ou un admin peut-il la rendre commune à l'org, comme un agent commun (D550) ? Un nœud de flow peut-il jouer une session ?
  - Sites de D254 : une session sert-elle tous les sites, ou seulement les cas bornés de D254 (D333, D779, D784, D976) ?
  - Lecture seule : certains sites lisent leurs données en `POST`. Une règle peut-elle déclarer des chemins `POST` en lecture, sans la porte ?
  - Web Bot Auth : une clé par instance de PNeX, ou une clé par org ? Qui inscrit la clé chez Cloudflare ?
  - Obscura : vérifier `Storage.setCookies`, `Target.createBrowserContext`, `Fetch`, `Target.setDiscoverTargets`, `Page.startScreencast` et `Input.dispatch*` sur la version déployée. Sans isolation ni interception, seul Chrome headless-shell joue un passage connecté.
  - Adresse IP : un site peut bloquer un compte quand la session passe du poste à un centre de données. Faut-il un proxy de sortie par session ?
- **Page Agents (D757, D761)** : `GET /agent-runs` n'a pas de filtre par agent. Le tiroir d'un agent cherche ses dernières exécutions parmi les 100 dernières de l'org. La fiche ne retire pas encore un prompt épinglé (D1174).
- **§3.19 (D1031–D1037)** : lots AE1 traces, AE2 export OTLP, AE3 évaluations, AE4 reprise, AE5 boucle, AE6 budget en argent et file, AE7 porte des agents hébergés. Ordre proposé : AE1 → AE5 → AE3 → AE4, puis AE2, AE6, AE7. Fiches : `docs/journal/bench/agents-ops-correlation/`. À trancher : contenu des étapes visible dans la trace (jamais, ou au choix de l'org) et campagne réussie obligatoire avant activation d'une compétence.
