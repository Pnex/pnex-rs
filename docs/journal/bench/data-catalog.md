# Benchmark — Catalogues de données : OpenMetadata et DataHub

**Date :** 2026-12-12 · **Pour :** `docs/architecture/catalog.md` (D1189–D1206).

## 0. Méthode et limites

- Dépôts lus à leur dernier commit du 2026-12-12 : OpenMetadata `5e497f01`, DataHub `907e6d00`. Rien n'a été installé ni lancé.
- Graphe du code, sans LLM : 88 222 nœuds (OpenMetadata), 76 219 nœuds (DataHub). Les tests et l'interface web sont exclus.
- Graphe des docs, lu par LLM : 102 documents choisis sur le catalogue, 464 nœuds. Les plans internes et les guides d'hébergement sont exclus.
- « Payant » veut dire : la doc de l'éditeur réserve la fonction à son offre gérée. Le détail change vite. Revérifier avant toute citation publique.
- Les deux dépôts sont sous Apache 2.0. PNeX reprend les formats et les idées, jamais le code.

## 1. Ce que chaque produit fait, et l'état de PNeX

« Oui » : codé. « Partiel » : une base existe. « Non » : rien.

| Fonction | OpenMetadata | DataHub | PNeX, 2026-12-12 | Reprise (lot) |
|---|---|---|---|---|
| Inventaire des tables d'une base du client | ≈ 56 bases | > 100 sources, toutes familles | Partiel : PostgreSQL et MySQL, à la copie | DC1, DC2 |
| Inventaire des tableaux de bord et des ordonnanceurs | Oui | Oui | Non | DC8 |
| Description et responsable d'une table et d'une colonne | Oui | Oui, types de responsable libres | Non | DC0, DC3 |
| Glossaire : hiérarchie, synonymes, cycle de vie | Oui, avec relecteurs | Oui, cycle de vie à étapes libres | Non | DC0 |
| Relations typées entre termes, RDF, SPARQL | Oui | Oui, payant | Oui pour les liens typés (D179) ; pas de RDF | DC0, DC7 |
| Domaines et produits de données | Oui | Oui | Non | DC0, DC6 |
| Certification | Oui | Payant | Non | DC3 |
| Lignage entre tables | Oui | Oui | Oui (D574, D1089) | — |
| Lignage par colonne | Oui, lecture du SQL | Oui, lecture du SQL, score de confiance | Non | DC4 |
| Propagation des descriptions et des termes | Oui | Descriptions de colonnes ; termes : payant | Marquages seulement (D802) | DC4 |
| Contrôles de qualité | ≈ 30 tests livrés, SQL libre | Payant ; l'offre libre reçoit des résultats de tiers | Partiel : 6 contrôles au commit (D576) | DC5 |
| Détection d'anomalie sur la qualité | Pas trouvé dans le dépôt | Payant, après 14 jours d'historique | Partiel : nœuds de flow sur des séries | DC5 |
| Incidents de qualité | Nouveau, pris en compte, assigné, résolu | Actif, résolu | Non | DC5 |
| Profil d'une table | Complet | Complet | Partiel : lignes et valeurs vides | DC3 |
| Contrats de données | Oui, import et export ODCS | Oui, réduit | Non | DC6 |
| Données personnelles : détection et marquage | Oui, modèles de langue | Oui | Oui (D800–D804), motifs seulement | — |
| Droits | Rôles et politiques | Politiques ; filtrage de la recherche payant | Oui, vérifiés à chaque lecture | — |
| Propositions de changement | Tâches et workflows | Payant | Oui (D367, D1063–D1064) | — |
| Formulaires de complétude | Partiel | Interface payante | Partiel : règles (`analysis.md`), propositions | DC3 |
| Usage : lecteurs, requêtes fréquentes | Oui | Oui, par colonne | Non | DC7 |
| Recherche par le sens | Oui | Oui | Non : lexicale seulement | DC7 |
| Serveur MCP | Oui | Oui ; écriture par proposition payante | Oui (D245) | DC3 |
| Réception d'OpenLineage et lecture de dbt | Oui | Oui | Non | DC2 |
| Agents IA sur le catalogue | Offre gérée | Payant | Oui (agents, porte, évaluations) | DC3 |

**Constat.** PNeX est devant sur la donnée elle-même, l'ontologie, les agents, l'action et le terrain. Les deux produits sont devant sur la **description** de la donnée et sur le nombre de sources. Les fonctions que DataHub fait payer (propositions, surveillance, agents) ont déjà leur moteur dans PNeX.

## 2. Formes à reprendre

| Sujet | Forme lue | Ce que PNeX en garde |
|---|---|---|
| Contrat | ODCS 3.1, import et export, champs inconnus conservés | Le même format d'échange |
| Contrôle | Le **quoi** (règle) séparé du **comment** (horaire, lecture) | La séparation |
| Fraîcheur | Journal de la base, colonne de date, ou annonce par API | Les trois sources |
| Incident | Un seul incident ouvert par contrôle ; un échec après la fin ouvre un nouvel incident | La règle entière |
| Lignage SQL | Arête de colonne, transformation, confiance ; `WHERE` et `JOIN` non comptés | La règle entière |
| Valeur propagée | L'origine reste visible ; une valeur humaine n'est jamais remplacée | La règle entière |
| Certification | Qui, quand, une note ; aucun effet sur les droits | Le même sens, plus un retrait automatique |
| Échange | DataHub écrit toute sa collecte dans un fichier JSON (`file` sink) | Une passerelle qui lit ce fichier |

## 3. Formes à ne pas reprendre

- **Trois à quatre services à exploiter** : base, moteur de recherche, file de messages ou ordonnanceur. PNeX garde PostgreSQL seul.
- **Un connecteur écrit par produit en Python.** PNeX décrit la collecte en YAML, et lit la sortie des connecteurs existants pour le reste.
- **Une colonne = une entité complète dès la collecte.** Le volume explose pour des colonnes que personne ne décrit.
- **Un modèle de métadonnées à part du métier.** Dans PNeX, une Table, un terme, un client et une machine vivent dans la même ontologie.

## 4. Mesure de DC0 : 10 000 Tables (2026-12-12)

Serveur en build de développement, PostgreSQL local, machine chargée. Chaque temps de route est le milieu de 5 appels.

| Mesure | 0 Table | 10 000 Tables |
|---|---|---|
| Création de 10 000 Tables en SQL, sans l'objet | — | 0,12 s |
| Création de 10 000 Tables en SQL, avec l'objet | — | 2,3 s (0,23 ms par Table) |
| Taille de `objects` et de ses index | 0 | 4,3 Mo |
| Recherche globale | 27 ms | 100 à 117 ms |
| Liste des Tables, 50 lignes | 16 ms | 17 ms |
| Fiche d'une Table | — | 16 ms |

**Constat.** Le coût d'un objet par Table est acceptable. La recherche globale lit tous les titres : c'est elle qui grandit avec le nombre d'objets, comme avant DC0.
