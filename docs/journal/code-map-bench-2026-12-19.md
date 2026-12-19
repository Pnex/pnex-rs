# Carte du code : un agent avec et sans la carte (2026-12-19)

## Résumé

Dix questions sur pnex-rust ont été posées à deux agents. Les deux agents ont un clone du dépôt, `grep` et `git`. Un seul a aussi la carte. Les deux ont donné dix réponses exactes. L'agent avec la carte a pris plus de temps et a lu plus de jetons. Dans un clone, la carte n'aide donc pas un agent sur ces questions.

## Méthode

- Dépôt : pnex-rust au commit `e136e74d`, sans `CLAUDE.md` ni réglage d'agent.
- Carte : construite par le pipeline et lue par `query_code`, avec la compétence remise aux agents hébergés.
- Agent : Claude Code sans écran, modèle `claude-sonnet-5-5`, quatre exécutions à la fois.
- Réponses attendues : établies avec `git` et la lecture du code, sans la carte, avant les exécutions.
- Note : une réponse est exacte si la liste rendue est égale à la liste attendue.

## Résultats

| Mesure, total des dix questions | Avec la carte | Sans la carte |
|---|---|---|
| Réponses exactes | 10 | 10 |
| Durée cumulée | 112 s | 80 s |
| Tours | 57 | 43 |
| Jetons lus, cache compris | 570 846 | 407 040 |
| Jetons écrits | 11 578 | 10 180 |
| Coût | 0,43 $ | 0,46 $ |

| Question | Avec la carte | Sans la carte |
|---|---|---|
| Huit appelants d'une fonction | 17 s | 11 s |
| Six appelants d'une fonction | 11 s | 11 s |
| Appelants d'un nom défini dans plusieurs fichiers | 10 s | 8 s |
| Routes touchées par un changement | 22 s | 17 s |
| Sujet : masquer un jeton | 6 s | 5 s |
| Sujet : refuser une archive piégée | 5 s | 5 s |
| Sujet : adresse IPv4 permise | 16 s | 5 s |
| Commits d'un fichier après une date | 7 s | 6 s |
| Commits derrière une erreur | 14 s | 8 s |
| Dernier commit avant une date | 4 s | 4 s |

## Constats

- L'agent avec la carte lui a posé une question dans cinq cas sur dix. Dans les cinq autres, il a employé seulement `grep` ou `git`.
- Les réponses de la carte sur les appelants et les routes ont été suivies d'une lecture du code, qui ajoute des tours.
- Une recherche de six mots par `code_search` a rendu 40 000 caractères.
- Le coût est proche, car le cache réduit le prix des jetons relus.

## Limites

- Chaque question a une seule exécution par agent. Les écarts de quelques secondes ne prouvent rien.
- Les questions sont faciles pour `grep` : les noms sont connus ou presque.
- Le cas sans clone n'a pas été mesuré : l'assistant, un flow, plusieurs dépôts. L'agent sans carte n'y peut pas répondre.
- Le banc a refusé quelques commandes (`awk`, boucles) aux deux agents : 4 avec la carte, 5 sans. Ces refus ajoutent des tours.
- Aucun agent hébergé n'a tourné dans un vrai bac.

## Suite donnée

La compétence des agents hébergés disait de demander à la carte avant de lire un dépôt. Elle dit maintenant de l'employer pour un dépôt sans clone, et de préférer `grep` et `git` dans un clone.
