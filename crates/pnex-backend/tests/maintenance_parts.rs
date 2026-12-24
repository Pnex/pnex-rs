//! Parts and documentation, lot PD0 (parts-docs.md D960–D961): a parts list
//! imported from CSV gives models, parts and their references stored
//! normalized; a reference typed any way finds its part by prefix, and a
//! supersession leads from the old part to the new one.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, String, loco_rs::app::AppContext) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            f(server, alice, ctx.clone()).await;
        },
    )
    .await;
}

struct Api<'a> {
    server: &'a axum_test::TestServer,
    ctx: &'a loco_rs::app::AppContext,
    token: String,
    org: i64,
}

impl Api<'_> {
    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let req = match method {
            "GET" => self.server.get(path),
            "POST" => self.server.post(path),
            _ => unreachable!(),
        }
        .add_header("Authorization", format!("Bearer {}", self.token))
        .add_header("X-Org-Id", self.org.to_string());
        let res = match body {
            Some(b) => req.json(&b).await,
            None => req.await,
        };
        let st = res.status_code().as_u16();
        let text = res.text();
        (
            st,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    /// Loads `csv` into the Table of the pack's pipeline `name` and runs it (D1050).
    async fn import(&self, name: &str, csv: &str) -> Value {
        let (server, token, org) = (self.server, self.token.as_str(), self.org);
        common::load_table(server, token, org, name, csv.as_bytes()).await;
        let id = common::pack_pipeline(server, token, org, name).await;
        let worker = common::spawn_pipeline_worker();
        let done = common::run_org_pipeline(server, self.ctx, token, org, &id).await;
        worker.abort();
        assert_eq!(done["state"], "done", "{done}");
        done
    }

    async fn query(&self, q: Value) -> Value {
        let (st, r) = self.call("POST", "/api/v1/ontology/query", Some(q)).await;
        assert_eq!(st, 200, "{r}");
        r
    }
}

fn titles(r: &Value) -> Vec<String> {
    let mut t: Vec<String> = r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["object"]["title"].as_str().unwrap().to_string())
        .collect();
    t.sort();
    t
}

#[tokio::test]
#[serial]
async fn a_parts_list_is_found_by_any_spelling_of_a_reference() {
    with_app(|server, token, ctx| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, ctx: &ctx, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/maintenance_partners/install", None).await;
        assert_eq!(st, 200, "{r}");

        let done = api
            .import(
                "Parts lists (CSV)",
                "model,model_name,position,part_number,part_name,reference,quantity,serial_from,serial_to,date_from,date_to,variant\n\
                 CF-200,Cold room unit,12,P-100,Fan motor,ab-12.3/x,1,,,,,\n\
                 CF-200,Cold room unit,13,P-200,Gasket,,2,,,,,230V\n\
                 CF-200,Cold room unit,14,P-300,Fan motor (new),AB 12.4,1,S5000,,2024-01-01,,\n",
            )
            .await;
        assert_eq!(common::written(&done)["errors"], 0, "{done}");

        // The reference is stored normalized, its title as typed.
        let refs = api
            .query(json!({ "type_key": "part_reference", "filters": [{ "key": "reference", "op": "eq", "value": "AB123X" }] }))
            .await;
        assert_eq!(titles(&refs), ["ab-12.3/x"], "{refs}");

        // Any spelling, by prefix, finds both parts through their references.
        let typed = pnex_core::ontology::schema::Normalize::Reference.apply("ab 12");
        let found = api
            .query(json!({
                "type_key": "part_reference",
                "filters": [{ "key": "reference", "op": "starts_with", "value": typed }],
                "traverse": [{ "link_type": "refers_to", "direction": "out" }]
            }))
            .await;
        assert_eq!(titles(&found), ["Fan motor (new) · P-300", "Fan motor · P-100"], "{found}");

        // The parts list line keeps its bounds.
        let model = api.query(json!({ "type_key": "equipment_model" })).await;
        let model_id = model["rows"][0]["object"]["id"].as_str().unwrap().to_string();
        let (_, links) = api.call("GET", &format!("/api/v1/ontology/objects/{model_id}/links"), None).await;
        assert_eq!(links["count"], 3, "{links}");
        let p300 = links["results"].as_array().unwrap().iter().find(|l| l["attributes"]["position"] == "14").unwrap();
        assert_eq!(p300["attributes"]["serial_from"], "S5000");
        assert_eq!(p300["attributes"]["date_from"], "2024-01-01");

        // P-300 replaces P-100: from the old part, the newest one.
        api.import("Part supersessions (CSV)", "old_part_number,new_part_number,since\nP-100,P-300,2024-01-01\n").await;
        let newer = api
            .query(json!({
                "type_key": "spare_part",
                "filters": [{ "key": "part_number", "op": "eq", "value": "P-100" }],
                "traverse": [{ "link_type": "supersedes", "direction": "in" }]
            }))
            .await;
        assert_eq!(titles(&newer), ["Fan motor (new) · P-300"], "{newer}");

        // A reference made of separators only is refused.
        let (st, e) = api
            .call("POST", "/api/v1/ontology/objects", Some(json!({ "type_key": "part_reference", "title": "--", "properties": { "reference": "--" } })))
            .await;
        assert_eq!(st, 400, "{e}");
    })
    .await;
}

/// D1129: a customer, company or private person, operates sites; from the
/// customer, its sites, and nothing but a site can be operated.
#[tokio::test]
#[serial]
async fn a_customer_finds_the_sites_it_operates() {
    with_app(|server, token, ctx| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, ctx: &ctx, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/maintenance_partners/install", None).await;
        assert_eq!(st, 200, "{r}");
        let new = |type_key: &'static str, title: &'static str| {
            let api = &api;
            async move {
                let (st, o) = api
                    .call("POST", "/api/v1/ontology/objects", Some(json!({ "type_key": type_key, "title": title, "properties": {} })))
                    .await;
                assert_eq!(st, 201, "{o}");
                o["id"].as_str().unwrap().to_string()
            }
        };
        let shop = new("organization", "Corner Shop").await;
        let owner = new("person", "Jane Doe").await;
        let site_a = new("site", "Shop, cold room").await;
        let site_b = new("site", "Shop, warehouse").await;
        let home = new("site", "Jane's house").await;
        let unit = new("compressor", "Compressor 1").await;
        for (from, to) in [(&shop, &site_a), (&shop, &site_b), (&owner, &home)] {
            let (st, l) = api
                .call("POST", "/api/v1/ontology/links", Some(json!({ "link_type": "operates", "source_id": from, "target_id": to })))
                .await;
            assert_eq!(st, 201, "{l}");
        }

        let sites = api
            .query(json!({ "type_key": "organization", "ids": [shop], "traverse": [{ "link_type": "operates", "direction": "out" }] }))
            .await;
        assert_eq!(titles(&sites), ["Shop, cold room", "Shop, warehouse"], "{sites}");

        let (st, e) = api
            .call("POST", "/api/v1/ontology/links", Some(json!({ "link_type": "operates", "source_id": shop, "target_id": unit })))
            .await;
        assert_ne!(st, 201, "only a site is operated: {e}");
    })
    .await;
}

/// PD0 acceptance (parts-docs.md §4): with 100,000 parts, an old reference
/// typed with separators leads to the current part in less than 300 ms.
/// Run by hand: `cargo test --test maintenance_parts -- --ignored`.
#[tokio::test]
#[serial]
#[ignore]
async fn an_old_reference_finds_the_current_part_among_100000() {
    use sea_orm::ConnectionTrait;
    with_app(|server, token, ctx| async move {
        let db = ctx.db.clone();
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, ctx: &ctx, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/maintenance/install", None).await;
        assert_eq!(st, 200, "{r}");
        let n = 100_000;
        let t = std::time::Instant::now();
        db.execute_unprepared(&format!(
            // Triggers off for the load only (change feed, versions): the
            // reads measured below are the ones a member does.
            "SET session_replication_role = replica; \
             CREATE TEMP TABLE bulk AS SELECT g, gen_random_uuid() AS pid, gen_random_uuid() AS rid \
               FROM generate_series(1, {n}) g; \
             INSERT INTO objects (id, org_id, type_key, title, native_id, properties) \
             SELECT pid, {org}, 'spare_part', 'Part ' || g, pid::text, jsonb_build_object('part_number', 'PN-' || g) FROM bulk; \
             INSERT INTO objects (id, org_id, type_key, title, native_id, properties) \
             SELECT rid, {org}, 'part_reference', 'ref-' || g, rid::text, jsonb_build_object('reference', 'REF' || g, 'nature', 'origin') FROM bulk; \
             INSERT INTO resource_edges (org_id, relation, source_kind, source_id, target_kind, target_id, source_object_id, target_object_id) \
             SELECT {org}, 'refers_to', 'part_reference', rid::text, 'spare_part', pid::text, rid, pid FROM bulk; \
             INSERT INTO resource_edges (org_id, relation, source_kind, source_id, target_kind, target_id, source_object_id, target_object_id) \
             SELECT {org}, 'supersedes', 'spare_part', n.pid::text, 'spare_part', o.pid::text, n.pid, o.pid \
             FROM bulk n, bulk o WHERE n.g = {n} AND o.g = 4242; \
             DROP TABLE bulk; SET session_replication_role = DEFAULT; ANALYZE objects; ANALYZE resource_edges;"
        ))
        .await
        .unwrap();
        println!("loaded {n} parts and references in {:?}", t.elapsed());
        // Typed with separators and in lower case, by prefix: the part, then
        // what supersedes it; each read measured, best of three.
        let typed = pnex_core::ontology::schema::Normalize::Reference.apply("ref-4242");
        let mut best = std::time::Duration::MAX;
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let part = api
                .query(json!({
                    "type_key": "part_reference",
                    "filters": [{ "key": "reference", "op": "starts_with", "value": typed }],
                    "traverse": [{ "link_type": "refers_to", "direction": "out" }],
                    "limit": 20
                }))
                .await;
            let id = part["rows"].as_array().unwrap().iter().find(|r| r["object"]["title"] == "Part 4242").unwrap()["object"]["id"].clone();
            let newer = api
                .query(json!({
                    "type_key": "spare_part",
                    "ids": [id],
                    "traverse": [{ "link_type": "supersedes", "direction": "in" }]
                }))
                .await;
            assert_eq!(titles(&newer), [format!("Part {n}")], "{newer}");
            best = best.min(t.elapsed());
        }
        println!("old reference -> current part: {best:?}");
        assert!(best < std::time::Duration::from_millis(300), "{best:?}");
    })
    .await;
}

/// The state of a work order is a process (business-automation.md §3.11): what each step
/// asks for, who may reopen, and that an agent plans with the agreement of a person.
#[tokio::test]
#[serial]
async fn a_work_order_follows_its_process() {
    use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
    use pnex_backend::services::ontology::{objects, Actor, OntologyError};
    use pnex_core::ontology::api::ObjectInput;
    use pnex_core::ontology::schema::Performer;

    with_app(|server, alice, ctx| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {alice}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api {
            server: &server,
            ctx: &ctx,
            token: alice,
            org,
        };
        let install = "/api/v1/ontology/packs/maintenance/install";
        let (st, r) = api.call("POST", install, None).await;
        assert_eq!(st, 200, "{r}");

        let input = |props: Value, version: Option<i64>| -> ObjectInput {
            let mut properties = json!({ "kind": "corrective" });
            for (k, v) in props.as_object().unwrap() {
                properties[k] = v.clone();
            }
            serde_json::from_value(json!({ "type_key": "work_order", "title": "Pump P-12",
                "properties": properties, "expected_version": version }))
            .unwrap()
        };
        let person = |role| Actor::manual(1, role);
        let machine = |performer| Actor {
            performer: Some(performer),
            ..Actor::manual(1, OrgMemberRole::Owner)
        };
        let refused = |e: &OntologyError| matches!(e, OntologyError::TransitionRefused { .. });
        let done = json!({ "state": "done", "report": "Seal replaced", "done_on": "2026-12-21" });

        // At creation: never cancelled; done only with what closing asks for.
        let member = person(OrgMemberRole::Member);
        let e = objects::create(
            &ctx.db,
            org,
            &member,
            &input(json!({"state": "cancelled"}), None),
        )
        .await
        .unwrap_err();
        assert!(refused(&e), "{e:?}");
        let bare = input(json!({"state": "done", "done_on": "2026-12-21"}), None);
        let e = objects::create(&ctx.db, org, &member, &bare)
            .await
            .unwrap_err();
        assert!(matches!(e, OntologyError::Invalid { .. }), "{e:?}");
        objects::create(&ctx.db, org, &member, &input(done.clone(), None))
            .await
            .unwrap();

        let order = objects::create(
            &ctx.db,
            org,
            &member,
            &input(json!({"state": "requested"}), None),
        )
        .await
        .unwrap();
        let id = uuid::Uuid::parse_str(&order.id).unwrap();
        let step = async |actor: &Actor, props: Value, version: i64| {
            objects::update(&ctx.db, org, actor, id, &input(props, Some(version))).await
        };

        // An agent plans, with a due date, and a person decides; a flow does not plan.
        let planned = json!({ "state": "planned", "due_on": "2026-12-24" });
        let agent = machine(Performer::Agent);
        let e = step(&agent, json!({"state": "planned"}), 1)
            .await
            .unwrap_err();
        assert!(matches!(e, OntologyError::Invalid { .. }), "{e:?}");
        let e = step(&agent, planned.clone(), 1).await.unwrap_err();
        assert!(matches!(e, OntologyError::TransitionProposed(_)), "{e:?}");
        let e = step(&machine(Performer::Flow), planned.clone(), 1)
            .await
            .unwrap_err();
        assert!(
            matches!(e, OntologyError::TransitionPerformer { .. }),
            "{e:?}"
        );
        step(&member, planned, 1).await.unwrap();

        // A person does the rest, in order.
        let e = step(&member, done.clone(), 2).await.unwrap_err();
        assert!(refused(&e), "{e:?}");
        let e = step(&agent, json!({"state": "in_progress"}), 2)
            .await
            .unwrap_err();
        assert!(
            matches!(e, OntologyError::TransitionPerformer { .. }),
            "{e:?}"
        );
        for (version, state) in [(2, "in_progress"), (3, "on_hold"), (4, "in_progress")] {
            step(&member, json!({ "state": state }), version)
                .await
                .unwrap();
        }
        step(&member, done, 5).await.unwrap();

        // Only an admin reopens.
        let again = json!({ "state": "in_progress" });
        assert!(step(&member, again.clone(), 6).await.is_err());
        step(&person(OrgMemberRole::Admin), again, 6).await.unwrap();

        // The process is listed with the delays of the pack.
        let (st, p) = api
            .call(
                "GET",
                "/api/v1/ontology/processes/work_order.state/status",
                None,
            )
            .await;
        assert_eq!(st, 200, "{p}");
        assert!(
            p.to_string().contains("48") && p.to_string().contains("168"),
            "{p}"
        );

        // D1450: the real process beside the declared one. A change no longer declared
        // (written here as the trace would have kept it) is seen, never declared.
        sea_orm::ConnectionTrait::execute_unprepared(
            &ctx.db,
            &format!(
                "INSERT INTO object_transition_trace (org_id, object_id, property, from_value, \
                   to_value, source_ref) VALUES ({org}, '{id}', 'state', 'planned', 'on_hold', 'test')"
            ),
        )
        .await
        .unwrap();
        let (_, p) = api
            .call("GET", "/api/v1/ontology/processes/work_order.state/status", None)
            .await;
        let find = |from: Option<&str>, to: &str| {
            p["moves"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| m["from"].as_str() == from && m["to"] == to)
                .cloned()
                .unwrap_or_else(|| panic!("{from:?} -> {to}: {p}"))
        };
        let on_hold = find(Some("in_progress"), "on_hold");
        assert_eq!((on_hold["count"].as_i64(), on_hold["declared"].as_bool()), (Some(1), Some(true)));
        assert!(on_hold["median_hours"].as_f64().is_some(), "{on_hold}");
        assert_eq!(find(Some("in_progress"), "done")["count"], 1);
        assert_eq!(find(Some("done"), "in_progress")["count"], 1);
        let never = find(Some("requested"), "cancelled");
        assert_eq!((never["count"].as_i64(), never["declared"].as_bool()), (Some(0), Some(true)));
        let odd = find(Some("planned"), "on_hold");
        assert_eq!((odd["count"].as_i64(), odd["declared"].as_bool()), (Some(1), Some(false)));
        assert!(find(None, "requested")["median_hours"].is_null(), "no stay before creation");
    })
    .await;
}

/// D1443: pumps and machines are installed equipment. One query reads both by the fields
/// they share, a link may end at any of them, and only the pack says what a type implements.
#[tokio::test]
#[serial]
async fn installed_equipment_is_read_across_its_types() {
    with_app(|server, token, ctx| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let api = Api { server: &server, ctx: &ctx, token, org };
        let (st, r) = api.call("POST", "/api/v1/ontology/packs/maintenance/install", None).await;
        assert_eq!(st, 200, "{r}");
        let (_, t) = api.call("GET", "/api/v1/ontology/types/pump", None).await;
        assert_eq!(t["def"]["implements"]["installed_equipment"]["serial"], "serial", "{t}");

        // A trigger of a flow follows the interface: the events of its types carry the map.
        use sea_orm::{ActiveModelTrait, ConnectionTrait, Set};
        let flow = pnex_backend::models::_entities::flows::ActiveModel {
            name: Set("t".into()),
            status: Set(pnex_core::FLOW_STATUS_DEPLOYED.into()),
            org_id: Set(org),
            ..Default::default()
        }
        .insert(&ctx.db)
        .await
        .unwrap();
        ctx.db
            .execute_unprepared(&format!(
                "INSERT INTO flow_cursors (flow_id, node_id, org_id, object_type, position, delivered, retry_until) \
                 VALUES ({}, 't', {org}, 'installed_equipment', 0, 0, 0)",
                flow.id
            ))
            .await
            .unwrap();

        let made = async |type_key: &str, title: &str, props: Value| {
            let body = json!({ "type_key": type_key, "title": title, "properties": props });
            let (st, o) = api.call("POST", "/api/v1/ontology/objects", Some(body)).await;
            assert!(st == 200 || st == 201, "{o}");
            o["id"].as_str().unwrap().to_string()
        };
        let pump = made("pump", "Feed pump", json!({ "serial": "S-1" })).await;
        made("machine", "Press", json!({ "serial": "S-2" })).await;
        let part = made("spare_part", "Seal", json!({ "part_number": "PN-1" })).await;
        let events: Vec<Value> = ctx
            .db
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                format!("SELECT payload FROM flow_events WHERE org_id = {org} AND kind = 'ontology'"),
            ))
            .await
            .unwrap()
            .iter()
            .map(|r| r.try_get("", "payload").unwrap())
            .collect();
        let of = |t: &str| events.iter().filter(|e| e["object_type"] == t).count();
        assert_eq!((of("pump"), of("machine"), of("spare_part")), (1, 1, 0), "{events:?}");
        let pump_ev = events.iter().find(|e| e["object_type"] == "pump").unwrap();
        assert_eq!(pump_ev["implements"]["installed_equipment"]["serial"], "serial");

        let all = json!({ "interface": "installed_equipment" });
        let (st, r) = api.call("POST", "/api/v1/ontology/query", Some(all)).await;
        assert_eq!(st, 200, "{r}");
        assert_eq!(titles(&r), ["Feed pump", "Press"], "{r}");
        let by_serial = json!({ "interface": "installed_equipment",
            "filters": [{ "key": "serial", "op": "eq", "value": "S-2" }] });
        let (_, r) = api.call("POST", "/api/v1/ontology/query", Some(by_serial)).await;
        assert_eq!(titles(&r), ["Press"], "{r}");
        let by_serial_desc = json!({ "interface": "installed_equipment",
            "order_by": "serial", "descending": true });
        let (_, r) = api.call("POST", "/api/v1/ontology/query", Some(by_serial_desc)).await;
        let order: Vec<&str> = r["rows"].as_array().unwrap().iter()
            .map(|x| x["object"]["title"].as_str().unwrap()).collect();
        assert_eq!(order, ["Press", "Feed pump"], "sorted by the field: {r}");
        let none = json!({ "interface": "spare_part" });
        assert_eq!(api.call("POST", "/api/v1/ontology/query", Some(none)).await.0, 400);

        let watched = json!({ "key": "test_watched_by", "name": "watched by",
            "from_types": ["installed_equipment"], "to_types": ["spare_part"] });
        let (st, e) = api.call("POST", "/api/v1/ontology/link-types", Some(watched)).await;
        assert!(st == 200 || st == 201, "{e}");
        let link = |a: &str, b: &str| json!({ "link_type": "test_watched_by", "source_id": a, "target_id": b });
        let (st, e) = api.call("POST", "/api/v1/ontology/links", Some(link(&pump, &part))).await;
        assert!(st == 200 || st == 201, "{e}");
        let (st, _) = api.call("POST", "/api/v1/ontology/links", Some(link(&part, &part))).await;
        assert!(st >= 400, "a spare part is no installed equipment");

        let by_hand = json!({ "def": { "key": "test_valve", "name": "Valve",
            "properties": [{ "key": "serial", "kind": "text" }],
            "implements": { "installed_equipment": { "serial": "serial" } } } });
        let (st, e) = api.call("POST", "/api/v1/ontology/types", Some(by_hand)).await;
        assert_eq!((st, &e["errors"]["fields"]["def.implements"]), (400, &json!("invalid")), "{e}");
    })
    .await;
}
