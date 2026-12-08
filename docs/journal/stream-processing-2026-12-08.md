# Moteur de flux sans service à côté (2026-12-08)

## Résumé

D1059 a choisi Arroyo pour un résultat en secondes sur un flux continu. Arroyo est un service à déployer à côté de PneX. Shan ne veut pas de ce service (2026-12-08), comme pour la télémétrie froide (D1126). Cette étude cherche un moteur de flux qui tourne dans un processus PneX existant. Elle recommande DataFusion seul en flux ordonné, et garde LaminarDB en réserve.

## Concepts

- **Fenêtre** : intervalle de temps sur lequel un agrégat se calcule (`TUMBLE` fixe, `HOP` glissante, `SESSION` par inactivité).
- **Watermark** : temps d'événement sous lequel le moteur ne reçoit plus de ligne. Il ferme une fenêtre quand les lignes arrivent dans le désordre.
- **Moteur embarqué** : bibliothèque Rust liée dans un binaire PneX. Elle ne demande aucun déploiement en plus.
- **Flux ordonné** : lignes qui arrivent triées par temps. DataFusion émet alors chaque groupe dès que le groupe suivant commence.

## Candidats

Relevé du 2026-12-08 sur GitHub et crates.io. Le worker fixe DataFusion à `=55.3.0` et Arrow à 59.

| Candidat | Forme | Licence | Activité | DataFusion | Verdict |
|---|---|---|---|---|---|
| DataFusion seul (flux ordonné) | déjà dans le worker | Apache-2.0 | active | 55.3 | **Retenu pour commencer** |
| LaminarDB (`laminar-db` 0.45.5) | bibliothèque ou serveur | Apache-2.0 | créé en 2026-01, poussé le 2026-12-07 | `=55.2.0` | **Réserve** |
| Feldera `dbsp` 0.395 | bibliothèque | MIT ou Apache-2.0 | active | non | Écarté : le SQL passe par un compilateur Java (D553). L'API Rust seule perd le SQL de D572 |
| differential-dataflow | bibliothèque | MIT | active | non | Écarté : pas de SQL |
| Arroyo 0.16 | service | Apache-2.0 | active | fork de la 54, crates non publiés | Écarté : service à côté. L'embarquer revient à vendorer un fork |
| ArkFlow 0.6 | service | Apache-2.0 | active | 54 | Écarté : service à côté |
| Denormalized | bibliothèque | Apache-2.0 | dernier push 2024-12 | — | Écarté : abandonné |
| RisingWave | service | Apache-2.0 | active | non | Écarté : service à côté |

## DataFusion seul : ce qu'il fait déjà

DataFusion lit une source sans fin si rien dans le plan ne bloque. Deux opérateurs font des fenêtres :

- un `GROUP BY` sur une clé triée à la source émet chaque groupe dès que la clé change. `GROUP BY date_bin('10 seconds', ts)` donne ainsi une fenêtre fixe ;
- `BoundedWindowAggExec` calcule une fonction `OVER (... RANGE ...)` en gardant seulement les lignes du cadre. Cela donne une moyenne glissante.

DataFusion n'a pas de watermark général. L'entrée doit donc arriver triée. Un tampon borné trie les lignes en retard de quelques secondes, puis rejette les plus vieilles. L'état vit en mémoire. Au redémarrage, le moteur reprend depuis la dernière fenêtre écrite dans la Table.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  S[Source continue] --> T[Tampon de tri borné]
  T --> Q[SQL DataFusion du worker]
  Q --> W[Table]
  W --> E[dataset_trigger]
  E --> F[Flow]
```

Ce que ce choix ne fait pas :

- pas de fenêtre par session ;
- pas de jointure de deux flux en désordre ;
- une ligne trop en retard est perdue (le moteur la compte) ;
- une fenêtre en cours est perdue si le worker s'arrête.

## LaminarDB : la réserve

LaminarDB a les fenêtres `TUMBLE`, `HOP` et `SESSION`, les watermarks et des checkpoints sur S3. Il s'embarque avec `cargo add laminar-db`. Il repose sur Arrow 59 et DataFusion 55, comme le worker. Trois risques empêchent de le choisir aujourd'hui :

- un seul mainteneur a écrit presque tous les commits (786 sur environ 800) ;
- le projet est en pré-1.0 et a moins d'un an ;
- il fixe DataFusion à `=55.2.0`. Le worker fixe `=55.3.0`. Cargo ne peut pas lier les deux sans aligner une version.

LaminarDB sert si un client veut des sessions ou des jointures de flux. Il sert aussi si l'état doit survivre à un arrêt.

## Où tourner

| Lieu | Pour | Contre |
|---|---|---|
| `pnex-pipeline-worker` | déjà déployé, mémoire bornée (§3.8), SQL d'utilisateur hors du serveur | le worker traite aujourd'hui des runs courts |
| serveur pnex-rs | même processus que le writer de D1126 | SQL d'utilisateur dans le serveur, DataFusion dans le binaire du serveur |

Recommandation : le worker. Le SQL d'un utilisateur ne doit pas pouvoir épuiser la mémoire du serveur.

## Questions pour Shan

- **Q-SP1** : DataFusion seul en flux ordonné dans le worker, avec LaminarDB en réserve ?
- **Q-SP2** : la règle « rien à côté » touche-t-elle aussi Ballista (D1058) et Apache Iggy (Q-O7) ?
- **Q-SP3** : quelle source alimente le flux : Valkey pub/sub, un webhook, ou un connecteur Kafka ou MQTT à écrire ?

## Sources

- https://github.com/laminardb/laminardb
- https://crates.io/crates/laminar-db
- https://github.com/ArroyoSystems/arroyo (`Cargo.toml`, fork `ArroyoSystems/arrow-datafusion`)
- https://github.com/feldera/feldera
- https://github.com/probably-nothing-labs/denormalized
- https://github.com/arkflow-rs/arkflow
- https://datafusion.apache.org/blog/2025/03/11/ordering-analysis/
- https://github.com/apache/datafusion/pull/4777

## Choix de Shan (2026-12-08)

Shan a retenu Arroyo en mode `arroyo run`. Le worker lance et surveille ce processus. Ce mode ne demande ni controller, ni API, ni Postgres : les métadonnées vont dans un SQLite local, et l'état va dans `--state-dir`. Aucun service n'est déployé à côté. Q-SP1 est donc tranchée. Le lot s'ouvre au premier client qui demande un résultat en secondes (D1059).

Avant le lot, il faut vérifier quatre points :

- l'état sur RustFS avec `--state-dir` (Q-O5) ;
- la mémoire d'un processus `arroyo run` sous un débit réel ;
- l'écart entre le SQL d'Arroyo et les règles de D572 ;
- le binaire Arroyo dans l'image du worker : `cargo deny`, taille et licence des dépendances.

Q-SP2 est tranchée (choix de Shan, 2026-12-08) : la règle « rien à côté » ne touche ni Ballista (D1058) ni Iggy (Q-O7). Ils restent des composants à part. Seule Q-SP3 reste ouverte.
