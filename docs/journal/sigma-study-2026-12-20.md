# Étude de Sigma et de son écosystème (2026-12-20)

Constat daté, à la demande de Shan. Il nourrit `../architecture/detection-rules.md`. Dépôt lu : `SigmaHQ/sigma` au commit `5ba74f21` du 2026-12-19.

## 1. Contenu du dépôt

| Mesure | Valeur |
|---|---|
| Règles | 3 807 : 3 163 générales, 475 menaces récentes, 141 de recherche, 25 à compléter, 3 de conformité |
| État | 3 341 `test`, 362 `experimental`, 104 `stable` |
| Gravité | 177 critiques, 1 735 élevées, 1 523 moyennes, 343 basses, 29 informatives |
| Sources d'événements | 138. Les plus fréquentes : créations de processus Windows (1 427 règles), registre, fichiers, PowerShell, Linux (145), macOS (70), AWS (59), Azure, Okta, GitHub, Kubernetes |
| Techniques ATT&CK citées | 401 |
| Champs distincts | 408 |
| Opérateurs utilisés | 13 : `contains`, `endswith`, `all`, `startswith`, `re`, `windash`, `expand`, `cidr`, `i`, `base64offset`, `fieldref`, `wide`, `base64` |
| Enchaînements | 0. Le format existe dans la spécification seulement |
| Cas de test | 474 événements JSON, issus d'attaques jouées |
| Versions | Une par trimestre environ, en archives avec une empreinte SHA-256 |

**Licence.** La spécification est dans le domaine public. Les règles sont sous DRL 1.1 : usage commercial, modification et vente permis. Deux devoirs : garder l'auteur, le lien et la licence dans une copie, et citer l'auteur dans un message produit par une règle.

## 2. Mesure de `rsigma` 0.31.0

Bibliothèque Rust sous licence MIT, 1 thread, portable partagé avec d'autres compilations (charge de 17 sur 16 threads au plus). Programme de mesure hors dépôt.

| Mesure | Résultat |
|---|---|
| Règles lues et compilées | 3 807 sur 3 807, en 0,64 s |
| Cas de test vus | 470 sur 474 |
| Événement ordinaire de création de processus Windows, lecture JSON comprise | 113 000 par seconde |
| Événements d'attaque, sans lecture JSON | 19 000 par seconde |
| Mémoire au plus haut | 250 Mo |

- **Les 4 cas ratés viennent des noms de champs**, pas du moteur. Trois ont été lus : Windows écrit `New Value` ou `Threat Name`, la règle attend `NewValue` ou `ThreatName`, et un événement range ses valeurs dans une liste. Le quatrième est de la même source que deux autres et n'a pas été lu.
- **479 autres règles se déclenchent aussi** sur les 510 événements de test. Une attaque touche donc environ deux règles. Le regroupement par épisode est utile.
- **Limite** : un seul événement ordinaire, répété. Un mélange réel reste à mesurer (DR3).
- **Risque** : projet créé en février 2026, un auteur principal, 3 431 contributions sur environ 3 800.

## 3. Projets lus

Pages lues par trois agents le 2026-12-20. Les chiffres de performance viennent des éditeurs et n'ont pas été vérifiés.

| Projet | Idée retenue | Où |
|---|---|---|
| Documentation de Security Onion | Deux sortes de fenêtres : glissante pour un compte, complète et retardée pour « moins de » ou une moyenne. Avis si des résultats sont coupés | D1463 |
| Varpulis (Apache-2.0) | Fenêtres à l'heure de l'événement, enchaînements repris après un crash, alerte envoyée avant de valider la lecture | D1463 |
| `rsigma` (MIT) | Exception prouvée par les attaques connues, règles jamais ou trop déclenchées, champs lus par une règle mais absents du flux | D1462, D1466 |
| pySigma et filtres Sigma (LGPL-2.1) | Exception dans un fichier séparé, correspondance de champs séparée, refus d'un champ inconnu | D1460, D1462 |
| AlphaSOC | Une exception vise l'identifiant d'une règle et vaut pour les événements nouveaux seulement | D1466 |
| Confluent Sigma | Règles rechargées sans redémarrage. Contre-exemple : la clé est le titre, pas l'identifiant | D1460 |
| Saeros (AGPL-3.0) | La règle tourne sur la machine, seul le constat part | D1457 |
| Atomic Threat Coverage (Apache-2.0) | Lien entre règle, technique, données nécessaires, test et réponse. Carte de couverture | D1464, D1470 |
| AttackRuleMap | Jouer une attaque, puis noter la règle qui l'a vue comme preuve | D1464 |
| Agent Threat Rules (MIT) | Règles pour agents IA, exigence de cas positifs et négatifs par règle, identifiant permanent et remplaçante | D1465, D1469 |
| QRadar (application Sigma) | Essayer une règle comme recherche avant de l'activer. Montrer chaque refus avec sa raison | DR1 |
| Joe Sandbox | Import depuis l'adresse d'un dépôt qui suit ses mises à jour | D1456 |
| VirusTotal | Règle, gravité et constats sur la même fiche, avec un pivot vers les autres objets touchés | DR4 |
| Timesketch | Marquer des événements passés avec les règles qui les voient | Q-DR4 |
| detection.studio | Cas de test par règle, avis si une source ou un champ disparaît | D1464 |
| SIEGMA, Alterix, SigmAIQ, sigconverter.io | Conversion vers le langage d'un SIEM. Utile seulement pour fouiller le passé | Q-DR4 |

**Sans apport ou non lus :**

- TA-Sigma-Searches : page absente (404).
- LimaCharlie, Sekoia, HAWK, Exeon, SOC Prime : pages commerciales, sans détail technique.
- sigma2stix : archivé le 2026-12-10. ypsilon : projet personnel, en GPL-3.0.
- MISP : seulement un type d'attribut `sigma`, en 2017.
- Non visités : IBM hors de l'article cité, RANK VASA (communiqué de 2019), AURORA au-delà de sa page produit, THOR.

**Écarts entre sources.** La liste de SigmaHQ dit qu'ATR exporte vers Sigma. Le README d'ATR ne décrit pas cet export. Le même README donne trois nombres de règles : 683, 823 et 830.
