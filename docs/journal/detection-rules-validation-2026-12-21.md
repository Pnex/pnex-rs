# Règles de détection : ce qui reste à valider (2026-12-21)

## Résumé

Les huit lots des règles de détection (DR1 à DR8, D1453 à D1477) sont codés et poussés sur `main`. Leurs tests automatiques passent. Ce journal liste ce que ces tests ne prouvent pas : les mesures en charge, les essais sur une vraie org et les choix qui reviennent à Shan. Le fonctionnement est décrit dans `docs/architecture/detection-rules.md`.

## Déjà prouvé

| Point | Preuve |
|---|---|
| Tests automatiques | Les 8 jobs de la CI passent sur `4192ef24` |
| Moteur seul | 118 000 événements par seconde avec 1 815 règles, 95 000 avec 3 048, sur 16 cœurs |
| Règles ATR | 749 reprises sur 849. Chacune trouve les attaques données par son auteur |
| Fausses alertes ATR | Sur 103 pages d'aide sans attaque : 1 page avec les 47 règles `stable`, 7 avec les 749 |
| Écrans DR6 à DR8 | Parcourus en français et en anglais, sur ordinateur et téléphone. Le parcours a trouvé quatre défauts, corrigés le même jour |
| Import des règles ATR | La version publiée donne 734 règles, dont 46 `stable`. Le reste de ce journal compte la branche principale du projet : 749 et 47 |

## À valider par une mesure

| N° | Point | Comment le valider | Réussi si |
|---|---|---|---|
| V1 | 100 000 événements par seconde à travers Kafka | Remplir un topic avec un mélange réel d'événements, puis le faire lire par un outpost avec 3 000 règles | Le retard du flux ne grandit pas pendant 10 minutes |
| V2 | Constat en moins d'une minute | Envoyer un événement d'attaque pendant V1, puis lire l'heure du constat | Moins de 60 secondes entre l'événement et la proposition |
| V3 | Enchaînements en charge | Rejouer V1 avec 20 enchaînements actifs, puis redémarrer l'outpost | Aucun constat perdu ni double |

## Banc d'essai (demande de Shan, 2026-12-21)

Shan veut valider l'ensemble sur un vrai banc : un petit OpenStack, beaucoup de volume, puis l'observation de ce qui se passe. Le banc n'est pas monté.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  OS[Petit OpenStack] -->|journaux et audit| K[Kafka]
  G[Générateur de volume] -->|événements de fond| K
  A[Attaques jouées] -->|sur les machines du banc| OS
  K --> O[Outpost avec les règles]
  O -->|constats| P[PneX]
  P --> V[À valider et dossiers]
```

- **OpenStack** donne de vrais événements : connexions, machines créées ou supprimées, réseau changé, journaux Linux des machines.
- **Le générateur** donne le volume. Un petit OpenStack ne produit pas 100 000 événements par seconde à lui seul.
- **Les attaques jouées** ont une heure et un résultat connus. Elles disent ce que les règles trouvent et ce qu'elles manquent.

| Étape | Contenu | Valide |
|---|---|---|
| B1 | OpenStack sur un nœud, trois machines virtuelles, journaux envoyés à Kafka, outpost branché | V8 |
| B2 | Dix attaques jouées, sans volume : constats trouvés, manqués et en trop | V8 |
| B3 | Volume par paliers : 10 000, 50 000, puis 100 000 événements par seconde, avec les attaques de B2 | V1, V2 |
| B4 | Pannes pendant B3 : outpost redémarré, Kafka coupé, disque plein | V3 |

À chaque palier, relever le retard du flux, le processeur, la mémoire, le délai du constat et les constats perdus ou doubles.

Choix de Shan (2026-12-21) : le banc tourne dans le cloud, à l'échelle, jamais sur le poste de développement.

| Rôle | Machines | Besoin |
|---|---|---|
| OpenStack | 1, puis 3 pour l'échelle | Virtualisation imbriquée, ou serveur dédié |
| Kafka | 3 | Disques rapides et réseau de 10 Gbit/s |
| Générateur | 1 ou 2 | Séparé de l'outpost, sinon les deux se gênent |
| Outpost | 1 | 16 cœurs, comme la mesure du moteur seul |
| PneX et PostgreSQL | 1 ou 2 | Séparés de l'outpost |

- Décrire le banc en code : il se monte pour une mesure, puis se détruit. Une machine oubliée coûte chaque jour.
- N'y mettre aucune donnée réelle et aucun secret d'un autre environnement.
- Garder les machines dans un réseau privé. Les attaques jouées visent seulement les machines du banc.

À trancher avant B1 : le fournisseur, le budget maximal, et l'outil qui installe OpenStack.

## À valider sur une vraie org

| N° | Point | Comment le valider | Réussi si |
|---|---|---|---|
| V4 | Installation du pack `detection` 1.2.0 | Dans l'org de démo du cluster de dev, mettre le pack à jour, puis lancer ses trois imports | Les règles arrivent désactivées et le pack n'a pas de `blocked_by` |
| V5 | Surveillance de l'assistant | Activer les règles `atr.stable`, puis demander à l'assistant de lire un mail qui contient une injection et de créer un flow | La création attend une confirmation, qui nomme la règle et son auteur |
| V6 | Surveillance d'un agent interne | Refaire V5 avec un agent en mode `autonomous` | L'écriture attend dans « À valider » |
| V7 | Fausses alertes au quotidien | Laisser les règles `atr.stable` actives pendant une semaine de travail normal | Les rejets restent rares. Sinon, ajouter une exception |
| V8 | Flux réel d'un client | Brancher un flux Windows ou Linux, puis lire « Champs jamais vus » | Les champs lus par les règles actives sont tous vus |

## À décider par Shan

- **Q-DR1** : le pipeline suit les versions publiées, pas la branche `master`. Ce choix est retenu, Shan peut le changer.
- **Q-DR2** : que fait PneX si le projet `rsigma` s'arrête ?
- **Q-DR4** : fouiller le passé chez le client avec la même règle ?

Le détail de ces questions est dans `detection-rules.md` §7.

## Limites connues

- Au plus 149 des 749 règles ATR tournent ensemble. Si une règle activée ne peut pas tourner, chaque écriture d'un agent attend une personne.
- Les agents `hosted` et les clients MCP ne sont pas surveillés.
- Le doute dure un tour de l'assistant ou un run. Une écriture faite avant le constat reste faite.
- Les cas de test de SigmaHQ (`regression_data`) n'arrivent pas dans `spec.tests`.
- Un enchaînement « moins de », une moyenne ou un centile est refusé.

## Suivi

Écrire le résultat dans ce tableau à chaque validation.

| N° | État | Date | Résultat |
|---|---|---|---|
| V1 | ouvert | | |
| V2 | ouvert | | |
| V3 | ouvert | | |
| V4 | ouvert | | |
| V5 | ouvert | | |
| V6 | ouvert | | |
| V7 | ouvert | | |
| V8 | ouvert | | |
