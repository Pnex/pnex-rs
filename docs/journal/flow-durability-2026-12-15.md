# Perte d'événements d'un flow : PneX face à Apache NiFi (2026-12-15)

## Résumé

Shan veut reprendre les idées utiles d'Apache NiFi (Apache-2.0). NiFi déplace des données entre systèmes et garde chaque message sur disque. Ce banc compare la perte d'événements après un arrêt brutal. PneX a perdu 33 % des événements quand le flow avait du retard. NiFi n'en a perdu aucun. La spec qui en découle est dans `flow-engine.md` §3.12.

## Méthode

Le script est `benches/flow-durability/run.py`. Les deux moteurs ont la même forme : une entrée, un appel HTTP à la fois, un collecteur qui compte les événements.

- **PneX** : `dataset_trigger`, puis `named_request`. Le banc publie sur le canal Valkey de l'org, comme le serveur.
- **NiFi** : `ListenHTTP`, puis `InvokeHTTP`. L'émetteur recommence un envoi refusé.
- **Arrêt** : `SIGKILL` à la moitié des envois, puis redémarrage immédiat.
- **Contrôle** : un événement doit traverser toute la chaîne avant la première mesure.

## Résultats

Machine : Intel Core Ultra 7 255H, 16 cœurs. Une seule exécution par scénario.

| Scénario | Moteur | Envoyés | Publiés sans abonné | Acceptés puis perdus | Doublons | Mémoire au plus haut |
|---|---|---|---|---|---|---|
| Arrêt, 100 événements/s, le flow suit | PneX | 2 000 | 2 | 0 | 0 | 46 Mo |
| | NiFi | 2 000 | 0 | 0 | 0 | 1 335 Mo |
| Arrêt, 1 000 événements/s, le flow a du retard | PneX | 10 000 | 18 | **3 303** | 0 | 48 Mo |
| | NiFi | 10 000 | 0 | 0 | 1 | 1 441 Mo |
| Consommateur lent, 5 ko, sans arrêt | PneX | 20 000 | 0 | 0 | 0 | 148 Mo |
| | NiFi | 20 000 | 0 | 0 | 0 | 1 526 Mo |

## Lecture

- **Retard** : les messages en attente vivent seulement dans la mémoire du runtime. Un arrêt les perd tous.
- **Absence d'abonné** : le banc redémarre le runtime aussitôt. Le superviseur attend avant de relancer, donc la perte réelle est plus haute.
- **Cause côté serveur** : `services/data_builds.rs` marque ou supprime un événement après `PUBLISH`. Il ne regarde pas le nombre d'abonnés. La file PostgreSQL existe donc déjà, mais le dernier saut la perd.
- **Fin de run d'agent** : `services/agent_chains.rs` réclame l'événement avant de le publier. Un commentaire `shortcut:` du code note cette limite.
- **Mémoire** : PneX utilise 10 à 30 fois moins de mémoire que NiFi. La correction doit garder cet avantage.
- **Doublon** : NiFi livre au moins une fois. Un arrêt entre l'appel et l'acquittement rejoue l'événement.

## Limites du banc

- Le runtime PneX est un binaire de debug. Les durées ne se comparent donc pas, et ce constat n'en donne aucune.
- `SIGKILL` arrête le processus, pas la machine. Une coupure de courant n'est pas testée.
- La mémoire de PneX est celle du processus. Celle de NiFi est celle du conteneur.
- L'archive de contenu de NiFi est désactivée. Sinon, NiFi suspend ses écritures sur un disque rempli à plus de la moitié.

## Idées de NiFi

| Idée | Verdict |
|---|---|
| Garder un message jusqu'à la fin de son traitement | **À reprendre** : `flow-engine.md` §3.12 |
| Montrer la file de chaque lien et son remplissage | À reprendre ensuite. Les compteurs par nœud existent dans `pnex-flow-core` |
| Rejouer un événement choisi dans l'historique | Possible après §3.12, qui garde les événements 7 jours |
| Garder le contenu des messages sur le disque local | Écarté : PneX garde son état dans PostgreSQL, et un flow peut changer de worker |
| Faire passer les gros volumes par les flows | Écarté : D998 |
