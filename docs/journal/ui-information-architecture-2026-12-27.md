# Organisation de l'information dans l'UI (2026-12-27)

Constat daté, à la demande de Shan. Il nourrit `../architecture/design-system.md` (§5, D1565, D1566). Code lu : `crates/pnex-frontend/src` sur `main` au commit `9593a0708`.

Méthode : pour chaque page, la lecture relève les `Route::` qu'elle cite. L'UI n'écrit aucun chemin en dur. La liste couvre donc tous les liens internes. La lecture n'a pas parcouru l'UI dans un navigateur. Elle n'a pas compté la recherche globale ni le fil d'Ariane des lieux.

## 1. Mesures

| Mesure | Valeur |
|---|---|
| Routes | 82 |
| Entrées du menu | 56, en 7 groupes |
| Groupe « Sources » | 11 entrées |
| Groupe « Automatisation » | 12 entrées |
| Pages sans aucun lien sortant | 13 |
| Formes locales de « Utilisé par » | 5 |

## 2. Liens entre objets

L'objet de l'ontologie est le centre. Sa fiche relie les objets entre eux : liens, graphe, composition, hiérarchie. Douze pages ont un lien vers la fiche d'un objet :

| Opérer | Connaissance | Médias, Sources, Automatisation |
|---|---|---|
| Calendrier, Dossiers d'enquête, Carte, Pièces détachées | Pages, À valider | Bibliothèque, Empreintes vocales, Boîtes mail, Règles, Scénarios, Processus |

Le chemin inverse manque. La fiche d'un objet ne montre pas :

- les dossiers d'enquête qui contiennent l'objet ;
- les pages qui le citent ;
- les médias et les annotations qui le concernent ;
- les flows, règles et agents qui le lisent ou l'écrivent ;
- les propositions de « À valider » qui le visent.

L'onglet « Provenance » montre des actions, sans lien vers leur auteur (flow, import, personne).

## 3. Pages sans issue

Treize pages n'ont aucun lien vers une autre page :

| Groupe | Pages |
|---|---|
| Sources | Appareils et agents, Catalogue d'appareils, Firmware custom, Référentiels |
| Médias | Caméras, Annotations, Studio de visites |
| Automatisation | Contrôles, Notifications, Modèles, Mélanges fluides |
| Connaissance, Réglages | Décisions de modèles, Organisations |

Le cas le plus lourd est « Appareils et agents ». Un appareil ne mène pas aux flows qui l'utilisent. Il ne mène pas à son site sur la Carte, ni aux tableaux de bord qui l'affichent.

L'éditeur de flow cite les Fonctions, les Boîtes mail, les règles de navigation et les Prompts. Il ne cite pas les appareils, les Tables ni les types qu'un flow lit ou écrit.

## 4. « Utilisé par » en cinq formes

| Où | Forme |
|---|---|
| Secrets | colonne `secrets-col-used-by`, liens vers la page de l'usage |
| Environnements d'agents | section `agents-env-used-by` |
| Requêtes nommées | colonne `nr-col-used-by` |
| Pages | rétroliens (`api::docs::backlinks`) |
| Éditeur de type, À valider | `TypePlan` : liste des `Dependent` (flow, règle, tableau de bord, page, app, agent, import, ensemble d'objets, règle de lignes) |

Le service `services/ontology/type_plan.rs` lit les documents de l'org (flows déployés, règles, tableaux de bord, apps, agents, pipelines, ensembles d'objets). Il cherche dans ces documents les clés d'un type. C'est déjà un moteur générique de références, limité aux types.

## 5. Menu

- « Sources » mélange le matériel, le web, le mail, l'ingestion, les carnets, les terminaux de trading et les outposts.
- « Automatisation » contient Modèles, Mélanges fluides et Événements, qui ne sont pas de l'automatisation.
- Des entrées propres à un métier sont visibles dans toute org : Terminaux MT5 (sans garde de droit), Mélanges fluides, Firmware custom, Vision Lab, Empreintes vocales, Studio de visites.
- Des noms proches se suivent dans le menu : Sites et Sites web. Agents, Agents navigateur et Appareils et agents. Règles et Règles de détection. Modèles et Décisions de modèles.
- Deux entrées mènent au même geste : Scanner et Étiquettes QR (`QrScan`). Applications, Tableaux de bord et Graphiques se recouvrent en partie.
- Le tableau du menu de `design-system.md` §5 n'était plus à jour (groupe IA absent, 13 entrées manquantes). Il est corrigé dans le même lot que ce constat.
