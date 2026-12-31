//! Lexicon guard (design-system.md §7, D218–D224): one word per concept.
//! Scans the values of both locales and the assistant knowledge cards for
//! words that name another concept (« label » for an étiquette, « couche »
//! for an annotation layer, « Audio streams » for the streams page…).
//! A new string that drifts fails here; extend `RULES` when the lexicon
//! gains a concept, and justify every exemption.

#![cfg(test)]

use std::path::PathBuf;

/// Where a rule applies.
#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Fr,
    En,
    /// English locale and the assistant cards (written in English).
    EnAndCards,
}

struct Rule {
    scope: Scope,
    /// Lowercase word or phrase, matched on word boundaries.
    term: &'static str,
    /// The lexicon word to use instead.
    use_instead: &'static str,
    /// Fluent keys (prefixes) where the term is legitimate, with the reason
    /// in a comment next to the rule.
    allowed_keys: &'static [&'static str],
}

/// Platform admin pages, where the infrastructure products keep their names.
const INFRA_PAGES: &[&str] = &["system-", "admin-", "err-o2-", "toast-system-"];

const RULES: &[Rule] = &[
    // iam.md D1573: the company directory that provisions members is the « annuaire ».
    Rule {
        scope: Scope::Fr,
        term: "répertoire",
        use_instead: "annuaire",
        allowed_keys: &[],
    },
    // governance.md D1578: who did what in an org is its « piste d'audit », not a journal.
    Rule {
        scope: Scope::Fr,
        term: "journal d'audit",
        use_instead: "piste d'audit",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "audit log",
        use_instead: "audit trail",
        allowed_keys: &[],
    },
    // design-system.md D1565: what a thing uses and what uses it is its « Références ».
    Rule {
        scope: Scope::Fr,
        term: "rétrolien",
        use_instead: "références",
        allowed_keys: &[],
    },
    // hub.md D1514, D1520: a folder of manifests is a « kit », the repository of kits the « hub ».
    Rule {
        scope: Scope::Fr,
        term: "modèle de kit",
        use_instead: "kit",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "kit template",
        use_instead: "kit",
        allowed_keys: &[],
    },
    // hub.md D1588: a Git repository of kits next to the hub is a « tap ».
    Rule {
        scope: Scope::Fr,
        term: "source de kits",
        use_instead: "tap",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "marketplace",
        use_instead: "hub des kits",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "marketplace",
        use_instead: "hub of kits",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1442: what limits the objects a member sees is a « règle de visibilité ».
    Rule {
        scope: Scope::Fr,
        term: "politique de ligne",
        use_instead: "règle de visibilité", // english-guard: allow (lexicon word)
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "row policy",
        use_instead: "visibility rule",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1447: a definition at its end is « déprécié », then « bloqué ».
    Rule {
        scope: Scope::Fr,
        term: "obsolète",
        use_instead: "déprécié", // english-guard: allow (lexicon word)
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "obsolete",
        use_instead: "deprecated",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1444: a value computed from linked objects is « dérivée ».
    Rule {
        scope: Scope::Fr,
        term: "champ calculé",
        use_instead: "propriété dérivée", // english-guard: allow (lexicon word)
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "rollup",
        use_instead: "derived property",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1450: the changes of state objects really made are the « real process ».
    Rule {
        scope: Scope::EnAndCards,
        term: "process mining",
        use_instead: "real process",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1448: actions played without writing them are a « scenario ».
    Rule {
        scope: Scope::EnAndCards,
        term: "what-if",
        use_instead: "scenario",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1449: definitions changed together, merged at once, are a « branche ».
    Rule {
        scope: Scope::Fr,
        term: "fourche",
        use_instead: "branche",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1451: a link computed from a path of links is a « lien composé ».
    Rule {
        scope: Scope::Fr,
        term: "lien virtuel",
        use_instead: "lien composé", // english-guard: allow (lexicon word)
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "virtual link",
        use_instead: "composed link",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1443: what several types share is an « interface ».
    Rule {
        scope: Scope::EnAndCards,
        term: "mixin",
        use_instead: "interface",
        allowed_keys: &[],
    },
    // ontology-evolution.md D1445: a property with several values is a « liste ».
    Rule {
        scope: Scope::Fr,
        term: "multivalu",
        use_instead: "liste", // english-guard: allow (lexicon word)
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "multi-value",
        use_instead: "list",
        allowed_keys: &[],
    },
    // detection-rules.md D1463: a detection rule over other rules is an « enchaînement ».
    Rule {
        scope: Scope::Fr,
        term: "corrélation",
        use_instead: "enchaînement", // english-guard: allow (lexicon word)
        allowed_keys: &[],
    },
    // ontology-identity.md D1402: two objects that are one real thing are linked, never merged.
    Rule {
        scope: Scope::Fr,
        term: "doublon",
        use_instead: "même entité", // english-guard: allow (lexicon word)
        allowed_keys: &[],
    },
    // it-operations.md D1018: the program next to a private source is an « Outpost » in both
    // languages.
    Rule {
        scope: Scope::Fr,
        term: "avant-poste",
        use_instead: "outpost",
        allowed_keys: &[],
    },
    // stations.md D1615: the pod that runs a graphic app is a « Poste » in French.
    Rule {
        scope: Scope::Fr,
        term: "station",
        use_instead: "poste",
        allowed_keys: &[],
    },
    // ai-instructions.md D1171: the text that tells an LLM its task is a « Prompt » in both
    // languages.
    Rule {
        scope: Scope::Fr,
        term: "consigne",
        use_instead: "prompt",
        allowed_keys: &[
            // The set point of a regulator or a control.
            "flows-reg-",
            "insp-control-",
            "hrole-setpoint",
            // What a robots.txt or a record check tells a program to do.
            "flows-web-visit-help",
            "flows-palette-check-record-help",
            // The wording of one question of the decision node.
            "err-text-decide-",
        ],
    },
    // notebooks.md D1314: the document made of cells is a « Carnet » in French.
    Rule {
        scope: Scope::Fr,
        term: "notebook",
        use_instead: "carnet",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "bloc-notes",
        use_instead: "carnet",
        allowed_keys: &[],
    },
    // cases.md D1130: a member that gathers others in the Story view is a
    // « Faisceau » (« groupe » is a group of flow nodes).
    Rule {
        scope: Scope::Fr,
        term: "grappe",
        use_instead: "faisceau",
        allowed_keys: &[],
    },
    // catalog.md D1190: who answers for a Table is its steward (« Responsable »); « owner »
    // and « propriétaire » are a role of the org.
    Rule {
        scope: Scope::Fr,
        term: "propriétaire de la table",
        use_instead: "responsable",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "data owner",
        use_instead: "steward",
        allowed_keys: &[],
    },
    // large-volume.md D1116: the small files of a Table rewritten as big ones
    // with the same rows are a « Compaction » in both languages.
    Rule {
        scope: Scope::Fr,
        term: "compactage",
        use_instead: "compaction",
        allowed_keys: &[],
    },
    // flow-engine.md D1113: a named frame round nodes of a flow, visual only.
    Rule {
        scope: Scope::Fr,
        term: "sous-flow",
        use_instead: "groupe de nœuds",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "subflow",
        use_instead: "node group",
        allowed_keys: &[],
    },
    // design-system.md §7, D1100: CPU, memory, tokens and cost of a flow
    // or a provider are its « Consommation », one word in each language.
    Rule {
        scope: Scope::Fr,
        term: "conso",
        use_instead: "consommation",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "resource usage",
        use_instead: "consumption",
        allowed_keys: &[],
    },
    // design-system.md §7: the menu says « Appareils ». Routes and code
    // identifiers stay `device`: `pins-not-provisioned` quotes `/ws/device`.
    Rule {
        scope: Scope::Fr,
        term: "device",
        use_instead: "appareil",
        allowed_keys: &["pins-not-provisioned"],
    },
    Rule {
        scope: Scope::Fr,
        term: "devices",
        use_instead: "appareils",
        allowed_keys: &[],
    },
    // design-system.md §7: a user does not know the infrastructure products.
    // The platform admin pages (Système, Statut plateforme) name them.
    Rule {
        scope: Scope::Fr,
        term: "openobserve",
        use_instead: "service de mesures",
        allowed_keys: INFRA_PAGES,
    },
    Rule {
        scope: Scope::En,
        term: "openobserve",
        use_instead: "metrics service",
        allowed_keys: INFRA_PAGES,
    },
    Rule {
        scope: Scope::Fr,
        term: "o2",
        use_instead: "service de mesures",
        allowed_keys: INFRA_PAGES,
    },
    Rule {
        scope: Scope::En,
        term: "o2",
        use_instead: "metrics service",
        allowed_keys: INFRA_PAGES,
    },
    Rule {
        scope: Scope::Fr,
        term: "rauthy",
        use_instead: "serveur de connexion",
        allowed_keys: INFRA_PAGES,
    },
    Rule {
        scope: Scope::En,
        term: "rauthy",
        use_instead: "sign-in server",
        allowed_keys: INFRA_PAGES,
    },
    Rule {
        scope: Scope::Fr,
        term: "valkey",
        use_instead: "cache live",
        allowed_keys: INFRA_PAGES,
    },
    Rule {
        scope: Scope::En,
        term: "valkey",
        use_instead: "live cache",
        allowed_keys: INFRA_PAGES,
    },
    // pipeline-observation.md D1078: a pipeline whose source still has something to give.
    Rule {
        scope: Scope::Fr,
        term: "backfill",
        use_instead: "rattrapage",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "backfill",
        use_instead: "catching up",
        allowed_keys: &[],
    },
    // pipeline-observation.md D1086: runs and items of a pipeline at once.
    Rule {
        scope: Scope::Fr,
        term: "concurrence",
        use_instead: "parallélisme",
        allowed_keys: &[],
    },
    // pipeline-observation.md D1089: what feeds a data object and what it feeds.
    Rule {
        scope: Scope::Fr,
        term: "filiation",
        use_instead: "lignage",
        allowed_keys: &[],
    },
    // pipeline-observation.md D1081: items by period and partition.
    Rule {
        scope: Scope::Fr,
        term: "complétude",
        use_instead: "couverture",
        allowed_keys: &[],
    },
    // ontology.md D1069: what PneX writes to an external system after an acceptance.
    Rule {
        scope: Scope::Fr,
        term: "rétro-écriture",
        use_instead: "écriture retour",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "writeback",
        use_instead: "write-back",
        allowed_keys: &[],
    },
    // notifications.md D1067: what the bell shows is a notice; a notification goes out on
    // a channel (Notifications page).
    Rule {
        scope: Scope::Fr,
        term: "notification non lue",
        use_instead: "avis non lu",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "unread notification",
        use_instead: "unread notice",
        allowed_keys: &[],
    },
    // proposals.md D1136: the pair of an AI text and the text a person kept is a
    // « retouche »; « révision » stays the saved revision of a firmware project.
    Rule {
        scope: Scope::Fr,
        term: "révision",
        use_instead: "retouche",
        allowed_keys: &[
            "firmware-",
            "err-firmware-",
            "toast-firmware-",
            "build-fail-build-custom-",
        ],
    },
    Rule {
        scope: Scope::Fr,
        term: "révisions",
        use_instead: "retouches",
        allowed_keys: &[
            "firmware-",
            "err-firmware-",
            "toast-firmware-",
            "build-fail-build-custom-",
        ],
    },
    // SEC-72: nobody is added to an org, they are invited and accept.
    // A team gains members directly (`iam-`).
    Rule {
        scope: Scope::Fr,
        term: "ajouter un membre",
        use_instead: "inviter",
        allowed_keys: &["iam-", "access-"],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "add member",
        use_instead: "invite",
        allowed_keys: &["iam-", "access-"],
    },
    // parts-docs.md D960: the parts of an equipment model form its parts list.
    Rule {
        scope: Scope::EnAndCards,
        term: "bill of materials",
        use_instead: "parts list",
        allowed_keys: &[],
    },
    // markets-research.md D894: what an external model posts is a market decision (D1572).
    Rule {
        scope: Scope::Fr,
        term: "signal de trading",
        use_instead: "décision de marché",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "trading signal",
        use_instead: "market decision",
        allowed_keys: &[],
    },
    // proposals.md D1064: a proposal's approvals come in steps.
    Rule {
        scope: Scope::Fr,
        term: "niveau d'approbation",
        use_instead: "étape",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "approval level",
        use_instead: "step",
        allowed_keys: &[],
    },
    // agents.md D836: the agent that accepts or refuses requests is a validator.
    Rule {
        scope: Scope::Fr,
        term: "agent de contrôle",
        use_instead: "agent validateur",
        allowed_keys: &[],
    },
    // ontology-identity.md D369: a tool outside PneX that gives its own ids is an external system.
    Rule {
        scope: Scope::Fr,
        term: "système tiers",
        use_instead: "système externe",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "third-party system",
        use_instead: "external system",
        allowed_keys: &[],
    },
    // analysis.md D831: a computed block of a page is a live block.
    Rule {
        scope: Scope::Fr,
        term: "bloc dynamique",
        use_instead: "bloc vivant",
        allowed_keys: &[],
    },
    // analysis.md D829: a watched condition is a rule.
    Rule {
        scope: Scope::Fr,
        term: "règle d'alerte",
        use_instead: "règle",
        allowed_keys: &[],
    },
    // governance.md D798–D799: a compartment is a marking, a person's right to read
    // marked data is a clearance.
    Rule {
        scope: Scope::Fr,
        term: "accréditation",
        use_instead: "habilitation",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "étiquette de sécurité",
        use_instead: "marquage",
        allowed_keys: &[],
    },
    // connectors.md D795: a connector that receives signed calls is a webhook.
    // A lifting hook in a SCADA symbol (`sym-`) is a real hook.
    Rule {
        scope: Scope::Fr,
        term: "crochet",
        use_instead: "webhook",
        allowed_keys: &["sym-"],
    },
    // pipelines.md D358, D936: the words of a pipeline screen.
    Rule {
        scope: Scope::Fr,
        term: "transformation",
        use_instead: "étape",
        allowed_keys: &[],
    },
    // pipelines.md D935: a step's named result is a working table.
    Rule {
        scope: Scope::Fr,
        term: "table temporaire",
        use_instead: "table de travail",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "temporary table",
        use_instead: "working table",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "dry-run",
        use_instead: "aperçu",
        allowed_keys: &[],
    },
    // external-apps.md D433: an external program built on an org's data
    // is an « application »; a « connecteur » is a provider (geo, LLM).
    // A view of an application is a screen (app-builder.md D507).
    // Another concept under the same words: the images of a Vision Lab project
    // and a data.gouv.fr resource. No rule on "dataset" in English for the same reason.
    Rule {
        scope: Scope::Fr,
        term: "jeu de données",
        use_instead: "table",
        allowed_keys: &["lab-", "err-lab-"],
    },
    Rule {
        scope: Scope::Fr,
        term: "page d'application",
        use_instead: "écran",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "application page",
        use_instead: "screen",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "intégration externe",
        use_instead: "application (D433)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "external integration",
        use_instead: "application (D433)",
        allowed_keys: &[],
    },
    // web-presence.md D360: what an org plugs in to search the web is a
    // « fournisseur de recherche web »; the engine behind it is not ours.
    Rule {
        scope: Scope::Fr,
        term: "moteur de recherche",
        use_instead: "fournisseur de recherche web (D360)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "search engine",
        use_instead: "web search provider (D360)",
        allowed_keys: &[],
    },
    // crm.md D335: what moved on an account is a « signal
    // commercial »; an « alerte » is a notification sent.
    Rule {
        scope: Scope::Fr,
        term: "alerte commerciale",
        use_instead: "signal commercial (D335)",
        allowed_keys: &[],
    },
    // proposals.md D371: a machine's pending write is a « proposition ».
    Rule {
        scope: Scope::Fr,
        term: "suggestion de la machine",
        use_instead: "proposition (D371)",
        allowed_keys: &[],
    },
    // Meetings with an account are « rendez-vous » (pack type and pages).
    Rule {
        scope: Scope::Fr,
        term: "réunion commerciale",
        use_instead: "rendez-vous",
        allowed_keys: &[],
    },
    // crm.md D330: the uncovered part of a group.
    Rule {
        scope: Scope::Fr,
        term: "zone blanche",
        use_instead: "espace blanc (D330)",
        allowed_keys: &[],
    },
    // iam.md §3: members grouped for access are a « team » (« Groupe »
    // already names cold groups, company groups, node groups), and a role
    // given to a member or a team is an « attribution ».
    Rule {
        scope: Scope::Fr,
        term: "groupe d'utilisateurs",
        use_instead: "équipe (iam.md §3)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "user group",
        use_instead: "team (iam.md §3)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "affectation",
        use_instead: "attribution (iam.md §3)",
        allowed_keys: &[],
    },
    // D1290: the named requests of one system form a « collection », never a group.
    Rule {
        scope: Scope::Fr,
        term: "groupe de requêtes",
        use_instead: "collection (D1290)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "request group",
        use_instead: "collection (D1290)",
        allowed_keys: &[],
    },
    // D255, D1572: the extension that runs collection missions is an
    // « extension navigateur », never a « collecteur » (no collector domain, D254).
    Rule {
        scope: Scope::Fr,
        term: "collecteur",
        use_instead: "extension navigateur (D255)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "collecteurs",
        use_instead: "extensions navigateur (D255)",
        allowed_keys: &[],
    },
    // D1572: the old names of the browser extension and of a market decision.
    Rule {
        scope: Scope::Fr,
        term: "agent navigateur",
        use_instead: "extension navigateur (D1572)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "agents navigateur",
        use_instead: "extensions navigateur (D1572)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "browser agent",
        use_instead: "browser extension (D1572)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "décision de modèle",
        use_instead: "décision de marché (D1572)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "décisions de modèles",
        use_instead: "décisions de marché (D1572)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "model decision",
        use_instead: "market decision (D1572)",
        allowed_keys: &[],
    },
    // D729: what a run of an agent takes and leaves is an « entrée » or a « sortie ».
    Rule {
        scope: Scope::Fr,
        term: "artefact",
        use_instead: "entrée / sortie (fichier d'une exécution, D729)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "artefacts",
        use_instead: "entrées / sorties (fichiers d'une exécution, D729)",
        allowed_keys: &[],
    },
    // D716: runs of agents sharing a budget form a « chaîne d'exécutions »; an
    // « exécution enchaînée » is a pipeline target with its dependencies (D575).
    Rule {
        scope: Scope::Fr,
        term: "workflow",
        use_instead: "chaîne d'exécutions (agents, D716) ou flow",
        allowed_keys: &[],
    },
    // D763: where the runs of an environment execute is its « isolation ».
    Rule {
        scope: Scope::Fr,
        term: "isolement",
        use_instead: "isolation (pod ou micro-VM d'un environnement, D763)",
        allowed_keys: &[],
    },
    // D785: an agent whose loop runs in PneX is an « agent interne » (level Interne).
    Rule {
        scope: Scope::Fr,
        term: "agent embarqué",
        use_instead: "agent interne (niveau Interne, D785)",
        allowed_keys: &[],
    },
    // D711: a versioned text an agent reads at each run is a « compétence ».
    Rule {
        scope: Scope::Fr,
        term: "skill",
        use_instead: "compétence (texte lu par un agent, D711)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "skills",
        use_instead: "compétences (textes lus par un agent, D711)",
        // The hint names the folder of the sandbox, `/artifacts/in/skills/`.
        allowed_keys: &["agents-skill-field-name-hint"],
    },
    // The storyline view of a case is the « Histoire » (its tab name).
    Rule {
        scope: Scope::Fr,
        term: "storyline",
        use_instead: "histoire (vue d'un dossier)",
        allowed_keys: &[],
    },
    // D218: free classification of an object is an « étiquette ». CSV/JSON
    // column and field names quoted to the user stay as they are.
    Rule {
        scope: Scope::Fr,
        term: "label",
        use_instead: "étiquette (D42), dimension (série), classe (modèle), libellé (nom affiché)",
        allowed_keys: &[
            "ranges-import-help",
            "err-time-range-import-invalid",
            "flows-range-upsert-help",
        ],
    },
    Rule {
        scope: Scope::Fr,
        term: "labels",
        use_instead: "étiquettes (D42), dimensions (série), classes (modèle)",
        allowed_keys: &[],
    },
    // D1239: the kinds are SQL, HTTP and GraphQL, so never « query » alone.
    Rule {
        scope: Scope::EnAndCards,
        term: "named query",
        use_instead: "named request",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "named queries",
        use_instead: "named requests",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "appels externes",
        use_instead: "appels sortants",
        allowed_keys: &[],
    },
    // D219: the versioned unit of annotations is a « calque ». Neural
    // network layers (training help) are not annotations; a map's vector
    // layer is a « couche géographique », the cartography term (geo-layers.md).
    Rule {
        scope: Scope::Fr,
        term: "couche",
        use_instead: "calque (d'annotations)",
        allowed_keys: &["geo-layer", "err-geo-layer-"],
    },
    Rule {
        scope: Scope::Fr,
        term: "couches",
        use_instead: "calques (d'annotations)",
        allowed_keys: &["lab-train-help", "geo-layer"],
    },
    // The map in globe projection (geo-layers.md §3.5).
    Rule {
        scope: Scope::Fr,
        term: "vue globe",
        use_instead: "Globe 3D",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "ensemble d'annotations",
        use_instead: "calque d'annotations",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "calque de détection",
        use_instead: "détections",
        allowed_keys: &[],
    },
    // Annotating is what one does on a visual media (annot-*); the Vision
    // Lab « étiquette » its training images.
    Rule {
        scope: Scope::Fr,
        term: "annoter",
        use_instead: "étiqueter (Vision Lab)",
        allowed_keys: &["annot-"],
    },
    Rule {
        scope: Scope::Fr,
        term: "annotez",
        use_instead: "étiquetez (Vision Lab)",
        allowed_keys: &["annot-"],
    },
    Rule {
        scope: Scope::Fr,
        term: "annotée",
        use_instead: "étiquetée (Vision Lab)",
        allowed_keys: &["annot-"],
    },
    Rule {
        scope: Scope::Fr,
        term: "annotées",
        use_instead: "étiquetées (Vision Lab)",
        allowed_keys: &["annot-"],
    },
    // Streams carry audio and/or video: the page is « Flux ».
    Rule {
        scope: Scope::Fr,
        term: "flux audio",
        use_instead: "flux",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "audio streams",
        use_instead: "streams",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "annotation set",
        use_instead: "annotation layer",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "annotation sets",
        use_instead: "annotation layers",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "detection layer",
        use_instead: "recorded detections",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "detection layers",
        use_instead: "recorded detections",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "camera layer",
        use_instead: "recorded detections",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "series labels",
        use_instead: "series dimensions",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::En,
        term: "annotate",
        use_instead: "label (Vision Lab)",
        allowed_keys: &["annot-"],
    },
    Rule {
        scope: Scope::En,
        term: "annotated",
        use_instead: "labeled (Vision Lab)",
        allowed_keys: &["annot-"],
    }, // cases.md: money moved by an event is a « versement » shown in
    // the « Argent » view; « flux » is the stream (Flux / Streams).
    Rule {
        scope: Scope::Fr,
        term: "flux financiers",
        use_instead: "versements (vue Argent)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "flux d'argent",
        use_instead: "versements (vue Argent)",
        allowed_keys: &[],
    },
    // D231: the media of an object are its « galerie »; a skeleton's
    // parts are « articulations ».
    Rule {
        scope: Scope::Fr,
        term: "assets",
        use_instead: "galerie (médias d'un objet)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "bone",
        use_instead: "articulation",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "paiement",
        use_instead: "versement",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "transaction",
        use_instead: "versement",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "money flows",
        use_instead: "payments (Money view)",
        allowed_keys: &[],
    },
    // D323: the web site of a navigation rule is a « Site web » (« Site »
    // alone is a POI); its YAML is a « règle », never a « recette ».
    Rule {
        scope: Scope::Fr,
        term: "site internet",
        use_instead: "site web (D323)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "recette",
        use_instead: "règle de navigation (D323)",
        allowed_keys: &[],
    },
    Rule {
        // Locale only: the cards say « recipe » for a how-to.
        scope: Scope::En,
        term: "recipe",
        use_instead: "navigation rule (D323)",
        allowed_keys: &[],
    },
    // crm.md D449–D450: a deal followed with an account is an
    // « opportunité »; the plan of follow-ups is never a « séquence »
    // (= a production) nor a « cadence » (= the read interval of a pin).
    Rule {
        scope: Scope::Fr,
        term: "affaire",
        use_instead: "opportunité (D449)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "deal",
        use_instead: "opportunity (D449)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::Fr,
        term: "séquence de relance",
        use_instead: "plan de relance (D450)",
        allowed_keys: &[],
    },
    // partners.md D426: a recorded watch run is a « vérification »;
    // a « contrôle » is a control surface (D123).
    Rule {
        scope: Scope::Fr,
        term: "contrôle de veille",
        use_instead: "vérification (D426)",
        allowed_keys: &[],
    },
    // mail.md D453: what PneX relève is a « boîte mail » / « mailbox ».
    Rule {
        scope: Scope::Fr,
        term: "compte mail",
        use_instead: "boîte mail (D453)",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "email account",
        use_instead: "mailbox (D453)",
        allowed_keys: &[],
    },
    // The fallback of a capture without its own choice is a profile (model
    // + language), never a bare model.
    Rule {
        scope: Scope::Fr,
        term: "modèle par défaut",
        use_instead: "profil par défaut",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "default model",
        use_instead: "default profile",
        allowed_keys: &[],
    },
    // agents.md D720: what an image scan finds is a « faille ».
    Rule {
        scope: Scope::Fr,
        term: "vulnérabilité",
        use_instead: "faille",
        allowed_keys: &[],
    },
    // A runner enrolls with a join token (« jeton d'inscription »).
    Rule {
        scope: Scope::Fr,
        term: "token d'inscription",
        use_instead: "jeton d'inscription",
        allowed_keys: &[],
    },
    Rule {
        scope: Scope::EnAndCards,
        term: "join key",
        use_instead: "join token",
        allowed_keys: &[],
    },
    // A coder agent's branch is proposed as a merge request (« demande de fusion », D775).
    Rule {
        scope: Scope::Fr,
        term: "pull request",
        use_instead: "demande de fusion",
        allowed_keys: &[],
    },
    // D717: a service started beside an agent at each run is a « service de test ».
    Rule {
        scope: Scope::Fr,
        term: "service annexe",
        use_instead: "service de test (agents, D717)",
        allowed_keys: &[],
    },
    // D730: folders kept between runs of an agent are « caches de dépendances ».
    Rule {
        scope: Scope::Fr,
        term: "cache de build",
        use_instead: "cache de dépendances (agents, D730)",
        allowed_keys: &[],
    },
];

/// Fluent placeables (`{ $label }`, selectors) are code, not words.
fn strip_placeables(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    for c in text.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// `term` occurs in `text` (lowercased) on word boundaries.
fn has_term(text: &str, term: &str) -> bool {
    let hay = text.to_lowercase();
    let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut from = 0;
    while let Some(pos) = hay[from..].find(term) {
        let start = from + pos;
        let end = start + term.len();
        let before = hay[..start].chars().next_back();
        let after = hay[end..].chars().next();
        if !is_word(before) && !is_word(after) {
            return true;
        }
        from = start + term.chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// (key, value) pairs of a locale; continuation lines join their key.
fn entries(ftl: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in ftl.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if line.starts_with(char::is_whitespace) {
            if let Some(last) = out.last_mut() {
                last.1.push(' ');
                last.1.push_str(line.trim());
            }
        } else if let Some((key, value)) = line.split_once(" = ") {
            out.push((key.trim().to_string(), value.to_string()));
        }
    }
    out
}

fn applies(rule: &Rule, locale: Scope) -> bool {
    matches!(
        (rule.scope, locale),
        (Scope::Fr, Scope::Fr)
            | (Scope::En | Scope::EnAndCards, Scope::En)
            | (Scope::EnAndCards, Scope::EnAndCards)
    )
}

fn check_locale(file: &str, locale: Scope, failures: &mut Vec<String>) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("locales")
        .join(file);
    let ftl = std::fs::read_to_string(&path).expect("locale file");
    for (key, value) in entries(&ftl) {
        let text = strip_placeables(&value);
        for rule in RULES.iter().filter(|r| applies(r, locale)) {
            if rule.allowed_keys.iter().any(|k| key.starts_with(k)) {
                continue;
            }
            if has_term(&text, rule.term) {
                failures.push(format!(
                    "{file} `{key}`: « {} » → use « {} »",
                    rule.term, rule.use_instead
                ));
            }
        }
    }
}

#[test]
fn locales_follow_the_lexicon() {
    let mut failures = Vec::new();
    check_locale("fr-FR.ftl", Scope::Fr, &mut failures);
    check_locale("en-US.ftl", Scope::En, &mut failures);
    assert!(
        failures.is_empty(),
        "lexicon (design-system.md §7):\n{}",
        failures.join("\n")
    );
}

#[test]
fn assistant_cards_follow_the_lexicon() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pnex-backend/assistant-kb");
    let mut failures = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("assistant-kb dir") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("card");
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        for line in text.lines() {
            // Search synonyms of the front matter may list older words.
            if line.starts_with("tags:") {
                continue;
            }
            for rule in RULES.iter().filter(|r| r.scope == Scope::EnAndCards) {
                if has_term(line, rule.term) {
                    failures.push(format!(
                        "{name}: « {} » → use « {} »",
                        rule.term, rule.use_instead
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "lexicon (design-system.md §7):\n{}",
        failures.join("\n")
    );
}

#[test]
fn matcher_respects_word_boundaries_and_placeables() {
    assert!(has_term("Enregistrer les labels", "labels"));
    assert!(!has_term("Libellé", "label"));
    assert!(!has_term(
        &strip_placeables("Supprimer « { $label } » ?"),
        "label"
    ));
    assert!(has_term("Créer une couche", "couche"));
    assert!(has_term("Audio streams page", "audio streams"));
    assert!(!has_term("audio streamsX", "audio streams"));
}
