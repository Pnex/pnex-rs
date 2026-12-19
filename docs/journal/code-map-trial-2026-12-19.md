# Essai réel de la carte du code, sans clone (2026-12-19)

## But

Le banc du même jour (`code-map-bench-2026-12-19.md`) comparait deux agents dans un clone. Cet essai mesure le cas pour lequel la carte existe : personne n'a de clone.

## Montage

- Un serveur de `main` tourne en local, sur une copie de la base de développement. Un admin a suivi le guide utilisateur.
- Le dépôt lu est pnex-rust, servi par un serveur git local. Les deux pipelines du guide le lisent.
- Les binaires sont des binaires de développement, sans optimisation.

## Résultats

| Étape | Mesure |
|---|---|
| Carte du code | 159 403 lignes en 203 s : 5 480 fichiers, 33 570 symboles, 70 225 liens, 50 128 passages |
| Historique | 30 467 lignes en 26 s |
| Les neuf questions du pack `code_map` | 0,4 à 2,4 s chacune |
| Flow : un message d'erreur, ses commits suspects et le code de la ligne | réponse juste, sans LLM |
| Agent sans clone, cinq questions | 5 réponses exactes sur 5, 94 s en tout, 0,42 $ |

L'agent est Claude Code avec Sonnet 5.5, dans un dossier vide. Son seul outil pose les questions à PneX.

| Question | Durée | Tours | Jetons lus |
|---|---|---|---|
| Huit appelants d'une fonction | 16 s | 4 | 48 703 |
| Routes touchées par un changement | 38 s | 14 | 103 271 |
| Sujet : refuser une archive piégée | 19 s | 6 | 43 702 |
| Commits d'un fichier après une date | 8 s | 3 | 23 053 |
| Commits derrière une erreur | 13 s | 4 | 33 228 |

## Défauts trouvés

- **Appels manqués** : `openobserve::f()` ne donnait aucun lien quand `openobserve/mod.rs` réexporte `f` depuis un autre fichier. Corrigé, niveau `name` : 59 appels de plus dans ce dépôt.
- **Faux liens donnés comme sûrs** : `store.delete()` menait au fichier `secrets/store.rs`, car la variable porte le nom d'un fichier. En Rust, C++, PHP et Ruby, un point ne suit plus jamais un module. La comparaison des deux cartes montre 82 liens retirés. Un échantillon de 28 liens contient une vingtaine de faux liens, et quelques liens C++ justes par hasard (`pnex.loop()`).
- **Carte figée** : après une mise à jour de PneX, un dépôt inchangé gardait la lecture de l'ancien lecteur. Corrigé : la version de PneX entre dans la comparaison.
- **Guide** : `pseudonym()` échoue si le worker n'a pas `PNEX_PSEUDONYM_KEY`. Le guide le dit maintenant, et `compose.app.yaml` transmet la clé.
- **Guide** : un serveur git sans TLS est refusé tant que l'admin de la plateforme n'autorise pas son hôte. Le guide le dit maintenant.

## Limites

- L'assistant de PneX n'a pas été essayé : la base locale n'a plus de clé de modèle.
- Aucun agent hébergé n'a tourné dans un vrai bac, et l'outil de l'essai a remplacé la passerelle.
- Chaque question a une seule exécution.
