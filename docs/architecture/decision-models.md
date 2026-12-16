# Modèles de décision : imiter un expert (D1207–D1219)

| | |
|---|---|
| **Roadmap** | P2.50, décision #31 |
| **Statut** | D1207, D1208, D1213 à D1215, D1218 et D1219 sont des choix de Shan (2026-12-12). Les autres sont proposées. Rien n'est codé. |
| **Repose sur** | `proposals.md` (D1135, D1136), `vision.md` (`text_decide` D197, réentraînement D204), `pages.md` (bloc vivant D831), `agents.md` (évaluations D1033) |

## 1. Résumé

Un expert décide vite parce qu'il a vu beaucoup de cas. Un modèle de décision **imite cet expert** sur un geste précis : accepter un rattachement, classer un mail, trier une panne. PNeX garde déjà ces décisions, et ce que l'expert avait sous les yeux. L'org construit **plusieurs petits modèles, un par décision**. Chacun apprend des choix des experts nommés et ne sert qu'à sa question. Ils répondent en quelques millisecondes, sans LLM et sans envoyer de donnée dehors. Quand un modèle doute, il rend la main à une personne.

## 2. Concepts

- **Modèle de décision** : petit modèle de l'org qui répond à une question fermée par un choix et une probabilité.
- **Question** : ce que le modèle décide, avec ses réponses possibles. Une org a autant de modèles que de questions.
- **Expert** : membre de l'org dont les décisions servent d'exemples pour une question.
- **Entrée** : ce que le modèle lit pour décider. Elle mélange plusieurs **signaux**.
- **Signal** : une donnée de l'entrée : texte, champ, série, image, son, position, lien ou geste passé.
- **Instant de décision** : moment où l'expert a décidé. L'entrée est relue telle qu'elle était à cet instant.
- **Exemple** : entrée d'une décision passée, avec la réponse d'une personne.
- **Jeu d'exemples** : liste figée et versionnée d'exemples, avec l'origine de chacun.
- **Jeu de test** : exemples plus récents, jamais vus à l'entraînement.
- **Seuil** : probabilité sous laquelle le modèle rend la main.
- **Page d'exploration** : page de l'org avec des blocs SQL, des graphiques et des blocs d'étiquetage.

```mermaid
classDiagram
  direction LR
  Question "1" --> "*" JeuExemples : a
  JeuExemples "1" --> "*" Exemple : fige
  Exemple --> Decision : vient de
  Question "1" --> "*" Version : versions du modèle
  Version --> JeuExemples : entraînée sur
  Version --> Evaluation : mesurée par
  Page --> JeuExemples : explore et corrige
```

## 3. Fonctionnement

### 3.1 Plusieurs modèles, plusieurs usages

| Question | Réponses | Signaux | Décisions de l'expert |
|---|---|---|---|
| Cette société trouvée est-elle la bonne ? | oui, non | Champs et texte | Propositions de rattachement |
| À qui va ce mail entrant ? | équipes de l'org | Texte | Classements faits à la main |
| Cette alerte mérite-t-elle une intervention ? | ignorer, surveiller, intervenir | Série et champs | Alertes traitées |
| Quel terme du glossaire pour cette colonne ? | termes approuvés | Texte et champs | Termes acceptés (`catalog.md`) |
| Cette photo montre-t-elle un défaut ? | classes de l'org | Image | Vision Lab (`vision.md` D204), déjà codé |

Ces lignes sont des exemples. Une org crée une question sans code : elle choisit ses réponses et la source des décisions. La page « Modèles de décision » liste tous les modèles de l'org, avec leur question, leur version active, leur justesse et leur dérive.

Un flow peut enchaîner plusieurs modèles : un premier trie, un second choisit le destinataire. Chaque modèle garde ses exemples, son seuil, ses versions et son activation. Changer un modèle ne change pas les autres.

### 3.2 Ce que le modèle lit

Une entrée mélange librement quatre origines :

| Origine | Exemples de signaux | Déjà gardé par PNeX |
|---|---|---|
| **Compris** nativement | Texte, document, image, vidéo, son, série de mesures, position, objet et ses liens | Médiathèque, service de mesures, ontologie |
| **Ingéré** d'une source | Table d'un client, mail, page web, webhook, relevé d'un appareil | Tables versionnées, objets importés |
| **Généré** par PNeX | Détection sur une vidéo, transcription, prévision, profil, lignage, réponse d'un autre modèle | Sorties datées, avec leur origine |
| **Vu** chez l'expert | Proposition acceptée ou corrigée, étape changée, annotation posée, étiquette, retouche d'un texte | `proposals`, `object_transition_trace`, `object_versions`, calques d'annotations |

```mermaid
---
config:
  layout: elk
---
flowchart LR
  a[Compris] --> e[Entrée à l'instant de décision]
  b[Ingéré] --> e
  c[Généré] --> e
  d[Gestes passés de l'expert] --> e
  e --> enc[Un encodeur par sorte de signal]
  enc --> m[Petit modèle]
  x[Décision de l'expert] -->|réponse à imiter| m
  m --> r[Réponse et probabilité]
```

- **Un encodeur par sorte de signal** : PNeX livre déjà des modèles de texte, d'image et de voix. DM0 dit s'ils conviennent comme encodeurs. Une série devient des résumés : niveau, pente, écart à l'habitude. Un lien devient des comptes et les types voisins.
- **Un signal absent ne bloque pas.** Le modèle sait qu'il manque, et sa probabilité baisse.
- **Choisir les signaux** : l'org part de ce que l'expert voit sur sa page. L'évaluation montre ce que chaque signal apporte. Un signal sans effet sort de l'entrée.

**Attention :** si l'entrée contient une donnée arrivée après la décision, le modèle triche à l'entraînement et échoue en usage. PNeX relit donc chaque signal à l'instant de décision. Un signal sans historique est refusé à l'entraînement.

### 3.3 Quel expert, et quand les experts ne sont pas d'accord

L'org nomme les experts de chaque question. Les décisions des autres membres ne servent pas d'exemples. Quand deux experts répondent autrement au même cas, la page montre le désaccord. L'org tranche, ou elle garde un modèle par expert.

Le modèle se juge contre l'expert. Le repère est l'**accord entre experts** : si deux experts sont d'accord 85 fois sur 100, un modèle à 85 fait aussi bien qu'un collègue. Sans deuxième expert, le même expert relit une part de ses anciens cas, sans voir sa première réponse.

Une décision rare ou nouvelle ne s'imite pas. Le modèle la reconnaît à la distance avec ses exemples, et il la rend à l'expert.

### 3.4 De la décision de l'expert au modèle

```mermaid
---
config:
  layout: elk
---
flowchart LR
  dec[Décisions de l'expert] --> page[Page d'exploration]
  page -->|fige| jeu[Jeu d'exemples]
  jeu --> ent[Entraînement]
  ent --> eval[Évaluation sur le jeu de test]
  eval --> diff[Comparaison avec la version active]
  diff -->|une personne active| act[Version active]
  act --> flow[Nœud de flow]
  flow -->|sûr| suite[Suite du flow]
  flow -->|doute| val[À valider]
  val --> dec
```

Les exemples viennent des propositions acceptées ou rejetées, des retouches et des étiquettes posées dans la page d'exploration. Le découpage suit le temps : le jeu de test est toujours plus récent que l'entraînement. Un découpage au hasard mesure mieux que la réalité.

### 3.5 De la validation à la main au flow automatique

Le point de départ est toujours le même, quel que soit le métier : un flow propose, une personne valide. Chaque réponse remplit une de deux colonnes.

| OK | Pas OK |
|---|---|
| Propositions acceptées telles quelles | Propositions rejetées, avec leur motif |
| Propositions corrigées : la valeur corrigée | Propositions corrigées : la valeur d'origine |

Ces deux colonnes sont le jeu d'exemples. L'expert y glisse un cas d'une colonne à l'autre, ou l'écarte. Une question à plusieurs réponses a une colonne par réponse.

```mermaid
stateDiagram-v2
  [*] --> Manuel : le flow propose, l'expert valide tout
  Manuel --> Assiste : assez de cas, un modèle est actif
  Assiste --> Automatique : l'expert ouvre l'automatique
  Automatique --> Assiste : l'expert reprend, ou dérive mesurée
  Assiste --> Manuel : le modèle est arrêté
```

- **Manuel** : aucune réponse automatique. Les deux colonnes se remplissent.
- **Assisté** : le modèle montre son avis à côté de chaque proposition. L'expert décide encore.
- **Automatique** : le flow agit seul quand le modèle est sûr. Le doute et la part de contrôle (D1212) vont à l'expert.

L'entraînement part à la main ou tout seul, par exemple tous les 100 nouveaux cas. Une version entraînée toute seule attend son activation par une personne. L'expert garde la main à tout moment : un bouton repasse le flow en manuel, sans le redéployer.

### 3.6 Mélanger les données et entraîner

Cette section est une piste. DM0 la mesure avant tout code.

```mermaid
sequenceDiagram
  participant X as Expert
  participant L as LLM frontier
  participant P as PNeX
  participant M as Petit modèle
  X->>L: « je veux imiter ce geste »
  L->>P: lit les types, les liens, le catalogue et les profils
  L-->>X: propose des signaux, avec la raison de chacun
  X->>P: garde, retire ou ajoute des signaux
  P->>P: relit chaque signal à l'instant de décision
  P->>M: une ligne par décision passée
  M->>M: apprend la réponse de l'expert
  M-->>X: cas douteux, sans le LLM
```

**1. Une ligne par décision.** L'ontologie sert de point de jonction. La décision porte sur un objet. Les liens de cet objet mènent à ses Tables, ses mails, ses mesures et ses images. Personne n'écrit de jointure à la main.

**2. Chaque origine devient des nombres.**

| Donnée | Devient |
|---|---|
| Propriété d'un objet | Le nombre, la date en âge, ou la valeur d'énumération |
| Liens d'un objet | Comptes par type de lien, âge du dernier lien, état des voisins |
| Ligne d'une Table | Ses colonnes, jointes par l'identité externe (D369) |
| Série de mesures | Niveau, pente, écart à l'habitude, sur quelques fenêtres |
| Texte, image, son | Le vecteur de l'encodeur partagé |
| Donnée absente | Un signal « absent », jamais un zéro |

**3. Un petit modèle réunit le tout.** Deux candidats existent : une petite couche de neurones (Candle) et des arbres de décision. Les arbres sont souvent solides sur des champs, avec peu d'exemples. DM0 compare les deux sur les mêmes lignes.

**4. Le LLM frontier guide, il ne décide pas (D1215).** Il aide l'expert à **comprendre l'ontologie et à choisir les données** :

- **Expliquer** : ce que veut dire un type, un lien ou une colonne, et d'où vient la donnée.
- **Proposer des signaux** : « l'âge de la dernière panne de cette machine, car vos interventions suivent souvent une panne récente ». Chaque proposition cite le type, le lien ou la Table.
- **Prévenir** : donnée trop vide, arrivée après la décision, marquée, ou presque identique à la réponse.
- **Signaler un manque** : « aucun lien ne relie ces mails aux machines ». L'expert ajoute alors le lien dans l'ontologie.
- **Expliquer les erreurs** : ce que les cas ratés ont en commun, et quel signal aiderait.

Le LLM lit la structure, les descriptions et les profils, avec les droits de l'expert. Il ne lit aucune ligne sans l'accord de l'org. Le catalogue de données (`catalog.md`) améliore directement ses conseils : une colonne décrite se choisit mieux qu'une colonne nommée `c_17`.

Sa proposition est une proposition comme une autre : l'expert garde, corrige ou rejette chaque signal. L'évaluation dit ensuite si le conseil était bon. Une fois entraîné, le petit modèle tourne **sans LLM**.

### 3.7 Déclencher un modèle

Un modèle se lance depuis un flow, l'interface, l'API, la commande `pnex`, un outil MCP ou un agent. Tous passent par le même service et les droits de l'appelant. La réponse porte le choix, la probabilité, la version du modèle et les signaux qui ont pesé. L'entraînement et l'évaluation se lancent par les mêmes voies. L'activation reste un geste humain dans l'interface ou la CLI, jamais un outil MCP.

### 3.8 La page d'exploration

PNeX n'ajoute pas de notebook à part pour ce besoin. Une page sait déjà afficher le résultat d'une requête. Elle reçoit deux blocs : l'étiquetage ligne à ligne, et les erreurs du modèle. Un data scientist qui veut écrire du code utilise un carnet Starlark (`notebooks.md` D1314).

### 3.9 Une version, son évaluation, son activation

```mermaid
stateDiagram-v2
  [*] --> Entrainee
  Entrainee --> Evaluee : mesures écrites
  Evaluee --> Active : une personne active
  Evaluee --> Rejetee : motif obligatoire
  Active --> Remplacee : autre version activée
  Remplacee --> Active : retour arrière
```

L'évaluation compare la version à quatre repères : la réponse la plus fréquente, une règle simple, la version active et l'accord entre experts. Une version qui ne bat pas la réponse la plus fréquente ne peut pas être activée. La page montre la justesse par réponse, la calibration, la part rendue à une personne et les pires erreurs.

### 3.10 La boucle qui se nourrit elle-même

**Attention :** un modèle qui trie ce que les personnes voient fausse ses futurs exemples. Une part fixe des cas, 5 % par défaut, va donc toujours à une personne, sans la réponse du modèle. Cette part sert aussi à mesurer la dérive.

## 4. Exigences

1. Un modèle doit appartenir à une org et à une question. Aucune autre org ne doit le lire ni l'utiliser.
2. Un exemple doit nommer la décision humaine dont il vient. Une réponse d'IA non relue ne doit jamais servir d'exemple.
3. Un jeu d'exemples doit être figé avant l'entraînement.
4. Un modèle doit hériter des marquages de ses exemples (D802), et son usage doit exiger les mêmes habilitations.
5. L'effacement d'une personne doit retirer ses exemples et signaler les versions entraînées avec eux.
6. Une version doit s'activer seulement par une personne, après lecture de son évaluation.
7. Sous le seuil, le modèle doit rendre la main et ne rien écrire.
8. Un modèle ne doit jamais commander une action physique (D123), ni une décision de la liste réservée (D563).
9. Une décision qui touche une personne (embauche, crédit, sanction) ne doit pas être prise par un modèle de décision. Il peut seulement ordonner une file relue par une personne.
10. Chaque signal doit être relu tel qu'il était à l'instant de décision. Un signal sans historique doit être refusé.
11. Une réponse générée par PNeX peut être un signal. Elle ne doit jamais être la réponse à imiter.
12. Un expert doit être nommé pour une question, et le savoir. Il doit pouvoir retirer ses décisions des exemples.
13. PNeX doit apprendre seulement de décisions prises sur un objet. Il ne doit jamais enregistrer l'écran, le clavier ni le rythme de travail d'une personne.
14. L'évaluation ne doit pas servir à noter un membre.
15. L'entraînement doit tourner hors du backend, avec un plafond de mémoire et de durée.

## 5. Décisions

### D1207 — Exception encadrée à D1135
Choix de Shan, 2026-12-12. L'org peut entraîner autant de petits modèles de décision qu'elle a de questions. Chacun apprend de ses décisions humaines. D1135 reste entière pour un LLM : jamais de fine-tuning. Le cadre de §4 est la condition de l'exception.

### D1208 — Un modèle par question, plusieurs modèles par org
Choix de Shan, 2026-12-12. Un modèle répond par un choix ou un score, comme `text_decide` (D197). Il ne génère aucun texte. Un seul modèle qui déciderait de tout est écarté : on ne pourrait ni le mesurer, ni le corriger, ni l'arrêter question par question.

### D1209 — D'abord une tête entraînée sur un modèle gelé
Texte, image et son passent chacun dans un modèle d'encodage ouvert et figé. Seule une petite couche apprend. Tous les modèles partagent les mêmes encodeurs : dix modèles ne coûtent donc pas dix fois la mémoire. Les champs et les résumés de série entrent directement dans la petite couche. Le temps d'entraînement et le nombre d'exemples utiles sont à mesurer (DM0). L'entraînement complet de l'encodeur attend une mesure qui montre un gain.

### D1210 — Candle pour l'entraînement, tract pour l'usage
Candle (MIT ou Apache 2.0) sait entraîner en Rust. L'usage garde la crate `pnex-decide`. Un modèle servi par deux moteurs doit donner les mêmes réponses sur le jeu de test, à 0,001 près.

### D1211 — La page d'exploration remplace un notebook intégré
Les blocs d'une page suffisent pour lire, étiqueter et corriger. Amendée par D1314 (`notebooks.md`) : le carnet Starlark est la voie du code.

### D1212 — 5 % des cas vont toujours à une personne
Réglable par question, jamais zéro.

### D1213 — Une entrée mélange tout ce que PNeX sait lire
Choix de Shan, 2026-12-12. Une entrée réunit des données comprises, ingérées, générées ou vues chez l'expert (§3.2). Elle est relue à l'instant de décision, par le même principe que `markets-research.md` D898.

### D1214 — Un modèle imite un expert nommé
Choix de Shan, 2026-12-12 : ces modèles sont des imitations d'experts. L'org nomme les experts. Le modèle se mesure contre l'accord entre experts, pas contre un score absolu.

### D1215 — L'expert enseigne, le petit modèle décide, le LLM aide
Choix de Shan, 2026-12-12. Un LLM frontier explique l'ontologie, conseille les données à utiliser et éclaire les erreurs. Il ne donne jamais la réponse à imiter. Un modèle entraîné tourne sans LLM.

### D1216 — L'ontologie réunit les sources
Proposée. Un exemple part d'un objet et suit ses liens. Une source sans lien avec l'ontologie ne peut pas servir de signal : on la relie d'abord.

### D1217 — Un service, toutes les voies d'appel
Proposée. Flow, interface, API, CLI, MCP et agent appellent le même service. L'activation n'est jamais un outil MCP, comme pour une compétence (`ai-instructions.md` §3.1).

### D1218 — Deux colonnes, OK et pas OK, font un modèle
Choix de Shan, 2026-12-12. Toute proposition validée dans un flow peut nourrir un modèle, sans rien coder pour le métier. Le mécanisme ne connaît que la proposition et sa réponse.

### D1219 — Un flow passe de manuel à automatique, sous la main d'une personne
Choix de Shan, 2026-12-12. Manuel, assisté, automatique (§3.5). L'entraînement part à la main ou seul. Une personne ouvre l'automatique et peut le fermer sans redéployer.

## 6. Interfaces

| Élément | Forme |
|---|---|
| Nœud de flow | `text_decide` reçoit un champ `model` : modèle livré ou modèle de l'org. Son entrée accepte tout signal de §3.2. Un flow pose autant de nœuds que de questions |
| Routes | `/api/v1/decision-models` : versions, entraînement, évaluation, activation, et `…/{id}/decide` |
| MCP, CLI | Outils et commandes générés du contrat d'API (D245, D251), sans l'activation en MCP |
| Permissions | `decision-models:read`, `decision-models:write`, `decision-models:activate` |
| Fichiers | `safetensors`, en média `kind = model` de la bibliothèque (`notebooks.md` D1316), avec l'empreinte du jeu d'exemples |
| Entraînements | Lignes `ml_runs`, communes aux carnets et au Vision Lab (`notebooks.md` D1317) |

## 7. Reste à faire

Limites vues à la lecture du code (2026-12-12) : `object_transition_trace` garde seulement les énumérations qui déclarent des transitions. Une commande passée à la main sur un appareil n'a pas de trace prouvée ici. Le lot DM0 doit dire quels gestes manquent, et quels signaux n'ont pas d'historique.

| Lot | Contenu | Fini quand |
|---|---|---|
| **DM0** | Mesure, sans UI, sur deux questions aux signaux différents : décisions réelles d'une org de test, petite couche et arbres de décision, contre une règle simple. Signaux choisis par l'expert seul, puis avec les conseils d'un LLM | Un tableau dans `docs/journal/` dit si le gain existe, et à partir de combien d'exemples |
| **DM1** | Page « Modèles de décision », deux colonnes OK et pas OK, les trois modes d'un flow, signaux texte, champs et gestes passés, experts nommés, jeu d'exemples, entraînement par le worker, évaluation, activation, champ `model` du nœud | Deux modèles de l'org répondent à deux questions dans le même flow, et une personne relit les cas douteux |
| **DM2** | Signaux série, image, son et liens, blocs d'étiquetage et d'erreurs dans une page, dérive, proposition de réentraînement | Une correction humaine améliore la version suivante, preuve à l'appui |

DM0 décide de la suite, question par question : là où une règle simple ou une compétence fait aussi bien, l'org n'a pas besoin d'un modèle.

Question pour Shan :

- **Q-DM1** : en mode automatique, une nouvelle version peut-elle s'activer seule quand elle bat l'ancienne sur le jeu de test ? Le document dit non (exigence 6). L'ouvrir amende aussi D1135.
