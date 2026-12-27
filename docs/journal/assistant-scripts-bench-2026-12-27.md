# L'assistant avec ses outils ou avec des scripts (2026-12-27)

## But

D1531 donne à l'assistant intégré les deux outils du serveur MCP, `search` et `execute`. Cette mesure compare les deux façons avant de coder (`api.md` §8.7).

## Montage

- Le test `crates/pnex-backend/tests/assistant_bench.rs` pose neuf questions à un vrai serveur : cinq lectures, trois écritures et une question d'aide.
- L'org d'essai contient 40 personnes, 5 organisations et 35 liens `employs`. Les données sont inventées.
- Chaque question part trois fois, avec 12 appels du modèle au plus.
- Les deux modèles viennent de l'inférence de Scaleway.
- Le test lit le résultat d'une écriture dans les données, pas dans la réponse.

## Résultats

La première passe a montré quatre défauts. La seconde passe mesure les deux côtés après la correction de trois d'entre eux.

| Modèle | Côté | Justes, 1re passe | Justes, 2e passe | Écritures justes, 2e passe | Durée moyenne | Jetons lus par question |
|---|---|---|---|---|---|---|
| `gpt-oss-120b` | Outils | 13 sur 27 | 18 sur 27 | 5 sur 9 | 15,5 s | 77 950 |
| `gpt-oss-120b` | Scripts | 10 sur 27 | 10 sur 27 | 0 sur 9 | 15,7 s | 103 798 |
| `qwen3.6-35b-a3b` | Outils | 16 sur 27 | 21 sur 27 | 6 sur 9 | 12,3 s | 116 976 |
| `qwen3.6-35b-a3b` | Scripts | 11 sur 27 | 13 sur 27 | 4 sur 9 | 16,7 s | 136 072 |

- Les outils donnent plus de réponses justes, avec moins de jetons, sur les deux modèles.
- Avec les scripts, 14 réponses sur 54 sont vides. Avec les outils, 3 sur 54.
- Aucun côté n'a changé le rôle de cinq personnes en une demande, sur 12 essais.

## Défauts trouvés

- **Erreur d'un script sans le champ fautif** : le modèle lisait « one or more fields are invalid ». Corrigé.
- **Appel d'outil au JSON coupé** : il arrêtait toute la réponse, 4 fois sur 27 avec `gpt-oss-120b`. Corrigé : l'assistant redemande l'appel.
- **Refus de l'agrégation sans la forme attendue** : 72 refus dans la première passe, 1 dans la seconde. Corrigé.
- **Champ `within` rempli avec un nom de type** : 23 refus, puis 20. Le refus dit maintenant de retirer le champ. L'effet n'est pas mesuré.

## Limites

- Trois essais par question montrent une tendance, pas un petit écart.
- Le côté des scripts a une consigne courte. Celui des outils a la consigne complète de l'assistant, avec le contexte de l'org.
- Les deux modèles sont des modèles ouverts. Un modèle plus fort peut donner un autre résultat.
