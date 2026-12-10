# Audit de cohérence des docs du 2026-12-08

Deux passes sur `docs/architecture/` (43 docs) et les journaux d'audit :
- un audit externe de Shan, en lecteur extérieur (§1 à §5) ;
- une passe ponytail qui vérifie chaque constat dans les docs et le code, puis cherche d'autres incohérences (§6).

Rien n'a été compilé ni exécuté. Commit lu : `4e5ffaef`, plus `ai-assistant.md` §11 non commité.

**Attention :** les numéros de ligne datent de ce commit et peuvent avoir bougé. Avant de corriger un constat, relire les lignes citées.

Colonne « Vérif. » :
- ✔ : vrai ;
- ◐ : vrai en partie, voir la note ;
- ✘ : faux, rejeté.

Les deux PRD du jour (agents d'exploitation, auto-amélioration) ne sont pas dans le dépôt. Ni l'audit externe ni la passe ponytail ne les ont vérifiés.

## Suivi

Statuts : « ouvert » (correction de doc à faire), « choix de Shan » (décision à prendre), « rejeté », « corrigé ».

| # | Statut | Commit | Note |
|---|---|---|---|
| A1, A2 | traité | | Choix de Shan (2026-12-10) : la roadmap reste. Elle doit être reclassée pour traiter d'abord les chantiers de pnex-sales. Fait : roadmap #28, l'outillage commercial passe en tête des extensions |
| A3 | rejeté | | Choix de Shan (2026-12-10) : le premier client et les applications satellites sont des solutions payantes. Ils restent hors du dépôt |
| A4 | traité | | Choix de Shan (2026-12-10) : reporté. Le PRD de l'axe G attend |
| A5 | traité | | Choix de Shan (2026-12-10) : reporté. La fabric de workers reste dans la roadmap §5 |
| A6 | rejeté | | Choix de Shan (2026-12-10) : PNeX est entièrement open source. Les produits satellites sont propriétaires, dans des dépôts privés. Une CLA est inutile |
| A7 | traité | | Choix de Shan (2026-12-10) : la graphie canonique est « PNeX ». Fait : ligne au lexique `design-system.md` §7, prose de `docs/architecture` et des deux `.ftl`. Les identifiants gardent leur forme |
| B1 | corrigé | ce commit | D369 garde un seul sens. `operational-platform.md` D555 et §9 disent l'ancien état de D369 (code au premier connecteur CRM ou ERP) |
| B2 | corrigé | ce commit | P2.28 dit que D367–D370 sont nées du chantier et vivent dans `ontology.md` §11 |
| B3, B4 | corrigé | ce commit | Roadmap §1 : D369 livrée, D1100 livrée (reste l'affichage) |
| B5 | corrigé | ce commit | Vérifié : les quatre historiques prennent l'auteur dans le principal (`Provenance::manual`, c5247080). SEC-48 corrigé, `iam.md` D299 mis à jour |
| B6 | corrigé | ce commit | D190 dit « kit = pack ». `hub.md` §1 et son « Reste à faire » alignés |
| B7 | corrigé | ce commit | Question retirée de la roadmap §5 |
| B8 | corrigé | ce commit | `observations.md` O71 : ESP32-CAM sur un pod d'API, flow sur un pod de flows. Point retiré de `flow-engine.md` §7, points renumérotés, renvois de la roadmap mis à jour |
| B9 | rejeté | | Le gabarit STE n'exige pas d'en-tête de statut, et la roadmap §1 porte déjà l'état de chaque domaine. 19 en-têtes de plus = 19 copies de cet état à tenir (B3, B4, N1, N3, N14 viennent de cette dérive). Choix de Shan (2026-12-10) : rejeté |
| B10 | corrigé | ce commit | Roadmap revue le 2026-12-08 |
| C1–C6 | traité | | Choix de Shan (2026-12-10) : un lot de fusion pour C1, C5 et C2/C3/C6, plus une harmonisation plus large (exemple : les compétences LLM sont rangées sous les agents). Fait : roadmap #29 et P2.46 |
| D1 | traité | | Choix de Shan (2026-12-10) : liste centrale dans la roadmap §5. Fait : table « Questions ouvertes des docs » de la roadmap §5 (172 questions, compte par doc). Plus de 41 questions. Une liste centrale demande à Shan la date et le lot bloqué de chaque question (proposition 8) |
| D2 | rejeté | | Q-W1 à Q-W4 sont déjà « tranchées » |
| D3 | traité | | Choix de Shan (2026-12-10) : les six défauts (Q-P1, Q-P2, Q-P4, Q-P5, Q-CRM1, Q-CRM2) sont confirmés. Fait : D1150 → D1153 (`proposals.md`), D1154, D1155 (`crm.md`) |
| D4 | traité | | Choix de Shan (2026-12-10) : Q-O3 reportée. L'OSINT sur des personnes reste exclu |
| D5 | traité | | Choix de Shan (2026-12-10) : chaque choix du §5 dit le lot qu'il bloque et une date. Fait : tableau du §5 de la roadmap, colonnes « Bloque » et « Trancher » |
| E1 | corrigé | ce commit | SEC-107 ouvert : un jeton par worker |
| E2 | corrigé | ce commit | Choix de Shan (2026-12-10) : corriger maintenant, comme en prod. SEC-E5 : la porte d'egress refuse le job si l'API du cluster ou du nœud répond. SEC-E6 : `ext4-view` remplace `debugfs`. Voir `security.md` §7 |
| E3 | traité | | Choix de Shan (2026-12-10) : EX-B5 reste en V3 |
| N1–N15, N17–N21, N24–N35 | corrigé | ce commit | §6. N17 vérifié dans `orgs.rs` (`leave` reste en `AuthUser`, opération `User`). N18 vérifié (`off_spec`). N19 vérifié (`crypto.rs`). N26 : la liste des versions renvoie aux YAML, pour ne plus dériver. N27 vérifié : `service_account_id` est optionnel dans `services/apps.rs` |
| N16 | corrigé | ce commit | P2.21 cite D1111–D1113 et nomme D1114 à part |
| N36 | traité | | « Jeux de données » corrigé dans `discourse-analysis.md`. Graphie : « PNeX », voir A7 |
| N22, N23 | rejeté | | Journaux datés, voir §6.2 |

## 1. Constats stratégiques (audit externe)

| # | Constat | Où | Vérif. |
|---|---|---|---|
| A1 | 42 chantiers P2 et 11 PRD proposés sans code, pour un seul contributeur et aucun utilisateur. L'effort se disperse loin de la première vente. | `roadmap.md` §1–§2 | ✔ Un troisième PRD est ouvert le même jour : assistant vocal, `ai-assistant.md` §11 (D1120–D1122). |
| A2 | La règle « consolider avant étendre » (2026-11-03) n'est pas appliquée. | `roadmap.md` | ✔ |
| A3 | Aucun doc ne nomme le premier client cible ni la première application satellite vendue. | `use-cases.md`, `roadmap.md` §5 | ✔ |
| A4 | Le GPS et le geofencing n'ont pas de PRD (axe G, P2.2). | `roadmap.md` §3 | ◐ Le PRD manque, mais la roadmap dit « rien de codé » à tort (N25). |
| A5 | La fabric de workers (P1.6) n'est pas tranchée, alors qu'elle intéresse un fournisseur de cloud. | `agents.md` §3.18, `roadmap.md` §5 | ✔ |
| A6 | MIT et DCO : passer à une licence commerciale demande l'accord de chaque contributeur. | `hub.md:6` | ✔ |
| A7 | Le nom du produit varie entre « PneX », « PNeX », « PNEX » et « Pnex ». | tous les docs | ✔ Voir N36. |

## 2. Incohérences factuelles (audit externe)

| # | Constat | Où | Vérif. |
|---|---|---|---|
| B1 | D369 a deux sens : « Identité externe » dans `ontology.md`, « Connecteurs CRM/ERP non planifiés » dans `operational-platform.md`. | `ontology.md:607`, `operational-platform.md:104`, `:460` | ✔ C'est le seul numéro en double avec deux sens. Les autres doublons (D86, D116, D119, D209, D313, D315) sont des renvois cohérents. |
| B2 | P2.28 cite D367–D370, qui sont des décisions de l'ontologie. | `roadmap.md:182` | ✔ |
| B3 | La roadmap met D369 dans les prochains lots, mais `ontology.md` la dit livrée. | `roadmap.md:99`, `ontology.md:5` | ✔ |
| B4 | La roadmap dit D1100 « proposée », mais `flow-engine.md` la dit acceptée et livrée. | `roadmap.md:106`, `flow-engine.md:429` | ✔ |
| B5 | SEC-48 (auteur de version fourni par le client) est « ouvert ». | `security.md:221` | ✔ Le code écrit maintenant `source_ref` depuis le principal (D1066, `services/flow.rs:402`). La faille est fermée. |
| B6 | `hub.md:13` dit que les packs ne sont pas des kits, contre la décision « kit = pack ». | `hub.md:13`, `:196`, `:264` | ◐ La ligne 13 décrit l'état du code, pas la décision. Le vrai écart : D190 ne dit pas encore « kit = pack ». |
| B7 | La roadmap §5 pose encore la question de l'observabilité IT, alors que P2.40 la reprend. | `roadmap.md:275`, `:177` | ✔ |
| B8 | P0.3 : `flow-engine.md` dit « device sur deux pods non joué », le déroulé du 2026-10-14 dit l'inverse. | `flow-engine.md:545`, `roadmap.md:281` | ✔ |
| B9 | 17 docs n'ont pas d'en-tête de statut. | voir note | ✔ `agents`, `ai-assistant`, `api`, `browser-agents`, `cases`, `design-system`, `doc-search`, `edge`, `external-apps`, `firmware`, `geo-layers`, `media`, `partners`, `pipelines`, `security`, `vision`, `viz`. `flow-engine` et `crm` n'ont pas de tableau d'en-tête non plus. |
| B10 | La roadmap dit « revue le 2026-11-24 », mais contient des états du 2026-12-06. | `roadmap.md:5`, `:175` | ✔ |

## 3. Mécanismes en double (audit externe)

Ces constats sont des choix d'architecture. Vérification dans le code (deuxième passe) :
- C1 ✔ : seul `services/connectors.rs` gère le 429 et les relances. SEC-94 est encore ouvert.
- C2 ◐ : les jetons sont bien séparés (devices, agents edge, extension, workers de flows, builds). Le compte exact de neuf n'est pas vérifié.
- C5 ◐ : les plafonds sont séparés (`flow_ai.rs` : `FLOW_AI_DAILY_CALLS`, `llm_calls_max`, `max_steps`). La mesure est déjà commune : D1109 écrit chaque appel dans le stream O2 `llm_usage`. Il manque un budget commun, pas une mesure commune.
- C3, C4, C6 : non vérifiés dans le code.

| # | Fonction | Mécanismes qui coexistent | Risque |
|---|---|---|---|
| C1 | Appeler une API externe | Connecteurs (`services/connectors.rs`), étape `fetch` des pipelines, nœud `http-fetch`, recherche web, navigateurs distants, forge | La garde `pnex_core::egress` est commune. L'authentification, les relances, la pagination et les redirections sont réécrites dans chaque chemin. SEC-94 est ouvert dans `http-fetch` seulement. |
| C2 | Exécuter du travail ailleurs | Runner, fabric, workers de flows, worker de pipelines, workers de file, agent edge, desktop agent, extension, boîtier de capture | Neuf notions de worker, chacune avec son enregistrement, son jeton et sa santé. |
| C3 | Distribuer du contenu | Packs, kits, applications, extensions de pack (D306), modèles de page, compétences, templates d'environnement | Sept formats de paquet. |
| C4 | Valider une écriture | Propositions (D367), porte des agents (D563, D833), approbation des Pages | Tranché par D1066. Vérifier la migration avant d'ajouter des écritures d'agents. |
| C5 | Borner la consommation LLM | Plafond des nœuds IA, quota `llm-agent`, `llm_calls_max`, `max_steps`, budget D1036, budget des boucles | Aucun budget ne couvre toutes les sources. |
| C6 | Empreinte d'une erreur ou d'un signal | D1013, empreinte des contrôles (`partners.md`), empreintes des PRD du jour | Même idée, trois implémentations possibles. |

## 4. Questions mal tenues (audit externe)

| # | Constat | Où | Vérif. |
|---|---|---|---|
| D1 | Les questions ouvertes sont réparties dans 10 docs, sans liste centrale. | `crm.md`, `partners.md`, `software-delivery.md`… | ✔ Il y en a plus de 41. `markets-research.md` en porte encore dans son « Reste à faire ». |
| D2 | Q-W1 à Q-W4 sont des affirmations rangées comme des questions. | `web-presence.md:167-171` | ✘ Elles sont sous « Questions tranchées le 2026-10-22 ». Seul défaut : un numéro Q au lieu d'un Dn. |
| D3 | Q-P1, Q-P2, Q-P4, Q-P5, Q-CRM1 et Q-CRM2 portent « défaut appliqué » mais restent des questions. | `proposals.md:333-336`, `crm.md:498-499` | ◐ `proposals.md` dit « les défauts appliqués restent à confirmer ». La conversion en Dn attend la confirmation de Shan. |
| D4 | Q-O3 (enquêtes sur des personnes) n'est pas tranchée, alors que dossiers, CRM et OSINT sont codés. | `operational-platform.md:479` | ◐ L'OSINT sur des personnes est déjà exclu jusqu'à Q-O3 (`operational-platform.md:47`). Le risque RGPD vient du CRM, qui traite des données personnelles. |
| D5 | Les choix de la roadmap §5 n'ont ni date ni critère. | `roadmap.md` §5 | ✔ |

## 5. Sécurité vue d'un acheteur (audit externe)

| # | Constat | Où | Vérif. |
|---|---|---|---|
| E1 | Le jeton du runtime de flows est commun à toutes les orgs. Le fence n'est pas secret. | `security.md:357` | ✔ SEC-101 est « corrigé ». Le risque restant (un jeton par worker) n'a pas de ligne ouverte au registre. |
| E2 | SEC-E5 et SEC-E6 (MEDIUM) sont ouverts. | `security.md:244-245` | ✔ |
| E3 | Des kubeconfig entrent dans le coffre. L'approbation à deux personnes (EX-B5) est absente. | `security.md:483` | ✔ |

Ce que l'audit externe propose, dans l'ordre :
1. Pas de PRD neuf avant la première vente.
2. Écrire une page « premier client ».
3. Corriger B1 à B10 et N1 à N36.
4. Trancher la fabric avant de voir l'hébergeur cloud.
5. Avant de vendre en SaaS : trancher Q-O3. Puis donner un jeton à chaque worker.
6. Si une licence payante reste possible : mettre une CLA en place.
7. Fusionner ce qui est en double : C1 et C5 d'abord.
8. Mettre les questions ouvertes dans une seule liste. Chacune dit le lot qu'elle bloque et une date.

## 6. Constats nouveaux (passe ponytail)

Deux lecteurs ont lu les 43 docs en deux groupes. Une deuxième passe a relu chaque constat à la main. ✔ = relu et confirmé.

### 6.1 Statut d'une décision ou d'un lot

| # | Constat | Où | Sûreté |
|---|---|---|---|
| N1 ✔ | PE8 est livré, mais la roadmap le met dans les prochains lots. | `roadmap.md:66`, `:83`, `:100` ; `pipelines.md:1371` | sûr |
| N2 ✔ | D1062–D1065 sont « non codées » à la ligne 196, et « codées » à la ligne 337. | `proposals.md:196`, `:337` | sûr |
| N3 ✔ | L'en-tête dit « OP5 (hors AN4) livré », le §11 dit AN1–AN4 livrés. | `operational-platform.md:5`, `:499` | sûr |
| N4 ✔ | D565 amende D119 (modèles sur un déploiement géré). D'autres docs répètent D119 sans l'amendement. | `operational-platform.md:429` ; `ai-assistant.md:255`, `:408`, `:421`, `:547` ; `runtime.md:430` | sûr |
| N5 ✔ | La roadmap fait attendre Q-IT1, qu'elle dit elle-même tranchée. | `roadmap.md:132`, `:194` ; `it-operations.md:241` | sûr |
| N6 ✔ | `it-operations.md` dit « aucune tranchée », mais Q-IT1, Q-IT4, Q-IT5 et Q-IT7 le sont. Le lot IT1 garde Splunk et Loki, que Q-IT1 renvoie à plus tard. | `it-operations.md:138`, `:234`, `:241-247` | sûr |
| N7 ✔ | D1003 met `cluster`, `namespace`, `workload`, `environment` et `service` dans un pack commun. `software-delivery.md` les garde dans son pack, et Q-SD3 reste ouverte. | `it-operations.md:150` ; `software-delivery.md:245-274` | sûr |
| N8 ✔ | Ordre des lots IT différent : « IT0 → IT3 » contre « IT0 → IT2 ». | `roadmap.md:132` ; `it-operations.md:230` | sûr |
| N9 ✔ | La roadmap fait démarrer SD0 avant Q-SD1, le doc demande les réponses « avant tout lot ». | `roadmap.md:131` ; `software-delivery.md:258`, `:271` | sûr |
| N10 ✔ | C-QR1 (QR, planches D963) est « à faire » dans `ontology.md`, « codé » dans `parts-docs.md` (PD1a). | `ontology.md:1407`, `:1440` ; `parts-docs.md:250`, `:302` | sûr |
| N11 ✔ | OP2 est « livré », mais son périmètre garde des capacités que D796 et D797 excluent. | `operational-platform.md:75`, `:497` ; `pipelines.md:880-884` | sûr |
| N12 ✔ | La décision produit #27 reste « Ouvert », alors que le moteur (DataFusion) et le format (Iceberg, D1060) sont choisis. | `roadmap.md:263` ; `operational-platform.md:475` | sûr |
| N13 ✔ | Le lot I2 est « ✔ » dans le diagramme et dans le « Reste à faire ». | `iam.md:557`, `:569` ; `roadmap.md:102` | sûr |
| N14 ✔ | P2.17 dit « L1–L2 livrés », `pages.md` dit « le cœur de L2 ». | `roadmap.md:171`, `:115` ; `pages.md:5` | sûr |
| N15 ✔ | Le sous-titre des agents navigateur cite D254–D284, qui inclut D271–D280 (relecture média). | `roadmap.md:121` ; `browser-agents.md:3` ; `media.md:435` | sûr |
| N16 ◐ | P2.21 cite D1111–D1114. D1114 appartient à `pipelines.md`. | `roadmap.md:175` ; `flow-engine.md:315` ; `pipelines.md:1127` | ◐ D1114 (graphe d'étapes) vient du même lot de graphes, mais ne touche pas l'éditeur de flows |

### 6.2 Sécurité et registre

| # | Constat | Où | Sûreté |
|---|---|---|---|
| N17 ✔ | `iam.md` dit les routes `orgs/{id}/…` hors moteur. SEC-75 dit `OrgContext` partout depuis le 2026-11-07. | `iam.md:184`, `:584` ; `security.md:332` | sûr |
| N18 ✔ | La note « Danger » de `iam.md` dit qu'une opération absente du registre n'est pas contrôlée. SEC-80 dit refus par défaut. | `iam.md:440` ; `security.md:337` | sûr |
| N19 ✔ | R14 et D112 disent encore XChaCha20-Poly1305. Le code chiffre en AES-256-GCM (`services/secrets/crypto.rs:15`). D1103 a choisi AES-256-GCM avec une clé par org. D112 n'est pas marquée remplacée. | `security.md:106`, `:943`, `:963`, `:965` | sûr |
| N20 ✔ | La liste « hors périmètre » du coffre cite le coffre externe et la clé par org, que D1103 et D1104 ont décidés. | `security.md:983`, `:963-964`, `:894` | sûr |
| N21 ✔ | Le centroïde des profils vocaux est encore « scellé XChaCha20 », alors que D1105 migre les profils. | `media.md:496` ; `security.md:965` | sûr |
| N22 | SEC-97 est « ouvert » dans le journal de traçabilité, « corrigé » au registre, sans date. | `journal/audit-2026-12-03-traceability.md:82` ; `security.md:353` | ✘ Rejeté : un journal est un constat daté, on ne le réécrit pas. Le registre fait foi. |
| N23 | L'audit du 2026-11-06 dit « rien n'est corrigé » en en-tête, et « corrigé » dans son Suivi. | `journal/audit-2026-11-06.md:8`, `:17-58` | ✘ Rejeté : l'en-tête garde l'état du jour de l'audit, le Suivi porte la suite. L'audit du 2026-12-05 suit la même règle. |

Les autres lignes « corrigé, SEC-n » des tableaux Suivi concordent avec le registre (SEC-67 à SEC-79, SEC-101 à SEC-105).

### 6.3 Faits contradictoires

| # | Constat | Où | Sûreté |
|---|---|---|---|
| N24 ✔ | `edge.md` dit que nginx termine le TLS des devices sur l'origine unique. D158 donne aux devices un point d'entrée dédié (4443 en LAN, `devices.` en cloud). | `edge.md:295` ; `security.md:445`, `:962` | sûr |
| N25 ✔ | La roadmap dit « GPS : rien de codé, pas de doc ». `device_positions` et D38 sont codés et documentés. | `roadmap.md:138`, `:156` ; `viz.md:95`, `:309` ; `use-cases.md:44` | sûr |
| N26 ✔ | Les versions de packs dans `crm.md` sont périmées (`crm` 4.0.0 contre 4.4.0 dans le code). Même écart pour `web_presence` (3.0.1 contre 3.0.2). | `crm.md:87` ; `web-presence.md:5` ; `crates/pnex-backend/packs/*.yaml` | sûr |
| N27 ✔ | Le compte de service d'une application est obligatoire dans `external-apps.md`, optionnel dans `app-builder.md`. | `external-apps.md:11`, `:198` ; `app-builder.md:13`, `:41` | sûr |

### 6.4 Renvois cassés

| # | Constat | Où | Sûreté |
|---|---|---|---|
| N28 ✔ | « `agents.md` §13 » n'existe pas. La fabric est au §3.18. | `operational-platform.md:424` | sûr |
| N29 ✔ | « (§10) » n'existe pas. Les questions sont au §7. | `software-delivery.md:5` | sûr |
| N30 ✔ | « `runtime.md` §3.6 (D108) » : D108 est au §3.7. | `geo-layers.md:3` | sûr |
| N31 ✔ | « `parts-docs.md` §5.4 » n'existe pas. D962 est dans le tableau du §5. | `ontology.md:1407` | sûr |
| N32 ✔ | « Viz : décisions §9 » : `viz.md` s'arrête au §7, ses décisions sont au §5. | `roadmap.md:160` | sûr |
| N33 ✔ | Les lots U1–U5 et U4b sont cités, mais `agents.md` ne les nomme pas. Seul `browser-agents.md:353` nomme U4b. P2.11 renvoie à `flow-engine.md`, qui ne parle pas de descripteurs. | `roadmap.md:72`, `:120`, `:165` | sûr |
| N34 ✔ | `hub.md` cite R1–R20, le registre en compte R1–R23. `proposals.md:119` cite Q-P3, absente de la liste. | `hub.md:7` ; `proposals.md:119` | sûr |

### 6.5 Règles de la roadmap et lexique

| # | Constat | Où | Sûreté |
|---|---|---|---|
| N35 ✔ | L'en-tête dit P0.1…P2.41, P2.42 existe. Les sessions de site (D1091–D1099) et l'assistant vocal (D1120–D1122) n'ont pas d'entrée P, contre l'exigence 1 de la roadmap. | `roadmap.md:6`, `:87`, `:196` ; `agents.md:713` ; `ai-assistant.md` §11 | sûr |
| N36 ✔ | Graphie du nom : « PneX » en majorité dans les docs, « PNeX » dans `README.md` et 5 docs, « PNEX » pour des noms d'appareils (`media.md:555`). La forme canonique n'est écrite nulle part. « Jeux de données » apparaît en prose. | `design-system.md`, `iam.md`, `README.md:5` ; `discourse-analysis.md:10`, `:142` | sûr |

## 7. Non lu

- Les deux PRD du jour (agents d'exploitation, auto-amélioration) : absents du dépôt.
- Les statuts de décision de `markets-research.md`, `partners.md` et `crm.md` : lus par échantillon.
- Le lexique : contrôle par motifs sur une partie des mots interdits, pas sur les 120 lignes.
- Les redondances C3, C4 et C6 : non vérifiées dans le code.
