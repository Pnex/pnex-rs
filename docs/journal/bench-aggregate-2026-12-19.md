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

Limites : le banc ne mesure ni le broker, ni le TLS, ni l'envoi des points à PneX. Le délai de détection n'est pas mesuré.
