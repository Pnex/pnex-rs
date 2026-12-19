# Banc de l'agrégation des événements (2026-12-19)

But : vérifier que le crate `pnex-aggregate` tient la cible de 100 000 événements par seconde (`live-monitoring.md` Q-SV1).

| | |
|---|---|
| **Commande** | `cargo run --release -p pnex-aggregate --example throughput` |
| **Machine** | Portable de dev, 16 threads. Un autre build attendait son tour, aucun ne tournait |
| **Événements** | 200 000 connexions de 554 octets, 10 000 comptes, en mémoire |
| **Déclaration** | Par `user.name`, pas de 60 secondes, un compte filtré et une somme |

| Mesure | Résultat |
|---|---|
| Débit sur 1 thread, 10 passages | 1,77 à 1,84 million d'événements par seconde |
| Fermeture d'un pas de 20 000 points | 2 à 2,7 ms |

Conclusion : l'agrégation prend environ 6 % d'un thread à la cible. Elle ne limite pas SV2.

## Avec un vrai Kafka

| | |
|---|---|
| **Commande** | `cargo run --release -p pnex-aggregate --example kafka -- 127.0.0.1:19092 100000 60` |
| **Broker** | `apache/kafka:4.3.2`, un nœud, 4 CPU, 3 Go, 6 partitions, même machine, sans TLS |
| **Charge** | Générateur à 100 000 événements par seconde, 10 000 comptes, pas de 5 s, délai de grâce de 2 s |
| **Panne** | Le lecteur s'arrête à mi-parcours, après une écriture qu'il n'a pas validée. Un second reprend |

| Mesure | Résultat |
|---|---|
| Débit tenu | 100 003 événements par seconde, sans retard du lecteur |
| Événements envoyés et comptés | 6 000 000 et 6 000 000, écart 0 |
| Points connus après la fin de leur pas | 2,06 s en moyenne, 2,12 s au pire, sur 8 pas |
| Rattrapage, réglage par défaut du client | 27,5 s (119 000 par seconde) |
| Rattrapage, `fetch.queue.backoff.ms` à 10 | 3,1 s (573 000 par seconde) |

Constats pour SV2 :

- La pause par défaut du client Kafka est de 1 s quand sa file est pleine. L'outpost doit la régler à 10 ms.
- Un broker qui démarre répond `NotCoordinator` à la première lecture des positions. L'outpost doit réessayer.
- Un pas se ferme selon l'heure des événements lus, jamais selon l'horloge seule. Sinon, un lecteur en retard perd ses événements.
- `rdkafka` avec TLS se compile en binaire statique musl, en x86_64 et en aarch64.

Limites : le banc ne mesure ni le TLS, ni un broker distant, ni l'envoi des points à PneX. Il mesure le délai jusqu'au point calculé, pas jusqu'à l'alerte.
