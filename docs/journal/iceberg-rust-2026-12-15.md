# Essai d'`iceberg-rust` 0.11 : remplacer des fichiers (D1060, D1312)

Essai du 2026-12-15. Il complète la lecture du code du 2026-12-08 (`iceberg-rust-2026-12-08.md`). Le programme d'essai est hors du dépôt.

## Résumé

- Le crate officiel `iceberg` 0.11.0 suffit. Il n'a pas d'action de remplacement, mais toutes ses briques sont publiques. Une action à nous tient en une soixantaine de lignes.
- Deux lecteurs externes, `pyiceberg` et DuckDB, relisent la Table sans erreur : après un ajout, un remplacement et une expiration.
- Attendre la version officielle n'est plus une voie sûre. La PR #3046 est fermée sans fusion depuis le 2026-12-08. Deux PR la reprennent (#3585 et #3300).

## Ce que l'essai a fait

1. Écrire des fichiers Parquet avec Arrow 59, la version du worker. Chaque colonne porte son identifiant Iceberg (`PARQUET:field_id`).
2. Ajouter deux fichiers, puis un troisième.
3. Remplacer les deux premiers fichiers par un seul (opération `replace`).
4. Expirer les anciens snapshots.
5. Relire chaque version avec un lecteur externe.

| Contrôle | Résultat |
|---|---|
| Lignes après le remplacement | 30 sur 30, sans doublon (`pyiceberg` et DuckDB) |
| Fichiers lus après le remplacement | Les deux attendus |
| Lecture des trois versions | 20, 30 et 30 lignes, comme attendu (`pyiceberg`) |
| Snapshots après l'expiration | 1 |

| Temps d'un commit, disque local | 10 000 fichiers | 100 000 fichiers |
|---|---|---|
| Ajout de tous les fichiers | 0,14 s | 0,95 s |
| Remplacement de 2 fichiers | 0,18 s | 1,26 s |

Le remplacement réécrit le manifeste qui nomme les fichiers. Un manifeste de taille bornée réduit donc ce temps.

## Ce que l'essai ne dit pas

- Le temps d'un commit sur S3. L'essai a écrit sur le disque local.
- Deux commits au même moment. Le verrou PostgreSQL de la Table les met à la suite.
- Les bornes par colonne d'un fichier (`lower_bounds`, `upper_bounds`). L'essai ne les a pas remplies.
- Le passage de `cargo deny` sur l'arbre d'`iceberg`, et la taille ajoutée au binaire du serveur par Arrow 58.

## Sources

- Code source d'`iceberg` 0.11.0 (crates.io).
- [PR #3046](https://github.com/apache/iceberg-rust/pull/3046), [PR #3585](https://github.com/apache/iceberg-rust/pull/3585), [PR #3300](https://github.com/apache/iceberg-rust/pull/3300).
