# L'assistant avec ses outils ou avec des scripts (2026-12-27)

## But

D1531 donne à l'assistant intégré les deux outils du serveur MCP, `search` et `execute`. Cette mesure compare les deux façons avant de coder (`api.md` §8.7).

## Montage

- Le test `crates/pnex-backend/tests/assistant_bench.rs` pose huit questions à un vrai serveur : cinq lectures et trois écritures.
- Une neuvième question, sur un flow déployé, ne compte pas : elle suppose à tort que l'éditeur refuse l'enregistrement.
- L'org d'essai contient 40 personnes, 5 organisations et 35 liens `employs`. Les données sont inventées.
- Chaque question part trois fois, avec 12 appels du modèle au plus.
- Les quatre modèles viennent de l'inférence de Scaleway.
- Le test lit le résultat d'une écriture dans les données, pas dans la réponse.
- Un nouveau compte a remplacé le juge du test quand il refusait une réponse juste mais plus détaillée.

## Résultats

La première passe a montré quatre défauts. Les chiffres suivants viennent d'après la correction de trois d'entre eux.

| Modèle | Côté | Réponses justes | Écritures justes | Durée moyenne | Jetons lus par question |
|---|---|---|---|---|---|
| `glm-5.3` | Outils | 24 sur 24 | 9 sur 9 | 16,1 s | 77 264 |
| `glm-5.3` | Scripts | 24 sur 24 | 9 sur 9 | 14,8 s | 75 991 |
| `qwen3.5-397b-a17b` | Outils | 21 sur 24 | 6 sur 9 | 4,9 s | 50 711 |
| `qwen3.5-397b-a17b` | Scripts | 15 sur 24 | 4 sur 9 | 17,7 s | 152 682 |
| `qwen3.6-35b-a3b` | Outils | 19 sur 24 | 6 sur 9 | 13,6 s | 129 057 |
| `qwen3.6-35b-a3b` | Scripts | 12 sur 24 | 4 sur 9 | 18,0 s | 151 075 |
| `gpt-oss-120b` | Outils | 15 sur 24 | 5 sur 9 | 16,9 s | 86 358 |
| `gpt-oss-120b` | Scripts | 9 sur 24 | 0 sur 9 | 17,4 s | 116 686 |

- Avec `glm-5.3`, les deux côtés se valent.
- Avec les trois autres modèles, les outils donnent plus de réponses justes, avec moins de jetons.
- Le choix du modèle compte plus que le choix du côté.

## Défauts trouvés

- **Erreur d'un script sans le champ fautif** : le modèle lisait « one or more fields are invalid ». Corrigé.
- **Appel d'outil au JSON coupé** : il arrêtait toute la réponse, 4 fois sur 27 dans la première passe, avec `gpt-oss-120b`. Corrigé : l'assistant redemande l'appel.
- **Refus de l'agrégation sans la forme attendue** : 72 refus dans la première passe, 1 dans la seconde. Corrigé.
- **Flow déployé** : l'assistant disait que l'éditeur refuse l'enregistrement. C'est faux : seul l'assistant ne peut pas le modifier. Corrigé dans sa consigne. L'effet n'est pas mesuré.
- **Champ `within` rempli avec un nom de type** : 23 refus, puis 20. Le refus dit maintenant de retirer le champ. L'effet n'est pas mesuré.

## Limites

- Trois essais par question montrent une tendance, pas un petit écart.
- Le côté des scripts a une consigne courte. Celui des outils a la consigne complète de l'assistant, avec le contexte de l'org.
- Les quatre modèles sont des modèles ouverts. Aucun modèle fermé n'a été essayé.
