# Pages : documents collaboratifs reliés à l'ontologie

| | |
|---|---|
| **Statut** | L1 et le cœur de L2 sont codés : édition à plusieurs en temps réel, versions nommées, commentaires, import et export Markdown, modèles de packs, blocs vivants, PDF. Les mentions, les liens entre pages, les cases à cocher, les tableaux simples et la recherche dans le texte sont codés (P17 à P21). Les blocs graphe et widget (L3) et les lots L4 à L6 sont seulement proposés. |
| **Code** | `pnex_core::pages`, `services/pages/` (`room.rs`, `schema.rs`, `seed.rs`, `content.rs`, `links.rs`, `flow_write.rs`, `pdf.rs`), `controllers/docs.rs`, `controllers/doc_comments.rs`, `controllers/ws_doc.rs`, `js/doc.js`, `pages/docs/`, test e2e `e2e/tests/pages.spec.ts` |
| **Renvois** | Roadmap P2.17, décision #21. `ontology.md` (D176 types, D178 propriétés, D179 liens, D182 plages, D183 actions, D184 provenance, D185 requête, D186 explorateur, D187 tableau de bord de type, D188 permissions, D190 packs, D191), `media.md` (D21 médiathèque), `viz.md` (`pnexMap`, D34, D129 `SourceRef`), `analysis.md` (D825, D831, D832), `vision.md` (D209, D210), `crm.md` (D340), `cases.md` (K8), `doc-search.md`, `geo-layers.md`, `runtime.md` (D108 Valkey), `ai-assistant.md` §9 (D142–D145), `security.md` (R1–R23) |

## 1. Résumé

Une page est un document de l'org que plusieurs membres éditent en même temps. Elle remplace le Word de procédure, l'Excel de relevé et le compte rendu avec captures figées. Un bloc vivant affiche un calcul sur les données, refait à chaque lecture avec les droits du lecteur. Une version nommée fige la page, et l'export PDF part de cette version. Un flow peut aussi écrire une page et l'envoyer en PDF.

Hors périmètre : la parité avec un traitement de texte ou un tableur, le code exécutable dans une page, le HTML brut, la publication sur le web public, la mise en page `.docx` fidèle. L'édition des fichiers `.xlsx`, `.docx` et `.pptx` est dans `office-files.md` (D1540).

## 2. Concepts

| Terme | Définition |
|---|---|
| **Page** | Objet système de type `doc` (`KIND_DOC`) de l'org. Table `docs`. Elle a un titre, des étiquettes et un contenu Yjs. |
| **Contenu** | Arbre `y-prosemirror` sous la racine `prosemirror`. Seuls les nœuds et marques de `pnex_core::pages` sont admis. |
| **Mise à jour** | Modification Yjs envoyée par un éditeur. Le serveur la stocke dans `doc_updates`. |
| **Snapshot** | État compacté de la page (`docs.snapshot`, `snapshot_seq`). |
| **Version nommée** | État figé de la page, avec libellé, auteur, drapeau IA et approbation. Table `doc_versions`, jamais modifiée. |
| **Bloc vivant** | Nœud `live_block` : une requête SQL (`sql`) ou un calcul sur objets (`objects`), calculé à l'affichage (D831). |
| **Modèle de page** | Contenu Markdown fourni par un pack. Un modèle peut avoir un type d'objet comme sujet (D340). |
| **Commentaire** | Fil ancré sur une plage de texte par des positions relatives Yjs. Table `doc_comments`. |
| **Mention** | Nœud `mention` : l'identifiant d'un objet de l'ontologie, sa clé de type et son titre au moment de l'écriture. Une page est aussi un objet. |
| **Rétrolien** | Page qui mentionne la page ouverte, ou qui a un lien vers elle. |
| **Nom sans lien** | Passage d'une autre page qui contient le titre de la page ouverte, en mots entiers, hors code, lien et URL. |
| **Passe d'index** | Tâche de fond qui relit les pages modifiées : elle écrit les passages de recherche et les liens `mentions`. |
| **Salle** | Copie en mémoire d'une page ouverte sur un pod, avec ses sessions websocket. |

```mermaid
classDiagram
  class Page
  class Snapshot
  class MiseAJour
  class VersionNommee {
    label
    ai
    approved_by
  }
  class Commentaire
  class BlocVivant
  class ModeleDePage
  class Pack
  Page "1" --> "1" Snapshot
  Page "1" --> "*" MiseAJour : après snapshot_seq
  Page "1" --> "*" VersionNommee
  Page "1" --> "*" Commentaire
  Page "1" --> "*" BlocVivant : dans le contenu
  Pack "1" --> "*" ModeleDePage
  ModeleDePage ..> Page : crée
```

## 3. Fonctionnement

### 3.1 Créer une page

```mermaid
---
config:
  layout: elk
---
flowchart LR
  vide[Page vide] --> p[Page]
  md[Markdown importé] --> p
  tpl[Modèle d'un pack] --> p
  obj[Modèle sur un objet] -->|placeholders remplis, lien vers l'objet| p
  cas[Dossier] -->|pièce du dossier| p
  flow[Nœud page_write] -->|version écrite par un flow| p
```

`seed.rs` lit le Markdown avec `pulldown-cmark` : CommonMark, tableaux, cases à cocher, texte barré et encadrés (`> [!note]`). L'arbre produit respecte toujours le schéma de l'éditeur. Une image et le HTML brut deviennent du texte. Un modèle sur un objet copie l'état de l'objet au moment de la création. Ensuite, la page s'édite librement.

### 3.2 Édition en temps réel (P2, P4)

```mermaid
sequenceDiagram
  participant E as Éditeur (doc.js)
  participant S as Salle (pod A)
  participant DB as PostgreSQL
  participant V as Valkey pnex:doc:id
  participant A as Salle (pod B)
  E->>S: /ws/doc/{id}?ticket=…
  S->>S: membre ? rôle ? page de l'org ?
  E->>S: mise à jour Yjs
  S->>S: taille, copie, liste blanche
  S->>DB: écrire dans doc_updates
  S->>E: relais aux sessions locales
  S->>V: publier
  V->>A: appliquer et relayer
```

L'éditeur demande un ticket à usage unique (`POST /api/v1/ws-ticket`) à chaque connexion. Le serveur applique la mise à jour sur une copie et la refuse si le résultat sort de la liste blanche. Il refuse aussi une mise à jour qui dépend d'un contenu absent. Le serveur écrit la mise à jour en base avant de la relayer. Un pod qui reçoit la mise à jour par Valkey l'applique et la relaie sans la stocker. Un rattrapage périodique depuis la base couvre un message perdu.

La présence (curseurs, qui regarde) passe par la salle, jamais par la base. Une session possède les identifiants de client qu'elle a annoncés en premier. À son départ, sa présence s'efface pour tous.

Un lecteur (viewer) rejoint la page en lecture seule : le serveur ignore ses mises à jour. Le rôle est relu à chaque battement (30 s). Codes de fermeture : 4001 ticket invalide, 4002 sans ticket, 4004 page absente, 4006 non membre, 4400 message illisible, 4413 trop grand, 4422 contenu refusé, 4429 trop de messages, 1011 non enregistré.

L'éditeur dit « Enregistré » seulement quand le serveur a répondu après la dernière modification. Avant cette réponse, il dit « Enregistrement… » et garde la modification dans le navigateur (`localStorage`, une entrée par personne, page et onglet, 2 Mio au plus). À l'ouverture suivante de la page, l'éditeur envoie ces modifications puis efface l'entrée. Une entrée refusée par le serveur ne revient pas. La déconnexion volontaire efface toutes les entrées. Une session expirée les garde.

### 3.3 Stockage et compaction (P4, P5)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  u[doc_updates] -->|fermeture de la salle ou 500 mises à jour| c[Compaction]
  c --> s[docs.snapshot + snapshot_seq]
  c -->|supprime les lignes lues| u
  s --> l[Chargement : snapshot + mises à jour suivantes]
  u --> l
```

La compaction supprime seulement les mises à jour qu'elle a lues. L'historique continu (« la page au 3 mars ») n'existe donc pas : seules les versions nommées gardent un état passé.

### 3.4 Versions nommées (P5, D210)

```mermaid
stateDiagram-v2
  [*] --> Figee : créer une version
  Figee --> Approuvee : approve (si texte IA)
  Figee --> Exportee : PDF
  Approuvee --> Exportee : PDF
  Figee --> Restauree : restaurer
  Restauree --> [*] : nouvel état de la page
```

Une version stocke l'état Yjs complet. Le client affiche une version en lecture seule, calcule le diff par blocs avec la version précédente et restaure une version. Restaurer écrit l'état ancien dans la page, comme une édition normale, puis crée une version qui le dit. Rien n'est effacé.

Une version qui contient du texte IA doit être approuvée par un humain avant de quitter la plateforme (D210). La première approbation est gardée. Le PDF d'une version IA non approuvée porte la mention « non relu ».

### 3.5 Bloc vivant et PDF (D831, D832)

Un bloc vivant porte un `bid`, une `source` (`sql` ou `objects`), sa requête et un titre. Il est calculé à l'affichage avec les droits du lecteur. À l'export PDF, il est calculé avec les droits de la personne qui exporte, puis daté. La route `/text` rend la page en Markdown : un bloc vivant y paraît par sa requête, jamais calculé (§6.4).

Le PDF est en A4, rendu par la crate `pnex-pdf` (krilla). Un flow peut l'envoyer en pièce jointe d'e-mail (voir `notifications.md`, D209).

### 3.6 Page écrite par un flow (D209)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  llm[llm_text] --> w[page_write]
  w -->|crée ou complète| p[Page]
  p --> v[Version « écrite par un flow »]
  v --> pdf[page_pdf]
  pdf --> m[Médiathèque]
  m --> n[pnex_notify : pièce jointe SMTP]
```

`page_write` envoie du Markdown (100 000 caractères au plus). Le serveur crée la page ou la complète, avec les mêmes contrôles qu'un éditeur. Les éditeurs ouverts voient l'ajout en direct. Le serveur fige ensuite une version marquée avec le flow et sa provenance IA.

### 3.7 Commentaires (P12)

Un commentaire s'ancre sur une plage de texte et survit aux éditions. Un fil a des réponses et peut être résolu puis rouvert. À chaque changement, le serveur prévient les éditeurs ouverts par un message dédié (`MSG_COMMENTS_CHANGED`). L'éditeur surligne les plages commentées.

### 3.8 Mentions, liens et recherche (P6, P17, P18)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  w[Éditeur, flow, modèle, dossier] -->|docs.updated_at| d[(docs)]
  d -->|indexed_at différent| x[Passe d'index, 5 s]
  x --> t[(text_chunks)]
  x --> e[(resource_edges : mentions)]
  t --> s[Recherche globale et assistant]
  t --> n[Noms sans lien]
  e --> r[Rétroliens et page de l'objet]
```

La personne tape `@` ou `[[`, puis choisit une page ou un objet. La recherche applique ses droits. Le nœud garde l'identifiant de l'objet. L'éditeur affiche le titre courant : un renommage ne réécrit donc aucune page.

La passe d'index compare `docs.indexed_at` à `docs.updated_at`. Aucun chemin d'écriture ne l'appelle, et les pages anciennes passent aussi. Elle prend un verrou sur la page, remplace ses passages, puis ouvre ou ferme les liens `mentions`. Un lien fermé reste dans l'historique. Un lien ouvert à la main n'est jamais fermé par la passe. Un lien ordinaire vers `/pages?id=…` ou vers `/ontology/object/…` compte comme une mention.

À l'ouverture de la page, l'éditeur demande le titre de chaque objet cité. Un objet supprimé, ou que la personne ne peut pas lire, s'affiche barré avec « introuvable ». Le texte reste. La réponse ne dit pas lequel des deux cas s'applique.

Le panneau « Liens » montre trois listes : ce que la page mentionne, les rétroliens et les noms sans lien. « Créer le lien » pose la marque `link` sur chaque nom de la page source. Le texte, le style et les commentaires ne changent pas. Les règles de détection viennent de noura (<https://github.com/lobbystack/noura>, licence MIT).

## 4. Exigences

1. Le serveur doit refuser toute mise à jour dont le résultat contient une racine, un nœud, un attribut ou une marque hors de `pnex_core::pages`.
2. Un lien doit utiliser `http:`, `https:` ou `mailto:`. Sinon, le serveur le refuse (Markdown importé : le lien devient du texte).
3. Une mise à jour ne doit pas dépasser 2 Mio, et une page 8 Mio.
4. Une session ne doit pas dépasser 200 messages en rafale ni 50 messages/s en continu (SEC-28). Au-delà, le serveur ferme en 4429.
5. Le serveur doit écrire une mise à jour en base avant de la relayer.
6. Un viewer ne doit jamais modifier une page, ni par le websocket ni par l'API (R2). Un changement de rôle doit s'appliquer en 30 s au plus (SEC-29).
7. L'org d'une page doit venir du principal ou du ticket, jamais de la requête (R1).
8. Une version nommée ne doit jamais être modifiée.
9. Un PDF ne doit pas contenir de texte IA non approuvé sans la mention « non relu ».
10. Le test `doc_editor.rs` doit garder le schéma de `doc.js` égal à la liste blanche Rust. L'état produit par le vrai client (`yjs_client_state.b64`) doit passer le validateur.
11. L'éditeur ne doit pas afficher « Enregistré » avant la réponse du serveur à la dernière modification.
12. Les listes de liens et la recherche doivent exclure les objets et les types que la personne ne peut pas lire (D443, D801).
13. La passe d'index doit fermer un lien `mentions` quand le texte ne cite plus l'objet.
14. Tout texte d'interface doit passer par `t!`. Le contenu d'une page est du texte libre, non traduit.
15. Une page marquée doit répondre 404 à un membre sans habilitation, sur toutes les routes et sur le websocket (D801, SEC-115).

## 5. Décisions

Les décisions de ce document portent les numéros P1 à P22. Les numéros D renvoient au registre des autres documents.

| Pn | Titre | Décidé | État |
|---|---|---|---|
| P1 | La page est un type système | Type `doc` de l'ontologie, avec étiquettes (D218), liens et provenance. Une page peut être liée à un objet. | Codé. Pas d'onglet Pages sur la page d'un objet. |
| P2 | CRDT serveur et client | yrs côté serveur, Yjs côté client. Loro est écarté : 0,65 ms par import reçu et un bundle de 1,7 Mo. | Codé. |
| P3 | Éditeur ProseMirror en bundle IIFE | `js/doc.js` (`window.pnexDoc`), école `pnexMap`. Tiptap est écarté (collaboration liée à un cloud payant). | Codé. Le schéma est gardé par un test, pas généré. |
| P4 | WebSocket par page, fan-out Valkey | `/ws/doc/{id}`, protocole y-websocket, présence jamais en base. | Codé. Multi-pods réel non vérifié. |
| P5 | Versions | Versions nommées figées, diff, restauration. Historique continu avec rétention par org (D72). | Versions codées. Historique continu proposé. |
| P6 | Mentions `@` | Une mention est un `ResourceRef` résolu au rendu, avec un lien système `mentions` (D179, D184) et des rétroliens. | Codé. Sans puce vivante (état de l'objet dans la mention). |
| P7 | Deux sortes de tableaux | (a) vue de collection : les lignes sont des objets (D185), édition par le service ontologique. (b) tableau local IronCalc : une formule lit, jamais n'écrit. | Proposé (L5). |
| P8 | Mesures | Valeur, unité, tolérance, opérateur. Une mesure publiée va seulement dans une série `*_manual`. | Proposé (L6). |
| P9 | Procédures et cycle de vie | Cycle brouillon → relecture → validée → obsolète. Procédure en étapes, avec action D183 proposée, jamais de commande device (D123, D128). | Proposé (L6). Le bon de travail GMAO est l'objet `work_order` (`gmao.md`). |
| P10 | Carte | Bloc `pnexMap`, live ou figé à une date, fond de carte de l'org. | Proposé (L4). |
| P11 | Médias, import, export | Import Markdown, export Markdown et PDF. Médias par la médiathèque (D21). Import `.docx`, `.csv`, `.xlsx`, `.geojson` par les extracteurs de `doc-search.md`. | Markdown et PDF codés. Le reste proposé (L4, L5). |
| P12 | Commentaires | Fils ancrés, résolus ou rouverts. | Codé. Notification des personnes mentionnées proposée. |
| P13 | Modèles et packs | Modèles fournis par les packs (D190), y compris par type d'objet (D340). | Codé. |
| P14 | Assistant IA | Lecture et rédaction par le service partagé avec l'UI. Jamais de validation, de signature ni d'action. | Lecture codée : `search_docs` trouve les pages, `read_note` en lit une. Rédaction proposée. Les routes `docs_*` sont exposées en MCP. |
| P15 | Sécurité | Liste blanche du schéma, viewer en lecture seule, débit borné, aucun HTML utilisateur (R11–R13). | Codé. |
| P16 | i18n et accessibilité | `t!` partout, palette `/`, raccourcis Markdown. | Codé. Rendu tablette pour les procédures proposé. |
| P17 | Recherche dans le texte | Les pages partagent `text_chunks` avec les documents (colonne `doc_id`). Une passe de fond relit les pages modifiées. | Codé. |
| P18 | Liens entre pages | Rétroliens et noms sans lien, avec leur contexte. Un clic crée le lien. La fiche d'un objet montre les 5 dernières pages qui le citent. | Codé. Au plus 200 pages lues par appel pour les noms sans lien. |
| P19 | Tableau simple | Nœuds `table`, `table_row`, `table_header`, `table_cell`, texte seulement, sans formule ni largeur de colonne. P7 reste la cible pour les données. | Codé. |
| P20 | Cases à cocher et encadrés | État `checked` d'un élément de liste et `callout` d'une citation : du texte de la page, pas un objet ni un bon de travail. | Codé. |
| P21 | Modifications non confirmées | Le navigateur les garde jusqu'à la réponse du serveur. | Codé (§3.2). |
| P22 | Une page n'a pas de manifeste YAML | Une page est un contenu écrit à plusieurs, pas un réglage (`api.md` D1353) : un `apply` écraserait le texte écrit depuis l'export. Sa forme texte est le Markdown : création, import, export et `/text`. Elle garde les mentions, les liens et la mise en forme (§6.4). Un contenu à livrer avec un pack est un modèle de page (P13). | Acté. |

Choix tranchés de la décision #21 :

- L1 et L2 sont une exception au gel de la 0.2.0. L3 et la suite viennent après.
- Le tableau local est admis : une formule lit, jamais n'écrit ni n'exécute de code (`ontology.md` §3).
- Pas de page privée. Toute page est visible de l'org, et les ACL suivent D188.
- Une mesure publiée écrit seulement dans une série `*_manual`, jamais dans une série de device.
- La signature d'une version est une trace d'identité (qui, quand, version figée). La signature cryptographique va aux profils de sécurité.
- Le nom dans l'UI est « Pages ». « Documents » reste l'onglet des fichiers indexés (`doc-search.md`).

## 6. Interfaces

### 6.1 Routes

Permissions : `docs:read` (viewer) et `docs:write` (member).

```
GET    /api/v1/docs                         ?search&label&limit&offset
POST   /api/v1/docs                         {title, template? | markdown?}
GET    /api/v1/docs/{id}                    titre et horodatages
PATCH  /api/v1/docs/{id}                    renommer
DELETE /api/v1/docs/{id}                    supprime journal, versions, commentaires, étiquettes
GET    /api/v1/docs/{id}/text               Markdown du contenu courant
GET    /api/v1/docs/{id}/mentions           objets cités, titre courant
GET    /api/v1/docs/{id}/backlinks          pages qui la citent, avec extraits
GET    /api/v1/ontology/objects/{id}/pages  pages qui citent un objet, avec extraits
GET    /api/v1/docs/{id}/unlinked-mentions  pages qui la nomment sans lien
POST   /api/v1/docs/{id}/unlinked-mentions  {page_id} pose les liens dans cette page
GET    /api/v1/docs/{id}/versions
POST   /api/v1/docs/{id}/versions           {label}
GET    /api/v1/docs/{id}/versions/{n}       état Yjs figé (base64)
POST   /api/v1/docs/{id}/versions/{n}/approve
GET    /api/v1/docs/{id}/versions/{n}/pdf
GET    /api/v1/docs/{id}/comments
POST   /api/v1/docs/{id}/comments
PATCH  /api/v1/docs/{id}/comments/{cid}
DELETE /api/v1/docs/{id}/comments/{cid}
POST   /api/v1/ontology/objects/{id}/pages  page depuis un modèle sur l'objet (D340)
POST   /api/v1/cases/{id}/pages             page dans un dossier (K8)
GET    /ws/doc/{id}?ticket=…                synchronisation et présence
```

### 6.2 Tables

| Table | Rôle |
|---|---|
| `docs` | une ligne par page, avec `snapshot`, `snapshot_seq` et `indexed_at` |
| `doc_updates` | journal des mises à jour Yjs après le snapshot |
| `doc_versions` | versions nommées, état figé, auteur, drapeau IA, approbation |
| `doc_version_exports` | PDF exportés d'une version |
| `doc_comments` | fils de commentaires ancrés |

Les passages de recherche sont dans `text_chunks.doc_id`, les liens dans `resource_edges` (relation `mentions`).

Migrations : `m20261011_000004_pages`, `m20261218_000239_page_links`.

### 6.3 Liste blanche du contenu

| Élément | Valeurs |
|---|---|
| Nœuds | `paragraph`, `heading`, `blockquote`, `horizontal_rule`, `code_block`, `hard_break`, `bullet_list`, `ordered_list`, `list_item` (`checked`), `live_block`, `table`, `table_row`, `table_header` et `table_cell` (`colspan`, `rowspan`), `mention` (`object`, `kind`, `label`). `blockquote` a un attribut `callout`. |
| Marques | `em`, `strong`, `code`, `link` (`href`, `title`), `strike`, `underline`, `highlight` |
| Bornes | titre 255 car., commentaire 4000 car., mise à jour 2 Mio, page 8 Mio, fusion de cellules 50 |

### 6.4 Forme Markdown

L'éditeur (`doc.js`) et le serveur (`pdf.rs`, `seed.rs`) lisent et écrivent la même forme.

| Élément | Markdown |
|---|---|
| Mention | `[Pompe P-12](/ontology/object/<id> "device")` : le titre du lien est la clé de type. Sans lui, c'est un lien ordinaire |
| Lien vers une page | `[la notice](/pages?id=<id>)` |
| Case à cocher, encadré | `- [x] fait`, `> [!WARNING]` |
| Bloc vivant | bloc de code `live-sql <titre>` ou `live-objects <titre>`, avec la requête dans le bloc. Une requête refusée reste un bloc de code |
| Barré, souligné, surligné | `~~texte~~`, `<u>texte</u>`, `<mark>texte</mark>` |

Les commentaires, les versions et la fusion de cellules n'ont pas de forme Markdown. Les identifiants sont ceux de l'org. Dans une autre org, une mention garde son texte mais s'affiche « introuvable ».

## 7. Reste à faire

Lots proposés, dans l'ordre :

| Lot | Contenu | Sortie vérifiable |
|---|---|---|
| L3 | Puces vivantes (état de l'objet dans la mention), blocs graphe et widget | une mention montre l'état du device |
| L4 | Médias par glisser-déposer, blocs image, vidéo, PDF et 360, bloc carte, import `.docx` et `.geojson`/`.gpx`/`.kml` | compte rendu d'incident complet dans PNeX |
| L5 | Vues de collection (tableau, kanban), tableau local IronCalc, fonctions `PNEX.*`, import `.csv`/`.xlsx`, promotion en type | relevé de recette de 40 capteurs avec écarts |
| L6 | Cycle de vie de page, relecture, bloc procédure, mesures avec tolérance, actions D183 | mesure hors tolérance bloquante sur tablette |
| L7 | Rédaction par l'assistant, modèles du pack Maintenance | pack livré avec ses 3 modèles |

Autres points ouverts :

- Historique continu avec rétention par org : la compaction efface aujourd'hui le journal.
- Hors ligne : une page s'ouvre seulement avec le réseau. Les modifications faites pendant une coupure survivent à la fermeture de l'onglet.
- Notification des personnes mentionnées dans un commentaire.
- Vérification multi-pods réelle et test de convergence sous coupures réseau.
- Hors V1 : mode suggestion et branches, ACL par page et lien public (suit D188), vues calendrier et Gantt des collections (étude GMAO), diagrammes dessinés dans la page, export `.docx` fidèle.
