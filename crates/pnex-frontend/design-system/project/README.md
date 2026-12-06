# PneX

Un poste de contrôle pour les données. Le fond est calme. La couleur dit une seule chose à la fois (ISA-101).

Ce design system est la copie lisible de l'identité de l'app. La source est le code du dépôt `pnex-rust` : `crates/pnex-frontend/style/tailwind.css` (jetons), `style/dark.css` (mode sombre), `components/ui.rs` (primitives), `components/graph_style.rs` (graphes). La règle complète est `docs/architecture/design-system.md`. Une valeur ne se change jamais ici : on change le code, puis on relance `task design-system`.

## Pour une maquette

Toute maquette, tout deck et tout croquis PneX part de ce système. Une maquette qui invente une couleur ou une police sort de l'identité et ne se porte pas dans le code.

- **Couleurs** : seulement les jetons `--color-*`, avec les mêmes noms que dans l'app. Jamais de bleu (`blue-*`), d'indigo, de violet vif ni de dégradé.
- **Police** : IBM Plex Sans (400, 500, 600). IBM Plex Mono seulement pour le code, les clés et les identifiants. Pas d'Inter, pas de Space Grotesk, pas d'Atkinson.
- **Tailles** : seulement l'échelle `text-xs` … `text-3xl`. Libellés en casse de phrase : jamais de majuscules ni d'espacement de lettres.
- **Ombres** : aucune sur une surface. Une surface a un filet de 1 px `color-line`. Seuls le bouton flottant `+`, les menus et les modales ont une ombre.
- **Thèmes** : clair d'abord. La même maquette doit tenir en sombre (`data-theme="dark"`).
- **Mots** : ceux du lexique de l'UI (`design-system.md` §7), en français.

## Les quatre rôles de la couleur

| Rôle | Jeton | Sens |
|---|---|---|
| Signal | `color-signal` (cyan, le point du logo) | interactif, sélectionné ou vivant : lien, focus, sélection, donnée qui bouge |
| Repère | `color-mark` (vermillon, le X du logo) | l'endroit où l'utilisateur est dans la navigation, rien d'autre |
| Encre | `color-ink` | l'action principale : un seul bouton plein par écran |
| État | `color-ok`, `color-idle`, `color-warn`, `color-alarm` | toujours doublé d'une forme (rond, losange, triangle) et d'un texte |

Le reste est neutre : `color-ground` (fond), `color-rail` (barre latérale), `color-surface` (panneaux), `color-line` et `color-line-strong` (filets), `color-slate` (texte secondaire). L'échelle `color-gray-*` est le gris acier de l'app. L'échelle `color-signal-*` remplace le bleu.

## Graphes (flows, pipelines, lignage)

Un seul rendu pour tous les graphes (D1111) :

- fond `color-ground` avec une trame de points de 16 px, jamais de quadrillage ;
- nœud : carte `color-surface`, filet `color-line`, rayon `radius-md`, sans ombre ; icône du kind dans une tuile de 32 px teintée par la famille, nom en 13 px, kind en mono 11 px ;
- six familles (`color-family-source`, `-transform`, `-ai`, `-data`, `-action`, `-display`), chacune avec son fond `-soft`. La teinte colore seulement la tuile, jamais l'état ;
- lien : segments droits à angle droit, coude arrondi de 8 px, trait de 1,5 px `color-gray-400`, sans flèche ni couleur de type ; port : cercle de 7 px ;
- un flow se lit de gauche à droite, les étapes d'un pipeline de haut en bas.

## Primitives

Les fiches de `components/` reproduisent les constantes de `ui.rs` : boutons (`BTN_PRIMARY`, `BTN_SECONDARY`, `BTN_GHOST`, `BTN_DANGER`), champ (`INPUT`, `FIELD_LABEL`, `FIELD_HELP`, `FIELD_ERROR`), onglets (`TAB_BAR`), `StateMark`, `LabelTag`, nœud de graphe. Ce sont des rendus statiques : l'app est en Dioxus (Rust), pas en React.

## Mouvement

Le mouvement répond seulement à un geste de l'utilisateur : entrée ≤ 300 ms, `transform` et `opacity` seulement, courbe `cubic-bezier(0.23, 1, 0.32, 1)`. Jamais d'animation sur la navigation, les valeurs live, les tables ni les onglets. La seule marque de chargement est la gerbe du logo.

## Logos

`assets/Logos/` : `logo.png` (fond clair), `logo-light.png` (fond sombre), `logo-mark.png` (marque seule). Les logos sont des copies exactes de `crates/pnex-frontend/assets/`.

## Polices

IBM Plex Sans et IBM Plex Mono, sous-ensemble latin, licence SIL OFL 1.1 (`fonts-OFL.txt`).
