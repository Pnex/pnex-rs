# Audit des listes de choix du 2026-12-12

| Champ | Valeur |
|---|---|
| **Demande** | Shan, 2026-12-12 : remplacer les longs menus déroulants par un champ de recherche qui montre une petite liste |
| **Périmètre** | `crates/pnex-frontend/src` : 320 `select`, les listes de cases à cocher, les pages sans pagination |
| **Méthode** | Lecture du code. Aucun menu n'a été testé à l'écran avec un gros volume |
| **État** | L1 à L11 corrigés le 2026-12-13, avant les requêtes nommées (choix de Shan). L12 à L22 corrigés le 2026-12-18 |

La plupart des 320 menus portent des choix fixes (unités, modes, couleurs). Ils ne sont pas des constats.

Le problème existe déjà : dans la base locale, une org a 569 personnes. Les menus du constat L8 s'arrêtent à 500.

## Suivi

Statuts : « ouvert », « corrigé », « rejeté ».

| # | Gravité | Statut | Commit | Note |
|---|---|---|---|---|
| L1–L7 | À corriger | corrigé | ce commit | Toutes les pages sont lues, plus rien ne manque. Le menu reste long : voir L22. L1 ne coupait que si le quota de flux par org (3 par défaut) est relevé au-dessus de 10 |
| L8–L11 | À corriger | corrigé | ce commit | Recherche côté serveur, 8 résultats (`ref_search.rs`) |
| L12–L17 | Moyen | corrigé | ce commit | Un `select` de plus de 12 options ouvre un champ de recherche, 8 résultats (`js/select_search.js`). Les cases à cocher (L13, flux de L1) ont un filtre. La liste est toujours chargée en entier. Les valeurs d'étiquettes (L16) sont rejetées : leur `datalist` cherche déjà |
| L22 | Moyen | corrigé | ce commit | Ajouté le 2026-12-13 : les menus de L1–L7 chargent tout, comme L12–L17. Même correction |
| L18–L21 | Moyen | corrigé | ce commit | `ListPager`, 10 lignes par page. La hiérarchie (L19) est un arbre : 30 lignes, puis « Voir les autres » |

## 1. À corriger : la liste est coupée sans message

Le serveur rend 10 lignes sans `limit`, et 100 au plus (`controllers/pagination.rs`). Une demande de 200 rend donc 100 lignes. `ontology/query` rend 500 objets au plus.

| # | Constat | Où | Coupe |
|---|---|---|---|
| L1 | Choix d'un flux dans un flow : source média, caméra, plages de temps. L'appel ne donne pas de `limit`. | `flow_editor/inspector/media_source.rs:18`, `camera_source.rs:23`, `range_upsert.rs:19` | **10** |
| L2 | Choix d'un agent (nœud d'agent, validateur, compétences). Deux appels demandent 200. | `flow_editor/inspector/agent_run.rs:61`, `pages/hosted_agents/agent_editor.rs:801`, `pages/ai_instructions.rs:940` | 100 |
| L3 | Choix d'un prompt ou d'une compétence. L'appel demande 200. | `components/instruction_picker.rs:18`, `agent_editor/sections.rs:460` | 100 |
| L4 | Choix d'un secret. | `components/secret_field.rs:128`, `:159` | 100 |
| L5 | Choix d'un modèle ou d'une vidéo. | `inspector/vision_detect.rs:30`, `pages/lab/workspace.rs:128`, `pages/lab/video.rs:49`, `pages/models/form.rs:92`, `pages/streams/models.rs:595` | 100 |
| L6 | Flux d'un tableau de bord, appareils de la fiche d'un point de la carte. | `dashboard_editor/range_bars_panel.rs:63`, `pages/map/detail.rs:44` | 100 |
| L7 | Environnements, runners et registres d'images. | `api/hosted_agents.rs:226`, `:263`, `:369` | 100 |
| L8 | Choix d'une personne (relecture média, identification des voix), ou d'une personne et d'une société (missions). | `pages/media/review.rs:667`, `pages/voice_id.rs:156`, `pages/browser_agents.rs:1035` | 500 par type |
| L9 | « Ajouter un lien ». Si le lien accepte plusieurs types, l'appel lit 500 objets de tous les types, puis filtre. La cible peut manquer dans une petite org. | `pages/ontology/object.rs:862` | 500, avant le filtre |
| L10 | Propriété qui pointe vers un autre objet, à la création d'un objet. | `pages/ontology/mod.rs:343`, `components/ontology/property_input.rs:141` | 500 |
| L11 | Ajout à un dossier, objet d'un tableau de bord de type. | `components/ontology/add_to_case.rs:57`, `components/ontology/mod.rs:366` | 500 |

## 2. Moyen : tout est chargé dans un menu

`request_all` (`api/client.rs:152`) lit toutes les pages, par 100. Rien ne manque, mais le menu est lent et long.

| # | Constat | Où |
|---|---|---|
| L12 | Appareils. | `flow_editor/inspector/device.rs:180`, `:374`, `reg.rs:20`, `:371`, `dashboard_editor/control_panel.rs:255`, `device_panel.rs:200` |
| L13 | Membres, équipes, comptes de service. Les membres viennent du détail de l'org, sans recherche côté serveur. | `pages/access/assignments.rs:67`, `governance.rs:366`, `teams.rs` (`TeamMembers`), `apps.rs:272`, `pages/proposals.rs:1023`, `pages/mailboxes.rs:781` |
| L14 | Médias et visites. | `pages/streams/form.rs:58`, `pages/annotations.rs:76`, `:104` |
| L15 | Tables, métriques, clés mémoire, types d'objets et de liens. | `pages/pipelines/studio.rs:117`, `pages/pipelines/mod.rs:292`, `dashboard_editor/inspector.rs:234`, `thermo_panel.rs:449`, `flow_editor/inspector/ontology.rs` |
| L16 | Pages, fonctions, caméras, contrôles, canaux, modèles de message, règles de sites, pipelines, projets Lab, valeurs d'étiquettes. | `inspector/page.rs:25`, `function_picker.rs:44`, `vision_zone.rs:63`, `notify.rs:42`, `site_recipe.rs:18`, `pipeline_trigger.rs:19`, `components/labels_editor.rs:267` |
| L17 | Membres d'un dossier d'enquête (chemin vers, attacher). | `pages/cases/workspace/inspector.rs:523`, `:827` |

## 3. Moyen : la page affiche tout

| # | Constat | Où |
|---|---|---|
| L18 | Onglet « Liens » d'un objet. | `pages/ontology/object.rs:607` |
| L19 | Hiérarchie d'un objet. | `components/ontology/hierarchy.rs` |
| L20 | Page Accès (Rôles, Équipes, Attributions, Comptes de service, Applications), page Apps. | `pages/access/*.rs`, `pages/apps/mod.rs` |
| L21 | Membres d'une org. | `pages/orgs.rs` |

## 4. Correction proposée

1. Étendre `components/ontology/ref_search.rs` (`RefSearch`) à toute source. L'utilisateur tape, le serveur cherche, 8 résultats s'affichent. Le champ « Unité de l'entreprise correspondante » d'une équipe l'utilise déjà.
2. Ajouter la recherche aux routes qui ne l'ont pas, dont les membres d'une org.
3. Corriger le groupe 1, puis le groupe 2, puis paginer le groupe 3 avec `ListPager`.
4. La garde bloquante n'est plus utile : le script couvre tout `select`, présent ou futur.
