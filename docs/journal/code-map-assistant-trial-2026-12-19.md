# Essai de l'assistant sur une carte de trois dépôts (2026-12-19)

## But

L'assistant de PneX n'avait jamais répondu avec une carte du code (`code-map.md` §7). Cet essai le mesure, et il fait passer les noms partagés (D1371) par un vrai serveur.

## Montage

Un serveur isolé a lu trois dépôts publics : pnex-rust, pnex-deploy et pnex-flow. Le modèle est `claude-opus-5-5`. Les binaires sont des binaires de développement. Les réponses attendues viennent de `git grep`, lancé avant les questions.

## Résultats

| Étape | Mesure |
|---|---|
| Carte du code | 200 484 lignes en 4 min 35 s |
| Historique | 28 839 lignes en 3 min 49 s, en même temps que la carte |
| Réponse du serveur à une question | 0,5 à 3 s |

| Question | Qui répond | Résultat |
|---|---|---|
| Dépôts qui utilisent une route | Assistant, 19 s | Lignes citées justes. Deux appels manquent (PowerShell, `curl` dans un texte Rust) |
| Ce qui relie deux dépôts | Assistant | 27 liens, les mêmes que ceux de la carte |
| Qui règle et qui lit une variable | Assistant | Lignes citées justes. La lecture par un modèle nginx manque |
| Dépôts qui utilisent une image | Serveur, sans modèle | Aucun ne la construit, ce qui est juste. Trois lignes manquaient |
| Appelants et commits d'une fonction | Serveur, sans modèle | Juste : 4 appels, 2 commits |
| Topic entre deux dépôts | Serveur, sans modèle | Aucun, ce qui est juste |

L'assistant devait répondre aux six questions. Après la troisième, le fournisseur du modèle a refusé chaque appel (HTTP 400). La cause n'est pas connue.

## Défauts trouvés

- **Image entre accolades** : `{ name: pay, image: "…" }` ne donnait aucune ligne. Corrigé.
- **Liste dite complète** : l'assistant a écrit qu'aucune ligne ne manquait. Corrigé dans la description des questions : elle dit ce que la carte ne lit pas. L'effet sur l'assistant n'est pas mesuré.
- **Colonne `masked`** : l'assistant l'a prise pour un nombre de fichiers cachés. C'est le nombre de secrets masqués. La description le dit maintenant.
- **Nom court d'un dépôt** : `pnex-deploy` au lieu de `shop/pnex-deploy` ne donnait aucune ligne. L'assistant s'est corrigé seul. La description donne maintenant la forme attendue.
- **Raison d'un refus** : PneX montre seulement « HTTP 400 » à l'admin qui teste un fournisseur. Défaut hors de la carte, pas corrigé.

## Limites

- Trois réponses de l'assistant, une seule exécution chacune.
- Aucun agent hébergé n'a tourné dans un vrai bac.
