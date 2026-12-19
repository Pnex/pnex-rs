# Essai réel des noms partagés entre dépôts (2026-12-19)

## But

Le lot CM4 relie les dépôts d'une carte par leurs noms partagés (`code-map.md` §3.7). Cet essai mesure si les liens sont justes sur de vrais dépôts.

## Montage

Le lecteur a lu les fichiers actuels de neuf dépôts de PneX. Un script a ensuite relié les noms avec la règle de `code_between`. Le pipeline et la requête nommée ont leur propre test (`tests/connectors.rs`). Le binaire est un binaire de développement, sans optimisation.

## Résultats

| Mesure | Valeur |
|---|---|
| Noms trouvés | 12 476 |
| Durée | 47 s pour pnex-rust, 15 s pour les huit autres dépôts |
| Liens entre dépôts | 90 : 55 routes, 35 variables d'environnement |
| Routes | 43 liens entre une application métier et l'API de PneX. Sur 30 liens de routes relus, 4 sont faux |
| Images, topics, tables | Aucun lien |

Les 30 liens relus sont les 12 liens sans cette application, et 18 de ses 43 liens, tirés au hasard.

## Défauts trouvés

- **Préfixe seul** : `/api/v1` et `/api/{}` comptaient comme des routes. Corrigé : une route a un nom en plus de sa racine.
- **Topic sans nom** : un topic fait d'une seule variable donnait `{}`. Corrigé.
- **Variables du système** : `HOME` reliait des dépôts sans rapport. Corrigé pour sept noms.
- **Homonymes** : `/flows` et `/files/{}` existent dans plusieurs projets. Ces trois faux liens restent. La colonne `written` montre l'hôte, quand le fichier le donne.

## Limites

- Les images de PneX ne sont pas reliées à leur déploiement : la CI construit leur nom à l'exécution.
- Les corrections viennent après la mesure. Les nombres ci-dessus sont ceux d'avant.
- Aucun de ces dépôts ne partage un topic ou une table SQL avec un autre. Les tests couvrent ces deux cas, pas cet essai.
