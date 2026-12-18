# Registres étrangers (Suisse, Mexique, Canada) et cibles sur la carte : leçons et pistes (2026-12-18)

## Résumé

Shan voulait les registres d'entreprises de la Suisse, du Mexique et du Canada « comme pour la France ». Il voulait aussi voir les entreprises intéressantes de ces pays sur la carte et dans la liste d'une application cliente. Tout a d'abord été monté en pipelines d'org dans une org pilote, sans toucher à pnex-rust. Les packs pays sont venus ensuite, une fois les données validées : `companies_ch`, `companies_mx`, `companies_ca` (commit `93da1b29`). Le moteur n'a pas été modifié. Cette note liste ce qui a coincé en route, puis les points à discuter.

## Ce qui tourne dans l'org pilote

| Pipeline d'org | Source | Lignes ou objets |
|---|---|---|
| `ch_zefix_companies` | SPARQL LINDAS (Zefix), un CSV de 480 Mo | 799 299 entités actives |
| `mx_denue_establishments` | INEGI DENUE, 33 zips par État, latin-1 | 6 148 247 établissements |
| `ca_federal_corporations` | Corporations Canada, CSV quotidiens | 698 024 sociétés fédérales actives |
| `geonames_postcodes` | GeoNames, codes postaux CH et CA | 905 202 positions |
| `ch_targets`, `mx_targets`, `ca_targets` | les Tables ci-dessus et `gleif_entities` | 300, 1 100 et 66 `organization` en `target`, avec 299, 1 345 et 66 `map_pin` |

Les documents sont gardés par l'application cliente, hors de pnex-rust. Les trois Tables de registre portent le même nom que dans les packs. Une fois les packs installés dans l'org, il faudra supprimer les pipelines d'org et les requêtes nommées de l'org. Sinon, chaque Table sera écrite deux fois.

## Ce qui a coincé

### Moteur SQL

- **`max_by` et `min_by` absents de la liste blanche.** Il a fallu passer par `row_number()` pour prendre « l'activité du plus grand site ». C'est une forme courante dès qu'on regroupe des sites par société.
- **Table de l'org non déclarée.** L'erreur dit seulement « table 'datafusion.public.ch_zefix_companies' not found ». Il fallait la déclarer dans `tables:` de l'étape `sql`. De plus, `validate` répond `reads: []` même quand le SQL lit trois Tables : rien ne met sur la piste.

### Tests et sonde des pipelines d'org

- **Pas de réponse binaire dans un test d'org.** `given` porte le texte de la réponse. Un zip (DENUE, GeoNames) ne peut donc pas être testé dans un pipeline d'org. Seuls les packs le peuvent, avec des fichiers de fixtures.
- **Clé `given` trop longue.** L'adresse d'un `fetch` avec `params` (une requête SPARQL) dépasse 1 024 caractères. Le YAML refuse alors la clé implicite, avec l'erreur peu parlante `yaml`. Il faut écrire `? "<url>"`. L'adresse doit aussi être encodée exactement comme `reqwest` le fait.
- **Sonde trop longue.** La sonde d'un pipeline qui télécharge 33 zips (620 Mo) dépasse le délai du CLI. Un `for_each` qui ne joue que sa première ligne suffirait pour une sonde.
- **L'aperçu de sonde perd des colonnes sans le dire.** Quand une colonne porte un long texte (l'objet social suisse), les colonnes suivantes disparaissent de `sample`. On a cru l'UID perdu par le SQL.

### Écrire vers l'ontologie

- **Pas de « seulement à la création » par propriété.** Pour ne jamais écraser `account_status` d'une société déjà connue, il faut deux étapes `write` : l'une crée avec le statut (`update: false`), l'autre met à jour sans lui (`create: false`). Un `on_create: true` par propriété rendrait cela en une étape.
- **Un flow ne peut pas placer un `map_pin`.** `object_upsert` n'écrit pas la position d'un POI, et `geo_geocode` ne sert aujourd'hui qu'à la ville des personnes (D1247). Les sites suisses et canadiens sont donc placés au code postal (GeoNames), dans le pipeline, et non par le géocodeur de l'org.

### Suivi et remplacement d'une Table

- **Piège à éviter.** Un `enumerate` suivi par fichier (`month × état`) suivi d'un `write` en `replace` remplace toute la Table par le seul fichier repris le lendemain. Ici, `max_drop_pct` aurait bloqué l'écriture, mais l'État serait resté absent un mois. La bonne forme : suivre le mois seul, faire sortir les fichiers d'une étape `sql` (`VALUES`) et écrire le pays entier d'un coup.

### Données des sources

- **DENUE** écrit 14 707 codes postaux sans leur zéro de tête (`6040` au lieu de `06040`). C'est corrigé par `lpad` dans le pipeline.
- **DENUE** n'a pas de numéro de société, car le RFC n'est pas publié. Les sites sont regroupés par raison sociale, vide sur 84 % des lignes.
- **Zefix (LINDAS)** et **Corporations Canada** n'ont ni activité ni effectif. Les cibles y sont choisies sur des mots (objet social, nom) et sur la présence d'un LEI. C'est bruité : au Canada, « RAIL » attrapait « Railing » avant le passage aux mots entiers.
- **REQ (Québec)** : le fichier est derrière un défi Cloudflare, et la licence (CC BY-NC-SA) interdit l'usage commercial. Il n'est pas chargé.
- **LINDAS** et **ckan.opendata.swiss** refusent parfois l'User-Agent par défaut de curl. Le pipeline envoie un User-Agent de navigateur générique.

### Outillage

- **Tests filtrés sur `pack` et base de données.** `cargo test -p pnex-backend --lib -- pack` lance aussi `pack_settings_are_stamped_for_the_entry_org_only`, qui exige une base PostgreSQL locale (`db_lock.rs:169`). Sans elle, le test échoue, ce qui masque l'état réel des packs.
- **Requêtes nommées de l'org** : `key` est refusé à la création (`not_allowed`), seul l'id les nomme. `named-requests test` exige `--yes` alors qu'il ne fait que lire.

## Pistes d'amélioration

1. Ajouter `max_by` et `min_by` à la liste blanche SQL.
2. `validate` liste les Tables lues. Une Table inconnue renvoie une erreur qui propose `tables:`.
3. Un `given` de test d'org accepte du base64 (`base64:<…>`), ou une pièce jointe du document, pour les zip et gzip.
4. Faire correspondre `given` à `url` + `params` sous forme lisible, plutôt qu'à l'adresse encodée.
5. Une sonde ne joue que la première ligne de chaque `for_each`. Elle marque `truncated` quand l'aperçu coupe des colonnes.
6. Ajouter `on_create: true` par propriété dans le mapping d'objets (D301).
7. Ajouter un flow de pack `companies` : « placer les sites d'après leur adresse ». Il prendrait les `map_pin` sans position, appellerait `geo_geocode` et écrirait leur position. Il faudrait donc que `object_upsert` sache écrire `location`. On remplacerait ainsi les codes postaux GeoNames et le géocodage fait aujourd'hui côté application cliente.
8. Un garde-fou sur `write … replace` dans un run qui ne couvre qu'une partie des éléments suivis : le refuser, ou au moins l'avertir.
9. Écrire un test des requêtes des nouveaux packs, comme `a_french_company_is_found_by_its_name_and_place`. Les requêtes CH, MX et CA n'ont été vérifiées que sur les données réelles de l'org pilote.
10. Mettre `#[ignore]` sur les tests qui exigent PostgreSQL, ou les sortir de `--lib`.
11. Quand un pack est installé, signaler les pipelines d'org qui écrivent une Table du même nom que les siens.

## À discuter

- **Critères de ciblage sur `activity_code` plutôt que `naf`.** NAF et NACE partagent leurs deux premiers chiffres. Avec des critères posés sur `activity_code`, le flow « target score » noterait aussi le secteur des sociétés étrangères. Aujourd'hui, seule la France est notée sur le secteur. Il faudrait d'abord vérifier que toutes les sociétés françaises ont bien `activity_code`.
- **SCIAN → NACE.** La correspondance est écrite en SQL dans le pipeline d'org mexicain, et seulement pour les classes visées. Une table de conversion générique (une Table de référence, ou une conversion D301) serait réutilisable.
- **Taille sans tranche INSEE.** L'application cliente classe la taille par tranche INSEE (`headcount_band`). Faut-il un champ de tranche générique, calculé à partir de `headcount_min` et `headcount_max` ?
- **Indice de taille sans effectif.** Pour la Suisse et le Canada, la présence d'un LEI sert d'indice de taille. Faut-il un enrichissement générique, avec le site web, Wikidata ou le chiffre d'affaires GLEIF ?
- **Faut-il demander un accord au REQ** pour le Québec (groupe.pilotage@req.gouv.qc.ca) ?
- **Les pipelines de cibles restent-ils dans l'org ?** Ils sont propres à une org, puisqu'ils portent son profil de client idéal. Faut-il plutôt une forme générique de pack, avec des critères en réglages ?
