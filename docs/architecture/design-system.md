# Système de design de l'UI

## Résumé

Ce document fixe l'identité visuelle, les primitives et le vocabulaire de l'interface PNeX. Il s'adresse à toute personne qui écrit un écran du front Dioxus. Le code porte les règles (`style/tailwind.css`, `components/ui.rs`, socle `components/crud/`). Trois gardes bloquent la dérive : `design_guard.rs`, `lexicon_guard.rs` et le formatage gardé du `rsx!` (§9). Le design system « PNeX » de claude.ai est une copie générée de ces fichiers. Toute maquette, tout deck et tout croquis part de lui (§10). Le document couvre aussi la coquille d'éditeur (§8) et l'affichage sur téléphone (§4, règle 11).

## 1. Concepts : un poste d'instrumentation pour les données

PNeX suit le principe ISA-101 des IHM haute performance. Le fond est calme et neutre. La couleur porte seulement une information.

- **Signal** (cyan, le point du logo) : ce qui est interactif, sélectionné ou vivant (lien, focus, sélection, donnée qui bouge).
- **Repère** (croix vermillon, le X du logo) : l'endroit où l'utilisateur est dans la navigation. Il ne sert à rien d'autre.
- **Encre** : l'action principale d'un écran. Un écran a un seul bouton plein.
- **État** : normal, inactif, alerte ou alarme. Une forme (rond, losange, triangle) double la couleur, pour une lecture sans vision des couleurs.
- **Socle** : les composants partagés d'une liste CRUD (`ListLayout`, `FilterBar`, `ListStates`, `DataTable`, `ListPager`, `FormDialog`).
- **Coquille d'éditeur** : `EditorShell`, le chrome commun des éditeurs plein écran (§8).

```mermaid
---
config:
  layout: elk
---
flowchart LR
  tokens["Jetons<br/>tailwind.css"] --> prim["Primitives<br/>ui.rs"]
  prim --> socle["Socle CRUD"]
  prim --> shell["EditorShell"]
  socle --> page["Page"]
  shell --> page
  ftl["Fichiers .ftl"] --> page
  dg["design_guard"] -. refuse .-> page
  lg["lexicon_guard"] -. refuse .-> ftl
  fmt["rsx_fmt.py"] -. formate .-> page
```

## 2. Jetons (`style/tailwind.css`, bloc `@theme`)

| Jeton | Clair | Rôle |
|---|---|---|
| `ink` | `#16212b` | texte, bouton principal |
| `slate` | `#4c5966` | texte secondaire, aides |
| `line` / `line-strong` | `#d5dbe1` / `#c3cbd3` | bordures, séparateurs / champs |
| `ground` | `#eef1f4` | fond de l'application |
| `rail` | `#e4e9ee` | barre latérale |
| `surface` | `#ffffff` | surfaces de travail |
| `signal` / `signal-soft` | `#0e7c9c` / `#e3f2f6` | interactif, sélection |
| `mark` | `#e5482d` | repère de navigation |
| `ok` / `idle` / `warn` / `alarm` | `#2b7a4b` / `#8793a0` / `#c77700` / `#b42318` | états |
| `cat-1` … `cat-8` | `#0e7c9c` … `#6b7f1e` | catégories (locuteurs, personnes, types de broche, teintes de propriété) ; jamais un état |

- **Gris** : l'échelle `gray-*` de Tailwind est réaccordée sur le gris acier. Les classes existantes suivent l'identité sans réécriture.
- **Cyan** : le signal a son échelle `signal-50` … `signal-950`. `design_guard` refuse toute classe `blue-*`.
- **Typographie** : IBM Plex Sans (400/500/600) et IBM Plex Mono (400/500). Un sous-ensemble latin est embarqué en data URI dans `style/fonts.css`, pour un rendu identique sur web, desktop et APK hors ligne. Le mono sert seulement au code, aux clés et aux identifiants.
- **Licence des polices** : SIL OFL 1.1 (`style/fonts-OFL.txt`). C'est l'exception à la règle MIT/BSD/Apache, propre aux polices. L'OFL est permissive et non contaminante.
- **Tailles** : 12 / 14 / 16 / 18 / 20 / 24 / 30 px (`text-xs` … `text-3xl`). `design_guard` refuse une taille arbitraire (`text-[11px]`), un libellé en majuscules et un espacement de lettres.
- **Catégories** : une seule palette de 8 jetons `cat-*`. Une couleur dessinée en SVG ou en style s'écrit `var(--color-cat-n, #hex)`. Un état prend `ok`, `warn`, `idle` ou `alarm`, jamais une couleur de catégorie. Les cadres de détection dessinés sur une photo gardent leur propre palette : la photo ne suit pas le thème.
- **Rayons** : 6 px (`rounded-md`) pour tout ce qui n'est pas une surface (contrôle, étiquette, badge, puce de code). 8 px (`rounded-lg`) pour une surface et une modale, 12 px (`rounded-xl`) pour la feuille du bas sur téléphone. Une marque de moins de 12 px (pastille de légende, tic) prend `rounded-sm`. `design_guard` refuse `rounded` nu. La pastille ronde (`rounded-full`) sert aux états, aux avatars, aux interrupteurs et au bouton flottant.

## 3. Mode sombre

```mermaid
sequenceDiagram
  participant P as Profil
  participant T as state::theme
  participant H as html
  participant C as dark.css
  P->>T: Clair / Sombre / Automatique
  T->>T: mémorise pnex.theme
  T->>H: data-theme (auto suit le système)
  H->>C: :root[data-theme="dark"]
  C-->>H: variables redéfinies
```

`style/dark.css` redéfinit les variables. Les échelles de Tailwind sont miroitées (50 ↔ 950) : une teinte `-50` reste la plus discrète. Le gris acier passe en gris de nuit, le cyan s'éclaircit et `white` devient la surface sombre. La clé `pnex.theme` évite un flash au démarrage. La variante `dark:` suit l'attribut `data-theme` (`@custom-variant`). Toutes les pages suivent sans modification.

Deux cas ne suivent pas le miroir :
- **Scène de média** (vidéo, image, caméra, vue 3D) : son contenu ne suit pas le thème. Elle prend `scene bg-black`. Dans `.scene`, `white` et les gris gardent leurs valeurs de jour : le texte posé sur le média (`text-white`, `text-gray-300`) reste clair.
- **Fond inversé** (bouton ou pastille sombre en clair, console) : il prend `bg-ink`, qui s'inverse avec le thème.

`design_guard` refuse `bg-gray-900`, qui devient clair en sombre, et un `bg-black` plein sans `scene`.

## 4. Primitives (`crates/pnex-frontend/src/components/ui.rs`)

| Primitive | Usage |
|---|---|
| `BTN_PRIMARY` / `_SM` | action principale (encre) ; variante compacte pour barres d'outils et lignes |
| `BTN_SECONDARY` / `_SM` | annuler, exporter, actions secondaires |
| `BTN_GHOST` | action discrète dans une ligne |
| `BTN_DANGER` | suppression avant confirmation |
| `BTN_DANGER_SOLID` | suppression confirmée (dans la modale de confirmation seulement) |
| `INPUT`, `FIELD_LABEL`, `FIELD_HELP`, `FIELD_ERROR` | champs de formulaire, libellé en casse de phrase |
| `PANEL` | surface plate à filet (pas d'ombre) |
| `TAB_BAR`, `TAB`, `TAB_ACTIVE` | onglets soulignés (filet cyan sur l'onglet ouvert), `role="tablist"` / `tab` + `aria-selected` ; un onglet est une vue, jamais une action |
| `LabelTag` | étiquette D42 en forme « clé \| valeur » |
| `StateMark` | état ISA-101 (forme + couleur + texte) |

Le socle CRUD et les modales consomment ces primitives. Une page qui compose le socle hérite de l'identité.

- **Modale** : titre de 20 px, pied sur fond `gray-50`. Le bouton de validation porte le nom de l'action (« Créer », « Ajouter », « Enregistrer » en édition). Sur téléphone, la modale est une feuille qui monte du bas.
- **Page vide** : une seule forme (cadre pointillé, ce qui manque, à quoi ça sert). Le message distingue « rien dans l'org » de « rien ne correspond aux filtres ».
- **Étiquettes** : la saisie et les filtres proposent les noms et valeurs déjà utilisés dans l'org (`<datalist>` natif). Sur une fiche, le type et les propriétés d'ontologie passent avant les étiquettes (D218).

### Mouvement

Le mouvement répond seulement à un geste de l'utilisateur. Il n'apparaît jamais sur un geste répété cent fois par jour.

```mermaid
---
config:
  layout: elk
---
flowchart TD
  q1{"Geste de<br/>l'utilisateur ?"} -- non --> no["Pas d'animation"]
  q1 -- oui --> q2{"Clavier, répété<br/>ou sélection ?"}
  q2 -- oui --> no
  q2 -- non --> q3{"Travail en cours ?"}
  q3 -- oui --> beat["Battement d'opacité"]
  q3 -- non --> yes["Entrée ≤ 300 ms<br/>transform + opacity"]
```

| Cas | Traitement |
|---|---|
| Animé | entrée des modales et de la confirmation (fondu + `scale(0.96)` 250 ms, feuille du bas sous `sm` 300 ms) ; tiroirs mobiles (glissement 300 ms) ; toasts (entrée et sortie par le bord droit) ; appui des boutons (`scale(0.97)` 150 ms) ; panneaux droits ouverts par un bouton (`.pnex-drawer-in-right`) ; menus de barre d'outils (`.pnex-pop-in` 150 ms, `-up` pour le sélecteur d'org) ; `+` qui tourne en × ; coche de flash réussi (`.pnex-success-in`) ; morph de l'explorateur de dossier (400 ms) |
| En cours | battement `pnex-beat` (points de l'assistant, `.pnex-live-dot`), jamais un texte qui clignote ; spinner de liste `.pnex-spinner-delayed` invisible pendant 250 ms |
| Jamais animé | recherche globale, raccourcis clavier, navigation entre pages, repli du rail, valeurs live, graphiques, lignes de tables, accordéons d'inspecteur, panneaux ouverts par une sélection, onglets, filtres, pager |

- **Ingrédients** : courbes `--ease-out-ui` et `--ease-drawer` du `@theme`, classes `.pnex-*-in` de `tailwind.css` (`@starting-style`, sans JS). Seuls `transform` et `opacity` bougent, jamais `transition-all`.
- **Mouvement réduit** : `prefers-reduced-motion` garde les fondus et retire les déplacements.
- **Sortie** : Dioxus démonte tout de suite, donc les sorties ne sont pas animées. Seul le toast reste monté 200 ms (`.pnex-toast-leaving`).

### Chargement : la gerbe

```mermaid
sequenceDiagram
  participant A as api::client
  participant U as state::ui::IN_FLIGHT
  participant G as Gerbe du logo
  A->>U: requête +1
  U->>G: compteur > 0 pendant 250 ms
  G->>G: 7 faisceaux coulent
  A->>U: réponse −1
  U->>G: compteur = 0, arrêt
```

La gerbe (`components/gerbe.rs`) est la seule marque de chargement. C'est une miniature de la gerbe de faisceaux du login (SVG + CSS). Elle est immobile sous `prefers-reduced-motion` et prend `inherit` sur fond sombre ou dans un bouton plein. Au-delà de 32 px, elle apparaît après 250 ms. Derrière le logo de la barre latérale, la vraie gerbe du login (`assets/tron-gerbe.js`, attribut `data-pnex-gerbe`) coule à couleur atténuée (`--gerbe-glow` 0,38 en clair, 0,65 en sombre). La barre repliée montre la petite gerbe. Garde : `design_guard` (`no_hand_made_spinner`).

### Téléphone

Le socle tient sur un écran de 392 px de large sans changer le rendu desktop. Les variantes `sm:` et `md:` retombent sur le rendu desktop.

| Composant | Sous le point de rupture |
|---|---|
| `DataTable` | défile en largeur (`overflow-x-auto`) ; `Column::secondary()` masque la colonne sous `md` ; `Column::actions()` colle la colonne à droite sous `md` |
| Table maison | `ACTIONS_TH_CLASS` / `ACTIONS_TD_CLASS` (`crud/table.rs`) collent ses actions de la même façon |
| `.th` / `.td` | `px-3 py-2` sous `md`, en-tête sans retour à la ligne |
| `ListLayout` | `p-4 pb-24`, titre `text-2xl` sous `md` |
| `FilterBar` | recherche seule sur la première ligne sous `sm`, sélecteurs sur les lignes suivantes (8rem au moins) ; même classe `FILTER_BAR_CLASS` pour le slot `filters` |
| `Modal` | jamais plus haute que l'écran ; le corps défile, `MODAL_FOOTER` épingle les actions |
| `EditorShell` | barre sur deux lignes sous `sm` ; `#id` et version masqués ; actions secondaires en icône seule |
| En-tête de l'app | masqué tant qu'un éditeur est monté (`state::ui::EDITORS_OPEN`) ; l'éditeur prend `100dvh` |

## 5. Navigation par tâche

Le menu regroupe les pages par tâche. Les URL ne dépendent pas des groupes.

| Groupe | Entrées |
|---|---|
| (tête) | Accueil |
| Opérer | Applications, Tableaux de bord, Graphiques, Carte, Dossiers d'enquête, Calendrier, Pièces détachées, Mélanges fluides, Scanner, Étiquettes QR |
| Connaissance | Pages, Ontologie, Kits, Branches, À valider, Décisions de marché, Sites |
| Médias | Bibliothèque, Caméras, Flux, Empreintes vocales, Vision Lab, Studio de visites, Annotations |
| Sources | Appareils, Catalogue d'appareils, Firmware custom, Référentiels, Extensions navigateur, Sites collectés, Pipelines, Carnets, Terminaux MT5, Outposts, Boîtes mail |
| IA | Agents, Outillage, Prompts, Compétences, Modèles, Événements |
| Automatisation | Processus, Scénarios, Flows, Fonctions, Requêtes nommées, Contrôles, Notifications, Règles, Règles de détection |
| Réglages (sous un filet) | Organisations, Accès, Secrets, Système, Statut plateforme (admin) |
| Pied de barre | Assistant IA, sélecteur d'org, identité (ouvre le profil), rail, déconnexion |

Une entrée gardée par un droit n'apparaît pas sans ce droit (`state::access::can`). Une entrée sans route n'apparaît pas dans le menu. Le drawer mobile porte aussi la recherche globale (D69). Il se ferme quand l'utilisateur ouvre un résultat.

### Rail d'icônes

```mermaid
stateDiagram-v2
  [*] --> Restaure: montage du shell
  Restaure --> Large: pnex.sidebar_rail = false
  Restaure --> Rail: pnex.sidebar_rail = true
  Large --> Rail: toggle du pied
  Rail --> Large: toggle du pied
  Rail --> Large: clic sur un groupe
```

`state::ui::RAIL` est un `GlobalSignal<bool>` persisté dans `pnex.sidebar_rail`. La barre passe de `lg:w-64` à `lg:w-16`, le contenu de `lg:pl-64` à `lg:pl-16`. Les classes sont littérales et complètes, choisies par un `match`, car Tailwind scanne le source. En rail, la barre montre les icônes seules avec une infobulle `title`. Un clic sur un groupe rouvre la barre sur ce groupe : le rail ne rend jamais les enfants. Le drawer mobile ne change pas.

## 6. Règles pour une nouvelle page

Ces règles sont des exigences. Une revue refuse une page qui en viole une.

1. Une page doit composer le socle (`ListLayout`, `ListStates`, `DataTable`, `FormDialog`). Elle n'écrit jamais son en-tête ni son état vide à la main.
2. Boutons et champs doivent venir des constantes de `ui.rs`. Une page ajoute seulement des classes de mise en page (`w-*`, `flex-1`, marges). Pour battre le `w-full` d'`INPUT`, une largeur prend le suffixe `!` (`w-32!`).
3. Les couleurs doivent venir des jetons. Une couleur vive dit un état.
4. Une page doit être vérifiée en clair et en sombre, en desktop et à 390 px.
5. Un texte secondaire doit être en `text-gray-500` au plus clair. `gray-400` échoue au contraste dans les deux thèmes : il reste pour les placeholders et les états désactivés.
6. Une couleur de canevas SVG (nœud, grille, câble) doit s'écrire `var(--color-…, #hex)`, pour que le mode sombre l'inverse. Une couleur choisie par l'utilisateur reste telle quelle.
7. Un écran a un seul bouton plein. Dans un éditeur, c'est « Enregistrer » tant qu'il y a des modifications, puis l'action suivante (« Déployer »).
8. **Toutes les listes CRUD se ressemblent.** Une page qui liste des entités compose `ListLayout` + `FilterBar` + `ListStates` + `DataTable` + `ListPager`. Références : `pages/devices.rs`, `pages/ontology/mod.rs`, `pages/cases/mod.rs`. Le diagramme ci-dessous montre la composition.
   - Une liste n'utilise jamais de tuiles ni de cartes. Une vignette (média, caméra) se met dans une colonne du tableau.
   - La pagination est toujours présente : requête `limit`/`offset` de `PAGE_SIZE`, `count` total renvoyé par l'API. Une liste chargée en entier (`api::client::request_all`) est paginée côté client par `crud::pager::page_slice`. Un `limit` ne dépasse jamais 100, car le serveur tronque sans le dire (O64).
   - La barre de filtres suit cet ordre : sélecteurs propres à la page, `SearchInput` (« Rechercher par nom… »), `LabelFilterInput`. Garde : `design_guard` (`list_filter_bars_are_complete`).
   - Les actions (importer, exporter) vont dans le slot `actions` de l'en-tête, jamais dans la barre de filtres.
   - Les onglets vont dans le slot `tabs`, jamais dans `filters` ni dans le corps.
   - Le bouton Rafraîchir a une seule place : `ListLayout { on_refresh }`, dernier bouton de l'en-tête. Le contrôle de cadence automatique (accueil, vue d'un tableau de bord) est la seule exception.
   - La création passe par le bouton « Ajouter » et un `FormDialog`, jamais par un formulaire en ligne. Le bouton reste visible pour qui peut écrire. Si plusieurs types sont créables, il ouvre d'abord « Que voulez-vous créer ? ». Si rien n'est créable, ce sélecteur dit quoi faire (installer un pack…).
   - **Liste de choix longue** : un `select` de plus de 12 options ouvre un champ de recherche, qui montre 8 résultats. `js/select_search.js` le fait pour tous les `select` de l'application. Une page n'écrit aucun code pour cela. Une liste de cases à cocher utilise `ListFilter` (`components/select_search.rs`). Le choix d'un objet de l'ontologie passe par `ObjectField`, qui cherche sur le serveur.
   - Réglages, fiche détail, éditeur, rendu d'un tableau de bord et calendrier ne sont pas des listes CRUD.
9. **Tout ce qui se lit dans le temps a le même lecteur.** Audio, vidéo, enregistrement de caméra, replay d'un flux et frise d'un dossier passent par `components/transport.rs`. Ce module fournit `PlayButton`, `Clock` (heure en mono), `ScrubBar` (plages, repères en losange, curseur `signal`) et `SpeedPicker` (`×N`), dans une barre `BAR`. Un fichier audio ou vidéo passe par `MediaPlayer`, jamais par `controls: true`. Références : `pages/cameras/player.rs`, `pages/cases/workspace/timeline.rs`.
   - **Frise à couloirs** : ce qui a plusieurs pistes dans le temps (événements, détections, acteurs, images d'une vidéo) passe par `components/timeline` (`Timeline` + `Lane` + `Item`). L'axe `TimeBase` est l'heure murale, le temps du média ou le rang. Jamais une liste « 00 s / 03 s » ni une frise faite main. Références : `pages/cases/workspace/timeline.rs`, `pages/lab/timeline.rs`.
10. **Tout se fait aussi au doigt.** Chaque geste a un équivalent tactile visible.
    - Le clavier accélère, il n'est jamais le seul chemin. Un champ validé par Entrée a son bouton (référence : `ClassAdd` dans `pages/lab/workspace.rs`). Une bulle fermée par Échap a sa croix.
    - Une action révélée au survol (`hover:`) reste visible sous `lg`, ou s'atteint par un appui.
    - Une cible touchée en travaillant mesure au moins 36 px (`h-9`) : palette, outils d'un éditeur, navigation d'images.
    - Un glisser passe par les événements `pointer*`, jamais par `mouse*` seuls.
11. **Rien hors d'atteinte sur téléphone.** À 392 px, la page ne défile jamais en largeur. Une action de ligne et les actions d'un éditeur restent à l'écran (§4 « Téléphone »). Garde : `e2e/tests-android/layout.spec.ts` (sonde `e2e/src/mobile-layout.ts`) parcourt toutes les routes dans les deux langues.

```mermaid
---
config:
  layout: elk
---
flowchart TD
  LL["ListLayout"] --> head["En-tête : titre,<br/>Ajouter, actions, Rafraîchir"]
  LL --> tabs["Slot tabs"]
  LL --> FB["FilterBar : sélecteurs,<br/>SearchInput, LabelFilterInput"]
  LL --> LS["ListStates"]
  LS --> DT["DataTable"]
  DT --> LP["ListPager"]
  head --> FD["FormDialog"]
```

## 7. Lexique et décisions D218–D224

Chaque concept a un seul nom dans chaque langue, un seul composant et une seule place. Les décisions D218–D224 priment sur les règles plus anciennes qui les contredisent.

### Lexique (une notion = un mot)

| Notion | FR | EN | N'est pas |
|---|---|---|---|
| Nombre, somme ou répartition calculés sur des objets (D579) | Calcul sur des objets | Calculation on objects | — |
| Document YAML qui dit quelles lignes lire et comment les dessiner (viz.md D1179) | Graphique | Chart | pas « diagramme », « plot » ni « visualisation » |
| Événement commercial avec un coût, où l'on rencontre des prospects (Q-AG1) | Salon | Trade show | — |
| Liste des pièces d'un modèle d'appareil, bornée par série, date et variante (parts-docs.md D960) | Nomenclature | Parts list | pas « BOM » ni « bill of materials » |
| Écriture d'une pièce chez un fabricant ou un distributeur, gardée normalisée (D961) | Référence de pièce | Part reference | pas le numéro interne de l'org (« Référence interne ») |
| Ce qu'une chose utilise et ce qui l'utilise, dans un onglet de sa fiche (D1565) | Références | References | pas « rétroliens » ni « dépendances » ; « Référence de pièce » est autre chose |
| Dossier de manifestes YAML qu'une autre org installe (hub.md D1514) | Kit | Kit | pas « modèle de kit », « template » ni « paquet » |
| Dépôt Git de kits qu'une org lit à côté du hub (hub.md D1588) | Tap | Tap | pas « source de kits » ni « catalogue tiers » |
| Dépôt Git des kits, réglé par la plateforme (hub.md D1520) | Hub des kits | Hub of kits | pas « marketplace » ni « boutique » |
| Nom du produit (audit 2026-12-08, A7) | PNeX | PNeX | pas « PneX », « PNEX » ni « Pnex » en prose ; les identifiants gardent `pnex`, `PNEX_` |
| Objet physique qui mesure ou agit, relié à PNeX (carte, caméra, agent edge) | Appareil | Device | pas « device » en français ; les routes et le code gardent `device` |
| Service qui garde les mesures et l'historique (télémétrie, événements) | Service de mesures | Metrics service | pas le nom du produit, sauf sur les pages d'admin plateforme |
| Service qui authentifie les membres | Serveur de connexion | Sign-in server | pas le nom du produit, sauf sur les pages d'admin plateforme |
| Mémoire des dernières valeurs, lue par les flows et les tableaux de bord live | Cache live | Live cache | pas le nom du produit, sauf sur les pages d'admin plateforme |
| CPU, mémoire, jetons et coût d'un flow ou d'un fournisseur LLM sur une fenêtre (D1100, D1110) | Consommation | Consumption | pas « conso », ni « usage » en anglais |
| Donnée portée par un message de flow (`msg.payload`) | Payload | Payload | terme technique des flows, défini dans l'aide de l'éditeur ; pas « charge utile » |
| Classement libre d'un objet, pour filtrer et chercher (D42) | Étiquettes | Labels | ni une propriété d'ontologie, ni une annotation |
| Fait métier typé d'un objet | Propriété | Property | une étiquette |
| Règle qui dit ce que deviennent les valeurs enregistrées quand un type change (ontology-evolution.md D1437) | Conversion | Conversion | pas « migration » |
| Ce qu'un changement de type fait aux valeurs et aux éléments qui en dépendent, lu avant de l'appliquer (ontology-evolution.md D1510) | Effet du changement | Effect of the change | pas « plan » dans l'interface, déjà pris par le plan de maintenance |
| Choix de l'org qui refuse tout changement cassant d'un type (ontology-evolution.md D1510) | Verrouiller, Déverrouiller | Lock, Unlock | pas « geler » ni « figer » |
| Relation typée entre deux objets | Lien | Link | une étiquette |
| Jugement qui dit que deux objets sont une seule chose réelle (ontology-identity.md D1402) | Même entité | Same entity | pas « fusion » ni « doublon » : rien n'est fusionné |
| Ce que deux fiches partagent, ou ce qui les oppose, dans un rapprochement (ontology-identity.md D1405) | Indice | Clue | pas « règle » ni « critère » : un indice ne prouve rien |
| Carte d'une société : son groupe, ses fournisseurs, ses clients, qui elle affronte (business-relations.md D1263) | Écosystème | Ecosystem | pas la carte géographique |
| Consultation ouverte par un acheteur, publique ou privée | Appel d'offres | Tender | pas « marché » ni « consultation » seuls |
| Conflit entre des parties, devant un juge ou non | Litige | Dispute | — |
| Ce qui est posé sur un média visuel (D219) | Annotation | Annotation | une note de dossier, une détection |
| Unité versionnée et publiable d'annotations | Calque d'annotations | Annotation layer | — (plus « ensemble ») |
| Données vectorielles tuilées, dessinées sous les sites de la carte (geo-layers.md) | Couche géographique | Geographic layer | pas un calque d'annotations ; « couche » seul réservé à la carte |
| Chemin calculé entre deux adresses, dessiné sur la carte (geo-layers.md §3.4) | Itinéraire | Route | pas « trajet » ni « tracé » : la trace d'un appareil est autre chose |
| Carte affichée en projection globe, avec atmosphère et relief (geo-layers.md §3.5) | Globe 3D | 3D globe | pas « vue 3D » : la visite 3D est autre chose |
| Fournisseur géo de tuiles d'élévation (geo-layers.md L31) | Relief | Relief | pas « terrain » |
| Cadres produits par un modèle sur une vidéo | Détections | Detections | des annotations |
| Boîtes de vérité terrain d'un jeu d'entraînement | Étiquetage | Labeling | des annotations |
| Noms des sorties d'un modèle de vision | Classes | Classes | des étiquettes |
| Clés qui découpent une série temporelle | Dimensions | Dimensions | des étiquettes |
| Voix distinguées par la diarisation | Locuteurs | Speakers | des étiquettes |
| Texte libre d'un dossier d'enquête | Note | Note | une annotation |
| Ligne d'un membre dans la vue Histoire d'un dossier (cases.md §3.13) | Fil | Thread | pas « ligne », pas « piste » |
| Bande d'un membre conteneur, où courent les fils de ses membres (cases.md D1130) | Faisceau | Bundle | pas « grappe », pas « groupe » (= groupe de nœuds d'un flow) |
| Discussion sur un passage d'une Page | Commentaire | Comment | une annotation |
| Renvoi, dans le texte d'une Page, vers une Page ou un objet | Mention | Mention | pas « référence » |
| Titres d'une Page, en liste | Plan | Outline | pas « sommaire » |
| Quadrillage de texte dans une Page (`pages.md` P19) | Tableau | Simple table | pas « Table » (= Table versionnée) |
| Citation mise en valeur dans une Page | Encadré | Callout | pas « alerte » |
| Lieu sur la carte | Site / repère | Site / place | une annotation |
| Site internet parcouru par des règles de navigation (D323) | Site web | Website | pas « Site » seul (= repère de la carte) |
| Suite d'étapes YAML qui parcourt un site web (D323) | Règle (de navigation) | (Navigation) rule | pas « recette » / « recipe » |
| Groupe de menu : tout ce qui alimente PNeX (appareils, extensions navigateur, sites collectés) | Sources | Sources | pas « Appareils » pour le groupe |
| Source continue (pistes audio et/ou vidéo : caméra IP, direct, fichier) | Flux | Stream | une caméra-appareil |
| Lignes versionnées qu'un pipeline lit et écrit (D569, Q-P7) | Table | Table | ni « jeu de données », ni « dataset » à l'écran (sauf images de Vision Lab et ressources data.gouv.fr) |
| Document YAML d'étapes qui lit une source ou des tables et écrit une table ou l'ontologie (D934) | Pipeline | Pipeline | pas « flux », pas « flow », pas « import » |
| Opération fermée d'un pipeline : `fetch`, `read`, `sql`, `write`… (D936) | Étape | Step | pas « traitement », pas « transformation », pas « nœud » (= flow) |
| Nœud de flow qui reçoit les lignes écrites dans une Table, page par page (D1241) | Consommateur de table | Table consumer | pas « déclencheur de table » (= une version, sans ses lignes) |
| Résultat nommé d'une étape, lu par l'étape suivante, qui vit le temps de l'exécution (D935) | Table de travail | Working table | pas « table temporaire », pas « table » seule (= Table versionnée) |
| Réécriture des petits fichiers d'une Table en gros fichiers, mêmes lignes (D1116) | Compaction | Compaction | pas « compactage », pas « optimisation » |
| Ce qui alimente un objet de données et ce qu'il alimente : sources, pipelines, Tables, types d'objets, flows (D1089) | Lignage | Lineage | pas « filiation », pas « provenance » (= origine d'une version, D184, D1066) |
| Lecture qui montre ce qui passe en un point, sans rien écrire : nœud d'affichage d'un flow, ou pipeline lu jusqu'à une étape (D944) | Sonde | Probe | — |
| Requête à paramètres typés livrée par un pack ou écrite par une org, sur les Tables ou un connecteur (D948, D1160) | Requête nommée | Named request | pas « ensemble d'objets » (= application, D434) |
| Ensemble des requêtes nommées d'un système : celles d'une org, ou celles d'un pack (D1290) | Collection | Collection | pas « groupe de requêtes », pas « dossier » |
| API dont PNeX livre les requêtes nommées, écrites depuis sa documentation (D1324) | Catalogue d'API | API catalog | pas « catalogue » seul, pas « marketplace » |
| Chemin qui range les requêtes nommées dans leur collection, pour l'affichage (D1233) | Dossier de requêtes | Request folder | pas « collection », pas « dossier » seul hors de cet écran (= dossier d'enquête) |
| Appel d'un système extérieur, et sa ligne au journal (D1238) | Appel sortant | Outside call | pas « appel externe » dans l'UI |
| Un passage d'un pipeline (D358) | Exécution | Run | pas « passage » (= règle de navigation), pas « job » |
| Fiche d'un travail exécuté dans un bac à sable, identité de service de l'org (D757) | Agent | Agent | seul dans le menu Agents ; ailleurs « edge agent » reste qualifié, et l'extension est une « extension navigateur » (D1572) |
| Un passage d'un agent dans son bac (D731) | Exécution | Run | pas « run » en français, pas « job » (= travail du runner) |
| Fichier donné à une exécution d'agent ou laissé par elle (D729) | Entrée / Sortie | Input / Output | pas « artefact » dans l'UI |
| Où s'exécutent les exécutions d'un environnement (D763) | Isolation : Pod / Micro-VM | Isolation: Pod / Micro-VM | pas « isolement », pas « VM » seul |
| Texte versionné qu'un agent lit à chaque exécution, brouillon jusqu'à son activation par un humain (D711) | Compétence | Skill | pas « skill » en français |
| Instruction versionnée qui dit la tâche d'un appel au LLM, avec des paramètres `{{nom}}` (D1171) | Prompt | Prompt | pas « consigne », pas « modèle » (= modèle de LLM) |
| Où tourne la boucle d'un agent : dans PNeX avec les outils de l'assistant, ou dans un bac à sable (D378, D785) | Niveau : Interne / Hébergé | Level: Internal / Hosted | pas « agent embarqué », pas « mode » |
| Suite d'exécutions d'agents lancées par un flow, avec un budget, un nombre de tours et au plus un sujet (D716, D718) | Chaîne d'exécutions | Chain of runs | pas « exécution enchaînée » (= pipeline, D575), pas « workflow » |
| Accès enregistré à un registre OCI, secrets de lecture et d'écriture distincts (D703) | Registre d'images | Image registry | pas « connecteur » (= base externe), pas « dépôt » (= chemin dans le registre) |
| Jeton à usage unique qui inscrit un runner | Jeton d'inscription | Join token | pas « token » en français, pas « clé » |
| Programme installé à côté d'une source privée, qui ne joue que les lectures de sa politique (D1018) | Outpost | Outpost | pas « avant-poste », pas « relais », pas « runner » (= exécute les jobs). « Agent edge » reste le programme des capteurs |
| Code à usage unique qui inscrit un outpost (D1029) | Code d'enrôlement | Enrolment code | pas « jeton d'inscription » (= runner) |
| Pod permanent qui porte une application graphique, ouvert dans PNeX par sa vue (D1615) | Poste | Station | pas « station » en français, pas « bureau virtuel », pas « outpost » (= lectures d'une source privée) |
| Message de PNeX à un membre dans l'app, montré par la cloche (D1067) | Avis | Notice | pas une notification (= envoi sur un canal externe, page Notifications) |
| Proposition de fusionner la branche poussée par un agent codeur, ouverte sur la forge ; la fusion reste humaine (D388, D775) | Demande de fusion | Merge request | pas « pull request » ni « PR » en français |
| Service démarré à côté d'un agent à chaque exécution, mot de passe `@generated` (D717) | Service de test | Test service | pas « service annexe », pas « sidecar » (= conteneur interne de PNeX) |
| Dossier gardé d'une exécution à l'autre, indexé par des fichiers de verrouillage (D730) | Cache de dépendances | Dependency cache | pas « cache de build » ; « cache live » reste la mémoire Valkey |
| Seuil et effet du scan des images de l'org (D748) | Politique de scan | Scan policy | — |
| Faille connue trouvée par le scan d'une image (D720) | Faille | Flaw | pas « vulnérabilité », pas « CVE » à l'écran |
| Lignes écrites par les conteneurs d'une exécution ou d'un build (D733) | Journal | Log | pas « logs » en français |
| Pipeline qui suit les lignes ajoutées à des Tables, sans fin (D1607) | Pipeline continu | Continuous pipeline | pas « flux », pas « streaming » |
| Une cible et ce dont elle dépend, exécutés dans l'ordre (D575) | Exécution enchaînée | Chained run | pas « build » (= compilation de firmware) |
| État d'un pipeline, ce qu'il a lu de ses sources et quand il finit (pipeline-observation.md D1078) | Avancement | Progress | pas « progression » |
| État d'un pipeline dont la source a encore à donner (D1078, D1084) | Rattrapage | Catching up | pas « backfill » |
| Dernière période avant laquelle une partition n'a plus rien à lire (D1087) | Complet jusqu'à | Complete through | — |
| Runs d'un pipeline à la fois et éléments lus à la fois par un run (D1086) | Parallélisme | Concurrency | pas « concurrence » (= rivalité) |
| État des éléments d'un pipeline par période et par partition (D1081) | Couverture | Coverage | pas « complétude » |
| Document versionné fait de cellules SQL, Starlark, graphique ou texte (notebooks.md D1314) | Carnet | Notebook | pas « notebook » ni « bloc-notes » en français |
| Partie d'un carnet, exécutée ou lue seule (notebooks.md D1346) | Cellule | Cell | pas « bloc » (= bloc de page) |
| Condition sur les lignes d'une écriture avant sa validation (D576) | Contrôle | Check | — |
| Objets de données de l'org, avec leur sens et leur responsable (catalog.md D1189) | Catalogue de données | Data catalog | pas « catalogue » seul (= étiquettes, appareils) |
| Table dont les lignes restent chez le client (catalog.md D1196) | Table externe | External table | pas « table virtuelle » |
| Mot métier défini une fois pour l'org ; leur ensemble (catalog.md) | Terme ; « Glossaire » | Term ; « Glossary » | pas « étiquette », pas « classe » |
| Ce que veut dire un type, une propriété ou un type de lien (ontology.md D1220) | Définition | Definition | pas « description du champ », pas « aide » |
| Personne ou unité organisationnelle qui répond d'une Table (catalog.md) | Responsable | Steward | pas « propriétaire » (= rôle de l'org) |
| Accord commercial signé avec un client (crm.md D1248) | Contrat | Contract | pas « contrat de données » (= engagement sur une Table) |
| Condition convenue dans un contrat, avec ses mots exacts (crm.md D1248) | Clause | Clause | pas « condition » |
| Droit d'un site client d'utiliser le produit (crm.md D1248) | Licence | License | pas « abonnement » (= nature d'un contrat) |
| Installation du produit qui sert des clients (crm.md D1248) | Environnement client | Customer environment | pas « environnement » seul (= environnement d'agent, cible de déploiement) |
| Engagement versionné sur une Table (catalog.md D1198) | Contrat de données | Data contract | pas « contrat » seul (= accord commercial) |
| Suivi d'un contrôle en échec (catalog.md D1194) | Incident de données | Data incident | pas « incident » seul (= exploitation, it-operations.md) |
| Avis daté d'une personne qui recommande une Table (catalog.md D1198) | Certification | Certification | pas « validation » (= proposition) |
| Petit modèle de l'org qui imite un expert sur une question fermée (decision-models.md D1214) | Modèle de décision | Decision model | pas « décision de marché » (= distribution datée, D894) |
| Document de cellules SQL et Starlark qui explore les Tables (notebooks.md D1314) | Carnet | Notebook | pas « notebook » en français, pas « Lab » (= Vision Lab), pas « feuille » |
| Accès enregistré à une base ou une API externe, ou point d'arrivée d'appels signés, identifiants au coffre (D352, D791) | Connecteur | Connector | pas « connexion » (= se connecter), pas « source » |
| Outil hors de PNeX qui donne ses propres identifiants (`erp`, `crm`) (ontology-identity.md D369) | Système externe | External system | pas « système tiers », pas « outil tiers » |
| Couple (système externe, identifiant) d'un objet ou d'un lien (ontology-identity.md D369) | Identité externe | External identity | distincte de l'« identifiant externe » d'une plage (ranges) |
| Référence d'un objet vers un objet d'une autre org par sa clé naturelle (legal-research.md) | Renvoi | Cross-reference | pas « référence partagée », pas « lien » (un lien reste dans l'org) |
| File durable des changements d'objets et de liens qu'un outil externe lit (ontology.md D1061) | Boîte d'envoi | Outbox | pas « file d'attente », pas « journal » (le journal est la provenance D184) |
| Lecteur nommé d'une boîte d'envoi, avec ses types et son curseur (ontology.md D1061) | Consommateur | Consumer | pas « abonné » |
| Écriture d'une proposition acceptée dans un système externe, par un connecteur (ontology.md D1069) | Écriture retour | Write-back | pas « synchronisation », pas « export », pas « rétro-écriture » |
| Connecteur qui reçoit les appels signés d'un autre système (D795) | Webhook | Webhook | pas « crochet », pas « point de terminaison » |
| Compartiment de l'org porté par une table ou un objet : il faut une habilitation pour chacun (D798) | Marquage | Marking | pas « étiquette » (= classement libre D288), pas « label de sécurité » |
| Réglage d'un type d'objet : le membre voit seulement les objets dont une propriété égale un de ses attributs (ontology-evolution.md D1442) | Règle de visibilité | Visibility rule | pas « politique de ligne » dans l'UI, pas « marquage » (= compartiment D798), pas « filtre » |
| Valeur calculée à la lecture depuis les objets liés, avec les droits du lecteur (ontology-evolution.md D1444) | Propriété dérivée ; marque « partiel » | Derived property; mark "partial" | pas « champ calculé », pas « rollup » |
| Ce que plusieurs types ont en commun, déclaré par un pack (ontology-evolution.md D1443) | Interface | Interface | pas « mixin », pas « trait » |
| Lien calculé à la lecture par un chemin d'autres liens (ontology-evolution.md D1451) | Lien composé | Composed link | pas « lien virtuel », pas « lien dérivé » |
| Changements d'état vraiment faits par les objets d'un processus, comparés aux transitions prévues (ontology-evolution.md D1450) | Processus réel | Real process | pas « process mining », pas « passage » (= règle de navigation) |
| Propriété qui porte plusieurs valeurs du même genre (ontology-evolution.md D1445) | Liste ; filtres « contient une de », « contient toutes » | List; filters "holds one of", "holds all of" | pas « multivaluée », pas « tableau » |
| État d'un type, d'une propriété ou d'un type de lien (ontology-evolution.md D1447) | Cycle de vie : Expérimental, Actif, Déprécié, Bloqué | Lifecycle: Experimental, Active, Deprecated, Blocked | pas « statut » (= valeur d'un objet), pas « obsolète », pas « brouillon » (= flow, visite) |
| Clé et valeurs qu'un administrateur donne à un membre, comparées par les règles de visibilité (ontology-evolution.md D1442) | Attribut du membre | Attribute of the member | pas « étiquette », pas « rôle » |
| Définitions changées ensemble (types, types de lien, flows, applications), accordées une à une, fusionnées en une fois (ontology-evolution.md D1449) | Branche | Branch | pas « fourche », pas « environnement » (= environnement d'un agent) |
| Suite d'actions jouées sur la donnée réelle sans l'écrire, puis fusionnée en un seul accord (ontology-evolution.md D1448) | Scénario | Scenario | pas « simulation », pas « what-if », pas « bac à sable » (= hébergement d'un agent) |
| Droit d'un membre à lire des données marquées, pour une finalité, jusqu'à une échéance (D799) | Habilitation | Clearance | pas « autorisation » (= permission d'un rôle), pas « accréditation » |
| Raison déclarée d'une habilitation, gardée au journal avec chaque lecture (D799) | Finalité | Purpose | pas « motif » (= justification d'une déclassification) |
| Ce qui dit qui a fait quoi dans une org, réuni depuis ses flux d'audit (governance.md D1578) | Piste d'audit | Audit trail | pas « journal d'audit » (le journal est celui de la gouvernance), pas « audit log » |
| Liste des personnes et des groupes d'une entreprise, qui ajoute et retire les membres d'une org par SCIM (iam.md D1573) | Annuaire | Directory | pas « répertoire », pas « LDAP » |
| Retrait justifié d'un marquage (D802) | Déclassifier | Declassify | pas « démarquer », pas « retirer le marquage » |
| Description d'un événement suspect, au format Sigma (detection-rules.md D1455) | Règle de détection | Detection rule | pas « règle » seul (= D829), pas « alerte », pas « signature » |
| Règle de détection qui relie d'autres règles de détection dans le temps (detection-rules.md D1463) | Enchaînement | Chain | pas « corrélation », pas « chaîne d'exécutions » (= D716) |
| Techniques MITRE ATT&CK que les règles de détection surveillent, une par une (detection-rules.md D1470) | Couverture ATT&CK | ATT&CK coverage | pas « couverture » seule (= D1081) |
| Condition surveillée sur des objets ou une mesure, qui prévient quand elle devient vraie (D829) | Règle | Rule | pas « règle d'alerte », pas « alarme » (= seuil d'un appareil) ; rejouer une règle = « Rejouer » |
| Bloc de page calculé à l'affichage, avec les droits du lecteur (D831) | Bloc vivant | Live block | pas « bloc dynamique », pas « widget » (= tableau de bord) |
| Caméra gérée par PNeX (matériel, firmware, réglages de capture) | Caméra | Camera | un flux |
| Réglage de transcription d'un flux : modèle, langue, détection de voix, diarisation (D164) | Profil de transcription | Transcription profile | pas « modèle » (= le fichier importé) |
| Profil de transcription pris quand rien d'autre n'est choisi, un par org | Profil par défaut | Default profile | pas « modèle par défaut », pas « profil principal » |
| Utilitaire de bureau, dans la barre des tâches, qui capte l'audio vers PNeX (media.md §3.13) | Enregistreur PNeX | PNeX recorder | pas « agent » (= edge agent), pas « extension » (= extension navigateur), pas « dictaphone » |
| Essai de 5 s qui vérifie que le serveur transcrit, depuis l'enregistreur | Test de transcription | Transcription test | pas « test STT », pas « speech to text » |
| État sauvegardé d'un objet | Version | Version | — |
| Proposition d'entrer dans une org, en attente de la réponse de la personne (SEC-72) | Invitation | Invitation | jamais « ajouter un membre » : personne n'entre sans accepter ; ≠ invitation de calendrier d'un mail |
| Programme construit sur les données d'une org : par un compte de service (D433), ou par ses écrans dans PNeX (D506) | Application | Application | ni « intégration », ni « connecteur » (= fournisseur) |
| Vue d'une application, avec sa version publiée (D507) | Écran | Screen | ni « page d'application » |
| Valeur passée entre les widgets d'une application, le temps de la session (D509) | Variable | Variable | — |
| Requête D185 enregistrée sous un nom par une application (D434) ou par l'org (D1441) | Ensemble d'objets | Object set | pas « requête nommée » (= requête d'un pack, D948) |
| Requête D185 qu'une personne garde pour elle ou partage (D1440) | Filtre (enregistré) | Filter (saved) | pas « vue », pas « recherche sauvegardée » |
| Vue d'un dossier : chaque acteur est un fil dans le temps (storyline) | Histoire | Story | ni l'historique des versions, ni la frise |
| Événement d'un dossier qui déplace de l'argent (montant + payeur + bénéficiaire) | Versement | Payment | ni « paiement », ni « transaction » |
| Vue d'un dossier : diagramme de Sankey des versements | Argent | Money | pas « Flux » (= streams) |
| Reçu par un intermédiaire sans versement sortant documenté | Non tracé | Untraced | pas « manquant » |
| Part d'un lien « possède » ; chaînes de parts | Part détenue / Détention | Share held / Ownership | — |
| Personne au-dessus du seuil de détention calculé | Bénéficiaire effectif (calculé) | Beneficial owner (computed) | jamais présenté comme un fait |
| Espace de travail de création : vidéo, récit (D225) | Production | Production | pas « projet » (= firmware, Vision Lab) |
| Regroupement ordonné d'une production : chapitre, accroche… (D229) | Partie | Part | — |
| Événement d'une production, à sa place dans le récit (D226) | Séquence | Sequence | pas « scène » (= scène 360° du Studio) |
| Être de fiction d'une production (D230) | Personnage | Character | jamais une personne réelle |
| Unité visuelle d'une séquence : cadrage, prompt, rendu (D232) | Cadrage | Shot | pas « plan » (= plan d'étage) |
| Médias attachés à un objet : images, 3D, voix (D231) | Galerie | Gallery | pas « assets » |
| Fichier GLB d'un objet, vu dans la visionneuse 3D (D231) | Modèle 3D | 3D model | pas « modèle » seul (= modèle de vision) |
| Angles des articulations d'un modèle 3D, enregistrés sous un nom | Pose | Pose | — |
| Os d'un modèle 3D qu'on fait tourner | Articulation | Joint | pas « os », pas « bone » |
| Média produit par un fournisseur de génération (D235) | Généré | Generated | — |
| Extension de navigateur appairée qui exécute des missions, une par ordinateur (D255, D1572) | Extension navigateur | Browser extension | pas « collecteur », pas « agent navigateur » (ancien nom) |
| Extension navigateur qui exécute les missions de tous les membres sans la leur, posée par un admin (browser-agents.md D550) ; sinon elle est personnelle | Extension commune | Common extension | pas « partagé » (= mode d'exécution, D269) |
| Ce qu'une extension navigateur exécute : une page, un compte, un live (D256) | Mission | Mission | pas « règle », pas « tâche » |
| Ensemble nommé de permissions, attribuable (iam.md D287) | Rôle | Role | le rôle d'un acteur dans un dossier |
| Rôle donné à un membre ou à une équipe (D288) | Attribution | Assignment | pas « affectation », pas un partage |
| Membres de l'org regroupés pour leurs accès (D286) | Équipe | Team | pas « groupe » (groupe froid, de sociétés, de nœuds) ; jamais un service de l'entreprise |
| Direction, service ou équipe d'une entreprise, dans l'ontologie (catalog.md D1190) | Unité organisationnelle | Organizational unit | pas « équipe » seule (= accès), pas « org » (= espace de travail PNeX) |
| Cadre nommé qui réunit des nœuds d'un flow, sans effet sur l'exécution (flow-engine.md D1113) | Groupe de nœuds | Node group | pas « sous-flow », pas « zone », pas « groupe » seul (= groupe de menu) |
| Unité d'autorisation `service:verbe` (D289) | Permission | Permission | une autorisation du navigateur ou du device |
| Écran « qui peut faire quoi » (iam.md §9) | Accès | Access | pas « Partager » (lien public d'un tour) |
| Service externe qui répond à une requête de recherche sur le web (web-presence.md D360) | Fournisseur de recherche web | Web search provider | pas « moteur de recherche » (le service tiers), pas « recherche » seule (= recherche globale D69) |
| Filiales et sites d'un groupe sans contact ni statut client (crm.md D330) | Espace blanc | White space | pas « zone blanche » (couverture réseau), pas « trou » |
| Ce qui a bougé sur un compte suivi : annonce légale, nouvel établissement, page modifiée (crm.md D335) | Signal commercial | Commercial signal | pas « alerte » (= notification envoyée), pas « signal » seul (= signaux d'un dossier) |
| Rencontre avec un compte, ses participants, son enregistrement (crm.md §3.7) | Rendez-vous | Meeting | pas « réunion commerciale » ni « RDV » |
| Point de la méthode de vente de l'org, suivi rendez-vous par rendez-vous | Critère du playbook | Playbook criterion | pas « note » ni « score » d'une personne : on agrège par critère |
| Écriture proposée par une machine (import, flow, détecteur, modèle), en attente d'un humain (proposals.md D371) | Proposition ; la page « À valider » | Proposal ; « To validate » | pas « suggestion » ni « recommandation » (= lien `recommended`) |
| Paire d'un texte écrit par l'IA et du texte final d'une personne, avec son diff (proposals.md D1136) | Retouche | Revision | pas « correction » ni « édition » ; « correction » reste l'action de corriger une proposition |
| Accord daté d'un membre ou d'un agent validateur sur une proposition, donné à une étape (proposals.md D1064) | Approbation ; Étape | Approval ; Step | pas « niveau d'approbation » ni « visa » |
| Propriété à choix dont les changements sont déclarés, avec ses états et ses étapes (business-automation.md D1480) | Processus | Process | pas « workflow » |
| Agent interne qui lit la demande d'écriture d'un autre agent et l'accepte ou la refuse (agents.md D836) | Agent validateur ; « Qui décide » ; « Réarmer » | Validator agent ; « Who decides » ; « Rearm » | pas « agent de contrôle », pas « approbateur » |
| Distribution datée (`buy`, `neutral`, `sell`) postée par le runner d'un modèle externe (markets-research.md D894) | Décision de marché ; la page « Décisions de marché » (D1572) | Market decision ; « Market decisions » | pas « signal de trading », pas « recommandation », jamais « ordre » (aucun ordre n'est passé) ; distinct de « Décision sur texte » (nœud `text_decide`) |
| Affaire suivie avec un compte, de la découverte à la signature (crm.md D449) | Opportunité | Opportunity | pas « affaire », pas « deal » |
| Passage consigné d'un contrôle de veille sur un sujet (partners.md D426), son résultat | Vérification | Check | pas « contrôle » (= surface pilotable D123), pas « audit » |
| Ce qui est fait ou à faire pour un compte : appel, mail, message… (crm.md D450) | Activité | Activity | pas « tâche » seule (= une nature d'activité) |
| Étape du plan de relance de l'org : jour, nature, consigne (crm.md D450) | Étape de relance ; plan de relance | Follow-up step ; follow-up plan | pas « séquence » (= production), pas « cadence » (= lecture d'un pin) |
| Point exigé d'une opportunité avant une étape (crm.md D449) | Critère de qualification | Qualification criterion | pas « critère du playbook » (= rendez-vous) |
| Retrait des données personnelles d'un objet, qui reste en coquille (crm.md D446) | Effacement | Erasure | pas « suppression » (= archivage) |
| Boîte relevée par PNeX (IMAP), personnelle, partagée ou d'un compte de service (mail.md D453) | Boîte mail | Mailbox | pas « compte mail », pas « email account » |

Une chaîne d'interface qui emploie un mot pour une autre notion est un défaut, comme une chaîne en dur. **Garde bloquante** : `crates/pnex-frontend/src/lexicon_guard.rs` scanne les deux `.ftl` et les fiches de l'assistant. Un concept nouveau ajoute sa ligne au lexique **et** sa règle à la garde (mot interdit, mot à employer, clés exemptées avec leur raison).

### D218 — Étiquettes : un seul mécanisme, sur tout objet, dans la recherche

- Les étiquettes D42 s'appliquent à tout objet listable. Exemples : appareils, médias, tableaux de bord, visites, flows, sites, Pages, dossiers d'enquête, objets d'ontologie, fonctions, firmwares, contrôles, flux, caméras, modèles, canaux et modèles de notification, calques d'annotations.
- L'étiquette reste un classement de travail. Les faits métier restent des propriétés et des liens.
- Le même composant sert partout : `LabelsEditor` sur la fiche, `LabelsButton` dans la barre d'un éditeur, `LabelChips` dans une colonne, `LabelFilterInput` dans la barre de filtres de chaque liste.
- La recherche globale accepte `#valeur` et `#clé:valeur` sur tous les types (`GET /api/v1/resources/search`). Une saisie libre trouve aussi les objets dont une étiquette contient le texte (groupe « Étiquettes »).
- Une étiquette appartient à l'objet qui la porte. Elle n'a pas d'héritage par dossier ni de lien avec l'ontologie ou le rangement.
- Un type hors ontologie porte des étiquettes sans devenir un objet d'ontologie (`LABEL_ONLY_KINDS`). Sa suppression purge ses étiquettes (trigger `pnex_labels_purge`).

### D219 — Annotations : ce qui est posé sur un média visuel

- Une annotation est toujours ancrée sur une photo, un plan, un panorama 360, une visite ou un splat. Le serveur refuse un calque sans média ni visite.
- Son contenu est un repère (appareil, pin, état), une note, une lecture (valeur, sparkline, jauge) ou un contrôle d'org (D128, D147).
- Une détection, un étiquetage ou une note de dossier n'est pas une annotation.
- Le bouton « Annoter » d'une fiche de média visuel, de l'éditeur de visite et d'un splat ouvre l'éditeur d'annotations sur cet objet. La page Médias › Annotations reste l'index des calques.

### D220 — Un seul lecteur pour tout ce qui se lit dans le temps

D220 étend la règle 9 (§6) :

- Un segment de transcription s'écoute par `MediaPlayer` quand son audio est conservé. Un clic sur un horodatage positionne le lecteur.
- Une plage (programme, poste) est une barre sur `ScrubBar` avec le curseur « maintenant ».
- Une fenêtre de temps passe par un seul `WindowPicker`, avec les préréglages 1 h, 6 h, 24 h, 7 j, 30 j et personnalisé.
- Les bornes d'un extrait (imports du Vision Lab) se choisissent sur la `ScrubBar` du média.

### D221 — Versions : un composant, une frise, trois verbes

- Un composant affiche les versions de tout objet versionné. Il montre une frise (`ScrubBar`, un repère par version) puis la liste paginée.
- Trois verbes partout : « Ouvrir », « Comparer » (avec la version active), « Rétablir » (devient la version active).
- Une action de cycle de vie (« Déployer », « Publier ») reste dans la barre de l'éditeur.
- Le bouton « Versions » de `EditorShell` ouvre ce composant dans un tiroir de droite. Sur une fiche sans éditeur, il est une section de la fiche.

### D222 — Éditeurs : une seule coquille

Tout éditeur plein écran passe par `EditorShell` + `StatusChip` (§8).

### D223 — Où s'ouvre un objet

```mermaid
---
config:
  layout: elk
---
flowchart LR
  g{"Geste"} -- consulter, gérer --> fiche["Fiche : route,<br/>retour, lien"]
  g -- construire --> ed["Éditeur<br/>EditorShell"]
  g -- ouvrir une ligne,<br/>un panneau, un aperçu --> tir["Tiroir de droite<br/>SideDrawer"]
  tir --> fiche
  tir --> ed
  g -- créer, confirmer,<br/>choisir --> mod["Modale"]
```

Une modale ne sert jamais à consulter. Les enregistrements et segments d'un flux sont un onglet de sa fiche. Un appareil s'ouvre sur sa route. Un média s'ouvre dans le tiroir, et sa fiche `/media/:id` donne toute la place au contenu. Le tiroir des sites prend la classe de tiroir commune.

Choix de Shan (2026-12-17) : le tiroir de droite est la forme commune du détail, dans une liste comme dans un éditeur.

- Un composant : `SideDrawer` (`components/side_drawer.rs`). `wide` donne plus de place à un journal ou à une table.
- Le tiroir passe au-dessus de la page. La page garde sa taille et reste utilisable, sans voile.
- Dans un éditeur, le tiroir commence sous la barre : « Enregistrer » et les boutons de panneau restent visibles.
- La croix et Échap ferment le tiroir. Le focus entre dans le tiroir à l'ouverture.
- Un clic sur une ligne l'ouvre dans le tiroir, ou dans son éditeur si elle n'a rien d'autre à montrer. Le bouton « Ouvrir » de la ligne fait de même au clavier. Un clic sur une action de la ligne n'ouvre rien.
- Le titre s'affiche en entier, sur plusieurs lignes si besoin. Les actions sont dans `footer`, fixées en bas du tiroir.
- Une page de liste s'ouvre sans tiroir. Dans « À valider », le tiroir passe à la proposition suivante après une décision.

### D224 — Primitives sans copie

- Une page ne déclare aucune constante locale de bouton ou de champ (`const BTN`, `const INPUT`). Une variante manquante s'ajoute à `ui.rs`.
- Une pastille passe par un composant `Badge` (neutre, signal, succès, alerte, danger), jamais par un `span rounded-full` écrit à la main. Un état ISA-101 passe par `StateMark`.
- Le chargement passe par la gerbe (§4). Une liste vide passe par `ListStates`, jamais par un cadre pointillé écrit à la main.
- Les onglets passent par `TAB_BAR` partout, assistant et sélecteur de ressources compris.
- `design_guard` refuse les constantes locales, les classes de bouton écrites en ligne et les spinners faits main.

### D1111 — Une seule identité pour les graphes

Choix de Shan (2026-12-06). Le graphe d'un flow, le graphe d'étapes d'un pipeline et le lignage partagent un seul composant de rendu et une seule identité. Les deux références lues sont des outils de diagrammes publics : leurs règles communes sont des liens à angle droit, un fond neutre et une seule couleur d'accent.

- **Fond** : `ground` avec une trame de points de 16 px. Pas de quadrillage.
- **Nœud** : carte `surface`, filet de 1 px `line`, rayon de 6 px, sans ombre. À gauche, l'icône du kind (`kind_icon`) dans une tuile teintée de 28 px. À droite, le nom en 12 px et le sous-titre en `font-mono` de 10 px. Un nom trop long est coupé, et l'infobulle le donne en entier.
- **Familles** : six teintes sourdes, une par famille. La teinte colore seulement la tuile de l'icône. Une catégorie de palette (D109) donne sa famille par un `match` exhaustif.
- **Couleur** : la teinte dit la famille, jamais l'état. L'état passe par la couleur d'alarme d'un nœud en erreur, par le badge en direct et par `StateMark`.
- **Lien** : segments horizontaux et verticaux, coude arrondi de 8 px, trait de 1,5 px `gray-400`. Pas de courbe. Un port est un cercle creux de 8 px. Dans le graphe d'étapes d'un pipeline, le lien finit par une flèche, dont la pointe touche le port d'entrée (choix de Shan, 2026-12-06). Le graphe d'un flow n'a pas de flèche.
- **Type de donnée** : un lien reste neutre, quel que soit son type. Le type s'affiche au survol du lien et du port de sortie. Un lien devient rouge quand un de ses bouts est en erreur.
- **Sens de lecture** : chaque graphe a un seul sens. Un flow se lit de gauche à droite (flow-engine.md D1112). Le graphe d'étapes d'un pipeline se lit de haut en bas, le lignage de gauche à droite (pipeline-observation.md D1114).

| Famille | Teinte | Catégories de palette (D109) | Étapes de pipeline |
|---|---|---|---|
| Sources | `#0e7c9c` (`signal-600`) | `Triggers` | `enumerate`, `fetch`, `connector`, `browse` |
| Transformer | `#4a6390` | `Data`, `Code`, `Control` | `extract`, `read`, `unpack`, `sql` |
| IA | `#7b5a94` | `Ai` | `model` |
| Données | `#3d7266` | `Storage`, `Ontology`, `Ingestion` | `write`, Table du lignage |
| Actions | `#a4573a` | `Devices`, `Integrations` | `call` |
| Afficher | `#5e6a77` (`gray-500`) | `Debug` | — |

Les six familles sont des jetons `family-*` du bloc `@theme`, avec leur fond de tuile (`-soft`) et leur valeur en mode sombre (`dark.css`). `components/graph_style.rs` les expose au rendu.

### D1565 — Un panneau « Références » sur toute fiche

Constat : `../journal/ui-information-architecture-2026-12-27.md`. Un objet est bien relié vers l'avant, mais rarement vers l'arrière. Treize pages n'ont aucun lien vers une autre page. Cinq pages ont chacune leur propre « Utilisé par ».

- **Références** : les autres choses qu'une chose cite (« Utilise ») et les choses qui la citent (« Utilisé par »). Une chose est un objet, un appareil, une Table, un flow, une fonction, un secret, une page, un dossier d'enquête ou un média.
- Choix de Shan (2026-12-27) : une fiche montre le panneau dans un onglet « Références ». Un éditeur le montre dans le tiroir de droite (D223).
- Choix de Shan (2026-12-27) : « Appareils et agents » reçoit le panneau en premier.
- Chaque ligne du panneau doit ouvrir la chose citée à sa place (D223).
- Le panneau doit montrer seulement ce que l'utilisateur peut lire. Une ligne cachée ne se compte pas.
- Un seul service backend doit calculer les références. Il étend `services/ontology/type_plan.rs`, qui le fait déjà pour un type.
- Choix de Shan (2026-12-27) : les vues locales qui montrent déjà ce qui utilise une chose restent. Ce sont la colonne « Utilisé par » des Secrets, le lignage d'une Table (D574), l'onglet Liens et le graphe d'un objet, les environnements d'agents, les Requêtes nommées, les rétroliens des Pages et `TypePlan`. Le panneau va seulement sur les fiches qui n'en ont pas.

État : livré pour les appareils, les agents, les fonctions et les flows.

- Routes : `GET /api/v1/devices/{id}/references` (`devices_references_list`, droit `devices:read`) `GET /api/v1/agents/{id}/references` (`agents_references_list`, droit `agents:read`) `GET /api/v1/functions/{id}/references` (`functions_references_list`, droit `functions:read`) et `GET /api/v1/flows/{id}/references` (`flows_references_list`, droit `flows:read`). Réponse `Paginated<Reference>`.
- Fiche d'un appareil : onglet « Références ». Éditeur d'un agent, d'une fonction ou d'un flow : bouton « Références », qui ouvre le tiroir de droite.
- Type commun : `pnex_core::references` (`Reference`, `ReferenceKind`, `ReferenceDirection`). Composant commun : `components/references.rs` (`ReferencesPanel`).
- Service : `services/references.rs` (`of_device`, `of_agent`). Un flow, un tableau de bord, une règle ou un calque d'annotations cite un appareil par la clé `device_id` de son JSON. Un flow cite un agent par la clé `agent_id` (`cites`) et une fonction par le nombre de la clé `function_id` (`cites_number`). Ces fonctions lisent seulement leur clé. Seule la version déployée ou publiée compte.
- Un agent utilise son environnement, son fournisseur LLM, ses compétences, ses prompts et son agent validateur. Il est utilisé par les flows déployés qui le lancent et par les agents dont il est le validateur.
- Un flow utilise les appareils, les fonctions et les agents que nomme sa dernière version enregistrée, et son appareil rattaché. Il est utilisé par les tableaux de bord dont la mise en page le cite par `flow_id` (`strings_under`, `numbers_under`).
- Chaque genre demande son droit de lecture (`flows:read`, `dashboards:read`, `rules:read`, `annotation-layers:read`, `pois:read`, `media:read`, `ontology:read`, `firmware-projects:read`, `environments:read`, `ai.providers:read`, `instructions:read`, `agents:read`). Un objet marqué ou hors des règles de visibilité du lecteur n'apparaît pas.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  docs["Documents de l'org :<br/>flows, règles, tableaux de bord,<br/>apps, agents, pipelines, pages"] --> svc["Service des références"]
  liens["Liens de l'ontologie,<br/>dossiers, annotations"] --> svc
  svc --> droits["Filtre des droits"]
  droits --> panneau["Panneau Références"]
  panneau --> fiche["Fiche ou éditeur<br/>de la chose citée"]
```

### D1566 — Une page sans son pack dit quel pack installer

Constat : `../journal/ui-information-architecture-2026-12-27.md` §5. Des entrées propres à un métier (Terminaux MT5, Mélanges fluides, Firmware custom) sont visibles dans toute org.

Choix de Shan (2026-12-27) : le menu garde toutes ses entrées.

- Une page peut déclarer le pack ou le kit qui la porte.
- Sans ce pack ou ce kit dans l'org, la page doit montrer un état vide. Il nomme le pack et il ouvre la page « Packs » pour l'installer.
- Une page du socle ne déclare aucun pack.
- La garde de droit (`state::access::can`) reste en plus.

Choix de Shan (2026-12-27), page par page :

| Page | Pack qui la porte |
|---|---|
| Terminaux MT5 | `trading_accounts` |
| Mélanges fluides, Vision Lab, Empreintes vocales, Studio de visites, Firmware custom | socle, aucun pack |

Les quatre pages du socle gardent leurs données dans leurs propres tables, pas dans l'ontologie. Un pack pour elles dupliquerait ces données ou forcerait une réécriture, sans gain (Shan, 2026-12-28). Si une de ces pages passe un jour sur l'ontologie, son pack arrive avec elle.

Choix de Shan (2026-12-27) : le front tient la clé du pack de chaque page. Le composant `components/pack_gate.rs` (`PackGate`) lit la liste des packs de l'org (`ontology_packs_list`). Si le pack existe sans être installé, il montre l'état vide. Si la liste est illisible ou si le serveur n'offre pas le pack, la page s'affiche.

État : Terminaux MT5 est livré, derrière `trading_accounts`. Le détail d'un terminal n'est pas gardé.

### D1572 — Des noms de menu qui ne se confondent pas

Constat : `../journal/ui-information-architecture-2026-12-27.md`. Des entrées du menu ont des noms proches pour des notions différentes.

Choix de Shan (2026-12-28, sur maquettes) : seuls les noms changent. Les routes, les clés et l'API restent.

| Avant | Après (fr) | Après (en) |
|---|---|---|
| Appareils et agents | Appareils | Devices |
| Agents navigateur | Extensions navigateur | Browser extensions |
| Sites web | Sites collectés | Collected sites |
| Modèles | Modèles de vision | Vision models |
| Décisions de modèles | Décisions de marché | Market decisions |

« Extension navigateur » et « Décision de marché » remplacent leurs anciens noms partout dans l'UI. La garde du lexique refuse les anciens noms. « Site web » reste le mot pour un site en général.

Choix de Shan (2026-12-28), dans le même lot :

- Scanner quitte le menu. C'est un bouton de la page Étiquettes QR. La route `/scan` reste.
- Un modèle du Catalogue d'appareils ouvre Appareils, avec une recherche sur ce modèle.
- Dans l'onglet Provenance d'un objet, l'auteur d'un changement est un lien quand il nomme un flow, un pipeline ou une proposition. Les autres auteurs restent du texte.

## 8. Coquille d'éditeur (`EditorShell`)

`EditorShell` (`components/editor_shell/`) porte le chrome des éditeurs plein écran. Chaque éditeur garde sa page, son état (`EditorCx`) et son canevas. Utilisateurs actuels : flows, tableaux de bord, visites, espace d'un dossier, compétences d'agent, studio de pipelines, studio de sites web, fonctions, firmware personnalisé, agents, environnements d'agent.

```mermaid
---
config:
  layout: elk
---
flowchart TD
  shell["EditorShell"] --> bar["Barre"]
  bar --> left["Retour · nom · StatusChip"]
  bar --> right["Version · extra_chips · actions"]
  shell --> banner["banner"]
  shell --> body["Corps plein écran"]
  body --> canvas["canvas"]
  body --> pal["palette : PalettePopover"]
  body --> tools["tools : FloatingPanel"]
  body --> insp["inspector : InspectorPanel"]
  body --> empty["Invitation d'état vide"]
```

| Composant | Rôle |
|---|---|
| `EditorShell` | barre en trois zones, bandeau, corps plein écran (canevas dans `div.absolute.inset-0`, palette en `left-4 top-4`, outils en `left-[4.5rem] top-4`, inspecteur à droite) |
| `StatusChip` / `Chip` | point coloré + libellé (`StatusTone` Green/Amber/Red/Slate/Purple) ; chip de version neutre `v{n}` ; chips annexes (modifié, version ancienne avec `on_remove`) |
| `PalettePopover` | bouton `+` puis popover avec recherche ; items `PaletteItem` (clé, libellé, `PaletteIcon`) ; sans backdrop, pour que le glisser d'un modèle (D41) atteigne le canevas |
| `InspectorPanel` | absent sans sélection ; `absolute inset-y-0 right-0 w-80` ; fermeture par croix ou Échap ; le formulaire reste à l'éditeur |
| `FloatingPanel` | panneau annexe dans le slot `tools` (étages du studio, mode liaison, compteur) |
| `EditorDock` | barre du bas d'un éditeur de code : une ligne d'état toujours visible, la sortie repliée dessous (compilation, build) |
| `LogView` | journal d'un outil, une ligne colorée par ligne : erreur, avertissement, succès |
| `FunctionCodeEditor` | éditeur de code coloré, qui remplit son parent. `CodeLang::of_path` choisit la langue d'un fichier par son nom (Dockerfile, Python, YAML, shell, JavaScript, C++) |

**Contrat** :

- Les slots sont des `Element` (`palette`, `tools`, `inspector`, `banner`, `extra_chips`, `actions`), jamais une struct de configuration. `#[component]` dérive `PartialEq` champ par champ, et `Element`/`Callback` le supportent.
- La page hôte monte l'éditeur hors de `ListLayout`.
- Le canevas a une racine `relative h-full w-full`. La coquille mesure `h-[calc(100dvh-4rem)] lg:h-screen`.
- Les clés `eshell-*` traduisent le chrome. L'éditeur traduit son contenu (`flows-palette-*`, `lib-kind-*`, `studio-add-*`).

### Créer et renommer

```mermaid
sequenceDiagram
  actor U as Utilisateur
  participant L as Liste
  participant API as API
  participant E as Éditeur
  U->>L: « + Nouveau »
  L->>API: POST, nom daté
  API-->>L: objet créé
  L->>E: ouvre l'éditeur
  U->>E: clic sur le titre, Entrée
  E->>API: PATCH (contenu + nom)
  API-->>E: nouvelle version
```

- **Création immédiate** : sans modale, « + Nouveau » crée l'objet avec un nom daté (`flows-default-name`, `db-default-name`, `studio-default-name`, heure locale par `util::now_label()`).
- **Renommage** : si l'éditeur passe `on_rename` (avec `can_write`), le titre devient éditable. Entrée ou la perte du focus valide, Échap annule.
- Renommer réutilise le PATCH de sauvegarde. Renommer enregistre donc l'état courant et crée une version. Pour un tableau de bord, c'est une publication (D24).

### Statut d'un flow

```mermaid
stateDiagram-v2
  [*] --> Brouillon
  Brouillon --> Deploye: déployer
  Deploye --> ARedeployer: version enregistrée ≠ déployée
  ARedeployer --> Deploye: déployer
  Deploye --> Erreur: last_error du runtime
  Deploye --> Arrete: arrêter
  Arrete --> Deploye: déployer
```

Le chip d'un flow fusionne le statut en base et la santé du runtime. Erreur est rouge, Déployé vert, « Déployé · à redéployer » ambre, Arrêté et Brouillon gris. L'infobulle montre `pid · vN — last_error`. Un tableau de bord affiche `Live`. Une visite affiche `Publié · vN` ou `Brouillon`.

### Échap

```mermaid
---
config:
  layout: elk
---
flowchart LR
  esc["Échap"] --> f{"Focus"}
  f -- recherche palette --> c1["Ferme le popover"]
  f -- canevas --> c2["Désélectionne"]
  f -- champ d'inspecteur --> c3["Ferme l'inspecteur<br/>(bubbling)"]
```

Échap n'a pas de listener global. Chaque zone gère sa propre touche.

## 9. Formatage du front

Tout le code du front est formaté par deux outils. La CI vérifie le résultat.

| Outil | Formate | Ignore |
|---|---|---|
| `cargo fmt` (rustfmt) | tout le Rust | l'intérieur des macros `rsx!` |
| `dx fmt` (dioxus-autofmt 0.8.0-alpha.4, épinglé en CI) | l'intérieur des `rsx!` : arbre, attributs, `x: x` → `x`, corps des closures | le Rust hors `rsx!` |

```mermaid
---
config:
  layout: elk
---
flowchart TD
  start["task fmt"] --> py["rsx_fmt.py<br/>dx par stdin/stdout"]
  py --> fix{"Point fixe ?"}
  fix -- non --> keep["Fichier intact,<br/>signalé"]
  fix -- oui --> com{"Commentaires<br/>identiques ?"}
  com -- non --> keep
  com -- oui --> tok{"Tokens identiques ?"}
  tok -- non --> keep
  tok -- oui --> write["Écrit le fichier"]
  write --> cargo["cargo fmt --all"]
```

- `task fmt` formate : le `rsx!` gardé, puis `cargo fmt --all`. L'ordre converge vers un état accepté par les deux outils.
- `task fmt:check` vérifie sans modifier. C'est la garde du job CI `fmt` (bloquant).
- Le contrôle des tokens admet seulement les normalisations légitimes : virgules, `r#`, `x: x`, accolades autour d'un bras de `match` ou d'un corps de closure.

**Attention :** ne lancez jamais `dx fmt` à la main sur le dépôt. Il déplace ou duplique des commentaires, perd des tokens ou ne converge jamais. `dx fmt --check` réécrit les fichiers malgré son nom (et sort en 0 avec `-f`).

### Constructions refusées et leur réécriture

Quand `task fmt` refuse un fichier, la cause est presque toujours une construction de cette liste. `dx` doit alors réimprimer un gros morceau de Rust dans un `rsx!`. Écrite dans la forme que `dx` produirait, la construction ne bouge plus.

| # | Construction | Réécriture |
|---|---|---|
| 1 | `{match x { A => rsx! {…}, B => rsx! {…} }}` en bloc d'expression dans le balisage ; `{ if c { rsx!{…} } else { rsx!{} } }` | `if let Some(v) = x { … } else { … }` natif pour un `Option` à deux bras ; sinon un `match` au niveau du balisage, sans accolades englobantes ; `if c { … }` natif |
| 2 | Lecture d'une ressource dans le balisage (`{match &*res.read() {…}}`) | calculer la valeur dans un `let` avant le `rsx!`, puis `if`/`for` natifs |
| 3 | Expression multi-ligne en valeur d'attribut (`a \|\| b` sur plusieurs lignes, `.iter().map(…).collect()`) | extraire dans une fonction ou un `let` ; l'attribut tient sur une ligne |
| 4 | Corps de handler non canonique : `let P = e else { return; };` ou `if c { return; }` sur une ligne, tuple long dans un `let … else` | écrire sur plusieurs lignes comme rustfmt (`else {` / `return;` / `};`) |
| 5 | `sig.with_mut(\|s\| { … })` multi-ligne | `sig.write()` : `let mut set = expanded.write(); if !set.remove(&k) { set.insert(k); }` |
| 6 | Gros handler que rien ci-dessus ne débloque | le sortir dans `let on_x = move \|e\| { … };`, l'attribut devient `onx: on_x` |
| 7 | Bras de `match` dont le corps est un autre `match` multi-ligne (`A => match y { … },`) | `A => {` / `match y { … }` / `}` |
| 8 | `if c { … } else { … }` trop long pour une ligne en valeur d'attribut (dx 0.8 le coupe et peut perdre le `else` ou déplacer des commentaires) | calculer la valeur dans un `let` avant le `rsx!`, ou des constantes courtes (`if on { SIGNAL } else { SIGNAL_SOFT }`) ; pour une classe, interpoler la partie variable (`"… {dim}{toggle_class}"`) |
| 9 | Enfant `if c { {a} } else { {b} }` dont les branches sont des blocs d'expression | une seule expression : `{if c { a } else { b }}` |
| 10 | Ligne Rust d'une closure plus longue que ce que rustfmt garde (dx 0.8 ajoute la ligne coupée sans retirer l'ancienne) | écrire la ligne déjà découpée comme rustfmt |

Un commentaire dans l'une de ces constructions rend le défaut visible (commentaire déplacé ou dupliqué). La construction est la cause, pas le commentaire. Ces constructions rendent aussi le balisage dur à lire : la garde pousse vers des composants plus plats.

### Clés de remontage

Dioxus lit une `key:` seulement sur le premier nœud racine d'un corps de modèle. Un corps de modèle est la racine d'un `rsx!`, le corps d'un `for`, d'un `if` ou d'un `else`, ou les enfants d'un composant. Ailleurs, la clé compile mais ne remonte rien.

- Pour remonter un nœud enfant d'un élément, enveloppez ce nœud dans son propre bloc : `div { { rsx! { Child { key: "{id}", … } } } }`.
- `rsx_key_guard.py` signale toute clé ignorée. `task fmt:check` et le job CI `fmt` l'exécutent (bloquant).

### Icône dans un SVG

Une icône de `components/icons.rs` (et `IconView`) est un `<svg>`, avec une taille donnée par des classes Tailwind (`h-4 w-4`). Dans un autre `<svg>` (canevas d'un flow, graphe d'un pipeline), Chrome ignore la largeur et la hauteur CSS de ce `<svg>` imbriqué. L'icône remplit alors tout le canevas.

- Dans un SVG, enveloppez l'icône dans `svg { x, y, width: "16", height: "16", … }`. N'utilisez pas `g { transform }` : un groupe ne donne pas de taille.
- Dans le HTML, la classe suffit.

### Panic de placement (Dioxus 0.8.0-alpha.4)

Dioxus 0.8.0-alpha.4 panique quand un `if` disparaît dans le même rendu où des enfants imbriqués d'un composant changent de modèle. Le message est `index out of bounds` dans `dioxus-vdom` `mount.rs:233` ou `mount.rs:242`. En build release, la console montre seulement `RuntimeError: unreachable`, et la page ne répond plus.

- Le contexte de diff garde seulement le cadre courant et son parent. Le placement d'un nœud plus profond lit l'ancien VNode d'un ancêtre, avec des montages déjà neufs.
- En contournement, `ListLayout` (`components/crud/layout.rs`) enveloppe ses enfants dans un `div` de classe `contents`. Aucun `if` du gabarit n'est alors voisin direct du contenu qui change (liste vers éditeur, changement d'onglet).
- Le ticket DioxusLabs/dioxus#6200 décrit le bug. La PR DioxusLabs/dioxus#6201 le corrige : le contexte garde tous les cadres en cours de diff.
- Pour trouver le composant d'un nouveau panic, utilisez un build debug et une copie locale de `dioxus-vdom` en `[patch.crates-io]`. Dans `find_element_in_roots`, faites paniquer avec `template().strings()` du VNode et du montage. Puis lancez le spec e2e de la page.

## 10. Interfaces

| Élément | Valeur |
|---|---|
| Jetons, classes `.pnex-*`, `.th`/`.td` | `crates/pnex-frontend/style/tailwind.css`, `style/dark.css`, `style/fonts.css` |
| Primitives | `crates/pnex-frontend/src/components/ui.rs`, `components/crud/`, `components/modal.rs` |
| Coquille d'éditeur | `crates/pnex-frontend/src/components/editor_shell/` |
| Gardes | `src/design_guard.rs`, `src/lexicon_guard.rs`, `e2e/tests-android/layout.spec.ts` |
| Catalogue d'étiquettes | `GET /api/v1/resources/labels/catalog` |
| Recherche par étiquette | `GET /api/v1/resources/search` |
| Stockage local | `pnex.theme`, `pnex.sidebar_rail` |
| Design system des maquettes | `crates/pnex-frontend/design-system/` : `build.py` génère `project/` depuis `style/` et `assets/`. `task design-system` régénère, `task design-system:check` vérifie. Le dossier se publie dans l'artefact « PNeX » de type Design System sur claude.ai, en lecture seule (`editing: code`). |
| Formatage | `task fmt`, `task fmt:check`, `crates/pnex-frontend/scripts/rsx_fmt.py`, `crates/pnex-frontend/scripts/rsx_key_guard.py` |

## 11. Reste à faire

- D221, choix de Shan du 2026-12-31 :
  - les versions nommées d'une Page passent au composant commun. Il reçoit un mode « diff par blocs ». À coder.
  - les versions figées d'un projet du Lab restent hors du composant commun : ce sont des exports de données, pas un historique d'édition.
- D220 : `WindowPicker` partagé absent. `pages/streams/review.rs` porte un raccourci.
- D224 : composant `Badge` partagé absent (`components/badges.rs` garde des badges par phase). `EmptyState` existe seulement en local dans `pages/lab/workspace.rs`.
- D222 : éditeurs à migrer sur `EditorShell` : annotations, Pages, Studio, type d'ontologie, pinout.
- D223 : passer les autres pages au `SideDrawer`, page par page avec Shan. Restent à décider : les colonnes fixes des éditeurs (pipelines, sites, prompts, relecture média), les enregistrements et segments d'un flux (modales, la fiche doit les porter en onglets), les enregistrements d'une caméra.
- Lexique : renommer « Contrôle » / « Check » de D576 en « Règle de qualité » / « Quality rule » (choix de Shan, 2026-12-31). Le lexique §7, les deux `.ftl`, les fiches `assistant-kb` et `lexicon_guard.rs` changent dans le même commit. « Vérification » / « Check » reste à D426.
- Revue sombre : visionneuses 360/splat et carte avec un fond configuré, au cas par cas.
- Captures de la documentation et du site à refaire.
- Une caméra-appareil apparaît aussi comme source dans « Flux ». « Caméras » garde seulement la configuration du matériel (choix de Shan, 2026-12-31, lié à D223). À coder.
- Panic de placement Dioxus (§9) : quand une version de Dioxus contient la PR #6201, retirez le `div` `contents` de `ListLayout`, puis relancez la suite e2e. Le panic vu à l'ouverture d'un flow sur dev.pnex.io n'est pas tracé : vérifiez-le après cette montée de version.
- D1565 : un appareil renommé n'est plus cité par les documents qui gardent son ancien identifiant. Le panneau ne les montre pas.
- Noms proches dans le menu, à trancher par Shan : Règles et Règles de détection. Applications, Tableaux de bord et Graphiques se recouvrent en partie.
- Pages sans issue (Caméras, Notifications…) : pas de lien évident. Choix de Shan à faire, page par page.
- Choix de Shan : une liste empilée sur téléphone (un bloc par ligne) au lieu d'une table, si la règle 8 ne suffit pas sur un écran.
