# Roadmap produit

| | |
|---|---|
| **Statut** | Vue de pilotage, revue le 2026-12-10. Les docs de domaine font foi pour le détail. |
| **Numérotation** | Entrées **P0.1…P2.63** (§2), registre des décisions produit **#1…#33** (§4). Le code et les docs citent ces numéros. |

## Résumé

Cette page dit ce qui vient ensuite, domaine par domaine. Elle ne raconte pas le livré : git le garde. Chaque domaine a son doc avec une section « Reste à faire ». La roadmap donne une ligne d'état par domaine, renvoie au doc et nomme les prochains lots. Elle s'adresse à Shan et aux sessions qui choisissent le travail suivant.

PNeX est une plateforme de données sur un socle IoT. La donnée reliée est le cœur : ontologie, séries, médias, documents, pages, géo, dossiers. Le socle IoT garde la même ambition : contrôle, M2M, firmware, OTA, identité device, sécurité. Depuis le 2026-11-03, le périmètre couvre toute capacité civile d'une plateforme opérationnelle ontologique (`operational-platform.md`, D551–D568).

## Concepts

- **Entrée P** : un chantier de la roadmap. P0 = consolider le livré, P1 = finir un tronc, P2 = chantier à spec écrite, P3 = horizon sans engagement.
- **Lot** : une tranche livrable d'un chantier, nommée par son doc (OP1, PE5.4, I4, PD1d…).
- **Doc de domaine** : le doc d'architecture qui possède un domaine. Sa section « Reste à faire » fait foi.
- **Décision produit (#n)** : un arbitrage de périmètre ou d'ordre, tenu au §4. Les décisions techniques sont des Dn dans les docs de domaine.

Domaines et dépendances principales :

```mermaid
---
config:
  layout: elk
---
flowchart LR
    rt[Runtime, cluster] --> edge[Edge, firmware]
    rt --> flow[Moteur de flows]
    edge --> flow
    iam[IAM, gouvernance] --> onto[Ontologie]
    rt --> onto
    pipe[Pipelines, Tables] --> onto
    flow --> onto
    media[Médias, vision] --> onto
    onto --> viz[Viz, pages, dossiers]
    onto --> packs[Packs métier]
    pipe --> packs
    agents[Agents, assistant] --> onto
    agents --> pipe
    onto --> api[API, SDK, MCP]
    iam --> api
```

## Fonctionnement

### Méthode de tri

- Une fonctionnalité est finie quand elle passe un E2E réel : navigateur headless pour le web, banc matériel pour le firmware. Livré ne veut pas dire fini.
- Consolider passe avant étendre. Depuis le 2026-11-03, la robustesse et les tests passent avant toute nouvelle fonctionnalité.
- Parmi les extensions, l'outillage commercial passe en tête depuis le 2026-12-10 : CRM, propositions, MCP pour les clients LLM du marché (#28).
- Depuis le 2026-12-15, le grand volume (P2.56) est la priorité (#32).
- La prochaine version figée est la 0.4.0 bêta, pour la fin de 2026. Elle porte le grand volume, les Tables Iceberg et tout ce qui est arrivé depuis la 0.3.0-beta.2. Ballista (GV6) n'en fait pas partie : rien n'est codé.
- À priorité égale, un chantier qui relie des données existantes passe avant un pilier isolé.
- Le choix de l'ordre global revient à Shan (§5).

### Prochains lots

Le diagramme montre les lots en cours ou décidés et leurs dépendances connues. Un lot hors du diagramme attend un choix de Shan.

```mermaid
---
config:
  layout: elk
---
flowchart LR
    subgraph acc[Accès]
        i4[I4 lectures filtrées] --> i5[I5 ontologie fine]
    end
    subgraph ag[Agents]
        u4b[Missions de l'extension en règles]
    end
    subgraph phys[Physique]
        f3[F3 regulator] --> op10[OP10 action gouvernée]
    end
    subgraph gmao[Pièces]
        pd2[PD2 visualiseur] --> pd3[PD3 → PD5]
    end
    subgraph com[Outillage commercial]
        set[D1156 jeux d'outils MCP] --> prm[D1157 compétences en prompts]
        cb[D1158 retour claude.ai]
    end
    subgraph fus[Fusions]
        c1[C1 appel d'API externe]
        c5[C5 budget LLM commun]
        c2[C2 C3 C6 rangement]
    end
    subgraph sec[Sécurité]
        e5[SEC-E5 et SEC-E6]
    end
```

OP10 dépend aussi d'OP9, livré.

## Exigences

1. Un nouveau chantier doit recevoir un numéro P et une ligne au §1 dans le même commit que son doc.
2. Un état écrit ici doit renvoyer au doc de domaine. En cas d'écart, le doc de domaine fait foi et la ligne d'ici est corrigée.
3. Une entrée P ne doit jamais être renumérotée. Une entrée close garde sa ligne au §2.
4. Une décision produit nouvelle doit prendre le numéro suivant du §4.
5. Seul un flow déployé par l'humain doit agir sur le physique (D123), jusqu'à la livraison d'OP10 (D564). L'assistant ne commande jamais un device.
6. La frontière de sécurité doit rester l'org, puis la plateforme (D130).

## 1. État par domaine

| Domaine | État | Doc | Prochains lots | P |
|---|---|---|---|---|
| Plateforme opérationnelle | OP1 en grande partie livré. OP2, OP3, OP5 (AN1–AN4), OP9 livrés. | `operational-platform.md` §11 | OP4, OP6, OP8, OP10–OP15 selon la demande client | P2.36 |
| Ontologie | Noyau 0.2.0 livré (D176–D191), actions D183, D367, D368, D369. | `ontology.md` | Ontologie complète (D1437–D1452, lots ON1 à ON7), résolution d'identité (ER3 : D1405, D1406), éditeur d'actions, mesures 100 k objets, calendrier GMAO (compteurs, équipes, `.ics`), annexe C | P2.14, P2.20, P2.63 |
| Pipelines, Tables, connecteurs | Moteur codé (D934–D953), lots PE0–PE9 livrés, connecteurs OP2 livrés. | `pipelines.md` §7 | Écarts connus du moteur, compaction (D1116–D1118, à valider) | P2.53 |
| Gouvernance | G1–G7 livrés (D798–D806), D801 et marquages livrés. | `governance.md` §7 | SAML à la demande | — |
| IAM | I0, I1, I3 livrés, I2, I6 et I7 partiels. | `iam.md` §16 | I4, I5, `allowed` dans les DTO (I2), simulateur d'accès (I7) | P2.25 |
| Sécurité | Coffre (D110–D119), profil V1 (D153–D158), audit du 2026-11-06 corrigé. | `security.md` §11 | SEC-E5 et SEC-E6 (choix de Shan du 2026-12-10 : maintenant), clé APK release (SEC-10), V2 profil `industrial` | P0.2, P2.37 |
| API, SDK, MCP, CLI | Contrat OpenAPI, MCP, CLI `pnex`, SDK d'applications livrés. | `api.md`, `external-apps.md` | MCP pour les clients LLM du marché (D1156–D1158), flux SSE des changements, D440 | P2.45 |
| Runtime, cluster | Cluster D106–D108 validé sur dev.pnex.io, PostgreSQL seul (#19), S3 seul (#25). | `runtime.md` | Digests d'images, purge O2 durable, histoire du graphe, PG 19 (M0–M5) | P0.3 |
| Moteur de flows | Codé, palette par catégories (D109). | `flow-engine.md` §7 | Mise en sommeil des flows, `LAST_VALUES` en Valkey, suite de l'éditeur lisible, fin de la consommation par flow (D1100), fonctions VRL et Luau | P1.7, P2.11, P2.21 |
| Edge, agent, M2M | Agent edge livré (D95–D99), TLS et OTA signée. | `edge.md` §7 | F3 `regulator`, agent Windows et macOS, POC M2M zenoh-pico | P1.3, P3 |
| Firmware | Générique et IDE custom livrés (D87–D94), banc du 2026-10-14 vert. | `firmware.md` §7 | Sandbox D91 réelle, E2E BME280, banc HIL | P0.1, P2.10 |
| Notifications | Codé, sept canaux, journal O2 (D86). | `notifications.md` | Webhooks entrants, push natif (reportés) | P2.9 |
| Viz, Studio, dashboards | Carte, dashboards, surfaces (D123–D141) livrés. | `viz.md` §7 | Maquette 3D, préchargement des panoramas, REP-2 | P2.4, P2.6, P2.12 |
| Design system | Lexique D218–D224, mode sombre. | `design-system.md` §11 | `EditorShell` sur 7 éditeurs, tiroir de versions commun, `Badge` | P1.8 |
| Médias, flux, appels | Lots 0–6 de l'ingestion (D159–D175), enregistreur R1. Média externe proposé (D1380–D1390). | `media.md` §7 | Essais réels (O81), sélecteur de profil, appels R2–R4, média externe ME1 → ME5 | P2.5, P2.13, P2.30, P2.60 |
| Reconstruction splat | PRD proposé, rien de codé. | `splat-reconstruction.md` §7 | Lot 0 : banc avant de coder | P2.52 |
| Vision | Caméra (D73–D86), Studio M1–M5 (D192–D210). | `vision.md` §7 | Essais caméra réelle, INT8 sur le serveur de référence, anomalie multi-séries | P2.3, P2.8, P2.15 |
| Géo | Phase F et phase A livrées. | `geo-layers.md` §7 | Phases B–E, nœuds `geo_geocode` et `geo_route` | P2.16 |
| Pages | L1, cœur de L2, PDF. | `pages.md` §7 | L3 → L7 | P2.17 |
| Recherche documentaire | P1 codée. | `doc-search.md` §7 | P2 (pgvector) → P5 | P2.18 |
| Dossiers | C0–C7, espace de travail, argent, chaînes causales. | `cases.md` §7 | Enquête média, navigation et argent | P2.19 |
| Création assistée | D225–D237, C1 livré. | `assisted-creation.md` | C2 → C7 | P2.22 |
| Assistant IA | Registre fermé d'outils (`ai-assistant.md` §4), D142–D145. Assistant vocal : dictée codée, lecture audio proposée (D1120–D1122). | `ai-assistant.md` | Suit chaque fonctionnalité (D142) | P2.44 |
| Agents, environnements | D700–D720, unification des agents (D780–D790), porte OP9 livrés. Traces, évaluations, reprise, boucle, budget proposés (D1031–D1037). Sessions de site proposées (D1091–D1099). | `agents.md` §7 | Missions de l'extension en règles (`browser-agents.md` §7), forge GitLab et Forgejo, AE1 → AE7 | P1.6, P2.7, P2.29, P2.41, P2.43 |
| Agents navigateur | v2 codée (L0–L5, D254–D270, D281–D284). | `browser-agents.md` §7 | Campagne de test réelle, publication, D268 | P2.1 |
| Analyse | AN1–AN4 et la règle qui propose (D829) livrés. | `analysis.md` §7 | D827 (choix de Shan) | P2.36 |
| Carnets, entraînements, modèles | NB1 codé : worker, routes, page, graphiques, complétion, historique et export. | `notebooks.md` §7 | NB0 : étude des outils du marché. NB8 : section « ML » | P2.57 |
| Propositions | P0–P4 codés. Paire IA / humain D1135–D1146 acceptée le 2026-12-10. | `proposals.md` | Paire IA / humain, lots 1 à 5 (§7) ; acceptation automatique (D377) | — |
| CRM, comptes | Packs `crm`, `prospecting_b2b`, CRM1–CRM7, D341. | `crm.md` §7 | Registres étrangers, prospection | P2.27, P2.28, P2.31 |
| Présence web | W0–W4 codés (D359–D366). | `web-presence.md` | `address_proof`, captures en Vision Lab | — |
| Mail | M1–M3, M5 en partie, M6 codés (D453–D467, D518–D521). | `mail.md` §7 | M4 OAuth2, type `mail_message` | — |
| Partenaires | Veille et preuves codées (D300–D316, D402–D431). | `partners.md` §7 | D300 écriture bornée, règles V2 | P2.26 |
| Marchés | Packs `markets` et suivants codés (D523–D546 et suivantes). | `markets-research.md` §7 | MK0 (OpenFIGI, FIRDS), MK3c, ingestion de contenus L2–L8 | P2.35 |
| Marché du travail | LM0 et pack `labor_market_fr` (BMO, tension). Aucune source d'offres. | `labor-market.md` §7 | LM1, LM3 → LM5. LM2 bloqué. | — |
| Pièces et documentation | PD0, PD1a–PD1d codés (D960–D971). | `parts-docs.md` §7 | PD2 → PD5 | P2.39 |
| Chaîne de livraison | PRD proposé (D850–D871), rien de codé. | `software-delivery.md` §7 | Q-SD1 à Q-SD8 et Q-SD10 d'abord, puis SD0 → SD1 → SD3 → SD4 | P2.23, P2.24, P2.38 |
| Carte du code | CM1 et CM2 codés : l'historique git et le code dans des Tables. CM3 codé : questions des agents et des flows. CM4 codé : noms partagés entre dépôts (D1360–D1378). | `code-map.md` §7 | CM5 | P2.59 |
| Exploitation IT et sécurité | PRD proposé (D1001–D1030). L'outpost est codé (P2.58), la topologie ne l'est pas. | `it-operations.md` | Tickets : TK0 → TK5, sans attendre IT0. Topologie : IT0 → IT2, puis deux pistes en parallèle : exploitation et sécurité. IT8 (applications LLM) après Q-IT8 | P2.23, P2.40, P2.42, P2.58 |
| Surveillance par abonnement | SV1 (règle d'absence, D1394), SV1b (pipeline bloqué notifié), SV3 (démarrage à chaud, D1395), SV2a et SV2c (Kafka, JetStream et webhook, D1392, D1393) SV2b (`table_consumer`, D1241) et SV5 (détection dans un dossier, D1399) codés. Le reste est proposé (D1391–D1401). | `live-monitoring.md` §7 | SV4, qui attend NB2, puis SV5b | P2.61 |
| Automatisation d'entreprise | BA-L0, l'exécutant (D1411) et le mode (D1412) par transition sont codés. | `business-automation.md` §7 | Agent validateur d'une transition, puis BA-L2 → BA-L10 | P2.62 |
| Catalogue de données | DC0 et LG0 codés, le reste est proposé (D1189–D1206, D1221–D1231). | `catalog.md` §7 | DC1 → DC8 | P2.49 |
| Petits modèles de décision | PRD proposé (D1207–D1219), rien de codé. | `decision-models.md` §7 | DM0 : mesurer avant de coder | P2.50 |
| Due diligence | PRD proposé (D468–D483), rien de codé. | `due-diligence.md` §7 | DD0 → DD2 | P2.32 |
| Relations d'affaires | BR0 à BR5 codés (D1260–D1270). | `business-relations.md` §7 | BR6, BR7 | P2.54 |
| Recherche juridique | PRD proposé (D485–D505), rien de codé. | `legal-research.md` §7 | LR0, puis LR1 → LR5 | P2.33 |
| Analyse du discours | PRD proposé (DA1–DA10), rien de codé. | `discourse-analysis.md` §7 | Option A d'abord (choix de Shan) | — |
| App builder | AB0–AB5 codés, en pause depuis le 2026-11-02. | `app-builder.md` §7 | Rien sans l'accord de Shan | P2.34 |
| Hub de kits | Proposé, gelé jusqu'à OP12. | `hub.md` | P1 → P5 après OP12 | P3 |
| GPS | Position et dernière position par device codées (D38, `viz.md`). Pas de PRD de l'axe G. | §3 | PRD de l'axe G | P2.2 |

## 2. Index des entrées

| P | Titre | État | Renvoi |
|---|---|---|---|
| P0.1 | Passe E2E matériel | Points 1–7 validés le 2026-10-14. Reste F3 (P1.3). | `firmware.md` §7 |
| P0.2 | Chiffrement des secrets de notifications | Clos par le coffre (D110–D119). | `security.md` |
| P0.3 | E2E du cluster multi-réplicas | Joué sur dev.pnex.io le 2026-10-14, avec une ESP32-CAM sur un pod d'API et le flow sur un pod de flows (`journal/observations.md` O71). Reste le point 5 de `flow-engine.md` §7. | `runtime.md` §3.6 |
| P1.1 | Organisations (D42) | Sites, fil d'Ariane, étiquettes livrés. Vue arbre dédiée non faite. | `viz.md` |
| P1.2 | Android distribuable | Plomberie livrée. Reste la clé de release (SEC-10). | `security.md` §11 |
| P1.3 | Firmware `regulator` (D20, D45, D46) | Non commencé, matériel requis. | `edge.md` §7 |
| P1.4 | Annotations ETL et device | Clos par D147. | `vision.md` |
| P1.5 | PRD des axes C, G, X | C = `vision.md`, X = `browser-agents.md`. G sans PRD, D38 codée. | §3 |
| P1.6 | Fabric de workers : PRD | Choix de Shan : garder, réduire ou abandonner. | `agents.md` §3.18 |
| P1.7 | Palette par catégories (D109) | Livré. | `flow-engine.md` |
| P1.8 | Clarté de l'UI (D218–D224) | En cours. | `design-system.md` §11 |
| P2.1 | Extension navigateur | v2 codée, campagne de test à mener. | `browser-agents.md` §7 |
| P2.2 | Axe G : GPS | Position par device codée (D38). Pas de PRD. | §3 |
| P2.3 | Pilier ML et vision | tract en production, nœuds prédictifs livrés. ML classique (linfa) non codé. | `vision.md` §7 |
| P2.4 | Studio : suite | Maquette 3D, préchargement, vue initiale. | `viz.md` §7 |
| P2.5 | Take 360 : suite | Portrait 2 anneaux, 1080+, calibration par device. | `media.md` |
| P2.6 | Viz : décisions §5 | Tables dormantes supprimées (D120), diagramme thermo livré. Style de tuiles ouvert. | `viz.md` |
| P2.7 | Fabric de workers : MVP | Suit P1.6. | `agents.md` §7 |
| P2.8 | Caméra et vidéo (D73–D86) | Livré, chaîne validée sur banc. | `vision.md` |
| P2.9 | Journal des notifications (D86) | Livré. | `notifications.md` |
| P2.10 | IDE firmware (D87–D94) | Livré, désactivé par défaut. Sandbox D91 réelle à faire. | `firmware.md` §7 |
| P2.11 | Catalogue de nœuds par descripteurs | PRD à écrire (#10). | §4 |
| P2.12 | Dashboards Maison (D134–D141) | Livré. REP-2 ouvert. | `viz.md` §7 |
| P2.13 | Ingestion de flux média (D159–D175) | Lots 0–6 codés. Essais réels à faire. | `media.md` §7 |
| P2.14 | Noyau ontologique 0.2.0 (D176–D191) | Livré. | `ontology.md` |
| P2.15 | Media et Vision Studio (D192–D210) | Livré. | `vision.md` §7 |
| P2.16 | Couches géo et fournisseurs | Phases F et A livrées, B–E à faire. Globe 3D et relief codés (L29–L33). | `geo-layers.md` §7 |
| P2.17 | Pages | L1 et le cœur de L2 livrés, L3–L7 proposés. | `pages.md` §7 |
| P2.18 | Recherche documentaire | P1 livrée, P2–P5 proposées. | `doc-search.md` §7 |
| P2.19 | Dossiers | C0–C7 livrés. | `cases.md` §7 |
| P2.20 | Calendrier GMAO | Premier lot livré. | `ontology.md` annexe B |
| P2.21 | Éditeur de flows lisible | Codé le 2026-12-06 (D1111–D1113) : liens à angle droit, icônes, « Réorganiser », groupes de nœuds. Le même lot a codé les graphes de pipelines (D1114, `pipelines.md`). Suite : `flow-engine.md` §7, point 9. | `flow-engine.md` §3.11 |
| P2.22 | Création assistée (D225–D237) | C1 livré. | `assisted-creation.md` §7 |
| P2.23 | Observabilité IT (OTLP, Prometheus, syslog) | Rien de codé. Repris par P2.40, jointure aux déploiements par SD8. | `it-operations.md`, `software-delivery.md` |
| P2.24 | Sécurité logicielle et qualité | Repris par P2.38. | `software-delivery.md` |
| P2.25 | IAM (D285–D299) | I4, I5 à faire. | `iam.md` §16 |
| P2.26 | Veille de réseaux de partenaires | Codé, reste au §7 du doc. | `partners.md` §7 |
| P2.27 | Cartographie des comptes (D329–D343) | Livré, registres étrangers ouverts. | `crm.md` §7 |
| P2.28 | Outillage commercial : prospection, veille | Livré. Les décisions D367–D370 sont nées de ce chantier, elles vivent dans `ontology.md` §11. | `crm.md` §7 |
| P2.29 | Agents autonomes (D378–D401) | Repris par D780–D790. | `agents.md` §7 |
| P2.30 | Appels et visios | R1 codé, R2–R4 en choix. | `media.md` §7 |
| P2.31 | Suivi commercial (D442–D452) | Livré. | `crm.md` |
| P2.32 | Due diligence | Rien de codé. | `due-diligence.md` §7 |
| P2.33 | Recherche juridique | Rien de codé. | `legal-research.md` §7 |
| P2.34 | Applications dans PNeX (D506–D513) | Codé, en pause. | `app-builder.md` §7 |
| P2.35 | Recherche d'investissement | Codé en grande partie. | `markets-research.md` §7 |
| P2.36 | Plateforme opérationnelle (OP1–OP15) | Voir §1. | `operational-platform.md` §11 |
| P2.37 | Audit du 2026-11-06 | Constats corrigés le 2026-11-07 (SEC-67 à SEC-79). | `docs/journal/audit-2026-11-06.md` |
| P2.38 | Chaîne de livraison logicielle | PRD proposé. | `software-delivery.md` §7 |
| P2.39 | Pièces et documentation | PD0–PD1d codés. | `parts-docs.md` §7 |
| P2.40 | Exploitation IT et sécurité : topologie, impact, exposition | PRD proposé. Q-IT1–Q-IT5 et Q-IT7 tranchées, Q-IT6, Q-IT8, Q-IT9 à trancher. | `it-operations.md` |
| P2.41 | Agents : traces, évaluations, reprise, boucle, budget | Proposé (D1031–D1037). | `agents.md` §3.19 |
| P2.42 | Supervision des applications LLM tierces : jetons, coûts, usages hors charte | Rien de codé. Lot IT8, Q-IT8 et Q-IT9 à trancher. Les appels LLM de PNeX sont déjà journalisés (`agent_llm_calls`, `ai_audit`). | `it-operations.md` |
| P2.43 | Session de site, relais humain, identité (D1091–D1099) | Proposé, rien de codé. | `agents.md` §3.20 |
| P2.44 | Assistant vocal (D1120–D1122) | Dictée codée (V1). Lecture audio proposée (V2). Temps réel reporté (V3). | `ai-assistant.md` §11 |
| P2.45 | MCP pour les clients LLM du marché (D1156–D1158) | Codé le 2026-12-10. Reste l'essai avec un vrai client. | `api.md` §7 |
| P2.46 | Fusion des mécanismes en double (C1–C6) | Décidé (#29), rien de codé. | `docs/journal/audit-2026-12-08-docs.md` §3 |
| P2.47 | Requêtes nommées sur un connecteur : SQL, HTTP, GraphQL, versionnées, bouton Tester, connecteurs livrés par un pack, dossiers, pagination (D1160–D1170, D1232–D1236) | Décidé le 2026-12-11, complété le 2026-12-13. Maquettes à reprendre, rien de codé. | `pipelines.md` §3.10 |
| P2.48 | Prompts et compétences : une instruction IA versionnée, à paramètres, qui apprend (D1171–D1178) | Codé le 2026-12-11 et le 2026-12-12. | `ai-instructions.md` §7 |
| P2.49 | Catalogue de données : glossaire, responsables, contrats, lignage par colonne, qualité, sources du client, réception d'OpenLineage (D1189–D1206, D1221–D1231) | DC0 et LG0 codés le 2026-12-12, le reste est proposé. | `catalog.md` |
| P2.50 | Modèles de décision : petits modèles qui imitent un expert, un par question (D1207–D1219) | Proposé le 2026-12-12, rien de codé. | `decision-models.md` |
| P2.51 | Champ de recherche à la place des longues listes de choix | Audit du 2026-12-12, constats L1–L21 ouverts : 11 listes coupées sans message. Reporté par Shan. | `docs/journal/audit-2026-12-12-lists.md` |
| P2.52 | Reconstruction splat : photos, panoramas 360 ou vidéo vers un média `splat` | Proposé le 2026-12-14, rien de codé. | `splat-reconstruction.md` |
| P2.53 | Lire les Tables depuis un flow : question bornée, consommateur à curseur (D1240–D1242) | Question bornée codée (D1240). Consommateur pas codé. Choix faits le 2026-12-19. | `pipelines.md` §3.7 |
| P2.54 | Relations d'affaires : concurrence, appels d'offres, contrats, litiges, carte « Écosystème » (D1260–D1270) | Codé le 2026-12-14. Reste : lecture de la presse (BR6), contrats de tiers (BR7). | `business-relations.md` |
| P2.55 | Catalogue de connecteurs : inventaire, import OpenAPI vers des requêtes nommées, preuve contre un vrai serveur (D1280–D1288) | Catalogue dans l'application (D1324), aucune API essayée sur le vrai service. Q-CO2 et Q-CO3 à trancher. | `connector-catalog.md` |
| P2.56 | Grand volume : collecter et traiter plusieurs To à ressources fixes (D1297–D1313) | **Priorité** depuis le 2026-12-15 (#32). GV1 à GV5 codés. Banc GV0 passé à 75 Go sur un S3 réel, à mémoire constante. Reste du banc : 750 Go, coupures réseau, RustFS. Puis GV6. Q-GV1 à Q-GV5, Q-GV7 à Q-GV11 à trancher. | `pipelines.md` §3.18, §7 |
| P2.57 | Carnets Starlark, entraînements et registre de modèles, sans Python (D1314–D1323) | NB1 codé le 2026-12-18 (D1348) : worker, routes, page, graphiques, complétion, historique et export. NB0 (étude) et NB8 (section « ML » du menu) peuvent démarrer. | `notebooks.md` |
| P2.58 | De la demande (ticket, mail, alerte) à la réponse : diagnostic en lecture seule, outpost à politique locale, requêtes nommées, audit, réponse validée ou autonome selon un cadre (D1017–D1030, D1325–D1331, D1334, D1336, D1337, D1344, D1345) | Proposé le 2026-12-16. Q-IT10 à Q-IT17 tranchées. TK2 commencé : lectures PostgreSQL, S3, Redis et Kubernetes codées, sondes dans un pod, contrôles HTTP, réseau et fichier aussi. Emballages Kubernetes, Docker et VM essayés. Écran de gestion livré. Demande depuis un dossier, accord et outil de l'agent livrés (D1334, D1336, D1337). Outil isolé (D1344), règles d'accord avec agent validateur (D1345) et comparaison des deux journaux (D1325) livrés. Images de `main` signées. Suite : essai hors production avec l'image `latest`, première version (D1030), catalogue d'images (Q-IT21), modes `mfa` et `signed`. | `it-operations.md` |
| P2.59 | Carte du code : code, liens et historique des dépôts dans des Tables | CM1 (historique) et CM2 (code) codés le 2026-12-18. CM3 : questions des agents et des flows, commits suspects d'une erreur, codés le 2026-12-19. Comparaison faite : dans un clone, la carte n'aide pas un agent. Sans clone, il répond juste à cinq questions sur cinq. CM4 : routes, images, topics, tables et variables suivis d'un dépôt à l'autre, codé le 2026-12-19. Suite : CM5, après `doc-search.md` P2. | `code-map.md` §7 |
| P2.60 | Média externe : documents du client lus sur place (S3, Nextcloud, SFTP, SharePoint, Google Drive), versions suivies, classement proposé (D1380–D1390) | Proposé le 2026-12-18, rien de codé. Questions tranchées le même jour. Ordre : ME1 → ME3, OCR, ME4, ME5. | `media.md` §3.15 |
| P2.61 | Surveillance par abonnement : flux live d'un broker agrégé en séries, règle d'absence, normale apprise, détection en proposition (D1391–D1401) | SV1 (règle d'absence) et SV3 (démarrage à chaud) codés le 2026-12-19. 8 questions sur 9 tranchées. SV0 mesuré : 100 000 événements par seconde. SV2 (Kafka, JetStream, webhook, `table_consumer`) codé. SV5 (détection dans un dossier) codé le 2026-12-20. Suite : SV4. | `live-monitoring.md` |
| P2.62 | Automatisation d'entreprise : exécutant par transition, flow exposé par API et MCP, kits FDE, ontologie commune (D1411–D1436) | En cours : D1294 et D1411 codés. | `business-automation.md` |
| P2.63 | Ontologie complète : conversion d'un type, action atomique, explorateur, droits par ligne, interfaces, scénario, branche (D1437–D1452) | PRD du 2026-12-20. ON1 (D1437) est codé, ON2 (D1438, D1439) l'est en partie. | `ontology.md` §12 |
| P2.64 | Règles de détection sur les événements : format Sigma, catalogue par pipeline git, exécution dans l'outpost et au webhook, exceptions, enchaînements, couverture ATT&CK, agents IA surveillés (D1453–D1477) | DR1 à DR8 codés. Suite : les validations V1 à V8 de `docs/journal/detection-rules-validation-2026-12-21.md`. | `detection-rules.md` |

**P3 — Horizons.** Rien n'y est engagé. Chaque entrée demande une décision explicite :

- **M2M** : POC zenoh-pico WiFi (M1), puis 6LoWPAN (M2) après un prototype MTU (`edge.md` §7).
- **iOS** : décision de phase (`runtime.md` §7).
- **Fabric de workers v2 et v3** : script d'installation, UI de parc, pools, compute managé (`agents.md` §3.18).
- **Abonnements live pour programmes tiers** : flux SSE des changements proposé (`external-apps.md` §7, #11).
- **Profils de sécurité V2 à V5** (D148–D152) : V4 (eFuses) après 1 à 2 ans de validation du firmware (#15).
- **Apache AGE** : projection graphe en lecture, si des parcours profonds sur des millions d'objets l'exigent (D589).
- **Hub de kits** : dégel à OP12 (#23).

## 3. Axe G : position GPS

Aucun doc ne possède cet axe. La contrainte est actée : aucune application mobile dédiée.

- **G1** : capacité firmware `gps` (module NMEA sur UART), télémétrie lat, lon, alt, vitesse et HDOP vers O2, device placé sur `/map` (D43).
- **G2** : API Geolocation du navigateur et de l'APK, POI à la position courante, géotag des captures Take 360.
- **Geofencing**, après G1 et G2 : le seul socle est D38 (`device_positions`). Une zone est un POI avec une géométrie. Les zones sont projetées en mémoire (R-tree ou H3) au déploiement.

Cycle de vie pressenti d'un couple (device, zone). L'état vit dans Valkey, car un device peut changer de pod :

```mermaid
stateDiagram-v2
    [*] --> outside
    outside --> entering : point dans la zone
    entering --> inside : durée minimale
    entering --> outside : point hors zone
    inside --> exiting : point hors zone
    exiting --> outside : durée minimale
    exiting --> inside : point dans la zone
```

Les événements `enter`, `exit` et `cross` partent vers un nœud de flow (`NodeDoc`, D142) et le nœud notify. Un point trop imprécis est ignoré (`gps_accuracy_m`, D38). PostGIS stocke les zones, jamais une requête SQL par point. Références à lire, sans copier de code : Tile38, Traccar, ThingsBoard, Home Assistant, OwnTracks, crates `geo`, `rstar`, `h3o`, `geozero`.

## 4. Décisions produit

Le code et les docs citent ces numéros. Une ligne close garde son numéro.

| # | Sujet | Statut |
|---|---|---|
| 1 | Tables dormantes de la viz | Tranché : supprimées par la migration de base (D120) |
| 2 | M2M M1 : engager le POC ou reporter | Ouvert (P3) |
| 3 | Quota Free `max_mixed_devices` | Ouvert : `firmware.md` §7 |
| 4 | UI arbre d'org contre banc matériel | Sans objet : les deux livrés |
| 5 | Axe C : stack, stockage et sources | Tranché : tout Rust, média `kind=model` (D81), ESP32-CAM, tract seul (#18) |
| 6 | Axe G : module GPS de référence et surface V1 | Ouvert : au PRD de l'axe G |
| 7 | Fine-tuning de détecteurs | Tranché : tête YOLOX réapprise en Rust (D204) |
| 8 | Fabric de workers : file, bail, archétype | Ouvert : `agents.md` §7 |
| 9 | Firmware custom : nœud, catalogue, sandbox | Nœud tranché (D146). Sandbox D91 ouverte : `firmware.md` §7 |
| 10 | Catalogue de nœuds : périmètre V1, descripteur | Ouvert : au PRD de P2.11 |
| 11 | API publique : transport live, jetons | Jetons tranchés par les comptes de service (I6). Transport live ouvert |
| 12 | Base de dev antérieure à D120 | Tranché : base détruite et recréée (O18) |
| 13 | Jeton device dans l'URL des WebSockets | Tranché : en-tête `Authorization` (D153) |
| 14 | Version firmware par rebuild | Tranché : 1 build = 1 version, OTA en lot manuelle (O22) |
| 15 | Profils de sécurité | V1 livrée (D153–D158). Socle V4 et statut CRA ouverts : `security.md` §11 |
| 16 | Flux média : runtime ASR, ordre | Lots codés, ordre média d'abord. Restes : `media.md` §7 |
| 17 | Ontologie 0.2.0 : périmètre, identité, actions | Tranché : identité UUID universelle, actions D183 livrées. Restes : `ontology.md` §9 |
| 18 | Media et Vision Studio | Tranché : poste de travail, tract seul, entraînement en Rust, détection vers `device_write` par D128 |
| 19 | SQLite à côté de PostgreSQL | Tranché : PostgreSQL seul |
| 20 | Couches géo : ordre, raster, OGC, plafonds | Ordre tranché (F, puis A–E). Reste : `geo-layers.md` §7 |
| 21 | Pages : CRDT, périmètre | Tranché : yrs, tableau local admis, pas de page privée, nom « Pages » |
| 22 | Recherche documentaire | Tranché : PostgreSQL sans base vectorielle dédiée, embeddings en tract. BM25 et rerank ouverts : `doc-search.md` §7 |
| 23 | Hub de kits | Tranché : kit = pack (D190), identité GitHub. Reste : `hub.md` §7 |
| 24 | Dossiers : nom, ACL, acteurs, horodatage | Ouvert : `cases.md` §7 |
| 25 | Stockage `fs` à côté de S3 | Tranché : S3 seul (RustFS ou compatible). Seul `S3Store` implémente `MediaStore` |
| 26 | Calendrier GMAO : vue, mode, horizon | Occurrence = plage D182. Reste : `ontology.md` annexe B11 |
| 27 | Plateforme opérationnelle : moteur, bureautique, pilote | Moteur (DataFusion, D572) et format (Iceberg, D1060) tranchés. Bureautique et pilote ouverts : `operational-platform.md` §10 |
| 28 | Ordre des extensions | Tranché le 2026-12-10 (audit A1, A2) : la roadmap reste, l'outillage commercial passe en tête |
| 29 | Mécanismes en double | Tranché le 2026-12-10 (audit C1–C6) : un lot de fusion pour C1, C5, C2, C3, C6, plus le rangement des notions. Modifié le 2026-12-11 (D1178) : prompts et compétences vont dans un groupe « IA », plus sous les agents |
| 30 | Catalogue de données | Tranché le 2026-12-12 : PNeX vise le remplacement d'un catalogue séparé. Le catalogue vit dans l'ontologie. Les décisions qui bornaient les sources du client sont levées (`catalog.md` §5) |
| 31 | Petits modèles de décision | Tranché le 2026-12-12 : exception encadrée à D1135 (`decision-models.md`) |
| 32 | Grand volume | Tranché le 2026-12-15 : le chantier P2.56 devient la priorité. Il défait et refait le chemin des fichiers du moteur de pipelines, sans garder l'ancien |
| 33 | Carnets et Python | Tranché le 2026-12-16 : carnet Starlark dans le cœur, JupyterHub abandonné, pas de Python sauf la chaîne de build du firmware (`notebooks.md`) |

Outils externes retenus, sans code : anydoc (extraction de documents, avec P2.18) et fframes (export vidéo d'un replay, après validation du rendu SVG serveur). Sidecars possibles : Stirling-PDF (cœur MIT seulement), navigateurs headless. Écartés : Typst (remplacé par krilla, D209), OmniParse, Reticulum (licence non OSI).

## 5. Reste à faire

Choix de Shan :

Chaque choix dit le lot qu'il bloque. Il se tranche avant le démarrage de ce lot (audit D5, 2026-12-10).

| Choix de Shan | Bloque | Trancher |
|---|---|---|
| Ordre global entre les prochains lots et les chantiers proposés : SD0, DD0, LR0, pages L3, doc-search P2 | le lot suivant après l'outillage commercial (#28) | à la fin du lot P2.45 |
| Fabric de workers (P1.6, P2.7) : garder, réduire ou abandonner | P2.7, la fusion C2 | reporté le 2026-12-10, avant la fusion C2 |
| Axe G : écrire le PRD ou laisser en P3 (#6) | P2.2 | reporté le 2026-12-10, à la première demande client de géofencing |
| Catalogue de nœuds par descripteurs (P2.11) : écrire le PRD (#10) | P2.11 | avant tout nouveau type de nœud par pack |
| Vue arbre dédiée de l'organisation (P1.1) : encore voulue, ou remplacée par `/sites` ? | clôture de P1.1 | à la prochaine revue de la roadmap |
| Style de tuiles configurable (P2.6) : encore voulu ? | clôture de P2.6 | à la prochaine revue de la roadmap |

### Questions ouvertes des docs

Inventaire du 2026-12-10 (audit D1) : 172 questions ouvertes, 57 avec un Q-id. Le texte de chaque question reste dans son doc. Cette table donne seulement le compte, les ids et le lot bloqué. Une question sans lot nommé se tranche à la demande d'un client ou à la revue de son domaine.

| Doc | Nombre | Ids | Lot bloqué |
|---|---|---|---|
| `software-delivery.md` §7 | 8 | Q-SD1 → Q-SD8 | tous les lots SD, dès SD0 |
| `legal-research.md` §7 | 8 | Q-LR1 → Q-LR3, Q-LR5 → Q-LR8 | LR7 (Q-LR8), les autres sans lot |
| `operational-platform.md` §10 | 3 | Q-O2, Q-O4, Q-O5 | OP6, OP10, OP1 (Q-O3 reportée) |
| `it-operations.md` | 2 | Q-IT8, Q-IT9 | IT8 (Q-IT8, Q-IT9) |
| `live-monitoring.md` §7 | 1 | Q-SV2 | aucun |
| `detection-rules.md` §7 | 2 | Q-DR2, Q-DR4 | Agents `hosted` et clients MCP |
| `mail.md` §7 | 4 | Q-M1, Q-M2, Q-M4, Q-M5 | M4 (Q-M4) ; trois défauts à confirmer |
| `markets-research.md` §7 | 10 | Q-MK1 → Q-MK4, Q-IN1 → Q-IN4 | aucun ; deux licences (ACLED, HistData) |
| `partners.md` §7 | 9 | Q-PW1, Q-PW2, Q-PW5, Q-N2, Q-N5, Q-N9 → Q-N12 | aucun ; défauts tenus |
| `crm.md` §7 | 5 | Q-CC1, Q-CC2, Q-CC4, Q-CC6 | aucun |
| `cases.md` §7 | 10 | Q-T1, Q-T2, Q-T4, Q-M4, Q-GS2 | aucun |
| `analysis.md` §7 | 1 | — | aucun (D827) |
| `notebooks.md` §7 | 2 | Q-NB9, Q-NB10 | NB2 (Q-NB9, Q-NB10) |
| `pipelines.md` §7 | 13 | Q-BD2, Q-GV1 → Q-GV5, Q-GV7 → Q-GV9 | compaction (Q-BD2), GV2 (Q-GV9) |
| `connector-catalog.md` §7 | 3 | Q-CO1 → Q-CO3 | CO3 (Q-CO2), Google et Microsoft (Q-CO3) |
| `due-diligence.md` §7 | 6 | — | DD4 (n°5) |
| `business-relations.md` §7 | 3 | Q-BR3, Q-BR4, Q-BR6 | usage réel des litiges (Q-BR4, Q-BR6) |
| `doc-search.md` §7 | 7 | — | P1 (n°5) |
| `security.md` §11 | 6 | — | V2 (CRA), V4 |
| `agents.md` §7 | 10 | — | sessions de site (§3.20), traces (§3.19) ; fabric au tableau ci-dessus |
| `media.md` §7 | 11 | — | R2–R4 (appels matériels) |
| `splat-reconstruction.md` §7 | 6 | — | la construction, après le lot 0 |
| `ontology.md` §9, annexe B11 | 10 | — | calendrier GMAO (B11) |
| `viz.md` §7 | 5 | — | OP3 (n°13) |
| `discourse-analysis.md` §7 | 5 | — | DA6 |
| `geo-layers.md` §7 | 5 | — | phases B–E |
| `labor-market.md` §7 | 4 | — | LM2 |
| `hub.md` §7 | 4 | — | gelé jusqu'à OP12 |
| `vision.md` §7 | 4 | — | aucun |
| `firmware.md` §7 | 4 | — | aucun |
| `edge.md` §7 | 3 | — | M2M (n°13) |
| `design-system.md` §11 | 3 | — | aucun |
| `runtime.md` §7 | 3 | — | aucun |
| autres (`app-builder`, `iam`, `parts-docs`, `browser-agents`, `assisted-creation`, `ai-assistant`, `proposals`) | 7 | Q-B3 | V3 (`ai-assistant.md` D1072), lot 1 de la paire IA / humain (D1145) |

À vérifier :

- P2.5 (Take 360) n'a plus de section « Reste à faire » dans `media.md`.
