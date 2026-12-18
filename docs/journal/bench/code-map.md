# Benchmark — Outils de connaissance du code

**Date :** 2026-12-18 · **Pour :** `docs/architecture/code-map.md` (D1360–D1375).

## 0. Méthode et limites

- 13 dépôts copiés le 2026-12-18, sans historique. Rien n'a été installé ni lancé.
- Les docs de repowise, gortex, semble, codebase-memory, code-review-graph, GitNexus et Glean ont été lues en partie. Les autres dépôts ont été survolés.
- Le graphe du code de repowise et de gortex n'a pas abouti. Ces deux outils sont jugés sur leur doc.
- Les chiffres de performance viennent des éditeurs, sauf mention. Revérifier avant toute citation publique.
- PNeX reprend les idées, jamais le code. Plusieurs licences l'interdisent (repowise : AGPL-3.0, GitNexus : PolyForm Noncommercial).

## 1. Idées retenues

| Outil | Idée | Reprise |
|---|---|---|
| repowise | Code, git, décisions et erreurs de production dans un seul index | §3.2, §3.3 |
| repowise, code-review-graph | Chaque lien dit comment il a été trouvé | §3.6 |
| repowise | Un commit d'agent distingue l'agent de la personne | Exigence 6 |
| gortex | Plusieurs dépôts dans un graphe, seuls les fichiers changés sont relus | D1367, D1371 |
| GitNexus | Comparer une mise à jour incrémentale à une lecture complète | Exigence 9 |
| codebase-memory | Relier le code aux routes, à Kubernetes et aux variables d'environnement | D1371 |
| code-review-graph | Garder le nom d'une clé de configuration, jamais sa valeur | D1371 |
| semble | Mots et sens combinés, définitions d'abord, sans graphe | Lots CM2, CM5 |
| Glean | Savoir quelle source a produit chaque fait | Exigence 4 |
| SCIP | Format standard de symboles exacts | D1369 |
| code-maat | Connaissance et couplage depuis git seul | §3.1 |

## 2. Un graphe seul ne suffit pas

| Mesure de semble (1 251 questions) | NDCG@10 |
|---|---|
| semble : mots et sens | 0,856 |
| codebase-memory : graphe | 0,630 |
| ripgrep | 0,126 |

Un autre essai publié porte sur 37 dépôts et 29 questions. Le graphe emploie 35 961 jetons, contre 267 980 pour grep avec lecture. Les deux donnent 28 réponses justes. Grep gagne sur 5 questions, surtout quand le nom est rare et déjà connu.

## 3. Formes à ne pas reprendre

- Un index local par poste : chacun refait le même travail, sans droits ni partage.
- Un index rangé dans le dépôt git : codebase-memory cite une équipe arrivée à environ 6 Go d'historique.
- Un lien deviné montré comme un fait.

## 4. Sources

- https://github.com/repowise-dev/repowise · https://github.com/zzet/gortex · https://github.com/MinishLab/semble
- https://github.com/DeusData/codebase-memory-mcp · https://github.com/tirth8205/code-review-graph · https://github.com/abhigyanpatwari/GitNexus
- https://github.com/facebookincubator/Glean · https://github.com/scip-code/scip · https://github.com/adamtornhill/code-maat
- https://dev.to/luqueee__/i-benchmarked-a-code-graph-against-grep-across-37-repositories-1n26
