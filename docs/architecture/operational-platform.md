# Plateforme opérationnelle complète : périmètre et décisions levées (D551–D568)

| | |
|---|---|
| Statut | Périmètre validé le 2026-11-03. OP1 en grande partie livré. OP2, OP3, OP5 et OP9 livrés. État des lots au **§2** |
| Numérotation | **D551…D568**, lots **OP1…OP15** |
| Repose sur | `ontology.md`, `pipelines.md`, `iam.md`, `proposals.md`, `agents.md` (§3.3), `viz.md`, `security.md` §8, `app-builder.md`, `external-apps.md` |
| Sécurité | Chaque lot passe `security.md` §6. Un finding = une ligne SEC-n au §7 |

## Résumé

PNeX vise toutes les capacités civiles d'une plateforme opérationnelle ontologique. Le militaire est
exclu. Ce document fixe ce périmètre et lève les décisions antérieures qui le bloquaient (§9). Le
travail est découpé en quinze lots, OP1 à OP15. Chaque lot a son PRD avant le code. Le document
porte aussi D998, la règle des trois couches : ingérer, manipuler, organiser (§3).

## Concepts

- **Lot (OP1…OP15)** : ensemble de capacités livré sous un PRD propre (§2).
- **Table** : données versionnées par transactions sur S3, cataloguées dans PostgreSQL (D554).
  Le code dit `dataset`.
- **Connecteur** : cadre commun de lecture, d'écriture retour et de CDC vers un système externe
  (D555).
- **Branche** : mécanisme unique pour données, schémas, applications et flows (D556).
- **Porte de validation** : politique qui donne un mode par agent et par opération (D563).
- **Action physique** : action d'ontologie déclarée `physical`, exécutée par un flow déployé par un
  humain (D564).
- **Enveloppe** : limites d'une action physique : plage, vitesse, durée, fréquence,
  interverrouillage (D564).
- **Lien affirmé** : lien qu'une source déclare. Le mapping de l'import le pose (D998).
- **Lien déduit** : lien qu'aucune source n'affirme. Un flow ou un humain le pose (D998).

Les diagrammes de D998 (§3) et de D563 (§6) montrent les relations entre ces termes.

## 1. Principe (D551–D553)

### D551 — Toute capacité d'une plateforme opérationnelle ontologique, sauf le militaire

PNeX vise les capacités civiles du marché des plateformes opérationnelles : données versionnées,
ontologie, applications, analyse, IA, gouvernance, livraison logicielle, edge. Une décision
antérieure qui l'empêche est levée ou amendée (§9).

**Hors périmètre, sans exception** : ciblage, planification de mission, systèmes d'armes,
intégration tactique, réseaux classifiés, habilitations étatiques de défense, offres destinées aux
forces armées.

**Exclus aussi, faute de besoin et pour raison légale** : reconnaissance faciale et identification
biométrique à distance (`cases.md` §4). L'OSINT sur les personnes reste exclu tant que l'accès par
finalité (OP3) et un avis juridique n'existent pas (Q-O3).

### D552 — Aucun éditeur de référence nommé

Ni le repo, ni l'UI, ni le site, ni un commit ne nomment l'éditeur de référence ou ses produits. Les
capacités portent des noms génériques. PNeX ne reprend ni ses noms, ni ses visuels, ni ses textes,
et ne se vend jamais par comparaison à un éditeur nommé.

### D553 — Le cœur reste en Rust

Tout ce qui est requis pour faire tourner PNeX est en Rust. Python est exclu, même en déploiement
séparé. Seule exception : la chaîne de build du firmware (PlatformIO, esptool), dans l'image
`pnex-builder` (D1314, `notebooks.md`). La JVM entre seulement dans un **déploiement optionnel,
séparé et débranchable**, jamais comme dépendance du cœur. PNeX n'embarque ni Spark ni Flink. Les transformations et le streaming passent par un moteur Rust (Q-O1).
Les gros traitements répartis passent par Ballista (`large-volume.md` D1058).
Les règles de licence (briques permissives) ne changent pas.

## 2. Lots : contenu et état

L'ordre fixé (OP1 → OP2 → OP3, puis OP5 et OP9) est livré. La suite dépend de la demande client. L'état
détaillé et le reste de chaque lot sont dans son PRD.

| Lot | Capacités | État | PRD | Dépend de |
|---|---|---|---|---|
| **OP1** | Tables versionnées (transactions, historique, retour dans le temps), lignage amont et aval, santé des données, ordonnanceur à dépendances, type d'objet adossé à une Table | En grande partie livré | `pipelines.md` | — |
| **OP2** | Framework de connecteurs, bases (D352), SaaS et ERP, écoute de webhooks. Écriture retour : D1069. Stockage cloud du client, CDC et tables virtuelles : `catalog.md` (D1196, D1199, D1200) | Livré (CN1–CN5) | `connectors.md` §3.10 | OP1 |
| **OP3** | Droits par ligne (I4, I5), marquages obligatoires, habilitations utilisateur, accès par finalité, justification d'accès, détection de données sensibles, pseudonymisation, SAML, export d'audit, droits des personnes | Livré (G1–G7). Restent SAML et I4 général | `governance.md` §7 | — |
| **OP4** | Branches transverses : données, ontologie, applications, flows ; revue et fusion ; polymorphisme (interfaces) d'ontologie | Non commencé | — | OP1 |
| **OP5** | Agrégats d'objets, analyse tabulaire sans code, canevas d'analyse objets et séries, SQL en lecture, règles sans code avec rejeu historique, blocs vivants dans les pages | Livré (AN1–AN4, D829), avec les agrégats | `analysis.md` §2, `viz.md` | OP1 |
| **OP6** | Tableur et traitement de texte (D558) | Non commencé | — | — |
| **OP7** | Carnets Starlark, entraînements, modèles (D1314) | Remplacé par NB0–NB8. NB1 codé | `notebooks.md` | OP1, OP3 |
| **OP8** | SDK typés générés, applications en code sur origine isolée, génération d'application par l'IA, formulaires hors ligne (D560) | Non commencé | — | OP3 |
| **OP9** | Validation générique (D563) | Livré (VG1–VG3) | `agents.md` §3.12 | P2.29 |
| **OP10** | Action physique gouvernée (D564) | Non commencé | — | OP9, P0.1, P0.3 |
| **OP11** | Agents (A0–A5), évaluation des fonctions LLM, chaînes de prompts dédiées, analyse conversationnelle, OCR, extraction de tableaux, vecteurs, scénarios what-if, modèles tabulaires, objectifs et dérive (D565) | Non commencé | — | OP5 |
| **OP12** | Centre de livraison, canaux, canari, SBOM et vulnérabilités de parc, air-gap, hub de kits avec kits payants (D562) | Non commencé | — | — |
| **OP13** | Simulation de jumeau, graphes causaux, process mining, ordonnancement Gantt à contraintes, revue CAD | Non commencé | — | OP5 |
| **OP14** | Inférence embarquée pilotée par le serveur, chaînage de modèles entre sites, réalité mixte via SDK, imagerie satellite civile (D566) | Non commencé | — | OP8, OP10 |
| **OP15** | Packs sectoriels civils : production, énergie, supply chain, achats, LCB-FT, assurance, santé, retail, finance | Non commencé | — | OP2, OP5 |

Décisions des lots : D791–D806 (OP2, OP3), D825–D832 (OP5), D833–D840 (OP9). Le secret d'un webhook est
généré ou collé (choix de Shan, 2026-11-20).

La certification (ISO 27001, SOC 2, SecNumCloud, HDS) n'est pas un lot de code. Ses exigences se tracent
dans `security.md` §8.

## 3. Données (D554–D557, D998)

### D554 — La Table devient une notion du noyau

Une Table est versionnée par transactions sur S3, en Parquet. Iceberg devient son format et son
catalogue, dans PostgreSQL (`large-volume.md` D1060). Un type
d'objet peut être adossé à une Table. Le stockage JSONB reste le défaut. L'exécution écrit le
lignage, personne ne le déclare à la main.

### D555 — Connecteurs : un cadre unique, y compris en écriture

Lecture, écriture retour et CDC passent par un cadre commun, en liste blanche d'egress (R8), avec
les secrets au coffre. L'écriture retour vers un système externe est une action de l'ontologie,
soumise à D563. Les connecteurs CRM et ERP démarrent à OP2. Ils s'appuient sur l'identité externe (D369). Forme de l'écriture retour :
`ontology.md` D1069.

### D556 — Branches : un seul mécanisme transverse

Une branche couvre données, schémas, applications et flows. Un flow sur branche **ne touche jamais
le physique** (D564). Fusion = revue humaine.

`ontology-evolution.md` D1449 précise ce point (choix de Shan, 2026-12-20). La branche porte les définitions. Le
scénario (D1448) porte les valeurs des objets.

### D557 — Analyse : lecture seule, droits de l'appelant

SQL, analyse tabulaire et règles lisent sous les droits de l'appelant, marquages et lignes compris.
D353 est levée : le moteur SQL est retenu (Q-O1). Une règle crée une alerte ou une proposition. Elle
agit seulement à travers D563.

### D998 — Trois couches : ingérer, manipuler, organiser (choix de Shan, 2026-11-18)

Un pipeline ingère. Un flow, ou un humain, organise l'ontologie. Une décision d'organisation n'est
jamais figée dans la collecte : elle se rejoue sur l'état courant. D998 amende D934 et D996 (§9).
D788 prévoyait déjà cette séparation : la recette cherche, un flow du pack score et écrit. T3 la
livre en flow.

| Couche | Ce qu'elle fait | Outil |
|---|---|---|
| **1. Ingestion** | Gros volumes : données publiques, fichiers lourds, collecte web longue (pause et reprise, D995). Planifiée, ajout puis réconciliation (clé naturelle, différence, reprise par élément D937). Stocke le brut, rejouable sans effet de bord | Pipeline |
| **2. Petites données et manipulations** | Une page ponctuelle, un enrichissement, une réaction à un événement, un petit calcul | Flow (ou pipeline si c'est plus simple : une page ponctuelle va dans l'un ou l'autre) |
| **3. Organisation de l'ontologie** | Faire et défaire les liens **déduits** (rapprochement, rattachement, propositions, « chercher encore »), à tout moment, sur les données telles qu'elles sont **maintenant** | À la main, ou flow (score déterministe, LLM en option) |

```mermaid
---
config:
  layout: elk
---
flowchart LR
  SRC[Source] --> PIP[Pipeline : couche 1]
  PIP -->|brut, liens affirmés| ONT[Ontologie]
  EVT[Petite donnée, événement] --> FL2[Flow : couche 2]
  FL2 --> ONT
  ONT -->|ontology_trigger, dataset_trigger| FL3[Flow ou humain : couche 3]
  FL3 -->|lien déduit| PROP[Proposition]
  PROP -->|acceptée| ONT
  FL3 -->|seuil sûr déclaré| ONT
  FL3 -->|pipeline_ask| PIP
```

Règles :

- **Un lien affirmé par la source reste de l'ingestion.** Exemple : « X est la mère de Y » dans un
  registre ou dans GLEIF. Ce lien est une donnée, et le mapping de l'import le pose. La couche 3
  porte seulement les liens qu'aucune source n'affirme.
- **La couche 3 est rejouable.** Un changement de données la déclenche (nouvel objet, propriété
  modifiée, nouveau candidat), ou une personne à la main. Elle relit l'ontologie au lieu d'un sujet
  copié.
- **Le LLM n'est ni la seule voie ni un écrivain direct.** Une org sans fournisseur (D119, D565)
  organise par le score déterministe. Le LLM tranche les cas ambigus. Un lien déduit passe par une
  proposition (D367, `link_upsert` en `propose`), sauf au-dessus d'un seuil sûr déclaré. Il passe
  aussi par la porte D563 quand elle s'applique.
- **Le volume et la planification séparent la couche 1 de la couche 2**, pas « web ou non ». Le
  runtime de flows exécute du code utilisateur et ne voit pas les octets (`pipelines.md` §3.2).
- **Un calcul dérivé est admis en couche 1.** Une table recalculée entièrement depuis ses sources
  (agrégat, indicateur) n'est pas une décision figée.
- **Tout écart a une ligne au tableau des écarts** : quoi, pourquoi, quand il se lève. Si une revue
  trouve une décision de couche 3 dans un pipeline sans ligne, elle la refuse.

Tableau des écarts :

| Écart au principe | Justification | Où il se lève |
|---|---|---|
| `world_events/lead_confirmations` confirme des pistes depuis les événements | **volume** : jointure ensembliste de toutes les pistes et de tous les événements vérifiés, hors de portée d'un flow. Rejouée chaque jour sur l'état courant : une piste non confirmée est reprise au passage suivant | justifié le 2026-11-18 |
| `markets/market_moves` calcule les séances anormales | calcul dérivé recalculé depuis les séries : admis | à garder |
| `markets/gleif_identity` rapproche une société SEC d'un LEI par son nom légal et propose (`same_company_as` ou LEI) | recherche dans un registre = collecte. Le lien est seulement **proposé** (un humain décide). Une société sans résultat est redemandée 30 jours plus tard (`empty: retry`) | justifié le 2026-11-18 (markets 1.20.1) |
| `markets/market_press`, `prospecting_b2b_fr/press_gdelt` rattachent un article à un compte suivi par son nom (`strpos` sur les organisations GKG) | **volume** (Q-D998-2) : le filtre par noms des comptes suivis réduit les fichiers GKG à quelques lignes. Un humain valide le signal | justifié le 2026-11-18 |
| `markets/filing_events` (MK3) fait lire les communiqués 8-K par le fournisseur d'IA de l'org et en tire des événements | **ingestion** du contenu d'un document de la source. Le pipeline écrit seulement des **propositions** (création de `market_event` + lien `event_about` vers le déposant, affirmé par la source), chaque champ cité mot pour mot. Un membre accepte (Q-MK15, D119) | justifié le 2026-11-19 (markets 1.22.0) |
| `markets/sec_subsidiaries` pose `subsidiary_of` depuis l'Exhibit 21 | lien affirmé par la source (le groupe déclare ses filiales) : admis | à garder |
| `prospecting_b2b/profile_capture_*` posent `uses_identifier` vers le profil capté | adresse donnée par un humain sur la fiche de la personne : décision humaine, admis | à garder |
| Relations d'un contact (D976, PE5.4) : seules les personnes nommant une organisation de la sélection sont gardées, à la collecte | **minimisation** (D254, D341) : une personne hors sélection n'est jamais écrite. `knows` est affirmé par le réseau | **justifié le 2026-11-20** : D976 gardé (Shan), le retrait du 2026-11-18 est annulé. La capture est un pipeline du pack `prospecting_b2b` (PE5.4, codé) |
| Partage des relations du membre (D999, `crm.md` §3.6) : la collecte pose `knows` de la personne du membre vers chaque relation, dans l'org d'équipe | `knows` est affirmé par le réseau. Le membre choisit lui-même le partage et sa personne (interrupteur). Une personne trouvée par l'adresse mail du membre est une correspondance exacte d'identifiant : admis | à garder |

Décision sur Q-D998-1 (Q-D998-2 : voir la ligne presse du tableau des écarts) :

- **Q-D998-1 (Shan, 2026-11-18)** : un profil LinkedIn est seulement un identifiant lié à la
  personne, et une personne peut en avoir plusieurs. PNeX ne garde aucune carte de candidat. La
  collecte garde seulement les profils qui nomment la personne (minimisation), dans un document de 2
  jours que le flow évalue. Rescorer = relancer la collecte (D999).

Tâches de mise en conformité (D998-T1…T12) :

| Tâche | Contenu | État |
|---|---|---|
| **T1** | Nœud `ontology_trigger` (objet créé ou modifié, lien, proposition décidée) | fait (D999.1) |
| **T2** | Nœud `pipeline_ask` : un flow demande des lignes à un pipeline (droits du déployeur, plafond quotidien) | fait (D999.2) |
| **T3** | PE5.3 refait : pipeline de collecte, trois flows du pack, action `find_profile` | fait (D999.3, D999.4) |
| **T4** | PE5.4 : relations d'un contact en pipeline, filtre de minimisation à la collecte | fait le 2026-11-20 (`connections_capture_linkedin`) |
| **T5** | `lead_confirmations` | justifié (volume, rejoué chaque jour) |
| **T6** | `gleif_identity` | justifié, `retry_days: 30` |
| **T7** | Presse GDELT | justifié (Q-D998-2) |
| **T8** | PE5.5 : chaque règle d'org migrée est classée par couche avant migration | s'applique au lot PE5.5 |
| **T9–T11** | T9 : audit des clés de mapping des imports. T10 : règle `ingest_vs_organize` dans `FLOW_AUTHORING_RULES`. T11 : section « Ingérer, manipuler, organiser » du `CLAUDE.md` | faits. Toutes les clés d'objet sont des identifiants de la source, aucun import ne rapproche par nom |
| **T12** | Fermer ce tableau | reste T4 |

### Gros volumes : quand un moteur réparti ou de flux sert

Le worker DataFusion seul (D572) traite la plupart des volumes, même au-delà d'un To, s'il lit en flux. Trois outils Rust complètent le worker, chacun pour un besoin précis :

- **Ballista** (D1058) : forme répartie de DataFusion. Il sert quand un traitement échange des lignes entre machines : grosse jointure, `GROUP BY` à forte cardinalité, tri global.
- **Arroyo en `arroyo run`** (D1059) : SQL en flux sur Arrow et DataFusion, dans un processus lancé par le worker. Il sert pour un résultat en secondes sur un débit continu.
- **Apache Iggy** (`runtime.md` D1128) : transport de messages persistant. Il porte tous les messages entre processus, et Valkey garde le rôle clé-valeur.

Aucun de ces outils n'est dans la JVM (D553). Tous sont sous licence Apache-2.0.

| Domaine | Volume relevé | Outil utile | Raison |
|---|---|---|---|
| Positions de navires et d'avions (`markets-research.md` §3.10) | ADS-B : 87,5 M positions et 2 Go par jour, soit environ 730 Go par an | Ballista | Jointure d'un an de positions avec des zones ou des ports |
| Positions en temps réel (Q-F7) | Débit continu, non mesuré | Arroyo (`arroyo run`) | Passages de détroit, arrêts, densité par fenêtre |
| Ticks MT5 en continu (D824) | Débit par terminal, non mesuré | Iggy, puis Arroyo (`arroyo run`) | Agrégats en fenêtre au fil des ticks |
| Jointure de Tables (`pipelines.md` §7) | 44,5 M × 38 M lignes | Worker seul d'abord | Mesure à faire sur dev. Ballista seulement si le worker échoue |
| Presse GDELT (T7) | Environ 1 Go par run et par org | Aucun | Le volume vient de la copie par org, pas du calcul |
| Exploitation IT (`it-operations.md` D1001) | Po chez le client | Aucun | PNeX lit sur place. Il ne reçoit que des signaux et des résultats de requêtes |
| Télémétrie des devices, captation média | Séries et journaux | Aucun | OpenObserve les garde (D86) |
| Graphe de l'ontologie (`ontology-graph-storage.md`) | 30 M de liens mesurés | Aucun | Parcours de graphe, pas de calcul de Table. Apache AGE reste en réserve (D589) |

Ballista et Arroyo lisent et écrivent sur S3. Leur usage dépend donc aussi de Q-O5 (tenue de RustFS).

### D1059 — Flux : Arroyo en `arroyo run`, seulement pour un résultat en secondes

Choix de Shan (2026-12-03), amendé le 2026-12-08. La forme est décrite dans `pipelines.md` §3.19 (D1607–D1612). Le banc est passé le 2026-12-30, le code reste à écrire. Si un résultat à la minute suffit, un pipeline incrémental fréquent et des flows traitent le besoin (D578). Un client peut exiger un résultat en quelques secondes sur un flux continu. PNeX utilise alors Arroyo en mode `arroyo run` : un seul processus, lancé et surveillé par le worker. PNeX ne déploie aucun service à côté pour le flux : ni cluster Arroyo, ni controller, ni base Postgres d'Arroyo (choix de Shan, 2026-12-08). L'état d'Arroyo va sur S3 (`--state-dir`). Le SQL d'Arroyo doit suivre les règles de D572. Étude : `docs/journal/stream-processing-2026-12-08.md`. Il écrit dans des Tables et envoie des événements aux flows (`dataset_trigger`). Shan a ouvert le lot le 2026-12-30.

## 4. Bureautique (D558)

**GridCraft** et **WordCraft** deviennent le tableur et le traitement de texte de PNeX. Ce sont des
briques ArtCraft : `MIT OR Apache-2.0`, Rust pur, WebAssembly, `xlsx`/`docx`/`pdf`, MCP. Relevé du
2026-11-03 :

| Point | Constat | Conséquence |
|---|---|---|
| Maturité | Créés en octobre 2026, versions 0.16 et 0.15, très actifs, 1 666 et 2 595 issues ouvertes | Épingler une révision, monter de version après test ; le contenu reste exportable en formats standards |
| Découpage | Moteur en couches, UI `egui` séparée | Moteurs en dépendance côté serveur et agents ; `document_text` et `sheet_write` y migrent |
| UI web | Canevas `egui` en wasm, fork d'egui épinglé, pas en Dioxus | Application dans un cadre isolé, chargée à la demande, jamais dans le bundle principal ; `t!`, thème et accessibilité sont à vérifier au POC |
| Collaboration | Pas de co-édition temps réel relevée | V1 : un rédacteur à la fois (verrou), versions D221. Les pages Yjs restent le document collaboratif |
| Dépendance git | `deny.toml` refuse les sources git | Exception motivée dans `deny.toml`, ou fork vendu sous `vendor/patches` |

Un POC tranche avant tout code produit : taille du wasm, ouverture d'un fichier de 100 000 lignes,
droits D443 sur les cellules, garde `i18n_guard`. Un fichier reste un média versionné, soumis aux
droits de l'objet qui le porte.

## 5. Notebooks et SDK (D559, D560)

### D559 — Notebooks : déploiement séparé, API standard

Levée par D1314 (`notebooks.md`, choix de Shan du 2026-12-16). Le carnet est une page de PNeX, en
Starlark, sans Python.

### D560 — SDK typés et applications en code

D438 et D512 sont amendées. PNeX génère, en plus du client générique, un SDK **typé par ontologie**
(TypeScript, Python, Rust). Le builder sans code reste la voie par défaut. Une application en code
s'exécute sur **une origine isolée** (R11–R13), avec un jeton borné à l'application et à ses
ensembles d'objets. Rien d'utilisateur en HTML sur l'origine de l'app. Le SDK Python sert des
programmes hors de PNeX. Rien dans PNeX n'en dépend (D1314).

## 6. Agents et validation générique (D561, D563)

### D561 — Charges de travail : un seul exécuteur

Agent, connecteur, transformation lourde, entraînement et module client sont des jobs de la fabric.
Le runner de `agents.md` §3.3 les exécute : image épinglée par digest, registre, secrets, pod
par tâche (D386–D394).

- Une org construit sa propre image depuis un Dockerfile, dans un bac à sable BuildKit (D700 de
  `agents.md`). L'image va vers un registre, puis l'org l'épingle par digest.
- Les secrets du run arrivent par un Secret Kubernetes propre au run, en variables d'environnement
  ou en fichier (D705).
- La clé du fournisseur LLM reste hors du bac (D385).

### D563 — Une porte de validation générique, pour toute opération

Ce principe fait partie de l'ADN de PNeX (rappel de Shan, 2026-12-17). Il vaut pour toute action produite par une machine : agent, flow, règle, import, assistant, lecture d'outpost. L'org choisit qui décide. Une politique (D380) donne, par producteur et par opération, un mode :

| Mode | Effet |
|---|---|
| `autonomous` | Exécute directement, journalisé, dans ses droits et budgets |
| `validator` | Soumet à un agent validateur désigné |
| `human` | Soumet à une personne |
| `chain` | Plusieurs décisions dans l'ordre : validateur puis personne, ou plusieurs personnes (D1064) |

**Le cas d'usage choisit le mode** (choix de Shan, 2026-12-17). Un tri sans risque peut être automatique dès le premier jour. Une action sur un système critique peut demander deux personnes. L'org règle chaque opération et peut changer de mode à tout moment. Sans réglage, une personne décide. Une opération absente de la politique est refusée. Une surcharge par run peut seulement resserrer (D380).

**Le doute va à une personne.** Le mode `autonomous` vaut seulement quand la machine est sûre. Dans les cas suivants, la demande va dans « À valider » avec sa raison, quel que soit le mode :

- le score manque, ou il est sous le seuil de l'org
- la machine déclare elle-même un doute
- le run a lu un contenu extérieur (D840)
- le validateur ne répond pas, ou sa réponse est illisible
- le disjoncteur est déclenché (D839).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  M[Agent, flow, règle,<br/>import, outpost] --> G{Mode}
  G -->|autonomous| S{Sûr ?}
  S -->|oui| X[Action et journal]
  S -->|doute| H[Une personne]
  G -->|human| H
  G -->|validator| V[Agent validateur]
  G -->|chain| E[Étapes dans l'ordre]
  V -->|doute| H
  V & H & E -->|accepté| X
```

**État par producteur (2026-12-17).** « Oui » veut dire codé.

| Producteur | Automatique | Une personne | Chaîne de personnes | Agent validateur | Doute vers une personne |
|---|---|---|---|---|---|
| Écriture d'un agent interne (`agents.md` §3.12) | Oui | Oui | Non : validateur puis une personne | Oui | En partie : validateur, disjoncteur, contenu extérieur. L'agent ne peut pas déclarer un doute |
| Lien écrit par un flow (`link_upsert`) | Oui | Oui | Oui | Non | Oui : le seuil est dans le flow (D377) |
| Rapprochement de deux fiches par un flow (`identity_match`, `ontology-identity.md` D1405, défaut : une personne) | Oui avec un indice fort, jamais entre deux personnes ni deux groupes | Oui | Oui | Non | Oui : deux indices faibles, ou un indice contraire qui retire |
| Objet écrit par un flow (`object_upsert`) | Oui | Oui | Oui | Non | En partie : le flow choisit entre deux nœuds, sans règle tracée |
| Transition déclarée dans un pack (D1062) | Oui | Oui | Oui | Non | Non |
| Lecture d'outpost (`it-operations.md` D1345) | Oui | Oui | Oui | Oui, en première étape | Oui : le demandeur déclare le doute |
| Lecture d'outpost demandée par un flow (`outpost_read`, `it-operations.md` D1500, défaut : la règle de la lecture) | Oui | Oui | Oui | Oui, en première étape | Non : le flow n'a pas de doute à déclarer |
| Résultat d'un pipeline continu (`pipelines.md` D1607, D1613, défaut : une personne le démarre) | Oui, une fois démarré, avec les droits de cette personne | Oui : démarrage et arrêt | Non | Non | Non : un calcul sans décision. Une perte ou une panne prévient l'org |
| Règle d'org, import, cible de pipeline | Oui | Oui | Non : aucun routage | Non | Non |
| Lecture d'un poste (`stations.md` D1621, défaut : les conversations cochées par le propriétaire) | Non | Non | Non | Non | Non : rien n'est codé. Une fusion de personnes est toujours une proposition |
| Brouillon de réponse d'un poste (`stations.md` D1623, défaut : une personne) | Non : refusé | Non | Non | Non | Non : rien n'est codé. La personne envoie elle-même |
| Manifeste appliqué par une machine (`api.md` D1355, défaut : une personne) | Oui, avec les rôles du compte | Oui | Oui | Oui, en première étape | Oui : accès, rôles insuffisants, validateur sans réponse |
| Manifestes écrits par l'assistant, « Décrivez votre tâche » (`business-automation.md` D1584, défaut : une personne) | Non : refusé | Oui, avec ses droits | Non | Non : refusé | Oui : toute demande attend une personne |
| Ajout d'un membre par l'annuaire de l'org (`iam.md` D1575, défaut : une personne) | Oui, réglé dans Accès > Annuaire | Oui | Non | Non | Non : un retrait s'applique toujours tout de suite (D1576) |
| Envoi de la piste d'audit à un SIEM ou un bucket (`governance.md` D1582) | Oui : une personne a choisi la destination | Oui : création, suppression, échec, retour | Non | Non | Non : aucune décision, l'envoi suit la destination |
| Classement d'un média externe : dossier, étiquettes (`media.md` D1382, défaut : une personne) | Non codé | Non codé | Non codé | Non codé | Non codé |
| Détection sur une série (`case_detection`, `live-monitoring.md` D1399, défaut : une personne) | Exclu (K30) | Oui | Oui | Non | Oui : toute détection attend une personne |
| Constat d'une règle activée sur un flux (`detection-rules.md` D1453, défaut : automatique) | Oui : une ligne de Table, rien d'autre | — | — | — | La règle attend une personne pour s'activer |
| Constat élevé ou critique vers un dossier (`detection-rules.md` D1458, D1474, défaut : une personne) | Exclu (K30) | Oui | Oui | Non | Oui : une question par entité. Le seuil se règle par flux |
| Écriture par un script du MCP (`api.md` D1530, défaut : automatique avec les droits de l'appelant, une personne après une lecture de contenu externe) | Oui, sans contenu externe lu | Oui : une proposition `tool_call` par écriture | Non | Non | Oui : tout contenu externe lu par le script |
| Règle de détection écrite par l'assistant ou un client MCP (`detection-rules.md` D1460, défaut : une personne) | Exclu | Oui : la machine écrit un brouillon, une personne l'active | Non | Non | Oui : le serveur refuse d'activer ou de retoucher une règle active |
| Exception à une règle de détection proposée par une machine (`detection-rules.md` D1466, défaut : une personne) | Exclu | Oui : proposition `detection_exception`, après la vérification des rejets et des cas de test | Non | Non | Oui : 3 rejets motivés de 2 personnes et un cas de test à trouver, sinon refus |
| Écriture d'un agent ou de l'assistant après un constat dans son run (`detection-rules.md` D1477, défaut : une personne) | Exclu | Oui | Non | Non | Oui : le constat resserre le mode de l'agent, il ne l'élargit jamais |
| Règle de détection suivie depuis un dépôt git (`detection-rules.md` D1471) : nouveau texte ou retrait, défaut : automatique si la règle est désactivée et non modifiée, sinon une personne | Oui, règle désactivée et non modifiée | Oui | Non | Non | Oui : une règle activée ou modifiée attend une personne |
| Écriture vers une source externe (`it-operations.md` D1327) | Non codé | Non codé | Non codé | Non codé | Non codé |
| Action à écritures déclarées (`ontology-evolution.md` D1438, défaut : une personne) | Non codé | Oui : une proposition pour toute l'action | Non codé | Non codé | Oui : toute demande attend une personne |
| Changement d'un type d'objet par une machine (`ontology-evolution.md` D1510, défaut : une personne) | En partie : seulement si le plan n'exige aucune conversion et ne casse rien | Oui : proposition `type_change`, avec le plan refait à la lecture | Non | Non | Oui : une conversion ou un élément cassé attend une personne |
| Fusion d'un scénario (`ontology-evolution.md` D1448, défaut : une personne) | Exclu : la fusion est l'accord | Oui : proposition `scenario_merge`, rejouée en une transaction | Oui : étapes D1064 de la règle de l'org, page « Système » | Oui : il lit les actions et l'écart, seul ou avant une personne | Oui : un objet changé rend le scénario périmé, un objet que l'agent ne lit pas va à une personne |
| Changement de définition dans une branche, puis fusion (`ontology-evolution.md` D1449, défaut : une personne) | Exclu : l'assistant dépose seulement un brouillon (`change_in_branch`). Une personne soumet, accorde et fusionne | Oui : proposition `branch_change` par changement, fusion rejouée en une transaction | Non codé | Non codé | Oui : un changement en conflit attend le choix d'une personne |
| Essai d'un flow dans un scénario (`ontology-evolution.md` D1449, défaut : une personne) | Exclu : une personne lance l'essai, et la fusion du scénario est l'accord | Oui : chaque écriture devient une étape `flow_write`, rejouée à la fusion | Non codé | Non codé | Oui : un nœud hors de la liste blanche ne tourne pas, et une étape refusée rend le scénario périmé |
| Valeur de source contre une correction humaine (`ontology-evolution.md` D1452, défaut : une personne) | Non : un champ sans `person_wins` suit Q-P6, la source gagne | Oui : proposition `object_update` | Non : aucun routage | Non | Non |
| Transition faite par un agent ou un flow (`business-automation.md` D1411 et D1412, défaut : une personne) | Oui | Oui | Oui | Oui, en première étape | Oui : la machine dépose une proposition, et un validateur sans réponse passe la main |
| Écriture d'un flow exposé, appelé par une autre application (`business-automation.md` D1417, défaut : la règle du nœud d'écriture) | Oui, avec les rôles de l'appelant | Oui | Oui | Non | Comme `object_upsert` et `link_upsert` : le flow n'écrit que par ces nœuds. Une proposition met le run en `waiting_human` jusqu'à la décision (D1424). Sous un compte de service (`run_as`), toute écriture est une proposition (D1422). Un agent lancé par le flow a les droits communs à l'agent et à l'appelant, des outils de lecture et `ask_action` : une demande d'action est une proposition (D1419, D1438) |
| Kit généré par « Décris ta tâche » (`business-automation.md` D1436, défaut : une personne) | Exclu (D1436) | Non codé | Non codé | Non codé | Non codé |
| Installation d'un kit du hub (`hub.md` D1518, défaut : une personne) | Exclu : un agent, un flow ou une clé de service reçoit 403 | Oui : la personne installe elle-même, avec ses droits | Sans objet | Sans objet | Sans objet : seule une personne installe |

**Pas de second système** : la proposition (D367) a le kind `operation`. Ce kind porte un
`operationId` du spec, ses arguments canoniques et leur empreinte, `expected_version` et `origin =
agent:<id>@<run>`. La porte couvre donc toute l'API, pas seulement l'ontologie : import, fusion de
branche (D388), image, flow, envoi, action physique.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  A[Agent] --> P{Politique<br/>côté serveur}
  P -->|autonomous| X[Service partagé<br/>droits, 409, audit]
  P -->|validator / human / chain| R[Proposition<br/>kind operation]
  R --> V[Validateur<br/>agent ou personne]
  V -->|accepte| C[Contrôle : empreinte,<br/>expiration, version]
  C --> X
  V -->|refuse| N[Refus codé<br/>rendu à l'agent]
```

Règles opposables :

1. **Séparation** : le validateur n'est ni le demandeur, ni un agent de sa chaîne de délégation
   (D390). Le serveur le vérifie.
2. **Pas de modification** : un validateur accepte ou refuse. Changer un argument, c'est une
   nouvelle demande.
3. **Contenu = donnée** : ce que lit le validateur n'élargit aucun droit (D381). Il voit la demande
   et ses preuves, jamais une consigne du demandeur.
4. **Exécution bornée** : usage unique, expiration, empreinte contrôlée, `expected_version`. Un 409
   relance une demande. L'opération tourne avec l'intersection des droits du demandeur et de la
   politique (D373).
5. **Rejet** : D372 (« jamais reproposé ») reste vrai pour les faits. Pour `operation`, le rejet
   vaut pour cette empreinte jusqu'à son expiration.
6. **Disjoncteur** : un validateur agent a un débit maximal. Au-delà, ou s'il accepte tout
   (échantillon relu par un humain), il repasse en `human`.
7. **Audit** : décision et motif au journal chaîné (D401). La personne qui a désigné un agent
   validateur reste identifiée.

**Jamais délégable à un agent** (liste serveur, non modifiable par une politique) : suppression et
purge, droits d'accès, coffre, marquages, action physique de classe C3, levée d'une enveloppe
(D564).

D374 est amendée : un agent peut décider si l'org l'a désigné, hors liste ci-dessus.
`proposals:decide` reste absent du MCP public. Le validateur passe par son token de run.

## 7. Monde physique (D564)

### D564 — Une action physique peut être autonome, jamais hors enveloppe

D123, D144 et D391 sont amendées **à l'arrivée du lot OP10, pas avant**. Jusque-là, les gardes
actuelles (`tests/mcp.rs`, registre de l'assistant) restent bloquantes. L'assistant conversationnel
reste sans action physique.

**Une seule voie** : une action d'ontologie déclarée `physical`, exécutée par un **flow déployé par
un humain**. « Une surface lit, un flow agit » et « un seul écrivain par sortie » restent vrais.
Aucun agent n'écrit en direct sur un device, un pin, une mémoire de contrôle ou une OTA.

| Classe | Exemple | Autonomie maximale |
|---|---|---|
| **C0** Sans effet | Affichage, journal local | `autonomous` |
| **C1** Réversible, bornée | Consigne dans sa plage | `autonomous` après mode fantôme |
| **C2** Effet sur le procédé | Démarrer, arrêter, changer de mode | `validator` puis personne par défaut ; `validator` seul sur décision écrite de l'org |
| **C3** Irréversible, ou risque pour une personne | Dosage, ouverture, énergie dangereuse, OTA de parc | `human`, jamais délégable |

Une personne fixe la classe à la création de l'action. Sans classe : C3.

**Chaîne de garanties**, toutes obligatoires :

1. **Enveloppe** : plage, vitesse de variation, durée, fréquence, conditions d'interverrouillage. Le
   serveur la contrôle, **et** le device ou l'automate aussi. Si le serveur se trompe, le device
   reste juge.
2. **Validation** : mode D563 selon la classe.
3. **Fraîcheur** : commande à durée de vie courte, anti-rejeu (D153), clé d'idempotence. Commande
   périmée ou état capteur trop vieux : refus.
4. **Acquittement** : le device confirme la réception et l'application. Sans acquittement, l'échec
   est signalé, jamais de renvoi aveugle.
5. **Vérification de l'effet** : relecture d'un capteur indépendant dans un délai déclaré. Écart :
   retour à l'état sûr et alerte.
6. **État sûr** : déclaré par sortie, appliqué par le device à la perte de liaison. Un agent ne peut
   pas le modifier.
7. **Priorité humaine** : commande locale manuelle et arrêt par site priment. Après reprise en main,
   l'autonomie reste suspendue jusqu'à réarmement humain.
8. **Disjoncteur** : débit et cumul bornés. Dépassement = suspension.
9. **Preuve** : intention, validateur, mesure avant et après, au journal chaîné (D401).

**Avant toute autonomie** : simulation ou rejeu historique, puis **mode fantôme** sur le site réel,
puis banc matériel (D122). En mode fantôme, l'agent décide, rien n'est envoyé, et on compare à ce
qu'a fait l'humain.

```mermaid
stateDiagram-v2
  state "Simulation ou rejeu" as Sim
  state "Mode fantôme" as Fantome
  state "Banc matériel" as Banc
  state "Autonome" as Auto
  state "Suspendu" as Susp
  state "Retiré" as Retire
  [*] --> Sim
  Sim --> Fantome
  Fantome --> Banc
  Banc --> Auto : promotion par une personne
  Auto --> Susp : reprise en main humaine
  Susp --> Auto : réarmement humain
  Auto --> Retire : vérification d'effet dégradée
```

**Limite assumée** : PNeX ne garantit pas la sécurité fonctionnelle et ne revendique aucun niveau
SIL (EX-J2). Une fonction qui protège une personne, une installation ou l'environnement reste sur un
automate de sécurité indépendant. PNeX ne peut ni le piloter ni le contourner. Un site sans cette
séparation ne dépasse pas C1.

## 8. Livraison, edge, IA (D562, D565–D568)

### D562 — Centre de livraison

Le centre de livraison est un produit à part entière, distinct de la fabric. Il couvre le catalogue
de versions, les canaux et le canari. Il promeut sur critères de santé et durée d'observation. Il
gère rappel, retour arrière, fenêtres de maintenance et approbations. Il donne SBOM et CVE par
déploiement, et des bundles signés pour l'air-gap.

Chaque déploiement tire en sortant (modèle D386) : **aucun kubeconfig central**. `agents.md`
§3.18 reste vrai pour la fabric. OP12 dégèle le hub de kits, kits payants admis.

### D565 — IA

D119 est amendée : la plateforme peut fournir des modèles sur un déploiement géré, désactivés par
défaut. Apporter son fournisseur reste le défaut. Un marquage borne ce qu'un modèle peut lire. Une
fonction LLM passe des évaluations avant sa promotion en production (étend D399).

### D566 — Edge

PNeX pousse des modèles signés aux sites et devices capables, avec retour arrière. Les décisions
locales suivent les mêmes enveloppes (D564). Hors ligne, le site applique une politique déjà signée
et n'en reçoit pas de nouvelle. Le M2M résilient (`edge.md` §3.8) reste le socle.

### D567 — Partage entre orgs : explicite, jamais implicite

R1 reste la frontière. Un partage est un contrat entre deux orgs : périmètre, durée, marquages,
droit de révocation, journal des deux côtés. Pas de recherche fédérée implicite (amende
`ontology.md` §3).

### D568 — Offres sectorielles = packs

Le métier reste dans les packs (D190). D441 ne change pas. Aucun nom de secteur n'entre dans le
noyau.

## 9. Décisions levées ou amendées

| Décision | Avant | Maintenant |
|---|---|---|
| `ontology.md` §3 | Parité fonctionnelle exclue | Levée (D551) |
| `ontology.md` §3 | Notebooks exclus | Carnet Starlark dans le cœur (D1314) |
| D559 | JupyterHub en déploiement séparé | Levée : carnet Starlark, sans Python (D1314) |
| `ontology.md` §3, R1 | Pas de fédération | Partage contractuel explicite (D567) |
| Tout-Rust (`pipelines.md`, décisions #5, #18) | Ni Python ni JVM | Cœur en Rust. Pas de Python, sauf la chaîne de build du firmware (D553, D1314) |
| D353 | Moteur SQL « sur besoin mesuré » | Retenu (D557) |
| D355 | Studio sans canevas de graphe | Canevas admis pour les pipelines à plusieurs étapes (OP1) |
| D369 | Identité externe codée au premier connecteur CRM ou ERP, non planifié | Connecteurs planifiés à OP2, écriture retour par action et D563 (D555). D369 est livrée (`ontology-identity.md`) |
| D374 | Seul un humain décide | Agent désigné, hors liste réservée (D563) |
| D119 | Pas de LLM plateforme | Option d'un déploiement géré (D565) |
| D123, D144, D391 | Aucune action physique par agent | Action gouvernée, à la livraison d'OP10 (D564) |
| D934 (`pipelines.md`) | « Tout est un pipeline », décisions comprises | Un seul format pour l'**ingestion** ; l'organisation de l'ontologie est en flow ou à la main (D998) |
| D996 (`pipelines.md`) | Score et rattachement dans le pipeline de collecte | Collecte en pipeline, score et rattachement en flow (D998) |
| D438, D512 | Client générique ; pas de code en application | SDK typés, code sur origine isolée (D560) |
| D574, D576, D793, D796, D797 | Bornes des connecteurs, du lignage et des contrôles | Levées ou amendées par le catalogue de données (`catalog.md` §5, 2026-12-12) |
| D1135 | Jamais de fine-tuning | Exception encadrée pour les petits modèles de décision de l'org (`decision-models.md` D1207) |
| `hub.md` §1 | Gel, pas de kits payants | Dégel et kits payants à OP12 (D562) |
| `agents.md` §3.18 | Pas de fleet manager | Vrai pour la fabric ; centre de livraison à part (D562) |

**Inchangé** : R1–R23, frontière org puis plateforme, briques permissives, pas de reconnaissance
faciale, flow déployé par un humain seul à agir sur le physique, `expected_version`, secrets jamais
en sortie d'outil.

## 10. Questions ouvertes

- **Q-O1** — Moteur : DataFusion (`pipelines.md` D572). Format : Iceberg (D1060, choix de Shan du
  2026-12-03), codé (D1311, D1312). Question close.
- Bureautique (ex-Q-O2) : une iframe isolée dans une page Dioxus (`office-files.md`, choix de Shan du 2026-12-31).
- **Q-O3** — Enquêtes sur des personnes : avis juridique et accès par finalité avant toute levée de
  l'exclusion.
- **Q-O4** — Premier site pilote pour le mode fantôme d'OP10.
- **Q-O5** — Stockage d'objets à grande échelle : le banc GV0 mesure si RustFS tient les volumes d'OP1
  (`large-volume.md`, choix de Shan du 2026-12-31).
