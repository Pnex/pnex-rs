# Catalogue de données (D1189–D1206, D1221–D1231)

| | |
|---|---|
| **Roadmap** | P2.49, décision #30 |
| **Statut** | Lots DC0 et LG0 codés le 2026-12-12 (§7). Le reste est proposé. D1189, D1199 et D1200 sont des choix de Shan (2026-12-12). D1190 (responsable) et D1206 aussi. Shan a délégué le choix de D1222, D1230 et D1231 (2026-12-12). Les autres attendent sa relecture, dont D1221 et D1229 (codées) et D1223–D1228. |
| **Repose sur** | `pipelines.md` (Tables, lignage, contrôles), `connectors.md`, `ontology.md` (D176–D190), `ontology-identity.md` (D369), `governance.md` (OP3), `proposals.md`, `analysis.md` (règles), `doc-search.md` (P2) |
| **Benchmark** | `docs/journal/bench/data-catalog.md`, `docs/journal/bench/openlineage.md` |

## 1. Résumé

Le catalogue de données décrit chaque donnée de l'org : son sens, son responsable, son origine et sa fiabilité. Il couvre les Tables de PNeX et celles qui restent chez le client. Il s'adresse aux équipes métier, aux équipes data et aux agents IA. PNeX doit pouvoir **remplacer** un catalogue séparé (OpenMetadata, DataHub), et reprendre ce qu'il contient. Le catalogue vit dans l'ontologie : une Table, un terme, un client et une machine y sont des objets reliés.

## 2. Concepts

- **Catalogue de données** : les objets de données de l'org, avec leur sens, leur responsable et leur état.
- **Table externe** : Table dont les lignes restent chez le client. PNeX garde ses colonnes, son profil, ses contrôles et son lignage.
- **Collecte de métadonnées** : pipeline qui lit la structure d'une source, sans lire ses lignes.
- **Actif externe** : rapport, traitement ou modèle d'un outil du client, connu par sa seule description.
- **Terme** : mot métier défini une fois, dans le **glossaire** de l'org.
- **Domaine** : part de l'org qui répond de ses données (Ventes, Maintenance).
- **Produit de données** : ensemble de Tables publié pour un usage, avec un responsable.
- **Responsable** : personne ou unité organisationnelle qui répond d'une Table. Son rôle est métier, technique ou référent.
- **Contrat de données** : engagement versionné sur une Table : colonnes, contrôles, fraîcheur, conditions d'usage.
- **Certification** : avis daté d'une personne qui recommande une Table.
- **Contrôle** : condition vérifiée sur une Table (D576). Il est **bloquant** ou il **alerte**.
- **Incident de données** : suivi d'un contrôle en échec, de son ouverture à sa résolution.
- **Lignage par colonne** : colonnes lues pour calculer une colonne.
- **Arête directe** : la valeur de sortie vient de la colonne lue.
- **Arête indirecte** : la colonne lue choisit, joint, groupe ou trie les lignes, sans entrer dans la valeur.
- **Arête supposée** : arête déduite du seul fait qu'un traitement lit une Table et en écrit une autre.
- **Nom canonique** : nom d'une Table externe, calculé de la même façon par tous les outils : un espace (`postgres://hote:5432`) et un nom (`base.schema.table`).
- **Run externe** : une exécution d'un traitement du client, connue par ses événements.
- **Événement OpenLineage** : message d'un outil du client qui décrit un run, un traitement ou une Table. Une **facette** est un document nommé qu'il porte.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  dom[Domaine] -->|contient| tab[(Table)]
  prod[Produit de données] -->|publie| tab
  per[Responsable] -->|répond de| tab
  tab -->|a| col[Colonne]
  terme[Terme] -->|définit| col
  ctr[Contrat] -->|engage| tab
  ctr -->|porte| chk[Contrôle]
  chk -->|vérifie| tab
  chk -->|ouvre| inc[Incident de données]
  ext[Actif externe] -->|lit ou écrit| tab
  col -->|lignage| col
```

## 3. Fonctionnement

### 3.1 Une Table est un objet de l'ontologie (D1189, D1190)

Une Table est un type natif (`dataset`), comme un flow ou une page. Son contenu reste en place (D177). Une ligne d'identité dans `objects`, tenue par des déclencheurs SQL, suffit pour lui donner des propriétés, des liens, un historique, des propositions et une place dans la recherche.

Le pack `data_catalog` porte tout le métier : description, glossaire, domaines, produits, contrats, certification. Le moteur ne connaît aucun de ces mots. Une org sans ce pack garde ses Tables telles quelles.

Un marquage vit sur la Table, jamais sur son objet. Le marquage posé depuis la fiche de l'objet s'écrit donc sur la Table. Le responsable d'une Table ne reçoit aucun droit de plus.

**Équipe de PNeX et structure de l'entreprise.** Les deux peuvent porter le même nom, mais elles restent séparées.

| | Équipe (`iam.md` D286) | Unité organisationnelle (`org_unit`) |
|---|---|---|
| Lieu | Page Accès | Ontologie, pack `org_structure` |
| Question | Qui a le droit de faire quoi ? | Qui travaille où, et répond de quoi ? |
| Membres | Membres de l'org PNeX | Personnes, même sans compte PNeX |
| Donne des droits | Oui | Jamais |

Une équipe peut nommer l'unité à laquelle elle correspond (`iam_teams.unit_id`). Seule une personne avec `iam:write` pose ce lien. Il ne donne aucun droit et ne copie aucun membre.

La page « Glossaire » est la liste des objets de type Terme. La hiérarchie `glossary` du pack range les termes du plus large au plus précis.

Une colonne reste une entrée du schéma de la Table. Elle devient un objet seulement quand une personne ou un agent la **décrit** : description, terme, responsable (D1191). Une org de 10 000 Tables n'écrit donc pas 500 000 objets vides.

**Glossaire et définitions de l'ontologie.** Les deux se complètent. Un **terme** dit ce qu'un mot veut dire pour l'organisation, et une personne le cherche. Une **définition** dit ce qu'un type ou une propriété contient, et elle accompagne l'objet jusqu'à chaque IA (`ontology.md` D1220). Un objet PNeX se décrit donc sans glossaire. Le glossaire reste utile pour deux besoins : l'approbation d'un sens officiel, et les mots qui ne sont pas un champ.

### 3.2 Entrée des données du client

```mermaid
---
config:
  layout: elk
---
flowchart LR
  src[(Source du client)] --> con[Connecteur]
  con --> col[Collecte de métadonnées]
  col -->|colonnes| ext[(Table externe)]
  col -->|identité externe| act[Actif externe]
  con -->|lignes, si l'org le choisit| tab[(Table)]
  ol[Événement OpenLineage] --> lin[Lignage]
  dbt[Fichiers dbt] --> lin
  autre[Catalogue à remplacer] -->|reprise| pas[Passerelle]
  pas --> ext
  pas --> act
  pas --> lin
```

- **Collecte (D1195)** : un pipeline planifié lit la structure, jamais les lignes. Il suit D998 : ce que la source affirme est écrit, ce que PNeX déduit est proposé.
- **Lecture directe (D1196)** : une Table externe se lit par son connecteur, avec un plafond de lignes et une durée maximale. Elle porte les marquages de la Table, et chaque lecture passe les mêmes droits. Le bouton « Copier dans PNeX » crée l'import.
- **Passerelle (D1197)** : PNeX lit l'export JSON de la collecte de DataHub et l'API d'OpenMetadata. Deux usages : reprendre un catalogue existant, et profiter de leurs connecteurs pour une source que PNeX ne lit pas encore. Ces connecteurs tournent chez le client, hors du cœur (D553).
- **Disparition** : un objet absent de trois collectes complètes passe à « Disparu ». La collecte ne supprime rien.

### 3.3 Lignage par colonne (D1192, D1193)

```mermaid
sequenceDiagram
  participant P as Pipeline ou historique de requêtes
  participant W as Worker
  participant L as Lignage
  participant V as À valider
  P->>W: requête SQL
  W->>W: plan logique avec les colonnes connues
  alt plan résolu
    W->>L: arêtes de colonnes
  else fonction ou colonne inconnue
    W->>L: arêtes de Tables seulement
  end
  L->>L: colonne copiée telle quelle : la description suit
  L->>V: colonne calculée : le terme est proposé
```

- Une étape `sql` de PNeX donne ses arêtes à partir du plan que DataFusion exécute. Ce lignage est exact : il vient de l'exécution.
- Une requête du client passe par le même code, avec le dialecte de sa base. Ce lignage est **déduit**.
- Une arête relie une sortie aux seules entrées qui l'alimentent (D1221). Dans un pipeline, chaque table de travail garde donc ses Tables d'origine.
- Une colonne lue par un filtre, une jointure ou un tri donne une arête **indirecte** vers la Table entière (D1222). L'UI la montre à la demande.
- Une étape `write objects` relie une colonne à une propriété d'un type d'objet (D1223). Le lignage va ainsi de la base du client jusqu'à l'ontologie.
- Chaque arête dit son origine : `run`, `query`, `openlineage`, `dbt`, `import`, `manual`. L'UI montre cette origine. Une arête `run` n'est jamais modifiable.
- Une valeur propagée montre la colonne d'où elle vient. Elle ne remplace jamais une valeur écrite par une personne.

### 3.4 Contrôles et incidents (D1194)

| Famille | Exemple | Lecture |
|---|---|---|
| Volume | Entre 1 000 et 5 000 lignes ; baisse de 20 % au plus | Transaction, ou compte chez le client |
| Fraîcheur | Nouvelle version toutes les 24 h | Transaction, colonne de date, ou journal de la base |
| Colonnes | Les colonnes attendues, avec leur famille de type | Schéma |
| Valeurs | Non vide, unique, dans une liste, entre deux bornes, forme attendue | Lignes |
| Statistiques | Moyenne, médiane, somme, écart type, part de valeurs vides | Profil |
| SQL | Aucune ligne rendue par une requête | Lignes |
| Anomalie | Écart à l'historique du contrôle | Résultats passés, 14 jours au moins |

Un contrôle bloquant agit au commit d'une Table de PNeX : il annule la transaction (D576). Sur une Table externe, aucun contrôle ne bloque. Il alerte.

```mermaid
stateDiagram-v2
  [*] --> Nouveau : un contrôle échoue
  Nouveau --> Pris_en_compte : une personne le prend
  Nouveau --> Assigne : le responsable est connu
  Pris_en_compte --> Assigne
  Assigne --> Resolu : motif obligatoire
  Pris_en_compte --> Resolu
  Nouveau --> Resolu : le contrôle passe de nouveau
  Resolu --> [*]
```

Un contrôle a au plus un incident ouvert. Un échec après la résolution ouvre un nouvel incident. L'incident nomme les Tables et les flows en aval. L'avis part au responsable (D1067).

### 3.5 Contrat, certification et conditions d'usage (D1198)

Un contrat est un document versionné, au format ODCS pour l'échange. Une personne active chaque version. Le contrat réunit des contrôles qui existent déjà : il n'ajoute pas de deuxième moteur. Une version qui retire une colonne promise est une **rupture** : elle passe par une proposition, et chaque responsable en aval reçoit un avis.

Une certification porte son auteur, sa date et une note. Elle tombe seule quand le contrat est rompu ou quand une colonne disparaît. Elle ne donne aucun droit.

Les agents lisent le catalogue avant les données. La recherche leur rend d'abord les Tables certifiées. Les conditions d'usage du contrat font partie de la réponse de l'outil.

### 3.6 Usage et recherche (D1201, D1202)

PNeX compte les lectures par Table, par colonne et par jour. Une org voit les Tables les plus lues, et celles que personne ne lit. Le nom d'un lecteur est une donnée personnelle : il exige un droit à part.

La recherche par le sens complète la recherche par mots. Elle porte sur les titres, les descriptions et les termes, jamais sur les lignes.

### 3.7 Réception d'OpenLineage (D1224–D1228)

Spark, Airflow, dbt, Flink et Trino savent déjà émettre des événements OpenLineage. PNeX les reçoit. Aucun agent de PNeX ne tourne dans ces outils.

```mermaid
sequenceDiagram
  participant O as Outil du client
  participant R as Réception
  participant X as Run externe
  participant N as Noms canoniques
  participant L as Lignage
  participant V as À valider
  O->>R: événement START, avec les entrées
  R->>R: droits, taille, liste blanche des facettes
  R->>X: cumul par identifiant de run
  O->>R: événement COMPLETE, avec les sorties
  R->>X: cumul et état final
  X->>N: nom ou alias de chaque Table
  N-->>X: Table connue, ou nouvelle Table externe
  X->>L: arêtes du run
  X->>V: responsable, terme ou marquage proposé
```

**Lecture des arêtes.** Le serveur prend la première source présente, dans cet ordre :
1. La facette `lineage` de l'événement. Elle est complète : le serveur n'ajoute aucune arête entre Tables.
2. La facette `columnLineage` de chaque sortie.
3. Toutes les entrées vers toutes les sorties. Avec plusieurs entrées et plusieurs sorties, ces arêtes sont **supposées**.

**Bord du traitement.** Le traitement devient un actif externe. Un lien `reads` ou `writes` le relie à chaque Table de l'événement. Une alerte sans sortie connue et un appel d'API sans entrée connue restent donc visibles.

**Durée d'une arête.**

```mermaid
stateDiagram-v2
  [*] --> Active : déclarée ou observée
  Active --> Active : vue de nouveau
  Active --> Fermee : une déclaration plus récente ne la contient plus
  Active --> Fermee : absente de trois runs réussis du traitement
  Fermee --> Active : vue de nouveau
```

- Un événement de traitement ou de Table (`JobEvent`, `DatasetEvent`) **déclare** : il remplace sa déclaration précédente.
- Un événement de run (`RunEvent`) **observe** : ses arêtes se cumulent pendant le run.
- Un run en échec n'ajoute rien au compte des trois runs. Un traitement continu ne finit pas : il garde ses arêtes, avec leur date de dernière vue.
- Une arête fermée reste lisible à sa date, comme un lien de l'ontologie (D179).

**Ordre et répétition.** Les événements arrivent en désordre et en double. Le serveur garde la facette dont `eventTime` est le plus récent. Deux envois du même événement donnent le même état.

## 4. Exigences

1. Une Table doit avoir une identité dans `objects`, créée et fermée avec elle.
2. Le moteur ne doit contenir aucun mot du glossaire, du contrat ni du domaine : le pack les porte.
3. Un objet Table doit exiger les mêmes marquages que ses lignes, dans l'explorateur, la recherche, le MCP et l'export (D801).
4. Le nom d'une colonne marquée doit rester visible seulement pour une personne habilitée.
5. Une collecte ne doit lire aucune ligne de la source.
6. Une collecte ne doit jamais remplacer une valeur écrite par une personne.
7. Une lecture directe doit être en lecture seule, plafonnée en lignes et en durée, et tracée si la Table est marquée.
8. Une arête de lignage doit dire son origine. Une arête `run` ne doit pas être modifiable.
9. Une valeur propagée doit nommer sa colonne d'origine.
10. Un marquage doit toujours suivre le lignage, par colonne comme par Table (D802).
11. Un contrôle doit avoir au plus un incident ouvert.
12. Un contrôle SQL doit passer par le moteur en lecture seule et ses fonctions permises.
13. L'import d'un contrat ODCS doit garder les champs que PNeX ne connaît pas, et l'export doit les rendre.
14. Une description écrite par l'IA doit être une proposition, avec sa paire humaine (D1135).
15. Une reprise doit être rejouable : deux passages donnent les mêmes objets, grâce à l'identité externe (D369).
16. Une reprise doit donner un rapport : repris, ignoré et motif, par sorte d'objet.
17. Un identifiant de connexion lu dans un catalogue à remplacer ne doit jamais être repris (R4, R16).
18. Une arête `run` ne doit relier une sortie qu'aux entrées dont elle dépend, directement ou non.
19. Un marquage doit suivre une arête directe, indirecte ou supposée (D1230). Le drapeau `masking` ne doit retirer aucun marquage (D802).
20. La collecte, la réception et la reprise doivent trouver la même Table externe, par la même fonction de nommage.
21. Un nom canonique ne doit contenir ni identifiant, ni mot de passe, ni paramètre d'URL.
22. La réception doit prendre l'org dans le jeton, jamais dans l'événement (R1).
23. La réception ne doit garder que les facettes de la liste blanche, et ne doit suivre aucune URL d'un événement.
24. Un événement ne doit jamais modifier une arête `run`, une valeur écrite par une personne ni un droit.
25. La réponse à un événement ne doit pas dire si une Table existait déjà dans PNeX.
26. Un événement reçu deux fois, ou en retard, doit donner le même état final.
27. Une transaction écrite par un run doit nommer ce run.

## 5. Décisions

### D1189 — Le catalogue vit dans l'ontologie
Choix de Shan, 2026-12-12. Une Table devient un type natif. Un catalogue à part, en tables SQL dédiées, est écarté : il referait les liens, l'historique, les propositions et les droits.

### D1190 — Un pack générique `data_catalog` porte le métier
Glossaire, domaines, produits, contrats, incidents, certification et responsables sont des types, des liens et des propriétés de ce pack. Ses états sont des transitions déclarées (D1062). Un responsable est une personne ou une unité organisationnelle (choix de Shan, 2026-12-12). Une équipe de PNeX sert aux accès : elle n'entre pas dans l'ontologie (§3.1). Le pack `org_structure` porte les unités, car d'autres domaines que le catalogue en ont besoin.

### D1191 — Une colonne devient un objet à la première description
Le schéma reste dans la Table. L'objet « colonne » a pour clé la Table et le nom de la colonne. Une colonne renommée à la source est une nouvelle colonne.

### D1192 — Lignage par colonne, lu dans le plan logique
Lève « pas de lignage par colonne » de D574. Un seul code parcourt le plan DataFusion, pour les pipelines de PNeX et pour le SQL du client. Aucun service de lecture SQL à part.

### D1193 — Une arête peut être déduite ou déclarée, avec son origine
Amende D574 (« jamais déclaré à la main »). Le lignage d'un outil externe ne peut pas venir d'une exécution de PNeX.

### D1194 — Contrôles étendus, horaire et incident
Étend D576. Les sept familles de §3.4 ont la même forme, bloquante ou en alerte. Le contrôle SQL couvre ce que les autres familles ne couvrent pas.

### D1195 — La collecte de métadonnées est un pipeline déclaratif
Une collecte est un YAML livré par un pack. Un connecteur en Rust existe seulement si le protocole l'exige. Amende D793 : un pack peut livrer le YAML d'un éditeur précis.

### D1196 — Table externe, lue en direct
Lève « tables virtuelles » de D797. Une Table externe est une Table : même page, mêmes droits, mêmes contrôles, même lignage.

### D1197 — Passerelle et reprise depuis un catalogue existant
PNeX lit l'export de DataHub et l'API d'OpenMetadata. L'identifiant d'origine devient l'identité externe. La position « garder OpenMetadata à côté de PNeX » n'est plus la cible.

### D1198 — Contrat au format ODCS, certification sans effet sur les droits
Le contrat réunit des contrôles existants. La certification informe. Les droits restent dans l'IAM et la gouvernance.

### D1199 — Stockages et entrepôts du client
Choix de Shan, 2026-12-12 : le marché le demandera. Lève D796 : PNeX lit et écrit un compartiment du client (S3, Azure, Google Cloud), par un connecteur, avec un secret du coffre. Le stockage interne des Tables reste le S3 de PNeX, sauf D1127 (catalogue Iceberg). Lève D797 pour SFTP, Elasticsearch et OAuth2 avec consentement. Les documents du client sont lus sur place, en lecture seule (`media.md` §3.15, D1381).

### D1200 — Changements d'une base au fil de l'eau
Choix de Shan, 2026-12-12. Lève « réplication logique » de D797. Le worker lit les changements par petits lots et écrit une transaction par lot. D578 reste vrai : une Table avance par transactions, jamais ligne à ligne.

### D1201 — Usage compté par PNeX
Compteurs par Table, par colonne et par jour. Le nom des lecteurs exige `catalog:usage`. L'historique de requêtes d'un entrepôt entre par la collecte, sans les valeurs littérales du SQL.

### D1202 — La recherche par le sens couvre le catalogue
Avance la phase P2 de `doc-search.md` : `pgvector`, modèle local. Elle couvre les objets du catalogue en plus des documents.

### D1203 — Les agents proposent, les personnes décrivent
Un agent lit le profil, le lignage et les requêtes, puis propose une description ou un terme. Les outils MCP du catalogue lisent. Une écriture est une proposition.

### D1204 — Complétude par les règles existantes
« Table sans responsable », « produit sans contrat » sont des règles d'objets (`analysis.md`). Elles demandent la réponse à une personne par « À valider ». Aucun moteur de formulaires.

### D1205 — Export du glossaire en RDF
Le glossaire sort en SKOS et entre en SKOS. Un point d'accès SPARQL attend une demande réelle : la requête d'ontologie (D185) couvre le besoin.

### D1206 — PNeX ne fait pas payer la gouvernance
Choix de Shan, 2026-12-12. Propositions, contrôles planifiés, certification et accès des agents restent dans le produit ouvert. Ce point sépare PNeX des deux produits comparés.

### D1221 — Une arête relie une sortie à ses vraies entrées
Corrige la mise en œuvre de D574. Avant, chaque `write` recevait toutes les Tables lues par la passe. Une Table gagnait alors de faux voisins, et des marquages sans raison. Maintenant, chaque table de travail porte ses propres Tables d'origine (`Exec.origins`), et une étape transmet celles de ses entrées. Dans un doute, le calcul garde l'origine : une arête oubliée laisserait passer un marquage ou un effacement. Les arêtes écrites avant LG0 restent. Un marquage déjà hérité se retire par une déclassification justifiée (D802). Pour un événement externe sans détail, l'arête est gardée avec `assumed`.

### D1222 — Une arête indirecte est gardée
Choix délégué par Shan, 2026-12-12. Amende D1192. Une colonne de filtre révèle une information : `WHERE arret_maladie` sur une liste de noms en est une. Sans l'arête, un marquage par colonne (exigence 10) laisse passer cette fuite. Vocabulaire fermé, repris d'OpenLineage : `identity`, `transformation`, `aggregation` pour une arête directe ; `join`, `group_by`, `filter`, `sort`, `window`, `conditional` pour une arête indirecte. Une arête indirecte ne propage ni description ni terme.

### D1223 — Une extrémité d'arête est un nœud du lignage et un champ
Remplace « Table et colonne de chaque côté ». Le nœud a la forme de D1089 (`table:`, `type:`, `pipeline:`, `flow:`, `source:`, plus `asset:`). Le champ est facultatif : une colonne ou une propriété. Une arête garde aussi son traitement (`via`). Le lignage par colonne atteint ainsi les types d'objets, donc l'ontologie.

### D1224 — L'actif externe est un type natif
Amende D1190. Le moteur écrit et lit ce nœud du lignage : il ne peut pas dépendre d'un mot d'un pack. `external_asset` devient natif, comme `dataset` (D1189). Le pack garde ses propriétés métier et ses liens de responsable. Un lien natif `part_of_asset` range une tâche dans son orchestration. La contenance n'est ni une donnée ni un déclencheur : elle ne crée aucune arête de lignage.

### D1225 — Un nom canonique par Table externe, avec ses alias
Une seule fonction de `pnex-core` calcule l'espace et le nom d'une Table, par sorte de source, selon les règles publiées d'OpenLineage. La collecte (D1195), la réception, dbt et la reprise l'appellent. La table `lineage_names` garde le nom principal et les alias. `external_ids` (D369) ne convient pas : elle admet une identité par système et 255 caractères. Un alias qui relierait deux Tables déjà connues devient une proposition, car une fusion ne se défait pas seule.

### D1226 — Un run externe cumule ses événements
Table `external_runs`, clé : org, espace du traitement, identifiant du run. Elle garde l'état, les dates, le run parent, les entrées et les sorties déjà reçues. Les arêtes se calculent à chaque événement, car un traitement continu ne finit jamais. Un run se garde 90 jours. Ses arêtes restent.

### D1227 — Une arête est déclarée ou observée, et elle se ferme
Une déclaration remplace la précédente. Une observation se cumule, puis se ferme après trois runs réussis sans elle. Ce seuil est celui de la disparition (§3.2). Rien n'est supprimé.

### D1228 — Facettes en liste blanche
La liste est dans `docs/journal/bench/openlineage.md` §3. Le document brut n'est jamais gardé. `environmentVariables`, `sourceCode`, `executionParameters`, `test` et la trace d'erreur sont refusés : ils portent des secrets ou des lignes. Le SQL est gardé sans ses littéraux, comme en D1201. Une description remplit seulement un champ vide. Un propriétaire ou une étiquette devient une proposition, car relier un nom à une personne est une déduction (D998).

### D1229 — Une transaction nomme son run
`dataset_transactions` porte `run_id`, vers `pipeline_runs`. Il est vide hors d'un pipeline, après la purge du run et pour une transaction plus ancienne que LG0. L'API le donne dans `TransactionWriter`. La page d'une Table montre ce run sous chaque version (« Voir l'exécution »). Une personne va ainsi d'une version de Table à la durée, aux étapes et aux erreurs du run qui l'a écrite. Complète D1085.

### D1230 — Un marquage suit toute arête, même supposée
Choix délégué par Shan, 2026-12-12. Un marquage en trop se retire par une déclassification justifiée (D802). Une fuite ne se rattrape pas. La fiche de la Table dit d'où vient le marquage, et si l'arête est supposée. Une arête précisée ou fermée ensuite ne retire aucun marquage seule.

### D1231 — PNeX reçoit OpenLineage et ne l'émet pas
Choix délégué par Shan, 2026-12-12. PNeX est la plateforme unique : les outils du client y envoient leur lignage (D1197). Le modèle garde les noms et le vocabulaire de la norme (D1222, D1225). Une émission peut donc s'ajouter plus tard sans changer une table. Elle passerait par la boîte d'envoi (D1061) et tairait les Tables marquées.

### Décisions levées ou amendées

| Décision | Avant | Maintenant |
|---|---|---|
| D574 | Pas de lignage par colonne ; rien à la main | Lignage par colonne (D1192), origine affichée (D1193) |
| D1190 | `external_asset` dans le pack | Type natif (D1224) |
| D1192 | Filtres et jointures hors du lignage par colonne | Arêtes indirectes gardées (D1222) |
| D576 | Six contrôles, au commit seulement | Sept familles, au commit ou à l'horaire (D1194) |
| D793 | Aucun connecteur par éditeur | Le YAML d'un éditeur est permis dans un pack (D1195) |
| D796 | Pas de stockage cloud externe | Connecteurs S3, Azure et Google Cloud (D1199) |
| D797 | Ni tables virtuelles, ni réplication, ni SFTP, ni OAuth2 | Toutes admises (D1196, D1199, D1200) |
| D1135 | Jamais de fine-tuning | Exception encadrée : `decision-models.md` D1207 |
| `doc-search.md` P2 | Après les autres lots | Avancée au lot DC7 (D1202) |

**Inchangé** : cœur en Rust (D553), PostgreSQL seul, pipeline pour l'ingestion et flow pour l'organisation (D998), R1–R23.

## 6. Interfaces

### 6.1 Types du pack `data_catalog`

| Type | Propriétés principales | Liens |
|---|---|---|
| `dataset` (natif, étendu) | `description`, `certified`, `certified_note`, `lifecycle` | `has_column`, `in_domain` (un seul), `stewarded_by` (attribut `role`) |
| `data_column` | `name` (avec la Table : clé), `description` | `defined_by` → `glossary_term` |
| `glossary_term` | `definition`, `synonyms`, `status` (brouillon, en revue, approuvé, déprécié) | `broader_term`, `related_term`, `replaced_by` |
| `data_domain` | `description` | `part_of_domain` |
| `data_product` | `description`, `status` | `publishes` → `dataset`, `consumes` → `dataset` |
| `data_contract` | `document` (ODCS), `status`, `version` | `covers` → `dataset` |
| `data_incident` | `status`, `severity`, `check`, `resolution` | `affects` → `dataset` |
| `external_asset` (natif, D1224) | `kind` (rapport, traitement, modèle), `url`, `system`, `mode` (par lots, continu) | `reads`, `writes` → `dataset` ; `part_of_asset` → `external_asset` |

### 6.2 Moteur

| Élément | Forme |
|---|---|
| Table externe | `datasets.connector_id` et `datasets.source_path`. Vides : Table de PNeX |
| Arêtes de lignage | Table `lineage_edges` : `from_node`, `from_field`, `to_node`, `to_field`, `via`, `origin`, `transform` (D1222), `declared`, `assumed`, `confidence`, `seen_at`, `valid_from`, `valid_to` |
| Noms canoniques | Table `lineage_names` : `namespace`, `name`, Table, `alias`. Unique par org, espace et nom |
| Runs externes | Table `external_runs` : espace, run, actif, `state`, dates, run parent, entrées et sorties (D1226) |
| Run d'une transaction | `dataset_transactions.run_id` (D1229) |
| Nœud d'un actif | `asset:<uuid>` dans `GET /api/v1/lineage/{node}`, sorte `asset` |
| Contrôles | `Checks` (D576) étendu dans `pnex_core::pipelines`, dernier état en base, historique au service de mesures |
| Réception OpenLineage | `POST /api/v1/openlineage` (un événement) et `POST /api/v1/openlineage/batch` (une liste, réponse par événement au format de la norme). Jeton d'un compte de service avec `catalog:ingest`. MCP : `EXCLUDED` (motif machine) |
| Bornes de la réception | 5 Mio par requête, 100 événements par lot, 10 000 arêtes de colonnes par événement. Au-delà, le serveur garde les arêtes de Tables |
| Reprise | `POST /api/v1/catalog/imports`, rapport en `GET` |
| Permissions | `catalog:read`, `catalog:write`, `catalog:certify`, `catalog:usage`, `catalog:ingest` (écrit par la réception seulement) |
| Commandes | Générées du contrat d'API (D251) |

## 7. Reste à faire

Chaque lot livre le contrat d'API, l'IAM, le MCP, les clés `.ftl`, la garde du lexique, la fiche de l'assistant, la page du guide et ses tests.

| Lot | Contenu | Fini quand |
|---|---|---|
| **DC0** (codé) | Table en type natif, packs `data_catalog` et `org_structure` : description, responsable, domaine, glossaire. Section « Catalogue de données » sur la page de la Table, groupe « Tables » de la recherche globale | Une Table a un responsable, un domaine et un terme, trouvés par la recherche globale et par le MCP. Une personne sans habilitation ne voit pas la Table marquée |
| **LG0** (codé) | Vraies entrées d'une sortie (D1221) et run d'une transaction (D1229). Aucune dépendance aux autres lots | Un pipeline qui lit A et B, puis écrit C depuis A et D depuis B, donne deux arêtes. Le marquage de B n'atteint pas C |
| **DC1** | Noms canoniques (D1225). Table externe et collecte : PostgreSQL, MySQL, SQL Server, S3, Azure, Google Cloud, Snowflake, BigQuery, Databricks | 10 000 Tables collectées en moins de 10 minutes sur le banc |
| **DC2** | Passerelle, reprise d'OpenMetadata et de DataHub, dbt, OpenLineage (§3.7, D1224, D1226–D1228), lignage du SQL client | Une instance de démonstration de chaque produit est reprise, rapport à l'appui. Un run Airflow qui lance Spark relie ses Tables à celles de la collecte, sans doublon |
| **DC3** | Colonnes décrites, profil complet, certification, règles de complétude, proposition de description par un agent | Un agent choisit la Table certifiée entre deux Tables proches |
| **DC4** | Lignage par colonne des pipelines de PNeX, arêtes indirectes (D1222), colonne vers propriété (D1223), propagation | La colonne d'un tableau de bord remonte jusqu'à la colonne de la source |
| **DC5** | Contrôles étendus, horaire, incidents, avis au responsable | Une valeur hors liste ouvre un incident, et la correction le ferme |
| **DC6** | Contrats ODCS, produits de données | Un contrat exporté puis importé est identique |
| **DC7** | Usage, recherche par le sens, SKOS | « chiffre d'affaires par client » trouve la Table des factures |
| **DC8** | Power BI, Tableau, Metabase, Airflow ; changements d'une base au fil de l'eau | Un rapport Power BI montre ses colonnes d'origine |

À mesurer avant de coder :

- **DC4, DC2** : la part des requêtes réelles que le plan DataFusion sait résoudre, par dialecte. Sous 80 %, chercher une autre lecture du SQL avant d'écrire du code.
- **DC1** : l'état des clients Rust de SQL Server, Snowflake et Databricks. Oracle demande une bibliothèque native : à trancher à la première demande.

L'ordre des lots est un choix de Shan (2026-12-12) : après DC0, les sources du client et la reprise d'un catalogue existant passent avant la qualité et les contrats.

LG0 est passé avant DC1 (choix de Shan, 2026-12-12), car DC4 en dépend.
