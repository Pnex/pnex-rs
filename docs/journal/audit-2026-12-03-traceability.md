# Audit du 2026-12-03 : versions, étiquettes, provenance, revue

Audit en lecture seule du schéma, des services et des pages. Rien n'a été compilé ni exécuté.

Question posée : que sait-on de chaque objet de PneX ?

- Ses versions.
- Qui l'a modifié : une personne, un flow, un LLM et son modèle.
- Si une personne l'a revu.
- Quand son état a changé.

Statut : **en cours de rattrapage** (voir §5).

## 1. Matrice par type d'objet

Légende : ✔ présent, ◐ partiel, ✘ absent.

| Objet | Étiquettes (D218) | Versions | Auteur d'une version | Marque IA, revue | Journal des changements |
|---|---|---|---|---|---|
| Page | ✔ | ✔ `doc_versions` | ✔ `created_by` | ✔ `ai_generated`, `approved_by` | ✘ |
| Objet d'ontologie | ✔ | ✔ `object_versions` | ✘ en base, ✔ dans O2 | ◐ propositions D367 | ✔ `object_changes` |
| Lien d'ontologie | ✘ | ✔ `link_versions` | ✔ `source_ref` | ◐ propositions D367 | ✔ `object_changes` |
| Type d'ontologie, taxonomie | ✘ | ✔ | ✔ `created_by` | ✘ | ✘ |
| Média | ✔ | ✔ `media_versions` | ✘ | ✘ | ✘ |
| Modèle (`ml_models`) | ✔ | ✘ modifié sur place | ✘ | ✘ | ✘ |
| Flow | ✔ | ✔ | ◐ `author` | ✘ | ✘ |
| Fonction | ✔ | ✔ | ✘ | ✘ | ✘ |
| Tableau de bord, visite, calque d'annotations | ✔ | ✔ | ◐ `author` | ✘ | ✘ |
| Pipeline | ✘ | ✔ `pipeline_versions` | ✘ | ✘ | ✘ |
| Compétence, agent hébergé, environnement, règle de site | ✘ | ✔ | ✔ `created_by` | ◐ porte D563 sur les opérations | ✘ |
| Table du Lab | ✘ | ✔ | ✔ `created_by` | ✘ | ✘ |
| Appareil, contrôle, flux, canal et modèle de notification | ✔ | ✘ | ✘ | ✘ | ✘ |
| Caméra, site web, app, boîte mail, agent navigateur | ✘ | ✘ | ✘ | ✘ | ✘ |

## 2. Constats

| # | Constat | Où |
|---|---|---|
| T1 | Une écriture de flow dans l'ontologie garde `flow:<id>@<version>`. Le nœud est connu (`r.node_id`) mais il n'est pas écrit. On ne sait donc pas si un nœud LLM a écrit, ni avec quel modèle. | `crates/pnex-backend/src/services/ontology/flow_nodes.rs:113` |
| T2 | La marque `ai_generated` existe seulement pour les Pages et les analyses de média. Les nœuds `llm_text`, `vision_caption` et `media_fuse` émettent `model` et `ai_generated`, mais l'objet écrit ne les garde pas. | `services/pages/flow_write.rs`, `services/media_analyses.rs` |
| T3 | Une version de média n'a ni auteur ni `source_ref`. | `crates/pnex-backend/src/controllers/media/store.rs:114` |
| T4 | Un modèle est modifié sur place à 5 endroits. Un seuil ou une liste de classes changés écrasent l'ancienne valeur. | `services/vision.rs:347`, `services/media_ingest/models.rs:272`, `:407`, `controllers/ml_models.rs:432` |
| T5 | Seuls les services d'ontologie écrivent dans `object_changes`. | `services/ontology/changes.rs` |
| T6 | Les étiquettes d'un objet sont un seul JSON avec un seul `updated_by`. Il n'y a pas d'historique ni d'auteur par étiquette. Une étiquette posée par le système peut être retirée à la main sans trace. L'étiquette système « public » de `assisted-creation.md` n'est pas codée. | `resource_labels`, `services/resources/labels.rs` |
| T7 | Onze types d'objets listables n'ont pas d'étiquettes, contrairement à D218 : pipeline, compétence, agent hébergé, agent navigateur, règle de site, environnement, Table, caméra, site web, app, boîte mail. | `pnex_core::resources::LABEL_ONLY_KINDS`, `services/resources/registry.rs` |
| T8 | Le statut de revue existe dans trois mécanismes séparés : propositions (D367), porte de validation (D563) et approbation des Pages. Aucun champ commun ne dit « revu par X ». | `proposals.md`, `operational-platform.md` D563, `doc_versions` |

## 3. Constats de l'UI

| # | Constat | Où |
|---|---|---|
| U1 | Le tiroir commun `VersionsDrawer` coexiste avec 9 affichages de versions propres. Les médias affichent leurs versions dans des cartes, sans tiroir. | `pages/functions/versions_drawer.rs`, `pages/docs/versions.rs`, `pages/web_sites/versions.rs`, `pages/lab/workspace.rs`, `pages/ontology/type_editor.rs`, `components/{flow,dashboard,tour,annotation}_editor/versions.rs`, `pages/media/mod.rs:14` |
| U2 | L'onglet Provenance existe seulement sur la fiche d'un objet d'ontologie. | `pages/ontology/object.rs` |
| U3 | Le filtre par étiquette manque sur les listes des types de T7. | `components/crud/filters.rs` (`LabelFilterInput`) |
| U4 | Sept éditeurs n'utilisent pas encore `EditorShell` (D222). Ce point est déjà dans `design-system.md` §11. | `design-system.md` §11 |
| U5 | Aucune garde ne vérifie qu'un type d'objet listable a ses étiquettes, ses versions et sa provenance. `design_guard` et `lexicon_guard` vérifient des mots et des motifs. | `crates/pnex-frontend/src/design_guard.rs` |

## 4. Rattrapage proposé

Sans décision de Shan (application de D218, D221, D184 existantes) :

1. Écrire le nœud dans la provenance d'un flow : `flow:<id>@<version>/node:<id>` (T1).
2. Ajouter `created_by` et `source_ref` aux tables de versions qui n'en ont pas (T3).
3. Donner des étiquettes aux types de T7, côté serveur et côté liste (T7, U3).
4. Migrer les 9 affichages de versions propres vers `VersionsDrawer`, un par commit (U1).
5. Ajouter une garde : chaque type de `resources` déclare ses étiquettes, ses versions et sa provenance, ou une exemption avec sa raison (U5).

Choix de Shan (vont dans une décision Dn) :

- Une marque IA et un statut de revue communs à tout objet, qui remplacent les trois mécanismes de T8.
- Un espace d'étiquettes réservé au système (`ia:`, `revue:`), non modifiable à la main, avec un historique (T6).
- `object_changes` étendu à tout objet, ou un journal par type (T5).
- Un historique des versions des modèles (T4).

## 5. Suivi du rattrapage (2026-12-03)

- T1 : fait. Une écriture de flow porte `flow:<id>@<version>:<node>`. Le filtre `origin` de `ontology_trigger` accepte cette forme et matche par préfixe. Il refusait avant `:` et `@`. Constat lié : SEC-95.
- T7 : fait pour pipeline, compétence, agent, environnement, app et règle. Chaque liste filtre par `label`. Chaque page montre les étiquettes et le bouton Étiquettes.
- T7 précisé : les agents navigateur et hébergés sont la table `agents`. Les sites web sont des apps. Les caméras sont des appareils, déjà étiquetables.
- T7 reste ouvert pour les boîtes mail et les Tables. Une boîte peut être personnelle (D453) et une Table peut porter un marquage (D801). L'API des étiquettes vérifie seulement l'org. Elle doit d'abord vérifier l'accès propre à l'objet.
- Constat en route : la recherche par étiquette montrait le nom d'un objet sans son droit de lecture (SEC-96, corrigé).
- Constat en route : une clé de type d'org peut entrer en collision avec un type « étiquettes seulement » (SEC-97, ouvert).
- Correction de la matrice : les versions de flow, de tableau de bord, de visite et de calque d'annotations ont une colonne `author`. Ce n'est pas une provenance : c'est un texte.
- Faille corrigée : pour les flows, les visites et les calques d'annotations, `author` était le texte envoyé par le client. Le serveur écrit maintenant l'e-mail de l'appelant, comme pour les tableaux de bord. Le champ de la requête reste accepté et ignoré.

## 6. Proposition de décision : provenance de toute version

Shan a accepté cette proposition le 2026-12-03 : D1066 (`ontology.md` §11). Elle répond aux constats T2, T3, T4, T5 et T8.

1. Chaque table de versions reçoit `source_ref` (forme D184 : `manual:<user>`, `assistant:<user>`, `flow:<id>@<version>:<node>`, `import:<job>`, `pack:<key>@<version>`). Le serveur l'écrit depuis le principal, jamais depuis la requête.
2. Une version écrite par un LLM porte `ai_generated` et le modèle (`ai_model`). Le nœud `llm_text`, la création assistée et l'assistant les donnent déjà.
3. Le statut de revue commun reprend le modèle des Pages : `approved_by`, `approved_at`. La porte D563 et les propositions D367 l'écrivent à l'acceptation.
4. Le journal O2 `object_changes` reçoit aussi les nouvelles versions des objets hors ontologie. Le tiroir de versions commun (D221) montre la source, la marque IA et la revue.
5. Une étiquette système (`ia:`, `revue:`) reste une vue de recherche de ces champs. Elle n'est pas modifiable à la main.

Coût estimé : une migration sur 8 tables de versions, un paramètre `source_ref` dans 6 services d'écriture, le tiroir commun. Les points 4 (migration des 9 tiroirs propres vers `VersionsDrawer`) et 5 (garde par type d'objet) du §4 en dépendent. Ils attendent la même décision.
