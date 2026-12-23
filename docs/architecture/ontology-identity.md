# Identité des objets : clés, identités externes, même entité (D369, D1056, D1057, D1402–D1406)

## Résumé

PNeX doit reconnaître un objet quand une source, un flow ou une personne en parle de nouveau. Trois clés le font : la clé naturelle d'un type, l'identité externe donnée par un autre outil, et le lien vers un objet connu. Quand deux fiches désignent la même entité réelle, un lien le dit, sans fusion. Les packs déclarent les indices qui rapprochent deux fiches. Ce document est pour les auteurs de packs et les développeurs du noyau.

## Concepts

Les termes du noyau (Objet, Lien, Pack, Proposition) sont dans `ontology.md`. D369 définit le système externe et l'identité externe.

- **Identité** : jugement qui dit que deux objets sont, ou ne sont pas, la même entité réelle (D1402).
- **Groupe d'identité** : objets reliés de proche en proche par des liens `same_as` ouverts (D1403).
- **Indice** : ce que deux objets d'un type partagent, ou ce qui les oppose, avec son poids (D1405).

## Décisions

### D369 — Identité externe et frontière des transactions

Conception validée par Shan le 2026-11-30.

**Concepts.**
- **Système externe** : un outil hors de PNeX qui donne ses propres identifiants (`odoo`,
  `hubspot`). Sa clé suit `valid_key`.
- **Identité externe** : le couple (système externe, identifiant externe) d'un objet ou d'un lien
  de l'org. Un objet a au plus une identité par système. Une identité désigne au plus un objet
  vivant par org.

```mermaid
classDiagram
  Objet "1" --> "0..*" IdentiteExterne : est connu sous
  Lien "1" --> "0..*" IdentiteExterne : est connu sous
  IdentiteExterne : system
  IdentiteExterne : external_id
  IdentiteExterne : version
  IdentiteExterne : synced_at
  IdentiteExterne : direction
```

**Règles.**
- L'identité externe vit dans une table du noyau, `external_ids`, pas dans une propriété de pack.
  Aucun pack ne crée de champ `<outil>_id` ni de clé `outil:<id>` dans `ref` ou `notes`.
- Une ligne porte : `system`, `external_id`, `version` (etag ou numéro de révision, optionnel),
  `synced_at`, `direction` (`in`, `out`, `both`). Unicité : (org, système, identifiant externe,
  nature de la cible).
- Le nœud `object_upsert` accepte la clé `@external:<system>`. Il lit l'identifiant dans
  `msg.external_id`. Il trouve l'objet par son identité externe, ou il le crée et écrit l'identité
  dans la même transaction. Cette clé refuse `propose` : une proposition ne porte pas d'identité.
- Un mapping d'import accepte la même clé. La valeur se lit sous `properties`, comme `@id`.
- Un filtre de requête (D185) accepte la clé `@external:<system>` avec `eq`, `in`, `exists` et
  `missing`. Le filtre compare seulement les identités de l'org de l'objet. Un autre opérateur est
  refusé (400). Le filtre vaut dans `filters`, dans `reached` et dans le `where` d'une métrique.
- L'option `with_external_ids` d'une requête donne à chaque ligne `external_ids` (système →
  identifiant). Le serveur lit les identités d'une page en une seule requête SQL. Le nœud
  `ontology_query` a la même option.
- Le nœud `link_upsert` peut nommer une extrémité par son identité externe : `source_key` ou
  `target_key` vaut `@external:<system>`. L'identifiant se lit dans `msg.payload.source_external_id`
  ou `msg.payload.target_external_id`. Une identité inconnue donne la même réponse qu'un id
  inconnu.
- Le nœud `link_upsert` peut aussi nommer le lien lui-même : `link_key` vaut `@external:<system>`,
  et l'identifiant se lit dans `msg.payload.link_external_id`. Une identité inconnue crée le lien
  et son identité dans la même transaction. Un lien ouvert de la paire sans identité la reçoit.
  Si le lien trouvé relie d'autres extrémités, le nœud le ferme et ouvre le lien de la nouvelle
  paire, qui reprend l'identité, en une transaction (choix de Shan, 2026-12-03). Cette clé refuse
  `propose`.
- Un objet archivé ou un lien fermé cède son identité à la nouvelle cible. Une cible vivante la
  garde : l'écriture est refusée (`ontology-external-id-taken`).
- Une synchro envoie la `version` qu'elle a lue dans `expected_version`. Si la version stockée est
  différente, le serveur refuse l'écriture (`ontology-external-version-conflict`). Ainsi, une
  synchro n'écrase jamais une version qu'elle n'a pas lue.
- Un effacement (D610) supprime les identités externes de l'objet effacé.
- Les changements sortants vers un outil externe passent par la boîte d'envoi durable (D1061).
- Les écritures chiffrées (mouvements de stock, lignes de facture, temps passés) vont dans des
  tables dédiées en ajout seul. L'ontologie reste le graphe des choses.

**Interfaces.**
- `GET /api/v1/ontology/objects/{id}/external-ids` : liste (`ontology:read`).
- `PUT /api/v1/ontology/objects/{id}/external-ids/{system}` : écrit ou remplace (`ontology:write`).
- `DELETE /api/v1/ontology/objects/{id}/external-ids/{system}` : retire (`ontology:delete`, exclu du
  MCP comme destructif).
- `GET /api/v1/ontology/external-ids?system=…&external_id=…&kind=object|link` : résolution vers
  l'objet ou le lien (`ontology:read`).
- Les mêmes routes existent sous `/ontology/links/{id}`.

**Données existantes.** Le moteur ne lit jamais une clé `outil:<id>` écrite dans une propriété.
Un client qui en a écrit les réécrit par l'API dans `external_ids`, puis vide la propriété.

### D1056 — Clé naturelle composée, forme stockée des points de contact

- Une propriété `unique` peut déclarer `unique_with` : des propriétés sœurs obligatoires qui
  complètent la clé naturelle (D302). Le moteur garde alors un objet vivant par org, type et
  ensemble de valeurs. Un identifiant est unique par `kind` et `value` : le même texte sous deux
  natures donne deux objets.
- Une propriété texte peut déclarer `normalize: email` ou `normalize: phone`. Une adresse est
  stockée sans espace et en minuscules. Un numéro est stocké au format international E.164
  (`+33612345678`). Le moteur refuse une valeur qui ne prend pas cette forme, par exemple un numéro
  sans indicatif pays. Le moteur ne devine jamais le pays : un import lit un numéro national avec
  le pays de sa source (conversion `phone:FR`).
- Une valeur de téléphone peut aussi arriver sous la forme `{number, country}` (code ISO 3166) : le
  moteur la stocke en E.164 avec ce pays (choix de Shan, 2026-12-03). Le champ téléphone de l'UI
  envoie cette forme avec le pays choisi à côté du numéro. Le nœud `object_upsert` donne un pays par
  propriété (`phone_countries`) aux valeurs texte du message.
- `normalize: profile_url` donne l'adresse canonique d'un réseau de profils déclaré par un pack
  (D951). Sur un autre site, l'adresse passe en `https`, sans fragment ni `/` final.
- `normalize_by` choisit la forme selon une énumération sœur. La `value` d'un identifiant suit son
  `kind`.
- `final_of: <clé>` déclare une paire IA / humain (`proposals.md` D1136). Cette propriété texte
  porte le texte final de la propriété texte sœur que l'IA écrit. `final_by: <clé>` nomme la
  propriété texte sœur qui porte l'e-mail de l'auteur du texte final.
- `input_of: <clé>` déclare que cette propriété texte garde l'entrée du texte IA de la propriété
  sœur (`payload.input` de `llm_text`). Le rejeu d'une compétence la lit (`proposals.md` D1148).
- Un filtre `eq`, `ne` ou `in` d'une requête sur un type prend la forme stockée de sa propriété.
- Le nœud `object_upsert` met les valeurs sous leur forme stockée avant de chercher l'objet et avant
  de contrôler les oppositions (D447, D610). Les oppositions et les effacements comparent ainsi les
  mêmes formes, quel que soit le type qui porte la donnée.
- Une adresse partagée par plusieurs personnes est un seul identifiant, relié à chacune par
  `uses_identifier`. L'attribut `source` du lien dit où le lien a été trouvé. Le début de validité du
  lien donne sa date.

### D1057 — Objet retrouvé par son lien

- Le nœud `object_upsert` accepte la clé `@linked:<link_type>`. Il lit l'id d'un objet de l'org
  dans `msg.linked_id`. Il trouve l'objet vivant de son type relié à cet objet par un lien ouvert
  de ce type. Sinon, il crée l'objet et le lien dans la même transaction.
- L'objet écrit est la source du lien si son type est dans `from_types`. Sinon, il est la cible.
- Le déploiement refuse le nœud si son type n'est ni dans `from_types` ni dans `to_types`. À
  l'exécution, le lien passe les contrôles habituels : types des extrémités et oppositions (D447).
- Si plusieurs objets sont reliés, le nœud met à jour le plus récent.
- Cette clé refuse `propose`, comme `@external`.

### D1402 — Une identité est un lien, jamais une fusion

Décision de Shan du 2026-12-19. Elle remplace la fusion de doublons (`cases.md` K62). Codé.

Une même personne peut avoir plusieurs fiches : plusieurs noms, plusieurs pièces d'identité,
plusieurs véhicules. Le même cas existe pour une société lue dans deux registres, ou pour une machine
connue de deux outils. Une fusion perd l'origine de chaque fait, et une fusion fausse ne se défait pas.

Deux liens système portent le jugement :

| Lien | Sens |
|---|---|
| `same_as` | les deux objets sont la même entité réelle |
| `different_from` | les deux objets sont deux entités différentes, malgré ce qu'ils partagent |

- Les deux liens sont symétriques. Ils relient deux objets du même type, quel que soit ce type.
- L'attribut `reason` est obligatoire : il dit ce qui prouve le jugement. C'est une donnée personnelle.
- Chaque objet garde ses propriétés, ses liens et leur provenance.
- Fermer le lien défait le jugement. Le lien fermé reste dans l'historique.
- Un lien ouvert est un jugement rendu. Une identité seulement possible est une proposition
  `link_create` (D367), avec sa confiance et ses preuves.
- Un chemin et un voisinage ne suivent pas `different_from`, sauf si l'appelant le demande.
- Effacer une personne propose l'effacement des fiches reliées par `same_as`, dans les deux sens.
- L'ancienne route `POST /resources/edges` refuse ces deux liens, car elle ne porte pas de motif.

### D1403 — Un groupe ne se contredit jamais

Codé. Un **groupe d'identité** est l'ensemble des objets reliés de proche en proche par des liens
`same_as` ouverts.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  A[Fiche A] ---|same_as| B[Fiche B]
  B ---|same_as| C[Fiche C]
  A -. "different_from : refusé" .- C
  D[Fiche D] ---|different_from| A
  D -. "same_as : refusé" .- C
```

Le serveur lit le groupe entier avant d'écrire. Il refuse un lien qui mettrait deux objets déclarés
différents dans le même groupe, avec 409 `ontology-identity-conflict`. Une personne ferme alors le
lien qui est faux.

### D1404 — Lire le groupe comme une seule entité

Codé (lot ER2, 2026-12-19).

- La requête D185 a l'option `resolve_identity`. Au départ et à chaque saut, elle étend chaque objet à
  son groupe. `same_as` ne compte pas dans les 4 sauts. La route `GET /ontology/path` a la même option.
- Le groupe se calcule à la lecture, à l'instant `as_of`. PNeX ne stocke aucune fiche maîtresse.
- Une ligne de résultat reste une fiche. Les fiches d'une même entité portent la même valeur
  `identity`. Un agrégat compte donc des fiches, pas des entités.
- `count` compte les fiches, `entities` compte les entités. Au-delà de 10 000 fiches, la réponse ne
  donne pas `entities`.
- Plusieurs filtres peuvent tenir sur des fiches différentes de la même entité. Le nom peut être sur
  une fiche et la date de naissance sur une autre. Une telle requête prend 8 conditions au plus et
  s'arrête après 5 secondes, avec 503 `ontology-aggregate-timeout`.
- Le nœud de flow `ontology_query` a la même option et sort `identity` avec chaque objet.
- L'onglet « Même entité » d'un objet montre ses fiches, les motifs, les propriétés et les liens. Deux
  valeurs différentes s'affichent côte à côte, chacune avec sa fiche. « Séparer » ferme un lien.
- L'onglet lit 100 fiches au plus et donne le total.
- Mesure sur 150 k objets et 1,3 M liens (2026-12-19) : 3 ms pour une personne et deux sauts, 0,4 s pour
  les 100 k personnes, 5 s pour les 100 k personnes et un saut.
- Le chemin d'un dossier suit toujours le groupe. Le graphe du dossier dessine les liens `same_as`.
- Le masquage des données personnelles s'applique à chaque fiche, comme sans l'option.

### D1405 — Les règles de rapprochement sont dans les packs

Codé (lot ER3, 2026-12-19). Un type déclare ses indices dans `clues`. Le moteur ne connaît aucun métier.

| Poids | Exemple | Effet |
|---|---|---|
| `strong` | même pièce d'identité | une proposition |
| `weak` | nom proche, même véhicule, même adresse | deux indices faibles font une proposition |
| `against` | deux lieux éloignés à la même heure, dates de naissance différentes | retire la proposition et le dit |

| `on` | Ce que l'indice compare |
|---|---|
| `property` | la valeur d'une propriété `key` |
| `link` | un objet relié aux deux fiches par un lien ouvert de type `key` |
| `name` | les titres, et les noms reliés par le type `key`, à quelques lettres près et dans tout ordre |
| `place` | deux lieux à plus de 50 km, par des liens `key` dont les deux dates se recouvrent |

`only` limite un indice aux liens qui portent ces attributs. Exemple : `{kind: lives}`. Un type accepte
16 indices au plus.

```mermaid
---
config:
  layout: elk
---
flowchart LR
  E[Objet ou lien changé] --> F[Flow de rapprochement]
  F --> P[Proposition same_as et ses indices]
  P --> G{Mode de l'org D563}
  G -->|accepté| L[Lien same_as]
  G -->|rejeté| R[Jamais reproposé]
```

- Le rapprochement est un lien déduit. Il tourne donc dans un flow, pas dans un pipeline (D998). Le
  nœud `identity_match` lit `msg.payload.object_id` et compare cet objet aux autres de son type.
- Sans réglage de l'org, une personne décide (D563). L'option `automatic` du nœud relie tout de suite
  une paire qui a un indice fort et aucun indice contraire. Une fiche qui fait déjà partie d'un groupe
  passe toujours par une personne.
- Entre deux personnes, PNeX peut proposer `same_as` (choix de Shan, 2026-12-19, qui lève
  l'interdiction K11 pour ce cas). Les deux fiches doivent être dans le même dossier ouvert, et ce
  dossier doit déclarer sa base de traitement (K38).
- Une personne décide toujours entre deux personnes, quel que soit le réglage de l'org. Il en va de
  même entre deux groupes de plusieurs fiches, où un seul lien faux relie beaucoup d'objets. Le serveur
  refuse toute autre écriture avec 409 `ontology-identity-person` : flow, import, règle, agent,
  assistant et client MCP, même pour un lien déjà fermé.
- Un indice partagé par plus de 10 entités, comme le téléphone d'un standard, perd son poids.
- Un rejet dit « pas assez de preuves ». Il n'écrit pas `different_from`, qui est un autre jugement.
  La paire ne revient pas. Un lien `same_as` fermé a le même effet.
- Quand les indices changent, le flow retire sa proposition ou la dépose avec le nouveau motif.
- Le motif cite ce que les fiches partagent. Il est classé personnel. `evidence` ne donne que le nom
  des indices. Le titre d'un objet marqué n'apparaît jamais.
- Le nœud lit les indices contraires de la fiche reçue, pas ceux des autres fiches de son groupe. La
  personne qui décide les voit dans l'onglet « Même entité ».
- Une passe compare 200 fiches au plus, les mieux placées d'abord. Elle lit par fiche les 20 noms portés
  et les 200 présences datées les plus récents.
- Effacer une personne retire le motif des propositions qui la citent.
- Déclarer la base de traitement d'un dossier ne relance pas le flow. Le changement suivant d'une
  fiche ou d'un de ses liens le relance.

### D1406 — Les pièces d'identité et les véhicules deviennent des données typées

Codé (lot ER3, 2026-12-19), pack `investigation` 3.4.0.

- **Pièce d'identité** (`identity_document`, lien `holds_document`) : nature, pays émetteur, numéro,
  dates de validité. Les trois premiers forment la clé, car deux pays peuvent donner le même numéro.
- **Véhicule** (`vehicle`, liens `drives` et `has_plate`) : il est relié à sa plaque par un lien daté.
  Une plaque change, le véhicule reste.
- **Nom porté** (`borne_name`, lien `bears_name`) : il est relié à la personne par un lien daté et
  sourcé. Il remplace le texte libre `aliases`, que le moteur ne pouvait ni dater ni comparer. Une org
  qui a rempli `aliases` garde cette propriété.
- **Date de naissance** (`birth_date`) sur la personne.

Le pack livre deux flows en brouillon, un pour les personnes et un pour les organisations. Effacer
une personne propose d'effacer ses pièces et ses noms portés.

## Reste à faire

- **D369** : l'onglet Provenance montre les identités externes d'un objet. Un membre qui a
  `ontology:delete` peut en retirer une, après confirmation. Écrire une identité à la main reste
  réservé à l'API (choix de Shan, 2026-12-03). Dans l'onglet Liens, une ligne se déplie et charge
  les identités de son lien. La boîte d'envoi des changements sortants (D1061) a ses routes, ses
  nœuds de flow et son onglet. La référence d'un objet vers
  un objet d'une autre org par clé naturelle (`legal-research.md` §3.4) est un autre concept, le
  « Renvoi » (« Cross-reference », choix de Shan, 2026-12-03). Il n'est pas encore codé.
- **D1056** : depuis `crm` 4.4.0, `lead.phone` a `normalize: phone`, sans migration (choix de Shan,
  2026-12-03). Un lead dont le numéro stocké est national est refusé à sa prochaine modification,
  jusqu'à ce que son numéro passe au format international.
