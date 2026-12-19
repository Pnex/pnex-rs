# Perte d'événements d'un flow après D1294 (2026-12-19)

## Résumé

Le banc du 2026-12-15 perdait 33 % des événements d'un flow en retard (`flow-durability-2026-12-15.md`). Avec D1294 (`flow-engine.md` §3.12), PneX ne perd plus aucun événement dans les trois scénarios.

## Méthode

Le script reste `benches/flow-durability/run.py`, avec la même machine et les mêmes scénarios. Deux points changent :

- Le banc garde les événements et le curseur, comme le serveur. Le runtime les lit et les acquitte par les routes `events/read` et `events/ack`.
- Le banc publie seulement le réveil sur Valkey.

Les tables `flow_events` et `flow_cursors` ne sont pas dans ce banc. `crates/pnex-backend/tests/flow_events.rs` les vérifie. NiFi n'a pas été relancé.

## Résultats

Une seule exécution par scénario, avec un binaire de debug.

| Scénario | Envoyés | Perdus | Doublons |
|---|---|---|---|
| Arrêt, 100 événements/s, le flow suit | 2 000 | 0 | 0 |
| Arrêt, 1 000 événements/s, le flow a du retard | 10 000 | 0 | 50 |
| Consommateur lent, 5 ko, sans arrêt | 20 000 | 0 | 0 |

## Lecture

- **Doublons** : un arrêt entre la fin d'un message et son acquittement rejoue l'événement. Le nombre reste sous la limite de 100 événements non finis (exigence 39).
- **Reprise** : le serveur du banc redonne les événements en lot. Le vrai serveur redonne un par un ceux qui n'étaient pas finis.
- **Mémoire** : le banc mesure le processus parent (44 Mo), pas celui du flow (D1339). Ce chiffre ne se compare donc pas à celui du 2026-12-15.
