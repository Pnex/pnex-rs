---
name: docs-ste
description: Règles d'écriture de docs/ dans pnex-rust (français STE, gabarit, Mermaid, retouche d'un doc). À charger avant toute création ou modification d'un fichier de docs/ (spec, PRD, architecture, roadmap).
---

# Specs et PRD : français STE + Mermaid

Tout document de `docs/` (spec technique, PRD, architecture) suit l'ASD-STE100 adapté au français. Dosage : environ 80 % de prose STE, 20 % de forme dev classique (tableaux, blocs de code, routes, YAML, schémas).

Écriture (ASD-STE100 Issue 9, 2025-01-15 ; numéro de règle entre crochets) :
- **Un mot = un sens** [1.3, 1.11, 9.4] : le lexique de `design-system.md` §7 et les termes définis dans la section Concepts du document. Jamais deux noms pour la même chose, jamais de synonyme pour varier le style. Le lexique tient lieu de dictionnaire STE (qui n'existe qu'en anglais). Les docs emploient les mots de l'UI : « Table », jamais « dataset » ni « jeu de données » en prose (choix de Shan, 2026-11-20). Un identifiant en `code` (`dataset_trigger`, `datasets`) reste tel quel.
- **Termes techniques** [1.9, 1.10] : courts et clairs ; pas de jargon d'équipe ni d'argot. Un terme nouveau est défini dans Concepts avant son premier emploi.
- **Une action = un verbe** [3.7] : « supprimer le job », jamais « procéder à la suppression du job ».
- **Phrases courtes** : 20 mots au plus dans une procédure [5.1], 25 dans une description [6.3]. Un identifiant, un nombre avec son unité, un titre ou un texte entre parenthèses compte pour un mot [8.5, 8.6].
- **Procédure** : une instruction par phrase [5.2], à l'impératif [5.3]. Si le lecteur doit d'abord connaître une condition, la phrase commence par elle, suivie d'une virgule [5.4]. Une note informe, elle ne donne jamais d'ordre [5.5].
- **Voix active** [3.6] : le sujet fait l'action. Passif seulement dans une description, et si l'acteur est inconnu.
- **Temps simples** [3.2, 3.4] : présent, passé composé, futur ; pas de construction verbale complexe. Pas de conditionnel ni de « il conviendrait de » : une exigence dit « doit », une option dit « peut ».
- **Description** : donner l'information pas à pas, un sujet par phrase [6.1] ; des mots-clés qui structurent [6.2]. Paragraphe : un seul sujet [6.5], 6 phrases au plus [6.6].
- **Texte complexe → liste verticale** [4.3] ; lier les phrases d'un même sujet par des mots de liaison [4.4].
- **Groupe nominal** [2.1, 2.2] : 3 mots au plus (« file des jobs du runner du builder » → découper). Un nom technique plus long s'écrit en entier une fois, avec sa forme courte.
- **Pas d'ellipse** [4.2] : ne pas omettre sujet, verbe ni article [4.5] pour raccourcir.
- **Pas de point-virgule** [8.1] : couper en deux phrases.
- **Avertissement** [7.1–7.3] : un mot de niveau (`**Danger :**` perte ou fuite de données, faille de sécurité ; `**Attention :**` panne, dégradation), puis l'ordre ou la condition, puis le risque.
- Identifiants, routes, types, codes d'erreur : en `code`, écrits comme dans le code.

Gabarit (sections dans cet ordre ; omettre une section vide) :
1. **Résumé** : 3 à 5 phrases (quoi, pour qui, pourquoi).
2. **Concepts** : un terme par ligne avec sa définition, puis un diagramme des relations (`classDiagram` ou `flowchart`).
3. **Fonctionnement** : un diagramme par flux ou cycle de vie (`sequenceDiagram`, `stateDiagram-v2`, `flowchart`), puis le texte qui l'explique.
4. **Exigences** : numérotées, une par ligne, vérifiables (« X doit … »).
5. **Décisions** : les Dn concernés, en renvoi ; ne pas recopier le registre.
6. **Interfaces** : routes, schémas, configuration (forme dev classique).
7. **Reste à faire** et questions ouvertes.

Mermaid :
- Tout concept avec plus de deux acteurs, un cycle de vie ou un flux reçoit un diagramme. Jamais d'art ASCII ; le convertir quand on touche la page.
- Un diagramme = une idée, 15 nœuds au plus, libellés courts avec les mots du texte.
- Une liste qui décrit un flux, une séquence ou un cycle de vie devient un diagramme : le diagramme **remplace** la liste, il ne la double pas. On garde en texte seulement ce que le diagramme ne montre pas (conditions, limites, raisons).
- `flowchart` : en-tête `---` / `config:` / `  layout: elk` / `---`, comme les diagrammes existants.

Retouche d'un doc existant (réécrire, regrouper, nettoyer : accord de Shan du 2026-11-20) :
- Un doc décrit l'**état actuel**. Le contenu périmé se supprime : plan déjà livré, état « au 2026-xx-xx » dépassé, option écartée, déroulé historique. Git le garde. Pas de section « Historique ».
- Chaque décision reste trouvable : son numéro Dn, son titre et une ligne qui dit ce qui a été décidé (et ce qui l'a remplacée, si elle est levée).
- Réécrire librement en STE ; le doc doit en sortir plus court, pas plus long.
- Avant de renommer, fusionner ou déplacer un doc ou un titre : `git grep` de son chemin et de ses `§n`. Mettre à jour toutes les références (code, tests, CLAUDE.md, autres docs, mémoire) dans le même commit.
- Un choix qui revient à Shan ne se tranche pas : il va dans « Reste à faire ».
