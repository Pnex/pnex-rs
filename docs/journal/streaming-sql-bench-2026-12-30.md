# Banc du SQL en flux : Arroyo et Iggy (2026-12-30)

## Résumé

Ce constat mesure Arroyo (D1059) avec Iggy comme source et comme sortie (D1128). Arroyo passe les essais d'arrêt brutal, de purge et de redémarrage d'Iggy. Il n'est pas nécessaire de forker Arroyo. Trois règles sortent des essais : la durée de garde d'un sujet, la surveillance du processus et l'écriture idempotente du résultat.

## Matériel d'essai

- Machine de développement, partagée avec d'autres builds. Les temps varient donc d'un essai à l'autre.
- Arroyo construit depuis la PR #1259 du dépôt officiel, commit `4d8e5fa6`, sans modification. La version 0.16 publiée n'a pas de connecteur Iggy.
- Serveur Iggy 0.10.0, client Rust `iggy` 0.12.0.
- Requête : une fenêtre de 2 secondes par clé, sur 10 clés, avec un compte et une somme. Débit : environ 10 000 messages par seconde sur deux partitions.

## Iggy

| Mesure | Résultat |
|---|---|
| Repos, réglage par défaut | 352 Mo, 8,5 % d'un CPU |
| Repos, `IGGY_SHARDING_CPU_ALLOCATION=1` | 59 Mo, 0,9 % d'un CPU |
| Écriture, messages de 200 octets | environ 1,06 million par seconde |
| Délai entre envoi et réception | médiane 0,85 ms, p99 2,2 ms |
| Le même délai avec Valkey | médiane 0,48 ms, p99 1,6 ms |
| Délai avec écriture forcée sur le disque | médiane 19 ms, p99 62 ms |
| Retour en écriture après un redémarrage | 15 à 16 s |

Iggy utilise `io_uring`. Le profil seccomp par défaut de Docker le bloque : le conteneur demande `seccomp=unconfined`.

## Arroyo

| Essai | Fenêtres attendues | Justes | Fausses | Répétées |
|---|---|---|---|---|
| Arrêt brutal, puis reprise | 180 | 180 | 0 | 0 |
| Redémarrage d'Iggy pendant la requête | 110 | 110 | 0 | 0 |
| Purge des messages attendus par la reprise | 190 | 150 | 20 | 10 |

- **Purge** : la requête repart au plus ancien message restant. Elle ne signale pas la perte. Vingt fenêtres manquent et vingt sont incomplètes : leurs messages n'existent plus.
- **Iggy absent au démarrage** : la tâche échoue après 10 s. Arroyo attend ensuite `task-startup-time` (2 minutes par défaut) avant de relancer. Avec 20 s, la requête repart seule.
- **Fin d'un flux** : une fenêtre se ferme quand un message plus récent arrive dans un lot suivant. La dernière fenêtre d'un flux qui se tait reste donc ouverte.
- **Répétitions** : la sortie Iggy garantit « au moins une fois ». Un arrêt peut répéter une fenêtre, avec les mêmes valeurs.
- **Mémoire** : 119 Mo pour un flux de 100 000 événements par seconde (version 0.16, source interne). Le binaire de la PR fait 378 Mo avec ses symboles.
- **Processus** : `arroyo run` lance un second processus. Un arrêt du premier seul laisse le second écrire. L'arrêt doit viser le groupe entier.
- **Réseau** : Arroyo écoute par défaut sur toutes les interfaces. Six réglages `ARROYO__*__BIND_ADDRESS` le limitent à `127.0.0.1`.
- **Sécurité** : une requête libre peut déclarer une table sur un fichier local. PNeX doit donc écrire lui-même les sources et les sorties.

## Non vérifié

- Un état sur S3 pendant une longue durée. Un essai a bloqué une fois sans message, sans se reproduire.
- Plusieurs requêtes en même temps, un état de plusieurs Go, un débit de production.
- Iggy sous le profil seccomp par défaut de Kubernetes.
