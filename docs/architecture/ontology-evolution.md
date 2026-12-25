# Évolution de l'ontologie : types, actions, ensembles, droits, scénarios (D1437–D1452, D1510)

## Résumé

Une org change ses types sans perdre une valeur ni casser un flow. PNeX calcule d'abord l'effet du changement, puis une personne l'applique. Ce document fixe aussi les actions atomiques, les ensembles d'objets, les droits par ligne, les interfaces, les propriétés dérivées et les scénarios. Il est pour les auteurs de packs et les développeurs du noyau.

Ce document vient de `ontology.md`. Ses sections gardent leur numéro d'origine, car le code et les autres documents les citent.

## Concepts

Les termes propres à ce document sont au §12.1. Les termes du noyau sont dans `ontology.md`.

## 12. Ontologie complète (D1437–D1452, D1510)

**Statut** : PRD du 2026-12-20. Les lots ON1, ON3 et ON4 sont codés. Le lot ON2 (D1438, D1439) est codé en partie (voir « Reste à faire »). Dans le lot ON5, D1445, D1446 et D1447 sont codés. Les autres lots ne sont pas codés. L'étude `docs/journal/ontology-2026-12-20.md` liste 16 manques (E1 à E16). Shan veut les traiter tous. Un choix marqué « Shan » est pris. Le reste attend sa relecture.

### 12.1 Termes

- **Conversion** : règle qui dit quoi faire des valeurs stockées quand un type change.
- **Plan** : effet d'un changement de type, calculé avant toute écriture.
- **Cycle de vie** : état d'un type, d'une propriété ou d'un type de lien : Expérimental, Actif, Déprécié, puis Bloqué à la date de fin (D1447).
- **Élément dépendant** : flow, règle, tableau de bord, page, application, agent, import, filtre, ensemble d'objets ou règle « Objets visibles » (D1442) qui nomme le type.
- **Empreinte** : somme SHA-256 de ce que le plan a lu. Elle change quand une de ces choses change.
- **Verrou** : choix de l'org qui refuse tout changement cassant d'un type.
- **Condition d'envoi** : règle qui doit être vraie pour qu'une action parte.
- **Écriture déclarée** : écriture d'objet ou de lien que l'action porte elle-même, sans flow.
- **Ensemble d'objets** : objets nommés au niveau de l'org. Il est vivant (une requête D185) ou figé (une liste choisie à la main).
- **Filtre enregistré** : filtres, tri et colonnes qu'une personne garde pour les réutiliser.
- **Attribut de personne** : valeur qu'un administrateur pose sur un membre (région, équipe).
- **Interface** : forme commune à plusieurs types (propriétés, liens, actions), sans objet propre.
- **Propriété dérivée** : valeur calculée à la lecture depuis les objets liés, jamais stockée.
- **Contrainte nommée** : format et valeurs permises que plusieurs propriétés partagent.
- **Scénario** : suite d'actions jouées par-dessus la donnée réelle, puis fusionnée ou jetée.
- **Branche** : copie de travail des définitions, jamais des valeurs.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  conv[Conversion] --> type[Type]
  cont[Contrainte nommée] --> type
  inter[Interface] --> type
  br[Branche] --> type
  type --> act[Action]
  act -->|écrit| obj[Objet]
  sc[Scénario] -->|rejoue| act
  filtre[Filtre enregistré] --> ens[Ensemble d'objets]
  ens --> obj
  attr[Attribut de personne] -->|limite| obj
  obj --> der[Propriété dérivée]
```

### 12.2 Lots

Choix de Shan : la sûreté d'abord.

| Lot | Contenu | Décisions | Dépend de |
|---|---|---|---|
| ON1 | Changement de schéma sûr | D1437 | — |
| ON2 | Action atomique, annulation | D1438, D1439 | — |
| ON3 | Explorateur, ensembles, filtres | D1440, D1441 | — |
| ON4 | Droits par ligne et par propriété | D1442 | I4, I5 (`iam.md`) |
| ON5 | Interfaces, dérivées, listes, contraintes, cycle de vie | D1443 à D1447 | ON1. Les dérivées attendent ON4 |
| ON6 | Scénario, branche | D1448, D1449 | ON2, ON4, ON5 |
| ON7 | Recherche par le sens, découverte de processus, lien composé, règle de conflit | D1450 à D1452, D1441 | ON3, `doc-search.md` P2 |

### 12.3 Décisions

### D1437 — Un changement cassant exige une conversion (E4)

Choix de Shan. Le serveur compare le nouveau schéma aux valeurs stockées. Un changement est cassant quand une valeur devient fausse, ou quand une propriété remplie part. C'est le cas d'un autre genre, d'une borne plus stricte ou d'un champ devenu requis.

```mermaid
sequenceDiagram
  participant P as Personne ou pack
  participant S as Backend
  participant B as PostgreSQL
  P->>S: nouvelle définition du type
  S->>B: compter les objets touchés
  alt aucun objet touché
    S->>B: enregistrer la version
  else conversion absente
    S-->>P: 409 ontology-type-breaking (propriétés, nombres)
  else conversion donnée
    S->>B: convertir et enregistrer
  end
```

- Une conversion est `cast`, `move` (vers une autre propriété), `fill` (valeur pour les vides), `drop`, `map`, `scale` ou `keep`.
- `map` renomme des valeurs (ancienne → nouvelle). Il ne touche que les valeurs que la nouvelle définition refuse.
- Changer ou retirer l'unité d'un nombre est cassant (choix de Shan, 2026-12-20). Déclarer une première unité ne l'est pas.
- `scale` calcule chaque nombre dans la nouvelle unité (`factor`, `offset`). `keep` garde les nombres quand l'ancienne unité était fausse. Les deux nomment l'unité de départ dans `from`. Ils ne font rien à une valeur dans une autre unité : un pack peut donc les garder d'une version à l'autre.
- Un `move` emporte l'unité de la valeur. La propriété d'arrivée dans une autre unité demande alors son propre `scale`.
- Les conversions s'appliquent dans l'ordre donné. Une seule valeur encore fausse annule tout.
- `move` refuse si la propriété d'arrivée porte déjà une autre valeur. `drop` retire toutes les valeurs d'une propriété supprimée. Si la propriété reste, `drop` retire seulement les valeurs que la nouvelle définition refuse.
- Le refus donne, par propriété, la raison, le nombre d'objets et 3 objets en exemple. Il ne donne jamais une valeur : le lecteur ouvre l'objet avec ses propres droits.
- La conversion porte sur les objets actifs et les liens ouverts. Un objet archivé et un lien fermé gardent leurs valeurs : ils sont de l'historique.
- L'historique garde les anciennes valeurs, même après `drop`. Le journal peut perdre une ligne (D184). Le serveur copie donc l'état d'avant dans `object_versions`, puis y garde chaque état suivant de l'objet.
- Une valeur dont la propriété a quitté le type reste protégée. Un lecteur sans le droit de lire les données personnelles ou sensibles ne la voit pas dans l'historique. Un effacement la retire (SEC-131).
- Seule une personne donne une conversion. Un client IA, un agent ou une clé d'accès reçoit le refus. L'import YAML d'un pack qui porte des conversions suit la même règle.
- Les règles de décision d'une transition (D1412) suivent la conversion, dans la même transaction. Une règle à étapes suit la propriété déplacée et la valeur renommée. Une règle automatique d'une propriété convertie disparaît : une personne décide, jusqu'à un nouveau choix de l'org. Une règle dont la transition n'est plus déclarée disparaît aussi.
- Un pack livre ses conversions avec sa version, dans `conversions:`, par `type:<clé>` ou `link:<clé>`. Elles mènent aux définitions livrées, quelle que soit la version installée. Un `move` ou un `drop` ne touche que les propriétés que le pack a livrées.
- Sans ces conversions, la montée de version est refusée avant la première écriture. `GET /packs` le dit dans `breaking`.
- La même règle vaut pour les attributs d'un lien. Sa cardinalité et ses types de bout n'ont pas de conversion : une personne ferme d'abord les liens en trop.

### D1510 — Un changement de type passe par un plan

Choix de Shan (2026-12-21). Le plan complète D1437 et prépare D1449. Le serveur le calcule sans rien écrire et sans LLM. Deux calculs sur le même état donnent le même plan.

```mermaid
sequenceDiagram
  participant P as Personne ou machine
  participant S as Backend
  participant B as PostgreSQL
  P->>S: demander le plan (définition, conversions)
  S->>B: lire le type, les valeurs et les éléments dépendants
  S-->>P: effet, éléments, version de départ, empreinte
  P->>S: enregistrer, avec l'empreinte
  S->>B: refaire le plan
  alt empreinte différente
    S-->>P: 409 ontology-type-plan-stale
  else même empreinte
    S->>B: convertir et enregistrer
  end
```

- Le plan donne le nombre d'objets, les propriétés ajoutées, retirées et modifiées, les règles du type touchées (rôle d'écriture, contenance, étape réservée à une personne), les conversions requises et les éléments dépendants.
- Il distingue trois effets. **Cassé** : l'élément lit une propriété ou une valeur qui n'existe plus. **Modifié** : l'élément nomme ce qui change, une personne le relit. **Sans effet** : l'élément nomme le type, pas ce qui change.
- Le code d'une fonction et les consignes d'un agent sont lus comme du texte. Leur effet est « modifié », jamais « cassé », car un texte ne prouve pas une lecture.
- Une règle « Objets visibles » (D1442) est cassée si sa propriété part ou change de genre, ou si une valeur portée par un membre quitte la liste. Le membre ne verrait plus ces objets.
- Le plan compte les éléments que le lecteur n'a pas le droit de voir, par effet. Il ne les nomme jamais. L'effet total en tient compte.
- **Quand le plan est exigé** : dès que le changement casse ou modifie une valeur ou un élément. Sans empreinte, le serveur répond `ontology-type-plan-required`. Un changement sans effet passe sans plan.
- L'empreinte porte la version de départ, la définition, les conversions, le verrou et tous les éléments dépendants, visibles ou non. Elle ne porte pas le nombre d'objets : une ingestion en cours ne périme pas un plan.
- **Qui applique** : une personne, quand le plan exige une conversion ou casse un élément. Une machine reçoit `ontology-type-person`.
- Une machine dépose alors une proposition `type_change` dans « À valider » (`proposals.md`, D563). La proposition garde la définition et les conversions. Le serveur refait le plan à la lecture, et la décision porte l'empreinte lue. La personne peut choisir d'autres conversions. Elle ne change pas la définition.
- **Verrou** : un administrateur verrouille un type avec un motif. Tout plan cassant et toute conversion sont alors refusés (`ontology-type-locked`), même celui d'un pack, et la suppression du type aussi. Il n'existe aucun passe-droit. Pour passer, un administrateur retire le verrou. Les deux gestes vont au journal.
- Un pack calcule ses propres plans. S'il casse un type verrouillé, `GET /packs` le dit dans `locked` et rien n'est écrit.

### D1438 — Une action écrit elle-même, en une transaction (E1)

Choix de Shan, qui modifie D183. Une action déclare des écritures et des conditions. Le serveur les exécute en une transaction : tout réussit ou rien n'est écrit. Il rend la liste des objets et des liens modifiés.

- Un effet externe ou physique passe toujours par un flow (D123, D564). Il part après la transaction. S'il échoue, la donnée reste et l'échec se voit.
- Une action qui n'a que des écritures déclarées n'a pas besoin d'un flow déployé. Sans écriture ni flow, elle répond toujours `ontology-action-no-flow`.
- Un paramètre peut désigner un objet ou plusieurs. L'objet courant ou la sélection donne sa valeur par défaut.
- Une condition utilise la grammaire des filtres D185, étendue à « toutes », « une » et « aucune ». Elle lit l'objet, un paramètre ou la personne.
- Chaque condition porte son message, en anglais et en français.
- Une condition ne peut pas être « la personne n'est pas dans ce groupe ». Un groupe inconnu la rendrait vraie à tort.
- Un essai à blanc montre les conditions et les écritures, sans rien écrire.
- Les contrôles existants restent : `write_role`, transitions (D1062, D1411), masques D443, `expected_version`.
- Le mode D563 porte sur l'action entière. Une machine dépose une seule proposition, pas une par objet.
- Une seule entrée de journal relie l'auteur, l'action, sa version, ses paramètres et tous les objets touchés.
- Une valeur qui commence par `$` nomme un paramètre. `$$` écrit un texte qui commence par `$`.
- Une condition qui nomme un paramètre vide n'est pas remplie. Sans cette règle, un champ laissé vide lèverait la condition.
- Une condition lit le rôle de la personne (`$me.role`) et ses équipes (`$me.teams`, par id). Elle accepte `eq` et `in`, dans `all` ou `any`, avec des valeurs écrites dans l'action. Un paramètre y est refusé, car la personne choisirait la réponse. Une équipe effacée ne remplit jamais la condition.
- Comparer la personne à l'objet (« seul le responsable clôture ») attend D1442 : un administrateur doit d'abord relier le compte à sa fiche (choix de Shan, 2026-12-21).
- Le serveur relit les conditions sur l'objet verrouillé, dans la transaction. `{"unlink": "<lien>"}` ferme les liens ouverts de ce type.
- Les liens se ferment avant que les nouveaux s'ouvrent : un lien à une seule cible peut donc changer de cible.
- La section « Actions » de la page d'un type règle les paramètres, les conditions et les écritures. Un type système n'a pas cette section (D176).
- Un compte de service demande une action par `POST …/actions/{key}/ask` (permission `ontology.actions:ask`, choix de Shan du 2026-12-21). Il n'écrit et ne lance jamais rien. Une action sans écriture suit la même voie : ses flows partent à l'acceptation.
- Un client IA qui lance une action à écritures dépose la même proposition, de `kind: action_run`. La réponse porte `proposed: true`, et `invocation_id` nomme la proposition. Rien n'est écrit.
- Le serveur vérifie les conditions avant de déposer la proposition, puis pour la personne qui décide. Une condition qui lit le rôle ou les équipes d'un compte de service attend cette personne.
- Un compte a 500 demandes ouvertes au plus. Au-delà, la réponse est 409 `ontology-asks-full`.
- Un objet marqué refuse l'action, sa vérification et sa demande à qui n'a pas l'habilitation (`marking-required`).
- Seule une personne accepte. L'action entière s'exécute avec ses droits, en une transaction avec l'acceptation.
- Si l'objet ou la définition de l'action a changé depuis la demande, l'acceptation reçoit 409 `ontology-version-conflict`.
- La proposition expire après 7 jours. La même demande rend la proposition ouverte, ou celle qu'une personne a refusée, tant qu'elle n'a pas expiré.

```json
{
  "key": "assign",
  "name": "Assign",
  "params": [{ "key": "technician", "kind": "ref", "to": ["person"] }],
  "conditions": [
    { "all": [{ "key": "status", "op": "eq", "value": "open" }],
      "message": "Only an open order can be assigned.",
      "messages": { "fr": "Seul un ordre ouvert peut être affecté." } }
  ],
  "writes": [
    { "set": { "status": "assigned" } },
    { "link": "assigned_to", "target": "$technician" }
  ]
}
```

### D1439 — L'auteur annule son action si rien n'a bougé (E11)

Choix de Shan. L'auteur de l'action peut l'annuler. Un administrateur aussi. PNeX remet les anciennes valeurs dans une nouvelle version. Tout revient, ou rien.

- Si un objet touché a changé depuis, le serveur refuse (`ontology-action-changed-since`) et montre ce qui a changé.
- L'annulation ne rappelle jamais un message déjà parti. L'écran le dit avant la confirmation.
- Elle passe les mêmes droits que l'action d'origine, au moment de l'annulation. Une transition (D1062) que le type ne déclare pas dans l'autre sens est donc refusée.
- La table `action_runs` garde des ids et des instants, jamais une valeur. Les anciennes valeurs viennent de `object_versions` : un effacement les retire, et l'annulation est alors refusée.
- Une machine n'annule jamais une action. L'annulation n'a pas de durée maximale (choix de Shan, 2026-12-20).

### D1440 — Un filtre enregistré appartient à son auteur (E5)

Choix de Shan. Chaque personne garde ses filtres pour s'en servir à nouveau. Seul l'auteur d'un filtre peut le modifier, l'effacer ou le partager. Les autres s'en servent ou le copient.

- Le partage va à une personne, à une équipe ou à l'org.
- Partager un filtre ne donne jamais accès à un objet. Chacun voit ses seuls objets.
- L'auteur fait d'un filtre un ensemble d'objets de l'org s'il a le droit de créer un ensemble.
- Un filtre et un ensemble sont une même donnée (table `object_sets`). Une clé en fait un ensemble. Cette clé ne change plus.
- Une machine ne partage pas un filtre, ne crée pas d'ensemble et ne modifie pas ce que d'autres utilisent.
- Quand l'auteur quitte l'org, ses filtres jamais partagés sont effacés. Un filtre partagé continue de servir. Un administrateur peut le reprendre à son nom ou l'effacer (choix de Shan, 2026-12-20).

### D1441 — L'ensemble d'objets est une notion de l'org, l'explorateur la montre (E5, E13)

Choix de Shan, qui étend D434. Un ensemble nommé sert aux applications, règles, flows, pages, tableaux de bord et agents. Il se calcule avec les droits du lecteur.

Tout membre peut créer un ensemble et se servir de ceux des autres. Seuls son auteur et un administrateur le modifient ou l'effacent, car des applications et des règles en dépendent (choix de Shan, 2026-12-20).

Dans l'onglet Objets, une personne doit pouvoir :

- filtrer par propriété, depuis une liste ou un graphique, pour garder ou exclure des valeurs
- passer aux objets liés, avec le chemin suivi toujours visible
- comparer deux ensembles
- lancer une action sur la sélection (D1438), exporter la sélection
- chercher par le sens **dans** un ensemble, jamais sur toute l'org d'abord (lot ON7)

Le moteur a déjà les filtres, les sauts, les agrégats (D579) et le tableau croisé (AN4). Le lot branche l'écran dessus.

Sont faits : le filtre par propriété, depuis une liste ou le compte par valeur, le passage aux objets liés, le chemin, les filtres enregistrés, les ensembles, la comparaison, l'export CSV et l'action sur les objets cochés d'une page. Un ensemble a aussi un manifeste YAML, de `kind: ObjectSet`, retrouvé par sa clé. Un filtre n'en a pas, car il appartient à une personne.

Une requête nomme un ensemble par sa clé, dans `object_set`. Les autres champs de la requête réduisent encore la sélection. Ce champ sert donc à tout ce qui lit des objets : règle, flow, bloc de page, tableau de bord, assistant, agent et API.

- Le serveur calcule l'ensemble à chaque lecture, avec les droits du lecteur. Une règle garde les droits de son auteur.
- Un ensemble ne peut pas en nommer un autre, car il pourrait se nommer lui-même. Un filtre enregistré peut nommer un ensemble.
- Le serveur refuse d'effacer un ensemble que nomme une règle, un flow déployé, un tableau de bord ou une application (`ontology-set-in-use`). `args.names` cite dix noms au plus. Le serveur ne cherche ni dans les pages, ni dans les filtres enregistrés.
- Un ensemble effacé, ou qui nomme un type disparu, donne une erreur sur `object_set`. Une règle qui le nomme ne se déclenche plus.
- Une clé d'API à date fixe ne peut pas nommer d'ensemble, car sa définition est celle d'aujourd'hui.
- Modifier un ensemble change ce que lisent les flows et les règles qui le nomment, sans nouveau déploiement.

### D1442 — Un droit par ligne compare un attribut de la personne à l'objet (E3)

Choix de Shan. Il précise la granularité « Objet » de D296. Exemple : la région du membre est celle du site.

- Un administrateur pose l'attribut dans PNeX, sur la fiche du membre (choix de Shan, 2026-12-21). La personne ne peut jamais modifier ses propres attributs.
- Une politique d'objet cache la ligne. Une politique de propriété cache la valeur. Les deux se combinent.
- Sans attribut, la personne ne voit pas la ligne.
- Un propriétaire ou un administrateur de l'org voit toutes les lignes (choix de Shan, 2026-12-21). Pour lui cacher un objet, l'org emploie un marquage (D798).
- Un objet sans valeur à comparer reste caché aux autres membres (choix de Shan, 2026-12-21). L'écran de la politique donne le nombre de ces objets.
- La politique est un prédicat SQL dans chaque lecture. La liste d'identifiants des objets marqués (`governance::hidden_objects`) ne suffit pas : une politique peut cacher presque tous les objets d'un type.
- Une requête, un compte et une recherche portent la politique comme condition SQL. Une fiche, un lien et un graphe vérifient en une seule requête les objets de la réponse.
- Un objet hors de portée quitte la réponse, avec ses liens (D297). Un objet marqué reste visible sous un nom masqué (D801).
- Une politique est activable seulement quand toutes les lectures l'appliquent.
- Les attributs sont sur l'adhésion (`organization_members.attributes`), une clé et ses valeurs. Ils disparaissent avec elle. Un compte de service n'en a pas : il ne voit donc aucune ligne sous politique.
- La propriété que la politique compare doit être une énumération, une référence ou une contrainte nommée, jamais un texte libre. Sinon, celui qui écrit le texte se donne l'accès.
- Une personne ne peut pas modifier cette propriété pour faire sortir un objet de sa portée ou l'y faire entrer, sauf droit explicite.
- Le nom d'une propriété cachée reste visible. Si son existence est sensible, il faut un type séparé.
- Le bouton « Voir comme » d'un membre donne, par type sous règle, ses objets visibles sur le total et trois objets qu'il ne voit pas (choix de Shan, 2026-12-22). Personne n'agit au nom du membre.

**Danger :** une politique d'objet ne protège pas la Table source. L'écran doit nommer ces Tables et proposer de les marquer (D798).

### D1443 — Une interface dit ce que plusieurs types ont en commun (E6)

Un pack déclare une interface (choix de Shan, 2026-12-22). Un type en porte plusieurs, et une interface peut en étendre une autre. Le type dit quelle propriété remplit chaque champ de l'interface.

- La requête D185, les actions, `ontology_trigger` et les bouts d'un lien acceptent une interface à la place d'un type.
- `role` (D441) reste le mot du moteur pour un concept unique par org.
- L'ontologie commune (D1431) peut déclarer ses types de base comme interfaces. Ce point se tranche avec le lot BA-L6.

État : la requête et les bouts d'un lien sont codés. Un pack déclare `interfaces` : une clé, un nom, `extends` et des champs `fields` (une clé et une sorte chacun). Un type déclare `implements` : pour chaque interface, la propriété qui remplit un champ. Sans correspondance, la propriété a la clé du champ. À la lecture du pack, le serveur complète `implements` avec les interfaces étendues. Il refuse un champ sans propriété de même sorte et de même `many`, une interface inconnue ou une clé d'interface égale à une clé de type. Seul un pack écrit `implements` : un type écrit à la main garde la valeur stockée (`def.implements` invalide sinon). Une requête nomme `interface`. Un filtre sur un champ lit, pour chaque type, la propriété qui le remplit. Un bout de lien `from_types` ou `to_types` accepte une clé d'interface. Premier cas : `installed_equipment` (maintenance 1.16.0), porté par `machine`, `pump`, `controller` et `compressor`.

Un nœud `ontology_trigger` peut suivre une interface. Il reçoit alors les événements de chaque type qui la porte, et `properties` nomme les champs de l'interface. Chaque événement emporte la correspondance des interfaces suivies (`implements`), et le serveur la retire avant la livraison au flow.

Une interface peut déclarer des actions (choix de Shan, 2026-12-23). À la lecture du pack, chaque type qui la porte reçoit une copie de l'action. Les conditions et les écritures de la copie lisent la propriété qui remplit chaque champ. La copie garde le nom de son interface (`interface`). Un nœud `action_trigger` sur l'interface reçoit donc l'action de chaque type. Premier cas : `start_maintenance` passe de `machine` et `pump` à `installed_equipment` (maintenance 1.17.0).

Un éditeur de type montre ses interfaces en lecture seule : pour chaque interface, le champ et la propriété qui le remplit. Un pack seul les change.

Un tri `order_by` sur un champ d'interface lit, pour chaque type, la propriété qui le remplit. Une valeur masquée trie comme absente.

Choix de Shan (2026-12-24) : une interface porte un champ d'état partagé. Un champ `enum` d'interface peut lister ses valeurs. Le type qui remplit ce champ doit avoir un enum avec chacune de ces valeurs, sinon le pack est refusé. Un nœud `ontology_trigger` qui suit une interface accepte `states` : au déploiement, chaque type qui porte l'interface doit remplir le champ par une propriété d'état qui contient ces valeurs.

### D1444 — Une propriété dérivée se calcule avec les droits du lecteur (E7)

Choix de Shan pour les droits. La définition donne un chemin de liens et un agrégat D579.

Choix de Shan (2026-12-22) : le serveur calcule une dérivée sur la fiche d'un objet, et dans une liste ou une requête seulement si la colonne est demandée. Il fait un calcul par dérivée pour toute la page, pas un par objet. Au début, une dérivée ne sert ni au tri ni au filtre.

- Le calcul porte sur les objets visibles. Si des objets sont cachés, l'écran, l'API et l'IA reçoivent la marque « partiel ».
- La marque ne donne jamais le nombre d'objets cachés.
- Le chemin a `MAX_HOPS` sauts au plus. Une dérivée ne lit pas une autre dérivée.
- Une règle ou un flow la lit avec les droits de son auteur.
- Elle suit `as_of`, comme le reste de la requête.

État : codé. Un type déclare `derived` : une clé, un nom, un chemin `path` de sauts, un agrégat `op` (D579), une propriété et un filtre `where` optionnels. Une requête nomme ses dérivées dans `derived`. Chaque saut garde les règles du lecteur (marques D801, règles de lignes D1442). Une seconde marche, sans ces règles, met seulement la marque `partial`. Une dérivée qui lit une propriété cachée au lecteur n'a pas de valeur. Premier cas : `machine.open_work_orders` (maintenance 1.15.0).

### D1445 — Une propriété peut porter une liste simple (E8)

Choix de Shan. Une propriété reçoit `many: true` : plusieurs valeurs du même genre (texte, nombre, date, énumération, url). L'ordre est gardé et les doublons sont refusés (`duplicate`). Une liste a `LIST_MAX` (100) valeurs au plus. Une liste vide est l'absence de valeur.

- Un filtre porte sur « contient une de » (`contains_any`) ou « contient toutes » (`contains_all`). Sur une liste, le moteur refuse les autres opérateurs, sauf `exists` et `missing`.
- Une liste ne peut pas être unique, ni avoir des transitions, un `normalize_by`, un `final_of` ou un `input_of`.
- Dès qu'une valeur a sa date ou sa source, c'est un objet lié. Pas de propriété composée, pas de réducteur.
- La conversion D1437 `cast` met une valeur dans une liste d'une valeur. Avec `separator`, elle coupe un texte en valeurs. Une liste d'une valeur redevient sa valeur.
- Premiers cas : `equipment_model.variants`, `observed_page.cited_codes` et `market_segment.activity_codes` (coupés à la virgule), `opportunity.missing_criteria` (coupé à la ligne). La fonction `crm` qui écrit les critères manquants écrit une liste.

### D1446 — Une contrainte nommée sert à plusieurs propriétés (E9)

Choix de Shan (2026-12-22) : la contrainte vit dans le pack, pas dans une table de l'org.

- Un pack déclare ses contraintes dans `constraints`. Une contrainte a la forme d'une propriété : clé, genre, valeurs, bornes, longueur, `normalize`, `normalize_by`, textes des valeurs, définition.
- Une propriété cite une contrainte par `constraint`, à la place de son genre.
- Le serveur lit le pack et copie dans la propriété le genre, la forme normalisée et les bornes de la contrainte. Il copie aussi les textes des valeurs et la définition, si la propriété n'en a pas.
- La contrainte vient du pack, ou d'un pack qu'il requiert (`requires`). Une contrainte inconnue rend le pack invalide.
- Corriger la contrainte corrige toutes ses propriétés à la montée du pack, par la conversion D1437.
- Le premier usage : la source d'une piste et la source d'une opportunité du pack `crm`.

### D1447 — Un type, une propriété ou un lien a un cycle de vie (E10)

Choix de Shan pour l'effet de l'état « déprécié ». Choix de Shan pour l'état de départ (2026-12-22) : un type, une propriété ou un type de lien d'un pack, et tout ce qui existait avant D1447, est Actif. Ce qu'une personne crée à la main commence Expérimental.

```mermaid
stateDiagram-v2
  [*] --> Expérimental
  Expérimental --> Actif : publier
  Actif --> Déprécié : raison, date de fin, remplaçant
  Déprécié --> Actif : annuler
  Déprécié --> Bloqué : date de fin passée
  Bloqué --> Déprécié : reporter la date
  Bloqué --> [*] : supprimé par une personne
```

- Le champ `lifecycle` porte l'état : `experimental`, `active` ou `deprecated`, avec `reason`, `ends_on` et `replaced_by`. Bloqué n'est pas stocké : un élément déprécié est bloqué à partir de sa date de fin.
- Expérimental : la suppression est permise. Toutes les propriétés d'un type expérimental sont expérimentales. Actif : la suppression est refusée (`ontology-still-active`). Un élément publié ne redevient jamais expérimental.
- Publier un type dans l'éditeur publie aussi ses propriétés expérimentales.
- Une définition envoyée sans `lifecycle` garde l'état enregistré (choix de Shan, 2026-12-22) : un client qui ignore le champ ne publie pas un brouillon. Le serveur écrit toujours `lifecycle` dans ses réponses. Un nouveau type, une nouvelle propriété ou un nouveau type de lien sans `lifecycle` prend l'état par défaut.
- Déprécié : tout marche, avec un avertissement. L'UI l'affiche dans le formulaire d'un objet. Le déploiement d'un flow rend `deprecated`. La création d'un objet répond avec l'en-tête `Sunset` (RFC 8594).
- Bloqué : créer un objet, donner une première valeur à une propriété ou créer un lien est refusé (`ontology-retired`, `args.kind`, `args.key`). Lire, corriger une valeur et fermer un lien restent possibles.
- Retirer une propriété active à la main est refusé avant sa date de fin. Une montée de pack retire ses propriétés elle-même.
- PNeX ne supprime jamais un type seul.
- Le plan d'un changement (D1510) liste ce qui dépend du type.

### D1448 — Un scénario est un groupe de propositions (E2)

Choix de Shan. Un scénario garde une suite d'actions D1438, lue par-dessus la donnée réelle. Il n'existe pas de second système d'accord : la fusion est l'accord sur le groupe, avec les étapes de D1064.

```mermaid
stateDiagram-v2
  [*] --> Ouvert : créer
  Ouvert --> Ouvert : jouer une action
  Ouvert --> Soumis : demander la fusion
  Soumis --> Ouvert : corriger
  Soumis --> Fusionné : accepter
  Soumis --> Jeté : rejeter
  Ouvert --> Jeté : expirer
  Fusionné --> [*]
  Jeté --> [*]
```

- La requête D185 accepte un scénario, comme elle accepte `as_of`. Deux scénarios se comparent.
- La fusion rejoue les actions dans l'ordre, en une transaction. Les droits et les conditions se vérifient de nouveau.
- Si un objet a changé entre-temps, l'écran montre l'écart avant la fusion.
- Un effet externe part seulement à la fusion. Une action physique ne part jamais d'un scénario (D564).
- Un changement de type rend le scénario périmé. Il faut alors le rejouer.
- Un scénario expire après 31 jours par défaut. L'org règle cette durée.
- Les propositions d'un scénario ouvert ne s'affichent pas dans « À valider ».

Choix de Shan (2026-12-23) : le premier lot joue des actions, montre un objet comme le scénario le laisse, et fusionne. Le scénario ne copie aucun objet : il est la suite de ses propositions, rejouée à la lecture.

État : codé, lot 1. Une action jouée dans un scénario devient une proposition `action_run` au statut `draft`, liée par `scenario_id`. Chaque nouvelle action se vérifie sur les actions précédentes, rejouées dans une transaction annulée. Elle ne déclenche aucun flow. La lecture d'un objet dans le scénario rejoue les actions de la même façon. Soumettre dépose une proposition `scenario_merge`. Une personne l'accepte : le serveur vérifie les marques (D801) de chaque objet, puis rejoue toutes les actions en une transaction, avec les droits de la personne. Les flows reçoivent les actions seulement après l'écriture. Rejeter jette le scénario. Un objet changé depuis une action rend le scénario périmé (`ontology-scenario-stale`). La page « Automatisation › Scénarios » liste les scénarios et les montre un par un. La requête D185 accepte `scenario` : elle lit les objets comme les actions du scénario les laissent, avec les droits du lecteur, jamais avec `as_of`. Seule la route `POST /api/v1/ontology/query` lit un scénario. Les autres lecteurs de requêtes (flows, règles, applications) le refusent.

Choix de Shan (2026-12-23) : deux scénarios se comparent objet par objet. La comparaison lit chaque objet que l'un ou l'autre scénario touche, dans la donnée réelle et dans chaque scénario. Elle donne les propriétés qui diffèrent (`differs`). Un objet hors des lignes du lecteur n'apparaît pas, et ce qu'il ne peut pas voir est masqué.

L'écart est codé (2026-12-24). La page d'un scénario ouvert ou soumis montre l'écart. La décision de fusion, dans « À valider », le montre aussi. Pour chaque objet changé dans la donnée réelle depuis la première action du scénario sur lui, elle donne ses propriétés lues par l'action et maintenant (`GET …/scenarios/{id}/gap`). L'action garde ces propriétés dans la colonne `before` de sa proposition. La fusion joue les actions sur les valeurs actuelles.

Choix de Shan (2026-12-24) : l'org règle la durée d'un scénario ouvert. La valeur va de 1 à 365 jours, 31 par défaut (`organizations.scenario_days`). Une personne qui a `ontology.schema:write` la règle sur la page « Système », ou par `PUT …/scenarios/duration`. Un scénario déjà ouvert garde sa date.

Choix de Shan (2026-12-24) : l'org règle qui décide la fusion, une règle pour toute l'org. Il y a trois choix : une personne (défaut), un agent validateur, ou une chaîne (l'agent, puis une personne). Il n'y a pas de mode automatique. La règle est un routage D1063 (`organizations.scenario_routing`), avec les étapes de D1064. Une personne qui a `ontology.schema:write` la règle sur la page « Système », ou par `PUT …/scenarios/merge-rule`. Un scénario déjà soumis garde ses étapes.

État : codé (2026-12-24). L'agent validateur lit les actions du scénario avec leurs valeurs, et l'écart. Il ne lit jamais le texte complet d'un document tiers. Si l'agent ne peut pas lire un objet du scénario, une personne décide. Un refus jette le scénario. Un accord sans étape après lui fusionne le scénario avec les droits du compte de l'agent. Les marques se vérifient de nouveau à ce moment. Si la fusion échoue, une personne décide.

### D1449 — Une branche porte les définitions, pas les valeurs (E12)

Choix de Shan, qui précise D556. Une branche porte ensemble types, liens, actions, flows et applications. Le scénario porte les valeurs.

- Chaque élément modifié reçoit son propre accord. La fusion attend tous les accords.
- La fusion applique tout en une transaction, avec les conversions D1437.
- Si l'élément a changé sur la version principale, une personne choisit la bonne version.
- Un flow de la branche s'essaie dans un scénario. Il n'écrit jamais dans la donnée réelle, ni dehors, ni dans le physique.

Choix de Shan (2026-12-23) :

- Une branche est un groupe de propositions de définition, comme un scénario est un groupe de propositions d'action. Il n'y a ni copie de table ni second système d'accord. Un manifeste YAML reste une forme de déploiement, pas le stockage d'une branche.
- Le premier lot couvre tous les genres : types, types de lien, actions, flows et applications.
- Toute personne qui a `ontology.schema:write` voit et modifie les branches de l'org.
- Si un élément a aussi changé sur la version principale, la personne garde l'une ou l'autre version. Elle peut ensuite retoucher la branche.
- La fusion enregistre la nouvelle version d'un flow, sans la déployer. Le déploiement reste un geste humain (D123, D144).
- L'essai d'un flow de la branche ajoute au scénario chaque écriture d'objet ou de lien du flow. Un appel sortant ou physique est bloqué et listé.
- Choix de Shan (2026-12-24) : une écriture du flow devient une étape d'un nouveau genre, à côté de l'action déclarée. Le scénario la rejoue et la fusionne comme une action.
- Choix de Shan (2026-12-24) : la personne choisit un objet réel. Le déclencheur du flow le reçoit comme si l'objet venait de changer.
- Choix de Shan (2026-12-24) : pendant l'essai, seuls les nœuds d'une liste blanche tournent (ontologie et calcul pur). Un nœud hors de la liste est bloqué et listé, même s'il est nouveau.
- Choix de Shan (2026-12-24) : une lecture du flow pendant l'essai voit l'état du scénario, avec ses étapes déjà jouées.
- Choix de Shan (2026-12-24) : l'assistant peut déposer en brouillon le changement d'un flow déployé. Le brouillon ne touche pas le flow déployé, et la fusion ne déploie rien.

État : codé (2026-12-23), l'essai d'un flow le 2026-12-24. La table `branches` porte la branche. Chaque changement est une proposition `branch_change` de la branche, `draft` tant qu'elle est ouverte.

- Un changement porte le corps de la route qui écrit la définition, sans `expected_version`. Un type ou un type de lien absent est créé. Un flow ou une application doit déjà exister.
- Chaque lecture rejoue les changements dans une transaction annulée, par les écritures et les contrôles des routes. Le journal des objets ne reçoit rien.
- Un nouveau changement de la même définition remplace le précédent. La branche doit encore se rejouer en entier avec lui.
- Un scénario peut jouer sur une branche (`branch`). Il rejoue alors la branche avant ses actions. Sa fusion attend celle de la branche (`ontology-scenario-branch-open`).
- La soumission envoie chaque changement dans « À valider ». Un refus renvoie la branche à son auteur, et chaque changement attend un nouvel accord.
- La fusion demande tous les accords (`ontology-branch-waiting`). Un changement en conflit demande `keep` (`ontology-branch-conflict`) : `branch` ou `main`.
- Un secret de flow se choisit dans le coffre. Une valeur tapée dans une branche est refusée.
- Une personne change une branche. L'assistant peut aussi y déposer un changement (`change_in_branch`), en brouillon. Seule une personne soumet et fusionne une branche. Les routes d'écriture sont hors du MCP.

- L'éditeur de type, la création d'un type de lien, l'éditeur de flow et la fiche d'une application ont « Enregistrer dans » : une branche ouverte reçoit le changement à la place de la définition actuelle. La page de la branche prend aussi un JSON.

Conception de l'essai d'un flow (2026-12-24) :

```mermaid
sequenceDiagram
    participant P as Personne
    participant S as Serveur
    participant R as Runtime (essai)
    P->>S: essai (flow de la branche, objet)
    S->>S: graphe d'essai : déclencheur → injection, nœud hors liste → bloqué
    S->>R: pnex-flow-runtime --flow (jeton d'essai sur chaque nœud)
    R->>S: lecture ou écriture d'ontologie (trial_id)
    S->>S: lecture dans l'état du scénario, écriture → étape flow_write
    S->>R: arrêt (calme ou délai)
    S->>P: écritures ajoutées, nœuds bloqués
```

- Le serveur lance lui-même le runtime en mode `--flow`, comme pour l'essai d'une fonction. Le runtime ne reçoit pas de nouveau mode.
- La liste blanche est une correspondance exhaustive sur `FlowNodeKind` (`pnex_core::flow::trial`). Un nouveau genre de nœud ne compile pas tant qu'il n'est pas classé.
- Un essai est une ligne de `flow_trials` : l'org, le scénario, le graphe d'essai, les nœuds bloqués et l'état. Un nœud d'essai porte `trial_id` dans `FlowNodeRef`, et le serveur lit sa configuration dans cette ligne, jamais dans la version déployée.
- Le runtime d'un essai tourne hors des workers du cluster : ses appels n'ont pas de fence. Pour un appel qui porte `trial_id`, l'essai en cours de la même org et du même flow prouve l'org à la place du fence (SEC-159).
- Lots : 1, le graphe d'essai, le lancement et les nœuds bloqués. 2, les étapes `flow_write`, leur rejeu, leur fusion et les lectures dans l'état du scénario. 3, l'écran et le guide.

État de l'essai : lots 1, 2 et 3 codés (2026-12-24). La route est `POST /api/v1/ontology/scenarios/{id}/flow-trials`, hors du MCP (D144).

- Un nœud d'essai agit avec les droits de la personne qui lance l'essai. Ses lectures et ses écritures passent par la transaction du scénario.
- Une écriture devient une étape `flow_write`, `draft`, avec la requête du nœud. Le rejeu et la fusion jouent de nouveau cette requête.
- Un objet créé par une étape garde le même id à chaque rejeu. Une étape suivante le trouve donc toujours.
- Un nœud d'un essai terminé est refusé. L'essai prend fin après 1,5 s sans appel de ses nœuds, ou après 15 s au plus.
- Limite : un lien d'essai avec une règle d'acceptation (`accept`) reste une proposition, même à la fusion. Une personne l'accepte.

- La page d'un scénario ouvert a « Essayer un flow » : le flow, son déclencheur d'ontologie et l'objet. « Essais de flow » liste chaque essai, son état et ses nœuds non exécutés. Une écriture du flow est une action « Écriture d'un flow », même pour un objet créé seulement dans le scénario.

Reste à faire : la vérification de l'essai avec le vrai runtime, sur le cluster de dev.

```mermaid
sequenceDiagram
  participant P as Personne
  participant S as Backend
  participant B as PostgreSQL
  P->>S: changer un élément dans la branche
  S->>B: déposer une proposition liée à la branche
  P->>S: lire comme la branche
  S->>B: rejouer les propositions, lire, annuler
  P->>S: demander la fusion
  S->>B: attendre l'accord de chaque élément
  S->>B: rejouer et valider en une transaction
```

### D1450 — L'historique d'un état montre le processus réel (E14)

La vue processus D1415 compare les transitions prévues (D1062) aux passages réels (`object_transitions`, D722). Elle donne le nombre et la durée de chaque passage. Elle distingue trois cas : prévu et vu, prévu jamais vu, vu jamais prévu. Un objet a un seul état par processus. Un filtre cache les passages rares.

État : codé (2026-12-23). La source est la trace durable `object_transition_trace` (D1065) en PostgreSQL, pas le flux O2 de D722 : la vue garde ainsi les droits du lecteur. `ProcessStatus.moves` donne chaque changement vu, avec le nombre d'objets et la durée médiane dans l'état quitté. Un changement prévu jamais vu a `count` 0. La section « Processus réel » de la vue processus montre les trois cas, et « Au moins » cache les changements rares. Un changement prévu jamais vu reste toujours affiché.

Reste à faire : une période de lecture. Aujourd'hui, la vue lit toute la trace, dans la limite de 5 secondes.

### D1451 — Un lien composé traverse un objet intermédiaire (E15)

Un type de lien peut se déclarer par un chemin : `person → assignment → project`. Il se calcule à la lecture et ne s'écrit pas. Si l'objet intermédiaire est caché au lecteur, le lien n'existe pas pour lui (D297).

Choix de Shan (2026-12-23) : le premier lot calcule le lien composé sur la fiche d'un objet et dans le filtre d'une requête.

État : codé. Un type de lien déclare `path` : 2 à `MAX_HOPS` sauts, chacun sur un type de lien stocké. Il n'a ni attribut ni symétrie. Toute écriture d'un lien composé est refusée. La lecture d'un objet donne `composed` : pour chaque lien composé, les objets atteints depuis l'un ou l'autre bout, 100 au plus (`truncated`). Un filtre de requête sur la clé d'un lien composé accepte `eq`, `ne`, `in`, `exists` et `missing`. Chaque objet du chemin garde les règles du lecteur (marques D801, règles de lignes D1442). Premier cas : `received_part`, de `installed_equipment` à `spare_part` par l'ordre de travail (maintenance 1.18.0).

Une étape `traverse` d'une requête accepte aussi un lien composé : le serveur le déplie en ses sauts stockés, lus depuis l'autre bout pour `in`. Chaque objet du chemin garde les règles du lecteur. La limite `MAX_HOPS` compte les sauts dépliés. Les nœuds `ontology_query` d'un flow suivent la même règle.

Choix de Shan (2026-12-24) : le graphe d'un dossier trace un lien composé entre deux membres, en pointillé. L'objet intermédiaire reste hors du graphe et l'expansion ne le propose pas. `relations` d'un dossier rend ces liens avec `composed` et `id` 0, valides à tout instant du curseur. Un objet du chemin caché au lecteur coupe le lien. Le dessin WebGL n'a pas de pointillé : le lien y est plus fin et plus clair. Le dessin simplifié le trace en pointillé.

### D1452 — Un mapping choisit qui gagne entre la source et la personne (E16)

Aujourd'hui, la correction humaine reste tant que la source ne change pas la valeur (Q-P6, `pipelines.md`). Ce comportement reste le défaut. Un champ d'un mapping peut choisir « la personne gagne ». La nouvelle valeur de la source devient alors une proposition, jamais une perte silencieuse.

État : codé. Une propriété d'un mapping déclare `person_wins: true`. Si la valeur dans l'ontologie diffère de la valeur du dernier run, une personne l'a changée. Une nouvelle valeur de la source devient alors une proposition `object_update`, et le run n'écrit pas cette propriété. Les autres propriétés de l'objet s'écrivent. Sans base (premier run), la source écrit.

### 12.4 Exigences

Ces exigences suivent la liste du §7 de `ontology.md`.

23. Un changement cassant sans conversion doit être refusé, avec le nombre d'objets touchés (D1437).
24. Une action dont une écriture échoue ne doit laisser aucune écriture (D1438).
25. Une condition non remplie doit rendre son message, sans dévoiler une propriété masquée (D1438).
26. Une annulation doit être refusée si un objet touché a changé depuis (D1439).
27. Seul l'auteur d'un filtre doit pouvoir le modifier, l'effacer ou le partager (D1440). Le serveur répond 403 aux autres.
28. Un filtre ou un ensemble partagé ne doit montrer à chacun que ses objets visibles (D1440, D1441).
29. Une personne ne doit pas pouvoir modifier ses propres attributs (D1442).
30. Une personne sans l'attribut demandé ne doit pas voir la ligne, ni son compte, ni son titre dans la recherche (D1442).
31. Une valeur dérivée partielle doit le dire à l'UI, à l'API et à l'IA (D1444).
32. Créer un objet d'un type bloqué doit être refusé. Le lire et le corriger doivent rester possibles (D1447).
33. Un scénario ouvert ne doit produire aucun effet externe ni physique (D1448).
34. Une fusion doit revérifier les droits et les conditions au moment où elle s'applique (D1448, D1449).
35. Le calcul d'un plan ne doit rien écrire et ne doit appeler aucun LLM (D1510).
36. Un changement qui casse ou modifie une valeur ou un élément doit porter l'empreinte du plan de l'état courant (D1510).
37. Un plan doit compter les éléments que le lecteur ne peut pas voir, sans donner leur nom ni leur identifiant (D1510).
38. Une machine ne doit pas appliquer un plan qui convertit des valeurs ou casse un élément (D1510).
39. Un type verrouillé doit refuser tout plan cassant, venu d'une personne, d'une machine ou d'un pack (D1510).

### 12.5 Interfaces

| Route (sous `/api/v1/ontology`) | Permission | Effet |
|---|---|---|
| `PUT /types/{key}` | `ontology.schema:write` | accepte `conversions` et `plan` (empreinte), répond 409 `ontology-type-breaking`, `ontology-type-plan-required` ou `ontology-type-plan-stale` |
| `POST /types/{key}/plan` | `ontology.schema:write` | calcule le plan, n'écrit rien (D1510) |
| `POST /types/{key}/propose` | `ontology.schema:write` | dépose une proposition `type_change`, répond 202 (D1510) |
| `PUT /types/{key}/lock` | `ontology.schema:write`, une personne | verrouille ou déverrouille avec un motif (D1510) |
| `PUT /types/{key}`, `PUT /link-types/{key}` | `ontology.schema:write` | `lifecycle` dans la définition, et dans chaque propriété (D1447) |
| `POST /objects/{id}/actions/{key}` | `write_role` du type | rend les objets et liens modifiés |
| `POST /objects/{id}/actions/{key}/check` | `write_role` du type | essai à blanc |
| `POST /action-runs/{id}/undo` | auteur ou `admin` | annule (D1439) |
| `/object-sets`, `/object-sets/{id}` | `ontology:read`, `ontology.filters:write` pour garder un filtre, `ontology:write` en plus pour un ensemble. L'auteur modifie, ou un `admin` pour un ensemble et un filtre sans auteur | filtres et ensembles |
| `POST /object-sets/compare/query` | `ontology:read` | compte ce que deux requêtes partagent, 200 000 objets au plus de chaque côté |
| `/scenarios`, `/scenarios/{id}/submit` | `ontology:write` | scénarios |
| `/branches`, `/branches/{id}/merge` | `ontology.schema:write` | branches |

Chaque route suit `api.md`. Ni MCP ni l'assistant ne peuvent annuler, fusionner ou supprimer.

Le tableau de D563 reçoit trois lignes. Leur mode par défaut est `human` :

- lancer une action à écritures déclarées
- soumettre un scénario
- écrire une valeur de source contre une correction humaine

### 12.6 Reste à trancher

Ces choix reviennent à Shan.

1. **Propriété composée (D1445)** : écartée aujourd'hui. Rouvrir si un pack a un vrai cas.

## Reste à faire

- **D1437** : l'unité d'une série de mesures (`series`) change sans conversion. Les points sont dans O2, pas dans l'objet.
- **D1510** :
  - Le plan se refait juste avant l'écriture, pas dans sa transaction. La version et les valeurs sont relues dans la transaction. Un verrou posé ou un élément créé dans cet intervalle n'est pas vu.
  - Un type de lien n'a pas encore de plan. La règle D1437 le protège seule.
  - Le plan ne voit pas une propriété lue à travers un lien suivi.
  - Un type système sans propriété ajoutée par l'org n'a pas de verrou.
  - La page Packs ne montre pas les éléments qu'une montée de version casse. Elle montre les valeurs et les verrous.
  - Le serveur lit tous les documents de l'org à chaque plan. Au-delà de quelques milliers, il faut un index des types nommés.
- **D1438** : restent la condition qui compare la personne à l'objet (après D1442), la saisie des attributs d'un lien dans l'éditeur d'actions, et les modes `autonomous`, `validator` et `chain` pour une machine (D563). Un lien inconnu dans `writes` n'est vu qu'au moment de l'action, car un pack écrit ses types avant ses liens.
- **D1444, règles et flows** : une règle ou un flow ne lit pas encore une dérivée. Le calcul existe pour la fiche et la requête seulement.
- **D1444, colonnes** : la liste des objets ne propose pas encore une dérivée comme colonne. La fiche les montre toutes.
- **D1445, données réelles** : la coupe de `cited_codes` et `activity_codes` à la virgule n'est pas vérifiée sur les données des orgs. Aucun code du dépôt n'écrit ces deux propriétés.
- **D1445, coupe dans l'UI** : le formulaire de conversion met une valeur dans une liste d'une valeur. Couper un texte à un séparateur demande l'API ou un pack.
- **D1446, motif** : une propriété n'a pas encore de motif (expression régulière). Une contrainte n'en a donc pas non plus.
- **D1446, pack importé** : le serveur garde un pack importé avec ses contraintes déjà copiées. Si une contrainte d'un pack requis change, le pack importé garde l'ancienne copie jusqu'à sa prochaine importation.
- **Ontologie complète** : fin de D1443, lots ON6 et ON7 (§12.2) et choix de Shan (§12.6). Chaque nouveau terme
  visible entre au lexique (`design-system.md` §7) et dans sa garde avec son lot.
