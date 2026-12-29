//! Manifest table (api.md §3.5): the `kind` of every configuration object and
//! the operations that read and write it. `pnex apply|get|describe|diff|delete`
//! works from it; what a `spec` may hold comes from the schemas of these
//! operations. A guard of `pnex-cli` fails when an operation that creates an
//! editable object is neither in [`KINDS`] nor in [`NOT_CONFIG`].

pub struct Kind {
    pub kind: &'static str,
    /// Path in a listed object of what `metadata.name` holds, unique in the org.
    pub name: &'static str,
    pub list: &'static str,
    /// Reads one object whole; `None`: the list already does.
    pub get: Option<&'static str>,
    pub create: &'static str,
    pub update: &'static str,
    pub delete: &'static str,
    /// Field that holds the whole definition when the object is read, created, updated.
    pub wrap: [Option<&'static str>; 3],
}

const fn kind(
    kind: &'static str,
    name: &'static str,
    list: &'static str,
    get: Option<&'static str>,
    create: &'static str,
    update: &'static str,
    delete: &'static str,
) -> Kind {
    Kind {
        kind,
        name,
        list,
        get,
        create,
        update,
        delete,
        wrap: [None, None, None],
    }
}

/// `x_list`, `x_get`, `x_create`, `x_update`, `x_delete`.
macro_rules! crud {
    ($kind:literal, $name:literal, $ops:literal) => {
        kind(
            $kind,
            $name,
            concat!($ops, "_list"),
            Some(concat!($ops, "_get")),
            concat!($ops, "_create"),
            concat!($ops, "_update"),
            concat!($ops, "_delete"),
        )
    };
    ($kind:literal, $name:literal, $ops:literal, list_only) => {
        Kind {
            get: None,
            ..crud!($kind, $name, $ops)
        }
    };
}

pub const KINDS: &[Kind] = &[
    crud!("Agent", "name", "agents"),
    crud!("AiProvider", "name", "ai_providers", list_only),
    crud!("App", "key", "apps"),
    crud!("AsrProfile", "name", "asr_profiles"),
    crud!("BrowserEndpoint", "name", "browser_endpoints", list_only),
    // Its API takes the whole YAML text, as written.
    crud!("Chart", "key", "charts"),
    crud!("Connector", "name", "connectors"),
    crud!("Control", "key", "controls"),
    crud!("Dashboard", "key", "dashboards"),
    // As for a chart, the whole YAML text.
    crud!("DetectionRule", "key", "detection_rules"),
    Kind {
        create: "edge_hosts_upsert",
        ..crud!("EdgeHost", "host", "edge_hosts", list_only)
    },
    crud!("Environment", "name", "environments"),
    Kind {
        update: "firmware_projects_save",
        ..crud!("FirmwareProject", "key", "firmware_projects")
    },
    crud!("Flow", "key", "flows"),
    crud!("FluidMixture", "name", "fluid_mixtures"),
    crud!("Folder", "key", "resources_folders", list_only),
    Kind {
        update: "functions_save_version",
        ..crud!("Function", "key", "functions")
    },
    crud!("GeoProvider", "name", "geo_providers", list_only),
    crud!("ImageRegistry", "name", "image_registries"),
    crud!("Instruction", "name", "instructions"),
    crud!("LabProject", "key", "lab_projects"),
    Kind {
        wrap: [Some("def"), None, Some("def")],
        ..crud!("LinkType", "key", "ontology_link_types", list_only)
    },
    crud!("Mailbox", "name", "mailboxes", list_only),
    crud!("MapPoint", "key", "pois"),
    crud!("MediaStream", "slug", "media_streams"),
    crud!("Mission", "key", "extension_missions"),
    crud!("Mt5Terminal", "name", "mt5_terminals"),
    Kind {
        wrap: [None, None, Some("definition")],
        ..crud!("NamedRequest", "name", "named_requests")
    },
    crud!(
        "NamedRequestCollection",
        "name",
        "named_request_collections",
        list_only
    ),
    crud!("Notebook", "key", "notebooks"),
    crud!("NotifyChannel", "name", "notify_channels"),
    crud!("NotifyTemplate", "name", "notify_templates"),
    // A filter has no key: it stays with the person who saved it.
    crud!("ObjectSet", "key", "ontology_object_sets"),
    Kind {
        wrap: [Some("def"), Some("def"), Some("def")],
        ..crud!("ObjectType", "key", "ontology_types")
    },
    crud!(
        "OutboxConsumer",
        "key",
        "ontology_outbox_consumers",
        list_only
    ),
    crud!("Outpost", "environment", "outposts"),
    crud!("Pipeline", "name", "pipelines"),
    crud!("Process", "key", "ontology_processes"),
    crud!("Role", "key", "iam_roles"),
    crud!("Rule", "name", "rules"),
    // Its `value` is written, never read back: see `WRITE_ONLY`.
    crud!("Secret", "name", "secrets", list_only),
    crud!("ServiceAccount", "name", "iam_service_accounts"),
    crud!("Taxonomy", "name", "taxonomies"),
    crud!("Team", "name", "iam_teams"),
    crud!("Tour", "key", "tours"),
    crud!(
        "WebSearchProvider",
        "name",
        "web_search_providers",
        list_only
    ),
    crud!("Widget", "name", "viz_widgets"),
    Kind {
        create: "edge_wifi_upsert",
        ..crud!("WifiCredential", "ssid", "edge_wifi", list_only)
    },
];

/// Fields, as `field` or `parent.field`, that hold the id of another object, at any depth of a `spec`: a
/// manifest names the object instead. An id of a field not listed here stays an
/// id, good in its own org only.
pub const REFS: &[(&str, &str)] = &[
    ("asr_profile_id", "AsrProfile"),
    ("channel_id", "NotifyChannel"),
    ("channel_ids", "NotifyChannel"),
    ("collection", "NamedRequestCollection"),
    ("control_id", "Control"),
    ("dashboard_id", "Dashboard"),
    // The agent that makes one step of a process (business-automation.md D1411).
    ("decisions.agent_id", "Agent"),
    ("environment_id", "Environment"),
    ("flow_id", "Flow"),
    ("function_id", "Function"),
    ("notify_channel_id", "NotifyChannel"),
    ("pipeline_id", "Pipeline"),
    ("prompt_id", "Instruction"),
    ("provider_id", "AiProvider"),
    ("push_secret_id", "Secret"),
    ("registry_id", "ImageRegistry"),
    ("secret_id", "Secret"),
    ("service_account_id", "ServiceAccount"),
    ("skill_id", "Instruction"),
    ("template_id", "NotifyTemplate"),
    ("tour_id", "Tour"),
    ("validator_id", "Agent"),
    // Elsewhere, `connector` is already a name.
    ("write_back.connector", "Connector"),
];

/// What the server computes on save inside a field, as (kind, field, inner field): no
/// manifest holds it.
pub const COMPUTED: &[(&str, &str, &str)] = &[
    ("FluidMixture", "composition", "molar_mass"),
    ("FluidMixture", "composition", "mole_fractions"),
];

/// Fields, as (kind, field), that hold a value no read gives back: nothing to
/// compare, so `apply` sends them each time, and nothing prints them.
pub const WRITE_ONLY: &[(&str, &str)] = &[("Secret", "value")];

/// Fields, as (kind, field), that order something once instead of describing a
/// state: no manifest holds them.
pub const ORDERS: &[(&str, &str)] = &[
    // What becomes of the stored values of one change (D1437), by a person only.
    ("LinkType", "conversions"),
    ("ObjectType", "conversions"),
    // The plan of one change, read before it is written (D1510).
    ("ObjectType", "plan"),
    ("MediaStream", "clear_secret"),
    // A person confirms they read the text-mining conditions of the source.
    ("MediaStream", "tdm_checked"),
];

/// Fields, as (kind, field), that make a new version as soon as an update holds
/// them, even unchanged: `apply` sends them only when they differ.
pub const VERSIONED: &[(&str, &str)] = &[("Instruction", "body"), ("Instruction", "params")];

/// Operations that create an editable object which is not a configuration.
pub const NOT_CONFIG: &[(&str, &[&str])] = &[
    (
        "content: data of the org, with its own import, history or approval",
        &[
            "annotation_layers_create",
            "docs_comments_create",
            "docs_create",
            "media_attributions_create",
            "ontology_links_create",
            "ontology_objects_create",
            "resources_edges_create",
            "time_ranges_create",
        ],
    ),
    (
        "binary: the object is a file first",
        &["asr_models_create", "media_upload", "ml_models_create"],
    ),
    (
        "personal: conversations and voices belong to a person",
        &["ai_conversations_create", "voice_id_profiles_create"],
    ),
    (
        "identity: enrolled by the machine or the person it names",
        &[
            "extension_agents_pair",
            "orgs_create",
            "scim_groups_create",
            "scim_users_create",
        ],
    ),
    (
        "trust: an admin adds each source of kits by hand, a kit never adds one",
        &["kits_taps_create"],
    ),
];
