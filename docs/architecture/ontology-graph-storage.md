# Stockage du graphe de l'ontologie (D589)

## Résumé

PostgreSQL est la seule source de vérité du graphe d'objets. Une table d'identité couvre tout objet, et le contenu reste dans sa table native. Les parcours lisent niveau par niveau, avec un plafond que la réponse signale. Apache AGE reste une réserve, jamais une dépendance. Ce document est pour les développeurs du noyau.

Ce document vient de `ontology.md`. Ses sections gardent leur numéro d'origine, car le code et les autres documents les citent.

## Annexe A — Ontologie et stockage graphe

### A1. Principes

POI et placements sont des types intégrés, migrés, jamais dupliqués (D191). Le méta-modèle (format
des schémas, types et liens système, interface graphe) vit dans `pnex-core`.

### A2. Stockage : identité universelle

| Option | Verdict |
|---|---|
| Tout dans des tables `object` / `link` génériques | Écartée : chemins chauds en JSONB, perte des FK typées et des entités SeaORM |
| `ResourceRef` en chaîne, sans identité | Écartée : pas de FK sur les liens, intégrité par purge applicative |
| **Table d'identité pour tout objet, contenu natif en place** | **Retenue** (D177) |

Contraintes pour toute projection graphe future : identifiants stables, un type par lien, source et
destination explicites.

### A3. Accès graphe

| Besoin | Mécanisme |
|---|---|
| Parcours de la requête D185 | jointures et CTE générées par le cœur Rust, timeout et plafond de lignes |
| Voisinage, impact, plus court chemin | lecture niveau par niveau (D589) |
| Algorithmes (cycles, composantes) | `petgraph` ou code pur de `pnex-core`, sur le sous-graphe chargé |
| Filtre temporel | SQL sur `valid_from` / `valid_to` |

Toutes les requêtes graphe passent par une seule interface, un trait Rust. L'API D185 reste bornée à
4 sauts. SQL/PGQ n'est pas dans PostgreSQL 19 (vérifié sur 19beta4). Il donnerait seulement une
syntaxe. PNeX reste sur PostgreSQL 18. Il passera à 19 en GA, quand PostGIS et pgvector le suivront
sur arm64. pgRouting (GPL-2) et Apache AGE (A4) sont des branchements possibles, jamais des
prérequis.

Une ontologie opérationnelle n'exige pas de base graphe : objets en tables, liens par clés, parcours
bornés. L'écart réel est dans les actions, les droits fins et l'intégration de sources.

### A4. Apache AGE : réserve, pas départ

- AGE (Apache-2.0) apporte openCypher et les chemins de longueur variable.
- Cible éventuelle : une projection en lecture, alimentée par triggers, sur le même serveur.
  PostgreSQL relationnel reste la source de vérité. PNeX fonctionne sans AGE.
- AGE seul est écarté : perte des jointures, `agtype` sans schéma, temporel verbeux, pas de
  migrations Loco, retard possible sur les versions majeures.
- Le coût réel d'une projection est la cohérence de deux modèles, pas le disque.

### A5. Options écartées

| Option | Raison |
|---|---|
| Neo4j | Une brique de plus, GPL pour la version Community |
| SurrealDB | Licence BSL |
| XTDB, ArcadeDB | JVM, trop lourd pour le serveur de référence |
| AgensGraph | Fork de PostgreSQL : il remplace la base de toute la plateforme |
| Grafeo, LadybugDB, NeuG | Une base de plus à synchroniser, isolation par org à refaire. À tester seulement si AGE échoue |
| DuckDB + DuckPGQ | Dépassements de temps et erreurs au comparatif |
| FalkorDB, TuringDB | Licences SSPL, BSL |

### D589 — Graphe à grande échelle : PostgreSQL d'abord, AGE en réserve

Shan a tranché le 2026-11-04. PostgreSQL reste la seule source de vérité. PNeX corrige la requête de
parcours avant d'ajouter un composant. AGE reste la seule réserve : une projection en lecture,
jamais une dépendance d'une fonction essentielle. Si PNeX l'adopte, ce sera un seul graphe à labels
génériques (`object`, `link`). L'org devient une propriété filtrée dans chaque requête.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  s[Objet de départ] --> l[Lire un niveau]
  l --> c{Plafond ou délai de 3 s ?}
  c -- oui --> t[Fin, truncated = vrai]
  c -- non --> n{Profondeur atteinte ?}
  n -- non --> l
  n -- oui --> ok[Réponse complète]
```

- Voisinage et impact lisent niveau par niveau, sans revisite, plafonnés à 5 000 liens
  (`EDGES_MAX`). La réponse porte `truncated`.
- L'impact suit le sens des liens, dans la limite de `depth`.
- Le chemin part des deux extrémités, plafonné à 200 000 liens (`PATH_EDGES_MAX`). Coupé avant
  d'aboutir, il répond 503 `ontology-path-incomplete`, jamais un faux 404. Trouvé malgré une coupe,
  il porte `truncated`.
- Test : `tests/ontology.rs`, `a_walk_past_its_cap_says_so`.

Mesure de référence (30 M de liens, PostgreSQL réglé, 95ᵉ percentile à 3 sauts) :

| Cas | Index actuels | Index couvrants |
|---|---|---|
| Plafond de 5 000 liens, objet ordinaire | 25 ms | 10 ms |
| Plafond de 5 000 liens, objet très connecté | 9 ms | 5 ms |
| Sans plafond, objet ordinaire (~555 000 liens) | 2,3 s | 1,2 s |
| Sans plafond, objet très connecté (~24 M de liens) | délai dépassé | 89 s |

La cible (moins de 500 ms à 3 sauts sur 30 M de liens) est atteinte avec un plafond signalé. Le
graphe de test est synthétique, à une seule org, sans `as_of` ni masquage. Le comparatif public
`graph-bench` ne tranche pas : il ne mesure pas PostgreSQL.

**Conditions pour rouvrir la question.** Une seule suffit. Sans elle, la question reste close.

1. La requête corrigée rate la cible sur des données réelles.
2. Des parcours de 5 sauts ou plus, interactifs, sur des millions d'objets, deviennent un goulot.
3. Cypher devient un besoin utilisateur.

Dans ce cas, tester AGE en projection, sur les mêmes graphes : réponses, disque, 8 clients,
écritures concurrentes, `kill -9`. Une autre base entre seulement si AGE échoue et qu'elle fait 10
fois mieux sans perte de données.

## Reste à faire

- **Graphe** : les parcours de la requête D185 (`query.rs`) n'ont pas reçu la lecture niveau par
  niveau. Le coût en écriture des index couvrants n'est pas mesuré.
