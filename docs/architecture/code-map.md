# Carte du code : le GPS des dépôts d'une org (D1360–D1379)

| | |
|---|---|
| **Statut** | **CM1 à CM4 codés (§7), le reste est proposé.** D1360 à D1365 et D1376 à D1378 sont des choix de Shan du 2026-12-18, D1373 du 2026-12-19. Les autres décisions sont proposées. |
| **Numérotation** | D1360–D1379 réservées (toutes utilisées), lots CM1–CM5. Entrée roadmap P2.59. |
| **Remplace** | La spec `pnex-ctx` du 2026-12-04, jamais codée (§5.3). |
| **Repose sur** | `pipelines.md` (pipelines, Tables), `large-volume.md` (Iceberg), `connectors.md` (connecteur `git`, requêtes nommées), `operational-platform.md` (D998), `agents.md` (D729), `doc-search.md` (P2), `governance.md`, `security.md` |
| **Étude** | `docs/journal/bench/code-map.md` |

## 1. Résumé

Une org branche ses dépôts git à PNeX. PNeX lit le code et son historique, puis range ce qu'il trouve dans des Tables. Chacun peut ensuite poser une question : où est ce code, qui l'a changé, pourquoi, et qu'est-ce qui en dépend ?

Les agents déployés dans PNeX, les flows, l'assistant et les personnes posent les mêmes questions aux mêmes Tables. Une org déclare tout en YAML.

## 2. Concepts

- **Dépôt** : un dépôt git que l'org branche à PNeX. Il peut être privé ou public.
- **Carte du code** : un groupe de dépôts que PNeX lit ensemble. L'org choisit les dépôts et les lecteurs de la carte.
- **Fait** : une information lue dans git ou dans le code. Exemples : un commit, une fonction, un appel.
- **Symbole** : un élément nommé du code : fonction, type, méthode, test.
- **Lien du code** : un symbole en utilise un autre. Ce n'est pas un lien de l'ontologie.
- **Nom partagé** : un nom que deux dépôts emploient : route d'API, image, topic, Table, variable d'environnement. Il relie les dépôts d'une carte.
- **Déduction** : une conclusion tirée de plusieurs faits. Exemple : « ce commit a sans doute causé cette erreur ».

```mermaid
---
config:
  layout: elk
---
flowchart LR
  Y[YAML de l'org] --> P[Pipeline]
  G[Dépôts git] --> P
  P -->|faits| T[(Tables Iceberg)]
  T --> A[Agents déployés]
  T --> F[Flows]
  T --> S[Assistant et recherche]
  F -->|déductions| R[(Table de résultats)]
```

## 3. Fonctionnement

### 3.1 À quoi sert la carte

| Usage | Question | Qui la pose |
|---|---|---|
| **Coder** | Où est géré ce sujet ? Qui appelle cette fonction ? Qu'est-ce qui casse si je la change ? | Un agent codeur, avant de modifier le code |
| **Déboguer** | Quel code est à cette ligne ? Quels commits récents l'ont touché ? | Un flow qui reçoit une erreur, ou une personne |
| **Savoir qui a fait quoi** | Qui a changé ce fichier, quand, pour quel ticket ? Qui le connaît le mieux ? | Une personne, l'assistant |
| **Chercher et faire de la veille** | Qu'est-ce qui a changé cette semaine dans ces dépôts ? Comment un autre projet règle-t-il ce problème ? | Un flow planifié, un agent de recherche |

### 3.2 Les faits d'un côté, les croisements de l'autre

| Couche | Rôle |
|---|---|
| **Pipeline** | Lit les dépôts et écrit les faits. Il recalcule les liens du code en entier, ce que D998 admet. Il ne croise rien avec le reste de l'org. |
| **Tables Iceberg** | Gardent les faits et leurs versions. |
| **Requête** | Répond à une question, sans rien écrire. |
| **Flow** | Croise la carte avec d'autres données, puis agit, prévient ou propose. |

Une requête SQL suffit pour croiser deux Tables. Un flow sert quand il faut réagir à un événement, appeler un LLM ou prévenir quelqu'un. Un gros croisement est une étape `sql` d'un pipeline, et le flow lit son résultat.

### 3.3 Exemple : une erreur en production

```mermaid
sequenceDiagram
  participant E as Erreur
  participant F as Flow
  participant C as Carte du code
  participant P as Personne ou agent
  E->>F: fichier, ligne, version déployée
  F->>C: quel code est à cet endroit ?
  F->>C: quels commits récents, quels appelants ?
  F->>P: suspects, avec leurs preuves
```

### 3.4 Exemple : un agent codeur

```mermaid
sequenceDiagram
  participant T as Ticket
  participant A as Agent déployé
  participant C as Carte du code
  T->>A: travail à faire
  A->>C: où est ce sujet ?
  C-->>A: fichiers, lignes, commit lu
  A->>C: qu'est-ce qui en dépend ?
  C-->>A: appelants, autres dépôts
  A->>A: change le code
```

L'agent ne relit pas tout le dépôt. Il reçoit seulement les passages utiles, avec leur adresse exacte.

Tous les agents posent les mêmes questions. Seul le chemin change :

| Agent | Comment il lit la carte |
|---|---|
| **Hébergé** : harnais de l'org, dans un bac | Il pose ses questions à PNeX par la passerelle qu'il emploie déjà pour son modèle. |
| **Interne** : boucle du backend, et l'assistant | Il appelle un outil de lecture, `query_code`. |
| **Client externe** : outil d'une personne, relié par MCP | Il appelle les requêtes nommées par MCP. |

Un agent hébergé pose une question seulement si sa fiche nomme l'outil `query_code`. Le run reçoit alors la compétence `pnex-code-map`, qui explique comment demander. Le jeton de run ouvre la passerelle, et il cesse de marcher à la fin du run.

Les droits sont ceux du compte de l'agent : la permission `analysis:run` (rôle Membre) et l'habilitation pour chaque Table marquée. Pour une Table marquée, la personne qui a lancé le run doit aussi avoir l'habilitation. PNeX vérifie ces droits à chaque question.

Une question compte comme un appel au modèle, dans le budget du run et dans le quota du jour de l'org. Le stream O2 `agent_tool_calls` garde le run, l'outil, la question et son statut, jamais les valeurs.

**Danger :** avant d'habiliter un agent à une Table marquée, vérifiez qui lit ses sorties et qui écrit le code qu'il exécute. Un Lecteur lit le journal du run, et un script du dépôt peut poser une question. Ces personnes voient alors des données pour lesquelles elles n'ont pas d'habilitation.

### 3.5 Comment PNeX lit un dépôt

1. Le connecteur `git` demande au serveur git où en est chaque branche. Le jeton reste au coffre.
2. Si aucune branche n'a bougé, le run s'arrête là. Il ne télécharge rien et n'écrit rien. Après une mise à jour de PNeX, le premier run relit tout, car le nouveau lecteur peut trouver plus.
3. Sinon, le serveur télécharge l'historique de tous les dépôts de l'étape, ou des seuls dépôts qui ont bougé avec `by: repo` (D1379), sans le contenu des fichiers. Il garde chaque dépôt comme un fichier au format « git bundle ».
4. Le worker décode ce fichier sans réseau (étapes `read`). Il n'exécute jamais le code du dépôt.
5. Le serveur remplace les Tables. Une Table contient donc toujours tous les dépôts de la carte.

Une lecture complète à chaque changement donne toujours le bon résultat, même après une réécriture de l'historique. Elle coûte plus cher sur un très gros dépôt.

Les demandes de fusion et les revues ne sont pas dans git. Elles viennent de l'API de la forge, par un second pipeline (`connectors.md`, « Remplir une Table par deux voies », D1379).

Avec `contents: true`, l'étape prend le code au lieu de l'historique (CM2). Elle télécharge les fichiers actuels de chaque branche, sans les anciens commits. Le format `code` lit ensuite les fichiers, les symboles, les références, les liens et les passages. Une carte complète a donc deux étapes `connector` : une pour l'historique, une pour le code.

Tree-sitter lit onze langages : Rust, Python, JavaScript, TypeScript, Go, Java, C, C++, C#, PHP et Ruby. Un fichier texte d'un autre langage donne seulement des passages. La Table `files` dit l'état de chaque fichier :

| État | Sens |
|---|---|
| `read` | Le fichier est lu en entier |
| `partial` | Le fichier contient une erreur de syntaxe. Des symboles peuvent manquer |
| `text` | Le langage n'est pas reconnu. Le fichier donne seulement des passages |
| `timeout` | L'analyse a dépassé son temps. Le fichier donne seulement des passages |
| `binary`, `generated`, `too_large` | Le fichier n'est pas lu. La limite de taille est de 1 Mio |

Un dépôt a 15 minutes au plus pour la lecture du code, et une heure pour son historique. Au-delà, l'exécution échoue.

Le worker remplace par `***` les secrets qu'il reconnaît, avant d'analyser le fichier. La colonne `masked` en donne le nombre.

**Danger :** ce masquage ne reconnaît pas tous les secrets. Retirez du dépôt un secret qui s'y trouve, puis changez-le.

### 3.6 Quand PNeX n'est pas sûr

Le format `code` lit les liens avec `records: links`. Le lecteur relie l'usage d'un nom à son symbole, dans le même dépôt et la même branche. Il regarde ce qui précède le nom et les imports du fichier.

```mermaid
---
config:
  layout: elk
---
flowchart TD
  u[Usage d'un nom] --> w{Le code dit où est<br/>le symbole ?}
  w -->|même type, même fichier,<br/>import, module| s[scoped]
  w -->|non| v{Le type qui porte la méthode<br/>est nommé dans le fichier ?}
  v -->|oui| n[name]
  v -->|non| d{Le dossier nommé<br/>contient la fonction ?}
  d -->|oui| n
  d -->|non| x[Aucun lien]
```

| Niveau | Sens |
|---|---|
| `scoped` | Le code dit où est le symbole |
| `name` | Le lien est probable, à vérifier |

- Un dossier peut réexporter la fonction d'un de ses fichiers. `shop::pay()` mène alors à `shop/inner.rs`, au niveau `name`.
- En Rust, C++, PHP et Ruby, `shop.pay()` ne mène jamais au module `shop` : `shop` est alors une valeur.
- Un nom seul ne relie jamais une méthode : `x.clone()` ne dit pas le type de `x`.
- Si un fichier importe un nom d'une bibliothèque, PNeX ne le relie pas à un symbole du dépôt.
- Si plus de 2 000 symboles portent le même nom, PNeX ne relie pas ce nom. Cette limite protège le worker, commun à toutes les orgs.
- Si plusieurs symboles sont possibles, PNeX ne crée pas le lien (D1370). Les `records: references` donnent tous les usages, avec ou sans lien.

Un agent fait confiance à la carte : un faux lien est pire qu'un lien absent. La carte ne dit donc jamais qu'un symbole est inutilisé.

### 3.7 Suivre un nom d'un dépôt à l'autre

Le format `code` lit les noms partagés avec `records: names` (CM4). Chaque ligne dit si le dépôt fournit le nom ou s'il l'utilise. Deux lignes de même nom relient deux dépôts de la carte.

| Nom | Le dépôt le fournit | Le dépôt l'utilise |
|---|---|---|
| `route` | Un serveur, une annotation ou un fichier OpenAPI la déclare | Un client HTTP ou `curl` l'appelle |
| `image` | Une commande `build` ou une CI la construit | Un `FROM`, un fichier Compose, Kubernetes ou Helm la prend |
| `topic` | Le code y publie | Le code s'y abonne |
| `table` | `CREATE TABLE` | `FROM`, `JOIN`, `INSERT INTO`, `UPDATE` |
| `env` | Un `.env`, un Dockerfile ou un fichier YAML la règle | Le code la lit |

PNeX écrit le nom de la même façon des deux côtés. Une route perd son hôte, et ses parties variables deviennent `{}`. Une image perd sa version. La colonne `written` garde ce que le fichier dit.

- PNeX ignore un commentaire et un document (`.md`) : ils donnent des exemples, pas des faits.
- PNeX ne lit pas les noms d'un langage inconnu (PowerShell, modèle nginx), ni les variables d'un script shell. Une liste n'est donc jamais complète.
- Un nom construit à l'exécution ne donne aucune ligne. Exemple : une route dont le préfixe est dans un autre fichier.
- Une route réduite à sa racine (`/api/v1`) et une variable du système (`HOME`) ne donnent aucune ligne.
- Le même nom ne prouve pas un lien. Deux dépôts peuvent avoir chacun une route `/health`. Si un dépôt fournit lui-même un nom, `code_between` ne le relie pas à un autre, sauf pour une variable d'environnement. La colonne `providers` dit combien de dépôts peuvent être le bon.

## 4. Exigences

1. La carte ne doit rien écrire dans l'ontologie de PNeX.
2. Une org doit pouvoir créer, changer et lancer une carte par YAML.
3. Les agents hébergés, les agents internes, les flows et l'assistant doivent poser les mêmes questions et recevoir les mêmes réponses.
4. Chaque réponse doit donner le dépôt, le commit lu, le fichier et la ligne.
5. Chaque réponse doit dire si la carte est en retard sur le dépôt, et si la réponse est coupée.
6. Un commit doit garder son auteur et dire si un agent y a participé.
7. Une déduction ne doit jamais entrer dans une Table de faits.
8. Un fichier que PNeX ne sait pas lire doit être compté et visible.
9. Une mise à jour doit donner le même résultat qu'une lecture complète.
10. PNeX ne doit jamais écrire dans un dépôt pour construire une carte, ni exécuter son code.
11. L'analyse doit tourner dans un processus confiné, avec des limites de mémoire, de durée et de taille.
12. Le jeton d'un dépôt doit rester au coffre, en lecture seule (R4, R16). L'adresse doit passer la politique de sortie (R8).
13. Les secrets reconnus dans le code et dans les messages doivent être masqués avant l'écriture.
14. Le texte d'un dépôt doit arriver à un modèle comme une donnée, jamais comme une consigne. Un agent interne qui a lu une carte ne doit plus écrire sans accord d'une personne (D840).
15. Les droits sur la carte doivent être relus à chaque question.

**Danger :** une carte montre le code de tous ses dépôts. Ne donnez une carte qu'aux personnes et aux agents qui peuvent lire tous ses dépôts. Sinon, une personne voit du code que son outil git lui refuse.

## 5. Décisions

### 5.1 Choix de Shan (2026-12-18)

| Décision | Contenu |
|---|---|
| **D1360** | Iceberg garde les faits. Les requêtes les consultent, les flows les croisent (D998). |
| **D1361** | La carte du code n'est pas l'ontologie de PNeX. Elle sert à retrouver l'information. |
| **D1362** | L'analyseur est écrit chez nous, en Rust. Les autres outils donnent des idées, pas de code. |
| **D1363** | Une carte se déclare en YAML et tourne comme un pipeline. |
| **D1364** | Une carte sert partout : agents, flows, assistant, recherche, débogage. |
| **D1365** | Un seul PRD. `pnex-ctx` est annulé et sa spec est supprimée. |
| **D1376** | Le nom et l'e-mail d'un auteur sont visibles (choix de Shan, 2026-12-21, qui remplace le pseudonyme par défaut). Une organisation doit savoir qui a changé un code critique. `pseudonym()` reste une option du pipeline. |
| **D1377** | La carte n'a aucun droit à elle : l'IAM de PNeX suffit (§6.4). |
| **D1378** | Les quatre usages du §3.1 sont tous dans la première livraison, soit les lots CM1 à CM3. |

### 5.2 Décisions proposées

| Décision | Contenu | Raison |
|---|---|---|
| **D1366** | Chaque carte a ses propres Tables | Les droits se règlent par Table, donc par carte |
| **D1367** | Le SHA du contenu d'un fichier est son identité dans les Tables | Le même contenu se retrouve dans deux branches ou deux dépôts |
| **D1368** | Une sorte de connecteur `git`, et deux formats de lecture : `git` et `code` | Aucune étape nouvelle (D936), aucune cible nouvelle (D941), aucune forge particulière (D939) |
| **D1369** | Tree-sitter lit le code, un fichier SCIP le précise s'il existe | Beaucoup de langages, sans compiler le dépôt |
| **D1370** | Un cas ambigu ne donne aucun lien | §3.6 |
| **D1371** | Les noms partagés relient les dépôts d'une même carte | Voir une API, son appelant et son déploiement ensemble |
| **D1372** | PNeX lit seulement le code poussé | Un agent connaît déjà ses changements en cours |
| **D1373** | Un agent hébergé pose ses questions par la passerelle, et un agent interne par l'outil `query_code` (choix de Shan, 2026-12-19). Remplace la copie de la carte en entrée du run | Une réponse prend moins de trois secondes sur pnex-rust. Les droits valent à chaque question, et aucune copie ne reste dans le bac |
| **D1374** | Une requête nommée reçoit un nouveau type de paramètre, `table` : une Table que l'appelant peut lire | Les mêmes questions pour toutes les cartes. Le moteur vérifie le nom, qui ne devient jamais du SQL libre |
| **D1375** | Aucun LLM n'est nécessaire pour construire une carte | Pas de coût, et un résultat stable |
| **D1379** | Deux voies remplissent les Tables d'un dépôt : git pour l'historique et le code, l'API de la forge pour le reste et pour les nouveautés (`connectors.md`, « Remplir une Table par deux voies ») | Une forge limite les appels à son API |

### 5.3 Ce qui est annulé de `pnex-ctx`

- graphify comme analyseur (C1), remplacé par D1362.
- Un fichier SQLite par commit, et son rangement à part sur S3 (C3, C6, C7), remplacés par D1360.
- Un outil et un dépôt séparés, avec les commandes `ctx` (C14), remplacés par D1363.
- La limite aux agents codeurs (C10), remplacée par D1364.
- Les services et les routes dans l'ontologie (C15), levée par D1361.
- La lecture des changements non poussés, remplacée par D1372.

Le reste est repris : différence par branche (C4, D1367), liens entre dépôts (C5, D1371), lecture seule (C8), pas de LLM (C9, D1375), lecture par le run (C11, D1373), ambiguïté sans lien (C12, D1370). OpenObserve reste une source de logs (C13). Le cœur reste en Rust (C2).

## 6. Interfaces

### 6.1 YAML d'une carte

Une carte est un pipeline d'org ordinaire. Voici le document du lot CM1 :

```yaml
key: shop_code
steps:
  # one git server, several repositories; no `refs` = the default branch
  - connector: { as: raw, name: forge, git: { repositories: [shop/api.git, shop/front.git] } }
  - read: { as: all_commits, from: raw, format: git, records: commits }
  - read: { as: changes, from: raw, format: git, records: changes }
  - read: { as: files, from: raw, format: git, records: files }
  - sql:
      as: commits
      sql: >
        SELECT repo, sha, parents, author, author_email,
          authored_at, committed_at, subject, message, co_authors, tickets, branches
        FROM all_commits
  - write: { from: commits, table: { name: shop_commits, replace: true, by: repo } }
  - write: { from: changes, table: { name: shop_changes, replace: true, by: repo } }
  - write: { from: files, table: { name: shop_files, replace: true, by: repo } }
```

**Attention :** `author_email` est une donnée personnelle en clair. Posez un marquage sur la Table si tous les membres ne doivent pas la lire. Pour masquer l'adresse, écrivez `pseudonym(author_email) AS author_id` dans le SQL. PNeX retire les adresses qu'il reconnaît dans un message ou dans un nom.

La colonne `branches` donne les branches lues qui contiennent le commit, en liste JSON. Elle ne connaît que les branches de `refs`.

Voici le document du lot CM2, pour le code du même serveur git :

```yaml
key: shop_source
steps:
  - connector: { as: raw, name: forge, git: { repositories: [shop/api.git], contents: true } }
  - read: { as: files, from: raw, format: code, records: files }
  - read: { as: symbols, from: raw, format: code, records: symbols }
  - read: { as: links, from: raw, format: code, records: links }
  - read: { as: names, from: raw, format: code, records: names }
  - read: { as: passages, from: raw, format: code, records: passages }
  - write: { from: files, table: { name: shop_sources, replace: true, by: repo } }
  - write: { from: symbols, table: { name: shop_symbols, replace: true, by: repo } }
  - write: { from: links, table: { name: shop_links, replace: true, by: repo } }
  - write: { from: names, table: { name: shop_names, replace: true, by: repo } }
  - write: { from: passages, table: { name: shop_passages, replace: true, by: repo } }
```

La Table `shop_sources` dit l'état de chaque fichier lu.

L'horaire n'est pas dans ce document : un pipeline d'org le reçoit par `PUT /pipelines/{id}/schedule` (D934). La commande `pnex apply` crée la carte et son connecteur depuis des fichiers YAML gardés dans git (D1350). Le pack `code_map` livre les questions du §6.3. Il ne contient aucun type d'ontologie.

### 6.2 Tables

| Table | Une ligne est |
|---|---|
| `commits` | un commit : auteur, date, message, co-auteurs (une personne ou un agent), tickets cités |
| `changes` | un fichier ajouté, modifié, renommé ou supprimé par un commit. Une fusion n'a pas de ligne |
| `files` | un fichier présent dans une branche |
| `symbols` | un symbole, avec son fichier et ses lignes |
| `links` | un usage relié à son symbole dans le dépôt, avec son niveau (§3.6) |
| `names` | un nom partagé, fourni ou utilisé par un dépôt (§3.7) |
| `passages` | un morceau de code, pour la recherche |
| `contents` | un fichier texte entier, avec le nombre de secrets masqués (`masked`) |

### 6.3 Questions livrées

| Requête nommée | Répond à |
|---|---|
| `code_search` | Où est ce sujet ? |
| `code_symbol` | Que contient ce symbole, où est-il ? |
| `code_callers` | Qui l'utilise ? |
| `code_impact` | Qu'est-ce qui en dépend, dans son dépôt ? |
| `code_shared` | Quels dépôts fournissent ou utilisent cette route, cette image, ce topic, cette table SQL ou cette variable ? |
| `code_between` | Qu'est-ce qui relie les dépôts de la carte ? |
| `code_at` | Quel code est à cette ligne, à ce commit ? |
| `code_history` | Qui a changé ce fichier, quand, pourquoi ? |
| `code_owners` | Qui connaît ce fichier ? |
| `code_suspects` | Quels commits récents ont changé les fichiers de cette erreur ? |
| `code_status` | La carte est-elle à jour ? |

La question `code_suspects` reçoit le texte de l'erreur, avec sa pile d'appels. Elle y cherche les chemins des fichiers de la carte, puis donne les derniers commits qui les ont changés. L'heure de l'erreur écarte les commits plus récents. Un commit rendu est une piste à vérifier : la carte ne dit pas s'il a changé la ligne de l'erreur. Une pile Java donne une classe sans son dossier. Dans ce cas, `code_symbol` trouve d'abord le fichier.

Une question reçoit le nom de la Table à lire, par un paramètre de type `table` (D1374). Le moteur vérifie ce nom et le met entre guillemets. Il ne devient jamais du SQL. Dans un flow, la Table s'écrit dans le nœud : un message ne la choisit jamais.

L'outil `query_code` pose ces questions pour l'assistant et pour un agent interne, avec la permission `analysis:run`. Sans question, il donne la liste des questions et des Tables lisibles. Une personne ne voit ni ne lit une Table marquée sans son habilitation. Le code est un contenu extérieur : après sa lecture, une écriture de l'agent attend une personne (D840).

Le §3.4 dit comment chaque agent les pose. Un flow les pose par le nœud `named_request`, 500 lignes au plus par question (D1240). Une personne les pose dans l'assistant ou dans un carnet. Une org peut ajouter ses propres questions en SQL.

### 6.4 Droits

La carte reprend les permissions en place (`iam.md`). Une org les change par ses rôles, comme pour tout pipeline.

| Geste | Permission en place | Rôle le plus bas |
|---|---|---|
| Brancher un dépôt et son jeton | `connectors:write` | Admin |
| Écrire le pipeline de la carte | `pipelines:write` | Membre |
| Lancer la carte, qui lit le dépôt par son connecteur | `pipelines:run` et `connectors:use` | Admin |
| Lire les Tables de la carte | `datasets:read` | Lecteur |

**Danger :** sans marquage, tout lecteur de l'org lit la carte, donc le code. Pour un dépôt à accès limité, posez un marquage sur les Tables de la carte (D800, D801).

## 7. Reste à faire

| Lot | Ce que l'org peut faire à la fin |
|---|---|
| **CM1** : historique, codé le 2026-12-18 | Brancher un dépôt et demander qui a changé quoi, quand et pourquoi |
| **CM2** : code, codé le 2026-12-18, sans la lecture d'un fichier SCIP (D1369) | Chercher dans le code, trouver un symbole et ses appelants |
| **CM3** : agents et flows, codé le 2026-12-19 | Poser les questions du §6.3 dans l'assistant, un flow, un agent interne ou un agent hébergé. Relier une erreur à ses commits suspects |
| **CM4** : plusieurs dépôts, codé le 2026-12-19 | Suivre une API, une image ou une Table d'un dépôt à l'autre |
| **CM5** : recherche par le sens | Trouver du code sans connaître ses mots, après `doc-search.md` P2 |

Chaque lot se prouve sur un vrai dépôt. Il livre aussi l'écran, la CLI, l'IAM, la fiche de l'assistant et le guide. Le lot CM3 a comparé un agent avec la carte et le même agent sans la carte (`docs/journal/code-map-bench-2026-12-19.md`). Dans un clone, les deux agents répondent juste, et la carte coûte plus de temps et de jetons. Elle sert donc là où aucun clone n'existe : l'assistant, un flow, un autre dépôt. Sans clone, un agent a répondu juste à cinq questions sur cinq, et un flow a relié une erreur à ses commits (`docs/journal/code-map-trial-2026-12-19.md`). Le lot CM4 a relié neuf vrais dépôts (`docs/journal/code-map-names-trial-2026-12-19.md`). L'assistant a répondu à trois questions sur trois dépôts (`docs/journal/code-map-assistant-trial-2026-12-19.md`). Reste à essayer : un agent hébergé dans un vrai bac.

Les lots CM1 à CM3 forment la première livraison (D1378). Leur ordre suit les dépendances : les agents et les flows ont besoin de l'historique et du code. Le lot CM4 a suivi. Le lot CM5 attend les embeddings de `doc-search.md` P2.

Hors de ce PRD : les demandes de fusion, la CI et les déploiements (`software-delivery.md`).
