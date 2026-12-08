# Mesure d'`iceberg-rust` 0.11 pour D1060

Relevé du 2026-12-08. Ce relevé est la première partie de la mesure Q-O1 (`operational-platform.md` §10, `pipelines.md` D1060). Il lit le code source publié d'`iceberg` 0.11.0 et de ses crates sœurs. Il ne fait pas encore tourner de code : la partie exécutable attend de la place sur le disque (voir « Reste à mesurer »).

## Résumé

- `iceberg` 0.11.0 est la dernière version publiée. Elle sait ajouter des fichiers (`fast_append`) et expirer des snapshots. Elle ne sait toujours pas remplacer des fichiers : une compaction Iceberg (D1116) reste impossible avec la version officielle.
- Les versions ne suivent pas le worker. `iceberg` 0.11 dépend d'Arrow et de Parquet 58, et `iceberg-datafusion` de DataFusion 54. Le worker est en DataFusion 55.3, avec Arrow 59.
- Ce décalage ne bloque pas l'écriture. Le worker écrit le Parquet avec ses propres versions. Le serveur enregistre ensuite chaque fichier dans Iceberg avec `DataFileBuilder`, qui est public. Le prix est une deuxième version d'Arrow dans l'arbre de dépendances.
- Le catalogue dans PostgreSQL existe (`iceberg-catalog-sql`), mais il dépend de sqlx 0.8. Le workspace est en sqlx 0.9.

## 1. Ce que la version 0.11 sait faire

| Besoin de PneX | `iceberg` 0.11.0 | Conséquence |
|---|---|---|
| `append` d'un pipeline (D569) | `Transaction::fast_append` | Possible |
| `snapshot` (remplacer toute la vue) | Pas d'overwrite | Impossible sans code à nous |
| Compaction (D1116) | Pas de `RewriteFiles`, pas de `replace` | Impossible avec la version officielle |
| Effacement (§3.11) : réécrire un fichier sans la personne | Pas de remplacement de fichier, pas de deletes | Impossible avec la version officielle |
| Expiration des snapshots (purge, D569) | `ExpireSnapshotsAction` | Possible |
| Catalogue dans PostgreSQL | `iceberg-catalog-sql` (`SqlBindStyle::DollarNumeric`) | Possible, avec sqlx 0.8 |
| Stockage S3 (RustFS) | `iceberg-storage-opendal`, ou un `StorageFactory` à nous | Possible |
| Catalogue REST (D1127) | `iceberg-catalog-rest` est un client, pas un serveur | Le serveur REST reste à écrire |

Les actions de transaction de la version 0.11 sont : `fast_append`, `expire_snapshots`, `replace_sort_order`, `update_schema`, `update_properties`, `update_statistics`, `update_location` et `upgrade_format_version`.

## 2. Versions face au workspace

| Dépendance | `iceberg` 0.11 | Workspace | Écart |
|---|---|---|---|
| Arrow | 58.4 | 59.3 (et 60.2 par une autre dépendance) | Une version majeure |
| Parquet | 58.4 | 59 | Une version majeure |
| DataFusion (`iceberg-datafusion`) | 54 | 55.3 (worker, fixé par `=`) | Une version majeure |
| sqlx (`iceberg-catalog-sql`) | 0.8 | 0.9 | Une version mineure, incompatible |
| Rust | 1.95 au moins | 1.100 | Aucun |

Le worker ne doit pas utiliser `iceberg-datafusion` : il ne lirait pas les mêmes types qu'`iceberg`. Le chemin sans conflit de types est le suivant :

1. Le worker écrit le fichier Parquet avec DataFusion 55, comme aujourd'hui.
2. Le serveur lit les statistiques du fichier (lignes, taille, bornes par colonne) avec son propre Parquet 59.
3. Le serveur remplit un `DataFile` avec `DataFileBuilder` et le valide avec `fast_append`.
4. Pour lire, le serveur demande les fichiers d'un snapshot à Iceberg. Le worker les lit comme aujourd'hui, avec une liste de clés S3.

La fonction d'`iceberg` qui convertit les métadonnées Parquet en `DataFile` (`parquet_to_data_file_builder`) n'est pas publique. PneX doit donc écrire cette conversion, une centaine de lignes environ.

## 3. Conséquences pour D1060

- La compaction (D1116), l'effacement et le `snapshot` demandent tous un remplacement de fichiers. La version officielle ne le fait pas. Migrer aujourd'hui casserait l'effacement : c'est une exigence légale.
- Le catalogue maison actuel garde donc sa place tant qu'un remplacement de fichiers n'existe pas dans Iceberg. La compaction codée le 2026-12-08 tourne sur ce catalogue. Seule son étape de validation change au passage à Iceberg.
- Les deux voies de Q-BD2 restent ouvertes :
  - attendre `RewriteFilesAction` dans la version officielle (PR #3046, epic #3702) ;
  - vendorer le fork RisingWave et `iceberg-compaction`, puis suivre leurs versions.

## Reste à mesurer

La partie exécutable demande un crate d'essai hors du workspace. `scripts/guarded.sh` refuse toute compilation sous 25 Go libres, et le disque en a 24 le 2026-12-08. Une fois la place libérée, l'essai doit mesurer ces points :

- un `fast_append` d'un fichier écrit par le worker, catalogue SQL dans PostgreSQL, stockage RustFS ;
- la lecture des fichiers d'un snapshot par le worker (DataFusion 55) ;
- le temps de validation d'un snapshot quand la Table a 10 000 fichiers ;
- la taille ajoutée au binaire du serveur par Arrow 58 et sqlx 0.8 ;
- le passage de `cargo deny` sur l'arbre d'`iceberg`.

## Sources

- Code source d'`iceberg` 0.11.0, `iceberg-datafusion` 0.11.0, `iceberg-catalog-sql` 0.11.0 (crates.io).
- `docs/journal/big-data-2026-12-07.md` §3.
