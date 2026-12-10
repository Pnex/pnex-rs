# Audit du front du 2026-12-06 : identité visuelle et regard du débutant

Cet audit compare le front (`crates/pnex-frontend`) au système de design (`docs/architecture/design-system.md`). Il est en lecture seule et ne change aucun code. Il a deux angles :
- **Identité** : jetons (§2), primitives (§4), règles d'une page (§6), mouvement et téléphone.
- **Débutant** : un utilisateur qui ne connaît pas la stack lit les libellés de l'UI (`locales/fr-FR.ftl`).

Commit lu : `c94837ae`, plus l'arbre de travail non commité du même jour. La partie 1 vient d'une lecture du code (grep, puis relecture des lignes citées). La partie 2 vient du rendu dans Playwright. Elle se remplit à chaque tour de la boucle.

**Attention :** cet audit est un survol. Avant de corriger un constat, l'agent relit les lignes citées et vérifie le rendu en clair et en sombre, en desktop et à 390 px. Un constat faux se marque « rejeté » avec sa raison. Les numéros de ligne peuvent avoir bougé.

`design_guard.rs` contrôle déjà `blue-*`, `uppercase`, `tracking-wide*`, `text-[Npx]`, `dark:` sur une teinte et les spinners faits main. Les constats ci-dessous sont hors de sa portée.

## Suivi

| # | Statut | Commit | Note |
|---|---|---|---|
| 1 | corrigé | `38310b2c` | Classe `scene` (`dark.css`) : `white` et les gris gardent leurs valeurs de jour sur un média. 17 scènes en `scene bg-black`. Les fonds inversés (boutons, pastilles, consoles) passent en `bg-ink`. `design_guard` refuse `bg-gray-900` et un `bg-black` sans `scene`. `gate.rs` et `server_url.rs` : fond retiré, caché par le dégradé. |
| 2 | corrigé | `38310b2c` | `system.rs` (2), `notifications.rs`, `trust_ca.rs` composent `Modal` et `MODAL_FOOTER`. |
| 3 | corrigé | `38310b2c` | Classes de `PANEL` dans 10 fichiers : Système, Statut plateforme, Flux, Événements, Modèles, envois de notifications, rétention de l'assistant. |
| 4 | corrigé | `38310b2c` | Jetons `cat-1` … `cat-8` dans `tailwind.css` et `dark.css`. Les 6 palettes y passent. Les états de Vision Lab et des cartes Maison passent par `ok` / `warn` / `idle` / `alarm` / `signal`. Les palettes des cadres de détection (Vision Lab, modèles, caméras) restent en hex : elles se dessinent sur une photo. |
| 5 | corrigé | `38310b2c` | `pipelines/modes.rs` et `cases/workspace/palette.rs` composent `TAB_BAR` / `TAB` / `TAB_ACTIVE`. |
| 6 | corrigé | `38310b2c` | `lg:opacity-0 lg:group-hover:opacity-100 focus:opacity-100`. |
| 7 | corrigé | `38310b2c` | 6 textes en `gray-500`. Rejeté pour `media/preview.rs:284` et `poi_preview.rs:221` : ils sont sur une scène noire, où `gray-400` contraste mieux. |
| 8 | corrigé | `38310b2c` | `transition-[width]`. |
| 9 | rejeté | | Choix de Shan (2026-12-10) : accepté tel quel. Un bouton plein par étape d'assistant est conforme. Au rendu, Tableaux de bord, Médias et Système montrent un seul bouton plein. Statut plateforme : ses boutons « Enregistrer » sont sous la ligne de flottaison, le tour ne les a pas vus. L'assistant d'ajout d'appareil montre un bouton plein par étape (lecture du code). |
| 10 | corrigé | `38310b2c` + suivant | 291 `rounded` nus → `rounded-md`. `design_guard` refuse `rounded` nu. Les marques de moins de 12 px gardent `rounded-sm`. Les 228 `rounded-full` sont hors de ce choix : la règle §2 les admet pour les états, avatars, interrupteurs et bouton flottant. |
| 11 | corrigé | `38310b2c` | 12 libellés en « service de mesures », « serveur de connexion », « cache live ». Règles `lexicon_guard` (FR et EN), avec exception pour `system-`, `admin-`, `err-o2-` et `toast-system-`. |
| 12 | corrigé | `38310b2c` | 67 libellés en « appareil », avec élision. Les routes, clés et variables `{ $device }` gardent `device`. Règle `lexicon_guard`, avec exception pour `pins-not-provisioned`, qui cite `/ws/device`. |
| 13 | corrigé | `38310b2c` | Ligne au lexique. Définition dans l'aide du panneau Debug (`flows-debug-hint`) : l'éditeur n'a pas de panneau d'aide générale. |
| 14 | corrigé | ce commit | Nouveau (rendu) : Organisation courante montre 4 boutons pleins (Renommer, Inviter, Ajouter un fournisseur, Ajouter un fournisseur géo). « Ajouter un membre » reste plein, les trois autres passent en `BTN_SECONDARY`. |
| 15 | corrigé | ce commit | Nouveau (rendu) : « Pipelines ETL » en sous-titre de Flows, et « flux ETL » dans Mélanges |
| 16 | traité | | Choix (2026-12-10, laissé à Claude par Shan) : texte seul. Une phrase d'action dans chaque clé `*-empty` des deux `.ftl`, sans bouton dans `ListStates`. Fait pour 12 listes à bouton de création sur le même écran (flows, fonctions, tableaux de bord, secrets…). Les autres clés `*-empty` disent un résultat de recherche, une période ou un état sans geste possible. `orgs-empty` sert à plusieurs pages : elle reste telle quelle. Nouveau (rendu) : 26 écrans vides disent seulement « Aucun … » sans geste proposé |

## 1. Lecture du code

### À corriger

| # | Constat | Où | Correctif proposé |
|---|---|---|---|
| 1 | La scène des médias devient claire en mode sombre. `dark.css` miroite `gray-900` en `#e6ebf0`. Une vidéo ou une image s'affiche donc sur un fond presque blanc. Le même rôle utilise `bg-black` dans 23 autres endroits. | `components/annotated_media.rs:159,161,354,356`, `pages/annotations.rs:498,874`, 21 fichiers au total (`grep -rn 'bg-gray-900' src`) | Remplacer `bg-gray-900` par `bg-black` sur toute scène de média. Ajouter `bg-gray-900` comme fond à `design_guard`, avec une exception motivée. |
| 2 | Quatre modales sont faites à la main au lieu de `components/modal.rs`. Elles n'ont ni l'entrée animée, ni la feuille du bas sur téléphone, ni `MODAL_FOOTER`. | `pages/system.rs:641,712`, `pages/notifications.rs:603`, `pages/trust_ca.rs:23` | Composer `Modal` (ou `FormDialog`). Supprimer le fond `fixed inset-0` local. |
| 3 | Les panneaux de Système et de Statut plateforme portent une ombre et `bg-white` en dur. La règle `PANEL` dit « surface plate à filet, pas d'ombre ». Ces deux pages ne ressemblent donc pas aux autres réglages. | `pages/system.rs:156,212,434`, `pages/admin_status.rs:98` | Utiliser `ui::PANEL` plus le padding. |
| 4 | Six palettes de couleurs de catégorie sont écrites en hex Tailwind d'origine (`#f59e0b`, `#10b981`, `#8b5cf6`…). Elles ne passent pas par `var(--color-…, #hex)` (règle 6) et ne suivent pas le mode sombre. Les états de Vision Lab (à faire, fait…) utilisent ces hex au lieu des jetons `ok` / `warn` / `idle`. | `pages/media/review.rs:29,226`, `components/ontology/mod.rs:268`, `components/surface/home_card.rs:320`, `pages/lab/timeline.rs:155`, `components/board_pinout_editor/view.rs:86` | Une seule palette de catégories, en jetons (`--color-cat-1` … `-8`), dans `tailwind.css` et `dark.css`. Les états passent par `ok` / `warn` / `idle` / `alarm`. |
| 5 | Deux barres d'onglets sont faites à la main. Pipelines montre un contrôle segmenté à ombre, et le panneau d'ajout d'un dossier montre des boutons. Les autres pages montrent un onglet souligné. | `pages/pipelines/modes.rs:53`, `pages/cases/workspace/palette.rs:293` | Composer `TAB_BAR` / `TAB` / `TAB_ACTIVE`. |
| 6 | Le bouton de suppression de la bibliothèque de l'éditeur de tableau de bord apparaît seulement au survol (`opacity-0 group-hover:opacity-100`). Au doigt, il est invisible (règle 10). | `components/dashboard_editor/library.rs:333` | Le garder visible sous `lg` (`lg:opacity-0 lg:group-hover:opacity-100`). |

### Améliorations souhaitables

| # | Constat | Où | Correctif proposé |
|---|---|---|---|
| 7 | Huit textes secondaires sont en `text-gray-400`. La règle 5 dit que ce gris échoue au contraste dans les deux thèmes. | `pages/media/preview.rs:284`, `pages/media/detail.rs:638`, `components/poi_preview.rs:57,96,221`, `pages/shell.rs:1211`, `pages/ontology/object.rs:727`, `pages/ontology/session.rs:80` | Passer en `text-gray-500`. Les icônes (`shell.rs:959`, `media/mod.rs:394`) peuvent rester. |
| 8 | La barre de progression de l'entraînement utilise `transition-all`. Le mouvement autorisé touche seulement `transform` et `opacity`. | `pages/lab/training.rs:286` | `transition-[width]` ou, mieux, `scale-x` sur un `transform`. |
| 9 | Des fichiers composent beaucoup de `BTN_PRIMARY` : l'assistant d'ajout d'appareil (8), Statut plateforme (6), Vision Lab (6), Tableaux de bord (5). La règle 7 permet un seul bouton plein par écran. Il faut voir au rendu si plusieurs boutons apparaissent ensemble. | `components/device_wizard/mod.rs`, `pages/admin_status.rs`, `pages/lab/workspace.rs`, `pages/dashboards.rs` | Garder un seul bouton plein par écran. Les autres passent en `BTN_SECONDARY`. |
| 10 | Le rayon `rounded` (4 px) apparaît 299 fois, y compris dans `LabelTag` (`ui.rs:67`). §2 donne 6 px pour un contrôle et 8 à 10 px pour une surface. Il ne dit rien des petits éléments (étiquette, badge, puce de code). `rounded-full` apparaît 228 fois, alors que la pastille ronde sert seulement aux états. | tout `src/` | Remplacer `rounded` par `rounded-md` (6 px) partout hors surfaces. Écrire la règle dans §2. Faire refuser `rounded` nu par `design_guard`. |

### Regard du débutant (libellés)

| # | Constat | Où | Correctif proposé |
|---|---|---|---|
| 11 | L'UI nomme les briques de l'infrastructure. Un utilisateur ne sait pas ce qu'est OpenObserve (19 libellés), « O2 » (3) ou Rauthy (2). Par exemple, « Aucune série dans le catalogue télémétrie (O2 indisponible ?) » ou « Données de télémétrie (OpenObserve) ». | `fr-FR.ftl:205,670,1274,2359,2423-2425,2511-2531` et les clés `en-US` jumelles | Écrire un mot de fonction (« service de mesures », « serveur de connexion »). Le nom du produit reste sur les pages d'admin plateforme seulement. Ajouter une ligne au lexique et une règle à `lexicon_guard`. |
| 12 | 63 libellés français disent « device », alors que le menu dit « Appareils et agents » et « Catalogue d'appareils ». Un débutant voit deux noms pour la même chose. `lexicon_guard` ne contrôle pas ce mot. | `fr-FR.ftl` (`grep -nE '^[a-z0-9-]+ = .*\bdevices?\b'`), par exemple `:163,230,286,317,344` | Ajouter la ligne « Appareil / Device » au lexique §7 et la règle à `lexicon_guard`. Puis remplacer « device » par « appareil » dans le texte français. |
| 13 | 55 libellés de l'éditeur de flows disent « payload » et 54 disent « JSON », sans explication. Le public des flows est technique, mais le mot n'a pas de ligne au lexique. | `fr-FR.ftl:608-745,1821-1999` | Garder « payload » comme terme technique. Ajouter sa ligne au lexique et sa définition dans l'aide de l'éditeur de flows. |

### Contrôlé et trouvé sain

- `blue-*`, majuscules, espacement de lettres, tailles arbitraires : `design_guard` les refuse, et aucun n'a été trouvé.
- Glisser : le canevas de flows utilise les événements `pointer*`. Le seul `onmousedown` (`canvas.rs:241`) bloque la sélection de texte.
- « Jeu de données » : 7 libellés, tous dans Vision Lab, qui est une exception écrite du lexique.
- 57 pages composent `ListLayout`. Les 6 `h1` hors du socle sont des pages qui ne sont pas des listes (connexion, 404, éditeur, carte).

## 2. Rendu dans Playwright

Tour du 2026-12-06 au soir, serveur de dev sur `localhost:5150`, org `E2E` (vide), interface en français. Les 33 routes de `e2e/src/routes.ts` ont été ouvertes en clair et en sombre, à 1600 px et à 390 px : 132 captures. Le thème est posé sur `data-theme` après le chargement. La spec temporaire `e2e/tests/_ds_tour.spec.ts` est supprimée après le tour.

Mesures sur chaque capture :
- **Défilement horizontal à 390 px** : aucun, sur les 33 routes.
- **Boutons pleins visibles** : un au plus partout, sauf Organisation courante (constat 14).

Constats nouveaux :

| # | Constat | Où | Correctif proposé |
|---|---|---|---|
| 14 | Organisation courante montre 4 boutons pleins sur un écran (Renommer, Inviter, Ajouter un fournisseur, Ajouter un fournisseur géo). La règle 7 permet un seul bouton plein par écran. | `/orgs/current` (`pages/orgs.rs`, `components/llm_providers.rs`, `components/geo_providers.rs`) | Garder « Inviter » plein. Les trois autres passent en `BTN_SECONDARY`. |
| 15 | Le sous-titre de Flows dit « Pipelines ETL ». Le lexique réserve « Pipeline » à un autre concept (D934). « ETL » est du jargon pour un débutant. Mélanges dit aussi « flux ETL ». | `flows-subtitle`, `mixtures-subtitle` | Corrigé : « Créez, éditez et déployez vos flows », « utilisables dans les flows ». |
| 16 | Un écran vide dit « Aucun flow pour l'instant » sans dire quoi faire. 26 clés `*-empty` de `fr-FR.ftl` ont cette forme. | par exemple `flows-empty` | Une phrase d'action par écran vide (« Créez un flow avec Nouveau flow »). À trancher : texte seul, ou bouton dans `ListStates`. |

Contrôlé et trouvé sain au rendu :
- Statut plateforme et Système en sombre : panneaux plats à filet, sans ombre (constat 3).
- Le menu, les listes et les champs suivent le thème sombre.

Non vu au rendu :
- Les scènes de média (constat 1) : l'org `E2E` n'a ni média, ni caméra, ni modèle. Le contrôle repose sur `design_guard`.
- Les éditeurs plein écran et les modales : le tour ouvre seulement les routes.

Environnement : Rauthy signe ses jetons avec l'émetteur `https://192.168.1.185:8443/auth/v1/`, alors que `deploy/edge/edge.env` règle le serveur sur `https://shan-hapster.home`. Le serveur a donc rejeté les jetons (`invalid issuer`). Le tour a tourné avec `RAUTHY_ISSUER_URL=https://192.168.1.185:8443`. Il faut aligner `PUB_URL` de Rauthy et `edge.env`.

## 3. Non lu

- Les éditeurs plein écran (flows, tableau de bord, firmware, visites) n'ont pas été comparés en détail à `EditorShell` (§8).
- Le fichier `en-US.ftl` n'a pas été relu pour lui-même.
- `pages/showcase.rs` est exclu : c'est la vitrine des primitives.
