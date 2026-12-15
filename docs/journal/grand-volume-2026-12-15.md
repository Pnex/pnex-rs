# Grand volume : constats avant le chantier (2026-12-15)

Spécification : `docs/architecture/pipelines.md` §3.18, D1297–D1310. Les constats externes viennent du PRD de Shan. Ils n'ont pas été revérifiés à l'intégration.

## Constats externes

- **Plateforme de référence (D552).** Le brut y est un jeu de fichiers sans schéma sur un stockage objet. L'ingestion y transforme très peu. Une synchronisation de fichiers y est une seule transaction : un échec annule tout. Sa documentation conseille des ajouts limités en nombre de fichiers. Elle prévient que le filtre des fichiers déjà lus relit toute la source. Elle ne décrit aucune reprise au milieu d'un fichier. Elle propose plusieurs moteurs selon la taille, avec des fonctions différentes.
- **Ballista.** Son numéro de version suit DataFusion. La dernière version publiée est la 54.1 (août 2026). Le worker fixe DataFusion à 55.3. Ballista écrit ses échanges entre étapes sur disque, ce qui convient au traitement long.
- **`datafusion-distributed`.** Bibliothèque de flux Arrow Flight entre machines, pour des questions courtes. La tolérance de panne n'est pas un but du projet.
- **Sail.** Remplaçant de Spark en Rust sur DataFusion, en version antérieure à la 1.0. C'est un produit à déployer, pas une brique à lier.
- **Object Storage de Scaleway.** Un envoi multipart y a 1 000 parties au plus, de 5 Mo à 5 Go chacune. Un objet y fait 5 To au plus.

## Code relu à l'intégration

- Le plafond de 500 Mo (`DOWNLOAD_MAX_BYTES`) vaut pour l'étape `connector` seulement. Un `fetch` va à 4 Go, et à 64 Go avec `stream` (tar lu à la volée, sans copie).
- `blob.rs` passe sur disque local au-delà de 4 Mio. `read.rs` réécrit chaque fichier en Arrow IPC sans compression. `read_sheet` charge le tableur entier, puis le convertit en CSV en mémoire.
- Le worker lit et écrit déjà S3 avec `object_store`. Une étape y dure 10 min au plus (`STEP_TIMEOUT`), même si `PNEX_PIPELINE_TRANSFORM_TIMEOUT_SECS` vaut plus.
- Le serveur écrit S3 par parties de 8 Mio (`S3Store::writer`). Avec 1 000 parties au plus, un objet s'arrête donc à 7,8 Gio chez Scaleway.
- GLEIF (D1271) n'attend pas ce chantier. Le fichier des entités fait 516 Mo en zip et 5,1 Go décompressé. Un correctif du même jour lit le CSV dans son zip. Le lot GV4 retire ce chemin.
