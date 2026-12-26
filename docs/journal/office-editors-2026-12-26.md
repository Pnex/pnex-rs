# Éditeurs bureautiques WASM : essai d'intégration (2026-12-26)

Banc jetable, hors du dépôt, avec les versions web publiées sur GitHub. Rendu logiciel, sans carte graphique. Fichiers d'essai minimes : un classeur de trois cellules avec une formule, un document d'une phrase accentuée. Doc : `office-files.md`.

| Essai | Résultat |
|---|---|
| Quatre éditeurs en iframe de même origine, Chromium | prêts en 3,6 à 4,6 s |
| GridCraft 0.20.0, page d'édition dans une iframe d'une autre origine, Chromium | `A1` passe de 40 à 100, la formule passe de 42 à 102, octets reçus par le serveur |
| WordCraft 0.22.0, même montage | texte inséré, accents intacts |
| WordCraft, même montage avec `sandbox="allow-scripts"` | même résultat ; préférences et polices ajoutées non gardées |
| GridCraft dans WebKitGTK 2.52.6, app en `dioxus://`, éditeur en `pnexoffice://` | prêt en 2,7 s, modifié et enregistré, avec et sans `sandbox` |

Dans l'essai WebKitGTK, un script Python tenait le rôle de l'app native. L'app Dioxus elle-même n'a pas été compilée. La lecture de `dioxus-desktop` 0.8.0-alpha.4 (`webview.rs`) montre qu'elle refuse `http(s)` et accepte un autre protocole.

Aucun appel vers un site tiers n'a été vu dans les trois derniers essais Chromium. DeckCraft et PdfCraft ont seulement démarré : aucun fichier ouvert.

Tailles compressées (gzip) du WASM : GridCraft 14,4 Mo, DeckCraft 26,3 Mo, PdfCraft 37,1 Mo, WordCraft 45,9 Mo.
