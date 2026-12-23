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

## Essais locaux de bout en bout (2026-12-16)

Test `crates/pnex-backend/tests/large_volume.rs` : collecte d'un CSV par HTTP, lecture, un regroupement SQL, écriture de deux Tables Iceberg. Le worker est le vrai binaire. Les builds sont en mode debug : les durées n'ont pas valeur de mesure.

| Fichier | Pool du worker | Regroupement | Pic du serveur | Pic du worker | Résultat |
|---|---|---|---|---|---|
| 300 Mo | 512 Mo | simple, 1 000 groupes | 395 Mo | 300 Mo | juste |
| 1 Go | 512 Mo | simple, 1 000 groupes | 412 Mo | 395 Mo | juste |
| 1 Go | 512 Mo | en deux temps, 15 millions de groupes | 392 Mo | 654 Mo | juste |
| 200 Mo | 3 Go | `count(*)` et `count(DISTINCT id)` | 391 Mo | 592 Mo | juste |
| 1 Go | 3 Go | `count(*)` et `count(DISTINCT id)` | 408 Mo | 2 430 Mo | juste |
| 1 Go | 512 Mo | `count(*)` et `count(DISTINCT id)` | 394 Mo | 2 312 Mo | `pipeline-memory-exceeded` |
| Archive zip réelle de GLEIF, environ 500 Mo (5 Go décompressée) | 3 Go | aucun | 406 Mo | 674 Mo, pendant `unpack` | 3 392 216 lignes écrites, en 5 min 17 s |

Essais avec le worker en mode release et un regroupement en deux temps (un groupe par ligne), pool de 512 Mo :

| Fichier | Allocateur du worker | Pic du serveur | Pic du worker | Durée |
|---|---|---|---|---|
| 1,5 Go | glibc | 396 Mo | 881 Mo | 86 s |
| 5 Go | glibc | 393 Mo | 1 005 Mo | 282 s |
| 1,5 Go | jemalloc | 402 Mo | 711 Mo | 87 s |
| 5 Go | jemalloc | 400 Mo | 581 Mo | 288 s |

- Le débordement sur disque de ce regroupement suit le fichier : 856 Mo pour 1,5 Go, 3 784 Mo pour 5 Go.
- Avec glibc, une étape garde la mémoire que l'étape d'avant a libérée. Le worker emploie donc jemalloc, comme le serveur.
- Le pic du serveur ne suit pas la taille du fichier.
- Le pic du worker est borné par son pool, sauf pour `count(DISTINCT …)` à côté d'un autre agrégat. Cette forme ne déborde pas sur disque et dépasse le pool. La règle est dans `pipelines.md` §3.8.
- Ces tailles ne prouvent pas le comportement au-delà de 5 Go. Le banc GV0 le mesure.
- RustFS 1.0.0-rc.2 garde les objets supprimés quelques minutes dans sa corbeille interne (5,6 Go après l'essai GLEIF). Le disque de la phase B doit compter cette place en plus.
- PyIceberg et DuckDB lisent la Table de 14 925 373 lignes, avec autant d'identifiants distincts.

## Banc GV0, phase A (2026-12-16)

Code : `55b6af49`, en mode release. VM dédiée : 16 vCPU, 32 Go de mémoire, 2,7 To de disque. Stockage : Object Storage de Scaleway, même région. Pool du worker : 3 Go. Débordement : 20 Go au plus. Un seul worker.

| Essai | Lignes écrites | Durée | Pic du serveur | Pic du worker | Débordement |
|---|---|---|---|---|---|
| 7,5 Go | 111 940 298 | 5 min 42 s | 316 Mo | 334 Mo | 0 |
| 75 Go | 1 119 402 985 | 45 min 59 s | 322 Mo | 345 Mo | 0 |
| 7,5 Go, un groupe par ligne | 111 940 298 | 4 min 16 s | 318 Mo | 1 268 Mo | 4 274 Mo |
| 7,5 Go, worker tué pendant `read`, puis pendant `write` | 111 940 298 | 6 min 48 s | 317 Mo | 329 Mo | non mesuré |

- Le pic de mémoire et le débordement ne montent pas entre 7,5 Go et 75 Go. Le test a vérifié le nombre de lignes et de groupes à chaque essai.
- Après l'arrêt brutal du worker, le run reprend et donne le même nombre de lignes.
- Le débit total est de 27 Mo/s à 75 Go. Le débit de la collecte varie : Scaleway reçoit environ 150 Mo/s, puis met 20 à 40 s à confirmer une partie. La fenêtre TCP du serveur S3 est alors pleine. La collecte envoie une partie à la fois : chaque attente l'arrête.
- Non joués : 750 Go, source sans `Range`, source en gzip, coupure du réseau, arrêt du serveur, petites archives (GDELT), phase B sur RustFS, essai de référence sur le code d'avant GV1.

## Protocole du banc GV0

Ce protocole vient de `pipelines.md` §7 (déplacé le 2026-12-23).

Le worker a 4 Go de mémoire et 20 Go d'`emptyDir` (`PNEX_PIPELINE_SPILL_MAX_GB` à 20, car son défaut est 50). Le build, la stack et le banc tournent sur une VM dédiée, jamais sur le poste de Shan (choix de Shan, 2026-12-15).

| Élément | Valeur | Raison |
|---|---|---|
| Processeur | 16 vCPU | Build et worker en parallèle |
| Mémoire | 32 Go | `scripts/guarded.sh` réserve 16 Go et refuse un build sous 8 Go |
| Disque | 3 To, SSD | Sert les deux phases. La phase A seule demande 1 To |
| Emplacement | Même région que le bucket de la phase A | Sinon le banc mesure le réseau, pas PNeX |
| Système | Linux avec systemd, Docker | `scripts/guarded.sh` crée un scope systemd |

| Phase | Stockage S3 | Place | Ce qu'elle prouve |
|---|---|---|---|
| A, en premier | Object Storage de Scaleway, un bucket dédié | VM : fichier source et débordement. Bucket : 1,3 To environ à 750 Go | Le moteur tient le volume sur un S3 réel, avec ses vraies limites d'envoi |
| B | RustFS sur la VM | VM : 2 To environ | Le stockage livré avec PNeX tient le même volume (Q-O5) |

Préparation de la phase A :

1. Créez des clés S3 limitées au bucket du banc. Ne les mettez jamais dans le dépôt.
2. Videz le bucket après chaque essai.

Le test `crates/pnex-backend/tests/large_volume.rs` joue l'essai complet à la taille demandée. Il fabrique le CSV à la volée, sans le garder sur disque. Il refuse un résultat faux et affiche les pics de mémoire :

```bash
docker compose up -d postgres valkey rustfs rustfs-init   # la stack de test
scripts/guarded.sh cargo build --release -p pnex-pipeline-worker
export TEST_DATABASE_URL=postgres://pnex:pnex@localhost:5432/pnex_test
export PNEX_WORKER_BIN=$PWD/target/release/pnex-pipeline-worker
export PNEX_PIPELINE_SPILL_MAX_GB=20
# Phase A seulement. Les clés viennent de la console S3, limitées à ce bucket.
export PNEX_BENCH_S3_ENDPOINT=… PNEX_BENCH_S3_REGION=… PNEX_BENCH_S3_BUCKET=…
export PNEX_BENCH_S3_ACCESS_KEY=… PNEX_BENCH_S3_SECRET_KEY=…
PNEX_TRIAL_MB=7500,75000,750000 scripts/guarded.sh cargo test --release -p pnex-backend \
  --test large_volume -- --ignored --nocapture
```

Essais :

1. Lancez le test aux trois tailles : 7,5 Go, 75 Go et 750 Go.
2. Refaites l'essai à 7,5 Go avec une source sans `Range`, puis en gzip.
3. Mesurez le pic de mémoire, le pic de disque et la durée, pour la collecte, la lecture et un `GROUP BY`.
4. Refaites l'essai à 7,5 Go avec `PNEX_TRIAL_EVERY_ROW=1`. Ce regroupement crée un groupe par ligne et déborde sur disque.
5. Coupez le réseau, puis arrêtez le pod, au milieu de chaque phase. Comparez le résultat à celui d'un essai sans coupure.
6. Refaites l'essai sur une source à beaucoup de petites archives (GDELT), pour `unpack` et les tranches groupées.

Le banc réussit si le pic de mémoire et le pic de disque ne montent pas entre les trois tailles.

Un regroupement avec un groupe par ligne fait exception : son débordement suit la taille du fichier. Il fait 0,76 fois le CSV dans les essais locaux. Avec 20 Go de débordement, cette forme s'arrête donc vers 25 Go de CSV. Le calcul réparti (GV6) ou un disque plus grand lève cette limite.

Un essai du code d'avant GV1 (`main` au 2026-12-15), à 3 Go, sert de référence : ce code refuse un CSV de plus de 4 Go. Le rapport va dans `docs/journal/`.

**Attention :** en phase B, l'essai à 750 Go demande 2 To environ sur le disque de la VM. Vérifiez la place avant de le lancer, et purgez l'essai précédent.

Constat du banc : la collecte envoie une partie à la fois. Une confirmation lente du stockage S3 l'arrête. Plusieurs envois en parallèle lèvent cette limite, au prix de 64 Mio de mémoire par partie.
