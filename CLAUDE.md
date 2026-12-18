# pnex-rust

## Périmètre (D551–D553, 2026-11-03)

- Cible : toute capacité civile d'une plateforme opérationnelle ontologique (`docs/architecture/operational-platform.md`). Militaire exclu.
- **Ne jamais nommer l'éditeur de référence ni ses produits**, ni dans le repo, ni dans l'UI, ni dans un commit (D552).
- Cœur en Rust ; pas de Python, même en déploiement séparé, sauf la chaîne de build du firmware (D553, D1314).

## Façon de travailler (lignes directrices Karpathy, règle permanente, 2026-11-20)

- **Ne jamais supposer.** Écrire ses hypothèses. Si la demande a deux lectures, les montrer et demander ; ne jamais choisir en silence. Si un point est flou : s'arrêter, nommer ce qui bloque, demander.
- **Dire quand il y a plus simple**, et contredire Shan quand c'est justifié.
- **Simplicité d'abord** : le minimum de code qui règle le problème. Pas de fonction non demandée, pas d'abstraction pour un seul usage, pas d'option ni de configuration non demandée, pas de gestion d'erreur pour un cas impossible. Test : « un senior trouverait-il ça trop compliqué ? » Si 1000 lignes peuvent tenir en 50, écrire les 50.
- **Changements chirurgicaux** : chaque ligne changée se rattache à la demande. Ne pas « améliorer » le code voisin, ne pas le reformater, ne pas refactorer ce qui marche ; garder le style existant. Supprimer seulement ce que son propre changement rend mort ; le code mort préexistant se signale, il ne se supprime pas.
- **Réécrire pour simplifier = proposer d'abord** : si réécrire un module ou un fichier le simplifie nettement, le proposer avec le gain (lignes avant → après, ce qui disparaît, ce qui casse). Ne réécrire qu'après l'accord de Shan.
- **Pérennité** (2026-11-30) : chaque décision vise la forme générique et durable, y compris pour une fonctionnalité encore au stade de PRD ou de proposition. Pas de solution provisoire ni d'étape intermédiaire hors de l'architecture cible de PneX. Une donnée va dans une propriété générique d'un pack, ajoutée au pack si elle manque (`ontology.md` §7, exigence 15). Avant de fixer la nature d'une propriété, examiner les données existantes des orgs concernées.
- **Moteur générique d'abord** (2026-11-30) : les besoins d'un client (pnex-sales, une org de test) orientent les évolutions, mais chaque réponse prend la forme d'une capacité générique du moteur ou d'un pack, utile à toute org. Jamais de nom de client, de champ, de route ni de règle propre à un client dans pnex-rust. Si une demande ne se généralise pas, elle reste chez le client.
- **Un but vérifiable** : bug → un test qui le reproduit, puis passe ; validation → des tests d'entrées invalides ; refactor → tests verts avant et après. Tâche en plusieurs étapes : un plan numéroté court, une vérification par étape.

## Qui décide : automatique, validation ou chaîne (D563, règle permanente, 2026-12-17)

ADN de PneX : toute action produite par une machine (agent, flow, règle, import, assistant, lecture d'outpost) passe par la même porte. L'org choisit qui décide. Référence : `docs/architecture/operational-platform.md` D563, avec l'état réel de chaque producteur.

- **Quatre modes, partout les mêmes** : `autonomous` (automatique, journalisé), `human` (une personne), `validator` (un agent validateur), `chain` (plusieurs décisions, dans l'ordre).
- **Le cas d'usage choisit le mode** (choix de Shan, 2026-12-17). Aucun mode n'est imposé : l'org règle chaque opération, et peut changer d'avis sans toucher au code. Sans réglage, une personne décide. L'automatique est un choix visible, jamais un effet de bord.
- **Le doute va à une personne** : une machine qui n'est pas sûre ne tranche pas, même en automatique. Elle dépose une proposition dans « À valider », avec sa raison.
- **Une seule mécanique** : proposition, étapes, avis, rappel et relève de `proposals.md` (D367, D1063, D1064). Jamais un second système d'accord, ni un réglage propre à une fonction.
- **Resserrer, jamais élargir** : un réglage plus précis ne lève pas un accord exigé plus haut. Les gestes réservés à une personne le restent (D838).
- **Nouvelle action d'une machine** = une ligne au tableau d'état de D563, avec son mode par défaut. Pas de ligne = travail non fini.

## Paire IA / humain (D1135, règle permanente, 2026-12-10)

ADN de PneX : l'IA propose, une personne valide, corrige ou réécrit, et l'écart entre les deux apprend. Référence : `docs/architecture/proposals.md` §3.5 (D1135–D1146).

- **Garder les deux textes** : toute écriture de l'IA garde son pendant humain (décision, correction, texte final envoyé). Ne jamais écraser l'un par l'autre.
- **Déclarer la paire** : une fonctionnalité où l'IA écrit déclare sa paire, soit `final_of` sur la propriété finale d'un pack, soit une proposition que la personne peut corriger. Pas de paire = travail non fini.
- **Apprendre seulement par une compétence versionnée** : l'écart nourrit une compétence (`ai_instructions`), par une proposition `instruction_version` qu'une personne active après lecture du diff. Jamais de fine-tuning (seule exception, choix de Shan du 2026-12-12 : les petits modèles de décision de l'org, un par question, dans le cadre de `decision-models.md` D1207), de mémoire libre, de réglage caché ni d'activation automatique.
- **Preuves, pas d'impression** : une règle apprise cite ses retouches (3 au moins, de 2 auteurs au moins, vérifié par le serveur). Un rejet garde son motif.
- **Injection** : l'agent qui apprend lit les diffs humains, jamais le texte complet d'un tiers (mail reçu, document).

## Dette de l'audit avant les features (règle permanente, 2026-12-05)

- Un audit ponytail tourne chaque vendredi. Son rapport va dans `docs/journal/audit-<date>.md`, avec un tableau « Suivi » (premier : `audit-2026-12-05.md`).
- **Avant de démarrer une feature**, lire le tableau « Suivi » du dernier audit et compter les constats ouverts (ni « corrigé » ni « rejeté »).
- S'il reste un constat ouvert dans « À corriger », ou plus de 5 constats ouverts en tout : le dire à Shan avant de coder. Conseiller de traiter ces constats d'abord, plutôt que d'ajouter du code et de la dette. Shan décide.
- Un constat d'audit est un survol : avant de le corriger, le vérifier dans le code (relire, reproduire par un test). Faux → « rejeté » avec sa raison. Après correction, mettre à jour « Suivi » (statut, commit) dans le même commit. Sécurité confirmée → registre `security.md` §7.

## Specs et PRD : français STE + Mermaid (règle permanente, 2026-11-20)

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

## Langues

- **Code et commentaires de code : ANGLAIS. RÈGLE ABSOLUE, ZÉRO EXCEPTION. RÉPÉTÉE ET RENFORCÉE (2026-09-22, après récidives).**
  - Toute nouvelle fonction, toute nouvelle ligne de commentaire, tout message de log/erreur ajouté au code (Rust, C++, JS…) est écrit en anglais — MÊME dans un fichier existant dont les commentaires voisins sont en français.
  - **Ne jamais imiter la langue du code environnant : l'ajout reste anglais.** Un doc-comment `///`/`//!` nouveau, une doc de champ de struct, un commentaire de section, un commentaire inline ajouté → anglais, sans exception.
  - Refuser consciemment le réflexe « harmonie avec le fichier » : écrire d'abord le commentaire en anglais, même si la ligne du dessus est en français.
  - Ne pas repasser sur l'existant rien que pour la langue (mais si on réécrit une ligne commentée, le nouveau texte est en anglais).
- Les documents d'architecture, roadmaps et registres de décisions restent en français — on ne les traduit pas
- **Garde bloquante `scripts/english_guard.py`** (2026-10-27, après le rattrapage complet) : toute ligne AJOUTÉE de commentaire ou de message (log, erreur, expect, panic, echo) en français = échec. Trois niveaux : hook Claude Code PostToolUse (`.claude/settings.json`, bloque dès l'Edit/Write — corriger tout de suite, ne pas accumuler), `task lint:english` avant commit, job CI `english`. Donnée française voulue (tables d'accents, mots-clés, fixtures) : `english-guard: allow (<raison>)` sur la ligne ou chemin dans `.english-guard-ignore` avec sa raison ; jamais pour faire taire un commentaire. `task lint:english:report` = dette restante.
- **Identifiants aussi en anglais** : clés de packs d'ontologie (types, propriétés, liens, valeurs d'enum, réglages), noms de fonctions, de tests, de variables. Le français vit seulement dans les `fr:` des packs et `fr-FR.ftl`. Couche pays d'un pack = `<pack générique>_<pays>` (`companies_fr`), qui ne contient QUE ce qui est propre au pays.

## i18n de l'UI (fr-FR / en-US)

- **Tout texte visible par l'utilisateur passe par `t!`** (locales `crates/pnex-frontend/locales/{fr-FR,en-US}.ftl`, parité obligatoire). Nouvelle clé = **les deux fichiers tout de suite** ; `t!` panique sur clé absente. Jamais de `t!` dans une task détachée hors scope de rendu.
- **Erreurs serveur = code machine + description anglaise canonique.** Nouvelle erreur backend = 1 code dans `pnex_core::err_codes::ALL` + la clé `err-<code-kebab>` dans les deux `.ftl` (garde : `crates/pnex-backend/tests/error_codes.rs`). L'UI résout au render time via `crates/pnex-frontend/src/api/error_i18n.rs` ; code inconnu → repli verbatim (jamais de panic). Erreurs de champ : jetons machine (`required`, `max_length:255`). Violations de flow : `code` + `args`, jamais de message pré-rendu.
- **Exceptions verbatim documentées** : diagnostics runtime (`last_error`, feed debug, erreurs nodes/starlark/device), corps des notifications ws/OTA (anglais canonique), texte libre en base (notes média), `pages/showcase.rs`, détail pont JS flash, filelog take360.
- **Gardes bloquants** : `i18n_guard` (scan anti-chaînes FR en dur côté front), `error_detail_codes_are_registered` (codes serveur), parité + sweep `t!` existants. Une chaîne FR en dur dans l'UI = test rouge.

## Lexique de l'UI (D218–D224, règle permanente, 2026-10-15)

- **Une notion = un mot**, dans chaque langue : table du lexique dans `docs/architecture/design-system.md` §7 (Étiquettes / Labels, Calque d'annotations, Détections, Étiquetage, Classes, Dimensions, Locuteurs, Flux / Streams, Caméra…). Jamais « label » en français, « couche » ou « ensemble » pour un calque d'annotations, « Flux audio ».
- **Garde bloquante** : `crates/pnex-frontend/src/lexicon_guard.rs` (les deux `.ftl` + les fiches `assistant-kb`). Nouveau concept visible = ligne au lexique **et** règle dans la garde ; une exemption porte sa raison.
- Les décisions D218–D224 (étiquettes sur tout objet listable, annotations ancrées sur un média visuel, un seul lecteur temporel, un historique de versions commun, une coquille d'éditeur, une forme d'ouverture par usage, primitives sans copie) s'appliquent à toute nouvelle page.

## Sécurité (D130, règle permanente)

- **Toute modification de code passe la revue de sécurité** de `docs/architecture/security.md` §6 avant commit (grille en 9 points), et `/security-review` avant merge d'une branche. Les règles invariantes R1–R23 (§3, R21 réservée à l’ontologie fine) sont opposables : un écart = refus, ou justification consignée au registre §7.
- **Modèle de menace à garder en tête** : tout inscrit est owner de son org perso → « member » n'est pas une barrière ; la frontière est l'**org**, puis la **plateforme**. Le runtime de flows exécute du code utilisateur multi-org : il est non fiable, le backend re-vérifie tout ce qu'il reçoit.
- Réflexes : org depuis le principal jamais la requête (R1) ; permission de chaque opération inscrite au registre IAM, appliquée par l'extracteur `OrgContext` (jamais de test de rôle dans un handler, `org.can("svc:verb")` pour une garde de champ) + test sans la permission → 403 (R2) ; pas d'identifiant/secret dans un DTO de lecture (R4, R16) ; rien d'utilisateur en HTML sur l'origine de l'app (R11–R13) ; registre de nœuds en liste blanche, pas d'env visible du code utilisateur (R5, R6).
- **Dépendances : `task security:deps`** (`cargo deny`, job CI `deny` bloquant) ; toute exception dans `deny.toml` porte sa justification.
- Finding découvert en route = ligne au registre §7 (SEC-n), même s'il n'est pas corrigé dans la même PR.

## Contrat d'API (D238–D245, règle permanente, 2026-10-17)

Toute route HTTP ajoutée ou modifiée suit `docs/architecture/api.md` **dans le même commit** ; le spec `docs/contracts/openapi.json` est le contrat public (SDK, futur MCP D245).

- **Annoter** chaque handler (`#[utoipa::path]`, description anglaise qui dit l'effet et le rôle requis) et l'ajouter à l'`openapi()` du contrôleur ; type vu seulement via `IntoParams` → `components(schemas(..))`. Puis `task openapi` (fichier commité).
- **Formes** : erreurs = `ErrorDetail` seulement (`controllers::{field_error, fields_error, violations_error, coded_error}`, jamais de `json!` d'erreur nu) ; listes = `Paginated<T>` ; liste indisponible = 503 codée ; `*_at` en `date-time`, ids `int64`/`uuid` (`format = "uuid"` en chaîne) ; ensembles fermés = enum minuscules ; lecture = `GET` (`…/query` si corps complexe), `PATCH` partiel / `PUT` complet.
- **Gardes bloquantes** : `crates/pnex-backend/tests/openapi.rs` (spec à jour, toute route documentée, pas de tableau nu, erreurs `ErrorDetail`, types, anglais, `$ref` résolues) + `task openapi:lint` (2xx et 4xx documentées ; exceptions motivées dans `docs/contracts/.redocly.lint-ignore.yaml`). Ne jamais ajouter une exception pour faire taire une garde.
- Rupture de forme = `feat(api)!` + bump `pnex_api_contract::CONTRACT`, consommateurs (front, `e2e/`, firmware/agent) adaptés dans le même commit. `task sdk` doit rester vert.
- **MCP (D245–D250, `docs/architecture/api.md` §3.2, §6.2)** : toute opération du spec est inscrite dans `crates/pnex-api-contract/src/exposure.rs` **dans le même commit** : `EXPOSED` (outil MCP, droits de l'appelant), ou `EXCLUDED` sous son motif (destructif, physique, runtime, secret, accès, sortant, binaire…). Garde bloquante `tests/mcp.rs` (couverture exacte, aucun `DELETE`/écriture physique exposé, JSON seulement). Jamais d'action physique, de deploy/stop ni de suppression exposés (D123, D144) ; tout nouveau champ secret d'une réponse → liste `REDACTED` de `services/mcp/mod.rs`.
- **IAM (D285–D299, `docs/architecture/iam.md`)** : toute opération du spec et tout outil de l'assistant est inscrit dans `crates/pnex-api-contract/src/iam.rs` **dans le même commit** : `Org("service:verb")` (permission appliquée par l'extracteur `OrgContext`, 403 `access-denied`), ou `User`/`Platform`/`Public`/`Machine`. Nouvelle permission = une ligne `PERMISSIONS` avec le plus bas rôle géré qui la détient. Garde bloquante `tests/iam.rs`. Côté front, un droit = `state::access::can("service:verb")`, jamais un test de rôle.
- **CLI admin `pnex` (D251–D253, `docs/architecture/api.md` §3.4, §6.3)** : générée du même spec, aucune liste à tenir ; un nouveau motif d'`EXCLUDED` se classe dans `DANGEROUS` de `crates/pnex-cli/src/main.rs` (exige `--yes`) dans le même commit.

## Ingérer, manipuler, organiser (D998, règle permanente, 2026-11-18)

Référence : `docs/architecture/operational-platform.md` D998.

- **Pipeline = ingestion** : gros volumes, planifiée, ajout et réconciliation, collecte web longue ; stocke le brut. **Flow = petites données et organisation** : rapprocher, rattacher, proposer, relancer une collecte, sur un déclencheur de données (`ontology_trigger`, `dataset_trigger`), en relisant l'état courant. Une page ponctuelle : l'un ou l'autre.
- Un lien **affirmé par la source** reste dans le mapping de l'import ; un lien **déduit** est de l'organisation (flow ou humain), par proposition sauf seuil sûr. Le LLM n'est jamais la seule voie (D119).
- **Jamais de décision d'organisation dans un pipeline sans une ligne au tableau des écarts de D998** (quoi, pourquoi, quand elle se lève). Justifications admises : volume (jointure ensembliste), minimisation (ne jamais stocker un inconnu), calcul dérivé recalculé en entier. Une revue qui trouve l'écart sans ligne le refuse.

## Packs d'ontologie : le schéma vient du pack (D1159, règle permanente, 2026-12-10)

Cause réelle : un type et un lien créés à la main pour la démo GitLab (orgs 3 et 8). Ils ont bloqué agent_ops 1.3.0, qui livrait la même clé avec un autre sens.

- **Jamais de type, de type de lien ni de propriété créé à la main dans une org** (UI, CLI, API, SQL) pour une démo, un test ou un flow. Il va d'abord dans le YAML du pack qui porte ce métier, avec la version du pack montée, puis l'org installe le pack.
- **Un pack qui change une clé, une cible de lien ou une valeur d'enum** met à jour, dans le même lot, les flows et fonctions qui l'écrivent. Cela vaut pour ceux du dépôt et pour ceux des orgs de démo du cluster de dev.
- **Après un déploiement qui monte un pack** : dans l'org de démo, chaque pack installé est à sa version livrée et aucun n'a de `blocked_by` (`pnex ontology packs-list`). Un pack bloqué se règle avant de dire « fini ».
- Gardes : `ontology-pack-key-taken` (409 avec `args.keys`), `blocked_by` sur la page Packs, test `every_pack_installs_together` (tous les packs dans une org, deux fois).

## Assistant IA : toute fonctionnalité lui est livrée (D142–D145, règle permanente)

Ajouter un nœud de flow ou une fonctionnalité utilisateur **sans mettre l'assistant à jour dans le même commit = travail non fini**, au même titre qu'une clé fluent manquante. Référence : `docs/architecture/ai-assistant.md` §9.

- **Nouveau type de nœud** → une entrée `NodeDoc` dans `crates/pnex-core/src/flow/node_docs.rs` (résumé, champs de config, ports, pièges utilisateur), en anglais. Garde bloquante `every_kind_is_documented`. Jamais de liste manuelle de nœuds dans `services/ai/`. Règle de graphe qui change (payload, métrique, câblage) → `FLOW_AUTHORING_RULES` ; l'exemple `FLOW_EXAMPLE` reste valide (test).
- **Nouvelle page / fonctionnalité / code d'erreur visible** → fiche de connaissance `crates/pnex-backend/assistant-kb/*.md` (dès que la couche 2 de D142 existe ; gardes : routes, nœuds et `err_codes` cités existants, chaque route de premier niveau couverte). Fiches `troubleshooting` = symptôme → cause → geste **dans l'UI**, jamais de CLI/API.
- **Nouvel outil de l'assistant** → règle d'extension §9.3, opposable : écriture via le **service partagé avec le contrôleur HTTP de l'UI** (mêmes validations, mêmes 409) ; `can_write` re-vérifié + org depuis le principal (R1, R2) ; une fiche qui décrit l'outil ; trace UI + deep-link ; test « registre == ensemble autorisé » mis à jour.
- **Consignes actées, jamais assouplies par un ajout** (l'action physique gouvernée D564 n'existe qu'à la livraison du lot OP10 et ne concerne jamais l'assistant conversationnel) :
  - aucune action physique : ni commande device/OTA/flash, ni écriture de contrôle ou de mémoire Valkey — seul un flow déployé par l'humain agit (D123, A4) ;
  - jamais de deploy, stop ni suppression ; un flow **déployé** n'est pas modifiable par l'assistant (`ai-flow-running`, vérifié côté serveur), un widget de dashboard couplé à un flow déployé non plus (D144) ;
  - concurrence optimiste : l'assistant écrit sur la version qu'il a lue (`expected_version`), jamais sur « la dernière » ;
  - refus outil = code machine + `args` (clé `err-<code>` dans les deux `.ftl`), jamais de message pré-rendu ;
  - aucun secret ni identifiant dans une sortie d'outil (R4, R16) ; conversations privées utilisateur × org (D145).

## Commits : Conventional Commits (règle permanente, 2026-10-07)

- **Format obligatoire** : `type(scope): description` — type en **minuscules**, scope optionnel en minuscules sans espace (plusieurs : `ui/mobile`), description en anglais, impérative ou constat court, sans point final, ≤ 72 caractères. Corps libre après une ligne vide (le pourquoi, pas le quoi).
- **Types** : `feat` (fonctionnalité visible), `fix` (bug), `perf`, `refactor` (sans changement de comportement), `docs`, `test`, `build` (deps, Dockerfile, Taskfile), `ci` (workflows), `chore` (le reste), `style`, `revert`. Correctif de sécurité = `fix(security): …` (section « Security » des notes).
- **Rupture** : `feat(api)!: …` + pied `BREAKING CHANGE: <ce qui casse et la migration>`.
- Exemples : `fix(ui): dialog submit enabled while typing`, `feat(flows): device write sends custom commands (D146)`, `docs(firmware): lost command investigation`.
- Interdits : l'ancien style `Fix (scope): …` (majuscule + espace), un sujet sans type, `wip`, `misc`, `update`.
- **Les notes de release en dépendent** : `cliff.toml` (git-cliff) groupe les commits par type entre deux tags `v*` ; le job `release` de `apps.yml` les publie comme corps de la release GitHub. Aperçu local : `task changelog` (non publiés) / `task changelog -- --latest` (dernier tag). Un commit mal formé finit dans « Other ».

## Builds lourds : jamais nus (règle permanente, 2026-10-09)

Cause réelle, 5ᵉ fois : un build Rust lancé depuis un terminal vit dans le cgroup du terminal ; quand il sature la mémoire, `systemd-oomd` tue **tout le scope Warp** — tous les onglets, toutes les sessions (`journalctl --user | grep oomd`). Le même jour, le disque plein a fait planter le linker et affamé Postgres.

- **Tout `cargo build|check|test|clippy|run`, `dx build|serve`, `docker buildx`, `pio run` passe par `scripts/guarded.sh <commande>`** (ou par une tâche `task` qui l'utilise déjà). Le garde : scope systemd dédié plafonné (`MemoryMax` = mémoire disponible − 16 Go, 16G au plus, refus sous 8G ; sans swap ; oomd le tue à 10 % de pression) → seul le build est tué, jamais la session ; `nice`/`ionice` + score OOM élevé ; refus sous 25 Go de disque libre ; **un seul build lourd à la fois sur la machine** (verrou partagé entre sessions et worktrees, attente automatique).
- Processus longs (serveur de dev, `dx serve`) : `PNEX_GUARD_NO_LOCK=1 scripts/guarded.sh …` après avoir compilé sous verrou.
- `.cargo/config.toml` impose `jobs = 4` et `debug = "line-tables-only"` (binaires de test ÷ 3, link moins gourmand). Ne pas monter `CARGO_BUILD_JOBS` au-delà de 4. **Jamais `cargo test --workspace`** (≈ 60 binaires de test de 550 Mo liés en parallèle : session GNOME tuée le 2026-10-22) : tests ciblés par crate et par `--test`.
- **Agents/sous-agents : jamais deux compilations en parallèle** (pas de sous-agent qui compile pendant qu'on compile) ; vérifier `df -h` avant une passe complète, nettoyer avec `task clean:incremental` puis `task clean:size`.

## Formatage (hygiène, bloquant en CI)

- **`task fmt` avant chaque commit, `task fmt:check` = job CI `fmt`.** Rust → `cargo fmt` ; intérieur des `rsx!` → `dx fmt` via le wrapper gardé `crates/pnex-frontend/scripts/rsx_fmt.py`.
- **Jamais `dx fmt` à la main** (bugs de recollage : commentaires déplacés/dupliqués, tokens perdus, non-convergence ; `--check` réécrit les fichiers). Détail : `docs/architecture/design-system.md` §9.
- Fichier refusé par `task fmt` → réécrire la construction fautive (liste dans `design-system.md` §9 : `{match … => rsx!{}}` en bloc, expression multi-ligne en attribut, handler `let … else { return; };` sur une ligne, `with_mut` multi-ligne…). Ne jamais contourner la garde.

## Guide utilisateur (règle permanente, 2026-12-08)

- **Toute question d'usage de Shan** (un oubli, une erreur vue par un utilisateur) reçoit sa réponse **et** une section du guide utilisateur. Dossier : `../pnex-website/content/docs/{en,fr}/latest/user-guide/`. Une page par tâche, une section par question, les deux langues. Une page nouvelle va dans le `meta.json` du dossier. Même tour que la réponse.
- **Toujours deux voies : l'interface et la CLI.** Interface : chemin du menu et libellés exacts des `.ftl`, plus un `<Screenshot name="en/guide-…">` (placeholder tant que la capture manque). CLI : la commande `pnex <tag> <action>` vérifiée dans `docs/contracts/openapi.json`. Une étape hors de PneX (Rauthy) le dit, et dit qu'aucune commande `pnex` ne la fait.
- Aucun nom de client, d'email ni d'hôte réel dans le guide ni dans les captures (`example.com`).
- Le guide dit l'état actuel du produit. Une fonction qui change met à jour sa page du guide dans le même lot.

## Organisation de `docs/` (passe STE terminée le 2026-11-20)

- `docs/architecture/` : 50 docs de domaine, tous au gabarit STE ci-dessus. Un sujet = un doc. Un nouveau sujet va d'abord dans le doc de son domaine ; un nouveau doc seulement pour un domaine nouveau.
- `docs/journal/` : constats datés (audits, tests grandeur nature, observations, inventaire de migration D1–D72, benchmarks). On ne les réécrit pas ; on ajoute.
- `roadmap.md` ne dit que ce qui vient ensuite : une ligne par domaine, renvoi au « Reste à faire » du doc qui le porte.
- Retouche d'un doc : il reste à l'état actuel (le périmé se supprime, git le garde) ; les renvois `§n` cités par le code ou d'autres docs se mettent à jour dans le même commit.

## graphify

This project has a graphify knowledge graph at `graphify-out/` (code AST + semantic layer of the docs, EXTRACTED/INFERRED audit trail; size and build commit in the header of `GRAPH_REPORT.md`). `.graphifyignore` excludes `vendor/CoolProp` and `vendor/patches`; `vendor/pnex-flow` stays in. Use it for questions that cross modules:

- Do not read `graphify-out/GRAPH_REPORT.md` whole (about 1 MB): query the graph instead. Decision register: D1–D72 in `docs/journal/inventory.md` §0, every later Dn in the « Décisions » section of its domain doc (`docs/architecture/*.md`, STE template), product decisions #n in `roadmap.md` §4
- For cross-module questions ("what depends on X", "how does X reach Y", "which decision explains Z"), run `graphify query "<question>"`, `graphify path "<A>" "<B>"`, or `graphify explain "<concept>"` before any grep — these traverse the graph's edges instead of scanning files. The docs use the UI lexicon (`design-system.md` §7): query with those words (« Table », not « dataset »)
- Raw grep is still fine for exact-string lookups (rename, TODO sweep); the graph wins for relationships, flows, and rationale
- After modifying **code** files, run `task graph:update` once per batch of work or in the evening, not after each edit (AST-only, no LLM cost): rebuilds the code layer from scratch, keeps the semantic layer, drops name-guessed calls (`scripts/graphify_clean.py`). Never bare `graphify update .`: it merges and never deletes (ghost nodes of deleted files and renamed symbols). If **docs/fixtures** changed too, run `/graphify --update` up to its semantic cache step (B3: chunks written and cached), skip its graph build, then `task graph:update`: `graphify_clean.py` splices the chunks (the skill's own merge drops the LLM nodes of YAML packs and its shrink guard refuses to write). `graphify-out/.graphify_python` must point at the interpreter of the `graphify` CLI (`~/miniforge3/bin/python3`, 0.9.x), not an older install
- If the graph is missing or stale and the question is structural, rebuild with `/graphify`
