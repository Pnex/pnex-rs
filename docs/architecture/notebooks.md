# Carnets Starlark, entraînements et modèles (D1314–D1323, D1346–D1349)

| | |
|---|---|
| **Statut** | NB1 en cours (2026-12-18) : le worker, les routes et la page sont codés. Le §7 dit ce qui reste. D1314, D1316, D1317, D1322, D1323 et D1346 à D1348 sont des choix de Shan. Les autres décisions sont proposées. |
| **Remplace** | D559 (JupyterHub en déploiement séparé, lot OP7 d'`operational-platform.md`) et le poste d'analyse proposé le 2026-12-07 (`docs/journal/data-ui-2026-12-07.md`) |
| **Repose sur** | `analysis.md` (D825–D828), `pipelines.md` (lignage D574, Starlark D940), `large-volume.md` (Tables Iceberg D1311–D1313), `pipeline-observation.md` (lignage D1089), `flow-engine.md` (enfant Starlark D1101), `media.md` (bibliothèque D21), `vision.md` (registre D81–D104, entraînement D204), `governance.md` (marquages D798–D802), `decision-models.md` (D1207–D1219), `proposals.md` (D1135) |

## 1. Résumé

Un carnet permet d'explorer les Tables d'une org, d'entraîner un modèle et de l'enregistrer, sans quitter PNeX. Son code est du Starlark et construit des plans de calcul. Le worker exécute ces plans avec DataFusion. Un entraînement garde tout ce qui a produit le modèle : version du code, versions des Tables, paramètres et métriques. Le modèle est un fichier de la bibliothèque. Un flow, un pipeline ou un carnet l'appelle par son nom et son alias.

Les fonctions d'un outil de suivi des modèles et d'un outil de versions des données viennent des briques existantes. Les seuls ajouts sont le carnet, l'entraînement générique et les alias de modèle. Le lot NB0 vérifie cette promesse sur les outils du marché (§3.10).

## 2. Concepts

- **Carnet** : document versionné d'une org, fait de cellules (en anglais « Notebook »). Il est visible dans l'org, comme une page.
- **Cellule** : une partie d'un carnet. Une cellule est `sql`, `starlark`, `chart` ou `text`.
- **Manifeste** : texte YAML ou JSON d'un carnet, avec `apiVersion`, `kind`, `metadata` et `spec` (D1346).
- **Plan** : description JSON d'un calcul sur des Tables. Une cellule `starlark` construit un plan. Le worker le traduit en plan DataFusion et l'exécute.
- **Aperçu** : premières lignes d'un plan, bornées comme une requête (D826).
- **Profil de colonnes** : pour chaque colonne, le nombre de valeurs nulles et distinctes (approximatif), les bornes, des quantiles et un histogramme.
- **Version de Table** : snapshot Iceberg d'une Table après un commit (D1311). Elle existe déjà.
- **Entraînement** : exécution qui apprend un modèle. Il garde la version du carnet, les versions de Table lues, les paramètres, les métriques et la version de modèle produite.
- **Modèle** : média de la bibliothèque (`kind = model`, versionné) avec sa ligne `ml_models` (D81). Il existe déjà pour la vision et l'audio.
- **Signature** : schéma d'entrée et schéma de sortie d'un modèle, en types Arrow.
- **Alias** : nom mobile d'un modèle (`staging`, `prod`, ou un nom libre). Il pointe une version.
- **Moteur de modèle** : bibliothèque Rust qui exécute un modèle : `tract` (ONNX), `linfa` ou `candle`.

```mermaid
classDiagram
  direction LR
  Carnet "1" --> "*" Cellule : contient
  Cellule --> Plan : construit
  Plan --> VersionTable : lit
  Entrainement --> Carnet : version du code
  Entrainement --> VersionTable : lit
  Entrainement --> VersionModele : produit
  Modele "1" --> "*" VersionModele : versions du média
  Alias --> VersionModele : pointe
  Flow --> Alias : appelle
  Pipeline --> Alias : appelle
```

## 3. Fonctionnement

### 3.1 Exécuter une cellule Starlark

```mermaid
sequenceDiagram
  participant U as Personne
  participant S as Serveur
  participant E as Enfant Starlark
  participant W as Worker
  U->>S: exécute la cellule
  S->>E: code + noms des Tables lisibles
  E-->>S: plan (description JSON)
  S->>S: fixe les Tables et les versions lues (D825)
  S-->>U: 202, calcul en file
  W->>W: traduit le plan en plan DataFusion
  W->>W: exécute, borne l'aperçu (D826)
  U->>S: lit l'état
  S-->>U: aperçu, profil ou graphique
```

L'enfant Starlark (D1101) évalue le code sans réseau, sans fichier et sans secret. Il ne lit aucune ligne et rend seulement un plan. Le serveur fixe les Tables lisibles et leurs versions, comme pour une requête (D825). Le worker exécute le plan sur les fichiers Parquet de ces versions. Le volume lu ne charge donc jamais la mémoire de l'enfant.

Une cellule `starlark` voit les noms des cellules `starlark` placées avant elle. L'enfant évalue de nouveau ces cellules à chaque exécution (D1349). Aucun état n'est gardé entre deux exécutions.

Une cellule `sql` suit le chemin d'une requête existante (`analysis.md` §2.1). Une cellule `starlark` peut aussi appeler `sql("...")` et continuer sur le résultat.

Le résultat d'une cellule dépend de la personne qui l'exécute. Un autre lecteur du carnet voit le code, puis un résultat calculé avec ses propres droits.

### 3.2 La page du carnet

Le carnet remplace l'onglet « Requête SQL » de `/pipelines` et prend la route `/notebooks`. Il reprend les éléments du poste d'analyse :

- **Explorateur** : Tables, types d'objets et requêtes nommées. Un marquage s'affiche à côté de la Table. « Décrire les colonnes » ajoute une cellule `profile` et l'exécute : le profil est calculé à la demande, jamais à chaque version (Q-UI4, choix de Shan, 2026-12-18).
- **Éditeur** : coloration et complétion sur les noms de Tables et de colonnes.
- **Mes requêtes** : requêtes de la personne depuis un jour, avec leur durée et leur état (`GET /analysis/queries`). Une requête revient dans une nouvelle cellule.
- **Export** : les lignes affichées, en CSV (`GET /analysis/queries/{id}/export`). Le serveur contrôle de nouveau les marquages et écrit une ligne au journal de gouvernance (D803).

### 3.3 API Starlark

L'API suit le modèle des expressions paresseuses de Polars, pas celui de pandas. Elle n'a pas d'index. Le calcul part seulement avec `show`, `profile`, `plot` ou `ml.train`.

```python
t = table("devices.temperature", as_of="2026-12-01")

chaud = (t.filter(col("temp") > 30)
          .group_by("device_id")
          .agg(mean("temp").alias("moyenne"), count()))

show(chaud)
profile(t)
plot.line(t, x="ts", y="temp", color="device_id")

run = ml.train("one_class_svm", t, features=["temp", "humidity"], params={"nu": 0.05})
ml.save(run, "frigo-anomalies", alias="staging")
```

| Groupe | Fonctions | Effet |
|---|---|---|
| Sources | `table(nom, as_of=)`, `objects(type)`, `sql(texte)` | Plan de lecture, avec les droits de l'appelant |
| Transformations | `filter`, `select`, `with_columns`, `group_by`/`agg`, `join`, `sort`, `limit`, `window` | Plan seulement |
| Expressions | `col`, `lit`, les fonctions de la liste blanche D572 | Générées depuis le registre des fonctions DataFusion, pas écrites une par une |
| Affichage | `show`, `profile`, `plot.*` | Déclenche le calcul, résultat borné |
| Modèles | `ml.train`, `ml.save`, `ml.load`, `modele.predict` | Entraînement en file, enregistrement, appel |

Règles d'écriture :

- une condition s'écrit avec `&`, `|` et `~`. `and`, `or`, `not` et `if` ne voient aucune ligne, donc l'enfant les refuse sur une colonne ;
- `/` est toujours une division décimale ;
- un texte seul est un nom de colonne : `mean("temp")`. À côté d'une expression, il est une valeur : `date_trunc("hour", col("ts"))` ;
- après un `join`, une colonne présente des deux côtés prend `_right` à droite ;
- `as_of` est une date ou un instant. Une date désigne la fin de ce jour, en UTC.

`ml.train` rend une référence, pas un modèle. `ml.save` s'applique donc à la fin de l'entraînement, hors de l'enfant Starlark. De même, `predict` ajoute une étape au plan : le worker fait l'inférence.

### 3.4 Cycle de vie d'un entraînement

```mermaid
stateDiagram-v2
  [*] --> EnFile : ml.train
  EnFile --> EnCours : le worker le prend
  EnFile --> Annule : la personne annule
  EnCours --> Fini : métriques écrites
  EnCours --> Echoue : erreur, délai, mémoire
  EnCours --> Interrompu : pas de battement depuis 60 s
  EnCours --> Annule : la personne annule
  Fini --> [*]
```

Un entraînement de carnet est un travail du worker. Il passe après les requêtes des personnes (D827). Il envoie un battement toutes les 10 s, comme l'entraînement du Vision Lab (D204). À la fin, il garde :

- la version du carnet et le texte de la cellule ;
- la version de chaque Table lue (`ml_run_inputs`) ;
- les paramètres et les métriques ;
- le jeu de test : une part des lignes, fixée par une graine enregistrée.

Un entraînement fini ne crée pas encore de version de modèle. `ml.save` crée cette version et la lie à l'entraînement.

### 3.5 Modèle dans la bibliothèque

Un modèle reste un média `kind = model` (D21, D81). L'envoi passe par l'envoi générique de la bibliothèque (`POST /media`, envoi par parties au-delà de 32 Mio). Deux chemins mènent au registre :

```mermaid
---
config:
  layout: elk
---
flowchart LR
  T[ml.save depuis un carnet] --> M[Média kind=model, nouvelle version]
  U[Envoi d'un fichier de modèle] --> M
  M --> I[inspect : lit le format et la signature]
  I --> V[validate : charge et infère sur une entrée neutre]
  V -- OK --> R[ml_models : valid]
  V -- échec --> X[422 ml-model-load-failed]
```

Un modèle de carnet est enregistré en ONNX quand son algorithme le permet. `tract` exécute alors le modèle, comme pour la vision. Si l'export est impossible, le modèle garde le format de son moteur. NB0 donne la liste de ces algorithmes.

`ml_models` reçoit de nouvelles tâches : `classification`, `regression`, `anomaly`, `clustering`, `forecast` et `embedding`. Il reçoit aussi un champ `engine` (`tract`, `linfa`, `candle`) et la signature. Les champs propres à l'image (taille d'entrée, `nms_iou`) deviennent facultatifs.

Si la signature d'un fichier envoyé n'est pas lisible, PNeX la demande à la personne. Sans signature, le fichier reste dans la bibliothèque, mais aucun appel n'est possible. La personne peut saisir la signature plus tard.

Un modèle produit dans un carnet garde le lien vers son entraînement. Un modèle envoyé à la main n'a pas d'entraînement. Sa page le dit.

### 3.6 Alias : enregistrer n'est pas déployer

```mermaid
sequenceDiagram
  participant P as Personne
  participant S as Serveur
  participant R as Runtime des flows
  P->>S: ml.save (nouvelle version)
  S-->>P: version 7, alias prod inchangé
  P->>S: déplace prod vers la version 7
  S->>S: vérifie la signature contre les appelants
  S->>R: modèle changé (prod)
  R->>R: recharge le modèle, cache par sha256
```

Une nouvelle version ne change aucun appelant. Seul le déplacement d'un alias recharge les flows qui l'utilisent. `ml.save` peut déplacer un alias, sauf `prod` : `prod` se déplace par un geste séparé. Un appelant peut aussi épingler une version (`frigo-anomalies@v3`). Le serveur refuse de déplacer un alias vers une version dont la signature casse un appelant (`ml-alias-signature-mismatch`). Pour revenir en arrière, la personne déplace l'alias vers une version antérieure.

### 3.7 Appeler un modèle

Les trois voies appellent le même code d'inférence (`pnex-ml`).

| Voie | Forme | Usage |
|---|---|---|
| Nœud de flow `ml_predict` | Choix du modèle et de l'alias dans une liste, ports typés par la signature | Flux, une inférence par message |
| Carnet | `ml.load("frigo-anomalies@prod").predict(...)` | Essai et comparaison, exécutés par le worker |
| SQL et pipelines | `predict('frigo-anomalies@prod', temp, humidity)` | Calcul par lots Arrow, sur des Tables entières |

Un nœud `pnex-starlark` n'appelle pas de modèle : son enfant n'a ni fichier ni réseau (D1101). La logique autour de l'appel va dans un nœud Starlark placé avant ou après `ml_predict`.

Le runtime d'un flow tire les octets par `/internal/flow/ml-model/{id}` et les garde en cache par sha256, comme `vision_detect` (D83). Le modèle reste en mémoire entre deux messages. `vision_detect` ne change pas.

### 3.8 Lignage, marquages et reproduction

Le lignage D1089 reçoit deux sortes d'objets de données : l'entraînement et le modèle. Les arêtes viennent de l'exécution, jamais d'une déclaration à la main (D574).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  TV[Version de Table] --> E[Entraînement]
  C[Version du carnet] --> E
  E --> MV[Version de modèle]
  A[Alias prod] --> MV
  F[Flow] --> A
  PI[Pipeline] --> A
```

Un modèle peut révéler les lignes qui l'ont formé. Une version de modèle porte donc l'union des marquages des Tables lues (D802). Son appel demande les mêmes habilitations. Quand une personne est effacée d'une Table, PNeX signale les versions de modèle entraînées avec cette Table. C'est la règle des modèles de décision (`decision-models.md` §4, exigences 4 et 5).

Reproduire un entraînement relance la même version du carnet sur les mêmes versions de Table, avec la même graine. Une version de Table purgée rend la reproduction impossible. La purge vient de `retain_days` ou d'un effacement (D1313). La page de l'entraînement le dit.

### 3.9 Réentraînement

```mermaid
---
config:
  layout: elk
---
flowchart TD
  D[dataset.committed sur une Table lue] --> Q{Réentraînement activé ?}
  Q -- non --> N[Rien]
  Q -- oui --> E[Nouvel entraînement, même carnet]
  E --> S[Nouvelle version, alias staging]
  S --> P[Proposition : déplacer prod]
  P --> H[Une personne compare et valide]
```

Un modèle peut se réentraîner quand une Table qu'il lit reçoit une version. Seule une personne déplace `prod`, par une proposition (D1135). La comparaison montre côte à côte les métriques, les paramètres et les versions de Table des deux entraînements.

### 3.10 Lots

NB0 et NB8 peuvent démarrer tout de suite. NB1 est en cours, sans attendre la fin du grand volume (D1348).

| Lot | Contenu | Dépend de |
|---|---|---|
| **NB0** | Étude des outils de suivi des modèles et de versions des données (ci-dessous) | — |
| **NB1** | Carnet : cellules `sql` et `starlark`, plan, aperçu, profil de colonnes, graphiques, versions. Page : explorateur, éditeur, historique, export | — |
| **NB2** | Entraînements : file, battement, `ml_runs`, `ml.train` avec `linfa`, puis `candle`. Passage du Vision Lab sur `ml_runs` | NB0, NB1 |
| **NB3** | Registre étendu : nouvelles tâches, `engine`, signature, marquages, `ml.save`, envoi d'un modèle externe | NB2 |
| **NB4** | Appels : nœud `ml_predict`, `ml.load`, fonction SQL `predict`, alias et rechargement | NB3 |
| **NB5** | Lignage, comparaison des entraînements, réentraînement par proposition | NB4 |
| **NB6** | Promotion d'une cellule en étape de pipeline | NB1 |
| **NB7** | Suite du poste d'analyse : profil de requête, suivi du calcul, assistant dans l'éditeur | NB1 |
| **NB8** | Section « ML » : Modèles et Vision Lab, retrait des modèles de la Bibliothèque (§3.11). NB1 et NB2 ajoutent ensuite Carnets et Entraînements | — |

**Étude NB0.** Le lot vérifie, sur la documentation et en essai, ce que font les outils du marché. Il ne copie aucun outil. Il cherche les capacités que PNeX n'a pas encore et les erreurs à éviter. Outils à étudier :

- suivi des modèles : MLflow (suivi, registre, signatures, évaluation, `mlflow.data`), Kubeflow Model Registry, ClearML, W&B Artifacts ;
- versions des données : Pachyderm (dépôts, commits, provenance, traitement incrémental), DVC, lakeFS, branches et tags Iceberg.

| Capacité à vérifier | Question pour PNeX |
|---|---|
| Suivi d'un entraînement (paramètres, métriques, artefacts) | `ml_runs` couvre-t-il tout ce que ces outils gardent ? |
| Métriques par pas (courbe d'apprentissage) | Faut-il une série par entraînement, dans O2 ? |
| Signature et exemple d'entrée | La signature Arrow suffit-elle, ou faut-il un exemple enregistré ? |
| Alias, étapes, tags de modèle | Les alias libres suffisent-ils, sans étapes figées ? |
| Version de données liée à l'entraînement | La version de Table Iceberg couvre-t-elle aussi les fichiers de la bibliothèque ? |
| Branche de données (essai sans toucher la Table) | Les branches Iceberg servent-elles aux carnets ? |
| Provenance et traitement incrémental | Le lignage D574 et `dataset_trigger` couvrent-ils le traitement incrémental ? |
| Comparaison d'entraînements | Quelles vues et quels filtres sont utiles ? |
| Reproduction | Que manque-t-il pour relancer à l'identique ? |
| Export et import de modèles | Quels algorithmes de `linfa` et `candle` s'exportent en ONNX ? Quels formats accepter en plus ? |
| Algorithmes disponibles en Rust | Lesquels manquent ? `linfa` 0.9 n'a pas de crate de forêt d'isolation, courante pour les anomalies. |

Le résultat de NB0 va dans `docs/journal/ml-tracking-study-<date>.md`. Il met à jour les exigences de ce document avant NB2.

### 3.11 Section « ML » du menu

Les pages de modèles ont leur propre groupe dans le menu. Les fichiers ne changent pas de place : seul l'affichage est séparé (D1316).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  S[(Stockage des médias)] --> B[Bibliothèque : tout sauf les modèles]
  S --> M[ML › Modèles]
  R[(Registre ml_models)] --> M
```

| Entrée | Contenu | Aujourd'hui |
|---|---|---|
| Carnets | Liste et éditeur des carnets (§3.2) | — |
| Entraînements | Tous les entraînements de l'org : carnets, Vision Lab, modèles de décision (D1317) | Onglet d'un projet du Vision Lab |
| Modèles | Registre de tous les modèles, vision et audio compris | Page `/models`, groupe Automatisation. Les modèles audio sont dans Flux |
| Vision Lab | Inchangé | Groupe Médias |

**Modèles** reprend la présentation de la Bibliothèque. Une ligne est un modèle, avec sa tâche, sa version, ses alias, son état et son entraînement d'origine. Un fichier de modèle absent du registre y apparaît aussi, avec l'action « Enregistrer ». La page `/models` actuelle évolue vers cette liste.

La Bibliothèque ne montre plus aucun modèle : ni dans la liste, ni dans le filtre de type, ni dans l'envoi. La page Modèles reprend donc l'envoi, le téléchargement, les versions, les étiquettes et la suppression. Les profils de transcription restent dans Flux.

Le groupe « IA » garde les agents, les prompts et les compétences. Le groupe « ML » porte les modèles que l'org entraîne ou envoie.

## 4. Exigences

1. Le code Starlark d'un carnet doit tourner dans l'enfant Starlark (D1101), sans réseau, fichier ni secret.
2. L'enfant Starlark ne doit jamais recevoir les lignes d'une Table ni les octets d'un modèle. Il rend seulement un plan.
3. Un plan doit lire seulement les Tables et les versions que le serveur a fixées, avec les droits de l'appelant (D825).
4. Un aperçu doit respecter les bornes D826 : 60 s, 1 000 lignes, 10 Mo.
5. Un carnet ne doit écrire aucune Table et aucun objet (D557). Il peut seulement créer des entraînements et des versions de modèle, et déplacer un alias autre que `prod`.
6. Un carnet enregistré ne doit contenir aucun résultat. Chaque lecteur calcule le sien avec ses droits.
7. Un entraînement doit enregistrer la version du carnet, la version de chaque Table lue, les paramètres, la graine et les métriques.
8. Un entraînement sans battement depuis 60 s doit passer à l'état `Interrompu`.
9. Un entraînement doit avoir un plafond de mémoire et de durée.
10. Un modèle doit être un média `kind = model` de la bibliothèque. Aucun autre stockage de modèle ne doit exister.
11. Un modèle doit passer `inspect` et `validate` avant d'être `valid` au registre (D100).
12. Un modèle sans signature ne doit pas pouvoir être appelé.
13. Une version de modèle doit porter l'union des marquages des Tables lues, et son appel doit exiger les mêmes habilitations (D802).
14. L'effacement d'une personne doit signaler les versions de modèle entraînées avec une Table qui la contenait.
15. Une nouvelle version de modèle ne doit changer aucun appelant. Seul le déplacement d'un alias change un appelant.
16. Le serveur doit refuser un déplacement d'alias qui casse la signature d'un appelant.
17. Un réentraînement automatique ne doit jamais déplacer l'alias `prod`. Une personne doit le valider.
18. Les trois voies d'appel doivent utiliser le même code d'inférence.
19. Le lignage doit montrer les entraînements et les modèles. Il doit compter, sans les nommer, les voisins que l'appelant ne lit pas (R1, R2).
20. Aucune fonction de données, d'analyse ou de modèle ne doit demander Python, même en déploiement séparé.
21. La Bibliothèque ne doit montrer aucun modèle. Tout fichier `kind = model` doit être visible dans ML › Modèles, même hors du registre.

## 5. Décisions

### D1314 — Carnets dans le cœur, en Starlark, sans Python

Choix de Shan (2026-12-16). Le carnet est une page de PNeX. Son code est du Starlark. D559 (JupyterHub, lot OP7) est levée. PNeX n'utilise pas Python, même en déploiement séparé. Seule exception : la chaîne de build du firmware (PlatformIO, esptool) de l'image `pnex-builder` (`runtime.md` §3.4).

Choix du même jour :

- le mot de l'UI est « Carnet », « Notebook » en anglais ;
- le carnet absorbe le poste d'analyse ;
- un carnet est visible dans l'org et versionné, comme une page.

### D1315 — Le code construit un plan, le moteur calcule

Codé dans le worker. Starlark décrit le calcul. DataFusion l'exécute. Le code ne voit jamais les lignes. Les bornes D826 et la liste blanche D572 s'appliquent.

### D1316 — Un modèle est un fichier de la bibliothèque

Choix de Shan (2026-12-15). D21 et D81 sont étendues à toute tâche. Un modèle produit dans un carnet ou envoyé à la main suit le même chemin.

Choix du 2026-12-16 :

- ONNX d'abord, le format du moteur seulement si l'export est impossible ;
- un modèle sans signature est gardé, mais il n'est pas appelable ;
- un modèle hérite des marquages de ses Tables.

### D1317 — L'entraînement est un objet générique

Choix de Shan (2026-12-16). Les entraînements du Vision Lab (D204) et des modèles de décision (D1207) sont aussi des lignes `ml_runs`. `lab_training_runs` disparaît au lot NB2. Une seule vue montre et compare tous les entraînements de l'org. `ml.train` ne fait pas de fine-tuning de LLM (D1135).

### D1318 — Alias : enregistrer n'est pas déployer

Proposé. Même séparation que les flows : une version s'enregistre sans effet. Le déplacement d'un alias déploie.

### D1319 — Les versions de données existent déjà

Proposé. Une version de Table est le snapshot Iceberg (D1311). PNeX n'ajoute pas de système de versions des données. Un entraînement cite les versions qu'il a lues.

### D1320 — Une seule inférence, trois voies d'appel

Proposé. Le nœud `ml_predict`, `ml.load` dans un carnet et la fonction SQL `predict` utilisent la crate `pnex-ml`. Un nœud Starlark de flow n'appelle pas de modèle (choix de Shan, 2026-12-16). D1210 reste valable pour les modèles de décision.

### D1321 — Le réentraînement propose, une personne déploie

Proposé. Application de D1135 : le moteur propose une version en `staging`, une personne déplace `prod`.

### D1322 — Étude des outils du marché avant le code

Choix de Shan (2026-12-16). Le lot NB0 étudie MLflow, Pachyderm et les outils voisins avant NB2.

### D1323 — Une section « ML », un seul stockage

Choix de Shan (2026-12-16). Carnets, Entraînements, Modèles et Vision Lab forment le groupe « ML » du menu. Les modèles quittent complètement l'affichage de la Bibliothèque. Leurs fichiers restent des médias (D1316).

### D1346 — Un carnet est un manifeste

Choix de Shan (2026-12-18). Un carnet est un seul document YAML ou JSON, avec l'enveloppe des autres documents de PNeX (`pnex_core::manifest`). Les cellules sont dans `spec.cells`, dans l'ordre. Chaque cellule a un nom unique dans le carnet. L'éditeur, l'API et la CLI lisent et écrivent le même document. Un graphique prend la même enveloppe.

```yaml
apiVersion: pnex.io/v1
kind: Notebook
metadata: { name: cold_rooms }
spec:
  name: Chambres froides
  cells:
    - { name: intro, type: text, text: "# Chambres froides" }
    - name: chaud
      type: starlark
      code: |
        t = table("devices.temperature", as_of="2026-12-01")
        show(t.filter(col("temp") > 30))
    - { name: brut, type: sql, code: SELECT 1 }
    - { name: courbe, type: chart, chart: markets/candles }
```

Le serveur garde le texte tel qu'il est écrit, avec ses commentaires. Une route de cellule ajoute, change, déplace, renomme ou retire une seule cellule. Elle réécrit le document en YAML : les commentaires placés hors du code sont perdus.

`POST /notebooks/run` reçoit le document et le nom de la cellule. La personne peut donc exécuter un code qu'elle n'a pas enregistré.

### D1347 — Le plan est un JSON propre à PNeX

Choix de Shan (2026-12-18, Q-NB2). Les étapes sont typées (`pnex_core::notebook::plan`). Le serveur peut donc contrôler un plan sans DataFusion. Substrait est écarté : binaire, plus dur à contrôler.

### D1348 — NB1 n'attend pas le grand volume

Choix de Shan (2026-12-18). Le worker vient d'abord, puis les routes, puis la page.

### D1349 — Pas d'état caché entre les cellules

Accepté (choix de Shan, 2026-12-18), codé. Exécuter une cellule évalue d'abord les cellules `starlark` qui la précèdent. Elles construisent des plans sans lire de ligne, donc leur coût est négligeable. Le résultat ne dépend jamais de l'ordre des clics.

Décisions amendées :

| Décision | Changement |
|---|---|
| D553 | Python exclu, y compris en déploiement séparé, sauf la chaîne de build du firmware |
| D559 | Levée, remplacée par D1314 |
| D560 | Inchangée : le SDK Python reste un client externe généré. Rien dans PNeX n'en dépend (choix de Shan, 2026-12-16) |
| D1211 | La page d'exploration reste la voie de l'étiquetage. Le carnet est la voie du code |

## 6. Interfaces

Tout est proposé, sauf mention contraire. Les noms sont à confirmer au lot correspondant.

| Route | Opération | Permission |
|---|---|---|
| `GET /api/v1/notebooks`, `GET …/{id}`, `GET …/{id}/versions`, `GET …/{id}/versions/{n}` (écrites) | `notebooks_list`, `notebooks_get`, `notebooks_versions`, `notebooks_version_get` | `notebooks:read` |
| `POST /api/v1/notebooks`, `PUT …/{id}` (écrites) | `notebooks_create`, `notebooks_update` | `notebooks:write` |
| `PUT /api/v1/notebooks/{id}/cells/{name}` (écrite) | `notebooks_cell_put` | `notebooks:write` |
| `DELETE /api/v1/notebooks/{id}`, `DELETE …/{id}/cells/{name}` (écrites) | `notebooks_delete`, `notebooks_cell_delete` | `notebooks:delete` |
| `POST /api/v1/notebooks/run` (écrite) | `notebooks_run` | `analysis:run` (existante) |
| `GET /api/v1/ml/runs`, `GET …/{id}` | `ml_runs_list`, `ml_runs_get` | `ml:read` (existante) |
| `GET /api/v1/ml/runs/compare?ids=` | `ml_runs_compare` | `ml:read` |
| `POST /api/v1/ml/runs/{id}/cancel` | `ml_runs_cancel` | `ml:train` |
| `POST /api/v1/ml/runs/{id}/reproduce` | `ml_runs_reproduce` | `ml:train` |
| `PUT /api/v1/ml/models/{id}/aliases/{alias}` | `ml_models_alias_set` | `ml:deploy` |

Tables PostgreSQL :

| Table | Contenu |
|---|---|
| `analysis_queries.job` | Plans d'une cellule `starlark` et versions de Table fixées par le serveur. `sql` garde alors le code de la cellule |
| `notebooks`, `notebook_versions` | Carnet et versions en ajout seul, à `expected_version` |
| `ml_runs` | État, origine, carnet et version, cellule, moteur, paramètres, graine, métriques, battement, version de modèle produite. Remplace `lab_training_runs` |
| `ml_run_inputs` | Table, version Iceberg lue |
| `ml_models` (existante) | Plus `engine`, `signature`, nouvelles valeurs de `task` |
| `ml_model_aliases` | Modèle, alias, version pointée, auteur, date |

Crates :

| Crate | Rôle |
|---|---|
| `pnex-ml` (nouvelle) | Inférence commune (`tract`, `linfa`, `candle`), signature, chargement par sha256 |
| `pnex-node-ml` (nouvelle) | Nœud de flow `ml_predict` |
| `pnex-pipeline-worker` | Traduction des plans, entraînements, fonction SQL `predict` |
| `pnex-core::starlark_sandbox` | API Starlark des carnets (`table`, `col`, `ml.*`) |

Codes écrits : `notebook-plan-invalid`, `notebook-invalid`, `notebook-not-found`, `notebook-key-taken`, `notebook-version-conflict`. Codes proposés : `ml-run-interrupted`, `ml-model-load-failed` (existant), `ml-model-no-signature`, `ml-alias-signature-mismatch`, `ml-table-version-purged`.

## 7. Reste à faire

- **Avant le code** : lire le tableau « Suivi » du dernier audit (`CLAUDE.md`, règle du 2026-12-05).
- **Libellés** : « Modèle de vision » (`media-kind-model`) et le sous-titre de la page Modèles ne parlent que de vision. NB8 les corrige et met à jour `design-system.md` §5.
- **Accès S3 du worker** : ses identifiants n'ouvrent pas la bibliothèque (SEC-61). NB3 doit dire comment le modèle passe du worker à la bibliothèque. Piste : une adresse signée par le serveur, comme D1310.
- **Q-NB9** : plafond de mémoire et de durée d'un entraînement. `linfa` charge ses données en mémoire : une Table de plusieurs To ne tient pas. Au-delà du plafond, PNeX refuse l'entraînement ou tire un échantillon enregistré. Bloque NB2.
- **Q-NB10** : le calcul du Vision Lab reste dans le process API (D204), ou passe au worker avec `ml_runs`. Bloque NB2.
