use super::*;
use crate::functions::{FunctionLanguage, FunctionNodeConfig, FunctionResolver};
use crate::proto::SafeState;
use serde_json::json;

fn node_inject(id: &str) -> FlowNode {
    FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::Inject {
            config: InjectConfig {
                repeat_secs: Some(1.0),
                ..Default::default()
            },
        },
    }
}

fn node_display(id: &str, targets: &[String]) -> FlowNode {
    FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: if targets.is_empty() {
            vec![]
        } else {
            vec![FlowWiring {
                port: 0,
                targets: targets.to_vec(),
            }]
        },
        inputs: vec![],
        kind: FlowNodeKind::Display {
            config: DisplayConfig,
        },
    }
}

fn simple_graph() -> FlowGraph {
    FlowGraph {
        nodes: vec![
            node_inject("n1"),
            FlowNode {
                id: "n2".into(),
                name: Some("query".into()),
                position: Some(Position { x: 200.0, y: 100.0 }),
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["n3".into()],
                }],
                inputs: vec![],
                kind: FlowNodeKind::Value {
                    config: ValueConfig { value: json!(1) },
                },
            },
            FlowNode {
                id: "n3".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::Debug {
                    config: DebugConfig::default(),
                },
            },
        ],
        groups: Vec::new(),
    }
}

#[test]
fn graph_serde_roundtrip() {
    let g = simple_graph();
    let json = serde_json::to_string(&g).unwrap();
    let back: FlowGraph = serde_json::from_str(&json).unwrap();
    assert_eq!(back, g);
}

#[test]
fn graph_minimal_form_deserialise() {
    // Minimal form (optional fields absent) accepted.
    let g: FlowGraph =
        serde_json::from_str(r#"{"nodes":[{"id":"n1","kind":"debug","config":{}}]}"#).unwrap();
    assert_eq!(g.nodes.len(), 1);
    assert!(matches!(&g.nodes[0].kind, FlowNodeKind::Debug { config } if config.active));
}

#[test]
fn validate_accepts_simple_pipeline() {
    assert!(validate_graph(&simple_graph()).is_empty());
}

fn node_http_fetch(id: &str, config: HttpFetchNodeConfig) -> FlowNode {
    FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::HttpFetch { config },
    }
}

fn http_fetch_full() -> HttpFetchNodeConfig {
    HttpFetchNodeConfig {
        url: "https://api.exemple.dev/data".into(),
        method: HttpFetchMethod::Post,
        headers: vec![HttpFetchHeader {
            name: "Accept".into(),
            value: "application/json".into(),
        }],
        auth: HttpFetchAuth::Basic {
            username: "u".into(),
            password: "p".into(),
        },
        proxy: HttpFetchProxy::Custom {
            url: "http://proxy.exemple.dev:8001".into(),
            username: Some("pu".into()),
            password: "pp".into(),
        },
        timeout_secs: 15,
        body: Some(r#"{"cible":"x"}"#.into()),
        on_error: HttpFetchOnError::Passthrough,
        url_from_msg: true,
    }
}

#[test]
fn validate_http_fetch_default_guides_input() {
    let g = FlowGraph {
        nodes: vec![node_http_fetch("h1", HttpFetchNodeConfig::default())],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|v| v.code.clone()).collect();
    assert!(
        codes.contains(&"http_fetch_url_missing".to_string()),
        "{codes:?}"
    );
    assert!(
        !codes.contains(&"http_fetch_timeout_range".to_string()),
        "{codes:?}"
    );
}

#[test]
fn validate_http_fetch_complete_without_violation() {
    let g = FlowGraph {
        nodes: vec![node_http_fetch("h1", http_fetch_full())],
        groups: Vec::new(),
    };
    let v = validate_graph(&g);
    assert!(v.is_empty(), "{v:?}");
}

#[test]
fn validate_http_fetch_codes_per_violation() {
    let mut cfg = http_fetch_full();
    cfg.url = "ftp://hors-sujet.example".into();
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node_http_fetch("h1", cfg)],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"http_fetch_url_scheme".to_string()),
        "{codes:?}"
    );

    let mut cfg = http_fetch_full();
    cfg.headers = vec![HttpFetchHeader {
        name: "  ".into(),
        value: String::new(),
    }];
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node_http_fetch("h1", cfg)],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"http_fetch_header_empty".to_string()),
        "{codes:?}"
    );

    let mut cfg = http_fetch_full();
    cfg.auth = HttpFetchAuth::Bearer { token: " ".into() };
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node_http_fetch("h1", cfg)],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"http_fetch_auth_incomplete".to_string()),
        "{codes:?}"
    );

    let mut cfg = http_fetch_full();
    cfg.proxy = HttpFetchProxy::Custom {
        url: String::new(),
        username: None,
        password: crate::SecretSlot::Unset,
    };
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node_http_fetch("h1", cfg)],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"http_fetch_proxy_missing".to_string()),
        "{codes:?}"
    );

    let mut cfg = http_fetch_full();
    cfg.timeout_secs = 301;
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node_http_fetch("h1", cfg)],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"http_fetch_timeout_range".to_string()),
        "{codes:?}"
    );
}

#[test]
fn value_node_validation_and_projection() {
    // Static without a value: guided violation (device/calc/metric school).
    let node = |value: serde_json::Value| FlowNode {
        id: "v1".into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::Value {
            config: ValueConfig { value },
        },
    };
    let codes_of = |n: &FlowNode| -> Vec<String> {
        validate_graph(&FlowGraph {
            nodes: vec![n.clone()],
            groups: Vec::new(),
        })
        .iter()
        .map(|v| v.code.clone())
        .collect()
    };

    let n = node(serde_json::Value::Null);
    let codes = codes_of(&n);
    assert!(
        codes.contains(&"value_static_missing".to_string()),
        "{codes:?}"
    );

    // Set value: no violation left.
    let n = node(serde_json::json!({"k": "v"}));
    assert!(codes_of(&n).is_empty(), "{:?}", codes_of(&n));

    // Serde roundtrip.
    let raw = serde_json::to_string(&n).expect("serializable");
    let back: FlowNode = serde_json::from_str(&raw).expect("roundtrip");
    assert_eq!(back, n);

    // Projection: pnex-value entry stamped (flow/version).
    let meta = FlowArtifactMeta {
        flow_id: 3,
        version_number: 7,
        org_id: 1,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(
        &FlowGraph {
            nodes: vec![n],
            groups: Vec::new(),
        },
        &meta,
    );
    let arr = red.as_array().expect("entries");
    let entry = &arr[1];
    assert_eq!(entry["type"], serde_json::json!("pnex-value"));
    assert_eq!(entry["value"], serde_json::json!({"k": "v"}));
    assert_eq!(entry["pnex_flow_id"], serde_json::json!(3));
    assert_eq!(entry["pnex_version"], serde_json::json!(7));
}

#[test]
fn validate_json_merge_default_key_required() {
    let node = |default_key: &str| FlowNode {
        id: "m1".into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::JsonMerge {
            config: JsonMergeConfig {
                default_key: default_key.into(),
                inputs: Vec::new(),
            },
        },
    };
    // Empty key: guided violation (value_static_missing school).
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node("  ")],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"merge_default_key_missing".to_string()),
        "{codes:?}"
    );
    // Key filled in: no violation.
    assert!(validate_graph(&FlowGraph {
        nodes: vec![node("valeur")],
        groups: Vec::new()
    })
    .is_empty());
    // The split has nothing to validate: always clean.
    let split = FlowNode {
        id: "s1".into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::JsonSplit {
            config: JsonSplitConfig::default(),
        },
    };
    assert!(validate_graph(&FlowGraph {
        nodes: vec![split],
        groups: Vec::new()
    })
    .is_empty());
}

#[test]
fn json_split_merge_serde_defaults() {
    // Graphs saved before the fields were added: `{}` and
    // `{"default_key":…}` still deserialize (serde default) —
    // otherwise the whole artifact became `graph_unreadable` at deploy.
    let split: JsonSplitConfig = serde_json::from_str("{}").expect("split legacy");
    assert!(split.keys.is_empty());
    let merge: JsonMergeConfig =
        serde_json::from_str(r#"{"default_key":"value"}"#).expect("merge legacy");
    assert!(merge.inputs.is_empty());
    // Full round-trip with populated fields (skip if empty).
    let split = JsonSplitConfig {
        keys: vec!["a".into(), "b".into()],
        auto: true,
    };
    let raw = serde_json::to_string(&split).expect("serialization");
    assert_eq!(
        serde_json::from_str::<JsonSplitConfig>(&raw).expect("roundtrip"),
        split
    );
    let merge = JsonMergeConfig {
        default_key: "value".into(),
        inputs: vec!["temp".into(), "hum".into()],
    };
    let raw = serde_json::to_string(&merge).expect("serialization");
    assert_eq!(
        serde_json::from_str::<JsonMergeConfig>(&raw).expect("roundtrip"),
        merge
    );
}

#[test]
fn validate_json_split_port_out_of_range() {
    // Two declared keys = ports 0-1; the targets must exist
    // (otherwise dangling_target pollutes the violation count).
    let node = |outputs: Vec<FlowWiring>| FlowNode {
        id: "s1".into(),
        name: None,
        position: None,
        outputs,
        inputs: vec![],
        kind: FlowNodeKind::JsonSplit {
            config: JsonSplitConfig {
                keys: vec!["a".into(), "b".into()],
                auto: true,
            },
        },
    };
    let sink = node_display("x", &[]);
    // Ports 0 and 1 wired: clean.
    let clean = node(vec![
        FlowWiring {
            port: 0,
            targets: vec!["x".into()],
        },
        FlowWiring {
            port: 1,
            targets: vec!["x".into()],
        },
    ]);
    assert!(validate_graph(&FlowGraph {
        nodes: vec![clean, sink.clone()],
        groups: Vec::new(),
    })
    .is_empty());
    // Port 2 wired: out of range (dead wire at runtime).
    let over = node(vec![FlowWiring {
        port: 2,
        targets: vec!["x".into()],
    }]);
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![over, sink],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"split_port_out_of_range".to_string()),
        "{codes:?}"
    );
}

#[test]
fn validate_json_merge_named_inputs() {
    let node = |inputs: Vec<String>, annotations: Vec<FlowInputWiring>| FlowNode {
        id: "m1".into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: annotations,
        kind: FlowNodeKind::JsonMerge {
            config: JsonMergeConfig {
                default_key: "value".into(),
                inputs,
            },
        },
    };
    // Empty name: dedicated violation.
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node(vec!["temp".into(), "  ".into()], vec![])],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"merge_input_name_missing".to_string()),
        "{codes:?}"
    );
    // Duplicate: dedicated violation.
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node(vec!["temp".into(), "temp".into()], vec![])],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"merge_input_duplicate".to_string()),
        "{codes:?}"
    );
    // Orphan annotation (row deleted): dedicated violation.
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![node(
            vec!["temp".into()],
            vec![FlowInputWiring {
                pin: "hum".into(),
                from: "i1".into(),
                from_port: 0,
            }],
        )],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"merge_input_annotation_unknown".to_string()),
        "{codes:?}"
    );
    // Clean case: annotations aligned with the declarations.
    assert!(validate_graph(&FlowGraph {
        nodes: vec![node(
            vec!["temp".into(), "hum".into()],
            vec![
                FlowInputWiring {
                    pin: "temp".into(),
                    from: "i1".into(),
                    from_port: 0,
                },
                FlowInputWiring {
                    pin: "hum".into(),
                    from: "i2".into(),
                    from_port: 0,
                },
            ],
        )],
        groups: Vec::new(),
    })
    .is_empty());
}

#[test]
fn validate_json_merge_bare_wire_rejected() {
    // A bare wire (wired source without annotation) on a merge with
    // named inputs: violation — otherwise the render would "pick" a
    // row instead of the real wiring (wire jumping ports).
    let merge = |annotations: Vec<FlowInputWiring>| FlowNode {
        id: "m1".into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: annotations,
        kind: FlowNodeKind::JsonMerge {
            config: JsonMergeConfig {
                default_key: "value".into(),
                inputs: vec!["temp".into(), "hum".into()],
            },
        },
    };
    let wired = |targets: Vec<String>| {
        let mut n = node_inject("i1");
        n.outputs = vec![FlowWiring { port: 0, targets }];
        n
    };
    // Bare wire (i1 wired, no annotation): dedicated violation.
    let codes: Vec<String> = validate_graph(&FlowGraph {
        nodes: vec![wired(vec!["m1".into()]), merge(vec![])],
        groups: Vec::new(),
    })
    .iter()
    .map(|v| v.code.clone())
    .collect();
    assert!(
        codes.contains(&"merge_wire_unbound".to_string()),
        "{codes:?}"
    );
    // Same wire annotated on "temp": clean.
    assert!(validate_graph(&FlowGraph {
        nodes: vec![
            wired(vec!["m1".into()]),
            merge(vec![FlowInputWiring {
                pin: "temp".into(),
                from: "i1".into(),
                from_port: 0,
            }]),
        ],
        groups: Vec::new(),
    })
    .is_empty());
    // Merge without declared rows: the bare wire is the legacy contract
    // (default key) — no violation.
    let legacy = FlowNode {
        id: "m2".into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::JsonMerge {
            config: JsonMergeConfig {
                default_key: "value".into(),
                inputs: Vec::new(),
            },
        },
    };
    assert!(validate_graph(&FlowGraph {
        nodes: vec![wired(vec!["m2".into()]), legacy],
        groups: Vec::new(),
    })
    .is_empty());
}

#[test]
fn http_fetch_serde_roundtrip_tagged_modes() {
    let raw = r#"{
        "id": "h1",
        "kind": "http_fetch",
        "config": {
            "url": "https://api.exemple.dev/x",
            "method": "post",
            "headers": [{"name": "X-Api-Key", "value": "k"}],
            "auth": {"mode": "bearer", "token": {"value": "t"}},
            "proxy": {"mode": "custom", "url": "http://p:1", "username": "u"},
            "timeout_secs": 45,
            "body": "{}",
            "on_error": "passthrough"
        }
    }"#;
    let n: FlowNode = serde_json::from_str(raw).unwrap();
    let FlowNodeKind::HttpFetch { config } = &n.kind else {
        panic!("expected variant");
    };
    assert_eq!(config.method, HttpFetchMethod::Post);
    assert_eq!(config.auth, HttpFetchAuth::Bearer { token: "t".into() });
    assert_eq!(
        config.proxy,
        HttpFetchProxy::Custom {
            url: "http://p:1".into(),
            username: Some("u".into()),
            password: crate::SecretSlot::Unset,
        }
    );
    assert_eq!(config.timeout_secs, 45);
    assert_eq!(config.on_error, HttpFetchOnError::Passthrough);
    // Full round-trip.
    let json = serde_json::to_string(&n).unwrap();
    let back: FlowNode = serde_json::from_str(&json).unwrap();
    assert_eq!(back, n);
}

#[test]
fn http_fetch_minimal_form_deserialise() {
    let n: FlowNode =
        serde_json::from_str(r#"{"id":"h1","kind":"http_fetch","config":{}}"#).unwrap();
    assert!(
        matches!(&n.kind, FlowNodeKind::HttpFetch { config } if *config == HttpFetchNodeConfig::default())
    );
}

#[test]
fn projection_http_fetch_flattened_fields() {
    let g = FlowGraph {
        nodes: vec![node_http_fetch("h1", http_fetch_full())],
        groups: Vec::new(),
    };
    let meta = FlowArtifactMeta {
        flow_id: 12,
        version_number: 3,
        org_id: 7,
        o2_org: "o2-default".into(),
    };
    let entries = to_red_flows_json(&g, &meta);
    let node = entries
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("pnex-http-fetch"))
        .expect("pnex-http-fetch entry missing from the projection");
    assert_eq!(
        node.get("url").and_then(|v| v.as_str()),
        Some("https://api.exemple.dev/data")
    );
    assert_eq!(node.get("method").and_then(|v| v.as_str()), Some("post"));
    assert_eq!(node.get("timeout_secs").and_then(|v| v.as_u64()), Some(15));
    // Without it the runtime fetches the configured url for every message.
    assert_eq!(
        node.get("url_from_msg").and_then(|v| v.as_bool()),
        Some(true)
    );
    assert_eq!(
        node.get("auth")
            .and_then(|v| v.get("mode"))
            .and_then(|v| v.as_str()),
        Some("basic")
    );
    assert_eq!(
        node.get("proxy")
            .and_then(|v| v.get("mode"))
            .and_then(|v| v.as_str()),
        Some("custom")
    );
    assert_eq!(
        node.get("pnex_node_id").and_then(|v| v.as_str()),
        Some("h1")
    );
    assert_eq!(node.get("pnex_flow_id").and_then(|v| v.as_i64()), Some(12));
}

#[test]
fn validate_rejects_structure_errors() {
    let mut g = simple_graph();
    g.nodes.push(node_inject("n1")); // duplicate
    g.nodes[1].outputs.push(FlowWiring {
        port: 1,
        targets: vec!["ghost".into()],
    }); // unknown target
    let v = validate_graph(&g);
    let codes: Vec<&str> = v.iter().map(|x| x.code.as_str()).collect();
    assert!(codes.contains(&"duplicate_node_id"), "{v:?}");
    assert!(codes.contains(&"dangling_target"), "{v:?}");
}

#[test]
fn validate_rejects_inject_without_trigger() {
    let g = FlowGraph {
        nodes: vec![FlowNode {
            id: "n1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::Inject {
                config: InjectConfig::default(),
            },
        }],
        groups: Vec::new(),
    };
    let v = validate_graph(&g);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].code, "no_trigger");
}

fn node_notify(id: &str, targets: &[String], config: NotifyNodeConfig) -> FlowNode {
    FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: if targets.is_empty() {
            vec![]
        } else {
            vec![FlowWiring {
                port: 0,
                targets: targets.to_vec(),
            }]
        },
        inputs: vec![],
        kind: FlowNodeKind::PnexNotify { config },
    }
}

#[test]
fn validate_notify_rejects_incomplete_config() {
    // Bare node (editor make_node): no channel, no template, no wired
    // trigger.
    let g = FlowGraph {
        nodes: vec![node_notify("n1", &[], NotifyNodeConfig::default())],
        groups: Vec::new(),
    };
    let violations = validate_graph(&g);
    let codes: Vec<&str> = violations.iter().map(|x| x.code.as_str()).collect();
    assert!(codes.contains(&"notify_no_channels"), "{codes:?}");
    assert!(codes.contains(&"notify_no_template"), "{codes:?}");
    assert!(codes.contains(&"notify_trigger_required"), "{codes:?}");

    // Complete (trigger wired): no notify violation left (the actual
    // existence of the objects is the deploy's business, not
    // validate_graph's).
    let ok = FlowGraph {
        groups: Vec::new(),
        nodes: vec![FlowNode {
            id: "n1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![crate::FlowInputWiring {
                pin: crate::NOTIFY_TRIGGER_PIN.into(),
                from: "logic".into(),
                from_port: 0,
            }],
            kind: FlowNodeKind::PnexNotify {
                config: NotifyNodeConfig {
                    channel_ids: vec![uuid::Uuid::from_u128(42)],
                    template_id: uuid::Uuid::from_u128(7),
                    strict: false,
                    vars: Default::default(),
                    ..Default::default()
                },
            },
        }],
    };
    assert!(validate_graph(&ok).is_empty(), "{:?}", validate_graph(&ok));
}

#[test]
fn notify_serde_roundtrip_minimal() {
    // Minimal form (all default fields absent) accepted —
    // the editor's make_node emits exactly this config.
    let n: FlowNode =
        serde_json::from_str(r#"{"id":"n1","kind":"pnex_notify","config":{"template_id":null}}"#)
            .unwrap();
    assert!(matches!(&n.kind, FlowNodeKind::PnexNotify { config }
        if config.channel_ids.is_empty() && config.template_id.is_nil() && !config.strict));
}

#[test]
fn projection_notify_refs_without_snapshot() {
    let meta = FlowArtifactMeta {
        flow_id: 12,
        version_number: 3,
        org_id: 7,
        o2_org: "o2_7".into(),
    };
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![node_notify(
            "n2",
            &["n3".into()],
            NotifyNodeConfig {
                channel_ids: vec![uuid::Uuid::nil()],
                template_id: uuid::Uuid::nil(),
                strict: true,
                vars: [("seuil".to_string(), "{{ msg.value }}".to_string())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        )],
    };
    let out = to_red_flows_json(&g, &meta);
    assert_eq!(out[1]["type"], "pnex-notify");
    assert_eq!(out[1]["pnex_node_id"], "n2");
    assert_eq!(out[1]["pnex_flow_id"], 12);
    assert_eq!(out[1]["pnex_org_id"], 7);
    assert_eq!(out[1]["strict"], true);
    assert_eq!(out[1]["vars"]["seuil"], "{{ msg.value }}");
    assert_eq!(out[1]["wires"], json!([["pnexflow12_n3"]]));
    // No snapshot in the projection: it is stamped at deploy by
    // the backend (reproject_candidate).
    assert!(out[1].get("pnex_notify_channels").is_none());
}

#[test]
fn projection_notify_stamps_vars_and_anti_spam() {
    let meta = FlowArtifactMeta {
        flow_id: 33,
        version_number: 1,
        org_id: 7,
        o2_org: String::new(),
    };
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![node_notify(
            "n1",
            &[],
            NotifyNodeConfig {
                template_vars: vec!["seuil".into(), "value".into()],
                anti_spam: Some(crate::AntiSpamConfig {
                    max_msgs: 3,
                    window_secs: 600,
                }),
                ..Default::default()
            },
        )],
    };
    let out = to_red_flows_json(&g, &meta);
    let notify = &out.as_array().unwrap()[1];
    assert_eq!(notify["template_vars"], json!(["seuil", "value"]));
    assert_eq!(
        notify["anti_spam"],
        json!({"max_msgs": 3, "window_secs": 600})
    );
    // Node without stamp or rule (old graphs): projected keys empty —
    // json! does not skip, but `[`]/`null` are equivalent to absence
    // for the runtime (serde default).
    let bare = to_red_flows_json(
        &FlowGraph {
            nodes: vec![node_notify("n1", &[], NotifyNodeConfig::default())],
            groups: Vec::new(),
        },
        &meta,
    );
    let notify = &bare.as_array().unwrap()[1];
    assert_eq!(notify["template_vars"], json!([]));
    assert!(notify["anti_spam"].is_null());
}

#[test]
fn projection_notify_tagger_on_template_var() {
    // inject i1 → notify n1, wire annotated on the stamped var "seuil":
    // the projection must insert a tagger (topic = "seuil") between the
    // two, same semantics as the function input anchors.
    let meta = FlowArtifactMeta {
        flow_id: 34,
        version_number: 2,
        org_id: 7,
        o2_org: String::new(),
    };
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![
            FlowNode {
                id: "i1".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["n1".into()],
                }],
                inputs: vec![],
                kind: FlowNodeKind::Inject {
                    config: InjectConfig::default(),
                },
            },
            FlowNode {
                id: "n1".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![crate::FlowInputWiring {
                    pin: "seuil".into(),
                    from: "i1".into(),
                    from_port: 0,
                }],
                kind: FlowNodeKind::PnexNotify {
                    config: NotifyNodeConfig {
                        template_vars: vec!["seuil".into()],
                        ..Default::default()
                    },
                },
            },
        ],
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    let tab = "pnexflow34";
    let tagger_id = format!("{tab}_ti1p0_seuil");
    let inject = out
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("inject"))
        .expect("inject absent");
    assert_eq!(inject["wires"][0], json!([tagger_id]), "inject → tagger");
    let tagger = out
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(tagger_id.as_str()))
        .expect("tagger absent");
    assert_eq!(tagger["wires"][0][0], format!("{tab}_n1"));
    assert_eq!(tagger["pnex_node_id"], "n1");
    // The notify node is projected (no snapshot, D50 school).
    let notify = out
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("pnex-notify"))
        .expect("notify absent");
    assert!(notify.get("pnex_notify_channels").is_none());
}

#[test]
fn projection_notify_trigger_tagger_and_flag() {
    // Wire annotated on the `trigger` gate row → the projection emits a
    // tagger stamping `topic = "trigger"` and stamps the deploy-derived
    // gate flag on the node entry. A sibling notify without the wire
    // stays flag-false (legacy behavior untouched).
    let meta = FlowArtifactMeta {
        flow_id: 35,
        version_number: 1,
        org_id: 7,
        o2_org: String::new(),
    };
    let notify = |id: &str, trigger_wired: bool| FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: if trigger_wired {
            vec![crate::FlowInputWiring {
                pin: "trigger".into(),
                from: "i1".into(),
                from_port: 0,
            }]
        } else {
            vec![]
        },
        kind: FlowNodeKind::PnexNotify {
            config: NotifyNodeConfig {
                channel_ids: vec![uuid::Uuid::from_u128(1)],
                template_id: uuid::Uuid::from_u128(2),
                ..Default::default()
            },
        },
    };
    let g = FlowGraph {
        nodes: vec![
            FlowNode {
                id: "i1".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["n1".into()],
                }],
                inputs: vec![],
                kind: FlowNodeKind::Inject {
                    config: InjectConfig::default(),
                },
            },
            notify("n1", true),
            notify("n2", false),
        ],
        groups: Vec::new(),
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    let tab = "pnexflow35";
    let tagger_id = format!("{tab}_ti1p0_trigger");
    let tagger = out
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(tagger_id.as_str()))
        .expect("trigger tagger absent");
    assert_eq!(tagger["wires"][0][0], format!("{tab}_n1"));
    let is_notify =
        |e: &serde_json::Value| e.get("type").and_then(|t| t.as_str()) == Some("pnex-notify");
    let n1 = out
        .iter()
        .find(|e| is_notify(e) && e.get("pnex_node_id").and_then(|v| v.as_str()) == Some("n1"))
        .expect("n1 absent");
    assert_eq!(n1["pnex_notify_trigger"], json!(true));
    let n2 = out
        .iter()
        .find(|e| is_notify(e) && e.get("pnex_node_id").and_then(|v| v.as_str()) == Some("n2"))
        .expect("n2 absent");
    assert_eq!(n2["pnex_notify_trigger"], json!(false));
}

#[test]
fn validate_notify_trigger_var_name_conflict() {
    // A template var literally named `trigger` collides with the gate
    // row ONLY when the trigger input is actually wired.
    let wired = FlowGraph {
        groups: Vec::new(),
        nodes: vec![FlowNode {
            id: "n1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![crate::FlowInputWiring {
                pin: "trigger".into(),
                from: "i1".into(),
                from_port: 0,
            }],
            kind: FlowNodeKind::PnexNotify {
                config: NotifyNodeConfig {
                    channel_ids: vec![uuid::Uuid::from_u128(1)],
                    template_id: uuid::Uuid::from_u128(2),
                    template_vars: vec!["trigger".into()],
                    ..Default::default()
                },
            },
        }],
    };
    let violations = validate_graph(&wired);
    let codes: Vec<&str> = violations.iter().map(|c| c.code.as_str()).collect();
    assert!(codes.contains(&"notify_trigger_conflict"), "{codes:?}");

    // Same template, trigger NOT wired: the collision is gone — only
    // the mandatory-gate violation remains (the var would fill
    // normally from its own topic).
    let unwired = FlowGraph {
        nodes: wired
            .nodes
            .into_iter()
            .map(|mut n| {
                n.inputs.clear();
                n
            })
            .collect(),
        groups: Vec::new(),
    };
    let violations = validate_graph(&unwired);
    let codes: Vec<&str> = violations.iter().map(|c| c.code.as_str()).collect();
    assert!(!codes.contains(&"notify_trigger_conflict"), "{codes:?}");
    assert!(codes.contains(&"notify_trigger_required"), "{codes:?}");
}

#[test]
fn validate_notify_anti_spam_rejects_zero() {
    let codes_of = |anti: crate::AntiSpamConfig| {
        validate_graph(&FlowGraph {
            groups: Vec::new(),
            nodes: vec![node_notify(
                "n1",
                &["d".to_string()],
                NotifyNodeConfig {
                    channel_ids: vec![uuid::Uuid::from_u128(42)],
                    template_id: uuid::Uuid::from_u128(7),
                    anti_spam: Some(anti),
                    ..Default::default()
                },
            )],
        })
    };
    let bad = codes_of(crate::AntiSpamConfig {
        max_msgs: 0,
        window_secs: 0,
    });
    assert!(
        bad.iter().any(|c| c.code == "notify_anti_spam_max"),
        "{bad:?}"
    );
    assert!(
        bad.iter().any(|c| c.code == "notify_anti_spam_window"),
        "{bad:?}"
    );
    // Valid rule: no anti-spam violation (the remaining notify_*
    // violations target other nodes absent here).
    let ok = codes_of(crate::AntiSpamConfig {
        max_msgs: 3,
        window_secs: 60,
    });
    assert!(
        ok.iter().all(|c| !c.code.starts_with("notify_anti_spam")),
        "{ok:?}"
    );
}

#[test]
fn projection_flows_json_snapshot() {
    let meta = FlowArtifactMeta {
        flow_id: 12,
        version_number: 3,
        org_id: 7,
        o2_org: "o2_7".into(),
    };
    let out = to_red_flows_json(&simple_graph(), &meta);
    assert_eq!(
        out[0],
        json!({
            "id": "pnexflow12", "type": "tab", "label": "Flow #12 v3",
            "pnex_flow_id": 12, "pnex_version": 3, "pnex_org_id": 7,
        })
    );
    // Provisioning O2 after a deploy must not change a flow that does not read it.
    let unprovisioned = FlowArtifactMeta {
        o2_org: String::new(),
        ..meta.clone()
    };
    assert_eq!(out, to_red_flows_json(&simple_graph(), &unprovisioned));
    // inject: projected interval, JSON payload encoded as a string.
    assert_eq!(out[1]["type"], "inject");
    assert_eq!(out[1]["repeat"], 1.0);
    assert_eq!(out[1]["payloadType"], "date");
    // Custom node: custom type + version traceability.
    assert_eq!(out[3]["type"], "pnex-value");
    assert_eq!(out[3]["value"], 1);
    assert_eq!(out[3]["pnex_flow_id"], 12);
    assert_eq!(out[3]["pnex_version"], 3);
    assert_eq!(out[3]["z"], "pnexflow12");
    // debug: empty wiring, captures payload by default.
    assert_eq!(out[4]["type"], "debug");
    assert_eq!(out[4]["complete"], "payload");
    // wires: n2 (port 0) → n3; n3 without output port → empty array
    // (target ids are prefixed by tab — unique within the artifact).
    assert_eq!(out[3]["wires"], json!([["pnexflow12_n3"]]));
    assert_eq!(out[4]["wires"], json!([]));
    // position carried over.
    assert_eq!(out[3]["x"], 200.0);
    assert_eq!(out[3]["name"], "query");
}

#[test]
fn projection_makes_ids_unique_across_flows() {
    // Non-regression: the editor generates short ids per flow ("n1"…),
    // so two deployed flows can carry the same ones. Before prefixing,
    // the concatenated artifact contained colliding ids and the runtime
    // rejected the WHOLE artifact ("Referenced node not found") — one flow
    // could kill all the others.
    let meta = |flow_id| FlowArtifactMeta {
        flow_id,
        version_number: 1,
        org_id: 7,
        o2_org: "o2_7".into(),
    };
    let a = to_red_flows_json(&simple_graph(), &meta(12));
    let b = to_red_flows_json(&simple_graph(), &meta(13));
    let mut ids: Vec<String> = [a, b]
        .iter()
        .flat_map(|artifact| artifact.as_array().expect("projection = tableau").clone())
        .filter_map(|e| e.get("id").and_then(|v| v.as_str()).map(str::to_string))
        .collect();
    ids.sort();
    let total = ids.len();
    ids.dedup();
    assert_eq!(
        ids.len(),
        total,
        "duplicate ids in the concatenated artifact"
    );

    // Wire targets follow the same prefix.
    let b = to_red_flows_json(&simple_graph(), &meta(13));
    assert_eq!(b[3]["wires"], json!([["pnexflow13_n3"]]));
}

fn node_device_read(id: &str, device_id: &str, pins: &[&str]) -> FlowNode {
    FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::DeviceRead {
            config: DeviceReadConfig {
                device_id: device_id.into(),
                pins: pins.iter().map(|p| (*p).into()).collect(),
                window_secs: 60.0,
            },
        },
    }
}

fn node_device_write(id: &str, device_id: &str, pins: &[&str]) -> FlowNode {
    FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::DeviceWrite {
            config: DeviceWriteConfig {
                device_id: device_id.into(),
                pins: pins.iter().map(|p| (*p).into()).collect(),
                ..Default::default()
            },
        },
    }
}

/// Device (write) driving custom-firmware commands (D146).
fn node_device_write_commands(
    id: &str,
    device_id: &str,
    pins: &[&str],
    commands: &[&str],
) -> FlowNode {
    let mut n = node_device_write(id, device_id, pins);
    if let FlowNodeKind::DeviceWrite { config } = &mut n.kind {
        config.commands = commands.iter().map(|c| (*c).into()).collect();
    }
    n
}

#[test]
fn device_write_declared_values_validate() {
    let with_values = |values: serde_json::Value| {
        let mut n = node_device_write("w1", "cam-1", &["Flash LED", "D5"]);
        if let FlowNodeKind::DeviceWrite { config } = &mut n.kind {
            config.values = serde_json::from_value(values).unwrap();
        }
        FlowGraph {
            nodes: vec![n],
            groups: Vec::new(),
        }
    };
    let g = with_values(serde_json::json!({"Flash LED": false, "D5": 40}));
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    // Out of range, text, and a pin that is not selected.
    for bad in [
        serde_json::json!({"D5": 101}),
        serde_json::json!({"D5": "on"}),
        serde_json::json!({"D9": true}),
    ] {
        let codes: Vec<String> = validate_graph(&with_values(bad.clone()))
            .iter()
            .map(|x| x.code.clone())
            .collect();
        assert_eq!(codes, vec!["device_bad_fixed_value".to_string()], "{bad}");
    }
}

#[test]
fn device_write_commands_validate() {
    // Commands only: no pin needed.
    let g = FlowGraph {
        nodes: vec![node_device_write_commands(
            "w1",
            "climate-1",
            &[],
            &["color", "power"],
        )],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));

    // Bad name, and a command named like a pin of the same node.
    let g = FlowGraph {
        nodes: vec![node_device_write_commands(
            "w1",
            "climate-1",
            &["led"],
            &["bad name", "LED"],
        )],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    assert!(
        codes.contains(&"device_bad_command".to_string()),
        "{codes:?}"
    );
    assert!(
        codes.contains(&"device_duplicate_pin".to_string()),
        "{codes:?}"
    );

    // Commands never take part in the one-write-source rule.
    let g = FlowGraph {
        nodes: vec![
            node_device_write_commands("w1", "climate-1", &[], &["color"]),
            node_device_write_commands("w2", "climate-1", &[], &["color"]),
        ],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    assert!(device_write_pin_refs_of(&g).is_empty());
}

#[test]
fn projection_device_write_commands_are_routed_anchors() {
    let meta = FlowArtifactMeta {
        flow_id: 23,
        version_number: 1,
        org_id: 7,
        o2_org: String::new(),
    };
    let mut w1 = node_device_write_commands("w1", "climate-1", &[], &["color"]);
    w1.inputs = vec![crate::FlowInputWiring {
        pin: "color".into(),
        from: "i1".into(),
        from_port: 0,
    }];
    let g = FlowGraph {
        nodes: vec![
            FlowNode {
                id: "i1".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["w1".into()],
                }],
                inputs: vec![],
                kind: FlowNodeKind::Inject {
                    config: InjectConfig::default(),
                },
            },
            w1,
        ],
        groups: Vec::new(),
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    let find = |id: &str| {
        out.iter()
            .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id))
            .unwrap_or_else(|| panic!("{id} missing"))
    };
    assert_eq!(
        find("pnexflow23_i1")["wires"][0],
        serde_json::json!(["pnexflow23_ti1p0_color"])
    );
    let tagger = find("pnexflow23_ti1p0_color");
    assert!(tagger["func"]
        .as_str()
        .unwrap()
        .contains("topic: \"color\""));
    let node = find("pnexflow23_w1");
    assert_eq!(node["commands"], serde_json::json!(["color"]));
}

#[test]
fn validate_calc_device_variable_case() {
    // Non-regression: a calc variable that differs from a device key
    // of the graph only by case is flagged (`proud_puffin_a0` vs
    // `proud_puffin_A0`) — otherwise the error only showed up at
    // runtime (calc rejected → downstream display/metric silent).
    let g = FlowGraph {
        nodes: vec![
            node_inject("n1"),
            node_device_read("d1", "proud-puffin", &["A0"]),
            FlowNode {
                id: "n3".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::Calc {
                    config: CalcConfig {
                        expression: "proud_puffin_a0".into(),
                    },
                },
            },
        ],
        groups: Vec::new(),
    };
    let violations = validate_graph(&g);
    assert!(
        violations.iter().any(|x| x.code == "calc_case_mismatch"),
        "{violations:?}"
    );

    // Correct case (constants and other identifiers unaffected): green.
    let g = FlowGraph {
        nodes: vec![
            node_inject("n1"),
            node_device_read("d1", "proud-puffin", &["A0"]),
            FlowNode {
                id: "n3".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::Calc {
                    config: CalcConfig {
                        expression: "proud_puffin_A0 * pi".into(),
                    },
                },
            },
        ],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
}

#[test]
fn validate_coolprop_node() {
    // Empty config → the expected codes.
    let mut g = FlowGraph {
        nodes: vec![FlowNode {
            id: "cp1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::CoolProp {
                config: CoolPropConfig::default(),
            },
        }],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    for expected in [
        "coolprop_fluid_missing",
        "coolprop_input_missing",
        "coolprop_outputs_missing",
    ] {
        assert!(codes.contains(&expected.to_string()), "{codes:?}");
    }

    // Full config + trigger → green.
    g.nodes = vec![
        node_inject("n1"),
        FlowNode {
            id: "cp1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::CoolProp {
                config: CoolPropConfig {
                    fluid_spec: "Water".into(),
                    input1: "T".into(),
                    input2: "P".into(),
                    v1_key: "t".into(),
                    v2_key: "p".into(),
                    outputs: vec!["Dmolar".into(), "Hmolar".into()],
                    include_phase: true,
                    ..Default::default()
                },
            },
        },
    ];
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));

    // Projection : type + config + stamps.
    let meta = FlowArtifactMeta {
        flow_id: 7,
        version_number: 2,
        org_id: 42,
        o2_org: "o2-x".into(),
    };
    let red = to_red_flows_json(&g, &meta);
    let entry = red[3].as_object().unwrap();
    assert_eq!(entry["type"], "pnex-coolprop");
    assert_eq!(entry["fluid_spec"], "Water");
    assert_eq!(entry["pnex_flow_id"], 7);
}

fn coolprop_units_config() -> CoolPropConfig {
    CoolPropConfig {
        fluid_spec: "R32[0.5]&R125[0.5]".into(),
        fluid_label: "R410A-site".into(),
        input1: "T".into(),
        input2: "P".into(),
        v1_key: "in1".into(),
        v2_key: "in2".into(),
        unit1: "degC".into(),
        unit2: "barg".into(),
        outputs: vec!["Hmass".into(), "superheat".into()],
        output_units: [("Hmass".to_string(), "kJ/kg".to_string())].into(),
        include_phase: true,
    }
}

#[test]
fn coolprop_units_are_checked_against_the_quantity() {
    let mut config = coolprop_units_config();
    let node = |config: CoolPropConfig| FlowGraph {
        nodes: vec![
            node_inject("n1"),
            FlowNode {
                id: "cp1".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::CoolProp { config },
            },
        ],
        groups: Vec::new(),
    };
    assert!(validate_graph(&node(config.clone())).is_empty());

    // A pressure unit on a temperature input is rejected.
    config.unit1 = "barg".into();
    config
        .output_units
        .insert("superheat".into(), "kJ/kg".into());
    let codes: Vec<String> = validate_graph(&node(config.clone()))
        .iter()
        .map(|x| x.code.clone())
        .collect();
    assert_eq!(
        codes,
        ["coolprop_unit_invalid", "coolprop_unit_invalid"],
        "{codes:?}"
    );

    // Same quantity twice / same key twice.
    let mut config = coolprop_units_config();
    config.input2 = "T".into();
    config.unit2 = "degC".into();
    config.v2_key = "in1".into();
    let codes: Vec<String> = validate_graph(&node(config))
        .iter()
        .map(|x| x.code.clone())
        .collect();
    assert!(
        codes.contains(&"coolprop_inputs_identical".to_string()),
        "{codes:?}"
    );
    assert!(
        codes.contains(&"coolprop_input_keys_identical".to_string()),
        "{codes:?}"
    );
}

#[test]
fn coolprop_projection_pads_ports_and_routes_named_inputs() {
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![
            FlowNode {
                id: "n1".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["cp1".into()],
                }],
                ..node_inject("n1")
            },
            FlowNode {
                id: "cp1".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![FlowInputWiring {
                    pin: "in2".into(),
                    from: "n1".into(),
                    from_port: 0,
                }],
                kind: FlowNodeKind::CoolProp {
                    config: coolprop_units_config(),
                },
            },
        ],
    };
    let meta = FlowArtifactMeta {
        flow_id: 7,
        version_number: 2,
        org_id: 42,
        o2_org: "o2-x".into(),
    };
    let red = to_red_flows_json(&g, &meta);
    let entries = red.as_array().unwrap();
    let cp = entries
        .iter()
        .find(|e| e["type"] == "pnex-coolprop")
        .unwrap();
    // all + 2 outputs + phase.
    assert_eq!(cp["wires"].as_array().unwrap().len(), 4, "{cp}");
    assert_eq!(cp["unit2"], "barg");
    assert_eq!(cp["output_units"]["Hmass"], "kJ/kg");
    // The inject wire goes through a tagger stamping `topic = in2`.
    let tagger = entries
        .iter()
        .find(|e| e["type"] == "function" && e["func"].as_str().is_some_and(|f| f.contains("in2")))
        .unwrap_or_else(|| panic!("no tagger in {red}"));
    assert!(tagger["wires"][0][0].as_str().unwrap().ends_with("_cp1"));
}

#[test]
fn validate_device_read_write() {
    // Read: empty pins → device_no_pins.
    let g = FlowGraph {
        nodes: vec![node_device_read("d1", "fuzzy-zebra", &[])],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    assert!(codes.contains(&"device_no_pins".to_string()), "{codes:?}");

    // Read: complete + trigger → green.
    let g = FlowGraph {
        nodes: vec![
            node_inject("n1"),
            node_device_read("d1", "fuzzy-zebra", &["D1", "A0"]),
        ],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));

    // Read: invalid slug + empty pin + duplicate pin + window out of bounds.
    let g = FlowGraph {
        nodes: vec![FlowNode {
            id: "d1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::DeviceRead {
                config: DeviceReadConfig {
                    device_id: "deux mots".into(),
                    pins: vec!["D1".into(), "  ".into(), "d1".into()],
                    window_secs: 0.5,
                },
            },
        }],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    for code in [
        "device_bad_slug",
        "device_bad_pin",
        "device_duplicate_pin",
        "device_window_range",
    ] {
        assert!(codes.contains(&code.to_string()), "{codes:?}");
    }

    // Write: empty pins → device_no_pins; complete → green.
    let g = FlowGraph {
        nodes: vec![node_device_write("w1", "fuzzy-zebra", &[])],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    assert!(codes.contains(&"device_no_pins".to_string()), "{codes:?}");

    let g = FlowGraph {
        nodes: vec![node_device_write("w1", "fuzzy-zebra", &["relais_1"])],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
}

#[test]
fn write_pin_conflicts_with_regulation_card() {
    // A device-write and a control card on the same (device, pin)
    // would fight over the output — same uniqueness as between cards.
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![
            node_device_write("w1", "fuzzy-zebra", &["relais_1"]),
            FlowNode {
                id: "r1".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::RegTtHeat {
                    config: RegTtConfig {
                        device_id: "fuzzy-zebra".into(),
                        sensor_pin: "sonde".into(),
                        actuator_pin: "Relais_1".into(),
                        ..RegTtConfig::default()
                    },
                },
            },
        ],
    };
    let violations = validate_graph(&g);
    assert!(
        violations.iter().any(|x| x.code == "reg_actuator_conflict"),
        "{violations:?}"
    );
}

#[test]
fn device_pin_refs_of_walks_both_kinds() {
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![
            node_device_read("d1", "fuzzy-zebra", &["D1", "A0"]),
            node_device_write("w1", "fuzzy-zebra", &["Relais_1"]),
            node_device_read("d2", "autre-device", &["D1"]),
            FlowNode {
                id: "r1".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::RegTtHeat {
                    config: RegTtConfig {
                        device_id: "fuzzy-zebra".into(),
                        sensor_pin: "Sonde".into(),
                        actuator_pin: "relais_1".into(),
                        ..RegTtConfig::default()
                    },
                },
            },
        ],
    };
    let mut refs = device_pin_refs_of(&g, "fuzzy-zebra");
    refs.sort_by(|a, b| {
        format!("{:?}", a.usage)
            .cmp(&format!("{:?}", b.usage))
            .then(a.pin.cmp(&b.pin))
    });
    assert_eq!(refs.len(), 5, "{refs:?}");
    assert!(refs
        .iter()
        .all(|r| matches!(r.pin.as_str(), "d1" | "a0" | "relais_1" | "sonde")));
    assert!(refs
        .iter()
        .any(|r| r.node_id == "d1" && r.pin == "d1" && r.usage == DevicePinUsage::Read));
    assert!(refs
        .iter()
        .any(|r| r.node_id == "w1" && r.pin == "relais_1" && r.usage == DevicePinUsage::Write));
    assert!(refs
        .iter()
        .any(|r| r.node_id == "r1" && r.pin == "sonde" && r.usage == DevicePinUsage::Read));
    // The card's actuator pin is a write claim: flipping its mode must
    // hit the same 409/stop guard as a device-write pin.
    assert!(refs
        .iter()
        .any(|r| r.node_id == "r1" && r.pin == "relais_1" && r.usage == DevicePinUsage::Write));
}

#[test]
fn device_write_pin_refs_of_collects_write_sources() {
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![
            node_device_write("w1", "fuzzy-zebra", &["Relais_1"]),
            node_device_read("d1", "fuzzy-zebra", &["D1", "A0"]),
            FlowNode {
                id: "r1".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::RegTtHeat {
                    config: RegTtConfig {
                        device_id: "fuzzy-zebra".into(),
                        sensor_pin: "Sonde".into(),
                        actuator_pin: "Relais_1".into(),
                        ..RegTtConfig::default()
                    },
                },
            },
            node_device_write("w2", "autre-device", &["D1"]),
        ],
    };
    let mut refs = device_write_pin_refs_of(&g);
    refs.sort_by(|a, b| {
        a.node_id
            .cmp(&b.node_id)
            .then(a.device_id.cmp(&b.device_id))
    });
    // Reads are not claims; both writers of (fuzzy-zebra, relais_1) are.
    assert_eq!(refs.len(), 3, "{refs:?}");
    assert_eq!(refs[0].node_id, "r1");
    assert_eq!(refs[0].device_id, "fuzzy-zebra");
    assert_eq!(refs[0].pin, "relais_1");
    assert_eq!(refs[1].node_id, "w1");
    assert_eq!(refs[1].device_id, "fuzzy-zebra");
    assert_eq!(refs[1].pin, "relais_1");
    assert_eq!(refs[2].node_id, "w2");
    assert_eq!(refs[2].device_id, "autre-device");
    assert_eq!(refs[2].pin, "d1");
}

#[test]
fn calc_and_metric_valid() {
    // Calc: invalid expression rejected, variables tolerated.
    let g = FlowGraph {
        nodes: vec![FlowNode {
            id: "c1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::Calc {
                config: CalcConfig {
                    expression: "foo(a) + ".into(),
                },
            },
        }],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    assert!(
        codes.contains(&"calc_bad_expression".to_string()),
        "{codes:?}"
    );

    let g = FlowGraph {
        nodes: vec![FlowNode {
            id: "c1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::Calc {
                config: CalcConfig {
                    expression: "a + b".into(),
                },
            },
        }],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty());

    // Metric: name required.
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![FlowNode {
            id: "m1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::Metric {
                config: MetricConfig {
                    metric_name: "  ".into(),
                    ..Default::default()
                },
            },
        }],
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    assert!(
        codes.contains(&"metric_name_missing".to_string()),
        "{codes:?}"
    );
}

#[test]
fn projection_phase6_nodes_stamped() {
    let g = FlowGraph {
        groups: Vec::new(),
        nodes: vec![
            node_device_read("d1", "fuzzy-zebra", &["D1"]),
            FlowNode {
                id: "c1".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::Calc {
                    config: CalcConfig {
                        expression: "a * 2".into(),
                    },
                },
            },
            FlowNode {
                id: "m1".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::Metric {
                    config: MetricConfig {
                        metric_name: "moyenne".into(),
                        ..Default::default()
                    },
                },
            },
        ],
    };
    let out = to_red_flows_json(
        &g,
        &FlowArtifactMeta {
            flow_id: 9,
            version_number: 2,
            org_id: 4,
            o2_org: "o2_4".into(),
        },
    );
    assert_eq!(out[0]["pnex_org_id"], 4);
    assert_eq!(out[1]["type"], "pnex-device-read");
    assert_eq!(out[1]["pnex_flow_id"], 9);
    assert_eq!(out[1]["pnex_version"], 2);
    assert_eq!(out[1]["pnex_org_id"], 4);
    assert_eq!(out[1]["window_secs"], 60.0);
    assert_eq!(out[1]["device_id"], "fuzzy-zebra");
    assert_eq!(out[1]["pins"], json!(["D1"]));
    // One port per pin + the "all" port: wires padded to n+1.
    assert_eq!(out[1]["wires"].as_array().unwrap().len(), 2);
    assert_eq!(out[2]["type"], "pnex-calc");
    assert_eq!(out[2]["expression"], "a * 2");
    assert_eq!(out[3]["type"], "pnex-metric");
    assert_eq!(out[3]["metric_name"], "moyenne");
    assert_eq!(out[3]["pnex_org_id"], 4);
}

#[test]
fn display_without_config_is_valid() {
    // The probe has no user config: default → green graph.
    let g = FlowGraph {
        nodes: vec![node_inject("n1"), node_display("n2", &[])],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    // Minimal form (config absent) accepted by the deserializer.
    let g: FlowGraph = serde_json::from_str(r#"{"nodes":[{"id":"n1","kind":"display"}]}"#).unwrap();
    assert!(matches!(g.nodes[0].kind, FlowNodeKind::Display { .. }));
}

#[test]
fn projection_display_node_stamped() {
    let g = FlowGraph {
        nodes: vec![
            node_inject("n1"),
            node_display("n3", &["n4".into()]),
            FlowNode {
                id: "n4".into(),
                name: None,
                position: None,
                outputs: vec![],
                inputs: vec![],
                kind: FlowNodeKind::Debug {
                    config: DebugConfig::default(),
                },
            },
        ],
        groups: Vec::new(),
    };
    let out = to_red_flows_json(
        &g,
        &FlowArtifactMeta {
            flow_id: 12,
            version_number: 3,
            org_id: 7,
            o2_org: "o2_7".into(),
        },
    );
    assert_eq!(out[0]["id"], "pnexflow12");
    assert_eq!(out[3]["type"], "pnex-display");
    // The raw canvas id is the panel/badge attachment key.
    assert_eq!(out[3]["pnex_node_id"], "n3");
    assert_eq!(out[3]["pnex_flow_id"], 12);
    assert_eq!(out[3]["pnex_version"], 3);
    assert_eq!(out[3]["pnex_org_id"], 7);
    assert_eq!(out[3]["z"], "pnexflow12");
    assert_eq!(out[3]["wires"], json!([["pnexflow12_n4"]]));
    // The builtin debug stays a builtin node (no custom stamp required).
    assert_eq!(out[4]["type"], "debug");
}

#[test]
fn projection_debug_tosidebar_always_true() {
    // Panel safeguard: without `tosidebar`, the builtin debug node never
    // publishes on the channel — the editor depends on it.
    let g = FlowGraph {
        nodes: vec![FlowNode {
            id: "n2".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::Debug {
                config: DebugConfig::default(),
            },
        }],
        groups: Vec::new(),
    };
    let out = to_red_flows_json(
        &g,
        &FlowArtifactMeta {
            flow_id: 1,
            version_number: 1,
            org_id: 1,
            o2_org: "o2_1".into(),
        },
    );
    assert_eq!(out[1]["tosidebar"], true);
    assert_eq!(out[1]["active"], true);
}

#[test]
fn payload_contracts_phase6() {
    // Device output / calc input: numeric object, bool → 1/0.
    let payload = json!({"cap_1_D1": 21.5, "cap_2_D0": true});
    let map = numeric_map_from_payload(Some(&payload), "calc").unwrap();
    assert_eq!(map["cap_1_D1"], 21.5);
    assert_eq!(map["cap_2_D0"], 1.0);
    // Non-object → typed rejection.
    assert_eq!(
        numeric_map_from_payload(Some(&json!(42)), "calc")
            .unwrap_err()
            .code,
        "calc_input_contract"
    );
    assert_eq!(
        numeric_map_from_payload(None, "calc").unwrap_err().code,
        "calc_input_contract"
    );
    // Non-numeric keys are skipped (vision output wired straight into calc).
    let rich = json!({"count": 2, "labels": ["person"], "best": {"score": 0.9}, "k": "text"});
    let map = numeric_map_from_payload(Some(&rich), "calc").unwrap();
    assert_eq!(map.len(), 1);
    assert_eq!(map["count"], 2.0);
    // Metric input: number, bool, otherwise rejection.
    assert_eq!(metric_value_from_payload(Some(&json!(21.5))).unwrap(), 21.5);
    assert_eq!(metric_value_from_payload(Some(&json!(true))).unwrap(), 1.0);
    assert_eq!(
        metric_value_from_payload(Some(&json!({"a": 1})))
            .unwrap_err()
            .code,
        "metric_input_contract"
    );
}

#[test]
fn raw_red_kind_is_refused() {
    // SEC-1 / SEC-2: the raw Node-RED escape hatch is gone, so a user graph
    // can name neither a host-effect builtin nor a forged PNeX node.
    let raw =
        r#"{"nodes":[{"id":"r1","kind":"red","type_name":"exec","config":{"pnex_org_id":99}}]}"#;
    let err = serde_json::from_str::<FlowGraph>(raw).unwrap_err();
    assert!(err.to_string().contains("unknown node kind"), "{err}");
}

#[test]
fn dto_create_flow_deserialise() {
    let json = r#"{
        "name": "t",
        "device_id": 3,
        "author": "alice",
        "graph": {"nodes":[{"id":"n1","kind":"inject","config":{"repeat_secs":5.0}}]}
    }"#;
    let c: CreateFlow = serde_json::from_str(json).unwrap();
    assert_eq!(c.name, "t");
    assert_eq!(c.device_id, Some(3));
    assert_eq!(validate_graph(&c.graph).len(), 0);

    // Optimistic concurrency: UpdateFlow carries the expected version.
    let u: UpdateFlow =
        serde_json::from_str(r#"{"expected_version_number": 2, "graph": {"nodes": []}}"#).unwrap();
    assert_eq!(u.expected_version_number, 2);
}

fn node_reg_tt(id: &str, kind_heat: bool, patch: impl FnOnce(&mut RegTtConfig)) -> FlowNode {
    let mut config = RegTtConfig {
        device_id: "serre-1".into(),
        sensor_pin: "A0".into(),
        actuator_pin: "D1".into(),
        setpoint: 19.0,
        deadband: 0.5,
        ..Default::default()
    };
    patch(&mut config);
    FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: if kind_heat {
            FlowNodeKind::RegTtHeat { config }
        } else {
            FlowNodeKind::RegTtCool { config }
        },
    }
}

fn node_reg_pid(id: &str, patch: impl FnOnce(&mut RegPidConfig)) -> FlowNode {
    let mut config = RegPidConfig {
        device_id: "serre-1".into(),
        sensor_pin: "A0".into(),
        actuator_pin: "D1".into(),
        setpoint: 19.0,
        kp: 2.0,
        ki: 0.1,
        kd: 0.5,
        ..Default::default()
    };
    patch(&mut config);
    FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind: FlowNodeKind::RegPid { config },
    }
}

#[test]
fn reg_configs_serde_roundtrip_and_defaults() {
    // Minimal form: secondary fields carry their defaults.
    let g: FlowGraph = serde_json::from_str(
        r#"{"nodes":[{"id":"r1","kind":"reg_tt_heat","config":{"device_id":"d1","sensor_pin":"A0","actuator_pin":"D1","setpoint":19.0,"deadband":0.5}}]}"#,
    )
    .unwrap();
    assert!(
        matches!(&g.nodes[0].kind, FlowNodeKind::RegTtHeat { config }
        if config.min_on_secs == 5 && config.min_off_secs == 5
            && config.sample_ms == 5_000 && config.data_timeout_secs == 30
            && config.safe_state == SafeState::Low)
    );
    let json = serde_json::to_string(&g).unwrap();
    let back: FlowGraph = serde_json::from_str(&json).unwrap();
    assert_eq!(back, g);

    // PID + unified extraction (the 3 kinds) + kind_str.
    let g = FlowGraph {
        nodes: vec![
            node_reg_tt("r1", true, |_| {}),
            node_reg_tt("r2", false, |_| {}),
            node_reg_pid("r3", |_| {}),
        ],
        groups: Vec::new(),
    };
    let extracted = regulator_configs_of(&g);
    assert_eq!(extracted.len(), 3);
    assert_eq!(extracted[0].0, "r1");
    assert_eq!(extracted[0].1.kind_str(), "tt_heat");
    assert_eq!(extracted[1].1.kind_str(), "tt_cool");
    assert_eq!(extracted[2].1.kind_str(), "pid");
    assert_eq!(extracted[2].1.device_id(), "serre-1");
    assert_eq!(extracted[2].1.sensor_pin(), "A0");
    assert_eq!(extracted[2].1.actuator_pin(), "D1");
    assert_eq!(extracted[2].1.setpoint(), 19.0);
    assert_eq!(extracted[2].1.safe_state(), SafeState::Low);
}

#[test]
fn validate_reg_rejects_invalid_configs() {
    // Incomplete binding + equal pins.
    let g = FlowGraph {
        nodes: vec![node_reg_tt("r1", true, |c| {
            c.device_id = "deux mots".into();
            c.sensor_pin = "D1".into();
            c.actuator_pin = "d1".into();
        })],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    for code in ["reg_bad_device", "reg_pins_equal"] {
        assert!(codes.contains(&code.to_string()), "{codes:?}");
    }

    // Sensor pin missing.
    let g = FlowGraph {
        nodes: vec![node_reg_tt("r1", false, |c| c.sensor_pin = "  ".into())],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    assert!(codes.contains(&"reg_pin_missing".to_string()), "{codes:?}");

    // Zero deadband + sample too short + inconsistent timeout.
    let g = FlowGraph {
        nodes: vec![node_reg_tt("r1", true, |c| {
            c.deadband = 0.0;
            c.sample_ms = 100;
            c.data_timeout_secs = 3_600_000;
        })],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    for code in [
        "reg_deadband_range",
        "reg_sample_range",
        "reg_data_timeout_range",
    ] {
        assert!(codes.contains(&code.to_string()), "{codes:?}");
    }

    // PID: negative gain + NaN + cycle out of bounds.
    let g = FlowGraph {
        nodes: vec![node_reg_pid("r1", |c| {
            c.kp = -1.0;
            c.kd = f64::NAN;
            c.cycle_time_secs = 61;
        })],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    for code in ["reg_pid_gain_range", "reg_cycle_time_range"] {
        assert!(codes.contains(&code.to_string()), "{codes:?}");
    }

    // Valid configs (heat, cool, pid) → green, distinct outputs.
    let g = FlowGraph {
        nodes: vec![
            node_reg_tt("r1", true, |_| {}),
            node_reg_tt("r2", false, |c| c.actuator_pin = "D2".into()),
            node_reg_pid("r3", |c| c.actuator_pin = "D3".into()),
            node_inject("n1"),
        ],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
}

#[test]
fn validate_reg_actuator_unique_across_graph() {
    // Two cards on the same output → conflict (even via 2 devices with
    // different labels? no — same device, same pin).
    let g = FlowGraph {
        nodes: vec![
            node_reg_tt("r1", true, |_| {}),
            node_reg_tt("r2", false, |_| {}),
        ],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    assert!(
        codes.contains(&"reg_actuator_conflict".to_string()),
        "{codes:?}"
    );

    // Different outputs → no conflict.
    let g = FlowGraph {
        nodes: vec![
            node_reg_tt("r1", true, |_| {}),
            node_reg_tt("r2", false, |c| c.actuator_pin = "D2".into()),
        ],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));

    // Label case is normalized for detection.
    let g = FlowGraph {
        nodes: vec![
            node_reg_tt("r1", true, |_| {}),
            node_reg_pid("r2", |c| c.actuator_pin = "d1".into()),
        ],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&g).iter().map(|x| x.code.clone()).collect();
    assert!(
        codes.contains(&"reg_actuator_conflict".to_string()),
        "{codes:?}"
    );
}

#[test]
fn projection_reg_stamped() {
    let g = FlowGraph {
        nodes: vec![
            node_reg_tt("r1", true, |_| {}),
            node_reg_tt("r2", false, |c| c.actuator_pin = "D2".into()),
            node_reg_pid("r3", |c| c.actuator_pin = "D3".into()),
        ],
        groups: Vec::new(),
    };
    let out = to_red_flows_json(
        &g,
        &FlowArtifactMeta {
            flow_id: 21,
            version_number: 4,
            org_id: 7,
            o2_org: String::new(),
        },
    );
    // TT heating: custom type + binding + parameters + stamps.
    assert_eq!(out[1]["type"], "pnex-reg-tt-heat");
    assert_eq!(out[1]["device_id"], "serre-1");
    assert_eq!(out[1]["sensor_pin"], "A0");
    assert_eq!(out[1]["actuator_pin"], "D1");
    assert_eq!(out[1]["setpoint"], 19.0);
    assert_eq!(out[1]["deadband"], 0.5);
    assert_eq!(out[1]["min_on_secs"], 5);
    assert_eq!(out[1]["safe_state"], "low");
    assert_eq!(out[1]["pnex_node_id"], "r1");
    assert_eq!(out[1]["pnex_flow_id"], 21);
    assert_eq!(out[1]["pnex_version"], 4);
    assert_eq!(out[1]["pnex_org_id"], 7);
    assert_eq!(out[1]["z"], "pnexflow21");
    // Cooling: distinct type, same config.
    assert_eq!(out[2]["type"], "pnex-reg-tt-cool");
    assert_eq!(out[2]["actuator_pin"], "D2");
    assert_eq!(out[2]["deadband"], 0.5);
    // PID : gains + cycle.
    assert_eq!(out[3]["type"], "pnex-reg-pid");
    assert_eq!(out[3]["actuator_pin"], "D3");
    assert_eq!(out[3]["kp"], 2.0);
    assert_eq!(out[3]["ki"], 0.1);
    assert_eq!(out[3]["kd"], 0.5);
    assert_eq!(out[3]["cycle_time_secs"], 10);
}

// ────────────────── Function nodes ("Functions" registry) ──────────────────

use crate::functions::{FunctionInput, FunctionOutput, FunctionSnapshot, FunctionType};

fn fn_config_test() -> FunctionNodeConfig {
    FunctionNodeConfig {
        function_id: 9,
        function_name: "chauffage".into(),
        version_number: 2,
        language: FunctionLanguage::Js,
        inputs: vec![FunctionInput {
            name: "t".into(),
            ty: FunctionType::Number,
            default: None,
            desc: None,
        }],
        outputs: vec![
            FunctionOutput {
                name: "heating".into(),
                ty: FunctionType::Number,
                desc: None,
            },
            FunctionOutput {
                name: "alarm".into(),
                ty: FunctionType::Bool,
                desc: None,
            },
        ],
    }
}

fn fn_snapshot_test(lang: FunctionLanguage) -> FunctionSnapshot {
    FunctionSnapshot {
        function_id: 9,
        version_number: 2,
        language: lang,
        code: match lang {
            FunctionLanguage::Js => "function handle(inputs, msg) { return inputs.t; }".into(),
            FunctionLanguage::Starlark => "def handle(inputs, msg):".into(),
        },
        inputs: vec![FunctionInput {
            name: "t".into(),
            ty: FunctionType::Number,
            default: None,
            desc: None,
        }],
        outputs: vec![
            FunctionOutput {
                name: "heating".into(),
                ty: FunctionType::Number,
                desc: None,
            },
            FunctionOutput {
                name: "alarm".into(),
                ty: FunctionType::Bool,
                desc: None,
            },
        ],
    }
}

fn fn_graph() -> FlowGraph {
    FlowGraph {
        nodes: vec![FlowNode {
            id: "f1".into(),
            name: None,
            position: None,
            outputs: vec![FlowWiring {
                port: 0,
                targets: vec!["d1".into()],
            }],
            inputs: vec![],
            kind: FlowNodeKind::PnexFunction {
                config: fn_config_test(),
            },
        }],
        groups: Vec::new(),
    }
}

#[test]
fn projection_js_function_vendor_node() {
    let meta = FlowArtifactMeta {
        flow_id: 21,
        version_number: 4,
        org_id: 7,
        o2_org: String::new(),
    };
    let mut fns = FunctionResolver::new();
    fns.insert((9, 2), fn_snapshot_test(FunctionLanguage::Js));
    let entries = to_red_flows_json_with(&fn_graph(), &meta, &fns);
    let out = entries.as_array().unwrap();
    let node = out
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("function"))
        .expect("vendor function node missing");
    assert_eq!(node["outputs"], 2);
    let func = node["func"].as_str().expect("textual func");
    assert!(
        func.contains("function handle(inputs, msg)"),
        "code user inline"
    );
    assert!(func.contains("__pnex_inputs"), "generated inputs object");
    assert!(func.contains("__pnex_get"), "embedded helpers");
    assert_eq!(node["pnex_function_id"], 9);
    assert_eq!(node["pnex_function_version"], 2);
    assert_eq!(node["pnex_node_id"], "f1");
    // Two declared ports, only one wired → wires padded to 2.
    let wires = node["wires"].as_array().unwrap();
    assert_eq!(wires.len(), 2, "wires padded to the port count");
    assert_eq!(wires[0], serde_json::json!(["pnexflow21_d1"]));
    assert_eq!(wires[1], serde_json::json!([]));
}

#[test]
fn projection_starlark_function() {
    let meta = FlowArtifactMeta {
        flow_id: 21,
        version_number: 4,
        org_id: 7,
        o2_org: String::new(),
    };
    let mut fns = FunctionResolver::new();
    fns.insert((9, 2), fn_snapshot_test(FunctionLanguage::Starlark));
    let entries = to_red_flows_json_with(&fn_graph(), &meta, &fns);
    let out = entries.as_array().unwrap();
    let node = out
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("pnex-starlark"))
        .expect("pnex-starlark node missing");
    assert_eq!(node["code"], "def handle(inputs, msg):");
    // D497: the node gets its ports from the version, never from the code.
    assert_eq!(node["outputs"].as_array().map(Vec::len), Some(2));
    assert_eq!(node["pnex_function_id"], 9);
    assert_eq!(node["pnex_function_version"], 2);
}

#[test]
fn projection_missing_function_comment_noop() {
    let meta = FlowArtifactMeta {
        flow_id: 21,
        version_number: 4,
        org_id: 7,
        o2_org: String::new(),
    };
    let entries = to_red_flows_json_with(&fn_graph(), &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    let node = out
        .iter()
        .find(|e| e.get("type") == Some(&serde_json::json!("comment")))
        .expect("comment entry missing");
    assert!(
        node["name"]
            .as_str()
            .unwrap()
            .contains("function not found"),
        "comment name"
    );
}

#[test]
fn projection_function_tagger_on_input_anchor() {
    let meta = FlowArtifactMeta {
        flow_id: 21,
        version_number: 4,
        org_id: 7,
        o2_org: String::new(),
    };
    // inject i1 → function f1, wire annotated on the declared input "t":
    // the projection must insert a tagger (topic = "t") between the two.
    let g = FlowGraph {
        nodes: vec![
            FlowNode {
                id: "i1".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["f1".into()],
                }],
                inputs: vec![],
                kind: FlowNodeKind::Inject {
                    config: InjectConfig::default(),
                },
            },
            FlowNode {
                id: "f1".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["d1".into()],
                }],
                inputs: vec![crate::FlowInputWiring {
                    pin: "t".into(),
                    from: "i1".into(),
                    from_port: 0,
                }],
                kind: FlowNodeKind::PnexFunction {
                    config: fn_config_test(),
                },
            },
        ],
        groups: Vec::new(),
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    // The inject wire targets the tagger, no longer the function node.
    let tagger_id = "pnexflow21_ti1p0_t";
    let inject = out
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("inject"))
        .expect("inject absent");
    assert_eq!(
        inject["wires"][0],
        serde_json::json!([tagger_id]),
        "inject → tagger"
    );
    // The tagger stamps the topic and points back to the function.
    let tagger = out
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(tagger_id))
        .expect("tagger absent");
    assert_eq!(tagger["type"], serde_json::json!("function"));
    assert!(
        tagger["func"].as_str().unwrap().contains("topic: \"t\""),
        "topic stamped with the input name"
    );
    assert_eq!(tagger["wires"][0], serde_json::json!(["pnexflow21_f1"]));
    assert_eq!(tagger["pnex_node_id"], "f1");
    // The f1 → d1 wire (output, no annotation) stays direct.
    let fnode = out
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some("pnexflow21_f1"))
        .expect("function node missing");
    assert_eq!(fnode["wires"][0], serde_json::json!(["pnexflow21_d1"]));
}

#[test]
fn projection_device_write_tagger_on_wired_input_anchor() {
    let meta = FlowArtifactMeta {
        flow_id: 22,
        version_number: 1,
        org_id: 7,
        o2_org: String::new(),
    };
    // Mirrors the real shape: wires drawn on a device-write's named
    // input anchors (G13/G14 declared in config.pins) must get topic
    // taggers at deploy, exactly like function declared inputs. A wire
    // annotated with an undeclared pin ("G99") must stay direct.
    let mut w1 = node_device_write("w1", "dev-a", &["G13", "G14"]);
    w1.inputs = vec![
        crate::FlowInputWiring {
            pin: "G13".into(),
            from: "i1".into(),
            from_port: 0,
        },
        crate::FlowInputWiring {
            pin: "G14".into(),
            from: "i2".into(),
            from_port: 0,
        },
        crate::FlowInputWiring {
            pin: "G99".into(),
            from: "i3".into(),
            from_port: 0,
        },
    ];
    let g = FlowGraph {
        nodes: vec![
            FlowNode {
                id: "i1".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["w1".into()],
                }],
                inputs: vec![],
                kind: FlowNodeKind::Inject {
                    config: InjectConfig::default(),
                },
            },
            FlowNode {
                id: "i2".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["w1".into()],
                }],
                inputs: vec![],
                kind: FlowNodeKind::Inject {
                    config: InjectConfig::default(),
                },
            },
            FlowNode {
                id: "i3".into(),
                name: None,
                position: None,
                outputs: vec![FlowWiring {
                    port: 0,
                    targets: vec!["w1".into()],
                }],
                inputs: vec![],
                kind: FlowNodeKind::Inject {
                    config: InjectConfig::default(),
                },
            },
            w1,
        ],
        groups: Vec::new(),
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    // Sources of declared pins are retargeted to their taggers.
    for (src, tagger_id) in [
        ("pnexflow22_i1", "pnexflow22_ti1p0_G13"),
        ("pnexflow22_i2", "pnexflow22_ti2p0_G14"),
    ] {
        let node = out
            .iter()
            .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(src))
            .expect("source node missing");
        assert_eq!(
            node["wires"][0],
            serde_json::json!([tagger_id]),
            "wire of {src} must be retargeted to the tagger"
        );
    }
    // Tagger stamps the pin name as topic and re-wires into the
    // device-write node.
    for (tagger_id, topic) in [
        ("pnexflow22_ti1p0_G13", "G13"),
        ("pnexflow22_ti2p0_G14", "G14"),
    ] {
        let tagger = out
            .iter()
            .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(tagger_id))
            .expect("tagger missing");
        assert_eq!(tagger["type"], serde_json::json!("function"));
        assert!(
            tagger["func"]
                .as_str()
                .unwrap()
                .contains(&format!("topic: \"{topic}\"")),
            "topic must be stamped with the pin name"
        );
        assert_eq!(tagger["wires"][0], serde_json::json!(["pnexflow22_w1"]));
        assert_eq!(tagger["pnex_node_id"], "w1");
    }
    // Undeclared pin: the wire stays direct (no tagger, no routing).
    let i3 = out
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some("pnexflow22_i3"))
        .expect("i3 missing");
    assert_eq!(
        i3["wires"][0],
        serde_json::json!(["pnexflow22_w1"]),
        "undeclared pin must not be routed"
    );
    assert!(
        !out.iter()
            .any(|e| e.get("id").and_then(|v| v.as_str()) == Some("pnexflow22_ti3p0_G99")),
        "no tagger for an undeclared pin"
    );
    // The device-write artifact entry itself is unchanged.
    let wnode = out
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some("pnexflow22_w1"))
        .expect("device-write node missing");
    assert_eq!(wnode["type"], serde_json::json!("pnex-device-write"));
    assert_eq!(wnode["device_id"], serde_json::json!("dev-a"));
    assert_eq!(wnode["pins"], serde_json::json!(["G13", "G14"]));
    // No declared value: the runtime gets an empty map.
    assert_eq!(wnode["values"], serde_json::json!({}));
    // Both output ports padded (passthrough + device name), even unwired.
    assert_eq!(wnode["wires"], serde_json::json!([[], []]));
}

#[test]
fn projection_json_split_function_node() {
    let meta = FlowArtifactMeta {
        flow_id: 21,
        version_number: 4,
        org_id: 7,
        o2_org: String::new(),
    };
    let g = FlowGraph {
        nodes: vec![FlowNode {
            id: "s1".into(),
            name: None,
            position: None,
            outputs: vec![FlowWiring {
                port: 0,
                targets: vec!["m1".into()],
            }],
            inputs: vec![],
            kind: FlowNodeKind::JsonSplit {
                config: JsonSplitConfig::default(),
            },
        }],
        groups: Vec::new(),
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    let node = out
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("function"))
        .expect("vendor function node missing");
    assert_eq!(node["outputs"], 1);
    let func = node["func"].as_str().expect("textual func");
    assert!(
        func.contains("Object.keys(p).map"),
        "fan-out per key (object)"
    );
    assert!(func.contains("Array.isArray(p)"), "array branch");
    assert_eq!(node["pnex_node_id"], "s1");
    assert_eq!(node["pnex_flow_id"], 21);
    assert_eq!(node["pnex_version"], 4);
    assert_eq!(node["pnex_org_id"], 7);
    let wires = node["wires"].as_array().unwrap();
    assert_eq!(wires.len(), 1);
    assert_eq!(wires[0], serde_json::json!(["pnexflow21_m1"]));
}

#[test]
fn projection_json_split_named_ports() {
    let meta = FlowArtifactMeta {
        flow_id: 21,
        version_number: 4,
        org_id: 7,
        o2_org: String::new(),
    };
    let g = FlowGraph {
        nodes: vec![
            FlowNode {
                id: "s1".into(),
                name: None,
                position: None,
                outputs: vec![
                    FlowWiring {
                        port: 0,
                        targets: vec!["x1".into()],
                    },
                    FlowWiring {
                        port: 1,
                        targets: vec!["x2".into()],
                    },
                ],
                inputs: vec![],
                kind: FlowNodeKind::JsonSplit {
                    config: JsonSplitConfig {
                        keys: vec!["a".into(), "b".into()],
                        auto: false,
                    },
                },
            },
            node_display("x1", &[]),
            node_display("x2", &[]),
        ],
        groups: Vec::new(),
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    let node = out
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("function"))
        .expect("vendor function node missing");
    assert_eq!(node["outputs"], 2, "one port per declared key");
    let func = node["func"].as_str().expect("textual func");
    assert!(
        func.contains(r#"var keys = ["a","b"]"#),
        "inline key literal: {func}"
    );
    let wires = node["wires"].as_array().unwrap();
    assert_eq!(wires.len(), 2, "wires padded to the port count");
    assert_eq!(wires[0], serde_json::json!(["pnexflow21_x1"]));
    assert_eq!(wires[1], serde_json::json!(["pnexflow21_x2"]));
}

#[test]
fn projection_json_merge_named_inputs_taggers() {
    let meta = FlowArtifactMeta {
        flow_id: 21,
        version_number: 4,
        org_id: 7,
        o2_org: String::new(),
    };
    let merge = FlowNode {
        id: "m1".into(),
        name: None,
        position: None,
        outputs: vec![FlowWiring {
            port: 0,
            targets: vec!["d1".into()],
        }],
        inputs: vec![FlowInputWiring {
            pin: "temp".into(),
            from: "i1".into(),
            from_port: 0,
        }],
        kind: FlowNodeKind::JsonMerge {
            config: JsonMergeConfig {
                default_key: "value".into(),
                inputs: vec!["temp".into()],
            },
        },
    };
    let mut inject = node_inject("i1");
    inject.outputs = vec![FlowWiring {
        port: 0,
        targets: vec!["m1".into()],
    }];
    let g = FlowGraph {
        nodes: vec![inject, merge, node_display("d1", &[])],
        groups: Vec::new(),
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    // The inject → merge wire goes through the "temp" topic tagger.
    let inject_entry = out
        .iter()
        .find(|e| e.get("id").and_then(|i| i.as_str()) == Some("pnexflow21_i1"))
        .expect("inject absent");
    assert_eq!(
        inject_entry["wires"][0],
        serde_json::json!(["pnexflow21_ti1p0_temp"]),
        "wire rerouted to the tagger"
    );
    let tagger = out
        .iter()
        .find(|e| e.get("id").and_then(|i| i.as_str()) == Some("pnexflow21_ti1p0_temp"))
        .expect("tagger absent");
    assert_eq!(tagger["pnex_node_id"], "m1", "attached to the merge node");
    assert_eq!(
        tagger["wires"][0],
        serde_json::json!(["pnexflow21_m1"]),
        "tagger → merge (prefixed id)"
    );
    // The merge itself stays a 1-port function, direct wire to d1.
    let merge_entry = out
        .iter()
        .find(|e| e.get("id").and_then(|i| i.as_str()) == Some("pnexflow21_m1"))
        .expect("merge absent");
    assert_eq!(merge_entry["outputs"], 1);
    assert_eq!(
        merge_entry["wires"][0],
        serde_json::json!(["pnexflow21_d1"])
    );
}

#[test]
fn projection_json_merge_function_node() {
    let meta = FlowArtifactMeta {
        flow_id: 21,
        version_number: 4,
        org_id: 7,
        o2_org: String::new(),
    };
    let g = FlowGraph {
        nodes: vec![FlowNode {
            id: "m1".into(),
            name: None,
            position: None,
            outputs: vec![FlowWiring {
                port: 0,
                targets: vec!["d1".into()],
            }],
            inputs: vec![],
            kind: FlowNodeKind::JsonMerge {
                config: JsonMergeConfig {
                    default_key: "value".into(),
                    inputs: Vec::new(),
                },
            },
        }],
        groups: Vec::new(),
    };
    let entries = to_red_flows_json_with(&g, &meta, &FunctionResolver::new());
    let out = entries.as_array().unwrap();
    let node = out
        .iter()
        .find(|e| e.get("type").and_then(|t| t.as_str()) == Some("function"))
        .expect("vendor function node missing");
    assert_eq!(node["outputs"], 1);
    let func = node["func"].as_str().expect("textual func");
    assert!(
        func.contains("context.get(\"__pnex_merge\")"),
        "accumulator in node context"
    );
    assert!(
        func.contains("acc[key] = msg.payload"),
        "one input = one variable (no more object shallow-merge)"
    );
    assert!(func.contains("\"value\""), "default key inlined (escaped)");
    assert_eq!(node["pnex_node_id"], "m1");
    let wires = node["wires"].as_array().unwrap();
    assert_eq!(wires[0], serde_json::json!(["pnexflow21_d1"]));
}

#[test]
fn camera_nodes_roundtrip_validate_and_project() {
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "cam", "kind": "camera_source", "config": {"device_id": "cam-one", "max_fps": 2},
             "outputs": [{"port": 0, "targets": ["rec"]}]},
            {"id": "rec", "kind": "video_record", "config": {"segment_secs": 30}}
        ]
    }))
    .expect("graph");
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    let FlowNodeKind::VideoRecord { config } = &g.nodes[1].kind else {
        panic!("video_record expected");
    };
    // Defaults fill the omitted fields.
    assert_eq!(config.max_segment_mb, 32);
    assert_eq!(config.retention_days, 7);

    let meta = FlowArtifactMeta {
        flow_id: 4,
        version_number: 2,
        org_id: 9,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(&g, &meta);
    let entries = red.as_array().expect("entries");
    let cam = entries
        .iter()
        .find(|e| e["type"] == "pnex-camera-source")
        .expect("cam");
    assert_eq!(cam["device_id"], "cam-one");
    assert_eq!(cam["pnex_org_id"], 9);
    let rec = entries
        .iter()
        .find(|e| e["type"] == "pnex-video-record")
        .expect("rec");
    assert_eq!(rec["segment_secs"], 30);
    assert_eq!(rec["pnex_node_id"], "rec");

    // Invalid configs are flagged with their machine codes.
    let bad: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "cam", "kind": "camera_source", "config": {"device_id": "", "max_fps": 0}},
            {"id": "rec", "kind": "video_record", "config": {"segment_secs": 1}}
        ]
    }))
    .expect("graph");
    let codes: Vec<String> = validate_graph(&bad).into_iter().map(|v| v.code).collect();
    assert!(
        codes.contains(&"camera_device_missing".to_string()),
        "{codes:?}"
    );
    assert!(
        codes.contains(&"video_segment_secs_invalid".to_string()),
        "{codes:?}"
    );
}

#[test]
fn camera_source_stream_validates_projects_and_claims() {
    // A stream source (D175): slug required, only the stream is projected,
    // the recorder claim never collides with a device slug.
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "cam", "kind": "camera_source",
             "config": {"source": "stream", "stream": "lobby_cam", "device_id": "stale"},
             "outputs": [{"port": 0, "targets": ["rec"]}]},
            {"id": "rec", "kind": "video_record", "config": {}}
        ]
    }))
    .expect("graph");
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    let meta = FlowArtifactMeta {
        flow_id: 4,
        version_number: 2,
        org_id: 9,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(&g, &meta);
    let cam = red
        .as_array()
        .expect("entries")
        .iter()
        .find(|e| e["type"] == "pnex-camera-source")
        .expect("cam")
        .clone();
    assert_eq!(cam["source"], "stream");
    assert_eq!(cam["stream"], "lobby_cam");
    assert_eq!(cam["device_id"], "", "no device demand from a stream node");
    let claims = video_record_claims_of(&g);
    assert_eq!(claims[0].device_id, "stream:lobby_cam");

    // A device node keeps its old shape (no `source` written).
    let dev = CameraSourceConfig {
        device_id: "cam-one".into(),
        ..Default::default()
    };
    let json = serde_json::to_value(&dev).unwrap();
    assert!(json.get("source").is_none() && json.get("stream").is_none());

    for bad in ["", "Bad Slug"] {
        let g: FlowGraph = serde_json::from_value(serde_json::json!({
            "nodes": [{"id": "cam", "kind": "camera_source",
                       "config": {"source": "stream", "stream": bad}}]
        }))
        .expect("graph");
        let codes: Vec<String> = validate_graph(&g).into_iter().map(|v| v.code).collect();
        assert!(
            codes.contains(&"camera_stream_missing".to_string()),
            "{codes:?}"
        );
    }
}

#[test]
fn one_video_record_per_camera() {
    // Direct and through a vision node: both reach cam-one → duplicate.
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "cam", "kind": "camera_source", "config": {"device_id": "cam-one"},
             "outputs": [{"port": 0, "targets": ["rec", "det"]}]},
            {"id": "det", "kind": "vision_detect", "config": {"model_id": "0b0c"},
             "outputs": [{"port": 0, "targets": ["rec2"]}]},
            {"id": "rec", "kind": "video_record", "config": {}},
            {"id": "rec2", "kind": "video_record", "config": {}}
        ]
    }))
    .expect("graph");
    let claims = video_record_claims_of(&g);
    assert_eq!(claims.len(), 2);
    assert!(claims.iter().all(|c| c.device_id == "cam-one"));
    let dup: Vec<FlowViolation> = validate_graph(&g)
        .into_iter()
        .filter(|v| v.code == "video_record_duplicate")
        .collect();
    assert_eq!(dup.len(), 1, "{dup:?}");

    // Two cameras, one recorder each: fine.
    let ok: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "a", "kind": "camera_source", "config": {"device_id": "cam-one"},
             "outputs": [{"port": 0, "targets": ["ra"]}]},
            {"id": "b", "kind": "camera_source", "config": {"device_id": "cam-two"},
             "outputs": [{"port": 0, "targets": ["rb"]}]},
            {"id": "ra", "kind": "video_record", "config": {}},
            {"id": "rb", "kind": "video_record", "config": {}}
        ]
    }))
    .expect("graph");
    assert!(validate_graph(&ok)
        .iter()
        .all(|v| v.code != "video_record_duplicate"));
}

#[test]
fn event_log_and_vision_detect_project() {
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "cam", "kind": "camera_source", "config": {"device_id": "cam-one"},
             "outputs": [{"port": 0, "targets": ["det"]}]},
            {"id": "det", "kind": "vision_detect",
             "config": {"model_id": "0b0c", "labels": ["person"], "min_score": 0.6},
             "outputs": [{"port": 0, "targets": ["log"]}]},
            {"id": "log", "kind": "event_log", "config": {"stream": "Front door", "level": "warn"}}
        ]
    }))
    .expect("graph");
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    let meta = FlowArtifactMeta {
        flow_id: 1,
        version_number: 1,
        org_id: 3,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(&g, &meta);
    let entries = red.as_array().expect("entries");
    let det = entries
        .iter()
        .find(|e| e["type"] == "pnex-vision-detect")
        .expect("det");
    assert_eq!(det["emit"], "on_detection");
    assert_eq!(det["max_fps"], 1.0);
    let log = entries
        .iter()
        .find(|e| e["type"] == "pnex-event-log")
        .expect("log");
    assert_eq!(log["level"], "warn");
    assert_eq!(log["pnex_org_id"], 3);

    let bad: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "det", "kind": "vision_detect", "config": {"model_id": ""}},
            {"id": "log", "kind": "event_log", "config": {"stream": "!!"}}
        ]
    }))
    .expect("graph");
    let codes: Vec<String> = validate_graph(&bad).into_iter().map(|v| v.code).collect();
    assert!(
        codes.contains(&"vision_model_missing".to_string()),
        "{codes:?}"
    );
    assert!(
        codes.contains(&"event_stream_invalid".to_string()),
        "{codes:?}"
    );
}

#[test]
fn memory_nodes_validate_and_project() {
    use crate::memory::{MemoryReadConfig, MemoryWriteConfig};
    let node = |id: &str, kind: FlowNodeKind| FlowNode {
        id: id.into(),
        name: None,
        position: None,
        outputs: vec![],
        inputs: vec![],
        kind,
    };
    let write = MemoryWriteConfig {
        key: "cycle.p1".into(),
        ttl_secs: 600,
    };
    let read = MemoryReadConfig {
        keys: vec!["cycle.p1".into(), "cycle.p2".into()],
        max_age_secs: 30.0,
    };
    let g = FlowGraph {
        nodes: vec![
            node_inject("n1"),
            node("w1", FlowNodeKind::MemoryWrite { config: write }),
            node("r1", FlowNodeKind::MemoryRead { config: read }),
        ],
        groups: Vec::new(),
    };
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));

    // Kind tags round-trip through the manual deserializer.
    let json = serde_json::to_value(&g).unwrap();
    assert_eq!(json["nodes"][1]["kind"], "memory_write");
    let back: FlowGraph = serde_json::from_value(json).unwrap();
    assert_eq!(back, g);

    let meta = FlowArtifactMeta {
        flow_id: 7,
        version_number: 2,
        org_id: 42,
        o2_org: "o2-x".into(),
    };
    let red = to_red_flows_json(&g, &meta);
    let entries = red.as_array().unwrap();
    let w = entries
        .iter()
        .find(|e| e["type"] == "pnex-memory-write")
        .unwrap();
    assert_eq!(w["key"], "cycle.p1");
    assert_eq!(w["ttl_secs"], 600);
    assert_eq!(w["pnex_org_id"], 42);
    let r = entries
        .iter()
        .find(|e| e["type"] == "pnex-memory-read")
        .unwrap();
    // Object port + one port per key.
    assert_eq!(r["wires"].as_array().unwrap().len(), 3, "{r}");
    assert_eq!(r["pnex_org_id"], 42);

    // Default configs are flagged (empty key / no key).
    let bad = FlowGraph {
        nodes: vec![
            node(
                "w1",
                FlowNodeKind::MemoryWrite {
                    config: Default::default(),
                },
            ),
            node(
                "r1",
                FlowNodeKind::MemoryRead {
                    config: Default::default(),
                },
            ),
        ],
        groups: Vec::new(),
    };
    let codes: Vec<String> = validate_graph(&bad)
        .iter()
        .map(|x| x.code.clone())
        .collect();
    assert_eq!(
        codes,
        ["memory_key_invalid", "memory_keys_empty"],
        "{codes:?}"
    );
}

#[test]
fn anomaly_and_forecast_project_with_padded_ports() {
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "in", "kind": "inject", "config": {"repeat_secs": 60.0},
             "outputs": [{"port": 0, "targets": ["an", "fc"]}]},
            // Empty config = usable defaults (as dropped from the palette).
            {"id": "an", "kind": "anomaly", "outputs": [{"port": 1, "targets": ["dbg"]}]},
            {"id": "fc", "kind": "forecast",
             "config": {"model": "linear", "threshold": 80.0, "horizon": 120},
             "outputs": [{"port": 2, "targets": ["dbg"]}]},
            {"id": "dbg", "kind": "debug"}
        ]
    }))
    .expect("graph");
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    let meta = FlowArtifactMeta {
        flow_id: 5,
        version_number: 3,
        org_id: 7,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(&g, &meta);
    let entries = red.as_array().expect("entries");
    let an = entries
        .iter()
        .find(|e| e["type"] == "pnex-anomaly")
        .expect("anomaly");
    assert_eq!(an["method"], "robust_z");
    assert_eq!(an["window"], 200);
    assert_eq!(an["pnex_node_id"], "an");
    assert_eq!(an["pnex_org_id"], 7);
    // Wires padded to the port count: the boolean port 1 keeps its index.
    let wires = an["wires"].as_array().expect("wires");
    assert_eq!(wires.len(), crate::predictive::ANOMALY_PORT_COUNT);
    assert!(wires[0].as_array().unwrap().is_empty());
    assert_eq!(wires[1].as_array().unwrap().len(), 1);
    let fc = entries
        .iter()
        .find(|e| e["type"] == "pnex-forecast")
        .expect("forecast");
    assert_eq!(fc["model"], "linear");
    assert_eq!(fc["threshold"], 80.0);
    assert_eq!(fc["direction"], "above");
    assert_eq!(
        fc["wires"].as_array().unwrap().len(),
        crate::predictive::FORECAST_PORT_COUNT
    );

    let bad: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "an", "kind": "anomaly", "config": {"window": 4}},
            {"id": "fc", "kind": "forecast", "config": {"horizon": 0}}
        ]
    }))
    .expect("graph");
    let codes: Vec<String> = validate_graph(&bad).into_iter().map(|v| v.code).collect();
    assert!(
        codes.contains(&"predict_window_invalid".to_string()),
        "{codes:?}"
    );
    assert!(
        codes.contains(&"forecast_horizon_invalid".to_string()),
        "{codes:?}"
    );
}

#[test]
fn removed_pnex_sql_kind_fails_to_parse_cleanly() {
    // Saved graphs still carrying the removed `pnex_sql` node must surface a
    // typed parse error (never a panic) so load/deploy can skip them.
    let raw = json!({ "nodes": [
        { "id": "q", "kind": "pnex_sql", "config": { "query": "SELECT 1" } },
    ]});
    let err = serde_json::from_value::<FlowGraph>(raw).expect_err("removed kind");
    assert!(err.to_string().contains("pnex_sql"), "{err}");
}

#[test]
fn control_source_validates_projects_and_lists_refs() {
    let a = uuid::Uuid::from_u128(11);
    let b = uuid::Uuid::from_u128(12);
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "cs", "kind": "control_source",
             "config": {"controls": [b.to_string(), a.to_string()], "emit_on_start": true},
             "outputs": [{"port": 1, "targets": ["dbg"]}]},
            {"id": "cs2", "kind": "control_source",
             "config": {"controls": [a.to_string()]}},
            {"id": "dbg", "kind": "debug"}
        ]
    }))
    .unwrap();
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    assert_eq!(control_refs_of(&g), vec![a, b]);

    let json = serde_json::to_value(&g).unwrap();
    assert_eq!(json["nodes"][0]["kind"], "control_source");
    let back: FlowGraph = serde_json::from_value(json).unwrap();
    assert_eq!(back, g);

    let meta = FlowArtifactMeta {
        flow_id: 7,
        version_number: 2,
        org_id: 42,
        o2_org: "o2-x".into(),
    };
    let red = to_red_flows_json(&g, &meta);
    let cs = red
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["pnex_node_id"] == "cs")
        .unwrap();
    assert_eq!(cs["type"], "pnex-control-source");
    assert_eq!(cs["emit_on_start"], true);
    assert_eq!(cs["controls"][0], b.to_string());
    // One port per control, padded even when only port 1 is wired.
    assert_eq!(cs["wires"].as_array().unwrap().len(), 2, "{cs}");
    assert_eq!(cs["pnex_org_id"], 42);

    // A palette drop (empty config) saves as a draft (D133): the deploy
    // gate refuses it until a source is checked.
    let empty: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [{"id": "cs", "kind": "control_source"}]
    }))
    .unwrap();
    assert!(
        validate_graph(&empty).is_empty(),
        "{:?}",
        validate_graph(&empty)
    );
}

#[test]
fn metric_payload_object_writes_one_series_per_numeric_field() {
    let one = metric_values_from_payload(Some(&serde_json::json!(21.5))).unwrap();
    assert_eq!(one, vec![(None, 21.5)]);
    let obj =
        serde_json::json!({"temperature": 14.2, "is_day": true, "condition": "rain", "days": []});
    let mut many = metric_values_from_payload(Some(&obj)).unwrap();
    many.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        many,
        vec![
            (Some("is_day".into()), 1.0),
            (Some("temperature".into()), 14.2)
        ]
    );
    let none = serde_json::json!({"condition": "rain"});
    assert!(metric_values_from_payload(Some(&none)).is_err());
    assert!(metric_values_from_payload(Some(&serde_json::json!("x"))).is_err());
}

#[test]
fn media_source_validates_and_projects() {
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "tx", "kind": "media_source",
             "config": {"streams": ["inter", "rfi"], "emit": "sentence", "min_confidence": 0.4},
             "outputs": [{"port": 0, "targets": ["dbg"]}]},
            {"id": "dbg", "kind": "debug"}
        ]
    }))
    .expect("graph");
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    let meta = FlowArtifactMeta {
        flow_id: 4,
        version_number: 2,
        org_id: 9,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(&g, &meta);
    let node = red
        .as_array()
        .expect("entries")
        .iter()
        .find(|e| e["type"] == "pnex-media-source")
        .expect("media source")
        .clone();
    assert_eq!(node["streams"], serde_json::json!(["inter", "rfi"]));
    assert_eq!(node["emit"], "sentence");
    assert_eq!(node["min_confidence"], 0.4);
    assert_eq!(node["pnex_org_id"], 9);
    assert_eq!(node["pnex_node_id"], "tx");

    // Round trip keeps the kind tag; default emit is `segment`.
    let back: FlowGraph = serde_json::from_value(serde_json::to_value(&g).unwrap()).unwrap();
    assert_eq!(back, g);
    let bad: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "a", "kind": "media_source", "config": {"streams": []}},
            {"id": "b", "kind": "media_source", "config": {"streams": ["Bad Slug"]}},
            {"id": "c", "kind": "media_source", "config": {"streams": ["x"], "min_confidence": 2.0}}
        ]
    }))
    .expect("graph");
    let FlowNodeKind::MediaSource { config } = &bad.nodes[0].kind else {
        panic!("media_source expected");
    };
    assert_eq!(config.emit, crate::media_ingest::MediaSourceEmit::Segment);
    let codes: Vec<String> = validate_graph(&bad).into_iter().map(|v| v.code).collect();
    for code in [
        "media_source_no_stream",
        "media_source_stream_invalid",
        "media_source_confidence_invalid",
    ] {
        assert!(codes.contains(&code.to_string()), "{code}: {codes:?}");
    }
    // An unknown emit value is a parse error, never a silent default.
    assert!(serde_json::from_value::<FlowGraph>(serde_json::json!({
        "nodes": [{"id": "a", "kind": "media_source", "config": {"streams": ["x"], "emit": "word"}}]
    }))
    .is_err());
}

#[test]
fn metric_labels_are_checked_and_resolved() {
    let cfg = |pairs: &[(&str, &str)]| MetricConfig {
        metric_name: "mentions".into(),
        labels: pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    };
    assert_eq!(
        cfg(&[
            ("stream", "msg.topic"),
            ("entity", "payload.entity.id"),
            ("taxonomy_version", "v1")
        ])
        .check(),
        None
    );
    let code = |c: MetricConfig| c.check().map(|x| x.0);
    assert_eq!(
        code(cfg(&[("device_id", "x")])),
        Some("metric_label_name_invalid")
    );
    assert_eq!(
        code(cfg(&[("__x", "x")])),
        Some("metric_label_name_invalid")
    );
    assert_eq!(
        code(cfg(&[("Stream", "x")])),
        Some("metric_label_name_invalid")
    );
    assert_eq!(
        code(cfg(&[("a", "payload.a.b.c")])),
        Some("metric_label_source_invalid")
    );
    assert_eq!(
        code(cfg(&[("a", "payload.")])),
        Some("metric_label_source_invalid")
    );
    assert_eq!(
        code(cfg(&[("a", "x\"}")])),
        Some("metric_label_value_invalid")
    );
    assert_eq!(code(cfg(&[("a", "")])), Some("metric_label_value_invalid"));
    let six: Vec<(String, String)> = (0..6).map(|i| (format!("l{i}"), "v".into())).collect();
    let six: Vec<(&str, &str)> = six.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(code(cfg(&six)), Some("metric_labels_too_many"));

    let topic = json!("France Inter");
    let payload = json!({"entity": {"id": "macron", "n": 3}, "ok": true});
    let r = |src: &str| {
        MetricLabelSource::parse(src)
            .unwrap()
            .resolve(Some(&topic), Some(&payload))
    };
    assert_eq!(r("msg.topic"), "France_Inter");
    assert_eq!(r("msg.payload.entity.id"), "macron");
    assert_eq!(r("payload.entity.n"), "3");
    assert_eq!(r("payload.ok"), "true");
    assert_eq!(r("payload.missing"), "unknown");
    assert_eq!(r("payload.entity"), "unknown");
    assert_eq!(r("v1"), "v1");

    // The projection carries the label sources to the runtime.
    let g = FlowGraph {
        nodes: vec![FlowNode {
            id: "m1".into(),
            name: None,
            position: None,
            outputs: vec![],
            inputs: vec![],
            kind: FlowNodeKind::Metric {
                config: cfg(&[("stream", "msg.topic")]),
            },
        }],
        groups: Vec::new(),
    };
    let meta = FlowArtifactMeta {
        flow_id: 1,
        version_number: 1,
        org_id: 1,
        o2_org: "o".into(),
    };
    let out = to_red_flows_json(&g, &meta);
    let node = out
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "pnex-metric")
        .unwrap();
    assert_eq!(node["labels"], json!({"stream": "msg.topic"}));
}

#[test]
fn topic_classify_validates_and_projects() {
    let tax = "6f1c8a52-3b8e-4c1a-9d0e-7a2b5c4d3e21";
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "tc", "kind": "topic_classify",
             "config": {"taxonomy_id": tax, "version": 3},
             "outputs": [{"port": 0, "targets": ["dbg"]}]},
            {"id": "dbg", "kind": "debug"}
        ]
    }))
    .expect("graph");
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    let meta = FlowArtifactMeta {
        flow_id: 4,
        version_number: 2,
        org_id: 9,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(&g, &meta);
    let node = red
        .as_array()
        .expect("entries")
        .iter()
        .find(|e| e["type"] == "pnex-topic-classify")
        .expect("topic classify")
        .clone();
    assert_eq!(node["taxonomy_id"], tax);
    assert_eq!(node["version"], 3);
    assert_eq!(node["text_field"], "text");
    assert_eq!(node["pnex_org_id"], 9);
    // Topics are stamped by the backend, never projected from the graph.
    assert!(node.get("topics").is_none());

    let back: FlowGraph = serde_json::from_value(serde_json::to_value(&g).unwrap()).unwrap();
    assert_eq!(back, g);
    let bad: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "a", "kind": "topic_classify", "config": {}},
            {"id": "b", "kind": "topic_classify", "config": {"taxonomy_id": tax}},
            {"id": "c", "kind": "topic_classify", "config": {"taxonomy_id": tax, "version": 1, "text_field": ""}}
        ]
    }))
    .expect("graph");
    let codes: Vec<String> = validate_graph(&bad).into_iter().map(|v| v.code).collect();
    for code in [
        "topic_classify_no_taxonomy",
        "topic_classify_version_invalid",
        "topic_classify_text_field_invalid",
    ] {
        assert!(codes.contains(&code.to_string()), "{code}: {codes:?}");
    }
}

#[test]
fn range_upsert_validates_and_projects() {
    let stream = "6f1c8a52-3b8e-4c1a-9d0e-7a2b5c4d3e21";
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "r", "kind": "range_upsert",
             "config": {"scope_id": stream, "origin": "detected"},
             "outputs": [{"port": 0, "targets": ["dbg"]}]},
            {"id": "dbg", "kind": "debug"}
        ]
    }))
    .expect("graph");
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
    let meta = FlowArtifactMeta {
        flow_id: 4,
        version_number: 2,
        org_id: 9,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(&g, &meta);
    let node = red
        .as_array()
        .expect("entries")
        .iter()
        .find(|e| e["type"] == "pnex-range-upsert")
        .expect("range upsert")
        .clone();
    assert_eq!(node["scope_kind"], "stream");
    assert_eq!(node["scope_id"], stream);
    assert_eq!(node["origin"], "detected");
    assert_eq!(node["pnex_org_id"], 9);
    assert_eq!(node["pnex_flow_id"], 4);
    assert_eq!(node["pnex_version"], 2);

    let back: FlowGraph = serde_json::from_value(serde_json::to_value(&g).unwrap()).unwrap();
    assert_eq!(back, g);
    let bad: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "a", "kind": "range_upsert", "config": {}},
            {"id": "b", "kind": "range_upsert", "config": {"scope_id": stream, "origin": "manual"}}
        ]
    }))
    .expect("graph");
    let codes: Vec<String> = validate_graph(&bad).into_iter().map(|v| v.code).collect();
    for code in ["range_upsert_scope_invalid", "range_upsert_origin_invalid"] {
        assert!(codes.contains(&code.to_string()), "{code}: {codes:?}");
    }
}

#[test]
fn an_inject_gets_a_run_now_companion_wired_like_it() {
    let mut inject = node_inject("tick");
    inject.outputs = vec![FlowWiring {
        port: 0,
        targets: vec!["out".into()],
    }];
    if let FlowNodeKind::Inject { config } = &mut inject.kind {
        config.topic = Some("chimie".into());
        config.payload = json!({"a": 1});
    }
    let meta = FlowArtifactMeta {
        flow_id: 54,
        version_number: 2,
        org_id: 3,
        o2_org: String::new(),
    };
    let g = FlowGraph {
        nodes: vec![inject, node_display("out", &[])],
        groups: Vec::new(),
    };
    let red = to_red_flows_json(&g, &meta);
    let arr = red.as_array().expect("entries");
    let inject = arr.iter().find(|e| e["type"] == "inject").expect("inject");
    let now = arr
        .iter()
        .find(|e| e["type"] == "pnex-inject-now")
        .expect("companion");
    assert_eq!(
        now["id"],
        format!("{}{RUN_NOW_SUFFIX}", inject["id"].as_str().unwrap())
    );
    assert_eq!(now["wires"], inject["wires"]);
    assert_eq!(now["z"], inject["z"]);
    assert_eq!(now["inject_of"], "tick");
    assert_eq!(now["topic"], "chimie");
    assert_eq!(now["payload"], json!({"a": 1}));
    assert_eq!(now["pnex_flow_id"], 54);
    assert_eq!(now["pnex_org_id"], 3);
}

#[test]
fn agent_run_entry_keeps_texts() {
    // D1052: without `texts` in the runtime entry the node never reads the ticket.
    let n: FlowNode = serde_json::from_value(serde_json::json!({
        "id": "run", "kind": "agent_run", "outputs": [],
        "config": {"agent_id": "34ae1939-50a6-4fc9-a638-d207e5672102", "inputs": {},
                   "texts": {"ticket": "payload.ticket"}, "subject_from": "payload.subject",
                   "prompts": [{"prompt_id": "34ae1939-50a6-4fc9-a638-d207e5672103",
                                "params": {"who": "$msg.payload.name"}}],
                   "ticket_from": "payload.work_ticket"}
    }))
    .expect("agent_run node");
    let meta = FlowArtifactMeta {
        flow_id: 3,
        version_number: 1,
        org_id: 1,
        o2_org: String::new(),
    };
    let red = to_red_flows_json(
        &FlowGraph {
            nodes: vec![n],
            groups: Vec::new(),
        },
        &meta,
    );
    let entry = red
        .as_array()
        .expect("entries")
        .iter()
        .find(|e| e["type"] == "pnex-agent-run")
        .expect("agent run entry");
    assert_eq!(
        entry["texts"],
        serde_json::json!({"ticket": "payload.ticket"})
    );
    assert_eq!(entry["ticket_from"], "payload.work_ticket");
    assert_eq!(entry["prompts"][0]["params"]["who"], "$msg.payload.name");
}

#[test]
fn control_pin_refs_follow_direct_wires_to_written_pins() {
    let (a, b, c) = (
        uuid::Uuid::from_u128(21),
        uuid::Uuid::from_u128(22),
        uuid::Uuid::from_u128(23),
    );
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [
            {"id": "cs", "kind": "control_source",
             "config": {"controls": [a.to_string(), b.to_string(), c.to_string()]},
             "outputs": [
                 {"port": 0, "targets": ["one"]},
                 {"port": 1, "targets": ["two"]},
                 {"port": 2, "targets": ["two", "fn"]}
             ]},
            {"id": "one", "kind": "device_write",
             "config": {"device_id": " esp ", "pins": ["Relay"]}},
            {"id": "two", "kind": "device_write",
             "config": {"device_id": "esp", "pins": ["led", "fan"], "values": {"fan": true}},
             "inputs": [
                 {"pin": "led", "from": "cs", "from_port": 1},
                 {"pin": "fan", "from": "cs", "from_port": 2}
             ]},
            {"id": "fn", "kind": "debug"}
        ]
    }))
    .unwrap();
    let refs: Vec<(uuid::Uuid, String, String)> = control_pin_refs_of(&g)
        .into_iter()
        .map(|r| (r.control_id, r.device_id, r.pin))
        .collect();
    // c writes a declared value: its value is not the pin level.
    assert_eq!(
        refs,
        [
            (a, "esp".to_string(), "relay".to_string()),
            (b, "esp".to_string(), "led".to_string())
        ]
    );
}

fn grouped_graph() -> FlowGraph {
    let mut g = simple_graph();
    g.groups = vec![FlowGroup {
        id: "g1".into(),
        name: "Inputs".into(),
        tone: Some("source".into()),
        nodes: vec![g.nodes[0].id.clone()],
        collapsed: true,
        position: None,
    }];
    g
}

#[test]
fn node_groups_are_never_projected() {
    let meta = FlowArtifactMeta {
        flow_id: 12,
        version_number: 3,
        org_id: 7,
        o2_org: "o2_7".into(),
    };
    let out = to_red_flows_json(&grouped_graph(), &meta);
    assert!(out
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["type"] != "group" && e.get("g").is_none()));
    assert_eq!(out, to_red_flows_json(&simple_graph(), &meta));
}

#[test]
fn a_graph_without_groups_reads_and_writes_as_before() {
    let raw = json!({ "nodes": [] });
    let g: FlowGraph = serde_json::from_value(raw.clone()).unwrap();
    assert!(g.groups.is_empty());
    assert_eq!(serde_json::to_value(&g).unwrap(), raw);
    // A group keeps every field across a round trip.
    let grouped = grouped_graph();
    let back: FlowGraph = serde_json::from_value(serde_json::to_value(&grouped).unwrap()).unwrap();
    assert_eq!(back, grouped);
}

#[test]
fn bad_groups_are_refused() {
    let mut g = grouped_graph();
    let first = g.nodes[0].id.clone();
    g.groups.push(FlowGroup {
        id: "g1".into(),
        name: "Again".into(),
        tone: Some("rainbow".into()),
        nodes: vec![first.clone(), "ghost".into()],
        collapsed: false,
        position: None,
    });
    let codes: Vec<String> = validate_graph(&g).into_iter().map(|v| v.code).collect();
    for code in [
        "group_duplicate_id",
        "group_bad_tone",
        "group_unknown_node",
        "group_node_twice",
    ] {
        assert!(codes.iter().any(|c| c == code), "{code} missing: {codes:?}");
    }
    assert!(validate_graph(&grouped_graph())
        .iter()
        .all(|v| !v.code.starts_with("group_")));
}

#[test]
fn read_graph_keeps_groups_and_drops_unreadable_members() {
    let mut raw = serde_json::to_value(grouped_graph()).unwrap();
    let first = raw["nodes"][0]["id"].as_str().unwrap().to_owned();
    raw["nodes"][0]["kind"] = json!("retired-kind-xyz");
    let (g, _) = read_graph(&raw);
    assert_eq!(g.groups.len(), 1);
    assert!(!g.groups[0].nodes.contains(&first));
    let (g, _) = read_graph(&serde_json::to_value(grouped_graph()).unwrap());
    assert_eq!(g.groups, grouped_graph().groups);
}

#[test]
fn groups_are_written_in_the_yaml_of_a_flow() {
    // The shape of a pack flow (`packs/*.yaml`, `flows[].graph`): groups name
    // their nodes by id, no position needed.
    let yaml = r#"
nodes:
  - { id: tick, kind: inject, config: { repeat_secs: 60 }, outputs: [{ port: 0, targets: [show] }] }
  - { id: show, kind: debug }
groups:
  - { id: inputs, name: Inputs, tone: source, nodes: [tick] }
  - { id: outputs, name: Outputs, nodes: [show], collapsed: true }
"#;
    let g: FlowGraph = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(g.groups.len(), 2);
    assert_eq!(g.groups[0].tone.as_deref(), Some("source"));
    assert!(g.groups[1].collapsed && g.groups[1].tone.is_none());
    assert!(validate_graph(&g).is_empty(), "{:?}", validate_graph(&g));
}

/// Every option of an AI node reaches the runtime: a key left out of the projection
/// drops the choice of the author without an error.
#[test]
fn red_ai_nodes_carry_every_option() {
    let text = serde_json::json!({
        "prompt": "", "data_field": "body", "language": "fr", "max_chars": 500,
        "provider_id": "00000000-0000-0000-0000-000000000001",
        "skill": "house-tone", "prompt_ref": "follow-up", "params": { "client": "$msg.payload.name" },
    });
    let caption = serde_json::json!({
        "prompt": "", "min_interval_secs": 5.0, "crop_best": true,
        "provider_id": "00000000-0000-0000-0000-000000000001",
        "prompt_ref": "count-people", "params": { "zone": "dock" },
    });
    let g: FlowGraph = serde_json::from_value(serde_json::json!({
        "nodes": [{ "id": "ai", "kind": "llm_text", "config": text },
                  { "id": "cap", "kind": "vision_caption", "config": caption }]
    }))
    .unwrap();
    let meta = FlowArtifactMeta {
        flow_id: 8,
        version_number: 3,
        org_id: 5,
        o2_org: String::new(),
    };
    let entries = to_red_flows_json(&g, &meta);
    for (node, kind) in g.nodes.iter().zip(["pnex-llm-text", "pnex-vision-caption"]) {
        let entry = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["type"] == kind)
            .unwrap();
        let config = serde_json::to_value(&node.kind).unwrap()["config"].clone();
        for (key, value) in config.as_object().unwrap() {
            assert_eq!(&entry[key], value, "{kind}.{key}");
        }
    }
}
