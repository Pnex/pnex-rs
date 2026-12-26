# Fichiers bureautiques : éditer Excel, Word et PowerPoint dans PNeX (D1540–D1549)

| | |
|---|---|
| **Statut** | Proposé le 2026-12-26 (demande de Shan). Rien n'est codé. Shan a accepté le même jour le périmètre (D1540), le partage avec IronCalc (D1541), la V1 sans mode hors ligne (D1547), le menu Bureautique (D1548) et le report de l'édition PDF (D1549). |
| **Repose sur** | `media.md` §3.1 (D21, versions), `pages.md` (P7, P11), `security.md` (R1, R2, R11, R12, R20), `proposals.md` et `operational-platform.md` (D563), `iam.md` |
| **Mesures** | `docs/journal/office-editors-2026-12-26.md` |
| **Lots** | OF0–OF5 |

## 1. Résumé

Un membre ouvre un fichier `.xlsx`, `.docx` ou `.pptx` de la médiathèque et le modifie dans PNeX. Il n'installe aucun logiciel. Chaque enregistrement crée une version du média. PNeX n'écrit pas d'éditeur : il intègre trois éditeurs libres écrits en Rust et compilés en WASM. L'éditeur s'affiche dans l'app Dioxus, sur le web comme dans l'app native.

Hors périmètre : l'édition des PDF (D1549), l'édition à plusieurs en même temps, le travail hors ligne, l'exécution de macros, la fidélité parfaite à la suite Office. Les Pages restent l'outil d'écriture à plusieurs.

## 2. Concepts

| Terme | Définition |
|---|---|
| **Fichier bureautique** | Média de la médiathèque au format `.xlsx`, `.docx`, `.pptx` ou `.pdf`. Un PDF s'affiche sans édition. |
| **Document** | Fichier bureautique `.docx`. |
| **Tableau** | Média de type `table` : `.xlsx`, `.csv` ou `.ods`. À ne pas confondre avec une Table. |
| **Présentation** | Fichier bureautique `.pptx`. |
| **Bureautique** | Groupe de menu qui réunit les Pages et les listes de fichiers bureautiques. |
| **Éditeur** | Programme WASM qui affiche et modifie un fichier bureautique : GridCraft (Excel), WordCraft (Word), DeckCraft (PowerPoint). |
| **Page d'édition** | Petite page HTML de PNeX qui contient l'éditeur. Elle lit le fichier et l'enregistre. |
| **Pont** | Messages entre la page d'édition et l'éditeur : `ready`, `open`, `save`, `dirty`, `failed`. |
| **Session d'édition** | Droit temporaire d'un membre sur un seul média, vérifié par le serveur à chaque appel. |
| **Verrou d'édition** | Réservation d'un média par une session d'édition. Un seul rédacteur à la fois. |
| **Protocole interne** | Adresse `pnexoffice://` servie par l'app native elle-même, sans serveur HTTP. |

```mermaid
classDiagram
  class Media
  class Version
  class SessionEdition {
    membre
    version_lue
  }
  class VerrouEdition
  class PageEdition
  class Editeur
  Media "1" --> "*" Version
  Media "1" --> "0..1" VerrouEdition
  SessionEdition "1" --> "0..1" VerrouEdition : tient
  SessionEdition "*" --> "1" Media
  PageEdition "1" --> "1" SessionEdition
  PageEdition "1" --> "1" Editeur : pont
```

## 3. Fonctionnement

### 3.1 Menu Bureautique et stockage (D1548, D1544)

```mermaid
---
config:
  layout: elk
---
flowchart LR
  subgraph menu[Menu Bureautique]
    pages[Pages]
    docs[Documents]
    tab[Tableaux]
    pres[Présentations]
    pdf[PDF]
  end
  bib[Menu Médias : Bibliothèque] --> med
  docs --> med[Médiathèque]
  tab --> med
  pres --> med
  pdf --> med
  med -->|octets de chaque version| s3[(Stockage S3)]
  med -->|nom, versions, étiquettes| pg[(PostgreSQL)]
  pages -->|contenu Yjs| pg
```

Les listes Documents, Tableaux, Présentations et PDF sont des vues filtrées de la médiathèque, par format. Un fichier y est le même média que dans la Bibliothèque : même identifiant, mêmes versions, mêmes étiquettes, mêmes droits. Une liste n'a ni table ni stockage propres. Le bouton « Nouveau » d'une liste crée un média à partir d'un fichier vide.

Une Page n'est pas un média. Son contenu s'édite à plusieurs et reste dans PostgreSQL (`pages.md` §3.3). Le menu la montre à côté des fichiers, et son URL ne change pas.

### 3.2 Intégration dans l'app Dioxus

```mermaid
---
config:
  layout: elk
---
flowchart LR
  web[App web] -->|iframe isolée, https| ps[Page d'édition du serveur]
  desk[App native de bureau] -->|iframe isolée, pnexoffice| pl[Page d'édition de l'app]
  mob[App Android] -->|navigateur du système| ps
  ps --> ed[Éditeur WASM]
  pl --> ed
  ps -->|session d'édition| api[API PNeX]
  pl -->|client Rust de l'app| api
  api --> med[Médiathèque]
```

La page Dioxus garde le menu, le titre, l'état d'enregistrement et le tiroir des versions. Une iframe affiche l'éditeur dans le reste de l'écran. Le même code Dioxus sert le web et le bureau : seule l'adresse de l'iframe change.

Dans l'app native, `dioxus-desktop` refuse une iframe `http(s)` sous Linux et ouvre l'adresse dans le navigateur du système. Il accepte un autre protocole. L'app déclare donc `pnexoffice://` avec `Config::with_custom_protocol`. Son code Rust sert l'éditeur, lit le média et envoie la nouvelle version avec la session du membre. L'app garde l'éditeur sur le disque après le premier chargement.

Sur Android, l'éditeur s'ouvre dans le navigateur du système. Les éditeurs visent un grand écran, et le protocole interne y prend une adresse `http` que Dioxus refuse.

Aucun service nouveau n'est à déployer. Le backend actuel sert les fichiers statiques des éditeurs, livrés dans son image. L'éditeur s'exécute sur l'appareil du membre. Le verrou emploie le Valkey actuel et les octets vont dans le stockage S3 actuel.

### 3.3 Ouvrir et enregistrer

```mermaid
sequenceDiagram
  participant U as Membre
  participant P as Page d'édition
  participant E as Éditeur
  participant S as Serveur
  U->>S: ouvrir le média
  S->>S: média de l'org ? media:write ? verrou libre ?
  S-->>P: session d'édition, version lue
  P->>S: octets de la version lue
  E->>P: ready
  P->>E: open (nom, octets)
  U->>E: modifie, puis Ctrl+S
  E->>P: save (nom, octets)
  P->>S: nouvelle version, version attendue
  alt version attendue = version courante
    S-->>P: version n+1
  else une autre version existe
    S-->>P: 409, enregistrer comme nouveau média
  end
```

L'éditeur se croit enregistré dès qu'il a donné les octets à la page. La page Dioxus est donc la seule à dire « Enregistré », après la réponse du serveur. Si l'envoi échoue, elle garde les octets en mémoire et propose de réessayer ou de télécharger le fichier.

« Enregistrer sous » crée un nouveau média. Un export PDF depuis Excel ou Word crée aussi un nouveau média.

### 3.4 Verrou d'édition

```mermaid
stateDiagram-v2
  [*] --> Libre
  Libre --> Tenu : ouverture en écriture
  Tenu --> Tenu : battement
  Tenu --> Libre : fermeture ou expiration
  Tenu --> Libre : un admin le libère
```

Si le verrou est tenu, un autre membre ouvre le fichier en lecture et voit le nom du rédacteur. Le verrou vit dans Valkey avec une expiration. Il évite un conflit, mais il ne protège pas les données. La protection est la version attendue (§3.3).

### 3.5 Agents, flows et assistant

Un agent qui modifie un fichier bureautique dépose une proposition (D563). La personne voit la version proposée avant de l'accepter. Les moteurs des éditeurs ont une CLI et un serveur MCP utilisables sans écran. Le lot OF5 les appelle dans le worker actuel, isolés comme tout processus enfant (R10).

## 4. Exigences

1. Un enregistrement doit créer une version du média. Il ne doit jamais remplacer les octets d'une version existante.
2. Le serveur doit refuser un enregistrement si la version attendue n'est plus la version courante (409).
3. Le serveur doit prendre l'org dans le principal et vérifier `media:write` à l'ouverture et à chaque enregistrement (R1, R2).
4. Une session d'édition doit donner accès à un seul média et expirer.
5. L'iframe doit avoir `sandbox="allow-scripts"`, sans `allow-same-origin`. L'éditeur ne doit pas pouvoir lire les jetons de l'app.
6. La page d'édition doit porter une politique CSP qui interdit tout appel hors de PNeX.
7. PNeX doit servir lui-même les éditeurs, en version épinglée par sha256. Aucun chargement depuis un site tiers.
8. L'app web doit charger un éditeur à la première ouverture seulement, compressé, avec un cache immuable.
9. L'app doit prévenir avant de quitter une page qui a des modifications non enregistrées.
10. La médiathèque doit accepter `.pptx`, détecté par son contenu.
11. Un fichier avec des macros doit s'ouvrir sans les exécuter.
12. L'interface de PNeX autour de l'éditeur doit passer par `t!`. L'éditeur doit s'ouvrir dans la langue du membre.
13. L'app doit afficher un message clair si l'appareil n'a ni WebGPU ni WebGL2, et proposer le téléchargement.
14. Un fichier créé ou modifié depuis le menu Bureautique doit apparaître dans la Bibliothèque, sans copie.

## 5. Décisions

| Dn | Titre | Décidé | État |
|---|---|---|---|
| D1540 | Un domaine à part des Pages | Les fichiers bureautiques s'éditent comme fichiers. Les Pages gardent leur périmètre, sans parité avec Word ou Excel. | Accepté |
| D1541 | Deux tableurs, deux usages | IronCalc sert le tableau local d'une Page (P7). GridCraft sert les fichiers `.xlsx`. | Accepté |
| D1542 | Intégrer, ne pas réécrire | PNeX prend les versions web publiées des éditeurs (MIT ou Apache-2.0). Il ne lie pas leurs crates et ne les refait pas en Dioxus. | Proposé |
| D1543 | Une page d'édition, deux adresses | La même page sert le web (`https`) et l'app native (`pnexoffice://`). Une iframe isolée la contient. | Proposé |
| D1544 | La médiathèque est le seul stockage | Un enregistrement = une version (D21). Pas de table de documents bureautiques. | Proposé |
| D1545 | Un rédacteur à la fois | Verrou d'édition, plus version attendue à l'enregistrement. | Proposé |
| D1546 | Un agent propose | Une modification par une machine suit D563, avec le mode `human` par défaut. | Proposé |
| D1547 | Pas de hors ligne en V1 | L'app native demande une connexion au serveur. | Accepté |
| D1548 | Menu Bureautique | Un groupe de menu réunit Pages, Documents, Tableaux, Présentations et PDF, en listes. « Pages » quitte le groupe Connaissance. | Accepté |
| D1549 | Pas d'édition PDF pour le moment | La visionneuse actuelle affiche les PDF. Le choix d'un outil d'édition se fera plus tard, sans se limiter à PdfCraft. | Accepté |

Le code de `artcraft-services` ne doit pas être repris : sa licence interdit la vente et les produits concurrents.

## 6. Interfaces

Formes proposées, à figer au lot OF1 selon `api.md` :

```
POST   /api/v1/media/{id}/edit-session            ouvre, prend le verrou → jeton, version lue, éditeur
PUT    /api/v1/media/{id}/edit-session            battement
DELETE /api/v1/media/{id}/edit-session            ferme, rend le verrou
POST   /api/v1/media/{id}/versions?expected_version=n   route existante, paramètre nouveau
GET    /office/{éditeur}/{version}/…              fichiers statiques de l'éditeur
```

Permissions : `media:read` pour lire, `media:write` pour éditer. Aucune permission nouvelle.

| Éditeur | Formats | Version mesurée | Taille compressée |
|---|---|---|---|
| GridCraft | `.xlsx`, `.csv` (`.ods` en lecture seule : l'import perd les formules) | 0.20.0 | 14 Mo |
| WordCraft | `.docx` | 0.22.0 | 46 Mo |
| DeckCraft | `.pptx` | 0.21.0 | 26 Mo |

## 7. Reste à faire

| Lot | Contenu | Sortie vérifiable |
|---|---|---|
| OF0 | Banc de fidélité sur 10 à 20 vrais fichiers fournis par Shan | un tableau des pertes par fichier, puis la décision de continuer ou non |
| OF1 | Menu Bureautique et ses listes. Excel sur le web : session d'édition, verrou, version attendue, page d'édition | un `.xlsx` modifié par un membre, un second membre en lecture, un conflit refusé |
| OF2 | App native Linux et Windows : protocole interne et cache | le même essai dans l'app de bureau |
| OF3 | Word | un `.docx` avec suivi des modifications fait l'aller-retour |
| OF4 | PowerPoint, avec `.pptx` dans la médiathèque | une présentation enregistrée |
| OF5 | Agents : moteurs sans écran, proposition avec aperçu | un agent propose une version, une personne l'accepte |

Risques :

- **Maturité.** Les éditeurs sont en alpha. Leurs auteurs les disent prêts à 50–60 % pour un vrai travail. OF0 passe avant tout code.
- **Rythme.** Les dépôts changent chaque jour. PNeX épingle une version et la monte après un nouveau passage du banc OF0.
- **Polices.** Une police absente est remplacée, et la mise en page peut changer.

Question pour Shan : les éditeurs montrent leur marque, avec un bouton Discord dans WordCraft. PNeX les livre-t-il tels quels, ou compile-t-il sa propre version ?

À faire au lot OF1, dans le même commit que le menu : ajouter Bureautique, Document, Tableau et Présentation au lexique (`design-system.md` §7), à sa garde et au tableau du menu (§5). « Tableau » est le mot actuel du type de média `table`. Shan le garde (2026-12-26).

Non vérifié : fichiers complexes, `.pptx` en aller-retour, app Windows, Android, accessibilité, CSP de l'exigence 6.
