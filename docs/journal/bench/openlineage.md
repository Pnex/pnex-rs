# Benchmark — OpenLineage, la norme ouverte du lignage

**Date :** 2026-12-12 · **Pour :** `docs/architecture/catalog.md` §3.3, §3.7 (D1221–D1231).

## 0. Méthode et limites

- Dépôt lu à son commit du 2026-12-10 : `346b2c0`, spec `2-0-2`. Rien n'a été installé ni lancé.
- Graphe du code, sans LLM : 20 222 nœuds.
- Graphe des docs, lu par LLM : 175 documents, 496 nœuds. Les anciennes versions de la doc, les notes de version et les réglages des clients sont exclus.
- Lus aussi hors du graphe : la spec, la liste des facettes, les règles de nommage et la proposition « explicit lineage ». Cette proposition est expérimentale (2026-04-02), mais la facette `lineage` est déjà publiée (`1-0-0`).
- Côté PNeX, chaque « Non » et chaque défaut a été vérifié dans le code du jour.
- Le dépôt est sous Apache 2.0. PNeX reprend le format et les idées, jamais le code.

## 1. Le modèle

Un **événement** décrit un **run** d'un **job**, avec ses entrées et ses sorties (des *datasets*). Chaque entité porte des **facettes** : petits documents nommés, versionnés, remplaçables un par un. Un run, un job et un *dataset* ont chacun un nom fixe, calculé de la même façon par tous les outils.

| OpenLineage | PNeX | Verdict |
|---|---|---|
| Job | Pipeline, flow ; `external_asset` pour un outil du client | Confirmé |
| Run | `pipeline_runs` | Confirmé dans PNeX. Rien pour un run externe |
| Dataset | Table, type d'objet, source | Confirmé, et plus large |
| Lignage écrit par l'exécution | D574 | Confirmé |
| Version du *dataset* (facette facultative) | Transaction, avec la version exacte de chaque entrée | PNeX est devant |
| Donnée (`lineage`) et ordre de lancement (`jobDependencies`) séparés | Arêtes `data` et `trigger` (D1089) | Confirmé |
| Contrôle `error` ou `warn` | Contrôle bloquant ou en alerte (D576, D1194) | Confirmé |
| Lignage arrêté à la colonne | Provenance par objet, par propriété et par lien (D184, D1066) | PNeX est devant |
| Aucun droit sur le lignage | Voisins cachés, comptés, jamais nommés (D1089) ; marquages (D802) | PNeX est devant |

**Constat.** Le modèle de PNeX tient. Les trous sont aux bords : l'arête elle-même, le nom d'une Table externe et le run d'un outil externe.

## 2. Les trous

| N° | Constat | Preuve côté PNeX | Réponse |
|---|---|---|---|
| 1 | Une sortie reçoit toutes les entrées du job, même sans rapport. OpenLineage l'appelle le produit cartésien et le corrige par la facette `lineage` | `pipeline_engine/mod.rs` : `Exec.read` grandit à chaque étape `sql`, et chaque `write` reçoit l'ensemble entier. Une Table hérite alors de marquages sans raison (D802) | D1221 |
| 2 | Un filtre, une jointure ou un tri influence la sortie sans la composer. OpenLineage garde ces arêtes, en `INDIRECT` | D1192 les écartait au niveau des colonnes | D1222 |
| 3 | Un job sans sortie connue (alerte) ou sans entrée connue (appel d'API) reste dans le graphe | `lineage_edges` prévoyait une Table de chaque côté : ni job, ni type d'objet | D1223, D1224 |
| 4 | Deux outils donnent le même nom à la même Table, ou déclarent un alias (`symlinks`) | `external_ids` : une identité par système, 255 caractères. Un chemin S3 et un nom Glue n'y tiennent pas ensemble | D1225 |
| 5 | Un run arrive en plusieurs événements partiels. Les entrées viennent au début, les sorties à la fin | Aucun endroit prévu pour les réunir | D1226 |
| 6 | Une arête déclarée (`JobEvent`) et une arête observée (`RunEvent`) suivent deux règles : remplacer, ou cumuler | `seen_at` seul : une arête fausse ne disparaît jamais | D1227 |
| 7 | Une facette peut porter un secret : variables d'environnement, paramètres, code, trace d'erreur | « Réception OpenLineage » tenait en une ligne | D1228 |
| 8 | Une sortie connaît son run | `dataset_transactions` a `pipeline_ref` et `pipeline_version`, mais pas le run | D1229 |

## 3. Facettes : ce que PNeX en fait

| Facette | Lecture par PNeX |
|---|---|
| `schema` | Colonnes de la Table externe |
| `lineage`, `columnLineage` | Arêtes de Tables et de colonnes |
| `symlinks`, `lifecycleStateChange` | Alias, renommage, disparition |
| `parent`, `jobType`, `nominalTime` | Contenance, traitement par lots ou continu, heure prévue |
| `outputStatistics`, `inputStatistics`, `dataQualityMetrics` | Volume et profil |
| `dataQualityAssertions` | Résultat d'un contrôle externe, qui alerte |
| `documentation` | Description, si elle est vide |
| `ownership`, `tags` | Proposition (responsable, terme, marquage) |
| `sql` | Lignage du SQL client, littéraux retirés |
| `errorMessage` | Première ligne du message, sans la trace |
| `datasetVersion`, `datasetType`, `catalog`, `dataSource`, `storage`, `hierarchy` | Détails de la Table externe |
| `sourceCodeLocation` | Lien affiché, jamais suivi par le serveur |
| `environmentVariables`, `sourceCode`, `executionParameters`, `test` | Refusées : elles peuvent porter un secret ou des lignes |
| Facette inconnue | Ignorée, son nom est compté |

## 4. Formes à ne pas reprendre

- **Le produit cartésien par défaut.** PNeX le marque « supposé » au lieu de le montrer comme un fait.
- **Deux facettes pour le même lignage** (`columnLineage` et `lineage`), gardées pour l'ancien format. PNeX lit les deux et garde une seule forme.
- **Le drapeau `masking` comme preuve.** Il dit que l'outil croit avoir masqué. Il ne retire aucun marquage (D802).
- **Un agent par moteur dans le cœur.** Les intégrations Spark, Airflow, dbt et Flink existent et tournent chez le client. PNeX reçoit leurs événements.
