//! Partner network watch, core bricks (partners.md): natural keys
//! (D302), pack extensions of required and system types (D306), the
//! `companies_fr` and `quali_watch` packs and their hierarchy (D304,
//! D305), objects written by pipelines with a probe, snapshot closing and
//! roles (D301, D1050).
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseConnection};
use serde_json::{json, Value};
use serial_test::serial;

struct Env {
    alice: String,
    bob: String,
    db: DatabaseConnection,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let bob = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000b",
        "bob",
        "bob@example.com",
    );
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let worker = common::spawn_pipeline_worker();
            pnex_backend::services::pipelines::spawn(&ctx);
            f(
                server,
                Env {
                    alice,
                    bob,
                    db: ctx.db.clone(),
                },
            )
            .await;
            worker.abort();
        },
    )
    .await;
}

async fn personal_org(server: &axum_test::TestServer, token: &str) -> i64 {
    server
        .get("/api/v1/user-info")
        .add_header("Authorization", format!("Bearer {token}"))
        .await
        .json::<Value>()["orgs"][0]["id"]
        .as_i64()
        .expect("personal org")
}

async fn call(
    server: &axum_test::TestServer,
    method: &str,
    path: &str,
    token: &str,
    org: i64,
    body: Option<Value>,
) -> (u16, Value) {
    let path = &common::fresh(
        server,
        method,
        path,
        format!("Bearer {token}"),
        org.to_string(),
    )
    .await;
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
        "PATCH" => server.patch(path),
        "DELETE" => server.delete(path),
        _ => unreachable!(),
    }
    .add_header("Authorization", format!("Bearer {token}"))
    .add_header("X-Org-Id", org.to_string());
    let res = match body {
        Some(b) => req.json(&b).await,
        None => req.await,
    };
    let status = res.status_code().as_u16();
    let text = res.text();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

async fn install(server: &axum_test::TestServer, token: &str, org: i64, pack: &str) {
    let (st, r) = call(
        server,
        "POST",
        &format!("/api/v1/ontology/packs/{pack}/install"),
        token,
        org,
        None,
    )
    .await;
    assert_eq!(st, 200, "{r}");
}

async fn object(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    type_key: &str,
    title: &str,
    props: Value,
) -> (u16, Value) {
    call(
        server,
        "POST",
        "/api/v1/ontology/objects",
        token,
        org,
        Some(json!({"type_key": type_key, "title": title, "properties": props})),
    )
    .await
}

#[tokio::test]
#[serial]
async fn natural_keys_extensions_and_hierarchy() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        // D306: the dependencies came along, `organization` is extended.
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/organization", &env.alice, org, None).await;
        let siren = t["def"]["properties"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["key"] == "siren")
            .cloned()
            .expect("siren added by companies_fr");
        assert_eq!((siren["unique"].clone(), siren["pack"].clone()), (json!(true), json!("companies_fr")));
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/map_pin", &env.alice, org, None).await;
        assert!(t["def"]["properties"].as_array().unwrap().iter().any(|p| p["key"] == "siret"), "{t}");
        // Installing again (same version) changes nothing.
        install(&server, &env.alice, org, "companies_fr").await;
        // D316: the pack's rules and flow models, flows as drafts only.
        let count = |sql: String| {
            let db = env.db.clone();
            async move {
                db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, sql))
                    .await
                    .unwrap()
                    .unwrap()
                    .try_get::<i64>("", "n")
                    .unwrap()
            }
        };
        // quali_watch 15 + web_presence 6 functions; 5 + 1 flows, 2 of investigation (the
        // ingestion flow is retired, D359; the cross-table one, D420).
        assert_eq!(count(format!("SELECT count(*)::bigint AS n FROM functions WHERE org_id = {org}")).await, 21);
        assert_eq!(
            count(format!("SELECT count(*)::bigint AS n FROM flows WHERE org_id = {org} AND status = 'draft'")).await,
            8
        );
        assert_eq!(count(format!("SELECT count(*)::bigint AS n FROM flows WHERE org_id = {org}")).await, 8);
        // Copied into pipelines (D1050): SIRENE, GLEIF ×2, Wikidata, the partner
        // sheet, the five France Compétences imports, and the network's SIRENE,
        // DGEFP and CPF ×2.
        assert_eq!(count(format!("SELECT count(*)::bigint AS n FROM pipelines WHERE org_id = {org} AND pack IS NOT NULL")).await, 14);

        // D302: one live organization per SIREN.
        let (st, a) = object(&server, &env.alice, org, "organization", "ACME", json!({"siren": "123456789"})).await;
        assert_eq!(st, 201, "{a}");
        let (st, e) = object(&server, &env.alice, org, "organization", "ACME bis", json!({"siren": "123456789"})).await;
        assert_eq!(st, 400, "{e}");
        assert!(e.to_string().contains("duplicate"), "{e}");
        let (st, b) = object(&server, &env.alice, org, "organization", "Holding", json!({"siren": "987654321"})).await;
        assert_eq!(st, 201);
        // Updating the object itself keeps its own key.
        let aid = a["id"].as_str().unwrap();
        let (st, _) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{aid}"), &env.alice, org,
            Some(json!({"title": "ACME SAS", "properties": {"siren": "123456789"}, "expected_version": a["version"]}))).await;
        assert_eq!(st, 200);

        // Making `nda` unique while two objects share it: refused, listed.
        env.db
            .execute_unprepared(&format!(
                "UPDATE objects SET properties = properties || '{{\"nda\": \"11111111111\"}}' \
                 WHERE org_id = {org} AND type_key = 'organization'"
            ))
            .await
            .unwrap();
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/organization", &env.alice, org, None).await;
        let mut def = t["def"].clone();
        for p in def["properties"].as_array_mut().unwrap() {
            if p["key"] == "nda" {
                p["unique"] = json!(true);
            }
        }
        let mut change = json!({"def": def, "expected_version": t["version"]});
        let (st, plan) = call(&server, "POST", "/api/v1/ontology/types/organization/plan", &env.alice, org, Some(change.clone())).await;
        assert_eq!(st, 200, "{plan}");
        change["plan"] = plan["fingerprint"].clone();
        let (st, e) = call(&server, "PUT", "/api/v1/ontology/types/organization", &env.alice, org, Some(change)).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-unique-duplicates")), "{e}");
        assert_eq!(e["errors"]["args"]["values"], "11111111111");

        // D305: the group hierarchy follows `owns`, several parents shown.
        let bid = b["id"].as_str().unwrap();
        let (_, p) = object(&server, &env.alice, org, "person", "Jeanne Martin", json!({})).await;
        let pid = p["id"].as_str().unwrap();
        for body in [
            json!({"link_type": "owns", "source_id": bid, "target_id": aid}),
            json!({"link_type": "manages", "source_id": pid, "target_id": aid, "attributes": {"role": "president"}}),
            json!({"link_type": "manages", "source_id": pid, "target_id": bid, "attributes": {"role": "manager"}}),
        ] {
            let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(body)).await;
            assert_eq!(st, 201, "{r}");
        }
        let (st, h) = call(&server, "GET", &format!("/api/v1/ontology/objects/{bid}/hierarchy?key=group"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{h}");
        let titles: Vec<(String, u64)> = h["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (n["title"].as_str().unwrap().to_string(), n["depth"].as_u64().unwrap()))
            .collect();
        assert_eq!(titles[0], ("Holding".to_string(), 0));
        assert!(titles.contains(&("ACME SAS".to_string(), 1)), "{titles:?}");
        let jeanne: Vec<&Value> = h["nodes"].as_array().unwrap().iter().filter(|n| n["title"] == "Jeanne Martin").collect();
        assert_eq!(jeanne.len(), 2, "under the holding and under ACME: {h}");
        assert!(jeanne.iter().any(|n| n["also_under"] == json!(["ACME SAS"]) || n["also_under"] == json!(["Holding"])));
        assert!(h["hierarchies"].as_array().unwrap().iter().any(|x| x["key"] == "network"));
    })
    .await;
}

/// crm.md D343: an org on `companies_fr` 1.0.0 (shared fields
/// and links owned by it) upgrades onto the worldwide `companies` pack,
/// which takes those keys over; objects keep their values.
#[tokio::test]
#[serial]
async fn country_pack_hands_shared_keys_to_the_worldwide_pack() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "companies_fr").await;
        let (st, a) = object(&server, &env.alice, org, "organization", "ACME", json!({"siren": "123456789", "administrative_state": "active"})).await;
        assert_eq!(st, 201, "{a}");
        // Back to the 1.0.0 layout: everything owned by `companies_fr`.
        for sql in [
            format!(
                "UPDATE object_type_versions SET definition = replace(definition::text, '\"pack\": \"companies\"', '\"pack\": \"companies_fr\"')::jsonb \
                 WHERE object_type_id IN (SELECT id FROM object_types WHERE org_id = {org})"
            ),
            format!("UPDATE link_types SET pack_key = 'companies_fr' WHERE org_id = {org} AND pack_key = 'companies'"),
            format!("DELETE FROM packs WHERE org_id = {org} AND key = 'companies'"),
            format!("UPDATE packs SET version = '1.0.0' WHERE org_id = {org} AND key = 'companies_fr'"),
        ] {
            env.db.execute_unprepared(&sql).await.unwrap();
        }
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/organization", &env.alice, org, None).await;
        assert!(!t.to_string().contains("\"pack\":\"companies\""), "{t}");

        install(&server, &env.alice, org, "companies_fr").await;
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/organization", &env.alice, org, None).await;
        let owner = |k: &str| t["def"]["properties"].as_array().unwrap().iter().find(|p| p["key"] == k).map(|p| p["pack"].clone());
        assert_eq!(owner("administrative_state"), Some(json!("companies")));
        assert_eq!(owner("siren"), Some(json!("companies_fr")));
        assert_eq!(owner("activity_code"), Some(json!("companies")));
        let (_, l) = call(&server, "GET", "/api/v1/ontology/link-types?limit=100", &env.alice, org, None).await;
        let manages = l["results"].as_array().unwrap().iter().find(|x| x["def"]["key"] == "manages").cloned();
        assert_eq!(manages.map(|d| d["pack_key"].clone()), Some(json!("companies")), "{l}");
        let aid = a["id"].as_str().unwrap();
        let (_, o) = call(&server, "GET", &format!("/api/v1/ontology/objects/{aid}"), &env.alice, org, None).await;
        assert_eq!(o["properties"]["administrative_state"], "active", "{o}");
    })
    .await;
}

/// crm.md D331: group links from GLEIF (LEI, declared parents,
/// confirmed) and Wikidata (parents and subsidiaries with a SIREN, to be
/// validated); their pipelines ask every company known each run.
#[tokio::test]
#[serial]
async fn group_links_from_gleif_and_wikidata() {
    with_app(|server, env| async move {
        use sea_orm::Statement;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "companies_fr").await;
        install(&server, &env.alice, org, "prospecting_b2b").await;
        install(&server, &env.alice, org, "prospecting_b2b_fr").await;
        let base = mock_registers().await;
        let sql = |s: String| env.db.execute_raw(Statement::from_string(sea_orm::DatabaseBackend::Postgres, s));
        for host in ["api.gleif.org", "query.wikidata.org"] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(host, &base);
        }
        let (_, meca) = object(&server, &env.alice, org, "organization", "MECAWORKS FRANCE", json!({"siren": "429853351"})).await;
        let (_, globex) = object(&server, &env.alice, org, "organization", "GLOBEX", json!({"siren": "732829320"})).await;
        let run = |name: &'static str| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                let r = run_pipeline(server, &token, org, name, 300).await;
                assert_eq!(r["state"], "done", "{name}: {r}");
            }
        };
        let subsidiaries = |id: &str| {
            let (server, token, id) = (&server, env.alice.clone(), id.to_string());
            async move {
                let (st, l) = call(server, "GET", &format!("/api/v1/ontology/objects/{id}/links"), &token, org, None).await;
                assert_eq!(st, 200, "{l}");
                l.to_string()
            }
        };

        // The LEI first; the parent is not known yet, no link.
        run("Legal entity identifiers (GLEIF)").await;
        assert_eq!(props_of(&env.db, org, "organization", "siren", "429853351").await["lei"], "969500YMMRBQ5N157D72");
        assert!(!subsidiaries(meca["id"].as_str().unwrap()).await.contains("subsidiary_of"));
        // The parents GLEIF names are created (French: by SIREN).
        run("Parent companies (GLEIF)").await;
        let mere = props_of(&env.db, org, "organization", "siren", "513149161").await;
        assert_eq!((mere["lei"].as_str(), mere["country"].as_str()), (Some("969500ST98AQCLGNQS21"), Some("FR")), "{mere}");
        // Next turn: one link, direct and ultimate parent being the same.
        run("Legal entity identifiers (GLEIF)").await;
        let edges = sql(format!("SELECT 1 FROM resource_edges WHERE org_id = {org} AND relation = 'subsidiary_of' AND valid_to IS NULL")).await.unwrap();
        assert_eq!(edges.rows_affected(), 1);
        let l = subsidiaries(meca["id"].as_str().unwrap()).await;
        assert!(l.contains("direct_consolidation"), "{l}");


        // Wikidata: subsidiaries and parents with a SIREN, as proposals
        // (proposals.md D375): nothing enters the graph before a human.
        run("Parents and subsidiaries (Wikidata)").await;
        let sae = props_of(&env.db, org, "organization", "siren", "414815217").await;
        assert_eq!(sae["country"], "FR", "{sae}");
        let sid = globex["id"].as_str().unwrap();
        assert!(!subsidiaries(sid).await.contains("subsidiary_of"));
        let (st, p) = call(&server, "GET", &format!("/api/v1/proposals?object_id={sid}"), &env.alice, org, None).await;
        assert_eq!((st, p["count"].clone()), (200, json!(2)), "{p}");
        assert!(p.to_string().contains("Agence des participations"), "{p}");
        let to_sae = p["results"].as_array().unwrap().iter()
            .find(|r| r.to_string().contains("Globex Aircraft Engines")).cloned().unwrap();
        let (st, _) = call(&server, "POST", &format!("/api/v1/proposals/{}/decision", to_sae["id"].as_str().unwrap()),
            &env.alice, org, Some(json!({"decision": "accept"}))).await;
        assert_eq!(st, 200);
        // Proposed again by the next run: nothing new.
        run("Parents and subsidiaries (Wikidata)").await;
        let (_, p) = call(&server, "GET", &format!("/api/v1/proposals?object_id={sid}"), &env.alice, org, None).await;
        assert_eq!(p["count"], 1, "{p}");
        let (st, h) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/hierarchy?key=sales_group", globex["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!(st, 200, "{h}");
        assert!(h.to_string().contains("Globex Aircraft Engines"), "{h}");

        // Downwards, only from an account followed: its auditor is not one.
        env.db.execute_unprepared(&format!(
            "UPDATE objects SET properties = properties || '{{\"lei\": \"969500UIC89GT3UL7L24\"}}' WHERE id = '{sid}'"
        )).await.unwrap();
        run("Direct subsidiaries (GLEIF)").await;
        assert!(!subsidiaries(sid).await.contains("GLOBEX WORKS"), "not followed yet");
        env.db.execute_unprepared(&format!(
            "UPDATE objects SET properties = properties || '{{\"account_status\": \"target\"}}' WHERE id = '{sid}'"
        )).await.unwrap();
        run("Direct subsidiaries (GLEIF)").await;
        let fr = props_of(&env.db, org, "organization", "siren", "592027312").await;
        assert_eq!(fr["lei"], "9695009SWRDI8V543M27", "{fr}");
        let be = props_of(&env.db, org, "organization", "lei", "549300R3ARWT4SSSRB09").await;
        assert_eq!(be["country"], "BE", "{be}");
        let l = subsidiaries(sid).await;
        assert!(l.contains("GLOBEX WORKS FRANCE") && l.contains("GLOBEX BOOSTERS") && l.contains("direct_consolidation"), "{l}");
        // Foreign ones of Wikidata: created, with or without a LEI, the links proposed.
        run("Foreign parents and subsidiaries (Wikidata)").await;
        let us = props_of(&env.db, org, "organization", "wikidata", "Q111").await;
        assert_eq!(us["country"], "US", "{us}");
        let ca = props_of(&env.db, org, "organization", "lei", "5493001KJTIIGC8Y1R12").await;
        assert_eq!(ca["wikidata"], "Q222", "{ca}");
        assert!(!subsidiaries(sid).await.contains("GX Engines"), "proposed, not linked");
        let (_, p) = call(&server, "GET", &format!("/api/v1/proposals?object_id={sid}"), &env.alice, org, None).await;
        assert!(p.to_string().contains("GX Engines") && p.to_string().contains("Globex Canada"), "{p}");
    })
    .await;
}

/// crm.md D337: a saved search of the company register, paged,
/// brings new targets (`target`) and leaves known accounts' status alone.
#[tokio::test]
#[serial]
async fn target_list_enters_new_accounts_as_targets() {
    with_app(|server, env| async move {
        use axum::extract::Query;
        use axum::routing::get;
        use std::collections::HashMap;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "prospecting_b2b_fr").await;
        let hit = |siren: &str, name: &str| {
            json!({
            "siren": siren, "nom_complet": name, "nature_juridique": "5710",
            "activite_principale": "25.62B", "etat_administratif": "A",
            "date_creation": "2000-01-01", "tranche_effectif_salarie": "42",
            "finances": {"2024": {"ca": 300000000}, "2025": {"ca": 343838577}},
            "siege": {"siret": format!("{siren}00011"), "latitude": "47.41", "longitude": "0.98",
                      "etat_administratif": "A", "tranche_effectif_salarie": "41"}})
        };
        let pages = vec![
            vec![
                hit("429853351", "MECAWORKS FRANCE"),
                hit("329936793", "MECAWORKS TOULOUSE"),
            ],
            vec![hit("931711311", "MECAWORKS SAINT ANDRE")],
        ];
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let search = move |Query(q): Query<HashMap<String, String>>| {
            let pages = pages.clone();
            async move {
                assert_eq!(
                    q.get("section_activite_principale").map(String::as_str),
                    Some("C")
                );
                let n: usize = q.get("page").and_then(|p| p.parse().ok()).unwrap_or(1);
                axum::Json(json!({"results": pages.get(n - 1).cloned().unwrap_or_default()}))
            }
        };
        let app = axum::Router::new().route("/search", get(search));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests(
            "recherche-entreprises.api.gouv.fr",
            &base,
        );
        let (st, c) = object(
            &server,
            &env.alice,
            org,
            "organization",
            "Mecaworks France",
            json!({"siren": "429853351", "account_status": "customer"}),
        )
        .await;
        assert_eq!(st, 201, "{c}");

        let r = run_pipeline(
            &server,
            &env.alice,
            org,
            "Target list (company register search)",
            300,
        )
        .await;
        assert_eq!(
            (r["state"].as_str(), rows_of(&r, "write")),
            (Some("done"), Some(3)),
            "{r}"
        );
        let client = props_of(&env.db, org, "organization", "siren", "429853351").await;
        assert_eq!(
            (
                client["account_status"].as_str(),
                client["headcount_min"].as_f64()
            ),
            (Some("customer"), Some(1000.0)),
            "{client}"
        );
        assert_eq!(
            client["last_revenue"]["amount"].as_f64(),
            Some(343838577.0),
            "{client}"
        );
        for siren in ["329936793", "931711311"] {
            let o = props_of(&env.db, org, "organization", "siren", siren).await;
            assert_eq!(
                (o["account_status"].as_str(), o["activity_code"].as_str()),
                (Some("target"), Some("25.62")),
                "{o}"
            );
        }
        let pin = props_of(&env.db, org, "map_pin", "siret", "93171131100011").await;
        assert_eq!(pin["headcount_min"].as_f64(), Some(500.0), "{pin}");
    })
    .await;
}

/// crm.md D330, D339: statuses carry their colour to the
/// hierarchy, the graph and the map; the commercial group sums its users
/// and lists the nodes with neither a contact nor a client status.
#[tokio::test]
#[serial]
async fn group_coverage_and_status_colours() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "prospecting_b2b").await;
        let mk = |title: &'static str, props: Value| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                let (st, o) = object(server, &token, org, "organization", title, props).await;
                assert_eq!(st, 201, "{o}");
                o["id"].as_str().unwrap().to_string()
            }
        };
        let mother = mk("Groupe", json!({"account_status": "customer", "current_users": 50, "potential_users": 5000})).await;
        let covered = mk("Filiale suivie", json!({"account_status": "prospect"})).await;
        let gap = mk("Filiale nue", json!({"account_status": "target", "potential_users": 800})).await;
        let (_, p) = object(&server, &env.alice, org, "person", "Contact", json!({})).await;
        let link = |kind: &str, from: &str, to: &str| json!({"link_type": kind, "source_id": from, "target_id": to, "attributes": {}});
        for body in [link("subsidiary_of", &covered, &mother), link("subsidiary_of", &gap, &mother), link("employs", &covered, p["id"].as_str().unwrap())] {
            let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(body)).await;
            assert_eq!(st, 201, "{r}");
        }

        let (st, h) = call(&server, "GET", &format!("/api/v1/ontology/objects/{mother}/hierarchy?key=sales_group"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{h}");
        let node = |id: &str| h["nodes"].as_array().unwrap().iter().find(|n| n["id"] == id).cloned().unwrap();
        assert_eq!(node(&mother)["marks"], json!([{"property": "account_status", "value": "customer", "color": "green", "labels": {"fr": "Client", "en": "Customer"}}]));
        assert_eq!((node(&gap)["white_space"].clone(), node(&covered)["white_space"].clone()), (json!(true), Value::Null), "{h}");
        assert_eq!((h["has_coverage"].clone(), h["white_space"].clone()), (json!(true), json!(1)));
        let totals: Vec<(String, f64)> = h["totals"].as_array().unwrap().iter()
            .map(|t| (t["property"].as_str().unwrap().to_string(), t["total"].as_f64().unwrap())).collect();
        assert_eq!(totals, [("current_users".to_string(), 50.0), ("potential_users".to_string(), 5800.0)]);
        assert_eq!(h["counts"].as_array().unwrap().len(), 3, "{h}");
        // D330: contacts by persona, and the open signals of the group.
        let (_, sig) = object(&server, &env.alice, org, "sales_signal", "New plant", json!({"ref": "s1", "kind": "other", "state": "retained"})).await;
        let (_, old_sig) = object(&server, &env.alice, org, "sales_signal", "Old news", json!({"ref": "s2", "kind": "other", "state": "dismissed"})).await;
        let (_, champion) = object(&server, &env.alice, org, "person", "Champion", json!({"persona": "champion"})).await;
        for body in [
            link("signal_about", sig["id"].as_str().unwrap(), &gap),
            link("signal_about", old_sig["id"].as_str().unwrap(), &gap),
            link("employs", &gap, champion["id"].as_str().unwrap()),
        ] {
            let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(body)).await;
            assert_eq!(st, 201, "{r}");
        }
        let (_, h2) = call(&server, "GET", &format!("/api/v1/ontology/objects/{mother}/hierarchy?key=sales_group"), &env.alice, org, None).await;
        let tally: Vec<(String, Value, i64)> = h2["tallies"].as_array().unwrap().iter()
            .map(|t| (t["link"].as_str().unwrap().to_string(), t["value"].clone(), t["count"].as_i64().unwrap())).collect();
        assert_eq!(tally, [
            ("employs".to_string(), Value::Null, 1),
            ("employs".to_string(), json!("champion"), 1),
            ("signal_about".to_string(), Value::Null, 1),
        ], "{h2}");

        let (st, g) = call(&server, "GET", &format!("/api/v1/ontology/objects/{mother}/graph"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{g}");
        assert_eq!((g["colors"][&mother].clone(), g["colors"][&gap].clone()), (json!("green"), json!("blue")), "{g}");

        // A site's status colours its pin on the map.
        let res = server.post("/api/v1/pois")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&json!({"label": "Usine", "latitude": 47.4, "longitude": 0.98}))
            .await;
        assert_eq!(res.status_code().as_u16(), 201, "{}", res.text());
        let pin = res.json::<Value>()["id"].as_str().unwrap().to_string();
        let row = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, format!(
            "SELECT id::text AS id, version FROM objects WHERE org_id = {org} AND type_key = 'map_pin' AND native_id = '{pin}'"))).await.unwrap().unwrap();
        let (oid, version) = (row.try_get::<String>("", "id").unwrap(), row.try_get::<i32>("", "version").unwrap());
        let (st, r) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{oid}"), &env.alice, org,
            Some(json!({"properties": {"establishment_status": "customer"}, "expected_version": version}))).await;
        assert_eq!(st, 200, "{r}");
        let (st, c) = call(&server, "GET", "/api/v1/pois/cluster?bbox=0.0,46.0,2.0,48.0&zoom=10", &env.alice, org, None).await;
        assert_eq!(st, 200, "{c}");
        assert_eq!(c["items"][0]["color"], "green", "{c}");

        // D338: an introduction path follows the links between people only.
        let (_, me) = object(&server, &env.alice, org, "person", "Moi", json!({})).await;
        let me = me["id"].as_str().unwrap().to_string();
        let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org,
            Some(link("knows", &me, p["id"].as_str().unwrap()))).await;
        assert_eq!(st, 201, "{r}");
        let people = pnex_core::ontology::api::INTRODUCTION_LINKS.join(",");
        let path = |to: &str, links: &str| {
            let (server, token, url) = (&server, env.alice.clone(), format!("/api/v1/ontology/path?from={me}&to={to}&links={links}"));
            async move { call(server, "GET", &url, &token, org, None).await }
        };
        let (st, r) = path(&covered, &people).await;
        assert_eq!(st, 200, "{r}");
        let titles: Vec<&str> = r["path"].as_array().unwrap().iter().map(|o| o["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Moi", "Contact", "Filiale suivie"]);
        // The group link is not a link between people: no introduction there.
        assert_eq!(path(&mother, &people).await.0, 404);
        assert_eq!(path(&mother, "").await.0, 200);
        // Several starts: whoever follows an account (here "Moi", on the group).
        let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org,
            Some(link("follows_account", &me, &mother))).await;
        assert_eq!(st, 201, "{r}");
        let url = format!("/api/v1/ontology/path?from_links=follows_account&to={covered}&links={people}");
        let (st, r) = call(&server, "GET", &url, &env.alice, org, None).await;
        assert_eq!(st, 200, "{r}");
        let titles: Vec<&str> = r["path"].as_array().unwrap().iter().map(|o| o["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Moi", "Contact", "Filiale suivie"]);
        let url = format!("/api/v1/ontology/path?from_links=knows_nobody&to={covered}");
        assert_eq!(call(&server, "GET", &url, &env.alice, org, None).await.0, 404);

        // D340: an account plan filled from the account, linked to it.
        // D370: the page speaks the author's language, English by default.
        let (st, page) = call(&server, "POST", &format!("/api/v1/ontology/objects/{mother}/pages"), &env.alice, org,
            Some(json!({"template": "account_plan"}))).await;
        assert_eq!((st, page["title"].as_str()), (201, Some("Account plan — Groupe")), "{page}");
        let snap = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, format!(
            "SELECT snapshot FROM docs WHERE id = '{}'", page["id"].as_str().unwrap()))).await.unwrap().unwrap()
            .try_get::<Vec<u8>>("", "snapshot").unwrap();
        assert!(String::from_utf8_lossy(&snap).contains("Account plan — Groupe"));
        let (st, page) = call(&server, "POST", &format!("/api/v1/ontology/objects/{mother}/pages"), &env.alice, org,
            Some(json!({"template": "account_plan", "lang": "fr-FR"}))).await;
        assert_eq!(st, 201, "{page}");
        assert_eq!(page["title"], "Plan de compte — Groupe");
        let snap = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, format!(
            "SELECT snapshot FROM docs WHERE id = '{}'", page["id"].as_str().unwrap()))).await.unwrap().unwrap()
            .try_get::<Vec<u8>>("", "snapshot").unwrap();
        let text = String::from_utf8_lossy(&snap);
        for want in ["Plan de compte — Groupe", "Filiale nue", "Utilisateurs actuels 50", "Utilisateurs potentiels 5800"] {
            assert!(text.contains(want), "{want} missing");
        }
        assert!(!text.contains("{{"), "every placeholder filled");
        let (_, l) = call(&server, "GET", &format!("/api/v1/ontology/objects/{mother}/links"), &env.alice, org, None).await;
        assert!(l.to_string().contains("page_about"), "{l}");
        // A template of another type is refused.
        let (st, _) = call(&server, "POST", &format!("/api/v1/ontology/objects/{}/pages", p["id"].as_str().unwrap()), &env.alice, org,
            Some(json!({"template": "account_plan"}))).await;
        assert_eq!(st, 400);
    })
    .await;
}

/// web-presence.md D363: `web_presence` takes `website` and `has_website`
/// over from an org on `quali_watch` 1.2.0, objects and links in place.
#[tokio::test]
#[serial]
async fn web_presence_takes_websites_over() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        let (st, site) = object(&server, &env.alice, org, "website", "of.fr", json!({"root_url": "https://of.fr/", "domain": "of.fr"})).await;
        assert_eq!(st, 201, "{site}");
        // Back to the 1.2.0 layout: the two keys owned by `quali_watch`.
        for sql in [
            format!("UPDATE object_types SET pack_key = 'quali_watch' WHERE org_id = {org} AND key = 'website'"),
            format!("UPDATE link_types SET pack_key = 'quali_watch' WHERE org_id = {org} AND key = 'has_website'"),
            format!("DELETE FROM packs WHERE org_id = {org} AND key = 'web_presence'"),
            format!("UPDATE packs SET version = '1.2.0' WHERE org_id = {org} AND key = 'quali_watch'"),
        ] {
            env.db.execute_unprepared(&sql).await.unwrap();
        }
        install(&server, &env.alice, org, "quali_watch").await;
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/website", &env.alice, org, None).await;
        assert_eq!(t["pack_key"], "web_presence", "{t}");
        let (_, l) = call(&server, "GET", "/api/v1/ontology/link-types?limit=100", &env.alice, org, None).await;
        let site_link = l["results"].as_array().unwrap().iter().find(|x| x["def"]["key"] == "has_website").cloned().unwrap();
        assert_eq!(site_link["pack_key"], "web_presence");
        assert!(site_link["def"]["attributes"].to_string().contains("validated_by"), "{site_link}");
        let (st, o) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}", site["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!((st, o["properties"]["domain"].as_str()), (200, Some("of.fr")), "{o}");

        // D376: the candidate status left the link: a candidate is a proposal.
        assert!(!site_link["def"]["attributes"].to_string().contains("\"status\""), "{site_link}");

        // D368: the org's layer over the pack's settings, kept by reinstall.
        let url = "/api/v1/ontology/packs/web_presence/settings";
        let (st, p) = call(&server, "PATCH", url, &env.alice, org, Some(json!({"values": {"confirm_threshold": 70}}))).await;
        assert_eq!(st, 200, "{p}");
        let get = |p: &Value, k: &str| p["settings"].as_array().unwrap().iter().find(|s| s["key"] == k).cloned().unwrap();
        assert_eq!((get(&p, "confirm_threshold")["value"].clone(), get(&p, "confirm_threshold")["overridden"].clone()), (json!(70), json!(true)), "{p}");
        assert_eq!(get(&p, "propose_threshold")["value"], json!(40));
        for bad in [json!({"inconnu": 1}), json!({"confirm_threshold": 500}), json!({"confirm_threshold": "70"})] {
            let (st, e) = call(&server, "PATCH", url, &env.alice, org, Some(json!({"values": bad}))).await;
            assert_eq!(st, 400, "{e}");
        }
        // An upgrade rewrites what the org never edited and keeps the rest:
        // pw_score as an older pack wrote it, pw_lien edited by the org, the
        // first flow still at the pack's own (older) version.
        let fv = |name: &str| format!("SELECT id FROM functions WHERE org_id = {org} AND name = '{name}'");
        let flow_id = format!("SELECT id FROM flows WHERE org_id = {org} AND name = 'Web presence · find websites'");
        for sql in [
            format!("UPDATE function_versions SET code = code || E'\\n# older' WHERE function_id = ({})", fv("pw_score")),
            format!("INSERT INTO function_versions (created_at, updated_at, function_id, org_id, version_number, code, inputs, outputs, note, source_ref) SELECT now(), now(), function_id, org_id, version_number + 1, code || E'\\n# mine', inputs, outputs, 'my fix', 'manual:1' FROM function_versions WHERE function_id = ({}) ORDER BY version_number DESC LIMIT 1", fv("pw_link")),
            format!("UPDATE flow_versions SET graph = jsonb_set(graph, '{{nodes}}', '[]') WHERE flow_id = ({flow_id})"),
        ] {
            env.db.execute_unprepared(&sql).await.unwrap();
        }
        // D370: the org names and colours a value of a pack's enum.
        let (_, t) = call(&server, "GET", "/api/v1/ontology/types/website", &env.alice, org, None).await;
        let mut def = t["def"].clone();
        for p in def["properties"].as_array_mut().unwrap() {
            if p["key"] == "crawl_state" {
                p["labels"] = json!({"blocked": {"fr": "Bloqué par le site"}});
                p["colors"] = json!({"blocked": "red"});
            }
        }
        let (st, t2) = call(&server, "PUT", "/api/v1/ontology/types/website", &env.alice, org, Some(json!({"def": def, "expected_version": t["version"]}))).await;
        assert_eq!(st, 200, "{t2}");
        env.db.execute_unprepared(&format!("UPDATE packs SET version = '1.0.0' WHERE org_id = {org} AND key = 'web_presence'")).await.unwrap();
        let (st, up) = call(&server, "POST", "/api/v1/ontology/packs/web_presence/install", &env.alice, org, None).await;
        assert_eq!((st, up["kept"].clone()), (200, json!(["pw_link"])), "the org's own version is named");
        let (_, t3) = call(&server, "GET", "/api/v1/ontology/types/website", &env.alice, org, None).await;
        let state = t3["def"]["properties"].as_array().unwrap().iter().find(|p| p["key"] == "crawl_state").unwrap().clone();
        assert_eq!((state["labels"]["blocked"]["fr"].clone(), state["colors"]["blocked"].clone()), (json!("Bloqué par le site"), json!("red")), "kept across the upgrade: {state}");
        let shipped = pnex_backend::services::ontology::packs::shipped().into_iter().find(|p| p.key == "web_presence").unwrap();
        let code_of = |name: &str| shipped.functions.iter().find(|f| f.name == name).unwrap().code.clone();
        let latest = |sql: String| {
            let db = env.db.clone();
            async move {
                let r = db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, sql)).await.unwrap().unwrap();
                (r.try_get::<i64>("", "n").unwrap(), r.try_get::<String>("", "t").unwrap())
            }
        };
        let last_fn = |name: &str| format!("SELECT version_number AS n, code AS t FROM function_versions WHERE function_id = ({}) ORDER BY version_number DESC LIMIT 1", fv(name));
        assert_eq!(latest(last_fn("pw_score")).await, (2, code_of("pw_score")), "unedited function upgraded");
        assert!(latest(last_fn("pw_link")).await.1.ends_with("# mine"), "edited function kept");
        let (n, author) = latest(format!("SELECT version_number AS n, split_part(source_ref, '@', 1) AS t FROM flow_versions WHERE flow_id = ({flow_id}) ORDER BY version_number DESC LIMIT 1")).await;
        assert_eq!((n, author.as_str()), (2, "pack:web_presence"), "unedited flow upgraded");
        install(&server, &env.alice, org, "web_presence").await;
        assert_eq!(latest(last_fn("pw_score")).await.0, 2, "a same-version reinstall writes nothing");
        let in_force = pnex_backend::services::ontology::packs::org_settings(&env.db, org).await.unwrap();
        assert_eq!(in_force["web_presence.confirm_threshold"], json!(70), "kept across the upgrade");
        let (st, p) = call(&server, "PATCH", url, &env.alice, org, Some(json!({"values": {"confirm_threshold": null}}))).await;
        assert_eq!((st, get(&p, "confirm_threshold")["value"].clone(), get(&p, "confirm_threshold")["overridden"].clone()), (200, json!(80), json!(false)));
        let (st, _) = call(&server, "PATCH", "/api/v1/ontology/packs/maintenance/settings", &env.alice, org, Some(json!({"values": {}}))).await;
        assert_eq!(st, 404, "not installed");
        // The org's edits stay listed, and it can take the pack's version.
        let (_, list) = call(&server, "GET", "/api/v1/ontology/packs?limit=100", &env.alice, org, None).await;
        let pw = list["results"].as_array().unwrap().iter().find(|p| p["key"] == "web_presence").unwrap().clone();
        assert_eq!(pw["kept"], json!(["pw_link"]), "{pw}");
        let take = "/api/v1/ontology/packs/web_presence/take";
        let (st, e) = call(&server, "POST", take, &env.alice, org, Some(json!({"names": ["pw_score"]}))).await;
        assert_eq!(st, 400, "not edited: {e}");
        let (st, p) = call(&server, "POST", take, &env.alice, org, Some(json!({"names": ["pw_link"]}))).await;
        assert_eq!((st, p.get("kept").cloned()), (200, None), "{p}");
        assert_eq!(latest(last_fn("pw_link")).await.1, code_of("pw_link"), "the pack's version");
        // A function of the org that only shares a pack function's name is
        // its own: never listed as edited.
        let fid: i64 = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, fv("pw_link"))).await.unwrap().unwrap().try_get("", "id").unwrap();
        env.db.execute_unprepared(&format!("UPDATE function_versions SET note = 'mine', code = code || 'x' WHERE function_id = {fid}")).await.unwrap();
        let (_, list) = call(&server, "GET", "/api/v1/ontology/packs?limit=100", &env.alice, org, None).await;
        let pw = list["results"].as_array().unwrap().iter().find(|p| p["key"] == "web_presence").unwrap().clone();
        assert_eq!(pw.get("kept"), None, "{pw}");
    })
    .await;
}

/// crm.md D335: the legal announcements of followed accounts
/// become signals linked to them, decoded, never reset once decided.
#[tokio::test]
#[serial]
async fn legal_announcements_become_signals() {
    with_app(|server, env| async move {
        use axum::extract::Query;
        use axum::routing::get;
        use std::collections::HashMap;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "prospecting_b2b_fr").await;
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let records = move |Query(q): Query<HashMap<String, String>>| {
            let seen = seen.clone();
            async move {
                let w = q.get("where").cloned().unwrap_or_default();
                seen.lock().unwrap().push(w.clone());
                let results = if w.contains("\"429853351\"") {
                    vec![
                        json!({"id": "B20260114713", "registre": ["429853351", "429 853 351"], "commercant": "MECAWORKS FRANCE",
                               "familleavis": "modification", "familleavis_lib": "Modifications diverses", "typeavis_lib": "Avis initial",
                               "dateparution": "2026-06-18", "url_complete": "https://www.bodacc.fr/a/B20260114713",
                               "modificationsgenerales": "{\"descriptif\": \"modification survenue sur le capital (augmentation)\"}",
                               "jugement": null, "acte": null}),
                        json!({"id": "A2026000001", "registre": ["429853351"], "commercant": "MECAWORKS FRANCE",
                               "familleavis": "creation", "familleavis_lib": "Créations", "typeavis_lib": "Avis initial",
                               "dateparution": "2026-09-01", "url_complete": "https://www.bodacc.fr/a/A2026000001",
                               "modificationsgenerales": null, "jugement": null, "acte": null}),
                    ]
                } else {
                    vec![]
                };
                axum::Json(json!({"total_count": results.len(), "results": results}))
            }
        };
        let app = axum::Router::new()
            .route("/api/explore/v2.1/catalog/datasets/annonces-commerciales/records", get(records));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("bodacc-datadila.opendatasoft.com", &base);
        let (_, meca) = object(&server, &env.alice, org, "organization", "MECAWORKS FRANCE", json!({"siren": "429853351", "account_status": "customer"})).await;
        object(&server, &env.alice, org, "organization", "Inconnue", json!({"siren": "999999999"})).await;  // english-guard: allow (French source data)

        let run = || async {
            let r = run_pipeline(&server, &env.alice, org, "Legal announcements (BODACC)", 300).await;
            assert_eq!(r["state"], "done", "{r}");
        };
        run().await;
        // Followed accounts only: the unknown company is not asked about.
        assert_eq!(asked.lock().unwrap().len(), 1, "{:?}", asked.lock().unwrap());
        let notice = props_of(&env.db, org, "sales_signal", "ref", "B20260114713").await;
        assert_eq!((notice["kind"].as_str(), notice["state"].as_str()), (Some("legal_notice"), Some("to_validate")), "{notice}");
        assert_eq!(notice["excerpt"], "modification survenue sur le capital (augmentation)");  // english-guard: allow (French source data)
        assert_eq!(notice["summary"], "Modifications diverses — Avis initial");
        let opening = props_of(&env.db, org, "sales_signal", "ref", "A2026000001").await;
        assert_eq!(opening["kind"], "new_establishment", "{opening}");
        let (_, l) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/links", meca["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert!(l.to_string().matches("signal_about").count() >= 2, "{l}");

        // A human retains it; the next run leaves that alone.
        env.db.execute_unprepared(&format!(
            "UPDATE objects SET properties = properties || '{{\"state\": \"retained\"}}' WHERE org_id = {org} AND properties ->> 'ref' = 'B20260114713'")).await.unwrap();
        run().await;
        let notice = props_of(&env.db, org, "sales_signal", "ref", "B20260114713").await;
        assert_eq!(notice["state"], "retained");
    })
    .await;
}

/// The register lists a company's sites for its name, never its SIREN: the
/// sites of a followed account come from a search by title, namesakes and
/// closed sites left out.
#[tokio::test]
#[serial]
async fn the_sites_of_a_followed_account_come_from_a_search_by_name() {
    with_app(|server, env| async move {
        use axum::extract::Query;
        use axum::routing::get;
        use sea_orm::Statement;
        use std::collections::HashMap;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "prospecting_b2b_fr").await;
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = asked.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let site = |siret: &str, state: &str| json!({
            "siret": siret, "etat_administratif": state, "est_siege": false, "date_creation": "2026-10-20",
            "latitude": "45.76", "longitude": "4.83", "tranche_effectif_salarie": "12",
            "adresse": "12 RUE DE LA REPUBLIQUE 69002 LYON"});
        let results = json!({"results": [
            {"siren": "429853351", "nom_complet": "MECAWORKS FRANCE", "nombre_etablissements_ouverts": 240,
             "matching_etablissements": [site("42985335100022", "A"), site("42985335100030", "F")]},
            {"siren": "111111111", "nom_complet": "MECAWORKS FRANCE BIS",
             "matching_etablissements": [site("11111111100011", "A")]},
        ]});
        let search = move |Query(q): Query<HashMap<String, String>>| {
            seen.lock().unwrap().push(q.get("q").cloned().unwrap_or_default());
            let results = results.clone();
            async move { axum::Json(results) }
        };
        let app = axum::Router::new().route("/search", get(search));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("recherche-entreprises.api.gouv.fr", &base);
        let (_, account) = object(&server, &env.alice, org, "organization", "MECAWORKS FRANCE",
            json!({"siren": "429853351", "account_status": "customer"})).await;
        object(&server, &env.alice, org, "organization", "Unfollowed", json!({"siren": "999999999"})).await;

        let r = run_pipeline(&server, &env.alice, org, "Establishments (company register)", 300).await;
        assert_eq!(r["state"], "done", "{r}");

        assert_eq!(*asked.lock().unwrap(), vec!["MECAWORKS FRANCE".to_string()], "the name, of followed accounts only");
        let open = props_of(&env.db, org, "map_pin", "siret", "42985335100022").await;
        assert_eq!((open["created_on"].as_str(), open["administrative_state"].as_str()), (Some("2026-10-20"), Some("active")), "{open}");
        assert_eq!(open["address"].as_str(), Some("12 RUE DE LA REPUBLIQUE 69002 LYON"), "the register's address");
        let (_, l) = call(&server, "GET", &format!("/api/v1/ontology/objects/{}/links", account["id"].as_str().unwrap()), &env.alice, org, None).await;
        assert!(l.to_string().contains("establishment_of"), "{l}");
        let pins = |siret: &'static str| {
            let db = env.db.clone();
            async move {
                db.query_one_raw(Statement::from_string(sea_orm::DatabaseBackend::Postgres, format!(
                    "SELECT count(*)::bigint AS n FROM objects WHERE org_id = {org} AND properties ->> 'siret' = '{siret}'")))
                    .await.unwrap().unwrap().try_get::<i64>("", "n").unwrap()
            }
        };
        assert_eq!(pins("42985335100030").await, 0, "a closed site is not brought in");
        // The register's total shows when the 100 sites read are not all of them.
        let followed = props_of(&env.db, org, "organization", "siren", "429853351").await;
        assert_eq!((followed["open_sites"].as_f64(), followed["account_status"].as_str()), (Some(240.0), Some("customer")), "{followed}");
        assert_eq!(pins("11111111100011").await, 0, "a namesake's site is not brought in");
    })
    .await;
}

/// Meetings: a debrief page filled from the meeting, and the coaching tree
/// of a playbook criterion counting the meetings that covered it.
#[tokio::test]
#[serial]
async fn meeting_debrief_and_coaching() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        // Installs beside the partner watch, whose `covers` is another link.
        install(&server, &env.alice, org, "quali_watch").await;
        install(&server, &env.alice, org, "prospecting_b2b").await;
        install(&server, &env.alice, org, "prospecting_b2b_fr").await;
        let mk = |t: &'static str, title: &'static str, props: Value| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                let (st, o) = object(server, &token, org, t, title, props).await;
                assert_eq!(st, 201, "{o}");
                o["id"].as_str().unwrap().to_string()
            }
        };
        let account = mk("organization", "Usine Nord", json!({"account_status": "prospect"})).await;
        let meeting = mk("meeting", "Découverte Usine Nord", json!({"status": "held", "purpose": "Découverte", "date": "2026-10-20T09:00:00Z"})).await;
        let director = mk("person", "Directrice d'usine", json!({"persona": "decision_maker"})).await;
        let criterion = mk("coaching_criterion", "Faire parler du turnover", json!({"persona": "sponsor", "active": true})).await;
        let link = |kind: &str, from: &str, to: &str, attrs: Value| json!({"link_type": kind, "source_id": from, "target_id": to, "attributes": attrs});
        for body in [
            link("meeting_with", &meeting, &account, json!({})),
            link("takes_part_in", &director, &meeting, json!({"side": "customer"})),
            link("covered", &meeting, &criterion, json!({"comment": "abordé en fin de rendez-vous"})),
        ] {
            let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(body)).await;
            assert_eq!(st, 201, "{r}");
        }
        let (st, page) = call(&server, "POST", &format!("/api/v1/ontology/objects/{meeting}/pages"), &env.alice, org,
            Some(json!({"template": "meeting_debrief"}))).await;
        assert_eq!(st, 201, "{page}");
        let snap = env.db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, format!(
            "SELECT snapshot FROM docs WHERE id = '{}'", page["id"].as_str().unwrap()))).await.unwrap().unwrap()
            .try_get::<Vec<u8>>("", "snapshot").unwrap();
        let text = String::from_utf8_lossy(&snap);
        for want in ["Usine Nord", "Directrice d'usine", "side: customer", "Faire parler du turnover", "abordé en fin de rendez-vous"] {
            assert!(text.contains(want), "{want} missing");
        }
        let (st, h) = call(&server, "GET", &format!("/api/v1/ontology/objects/{criterion}/hierarchy?key=coaching"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{h}");
        let titles: Vec<&str> = h["nodes"].as_array().unwrap().iter().map(|n| n["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["Faire parler du turnover", "Découverte Usine Nord", "Usine Nord"]);
        assert!(h["counts"].to_string().contains("\"held\""), "{h}");
    })
    .await;
}

/// GLEIF and Wikidata, answering for the reference companies only.
async fn mock_registers() -> String {
    use axum::extract::Query;
    use axum::routing::get;
    use std::collections::HashMap;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let none =
        |rel: &str| json!({"data": {"type": "reporting-exceptions", "id": format!("x|{rel}")}});
    let parent = |lei: &str| json!({"data": {"type": "lei-records", "id": lei}});
    let record = |lei: &str, name: &str, siren: &str, rels: Value| {
        json!({
        "type": "lei-records", "id": lei,
        "attributes": {"lei": lei, "entity": {"legalName": {"name": name}, "registeredAs": siren,
            "jurisdiction": "FR", "legalAddress": {"country": "FR"}}},
        "relationships": rels})
    };
    let meca_dev = record(
        "969500ST98AQCLGNQS21",
        "MECA DEV",
        "513 149 161",
        json!({"direct-parent": none("d"), "ultimate-parent": none("u")}),
    );
    let meca = record(
        "969500YMMRBQ5N157D72",
        "MECAWORKS FRANCE",
        "429853351",
        json!({"direct-parent": parent("969500ST98AQCLGNQS21"), "ultimate-parent": parent("969500ST98AQCLGNQS21")}),
    );
    let gleif = move |Query(q): Query<HashMap<String, String>>| {
        let (meca, meca_dev) = (meca.clone(), meca_dev.clone());
        async move {
            let data = match (
                q.get("filter[entity.registeredAs]").map(String::as_str),
                q.get("filter[owns]").map(String::as_str),
            ) {
                (Some("429853351"), _) => vec![meca],
                (Some("513149161"), _) => vec![meca_dev.clone()],
                (_, Some("969500YMMRBQ5N157D72")) => vec![meca_dev],
                _ => vec![],
            };
            axum::Json(json!({"data": data}))
        }
    };
    // The children of a group: one French, one foreign.
    let child = |lei: &str, name: &str, siren: &str, country: &str| {
        json!({"type": "lei-records", "id": lei,
        "attributes": {"lei": lei, "entity": {"legalName": {"name": name}, "registeredAs": siren,
            "jurisdiction": country, "legalAddress": {"country": country}}}})
    };
    let children = json!({"data": [
        child("9695009SWRDI8V543M27", "GLOBEX WORKS FRANCE", "592 027 312", "FR"),
        child("549300R3ARWT4SSSRB09", "GLOBEX BOOSTERS", "0432.618.812", "BE"),
    ]});
    let direct_children = move |axum::extract::Path(lei): axum::extract::Path<String>| {
        let children = children.clone();
        async move {
            axum::Json(if lei == "969500UIC89GT3UL7L24" {
                children
            } else {
                json!({"data": []})
            })
        }
    };
    let b = |dir: &str, siren: &str, label: &str| {
        json!({
        "dir": {"value": dir}, "self_siren": {"value": "732829320"},
        "other_siren": {"value": siren}, "otherLabel": {"value": label}})
    };
    let wd = move |Query(q): Query<HashMap<String, String>>| async move {
        let text = q.get("query").cloned().unwrap_or_default();
        let rows = if text.contains("lane") {
            if text.contains("\"732829320\"") {
                vec![
                    json!({"lane": {"value": "child_item"}, "self_siren": {"value": "732829320"},
                        "qid": {"value": "Q111"}, "otherLabel": {"value": "GX Engines"}, "iso": {"value": "US"}}),
                    json!({"lane": {"value": "child_lei"}, "self_siren": {"value": "732829320"}, "qid": {"value": "Q222"},
                        "lei": {"value": "5493001KJTIIGC8Y1R12"}, "otherLabel": {"value": "Globex Canada"}, "iso": {"value": "CA"}}),
                ]
            } else {
                vec![]
            }
        } else if text.contains("\"732829320\"") {
            vec![
                b("child", "414815217", "Globex Aircraft Engines"),
                b("parent", "130004989", "Agence des participations de l'État"),
            ]
        } else {
            vec![]
        };
        axum::Json(json!({"results": {"bindings": rows}}))
    };
    let app = axum::Router::new()
        .route("/api/v1/lei-records", get(gleif))
        .route(
            "/api/v1/lei-records/{lei}/direct-children",
            get(direct_children),
        )
        .route(
            "/api/v1/lei-records/{lei}/ultimate-children",
            get(|| async { axum::Json(json!({"data": []})) }),
        )
        .route("/sparql", get(wd));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// crm.md D329: the B2B pack extends the company types and its
/// commercial group follows subsidiaries, under each of their parents.
#[tokio::test]
#[serial]
async fn prospecting_pack_maps_a_commercial_group() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "prospecting_b2b").await;
        let (st, e) = object(&server, &env.alice, org, "organization", "Bad", json!({"account_status": "lead"})).await;
        assert_eq!(st, 400, "{e}");
        let (st, m) = object(&server, &env.alice, org, "organization", "Mother", json!({"lei": "529900T8BM49AURSDO55", "country": "DE", "account_status": "customer"})).await;
        assert_eq!(st, 201, "{m}");
        let (_, f) = object(&server, &env.alice, org, "organization", "Filiale FR", json!({"country": "FR", "activity_code": "28.41", "account_status": "prospect"})).await;
        let (_, g) = object(&server, &env.alice, org, "organization", "Usine Lyon SAS", json!({"country": "FR", "headcount_min": 250, "headcount_max": 499})).await;
        let (mid, fid, gid) = (m["id"].as_str().unwrap(), f["id"].as_str().unwrap(), g["id"].as_str().unwrap());
        // D331: a direct and an ultimate parent coexist, each with its nature.
        for (from, to, nature) in [(fid, mid, "direct_consolidation"), (gid, fid, "direct_consolidation"), (gid, mid, "ultimate_consolidation")] {
            let body = json!({"link_type": "subsidiary_of", "source_id": from, "target_id": to, "attributes": {"nature": nature, "source": "gleif.org"}});
            let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(body)).await;
            assert_eq!(st, 201, "{r}");
        }
        let (st, h) = call(&server, "GET", &format!("/api/v1/ontology/objects/{mid}/hierarchy?key=sales_group"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{h}");
        let nodes: Vec<(&str, u64)> = h["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| (n["title"].as_str().unwrap(), n["depth"].as_u64().unwrap()))
            .collect();
        assert_eq!(nodes[0], ("Mother", 0));
        for n in [("Filiale FR", 1), ("Usine Lyon SAS", 2), ("Usine Lyon SAS", 1)] {
            assert!(nodes.contains(&n), "{n:?} in {nodes:?}");
        }
    })
    .await;
}

const MAPPING: &str = r#"
key: network
name: Partner network
objects:
  - as: org
    type: organization
    key: siren
    title: raison_sociale
    properties:
      siren: { from: siret, convert: [digits, "left:9"] }
  - as: cert
    type: certification
    key: code
    create: false
    properties:
      code: { from: code_certification, convert: [trim, upper] }
links:
  - type: accredited_for
    from: org
    to: cert
    valid_from: { from: date_debut_habilitation, convert: ["date:%d/%m/%Y"] }
    attributes:
      scope: { from: perimetre, convert: [{enum: {les_deux: both, preparation: preparation, evaluation: assessment}}] }
      declared_fc: { from: declaree_france_competences, convert: [{enum: {oui: "true", non: "false"}}] }
"#;

/// The org pipeline `name` writing objects from the Table `table` (D1050).
async fn objects_pipeline(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    name: &str,
    table: &str,
    snapshot: bool,
) -> String {
    let document = common::objects_pipeline(table, MAPPING, snapshot);
    common::create_pipeline(server, token, org, name, &document).await
}

/// What a probe of the pipeline `id` would write, nothing written (D944).
async fn probe(server: &axum_test::TestServer, token: &str, org: i64, id: &str) -> Value {
    let (_, p) = call(
        server,
        "GET",
        &format!("/api/v1/pipelines/{id}"),
        token,
        org,
        None,
    )
    .await;
    let (st, p) = call(
        server,
        "POST",
        "/api/v1/pipelines/probe",
        token,
        org,
        Some(json!({ "document": p["document"], "step": "rows", "pipeline_id": id })),
    )
    .await;
    assert_eq!(st, 200, "{p}");
    p["objects"].clone()
}

/// Partners that never change: a closure stays under the share a run may close.
fn with_fillers(csv: &str) -> String {
    let mut all = csv.trim_end().to_string();
    for i in 0..20 {
        all.push_str(&format!(
            "\n{}00012;Filler {i};RNCP12345;preparation;01/02/2024;oui",
            200_000_000 + i
        ));
    }
    all.push('\n');
    all
}

#[tokio::test]
#[serial]
async fn objects_probe_run_and_close_missing_links() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        for code in ["RNCP12345", "RS6789"] {
            let (st, r) = object(&server, &env.alice, org, "certification", code, json!({"code": code})).await;
            assert_eq!(st, 201, "{r}");
        }
        let csv = "siret;raison_sociale;code_certification;perimetre;date_debut_habilitation;declaree_france_competences\n\
                   123 456 789 00012;ACME;rncp12345;les_deux;01/02/2024;oui\n\
                   123456789 00012;ACME;RS6789;evaluation;01/03/2024;non\n\
                   987654321 00011;Beta;RS0000;preparation;01/03/2024;oui\n";
        common::load_table(&server, &env.alice, org, "reseau", csv.as_bytes()).await;
        let id = objects_pipeline(&server, &env.alice, org, "Réseau", "reseau", true).await;
        // A probe with an unknown certification lists the error; a run is refused.
        let p = probe(&server, &env.alice, org, &id).await;
        assert_eq!(p["errors"][0]["row"], 3, "{p}");
        assert_eq!(p["errors"][0]["column"], "code_certification");
        assert_eq!(p["errors"][0]["token"], "unknown_key");
        let r = run_pipeline(&server, &env.alice, org, "Réseau", 600).await;
        assert_eq!((r["state"].as_str(), r["code"].as_str()), (Some("failed"), Some("import-has-errors")), "{r}");

        let csv = with_fillers(&csv.lines().take(3).collect::<Vec<_>>().join("\n"));
        common::load_table(&server, &env.alice, org, "reseau", csv.as_bytes()).await;
        let p = probe(&server, &env.alice, org, &id).await;
        assert_eq!(p["counts"]["created"], 21, "{p}");
        assert_eq!(p["counts"]["links_opened"], 22, "{p}");
        // R2: a viewer runs nothing and deletes nothing.
        personal_org(&server, &env.bob).await;
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "POST", &format!("/api/v1/pipelines/{id}/runs"), &env.bob, org, None).await;
        assert_eq!(st, 403);
        let (st, _) = call(&server, "DELETE", &format!("/api/v1/pipelines/{id}"), &env.bob, org, None).await;
        assert_eq!(st, 403);

        let r = run_pipeline(&server, &env.alice, org, "Réseau", 600).await;
        assert_eq!(r["state"], "done", "{r}");
        let row = env.db.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!("SELECT count(*)::bigint AS n FROM resource_edges WHERE org_id = {org} \
                     AND relation = 'accredited_for' AND valid_to IS NULL AND source_ref = 'pipeline:{id}'"),
        )).await.unwrap().unwrap();
        assert_eq!(row.try_get::<i64>("", "n").unwrap(), 22);

        // Same rows again: nothing to do.
        common::load_table(&server, &env.alice, org, "reseau", csv.as_bytes()).await;
        let r = run_pipeline(&server, &env.alice, org, "Réseau", 600).await;
        let c = written(&r);
        assert_eq!((c["created"].clone(), c["updated"].clone(), c["links_opened"].clone(), c["closed"].clone()), (json!(0), json!(0), json!(0), json!(0)), "{r}");

        // A row gone from a snapshot closes its accreditation, a changed
        // scope updates the link, a new title updates the object.
        let csv2 = with_fillers("siret;raison_sociale;code_certification;perimetre;date_debut_habilitation;declaree_france_competences\n\
                    123456789 00012;ACME Formation;RNCP12345;preparation;01/02/2024;oui\n");
        common::load_table(&server, &env.alice, org, "reseau", csv2.as_bytes()).await;
        let r = run_pipeline(&server, &env.alice, org, "Réseau", 600).await;
        assert_eq!(r["state"], "done", "{r}");
        let c = written(&r);
        assert_eq!((c["closed"].clone(), c["links_updated"].clone(), c["updated"].clone()), (json!(1), json!(1), json!(1)), "{r}");
        let row = env.db.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!("SELECT count(*)::bigint AS n FROM resource_edges WHERE org_id = {org} \
                     AND relation = 'accredited_for' AND valid_to IS NOT NULL"),
        )).await.unwrap().unwrap();
        assert_eq!(row.try_get::<i64>("", "n").unwrap(), 1, "closed, never deleted");
    })
    .await;
}

/// partners.md D424: an upgrade rewrites the pipelines the pack copied from
/// its imports (D1050) that the org left as is, keeps the edited ones (named,
/// with what differs), and taking the pack's version keeps the org's schedule.
#[tokio::test]
#[serial]
async fn pack_upgrade_follows_untouched_copies() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        let (rs, rncp) = ("CPF catalogue · RS certifications", "CPF catalogue · RNCP certifications");
        let sql = |s: String| { let db = env.db.clone(); async move { db.execute_unprepared(&s).await.unwrap(); } };
        // RS as an older pack wrote it; RNCP edited by the org, scheduled.
        sql(format!("UPDATE pipelines SET document = replace(document, 'RS certifications', 'old RS'), \
                     pack_written = jsonb_build_object('written', replace(pack_written ->> 'written', 'RS certifications', 'old RS')) \
                     WHERE org_id = {org} AND name = '{rs}'")).await;
        sql(format!("UPDATE pipelines SET document = replace(document, 'RNCP certifications', 'my RNCP'), \
                     recurrence = '{{\"start\": \"2026-01-01\", \"every\": 1, \"unit\": \"week\"}}' \
                     WHERE org_id = {org} AND name = '{rncp}'")).await;
        let mapping_of = |name: &'static str| {
            let db = env.db.clone();
            async move {
                let r = db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres,
                    format!("SELECT document, recurrence, version FROM pipelines WHERE org_id = {org} AND name = '{name}'"))).await.unwrap().unwrap();
                (r.try_get::<String>("", "document").unwrap(), r.try_get::<Option<Value>>("", "recurrence").unwrap(), r.try_get::<i32>("", "version").unwrap())
            }
        };
        let (_, _, rs_version) = mapping_of(rs).await;
        // D359: the pack's retired ingestion flow, as 1.4.0 left it, and a
        // flow of the org holding the retired node.
        use pnex_backend::models::_entities::{flow_versions, flows};
        use sea_orm::{ActiveModelTrait, Set};
        let retired = json!({"nodes": [{"id": "resolve", "kind": "ingest", "config": {"step": "source_resolve"}}]});
        let mut ids = Vec::new();
        for (name, source) in [("Ingestion France Compétences", "pack:quali_watch@1.4.0"), ("Mine", "manual:1")] {
            let f = flows::ActiveModel { name: Set(name.into()), status: Set("draft".into()), org_id: Set(org), ..Default::default() }
                .insert(&env.db).await.unwrap();
            flow_versions::ActiveModel { source_ref: Set(source.into()), flow_id: Set(f.id), version_number: Set(1), graph: Set(retired.clone()),
                ..Default::default() }
                .insert(&env.db).await.unwrap();
            ids.push(f.id);
        }
        let (st, body) = call(&server, "POST", &format!("/api/v1/flows/{}/deploy", ids[1]), &env.alice, org, Some(json!({}))).await;
        assert_eq!(st, 400, "{body}");
        let v = &body["errors"]["violations"][0];
        assert_eq!((v["code"].as_str(), v["args"]["kind"].as_str()), (Some("flow-node-retired"), Some("ingest")), "{body}");
        sql(format!("UPDATE packs SET version = '1.0.0' WHERE org_id = {org} AND key = 'quali_watch'")).await;
        let (st, up) = call(&server, "POST", "/api/v1/ontology/packs/quali_watch/install", &env.alice, org, None).await;
        assert_eq!(st, 200, "{up}");
        assert_eq!((up["kept"].clone(), up["differs"].clone()), (json!([rncp]), json!({rncp: ["name"]})), "{up}");
        let (yaml, _, v) = mapping_of(rs).await;
        assert!(yaml.contains("RS certifications") && v == rs_version + 1, "untouched copy upgraded: {yaml}");
        let (yaml, recurrence, _) = mapping_of(rncp).await;
        assert!(yaml.contains("my RNCP"), "edited copy kept");
        let left = |id: i64| { let db = env.db.clone(); async move {
            db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres,
                format!("SELECT 1 AS x FROM flows WHERE id = {id}"))).await.unwrap().is_some() } };
        assert!(!left(ids[0]).await, "the pack's untouched retired flow is gone");
        assert!(left(ids[1]).await, "the org's own flow stays");
        // Taking the pack's version keeps the org's schedule.
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/quali_watch/take", &env.alice, org, Some(json!({"names": [rncp]}))).await;
        assert_eq!((st, p.get("kept").cloned()), (200, None), "{p}");
        let (yaml, kept_recurrence, _) = mapping_of(rncp).await;
        assert!(yaml.contains("RNCP certifications"), "the pack's version: {yaml}");
        assert_eq!(kept_recurrence, recurrence);
        assert!(recurrence.is_some());
    })
    .await;
}

/// A few thousand records write in seconds: the write loads the schema
/// once, not per object and per link (an N+1 that made a 42k-row file
/// outlast its flow step), and in bulk (D347): above the old 50,000-row
/// cap, creations then updates.
#[tokio::test]
#[serial]
async fn objects_write_thousands_of_records_quickly() {
    with_app(|server, env| async move {
        const ROWS: usize = 60_000;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        for i in 0..20 {
            let code = format!("RNCP{i:05}");
            let (st, r) = object(&server, &env.alice, org, "certification", &code, json!({"code": code})).await;
            assert_eq!(st, 201, "{r}");
        }
        let csv_of = |name: &str| {
            let mut csv = String::from("siret;raison_sociale;code_certification;perimetre;date_debut_habilitation;declaree_france_competences\n");
            for i in 0..ROWS {
                csv.push_str(&format!("{}00012;{name} {i};RNCP{:05};les_deux;01/02/2024;oui\n", 100_000_000 + i, i % 20));
            }
            csv
        };
        common::load_table(&server, &env.alice, org, "bulk", csv_of("Org").as_bytes()).await;
        objects_pipeline(&server, &env.alice, org, "Bulk", "bulk", false).await;

        // Shared CI runners vary sevenfold (191 s, then 421 s for ~60 s
        // here): the bound that catches a write per row holds locally.
        let bound = std::time::Duration::from_secs(if std::env::var("CI").is_ok() { 900 } else { 300 });
        let started = std::time::Instant::now();
        // Budgets match the CI bound (900 s): a slow runner must fail on it, not on a poll count.
        let r = run_pipeline(&server, &env.alice, org, "Bulk", 9000).await;
        let took = started.elapsed();
        assert_eq!(r["state"], "done", "{r}");
        let c = written(&r);
        assert_eq!((c["created"].clone(), c["links_opened"].clone()), (json!(ROWS), json!(ROWS)), "{r}");
        eprintln!("wrote {ROWS} records + {ROWS} links in {took:?}");
        assert!(took < bound, "write took {took:?}");

        // Every title changes: one bulk update.
        common::load_table(&server, &env.alice, org, "bulk", csv_of("Firm").as_bytes()).await;
        let started = std::time::Instant::now();
        let r = run_pipeline(&server, &env.alice, org, "Bulk", 9000).await;
        let took = started.elapsed();
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(written(&r)["updated"], ROWS, "{r}");
        eprintln!("updated {ROWS} records in {took:?}");
        assert!(took < bound, "update took {took:?}");
        let row = env.db.query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!("SELECT count(*)::bigint AS n FROM objects WHERE org_id = {org} \
                     AND title LIKE 'Firm %' AND version = 2 AND valid_to IS NULL"),
        )).await.unwrap().unwrap();
        assert_eq!(row.try_get::<i64>("", "n").unwrap(), ROWS as i64);
    })
    .await;
}

/// A pack import copied into an org pipeline runs its steps on "Run now"
/// (pipelines.md D344, D1050): the zip fetched, extracted, filtered, then
/// written as a Table and as objects.
#[tokio::test]
#[serial]
async fn pack_pipeline_copy_runs_its_own_steps() {
    with_app(|server, env| async move {
        use sea_orm::Statement;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        empty_staging(org).await;
        let zip = std::sync::Arc::new(std::sync::Mutex::new(fc_zip(&fc_partners(&[]))));
        let base = mock_datagouv(zip.clone()).await;
        unsafe { std::env::set_var("PNEX_DATAGOUV_API_URL", format!("{base}/api/1")) };
        let q = |sql: String| {
            env.db.query_one_raw(Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                sql,
            ))
        };

        // A file import reads the Table named after it, where the member sends the file.
        let (sheet_id, _) =
            pipeline_named(&server, &env.alice, org, "Partner network (sheet)").await;
        let (_, sheet) = call(
            &server,
            "GET",
            &format!("/api/v1/pipelines/{sheet_id}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(
            sheet["document"]
                .as_str()
                .unwrap()
                .contains("\"source\": \"Partner network (sheet)\""),
            "{sheet}"
        );

        // D359: the pack ships the certifiers import with its steps; the followed
        // certifiers come from the pack setting. D575: one schedule, on the last
        // copy, and the others run first in the order they need.
        let (certifiers, _) =
            pipeline_named(&server, &env.alice, org, "France Compétences · certifiers").await;
        let (_, p) = call(
            &server,
            "GET",
            &format!("/api/v1/pipelines/{certifiers}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(p["next_run_at"].is_null(), "{p}");
        let (last, _) = pipeline_named(
            &server,
            &env.alice,
            org,
            "France Compétences · RS sheets (XML)",
        )
        .await;
        let (_, p) = call(
            &server,
            "GET",
            &format!("/api/v1/pipelines/{last}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(p["next_run_at"].is_string(), "{p}");
        let (st, plan) = call(
            &server,
            "GET",
            &format!("/api/v1/data-builds/plan?target_kind=pipeline&target_id={last}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{plan}");
        let names: Vec<&str> = plan["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "France Compétences · certifiers",
                "France Compétences · sheets",
                "France Compétences · partners",
                "France Compétences · skill blocks",
                "France Compétences · RS sheets (XML)"
            ]
        );
        let (st, p) = call(
            &server,
            "PATCH",
            "/api/v1/ontology/packs/quali_watch/settings",
            &env.alice,
            org,
            Some(json!({"values": {"certifiers": "80259488700019"}})),
        )
        .await;
        assert_eq!(st, 200, "{p}");

        // R2: a viewer starts nothing.
        personal_org(&server, &env.bob).await;
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "viewer",
        )
        .await;
        let (st, _) = call(
            &server,
            "POST",
            &format!("/api/v1/pipelines/{certifiers}/runs"),
            &env.bob,
            org,
            None,
        )
        .await;
        assert_eq!(st, 403);

        let r = run_pipeline(
            &server,
            &env.alice,
            org,
            "France Compétences · certifiers",
            600,
        )
        .await;
        assert_eq!(r["state"], "done", "{r}");
        assert_eq!(
            rows_of(&r, "write"),
            Some(2),
            "the client's certifications only: {r}"
        );
        // History shows the run's steps, in order.
        let names: Vec<&str> = r["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["step"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "fetch",
                "extract",
                "fetch",
                "unpack",
                "read",
                "enumerate",
                "sql",
                "write",
                "write"
            ],
            "{r}"
        );
        let links = format!(
            "SELECT count(*)::bigint AS n FROM resource_edges WHERE org_id = {org} \
            AND relation = 'holds' AND valid_to IS NULL"
        );
        assert_eq!(count(q(links).await.unwrap()), 2);
        // Journaled under the run, the staging emptied at its end.
        let steps = format!(
            "SELECT count(*)::bigint AS n FROM ingest_steps WHERE org_id = {org} \
            AND node_id = 'pipeline:{certifiers}' AND run_id = '{}'",
            r["id"].as_str().unwrap()
        );
        assert_eq!(count(q(steps).await.unwrap()), 9);
        // The table other pipelines read is kept.
        let table = format!(
            "SELECT count(*)::bigint AS n FROM dataset_transactions t \
            JOIN datasets d ON d.id = t.dataset_id \
            WHERE t.org_id = {org} AND d.name = 'fc_certifiers' AND t.state = 'committed'"
        );
        assert_eq!(count(q(table).await.unwrap()), 1);
        let live = format!(
            "SELECT count(*)::bigint AS n FROM ingest_steps WHERE org_id = {org} \
            AND node_id = 'pipeline:{certifiers}' AND purged_at IS NULL AND keys <> '[]'::jsonb \
            AND (keep_until IS NULL OR keep_until <= now())"
        );
        assert_eq!(count(q(live).await.unwrap()), 0);

        // A failed step: the run keeps its code and arguments, and shows
        // where it stopped.
        *zip.lock().unwrap() = fc_zip_of(
            FC_STANDARD,
            &FC_CERTIFIERS.replace("Nom_Certificateur", "Nom"),
            &fc_partners(&[]),
        );
        let r = run_pipeline(
            &server,
            &env.alice,
            org,
            "France Compétences · certifiers",
            600,
        )
        .await;
        assert_eq!(
            (r["state"].as_str(), r["code"].as_str()),
            (Some("failed"), Some("import-schema-changed")),
            "{r}"
        );
        assert!(
            r["args"]["columns"]
                .as_str()
                .unwrap()
                .contains("Nom_Certificateur"),
            "{r}"
        );
        let last = r["steps"].as_array().unwrap().last().unwrap();
        assert_eq!(
            (last["step"].as_str(), last["port"].as_u64()),
            (Some("read"), Some(1)),
            "{r}"
        );

        unsafe { std::env::remove_var("PNEX_DATAGOUV_API_URL") };
    })
    .await;
}

/// A deployed flow of `org` with the three ontology nodes; returns its id.
async fn deploy_ontology_nodes(db: &DatabaseConnection, org: i64) -> i64 {
    use pnex_backend::models::_entities::{flow_versions, flows};
    use sea_orm::{ActiveModelTrait, Set};
    let flow = flows::ActiveModel {
        name: Set("watch".into()),
        status: Set(pnex_core::FLOW_STATUS_DEPLOYED.into()),
        org_id: Set(org),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let version = flow_versions::ActiveModel {
        source_ref: Set("test".into()),
        flow_id: Set(flow.id),
        version_number: Set(1),
        graph: Set(json!({ "nodes": [
            {"id": "q", "kind": "ontology_query", "config": {"object_type": "certification",
              "filters": [{"key": "code", "op": "in", "value": "$msg.payload.codes"}]}},
            {"id": "u", "kind": "object_upsert", "config": {"object_type": "organization", "key": "siren"}},
            {"id": "v", "kind": "object_upsert", "config": {"object_type": "organization", "key": "siren", "propose": true}},
            {"id": "x", "kind": "object_upsert", "config": {"object_type": "organization", "key": "@external:erp"}},
            {"id": "k", "kind": "object_upsert", "config": {"object_type": "organization", "key": "@linked:holds"}},
            {"id": "e", "kind": "link_upsert", "config": {"link_type": "accredited_for", "source_key": "@external:erp"}},
            {"id": "n", "kind": "link_upsert", "config": {"link_type": "accredited_for", "link_key": "@external:erp"}},
            {"id": "l", "kind": "link_upsert", "config": {"link_type": "accredited_for"}},
            {"id": "s", "kind": "link_upsert", "config": {"link_type": "has_website", "skip_closed": true}},
            {"id": "p", "kind": "link_upsert", "config": {"link_type": "has_website", "skip_closed": true, "propose": true}},
            {"id": "c", "kind": "link_upsert", "config": {"link_type": "has_website", "close": true}}
        ] })),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let id = flow.id;
    let mut am: flows::ActiveModel = flow.into();
    am.deployed_version_id = Set(Some(version.id));
    am.update(db).await.unwrap();
    id
}

async fn internal(server: &axum_test::TestServer, path: &str, body: Value) -> (u16, Value) {
    let res = server
        .post(&format!("/internal/flow/ontology/{path}"))
        .add_header("x-pnex-flow-token", "tok-pw-1")
        .json(&body)
        .await;
    let status = res.status_code().as_u16();
    (
        status,
        serde_json::from_str(&res.text()).unwrap_or(Value::Null),
    )
}

#[tokio::test]
#[serial]
async fn flow_nodes_write_as_their_deployed_node() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        let (_, cert) = object(&server, &env.alice, org, "certification", "RNCP12345", json!({"code": "RNCP12345"})).await;
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-pw-1") };
        let flow = deploy_ontology_nodes(&env.db, org).await;
        let node = |id: &str| json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": id});

        // The node's config comes from the deployed version: a node absent
        // from it is refused, whatever the request says.
        let (st, e) = internal(&server, "upsert", json!({"node": node("nope"), "properties": {"siren": "1"}})).await;
        assert_eq!((st, e["code"].as_str()), (403, Some("flow-node-not-deployed")));
        let (st, _) = internal(&server, "upsert", json!({"node": node("q"), "properties": {"siren": "1"}})).await;
        assert_eq!(st, 403, "a query node cannot write");

        let (st, a) = internal(&server, "upsert", json!({"node": node("u"), "title": "ACME", "properties": {"siren": "123456789"}})).await;
        assert_eq!((st, a["created"].clone()), (200, json!(true)), "{a}");
        assert_eq!(a["object"]["source_ref"], format!("flow:{flow}@1:u"));
        let (st, b) = internal(&server, "upsert", json!({"node": node("u"), "properties": {"siren": "123456789", "nda": "11111111111"}})).await;
        assert_eq!((st, b["created"].clone()), (200, json!(false)), "{b}");
        assert_eq!(b["object"]["id"], a["object"]["id"]);
        assert_eq!(b["object"]["title"], "ACME");
        assert_eq!(b["object"]["properties"]["nda"], "11111111111");
        // Same validations as the UI: an unknown property is refused.
        let (st, _) = internal(&server, "upsert", json!({"node": node("u"), "properties": {"siren": "123456789", "nope": 1}})).await;
        assert_eq!(st, 400);
        // D375: a proposing node writes nothing; only what differs is proposed.
        let (st, same) = internal(&server, "upsert", json!({"node": node("v"), "properties": {"siren": "123456789", "nda": "11111111111"}})).await;
        assert_eq!((st, same.get("proposed")), (200, None), "{same}");
        let (st, up) = internal(&server, "upsert", json!({"node": node("v"), "properties": {"siren": "123456789", "nda": "22222222222"},
                                                            "confidence": 50, "evidence": {"url": "https://example.com"}})).await;
        assert_eq!((st, up["proposed"].clone(), up["object"]["properties"]["nda"].clone()), (200, json!(true), json!("11111111111")), "{up}");
        let (_, got) = call(&server, "GET", &format!("/api/v1/proposals/{}", up["proposal_id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!((got["kind"].clone(), got["values"].clone(), got["confidence"].clone()),
            (json!("object_update"), json!({"nda": "22222222222"}), json!(50.0)), "{got}");
        let (st, new) = internal(&server, "upsert", json!({"node": node("v"), "title": "Beta", "properties": {"siren": "987654321"}})).await;
        assert_eq!((st, new["object"].clone(), new["created"].clone()), (200, Value::Null, json!(false)), "{new}");
        let id = new["proposal_id"].as_str().unwrap().to_string();
        let (st, _) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &env.alice, org, Some(json!({"decision": "accept"}))).await;
        assert_eq!(st, 200);
        let (st, again) = internal(&server, "upsert", json!({"node": node("u"), "properties": {"siren": "987654321"}})).await;
        assert_eq!((st, again["created"].clone(), again["object"]["title"].clone()), (200, json!(false), json!("Beta")), "{again}");

        // D1147: a proposed new object brings its links (msg.links), made on acceptance.
        let with_links = |siren: &str, links: Value| json!({"node": node("v"), "title": "Epsilon",
                                                            "properties": {"siren": siren}, "links": links});
        let accredited = json!([{"link_type": "accredited_for", "target_id": cert["id"]}]);
        let (st, _) = internal(&server, "upsert", with_links("666666666", json!([{"link_type": "nope", "target_id": cert["id"]}]))).await;
        assert_eq!(st, 400, "an unknown link type is refused before any proposal");
        let (st, _) = internal(&server, "upsert", with_links("666666666", json!([{"link_type": "accredited_for", "target_id": a["object"]["id"]}]))).await;
        assert_eq!(st, 400, "a target of a type the link refuses is refused");
        let (st, _) = internal(&server, "upsert", with_links("666666666", json!([{"link_type": "accredited_for",
                                                                                     "target_id": "00000000-0000-0000-0000-000000000001"}]))).await;
        assert_eq!(st, 404, "a target out of the org is not found");
        let (st, _) = internal(&server, "upsert", json!({"node": node("u"), "properties": {"siren": "666666666"}, "links": accredited})).await;
        assert_eq!(st, 400, "msg.links needs propose");
        let (st, e) = internal(&server, "upsert", with_links("666666666", accredited.clone())).await;
        assert_eq!((st, e["proposed"].clone()), (200, json!(true)), "{e}");
        let id = e["proposal_id"].as_str().unwrap().to_string();
        let (st, _) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &env.alice, org, Some(json!({"decision": "accept"}))).await;
        assert_eq!(st, 200);
        let (_, eps) = internal(&server, "upsert", json!({"node": node("u"), "properties": {"siren": "666666666"}})).await;
        let holds = env.db.execute_unprepared(&format!(
            "SELECT 1 FROM resource_edges WHERE org_id = {org} AND relation = 'accredited_for' AND valid_to IS NULL
               AND source_object_id = '{}' AND target_object_id = '{}'", eps["object"]["id"].as_str().unwrap(), cert["id"].as_str().unwrap())).await.unwrap();
        assert_eq!(holds.rows_affected(), 1, "the accepted object is accredited for the certification");

        // D369: found by its id in an outside system, created with it.
        let ext = |id: Value, siren: &str| json!({"node": node("x"), "external_id": id, "title": "Gamma", "properties": {"siren": siren}});
        let (st, g) = internal(&server, "upsert", ext(json!("7"), "111111111")).await;
        assert_eq!((st, g["created"].clone()), (200, json!(true)), "{g}");
        let (_, r) = call(&server, "GET", "/api/v1/ontology/external-ids?system=erp&external_id=7", &env.alice, org, None).await;
        assert_eq!(r["object_id"], g["object"]["id"], "{r}");
        let (st, g2) = internal(&server, "upsert", ext(json!(" 7 "), "111111111")).await;
        assert_eq!((st, g2["created"].clone(), g2["object"]["id"].clone()), (200, json!(false), g["object"]["id"].clone()), "{g2}");
        let (st, _) = internal(&server, "upsert", json!({"node": node("x"), "properties": {"siren": "222222222"}})).await;
        assert_eq!(st, 400, "an @external key needs msg.external_id");
        // A link end named by its external id; unknown is not found, like an unknown id.
        let ext_link = |source: Value| json!({"node": node("e"), "source_external_id": source, "target_id": cert["id"],
                                             "attributes": {"scope": "both"}});
        let (st, le) = internal(&server, "link", ext_link(json!("7"))).await;
        assert_eq!((st, le["source"]["id"].clone()), (200, g["object"]["id"].clone()), "{le}");
        let (st, _) = internal(&server, "link", ext_link(json!("8"))).await;
        assert_eq!(st, 404);
        let (st, _) = internal(&server, "link", json!({"node": node("e"), "source_id": g["object"]["id"], "target_id": cert["id"]})).await;
        assert_eq!(st, 400, "an @external end needs its external id");
        // A link named by its own external id: created with it, found again,
        // and moved when the outside system moved it (Shan, 2026-12-03).
        let (_, o4) = internal(&server, "upsert", json!({"node": node("u"), "title": "Four", "properties": {"siren": "444444444"}})).await;
        let (_, o5) = internal(&server, "upsert", json!({"node": node("u"), "title": "Five", "properties": {"siren": "555555555"}})).await;
        let named = |source: &Value| json!({"node": node("n"), "link_external_id": "L-1", "source_id": source["object"]["id"],
                                            "target_id": cert["id"]});
        let (st, n1) = internal(&server, "link", named(&o4)).await;
        assert_eq!(st, 200, "{n1}");
        let (st, n2) = internal(&server, "link", named(&o4)).await;
        assert_eq!((st, n2["id"].clone()), (200, n1["id"].clone()), "{n2}");
        let (st, n3) = internal(&server, "link", named(&o5)).await;
        assert_eq!((st, n3["source"]["id"].clone()), (200, o5["object"]["id"].clone()), "{n3}");
        assert_ne!(n3["id"], n1["id"]);
        let (_, r) = call(&server, "GET", "/api/v1/ontology/external-ids?system=erp&external_id=L-1&kind=link", &env.alice, org, None).await;
        assert_eq!(r["link_id"], n3["id"], "{r}");
        let closed = env.db.execute_unprepared(&format!(
            "SELECT 1 FROM resource_edges WHERE id = {} AND valid_to IS NOT NULL", n1["id"])).await.unwrap();
        assert_eq!(closed.rows_affected(), 1, "the old pair is closed");
        let (st, _) = internal(&server, "link", json!({"node": node("n"), "source_id": o4["object"]["id"], "target_id": cert["id"]})).await;
        assert_eq!(st, 400, "an @external link key needs its external id");

        // `@linked:holds`: the organization holding the certification,
        // created with its link the first time, found the next.
        let held = |props: Value| json!({"node": node("k"), "linked_id": cert["id"], "title": "Delta", "properties": props});
        let (st, d1) = internal(&server, "upsert", held(json!({"siren": "333333333"}))).await;
        assert_eq!((st, d1["created"].clone()), (200, json!(true)), "{d1}");
        let (st, d2) = internal(&server, "upsert", held(json!({"nda": "33333333333"}))).await;
        assert_eq!((st, d2["created"].clone(), d2["object"]["id"].clone()), (200, json!(false), d1["object"]["id"].clone()), "{d2}");
        assert_eq!(d2["object"]["properties"]["siren"], "333333333");
        let holds = env.db.execute_unprepared(&format!(
            "SELECT 1 FROM resource_edges WHERE org_id = {org} AND relation = 'holds' AND valid_to IS NULL")).await.unwrap();
        assert_eq!(holds.rows_affected(), 1, "no second object, no second link");
        let (st, _) = internal(&server, "upsert", json!({"node": node("k"), "linked_id": "nope", "properties": {}})).await;
        assert_eq!(st, 400);
        let (st, _) = internal(&server, "upsert", json!({"node": node("k"), "linked_id": "00000000-0000-0000-0000-000000000001", "properties": {}})).await;
        assert_eq!(st, 404);
        // The deploy gate refuses a type that is no end of the link type.
        let gate = |object_type: &str| serde_json::from_value::<pnex_core::flow::FlowGraph>(json!({"nodes": [
            {"id": "k", "kind": "object_upsert", "config": {"object_type": object_type, "key": "@linked:holds"}}
        ]})).unwrap();
        let v = pnex_backend::services::ontology::flow_nodes::deploy_violations(&env.db, org, &gate("skill")).await.unwrap();
        assert_eq!(v.len(), 1, "{v:?}");
        let v = pnex_backend::services::ontology::flow_nodes::deploy_violations(&env.db, org, &gate("certification")).await.unwrap();
        assert!(v.is_empty(), "{v:?}");

        let link = json!({"node": node("l"), "source_id": a["object"]["id"], "target_id": cert["id"],
                          "attributes": {"scope": "assessment"}});
        let (st, l1) = internal(&server, "link", link.clone()).await;
        assert_eq!(st, 200, "{l1}");
        let mut again = link.clone();
        again["attributes"] = json!({"scope": "both"});
        let (st, l2) = internal(&server, "link", again).await;
        assert_eq!((st, l2["id"].clone()), (200, l1["id"].clone()), "an open link is updated, not doubled");
        assert_eq!(l2["attributes"]["scope"], "both");

        // web-presence.md D362: a rejected candidate is closed with its
        // reason, and a skip_closed node never opens it again.
        let (st, site) = object(&server, &env.alice, org, "website", "acme.fr", json!({"root_url": "https://acme.fr/", "domain": "acme.fr"})).await;
        assert_eq!(st, 201, "{site}");
        let pair = |id: &str, attrs: Value| json!({"node": node(id), "source_id": a["object"]["id"], "target_id": site["id"], "attributes": attrs});
        let (st, open) = internal(&server, "link", pair("s", json!({"score": 55}))).await;
        assert_eq!((st, open["valid_to"].clone()), (200, Value::Null), "{open}");
        let (st, closed) = internal(&server, "link", pair("c", json!({"validated_by": "Alice"}))).await;
        assert_eq!(st, 200, "{closed}");
        assert!(closed["valid_to"].is_string(), "{closed}");
        assert_eq!((closed["attributes"]["validated_by"].as_str(), closed["attributes"]["score"].as_f64()), (Some("Alice"), Some(55.0)));
        let (st, again) = internal(&server, "link", pair("s", json!({"score": 90}))).await;
        assert_eq!((st, again["id"].clone(), again["attributes"]["score"].clone()), (200, closed["id"].clone(), json!(55)), "{again}");
        let open_links = env.db.execute_unprepared(&format!(
            "SELECT 1 FROM resource_edges WHERE org_id = {org} AND relation = 'has_website' AND valid_to IS NULL")).await.unwrap();
        assert_eq!(open_links.rows_affected(), 0);
        // D375: a proposing node writes no link, it proposes one.
        let (_, site2) = object(&server, &env.alice, org, "website", "acme2.fr", json!({"root_url": "https://acme2.fr/", "domain": "acme2.fr"})).await;
        let req = json!({"node": node("p"), "source_id": a["object"]["id"], "target_id": site2["id"], "attributes": {"score": 60}, "confidence": 60});
        let (st, r) = internal(&server, "link", req.clone()).await;
        assert_eq!((st, r["proposed"].clone()), (200, json!(true)), "{r}");
        assert!(r["proposal_id"].is_string(), "{r}");
        // The model's opinion arrives after: same values, the open proposal takes it.
        let mut req2 = req.clone();
        req2["confidence"] = json!(70);
        req2["evidence"] = json!({"llm_opinion": "YES, legal notice"});
        let (st, r2) = internal(&server, "link", req2).await;
        assert_eq!((st, r2["proposal_id"].clone()), (200, Value::Null), "{r2}");
        let (_, got) = call(&server, "GET", &format!("/api/v1/proposals/{}", r["proposal_id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!((got["evidence"]["llm_opinion"].clone(), got["confidence"].clone(), got["status"].clone()),
            (json!("YES, legal notice"), json!(70.0), json!("proposed")), "{got}");
        let open_links = env.db.execute_unprepared(&format!(
            "SELECT 1 FROM resource_edges WHERE org_id = {org} AND relation = 'has_website' AND valid_to IS NULL")).await.unwrap();
        assert_eq!(open_links.rows_affected(), 0);
        // D377: the same open proposal with an org rule is accepted without
        // a human, the rule kept as the reason.
        let mut req3 = req.clone();
        req3["accept"] = json!("web_presence.confirm_threshold >= 80 (score 90)");
        let (st, r3) = internal(&server, "link", req3).await;
        assert_eq!((st, r3["proposal_id"].clone()), (200, r["proposal_id"].clone()), "{r3}");
        let (_, got) = call(&server, "GET", &format!("/api/v1/proposals/{}", r["proposal_id"].as_str().unwrap()), &env.alice, org, None).await;
        assert_eq!((got["status"].clone(), got["decided_by"].clone(), got["reason"].clone()),
            (json!("accepted"), Value::Null, json!("web_presence.confirm_threshold >= 80 (score 90)")), "{got}");
        assert!(got["decided_at"].is_string() && got["applied"].is_string(), "{got}");
        let open_links = env.db.execute_unprepared(&format!(
            "SELECT 1 FROM resource_edges WHERE org_id = {org} AND relation = 'has_website' AND valid_to IS NULL")).await.unwrap();
        assert_eq!(open_links.rows_affected(), 1);

        let (st, r) = internal(&server, "query", json!({"node": node("q"), "values": [["RNCP12345", "RS1"]]})).await;
        assert_eq!((st, r["count"].clone()), (200, json!(1)), "{r}");
        assert_eq!(r["rows"][0]["object"]["title"], "RNCP12345");
        unsafe { std::env::remove_var("PNEX_FLOW_RUNTIME_TOKEN") };
    })
    .await;
}

async fn smtp_channel(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    name: &str,
    dynamic: bool,
) -> (u16, Value) {
    call(
        server,
        "POST",
        "/api/v1/notify/channels",
        token,
        org,
        Some(
            json!({"kind": "smtp", "name": name, "enabled": true, "config": {
                "host": "smtp.example.com", "from": "Certif <conformite@example.com>",
                "to": "reseau@example.com", "dynamic_recipients": dynamic
            }}),
        ),
    )
    .await
}

#[tokio::test]
#[serial]
async fn message_recipients_need_an_admin_flag_and_respect_the_caps() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        // A member cannot turn recipients from messages on.
        personal_org(&server, &env.bob).await;
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        let (st, e) = smtp_channel(&server, &env.bob, org, "bob", true).await;
        assert_eq!(
            (st, e["error"].as_str()),
            (403, Some("notify-dynamic-recipients-admin")),
            "{e}"
        );
        let (st, dynamic) = smtp_channel(&server, &env.alice, org, "relances", true).await;
        assert_eq!(st, 201, "{dynamic}");
        let (_, fixed) = smtp_channel(&server, &env.alice, org, "fixe", false).await;

        let (dyn_id, fixed_id) = (
            dynamic["id"].as_str().unwrap().to_string(),
            fixed["id"].as_str().unwrap().to_string(),
        );
        use pnex_backend::models::_entities::{flow_versions, flows};
        use sea_orm::{ActiveModelTrait, Set};
        let flow = flows::ActiveModel {
            name: Set("relances".into()),
            status: Set(pnex_core::FLOW_STATUS_DEPLOYED.into()),
            org_id: Set(org),
            ..Default::default()
        }
        .insert(&env.db)
        .await
        .unwrap();
        let version = flow_versions::ActiveModel {
            source_ref: Set("test".into()),
            flow_id: Set(flow.id),
            version_number: Set(1),
            graph: Set(json!({ "nodes": [
                {"id": "n", "kind": "pnex_notify", "config": {"channel_ids": [dyn_id, fixed_id],
                  "template_id": "00000000-0000-0000-0000-000000000001", "to_field": "contact"}}
            ] })),
            ..Default::default()
        }
        .insert(&env.db)
        .await
        .unwrap();
        let mut am: flows::ActiveModel = flow.clone().into();
        am.deployed_version_id = Set(Some(version.id));
        am.update(&env.db).await.unwrap();

        unsafe { std::env::set_var("PNEX_NOTIFY_INTERNAL_TOKEN", "tok-notify-pw") };
        let ask = |channel: &str, to: &str| {
            json!({"org_id": org, "flow_id": flow.id, "version": 1, "node_id": "n",
                   "channel_id": channel, "to": to})
        };
        let post = |body: Value| {
            let server = &server;
            async move {
                let res = server
                    .post("/internal/notify/recipient")
                    .add_header("x-pnex-internal-token", "tok-notify-pw")
                    .json(&body)
                    .await;
                let st = res.status_code().as_u16();
                (
                    st,
                    serde_json::from_str::<Value>(&res.text()).unwrap_or(Value::Null),
                )
            }
        };
        for _ in 0..3 {
            let (st, _) = post(ask(&dyn_id, "Contact@Partenaire.fr")).await;
            assert_eq!(st, 204);
        }
        let (st, e) = post(ask(&dyn_id, "contact@partenaire.fr")).await;
        assert_eq!(
            (st, e["code"].as_str()),
            (429, Some("notify-recipient-daily-cap"))
        );
        let (st, e) = post(ask(&dyn_id, "a@b.fr, c@d.fr")).await;
        assert_eq!(
            (st, e["code"].as_str()),
            (400, Some("notify-recipient-invalid"))
        );
        let (st, e) = post(ask(&fixed_id, "other@partenaire.fr")).await;
        assert_eq!(
            (st, e["code"].as_str()),
            (403, Some("notify-dynamic-recipients-off"))
        );
        let mut forged = ask(&dyn_id, "x@partenaire.fr");
        forged["node_id"] = json!("other");
        let (st, _) = post(forged).await;
        assert_eq!(st, 403);
        // Only hashes are stored.
        let row = env
            .db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Postgres,
                "SELECT recipient_hash FROM notify_dynamic_sends LIMIT 1".to_string(),
            ))
            .await
            .unwrap()
            .unwrap();
        let h: String = row.try_get("", "recipient_hash").unwrap();
        assert_eq!(h, pnex_notify::recipient_hash("contact@partenaire.fr"));
        unsafe { std::env::remove_var("PNEX_NOTIFY_INTERNAL_TOKEN") };
    })
    .await;
}

// ───────────── open-data ingestion (pipelines.md D317–D322) ─────────────

const FC_STANDARD: &str = concat!(
    "\"Id_Fiche\";\"Numero_Fiche\";\"Intitule\";\"Nomenclature_Europe_Niveau\";\"Date_Decision\";\"Date_Fin_Enregistrement\";\"Date_Effet\";\"Actif\"\n",
    "\"1\";\"RS6765\";\"Télépilote de drone\";\"\";\"15/01/2024\";\"15/01/2027\";\"\";\"ACTIVE\"\n",
    // english-guard: allow (France Compétences CSV fixture)
    "\"2\";\"RS6766\";\"Télépilote confirmé\";\"\";\"16/01/2024\";\"16/01/2027\";\"\";\"INACTIVE\"\n",
    "\"3\";\"RNCP1\";\"Autre\";\"NIV6\";\"01/01/2020\";\"01/01/2025\";\"01/02/2020\";\"ACTIVE\"\n",
);
const FC_CERTIFIERS: &str = "\"Numero_Fiche\";\"Siret_Certificateur\";\"Nom_Certificateur\"\n\
    \"RS6765\";\"\t80259488700019\";\"TELEPILOTE\"\n\
    \"RS6766\";\"\t80259488700019\";\"TELEPILOTE\"\n\
    \"RNCP1\";\"\t13002526500013\";\"AUTRE\"\n";

/// Partner rows; `drop` removes those whose SIREN starts with it.
fn fc_partners(drop: &[&str]) -> String {
    let rows = [
        (
            "RS6765",
            "PARTENAIRE UN",
            "11111111800001",
            "HABILITATION_ORGA_FORM",
        ),
        (
            "RS6765",
            "PARTENAIRE UN",
            "11111111800019",
            "HABILITATION_ORGA_FORM",
        ),
        (
            "RS6765",
            "PARTENAIRE DEUX",
            "22222222600003",
            "HABILITATION_FORMER",
        ),
        (
            "RS6765",
            "PARTENAIRE DEUX",
            "22222222600011",
            "HABILITATION_ORGANISER",
        ),
        (
            "RS6765",
            "PARTENAIRE TROIS",
            "33333333400006",
            "HABILITATION_ORGANISER",
        ),
        // An inactive sheet: its partners are filtered out.
        (
            "RS6766",
            "PARTENAIRE QUATRE",
            "44444444200007",
            "HABILITATION_FORMER",
        ),
        ("RNCP1", "AILLEURS", "13002526500013", "HABILITATION_FORMER"),
        // As shipped by France Compétences: its SIREN (305405046) fails the
        // Luhn check; `invalid: skip` leaves the row out with a warning.
        ("RS6765", "AFTRAL", "30540504602419", "HABILITATION_FORMER"),
    ];
    let mut out = String::from(
        "\"Numero_Fiche\";\"Nom_Partenaire\";\"Siret_Partenaire\";\"Habilitation_Partenaire\"\n",
    );
    for (fiche, nom, siret, hab) in rows {
        if !drop.iter().any(|d| siret.starts_with(d)) {
            out.push_str(&format!("\"{fiche}\";\"{nom}\";\"\t{siret}\";\"{hab}\"\n"));
        }
    }
    out
}

fn fc_zip(partners: &str) -> Vec<u8> {
    fc_zip_of(FC_STANDARD, FC_CERTIFIERS, partners)
}

fn fc_zip_of(standard: &str, certifiers: &str, partners: &str) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, body) in [
        (
            "export_fiches_CSV_Ancienne_Nouvelle_Certification_2026_10_20.csv",
            "Numero_Fiche\n",
        ),
        ("export_fiches_CSV_Standard_2026_10_20.csv", standard),
        (
            "export_fiches_CSV_Certificateurs_2026_10_20.csv",
            certifiers,
        ),
        ("export_fiches_CSV_Partenaires_2026_10_20.csv", partners),
    ] {
        w.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// data.gouv.fr stand-in: the dataset (an older and the current export)
/// and the current zip, which the test swaps.
async fn mock_datagouv(zip: std::sync::Arc<std::sync::Mutex<Vec<u8>>>) -> String {
    use axum::routing::get;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let dataset = json!({"title": "Répertoires", "resources": [
        {"title": "export-fiches-csv-2026-10-19.zip", "url": "https://static.data.gouv.fr/resources/fc/old.zip",
         "format": "zip", "last_modified": "2026-10-19T03:00:00+00:00"},
        {"title": "export-fiches-csv-2026-10-20.zip", "url": "https://static.data.gouv.fr/resources/fc/export-fiches-csv-2026-10-20.zip",
         "format": "zip", "last_modified": "2026-10-20T03:00:00.000000"},
        {"title": "export-fiches-xml-2026-10-21.zip", "url": "https://static.data.gouv.fr/resources/fc/x.zip",
         "format": "zip", "last_modified": "2026-10-21T03:00:00+00:00"}
    ]});
    let app = axum::Router::new()
        .route(
            "/api/1/datasets/{id}/",
            get(move || async move { axum::Json(dataset) }),
        )
        .route(
            "/resources/fc/export-fiches-csv-2026-10-20.zip",
            get(move || async move { zip.lock().unwrap().clone() }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    // The shipped France Compétences pipelines read these hosts (D942).
    for host in ["www.data.gouv.fr", "static.data.gouv.fr"] {
        pnex_backend::services::pipeline_engine::store::route_for_tests(host, &base);
    }
    base
}

/// Empties the staging of `org` (a failed earlier test may have left files).
async fn empty_staging(org: i64) {
    let store = pnex_backend::services::artifact_store::S3Config::from_config(
        &loco_rs::config::Config::new(&loco_rs::environment::Environment::Test).unwrap(),
    )
    .store()
    .unwrap();
    for (key, _, _) in store
        .list_prefix(&format!("org_{org}/staging/"))
        .await
        .unwrap()
    {
        store.delete_key(&key).await.unwrap();
    }
}

fn count(db_row: Option<sea_orm::QueryResult>) -> i64 {
    db_row.unwrap().try_get::<i64>("", "n").unwrap()
}

/// France Compétences through the steps of the pack's imports (D344,
/// web-presence.md D359): certifiers, sheets then partners, each run on
/// the night's zip; the ontology they build, closures and their guard.
#[tokio::test]
#[serial]
async fn open_data_ingestion_chain() {
    with_app(|server, env| async move {
        use sea_orm::Statement;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        empty_staging(org).await;
        let zip = std::sync::Arc::new(std::sync::Mutex::new(fc_zip(&fc_partners(&[]))));
        let base = mock_datagouv(zip.clone()).await;
        unsafe { std::env::set_var("PNEX_DATAGOUV_API_URL", format!("{base}/api/1")) };
        let q = |sql: String| env.db.query_one_raw(Statement::from_string(sea_orm::DatabaseBackend::Postgres, sql));
        // Q-I1: the client certifier's SIRET, a pack setting.
        let (st, _) = call(&server, "PATCH", "/api/v1/ontology/packs/quali_watch/settings", &env.alice, org,
            Some(json!({"values": {"certifiers": "80259488700019"}}))).await;
        assert_eq!(st, 200);
        let run = |name: &'static str| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                run_pipeline(server, &token, org, name, 600).await
            }
        };
        let step = |r: &Value, name: &str| r["steps"].as_array().unwrap().iter()
            .find(|s| s["step"] == name).map(|s| s["manifest"].clone()).unwrap_or(Value::Null);
        let (certifiers, sheets, partners) =
            ("France Compétences · certifiers", "France Compétences · sheets", "France Compétences · partners");

        let rc = run(certifiers).await;
        assert_eq!(rc["state"], "done", "{rc}");
        // The newest export of the dataset, its one CSV of certifiers, read
        // whole (3 rows), the client's certifier kept (2).
        let fetched: Vec<Value> = rc["steps"].as_array().unwrap().iter()
            .filter(|s| s["step"] == "fetch").map(|s| s["manifest"].clone()).collect();
        assert!(fetched[1]["url"].as_str().unwrap().ends_with("export-fiches-csv-2026-10-20.zip"), "{rc}");
        assert_eq!(step(&rc, "unpack")["rows"], 1, "{rc}");
        assert_eq!(step(&rc, "read")["rows"], 3, "{rc}");
        assert_eq!(step(&rc, "sql")["rows"], 2, "{rc}");
        let rs = run(sheets).await;
        assert_eq!(rs["state"], "done", "{rs}");
        assert_eq!(step(&rs, "sql")["rows"], 2, "only the client's sheets");
        let rp = run(partners).await;
        assert_eq!(rp["state"], "done", "{rp}");
        // RNCP1 is not held, RS6766 is inactive: RS6765's six rows only.
        assert_eq!(step(&rp, "sql")["rows"], 6, "{rp}");
        let quatre = format!("SELECT count(*)::bigint AS n FROM objects WHERE org_id = {org} \
            AND type_key = 'organization' AND properties ->> 'siren' = '444444442'");
        assert_eq!(count(q(quatre).await.unwrap()), 0, "partner of an inactive sheet");

        // The ontology: certifications of the client with their sheet,
        // its `holds` links, the partners' accreditations and scopes.
        let (_, certs) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org,
            Some(json!({"type_key": "certification", "limit": 10}))).await;
        let by_code = |code: &str| certs["rows"].as_array().unwrap().iter()
            .find(|r| r["object"]["properties"]["code"] == code).cloned().unwrap_or(Value::Null);
        assert_eq!(certs["count"], 2, "{certs}");
        let p = &by_code("RS6765")["object"]["properties"];
        assert_eq!((p["register"].clone(), p["status"].clone()), (json!("rs"), json!("active")), "{p}");
        assert_eq!(p["official_title"], "Télépilote de drone");
        assert_eq!(p["registered_on"], "2024-01-15", "Date_Decision when Date_Effet is empty");
        assert_eq!(by_code("RS6766")["object"]["properties"]["status"], "inactive");
        let links = |relation: &str| format!("SELECT count(*)::bigint AS n FROM resource_edges WHERE org_id = {org} \
            AND relation = '{relation}' AND valid_to IS NULL");
        assert_eq!(count(q(links("holds")).await.unwrap()), 2);
        assert_eq!(count(q(links("accredited_for")).await.unwrap()), 3, "two SIRET of one SIREN, one link");
        // A SIREN failing its check digit: the row is a warning, not an error.
        assert_eq!(written(&rp)["warnings"], 1, "{rp}");
        let aftral = format!("SELECT count(*)::bigint AS n FROM objects WHERE org_id = {org} \
            AND type_key = 'organization' AND properties ->> 'siren' = '305405046'");
        assert_eq!(count(q(aftral).await.unwrap()), 0);
        let scope = q(format!("SELECT e.attributes AS a FROM resource_edges e JOIN objects o ON o.id = e.source_object_id \
            WHERE e.org_id = {org} AND e.relation = 'accredited_for' AND o.properties ->> 'siren' = '333333334'"))
            .await.unwrap().unwrap().try_get::<Value>("", "a").unwrap();
        assert_eq!((scope["scope"].clone(), scope["declared_fc"].clone()), (json!("assessment"), json!(true)), "{scope}");
        // Two establishments of one SIREN, one preparing, one assessing:
        // one link covering both, whatever the row order (Q-I2).
        let both = q(format!("SELECT e.attributes AS a FROM resource_edges e JOIN objects o ON o.id = e.source_object_id \
            WHERE e.org_id = {org} AND e.relation = 'accredited_for' AND o.properties ->> 'siren' = '222222226'"))
            .await.unwrap().unwrap().try_get::<Value>("", "a").unwrap();
        assert_eq!(both["scope"], "both", "{both}");

        // A known partner whose SIREN turns invalid in the export: left out
        // with a warning, its accreditation neither closed nor updated.
        *zip.lock().unwrap() = fc_zip(&fc_partners(&[])
            .replace("11111111800001", "11111111900001")
            .replace("11111111800019", "11111111900019"));
        let rk = run(partners).await;
        let c = written(&rk);
        assert_eq!((rk["state"].clone(), c["warnings"].clone(), c["closed"].clone()),
            (json!("done"), json!(3), json!(0)), "{rk}");
        assert_eq!(count(q(links("accredited_for")).await.unwrap()), 3);

        // A partner gone from the open data: its accreditation closes.
        // (AFTRAL out too: left out by its key, it would hold RS6765's links.)
        *zip.lock().unwrap() = fc_zip(&fc_partners(&["333", "305"]));
        let r3 = run(partners).await;
        assert_eq!(written(&r3)["closed"], 1, "{r3}");
        assert_eq!(count(q(links("accredited_for")).await.unwrap()), 2);

        // Most of the network gone at once: refused, nothing closed.
        // (AFTRAL out too: a row left out by its key keeps its sheet's links.)
        *zip.lock().unwrap() = fc_zip(&fc_partners(&["111", "222", "305"]));
        let r4 = run(partners).await;
        assert_eq!(r4["code"], "ingest-suspicious-closures", "{r4}");
        assert_eq!(count(q(links("accredited_for")).await.unwrap()), 2);

        // A changed shape stops the steps before the import.
        *zip.lock().unwrap() = fc_zip(&fc_partners(&[]).replace("Habilitation_Partenaire", "Habilitation"));
        let r5 = run(partners).await;
        assert_eq!((r5["state"].as_str(), r5["code"].as_str()), (Some("failed"), Some("import-schema-changed")), "{r5}");

        unsafe { std::env::remove_var("PNEX_DATAGOUV_API_URL") };
    })
    .await;
}

/// The shape of the RS XML export (v4.1); partner names and SIRET made up.
const RS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<FICHES>
    <VERSION_FLUX>4.1</VERSION_FLUX>
    <FICHE>
        <NUMERO_FICHE>RS0101</NUMERO_FICHE>
        <INTITULE>Piloter le référencement d'un site</INTITULE>
        <PARTENAIRES>
            <PARTENAIRE>
                <NOM_PARTENAIRE>PARTENAIRE A</NOM_PARTENAIRE>
                <SIRET_PARTENAIRE>11111111100011</SIRET_PARTENAIRE>
                <HABILITATION_PARTENAIRE>HABILITATION_ORGA_FORM</HABILITATION_PARTENAIRE>
                <ETAT_HABILITATION>Inactif</ETAT_HABILITATION>
                <DATE_DERNIERE_MODIFICATION_ETAT>04/08/2026</DATE_DERNIERE_MODIFICATION_ETAT>
            </PARTENAIRE>
            <PARTENAIRE>
                <NOM_PARTENAIRE>PARTENAIRE A</NOM_PARTENAIRE>
                <SIRET_PARTENAIRE>11111111100029</SIRET_PARTENAIRE>
                <HABILITATION_PARTENAIRE>HABILITATION_ORGA_FORM</HABILITATION_PARTENAIRE>
                <ETAT_HABILITATION>Actif</ETAT_HABILITATION>
                <DATE_ACTIF>28/01/2026</DATE_ACTIF>
                <DATE_DERNIERE_MODIFICATION_ETAT>17/03/2026</DATE_DERNIERE_MODIFICATION_ETAT>
            </PARTENAIRE>
            <PARTENAIRE>
                <NOM_PARTENAIRE>PARTENAIRE B</NOM_PARTENAIRE>
                <SIRET_PARTENAIRE>22222222200012</SIRET_PARTENAIRE>
                <HABILITATION_PARTENAIRE>HABILITATION_FORMER</HABILITATION_PARTENAIRE>
                <ETAT_HABILITATION>Inactif</ETAT_HABILITATION>
                <DATE_DERNIERE_MODIFICATION_ETAT>12/05/2026</DATE_DERNIERE_MODIFICATION_ETAT>
            </PARTENAIRE>
            <PARTENAIRE>
                <NOM_PARTENAIRE>PARTENAIRE C</NOM_PARTENAIRE>
                <SIRET_PARTENAIRE>33333333300012</SIRET_PARTENAIRE>
                <HABILITATION_PARTENAIRE>HABILITATION_FORMER</HABILITATION_PARTENAIRE>
                <ETAT_HABILITATION>Actif</ETAT_HABILITATION>
                <DATE_DERNIERE_MODIFICATION_ETAT>12/05/2026</DATE_DERNIERE_MODIFICATION_ETAT>
            </PARTENAIRE>
        </PARTENAIRES>
        <CAPACITES_ATTESTEES>Cadrer le projet de référencement naturel de son site internet (cible, objectifs…), afin de fixer des objectifs marketing.   Réaliser un audit des intentions de recherches de sa cible.    Optimiser les différents contenus web de son site (titles, metas, URL).   Élaborer une stratégie éditoriale orientée référencement.   Mettre en place une stratégie de netlinking.   Auditer les résultats de sa stratégie de référencement naturel.</CAPACITES_ATTESTEES>
        <SI_JURY_FI>
            <ACTIF>Non</ACTIF>
        </SI_JURY_FI>
        <SI_JURY_FC>
            <ACTIF>Oui</ACTIF>
            <COMPOSITION>Le jury de certification est composé de trois personnes.</COMPOSITION>
        </SI_JURY_FC>
        <STATISTIQUES_PROMOTIONS>
            <STATISTIQUES_PROMOTION>
                <ANNEE>2023</ANNEE>
                <NOMBRE_CERTIFIES>4</NOMBRE_CERTIFIES>
            </STATISTIQUES_PROMOTION>
            <STATISTIQUES_PROMOTION>
                <ANNEE>2024</ANNEE>
                <NOMBRE_CERTIFIES>64</NOMBRE_CERTIFIES>
            </STATISTIQUES_PROMOTION>
        </STATISTIQUES_PROMOTIONS>
        <LIEN_URL_DESCRIPTION>▷ Certification « Piloter le référencement d'un site »           </LIEN_URL_DESCRIPTION>
        <OBJECTIFS_CONTEXTE>La certification s’adresse aux dirigeants de petites entreprises.    La certification permet de structurer la démarche.</OBJECTIFS_CONTEXTE>
        <ACTIF>Oui</ACTIF>
        <PREREQUIS_ENTREE_FORMATION>Un site internet ou un projet de site.</PREREQUIS_ENTREE_FORMATION>
    </FICHE>
    <FICHE>
        <NUMERO_FICHE>RS56</NUMERO_FICHE>
        <PARTENAIRES>
            <PARTENAIRE>
                <SIRET_PARTENAIRE>22222222200012</SIRET_PARTENAIRE>
                <ETAT_HABILITATION>Inactif</ETAT_HABILITATION>
            </PARTENAIRE>
        </PARTENAIRES>
        <CAPACITES_ATTESTEES>aptitude au vol aux instruments    connaissances dans les matières énumérées ci-dessus</CAPACITES_ATTESTEES>
        <STATISTIQUES_PROMOTIONS>
            <STATISTIQUES_PROMOTION>
                <ANNEE>2024</ANNEE>
                <NOMBRE_CERTIFIES>12</NOMBRE_CERTIFIES>
            </STATISTIQUES_PROMOTION>
        </STATISTIQUES_PROMOTIONS>
    </FICHE>
</FICHES>
"#;

const BLOCS_CSV: &str = concat!(
    "\"Numero_Fiche\";\"Bloc_Competences_Code\";\"Bloc_Competences_Libelle\"\r\n",
    // english-guard: allow (France Compétences CSV fixture)
    "\"RNCP183\";\"RNCP183BC01\";\"Monter et mettre en service des installations frigorifiques\"\r\n",
    // english-guard: allow (France Compétences CSV fixture)
    "\"RNCP183\";\"RNCP183BC02\";\"Assurer la maintenance des installations frigorifiques\"\r\n",
);

/// The pack import of this name.
/// The org pipeline a pack copied from its import `name` (D1050): id, version.
async fn pipeline_named(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    name: &str,
) -> (String, Value) {
    let (st, list) = call(
        server,
        "GET",
        "/api/v1/pipelines?limit=100",
        token,
        org,
        None,
    )
    .await;
    assert_eq!(st, 200, "{list}");
    let p = list["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == name)
        .unwrap_or_else(|| panic!("{name}: {list}"));
    (p["id"].as_str().unwrap().to_string(), p["version"].clone())
}

/// Starts a run of the pipeline `name` and waits for its end, `polls` × 100 ms.
async fn run_pipeline(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    name: &str,
    polls: u32,
) -> Value {
    let (id, _) = pipeline_named(server, token, org, name).await;
    let runs = format!("/api/v1/pipelines/{id}/runs");
    let (st, r) = call(server, "POST", &runs, token, org, None).await;
    assert_eq!(st, 202, "{r}");
    let path = format!("{runs}/{}", r["id"].as_str().unwrap());
    for _ in 0..polls {
        let (st, r) = call(server, "GET", &path, token, org, None).await;
        assert_eq!(st, 200, "{r}");
        if r["state"] == "done" || r["state"] == "failed" {
            return r;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("{name} never settled");
}

/// What the run's `write: objects` step wrote, by kind (D1050).
fn written(run: &Value) -> Value {
    run["steps"]
        .as_array()
        .and_then(|s| s.iter().rev().find(|s| s["step"] == "write"))
        .map(|s| s["manifest"]["written"]["counts"].clone())
        .unwrap_or(Value::Null)
}

/// Rows its first step of `step` gave, from the run's journal: for `write`,
/// the Table the copy keeps, before its objects.
fn rows_of(run: &Value, step: &str) -> Option<u64> {
    run["steps"]
        .as_array()?
        .iter()
        .find(|s| s["step"] == step)?["manifest"]["rows"]
        .as_u64()
}

async fn props_of(
    db: &DatabaseConnection,
    org: i64,
    type_key: &str,
    key: &str,
    value: &str,
) -> Value {
    db.query_one_raw(sea_orm::Statement::from_string(
        sea_orm::DatabaseBackend::Postgres,
        format!(
            "SELECT properties FROM objects WHERE org_id = {org} AND type_key = '{type_key}' \
                 AND valid_to IS NULL AND properties ->> '{key}' = '{value}'"
        ),
    ))
    .await
    .unwrap()
    .map(|r| r.try_get::<Value>("", "properties").unwrap())
    .unwrap_or(Value::Null)
}

#[tokio::test]
#[serial]
async fn france_competences_sheet_content() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        let mut ids = std::collections::HashMap::new();
        for (code, props) in [("RS0101", json!({"code": "RS0101"})), ("RNCP183", json!({"code": "RNCP183"}))] {
            let (st, r) = object(&server, &env.alice, org, "certification", code, props).await;
            assert_eq!(st, 201, "{r}");
            ids.insert(code, r["id"].as_str().unwrap().to_string());
        }
        for (name, siren) in [("A", "111111111"), ("B", "222222222"), ("C", "333333333")] {
            let (st, r) = object(&server, &env.alice, org, "organization", name, json!({"siren": siren})).await;
            assert_eq!(st, 201, "{r}");
            ids.insert(siren, r["id"].as_str().unwrap().to_string());
        }
        // Accreditations opened by fc_partners: A and B, not C.
        for siren in ["111111111", "222222222"] {
            let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org,
                Some(json!({"link_type": "accredited_for", "source_id": ids[siren], "target_id": ids["RS0101"]}))).await;
            assert_eq!(st, 201, "{r}");
        }

        // The night's exports, served by a data.gouv.fr stand-in; the RS zip is swapped.
        let one_file = |name: &str, body: &str| {
            use std::io::Write;
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(body.as_bytes()).unwrap();
            w.finish().unwrap().into_inner()
        };
        let csv_zip = one_file("export_fiches_CSV_Blocs_De_Competences_2026_10_20.csv", BLOCS_CSV);
        let rs = std::sync::Arc::new(std::sync::Mutex::new(one_file("export.xml", RS_XML)));
        let served = rs.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let dataset = json!({"title": "Répertoires", "resources": [
            {"title": "export-fiches-csv-2026-10-20.zip", "url": "https://static.data.gouv.fr/files/csv.zip",
             "format": "zip", "last_modified": "2026-10-20T03:00:00+00:00"},
            {"title": "export-fiches-rs-v4-1-2026-10-20.zip", "url": "https://static.data.gouv.fr/files/rs.zip",
             "format": "zip", "last_modified": "2026-10-20T03:00:00+00:00"}
        ]});
        let app = axum::Router::new()
            .route("/api/1/datasets/{id}/", axum::routing::get(move || async move { axum::Json(dataset) }))
            .route("/files/csv.zip", axum::routing::get(move || async move { csv_zip }))
            .route("/files/rs.zip", axum::routing::get(move || async move { served.lock().unwrap().clone() }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for host in ["www.data.gouv.fr", "static.data.gouv.fr"] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(host, &base);
        }

        // RNCP skill blocks, through the pack's copy (D1050).
        let r = run_pipeline(&server, &env.alice, org, "France Compétences · skill blocks", 600).await;
        assert_eq!(r["state"], "done", "{r}");
        let c = written(&r);
        assert_eq!((c["created"].clone(), c["links_opened"].clone()), (json!(2), json!(2)), "{r}");
        let b = props_of(&env.db, org, "skill", "ref", "RNCP183BC02").await;
        assert_eq!((b["rank"].as_f64(), b["nature"].clone()), (Some(2.0), json!("skill_block")), "{b}");

        // RS sheets: RS56 is not one of the org's, nothing of it is written.
        let sheets = "France Compétences · RS sheets (XML)";
        let r = run_pipeline(&server, &env.alice, org, sheets, 600).await;
        assert_eq!(r["state"], "done", "{r}");
        let c = written(&r);
        // Six competencies and their links, two accreditations completed
        // (C has none: none is opened), RS0101 enriched.
        assert_eq!((c["created"].clone(), c["links_opened"].clone(), c["links_updated"].clone(), c["updated"].clone()),
            (json!(6), json!(6), json!(2), json!(1)), "{r}");
        let c3 = props_of(&env.db, org, "skill", "ref", "RS0101-C3").await;
        assert_eq!(c3["rank"].as_f64(), Some(3.0), "{c3}");
        assert!(c3["label"].as_str().unwrap().starts_with("Optimiser les différents contenus"), "{c3}");  // english-guard: allow (French source data)
        assert_eq!(props_of(&env.db, org, "skill", "ref", "RS56-C1").await, Value::Null);
        let cert = props_of(&env.db, org, "certification", "code", "RS0101").await;
        assert_eq!(cert["certified_count"].as_f64(), Some(64.0), "{cert}");
        assert_eq!(cert["jury"], json!("Le jury de certification est composé de trois personnes."), "{cert}");  // english-guard: allow (French source data)
        assert!(cert["objectives"].as_str().unwrap().starts_with("La certification s’adresse"), "{cert}");
        let edges = env.db.query_all_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Postgres,
            format!("SELECT source_id, attributes FROM resource_edges WHERE org_id = {org} \
                     AND relation = 'accredited_for' AND valid_to IS NULL ORDER BY source_id"),
        )).await.unwrap();
        let states: Vec<(String, Value, Value)> = edges.iter().map(|r| {
            let a = r.try_get::<Value>("", "attributes").unwrap();
            (r.try_get::<String>("", "source_id").unwrap(), a["fc_state"].clone(), a["state_date"].clone())
        }).collect();
        assert_eq!(states.len(), 2, "no accreditation opened for C: {states:?}");
        // Edges are matched by organization: their ids are random UUIDs.
        let of = |siren: &str| states.iter().find(|s| s.0 == ids[siren]).cloned().unwrap();
        // A: one SIRET still active wins over the inactive one.
        assert_eq!((of("111111111").1, of("222222222").1), (json!("active"), json!("inactive")), "{states:?}");
        assert_eq!(of("222222222").2, json!("2026-05-12"));

        // A description over its 2,048 characters (`invalid: skip`): a
        // warning, the sheet keeps its value, the run is not refused.
        let long = RS_XML.replace(
            "▷ Certification « Piloter le référencement d'un site »",  // english-guard: allow (French source data)
            &"x".repeat(3_000),
        );
        *rs.lock().unwrap() = one_file("export.xml", &long);
        let r = run_pipeline(&server, &env.alice, org, sheets, 600).await;
        assert_eq!(r["state"], "done", "{r}");
        let w = r["steps"].as_array().unwrap().iter().rev().find(|s| s["step"] == "write").unwrap()["manifest"]["written"]["warnings"].clone();
        assert!(w.as_array().unwrap().iter().any(|w| w["column"] == "LIEN_URL_DESCRIPTION" && w["token"] == "max_length:2048"), "{r}");
        let c = written(&r);
        assert_eq!((c["updated"].clone(), c["closed"].clone()), (json!(0), json!(0)), "{r}");
        let cert = props_of(&env.db, org, "certification", "code", "RS0101").await;
        assert!(cert["objectives"].as_str().unwrap().starts_with("La certification s’adresse"), "{cert}");
    })
    .await;
}

/// `prefix` completed with its Luhn check digit.
fn with_luhn(prefix: &str) -> String {
    let sum: u32 = prefix
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = (b - b'0') as u32;
            if i % 2 == 0 {
                let x = d * 2;
                x / 10 + x % 10
            } else {
                d
            }
        })
        .sum();
    format!("{prefix}{}", (10 - sum % 10) % 10)
}

/// Memory of a partner import at the size of the real France Compétences
/// export (401,650 rows, 35 % on active certifications), run with its own
/// steps as *Run now* does. Prints the process peak RSS of the run:
/// `cargo test --test partner_watch partners_import_memory -- --ignored --nocapture`.
#[tokio::test]
#[serial]
#[ignore]
async fn partners_import_memory() {
    with_app(|server, env| async move {
        use sea_orm::Statement;
        const FICHES: usize = 4_000;
        const ROWS: usize = 401_650;
        const PARTNERS: usize = 100_000;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        let mut standard = String::from("\"Id_Fiche\";\"Numero_Fiche\";\"Intitule\";\"Nomenclature_Europe_Niveau\";\"Date_Decision\";\"Date_Fin_Enregistrement\";\"Date_Effet\";\"Actif\"\n");
        let mut certifiers = String::from("\"Numero_Fiche\";\"Siret_Certificateur\";\"Nom_Certificateur\"\n");
        for i in 0..FICHES {
            let state = if i % 20 < 7 { "ACTIVE" } else { "INACTIVE" };
            standard.push_str(&format!("\"{i}\";\"RS{}\";\"Fiche {i}\";\"\";\"15/01/2024\";\"15/01/2027\";\"\";\"{state}\"\n", 10_000 + i));
            certifiers.push_str(&format!("\"RS{}\";\"\t80259488700019\";\"TELEPILOTE\"\n", 10_000 + i));
        }
        // `shift` turns the scopes: a second run updates the links.
        let partners = |shift: usize| {
            let habs = ["HABILITATION_ORGA_FORM", "HABILITATION_FORMER", "HABILITATION_ORGANISER"];
            let mut out = String::from("\"Numero_Fiche\";\"Nom_Partenaire\";\"Siret_Partenaire\";\"Habilitation_Partenaire\"\n");
            for i in 0..ROWS {
                // Pairs of partner and sheet nearly all distinct, as in the export.
                let (p, fiche) = ((i * 7_919) % PARTNERS, (i / 7) % FICHES);
                let siret = with_luhn(&format!("{}0001", with_luhn(&format!("{}", 10_000_000 + p))));
                out.push_str(&format!("\"RS{}\";\"PARTENAIRE {p}\";\"\t{siret}\";\"{}\"\n", 10_000 + fiche, habs[(i + shift) % 3]));
            }
            out
        };
        let zip = std::sync::Arc::new(std::sync::Mutex::new(fc_zip_of(&standard, &certifiers, &partners(0))));
        let base = mock_datagouv(zip.clone()).await;
        unsafe { std::env::set_var("PNEX_DATAGOUV_API_URL", format!("{base}/api/1")) };
        let q = |sql: String| env.db.query_one_raw(Statement::from_string(sea_orm::DatabaseBackend::Postgres, sql));
        let _ = q;
        let (st, _) = call(&server, "PATCH", "/api/v1/ontology/packs/quali_watch/settings", &env.alice, org,
            Some(json!({"values": {"certifiers": "80259488700019"}}))).await;
        assert_eq!(st, 200);
        // Runs a pack import with its own steps; returns the run.
        let run = |name: &'static str| {
            let server = &server;
            let token = env.alice.clone();
            async move {
                run_pipeline(server, &token, org, name, 6_000).await
            }
        };
        let r = run("France Compétences · certifiers").await;
        assert_eq!(r["state"], "done", "{r}");
        let r = run("France Compétences · sheets").await;
        assert_eq!(r["state"], "done", "{r}");

        let hwm = || {
            std::fs::read_to_string("/proc/self/status").unwrap().lines()
                .filter(|l| l.starts_with("VmHWM:") || l.starts_with("VmRSS:"))
                .collect::<Vec<_>>().join(" ")
        };
        // Resets the peak (VmHWM) to the current RSS.
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        println!("before partners: {}", hwm());
        let t = std::time::Instant::now();
        let r = run("France Compétences · partners").await;
        println!("partners run: {} in {:?}, peak {}", r["state"], t.elapsed(), hwm());
        println!("rows {:?} args {}", rows_of(&r, "write"), r["args"]);
        assert_eq!(r["state"], "done", "{r}");

        // The next export: same partners, other scopes.
        *zip.lock().unwrap() = fc_zip_of(&standard, &certifiers, &partners(1));
        std::fs::write("/proc/self/clear_refs", "5").unwrap();
        println!("before update: {}", hwm());
        let t = std::time::Instant::now();
        let r = run("France Compétences · partners").await;
        println!("update run: {} in {:?}, peak {}", r["state"], t.elapsed(), hwm());
        println!("rows {:?} args {}", rows_of(&r, "write"), r["args"]);
        assert_eq!(r["state"], "done", "{r}");
        // The org id comes back in the next test: its staging is emptied.
        empty_staging(org).await;
        unsafe { std::env::remove_var("PNEX_DATAGOUV_API_URL") };
    })
    .await;
}

/// D575, acceptance of OP1.4: one schedule on the last import runs the five France
/// Compétences imports in the order they need, and a missing file stops only what
/// waits for it.
#[tokio::test]
#[serial]
async fn france_competences_from_one_schedule() {
    with_app(|server, env| async move {
        use std::io::Write;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        empty_staging(org).await;
        let (st, _) = call(&server, "PATCH", "/api/v1/ontology/packs/quali_watch/settings", &env.alice, org,
            Some(json!({"values": {"certifiers": "80259488700019"}}))).await;
        assert_eq!(st, 200);

        // The night's two exports; a sheet of a block and a sheet of the XML are held.
        let blocks = BLOCS_CSV.replace("RNCP183", "RS6765");
        let xml = RS_XML.replace("RS0101", "RS6765");
        let csv_zip = |with_standard: bool| {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let mut files = vec![
                ("export_fiches_CSV_Certificateurs_2026_10_20.csv", FC_CERTIFIERS.to_string()),
                ("export_fiches_CSV_Partenaires_2026_10_20.csv", fc_partners(&[])),
                ("export_fiches_CSV_Blocs_De_Competences_2026_10_20.csv", blocks.clone()),
            ];
            if with_standard {
                files.push(("export_fiches_CSV_Standard_2026_10_20.csv", FC_STANDARD.to_string()));
            }
            for (name, body) in files {
                w.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                w.write_all(body.as_bytes()).unwrap();
            }
            w.finish().unwrap().into_inner()
        };
        let rs_zip = {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            w.start_file("export.xml", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(xml.as_bytes()).unwrap();
            w.finish().unwrap().into_inner()
        };
        let zip = std::sync::Arc::new(std::sync::Mutex::new(csv_zip(true)));
        let served = zip.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let dataset = json!({"title": "Répertoires", "resources": [
            {"title": "export-fiches-csv-2026-10-20.zip", "url": "https://static.data.gouv.fr/files/csv.zip",
             "format": "zip", "last_modified": "2026-10-20T03:00:00+00:00"},
            {"title": "export-fiches-rs-v4-1-2026-10-20.zip", "url": "https://static.data.gouv.fr/files/rs.zip",
             "format": "zip", "last_modified": "2026-10-20T03:00:00+00:00"}
        ]});
        let app = axum::Router::new()
            .route("/api/1/datasets/{id}/", axum::routing::get(move || async move { axum::Json(dataset) }))
            .route("/files/csv.zip", axum::routing::get(move || async move { served.lock().unwrap().clone() }))
            .route("/files/rs.zip", axum::routing::get(move || async move { rs_zip }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        // The shipped France Compétences pipelines read these hosts (D942).
        for host in ["www.data.gouv.fr", "static.data.gouv.fr"] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(host, &base);
        }
        unsafe { std::env::set_var("PNEX_DATAGOUV_API_URL", format!("{base}/api/1")) };
        let (last, _) = pipeline_named(&server, &env.alice, org, "France Compétences · RS sheets (XML)").await;
        let due = format!("UPDATE pipelines SET next_run_at = now() - interval '1 minute' WHERE id = '{last}'");
        let run_build = |s: String| {
            let (server, token, db) = (&server, env.alice.clone(), env.db.clone());
            async move {
                db.execute_unprepared(&s).await.unwrap();
                pnex_backend::services::data_builds::tick(&db).await.unwrap();
                let (_, list) = call(server, "GET", "/api/v1/data-builds", &token, org, None).await;
                let id = list["results"][0]["id"].as_str().expect("a build").to_string();
                assert_eq!(list["results"][0]["trigger"], "schedule", "{list}");
                for _ in 0..600 {
                    pnex_backend::services::data_builds::tick(&db).await.unwrap();
                    let (_, b) = call(server, "GET", &format!("/api/v1/data-builds/{id}"), &token, org, None).await;
                    if b["state"] != "running" {
                        return b;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                panic!("build {id} never ended");
            }
        };
        let states = |b: &Value| b["steps"].as_array().unwrap().iter()
            .map(|s| s["state"].as_str().unwrap().to_string()).collect::<Vec<_>>();

        let b = run_build(due.clone()).await;
        assert_eq!(b["state"], "done", "{b}");
        assert_eq!(states(&b), ["done", "done", "done", "done", "done"], "{b}");
        let n = |sql: String| { let db = env.db.clone(); async move {
            db.query_one_raw(sea_orm::Statement::from_string(sea_orm::DatabaseBackend::Postgres, sql))
                .await.unwrap().unwrap().try_get::<i64>("", "n").unwrap() } };
        let objects = |t: &'static str| format!(
            "SELECT count(*)::bigint AS n FROM objects WHERE org_id = {org} AND type_key = '{t}' AND valid_to IS NULL");
        assert_eq!(n(objects("certification")).await, 2, "certifiers ran first");
        assert!(n(objects("skill")).await > 2, "blocks and competencies, on what the first ones wrote");
        assert_eq!(n(format!("SELECT count(*)::bigint AS n FROM resource_edges WHERE org_id = {org} \
            AND relation = 'accredited_for' AND valid_to IS NULL")).await, 3, "partners, on the sheets kept");

        // The next export lost a file: sheets fail, what waits is blocked and keeps
        // its data, certifiers ran.
        let skills = n(objects("skill")).await;
        *zip.lock().unwrap() = csv_zip(false);
        let b = run_build(due).await;
        assert_eq!(b["state"], "failed", "{b}");
        assert_eq!(states(&b), ["done", "failed", "blocked", "blocked", "blocked"], "{b}");
        assert_eq!(b["args"]["step"], "France Compétences · sheets", "{b}");
        assert!(b["code"].is_string(), "{b}");
        assert_eq!(n(objects("skill")).await, skills);
        empty_staging(org).await;
        unsafe { std::env::remove_var("PNEX_DATAGOUV_API_URL") };
    })
    .await;
}

/// A deployed flow made of `nodes` (one version, deployed).
async fn deploy_graph(db: &DatabaseConnection, org: i64, nodes: Value) -> i64 {
    use pnex_backend::models::_entities::{flow_versions, flows};
    use sea_orm::{ActiveModelTrait, Set};
    let flow = flows::ActiveModel {
        name: Set("network".into()),
        status: Set(pnex_core::FLOW_STATUS_DEPLOYED.into()),
        org_id: Set(org),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let version = flow_versions::ActiveModel {
        source_ref: Set("test".into()),
        flow_id: Set(flow.id),
        version_number: Set(1),
        graph: Set(json!({ "nodes": nodes })),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let id = flow.id;
    let mut am: flows::ActiveModel = flow.into();
    am.deployed_version_id = Set(Some(version.id));
    am.update(db).await.unwrap();
    id
}

/// D1247: the position of a profile's city is written by a flow, forgotten with a null
/// when the city changes, and forgetting nothing writes nothing.
#[tokio::test]
#[serial]
async fn a_flow_keeps_then_forgets_the_position_of_a_city() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        for pack in ["companies", "web_presence", "watch", "prospecting_b2b"] {
            install(&server, &env.alice, org, pack).await;
        }
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-pw-1") };
        let flow = deploy_graph(&env.db, org, json!([
            {"id": "new", "kind": "object_upsert", "config": {"object_type": "person", "key": "profile_url"}},
            {"id": "keep", "kind": "object_upsert", "config": {"object_type": "person", "key": "id"}},
            {"id": "todo", "kind": "ontology_query", "config": {"object_type": "person", "limit": 10, "filters": [
                {"key": "profile_city", "op": "exists"}, {"key": "profile_city_located", "op": "missing"}]}}
        ])).await;
        let node = |id: &str| json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": id});
        let (_, p) = internal(&server, "upsert", json!({"node": node("new"), "title": "Ana Roy",
            "properties": {"profile_url": "https://www.linkedin.com/in/ana-roy", "profile_city": "Paris"}})).await;
        let keep = |props: Value| json!({"node": node("keep"), "object_id": p["object"]["id"], "properties": props});
        let todo = json!({"node": node("todo")});
        let forget = json!({"profile_city_located": null, "profile_location": null});

        let (st, same) = internal(&server, "upsert", keep(forget.clone())).await;
        assert_eq!((st, &same["object"]["version"]), (200, &p["object"]["version"]), "{same}");
        let (_, q) = internal(&server, "query", todo.clone()).await;
        assert_eq!(q["rows"].as_array().map(Vec::len), Some(1), "{q}");
        let place = json!({"lat": 48.85, "lon": 2.35});
        let (_, kept) = internal(&server, "upsert", keep(json!({"profile_city_located": "Paris", "profile_location": place}))).await;
        assert_eq!(kept["object"]["properties"]["profile_location"], place, "{kept}");
        let (_, q) = internal(&server, "query", todo.clone()).await;
        assert_eq!(q["rows"].as_array().map(Vec::len), Some(0), "{q}");
        let (_, gone) = internal(&server, "upsert", keep(forget)).await;
        assert!(gone["object"]["properties"].get("profile_location").is_none(), "{gone}");
        let (_, q) = internal(&server, "query", todo).await;
        assert_eq!(q["rows"].as_array().map(Vec::len), Some(1), "{q}");
    })
    .await;
}

/// D723: an object an outside system owns keeps that system's dates, and a sync that
/// repeats the same values writes no new version. Any other write has the server's dates.
#[tokio::test]
#[serial]
async fn an_external_sync_keeps_the_dates_of_its_source() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        for pack in ["companies", "web_presence", "watch", "prospecting_b2b", "crm"] {
            install(&server, &env.alice, org, pack).await;
        }
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-pw-1") };
        let flow = deploy_graph(&env.db, org, json!([
            {"id": "x", "kind": "object_upsert", "config": {"object_type": "opportunity", "key": "@external:erp"}},
            {"id": "i", "kind": "object_upsert", "config": {"object_type": "opportunity", "key": "id"}}
        ])).await;
        let node = |id: &str| json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": id});
        let sync = |props: Value| json!({"node": node("x"), "external_id": "7", "title": "Deal", "properties": props});
        let won = json!({"stage": "won", "closed_on": "2025-06-01", "stage_entered_on": "2025-06-02"});
        let (st, a) = internal(&server, "upsert", sync(won.clone())).await;
        assert_eq!((st, a["object"]["properties"].clone()), (200, won.clone()), "{a}");
        let (_, b) = internal(&server, "upsert", sync(won)).await;
        assert_eq!(b["object"]["version"], a["object"]["version"], "{b}");
        // An open deal whose source still has a closing date: none is kept, nothing is rewritten.
        let open = json!({"stage": "discovery", "closed_on": "2025-06-01", "stage_entered_on": "2025-07-01"});
        let (_, c) = internal(&server, "upsert", sync(open.clone())).await;
        assert_eq!(c["object"]["properties"], json!({"stage": "discovery", "stage_entered_on": "2025-07-01"}), "{c}");
        let (_, d) = internal(&server, "upsert", sync(open)).await;
        assert_eq!(d["object"]["version"], c["object"]["version"], "{d}");
        // Not a sync: the date sent is ignored, and alone it changes nothing.
        let (st, e) = internal(&server, "upsert", json!({"node": node("i"), "object_id": c["object"]["id"],
            "properties": {"stage_entered_on": "2000-01-01"}})).await;
        assert_eq!((st, e["object"]["version"].clone()), (200, c["object"]["version"].clone()), "{e}");
        assert_eq!(e["object"]["properties"]["stage_entered_on"], "2025-07-01");

        // A pipeline copies its source too: same dates, and the same rows write nothing.
        let document = common::objects_pipeline("deals", r#"
objects:
  - as: deal
    type: opportunity
    key: ref
    title: name
    properties:
      ref: id
      stage: stage
      closed_on: closed
      stage_entered_on: entered
"#, false);
        common::create_pipeline(&server, &env.alice, org, "Deals", &document).await;
        let csv = "id;name;stage;closed;entered\nA;Won deal;won;2025-06-01;2025-06-02\nB;Open deal;discovery;2025-06-01;2025-07-01\n";
        let mut versions = Vec::new();
        for _ in 0..2 {
            common::load_table(&server, &env.alice, org, "deals", csv.as_bytes()).await;
            let r = run_pipeline(&server, &env.alice, org, "Deals", 600).await;
            assert_eq!(r["state"], "done", "{r}");
            let (_, q) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org,
                Some(json!({"type_key": "opportunity", "filters": [{"key": "ref", "op": "exists"}]}))).await;
            let rows: Vec<Value> = q["rows"].as_array().unwrap().iter().map(|r| &r["object"])
                .map(|o| json!([o["version"], o["properties"]["closed_on"], o["properties"]["stage_entered_on"]])).collect();
            versions.push(rows);
        }
        assert_eq!(versions[0], [json!([1, null, "2025-07-01"]), json!([1, "2025-06-01", "2025-06-02"])]);
        assert_eq!(versions[1], versions[0]);
    })
    .await;
}

/// The DGEFP list and the CPF catalogue, as opendatasoft serves them; the
/// SIRENs the DGEFP mock was asked for are recorded.
async fn mock_training_registers(
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    partner: &str,
    outsider_siret: &str,
) -> String {
    use axum::extract::RawQuery;
    use axum::routing::get;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let partner = partner.to_string();
    let p2 = partner.clone();
    let outsider = outsider_siret.to_string();
    let asked_cpf = asked.clone();
    let dgefp = move |RawQuery(q): RawQuery| {
        let (asked, partner) = (asked.clone(), partner.clone());
        async move {
            let q = q.unwrap_or_default();
            let siren = q
                .split("refine=siren%3A")
                .nth(1)
                .or(q.split("refine=siren:").nth(1))
                .unwrap_or_default()
                .chars()
                .take(9)
                .collect::<String>();
            asked.lock().unwrap().push(siren.clone());
            let results = if siren == partner {
                vec![
                    json!({"siren": partner, "numerodeclarationactivite": "11000000000",
                    "certifications_actionsdeformation": "true", "certifications_bilansdecompetences": "false",
                    "certifications_vae": null, "certifications_actionsdeformationparapprentissage": "false",
                    "certifications": ["Actions de formations"],
                    "informationsdeclarees_datedernieredeclaration": "11/04/2026"}),
                ]
            } else {
                vec![]
            };
            axum::Json(json!({"total_count": results.len(), "results": results}))
        }
    };
    let cpf = move |RawQuery(q): RawQuery| {
        let (partner, outsider, asked) = (p2.clone(), outsider.clone(), asked_cpf.clone());
        async move {
            let q = q.unwrap_or_default();
            let code = q
                .split("code_inventaire%3A")
                .nth(1)
                .or(q.split("code_inventaire:").nth(1))
                .unwrap_or_default();
            asked.lock().unwrap().push(format!(
                "cpf:{}",
                code.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            ));
            let row = |siret: &str, of: &str, num: &str| {
                json!({
                "date_extract": "2026-10-23", "nom_of": of, "type_referentiel": "RS",
                "code_inventaire": "0101", "code_rncp": "-1", "siret": siret,
                "numero_formation": num, "intitule_formation": "Piloter le référencement d'un site",  // english-guard: allow (French source data)
                "nombre_heures_total_mean": 7, "frais_ttc_tot_mean": 1650.0, "nb_session_a_distance": 1})
            };
            let rows = if q.contains("code_inventaire%3A0101") || q.contains("code_inventaire:0101")
            {
                vec![
                    row(&format!("{partner}00024"), "OF EXEMPLE", "P_SEO"),
                    // The same training in another region: one offer.
                    row(&format!("{partner}00024"), "OF EXEMPLE", "P_SEO"),
                    row(&outsider, "OF HORS RESEAU", "S_SEO"),
                ]
            } else {
                vec![]
            };
            axum::Json(Value::Array(rows))
        }
    };
    let app = axum::Router::new()
        .route(
            "/api/explore/v2.1/catalog/datasets/liste-publique-des-of-v2/records",
            get(dgefp),
        )
        .route(
            "/api/explore/v2.1/catalog/datasets/moncompteformation_catalogueformation/exports/json",
            get(cpf),
        );
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    base
}

/// partners.md D402–D405: the training registers are queried for the
/// network only, CPF offers arrive by certification (an outsider selling
/// it included), and a query reads the network with its links.
#[tokio::test]
#[serial]
async fn network_registers_and_query() {
    with_app(|server, env| async move {
        use sea_orm::Statement;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        let (partner, certifier, stranger) = (with_luhn("83037034"), with_luhn("79015057"), with_luhn("11122233"));
        let outsider_siret = format!("{}00011", with_luhn("88024436"));
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let base = mock_training_registers(asked.clone(), &partner, &outsider_siret).await;
        let sql = |s: String| env.db.execute_raw(Statement::from_string(sea_orm::DatabaseBackend::Postgres, s));
        for host in ["dgefp.opendatasoft.com", "opendata.caissedesdepots.fr"] {
            pnex_backend::services::pipeline_engine::store::route_for_tests(host, &base);
        }
        let (_, cert) = object(&server, &env.alice, org, "certification", "RS0101",
            json!({"code": "RS0101", "number": "0101", "register": "rs", "official_title": "Piloter le référencement d'un site"})).await;  // english-guard: allow (French source data)
        // D422: another certification of the network, not in the setting.
        let (_, other_cert) = object(&server, &env.alice, org, "certification", "RS9999",
            json!({"code": "RS9999", "number": "9999", "register": "rs", "official_title": "Autre"})).await;
        let other = with_luhn("44455566");
        let mut ids = std::collections::HashMap::new();
        for (name, siren) in [("OF EXEMPLE", &partner), ("CERTIF EXEMPLE", &certifier), ("STRANGER", &stranger), ("OTHER", &other)] {
            let (st, r) = object(&server, &env.alice, org, "organization", name, json!({"siren": siren})).await;
            assert_eq!(st, 201, "{r}");
            ids.insert(name, r["id"].as_str().unwrap().to_string());
        }
        for (link, from, attrs) in [("accredited_for", "OF EXEMPLE", json!({"scope": "both", "fc_state": "active"})), ("holds", "CERTIF EXEMPLE", json!({}))] {
            let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org,
                Some(json!({"link_type": link, "source_id": ids[from], "target_id": cert["id"], "attributes": attrs}))).await;
            assert_eq!(st, 201, "{r}");
        }
        let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org,
            Some(json!({"link_type": "accredited_for", "source_id": ids["OTHER"], "target_id": other_cert["id"], "attributes": {"scope": "both", "fc_state": "active"}}))).await;
        assert_eq!(st, 201, "{r}");
        let (st, r) = call(&server, "PATCH", "/api/v1/ontology/packs/quali_watch/settings", &env.alice, org,
            Some(json!({"values": {"certifications": " rs0101 ; "}}))).await;
        assert_eq!(st, 200, "{r}");
        let run = |name: &'static str| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                let r = run_pipeline(server, &token, org, name, 300).await;
                assert_eq!(r["state"], "done", "{name}: {r}");
                r
            }
        };

        // D403: the partner and the certifier, never the stranger; D422:
        // nor the network of a certification outside the setting.
        run("DGEFP · training organizations (network)").await;
        let mut got = asked.lock().unwrap().clone();
        got.sort();
        let mut want = vec![partner.clone(), certifier.clone()];
        want.sort();
        assert_eq!(got, want);
        let p = props_of(&env.db, org, "organization", "siren", &partner).await;
        assert_eq!((p["nda"].as_str(), p["qualiopi"].as_bool(), p["qualiopi_assessments"].as_bool()), (Some("11000000000"), Some(true), Some(false)), "{p}");
        assert_eq!((p["qualiopi_categories"].as_str(), p["qualiopi_updated"].as_str()), (Some("Actions de formations"), Some("2026-04-11")), "{p}");
        assert!(p.get("qualiopi_vae").is_none(), "a null flag writes nothing: {p}");

        // D405: one offer per training, the outsider created.
        let r = run("CPF catalogue · RS certifications").await;
        assert!(r["diff"]["errors"].as_array().is_none_or(|e| e.is_empty()), "{r}");
        let cpf: Vec<String> = asked.lock().unwrap().iter().filter(|a| a.starts_with("cpf:")).cloned().collect();
        assert_eq!(cpf, vec!["cpf:0101".to_string()], "the setting's certification only");
        let o = props_of(&env.db, org, "cpf_offer", "id_action", "P_SEO").await;
        assert_eq!((o["duration_hours"].as_f64(), o["remote"].as_bool(), o["seen_on"].as_str()), (Some(7.0), Some(true), Some("2026-10-23")), "{o}");
        let outsider = props_of(&env.db, org, "organization", "siren", &outsider_siret[..9]).await;
        assert!(outsider.is_object(), "the outsider selling the certification exists");
        let n = sql(format!("SELECT 1 FROM resource_edges WHERE org_id = {org} AND relation = 'offer_of' AND valid_to IS NULL")).await.unwrap();
        assert_eq!(n.rows_affected(), 2);

        // D402: the partners of RS0101 with their accreditations, and the
        // certification with its offers.
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-pw-1") };
        let flow = deploy_graph(&env.db, org, json!([
            {"id": "net", "kind": "ontology_query", "config": {"object_type": "certification",
              "filters": [{"key": "code", "op": "in", "value": ["RS0101"]}],
              "traverse": [{"link_type": "accredited_for", "direction": "in"}],
              "with_links": ["accredited_for", "has_website"]}},
            {"id": "offers", "kind": "ontology_query", "config": {"object_type": "certification",
              "filters": [{"key": "code", "op": "in", "value": ["RS0101"]}],
              "with_links": ["offer_for", "holds"]}},
            {"id": "watched", "kind": "ontology_query", "config": {"object_type": "certification",
              "filters": [{"key": "code", "op": "in", "value": "$setting.quali_watch.certifications"}]}}
        ])).await;
        let node = |id: &str| json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": id});
        let (st, r) = internal(&server, "query", json!({"node": node("net")})).await;
        assert_eq!((st, r["count"].clone()), (200, json!(1)), "{r}");
        assert_eq!(r["rows"][0]["object"]["title"], "OF EXEMPLE");
        let h = &r["rows"][0]["links"]["accredited_for"][0];
        assert_eq!((h["direction"].as_str(), h["attributes"]["scope"].as_str(), h["other"]["properties"]["code"].as_str()),
            (Some("out"), Some("both"), Some("RS0101")), "{r}");
        assert!(r["rows"][0]["links"].get("has_website").is_none(), "no site, no key: {r}");
        let (st, r) = internal(&server, "query", json!({"node": node("offers")})).await;
        assert_eq!(st, 200, "{r}");
        let l = &r["rows"][0]["links"];
        assert_eq!(l["offer_for"].as_array().map(Vec::len), Some(2), "{r}");
        assert_eq!((l["offer_for"][0]["direction"].as_str(), l["holds"][0]["other"]["title"].as_str()), (Some("in"), Some("CERTIF EXEMPLE")), "{r}");
        // D423: the setting's certifications only, every one when empty.
        let (st, r) = internal(&server, "query", json!({"node": node("watched")})).await;
        assert_eq!((st, r["count"].clone(), r["rows"][0]["object"]["title"].clone()), (200, json!(1), json!("RS0101")), "{r}");
        let (st, _) = call(&server, "PATCH", "/api/v1/ontology/packs/quali_watch/settings", &env.alice, org,
            Some(json!({"values": {"certifications": ""}}))).await;
        assert_eq!(st, 200);
        let (_, r) = internal(&server, "query", json!({"node": node("watched")})).await;
        assert_eq!(r["count"], json!(2), "{r}");
        unsafe { std::env::remove_var("PNEX_FLOW_RUNTIME_TOKEN") };
    })
    .await;
}

/// A deployed flow of `org` holding one `check_record` node `k`.
async fn deploy_check_record(db: &DatabaseConnection, org: i64) -> i64 {
    use pnex_backend::models::_entities::{flow_versions, flows};
    use sea_orm::{ActiveModelTrait, Set};
    let flow = flows::ActiveModel {
        name: Set("checks".into()),
        status: Set(pnex_core::FLOW_STATUS_DEPLOYED.into()),
        org_id: Set(org),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let version = flow_versions::ActiveModel {
        source_ref: Set("test".into()),
        flow_id: Set(flow.id),
        version_number: Set(1),
        graph: Set(json!({ "nodes": [{"id": "k", "kind": "check_record"}] })),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let id = flow.id;
    let mut am: flows::ActiveModel = flow.into();
    am.deployed_version_id = Set(Some(version.id));
    am.update(db).await.unwrap();
    id
}

#[tokio::test]
#[serial]
async fn check_runs_feed_watch_cases_only_on_change() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-pw-1") };
        let flow = deploy_check_record(&env.db, org).await;
        let node = json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": "k"});
        let (_, cert) = object(&server, &env.alice, org, "certification", "RS0101", json!({"code": "RS0101"})).await;
        let (_, acme) = object(&server, &env.alice, org, "organization", "ACME", json!({"siren": "123456789"})).await;
        let (_, beta) = object(&server, &env.alice, org, "organization", "Beta", json!({"siren": "987654321"})).await;
        let run = |subject: &Value, siren: &str, rules: Value| json!({"node": node, "run": {
            "check": "quali_watch.network", "subject_id": subject["id"], "scope_ids": [cert["id"]],
            "rules": rules, "objects": [cert["id"]],
            "case": {"key": format!("qw:RS0101:{siren}"), "title": format!("Watch RS0101 · {siren}"),
                     "parent_key": "qw:RS0101", "parent_title": "Watch RS0101"}}});
        let ok = json!([{"code": "ADM-02", "version": 1, "result": "ok"}]);

        // Three identical runs: one case, one event, the next two only count.
        let (st, first) = internal(&server, "check", run(&acme, "123456789", ok.clone())).await;
        assert_eq!((st, first["changed"].clone(), first["result"].clone()), (200, json!(true), json!("ok")), "{first}");
        let case_id = first["case_id"].as_str().unwrap().to_string();
        for _ in 0..2 {
            let (st, same) = internal(&server, "check", run(&acme, "123456789", ok.clone())).await;
            assert_eq!((st, same["changed"].clone(), same["event_id"].clone()), (200, json!(false), first["event_id"].clone()), "{same}");
        }
        let (st, ws) = call(&server, "GET", &format!("/api/v1/cases/{case_id}/workspace"), &env.alice, org, None).await;
        assert_eq!(st, 200, "{ws}");
        assert_eq!(ws["events"].as_array().unwrap().len(), 1, "{ws}");
        assert_eq!(ws["events"][0]["event"]["properties"]["origin"], "flow");
        assert_eq!(ws["case"]["properties"]["watch_state"], "ok");
        assert_eq!(ws["parents"][0]["title"], "Watch RS0101", "opened under its parent");
        assert_eq!(ws["checks"][0]["runs_since_change"], 3, "{ws}");
        assert_eq!(ws["checks"][0]["source_ref"], format!("flow:{flow}@1:k"));

        // A change closes the open event and opens a new one.
        let finding = json!([{"code": "ADM-02", "version": 1, "result": "finding", "finding_id": beta["id"]}]);
        let (st, changed) = internal(&server, "check", run(&acme, "123456789", finding)).await;
        assert_eq!((st, changed["changed"].clone(), changed["case_id"].as_str()), (200, json!(true), Some(case_id.as_str())), "{changed}");
        let (_, ws) = call(&server, "GET", &format!("/api/v1/cases/{case_id}/workspace"), &env.alice, org, None).await;
        let events = ws["events"].as_array().unwrap();
        assert_eq!(events.len(), 2, "{ws}");
        let old = events.iter().find(|e| e["event"]["id"] == first["event_id"]).unwrap();
        assert_eq!(old["event"]["properties"]["occurred"]["precision"], "range");
        assert_eq!(ws["case"]["properties"]["watch_state"], "finding");
        assert_eq!(ws["checks"][0]["result"], "finding");

        // Two simultaneous first runs of a new subject open one case.
        let (a, b) = tokio::join!(
            internal(&server, "check", run(&beta, "987654321", ok.clone())),
            internal(&server, "check", run(&beta, "987654321", ok.clone())),
        );
        assert_eq!((a.0, b.0), (200, 200), "{} {}", a.1, b.1);
        assert_eq!(a.1["case_id"], b.1["case_id"]);
        let cases = env.db.execute_unprepared(&format!(
            "SELECT 1 FROM objects WHERE org_id = {org} AND type_key = 'case' \
             AND properties->>'watch_key' = 'qw:RS0101:987654321'")).await.unwrap();
        assert_eq!(cases.rows_affected(), 1);

        // An id of another org is refused, nothing recorded.
        let bob_org = personal_org(&server, &env.bob).await;
        install(&server, &env.bob, bob_org, "quali_watch").await;
        let (_, foreign) = object(&server, &env.bob, bob_org, "organization", "Other", json!({"siren": "111111111"})).await;
        let (st, e) = internal(&server, "check", run(&foreign, "111111111", ok.clone())).await;
        assert_eq!(st, 400, "{e}");
        // A stale node is refused.
        let mut stale = run(&acme, "123456789", ok);
        stale["node"]["version"] = json!(2);
        let (st, _) = internal(&server, "check", stale).await;
        assert_eq!(st, 403);

        // SEC-145: a case the deployer may not see is recorded, its ids never go back.
        env.db.execute_unprepared(&format!(
            "INSERT INTO markings (id, org_id, key, name) VALUES (gen_random_uuid(), {org}, 'hr', 'HR'); \
             INSERT INTO object_markings (object_id, marking_id) \
             SELECT '{case_id}', id FROM markings WHERE org_id = {org} AND key = 'hr'")).await.unwrap();
        let back = json!([{"code": "ADM-02", "version": 1, "result": "ok"}]);
        let (st, hidden) = internal(&server, "check", run(&acme, "123456789", back)).await;
        assert_eq!((st, hidden["changed"].clone()), (200, json!(true)), "{hidden}");
        assert_eq!((hidden["case_id"].clone(), hidden["event_id"].clone()), (Value::Null, Value::Null), "{hidden}");
        assert!(!hidden.to_string().contains(&case_id), "{hidden}");
        env.db.execute_unprepared(&format!("DELETE FROM object_markings WHERE object_id = '{case_id}'")).await.unwrap();

        // D431: a pipeline updating a watched partner counts a run in its case.
        let csv = "siret;raison_sociale;code_certification;perimetre;date_debut_habilitation;declaree_france_competences\n\
                   123456789 00012;ACME SAS;RS0101;les_deux;01/02/2024;oui\n";
        common::load_table(&server, &env.alice, org, "network_sheet", csv.as_bytes()).await;
        objects_pipeline(&server, &env.alice, org, "Network sheet", "network_sheet", false).await;
        let r = run_pipeline(&server, &env.alice, org, "Network sheet", 600).await;
        assert_eq!(r["state"], "done", "{r}");
        let (_, ws) = call(&server, "GET", &format!("/api/v1/cases/{case_id}/workspace"), &env.alice, org, None).await;
        assert!(
            ws["checks"].as_array().unwrap().iter().any(|c| c["check"].as_str().is_some_and(|c| c.starts_with("import:"))),
            "{ws}"
        );
    })
    .await;
}

async fn flow_call(server: &axum_test::TestServer, path: &str, body: Value) -> (u16, Value) {
    let res = server
        .post(&format!("/internal/flow/{path}"))
        .add_header("x-pnex-flow-token", "tok-pw-1")
        .json(&body)
        .await;
    let status = res.status_code().as_u16();
    (
        status,
        serde_json::from_str(&res.text()).unwrap_or(Value::Null),
    )
}

#[tokio::test]
#[serial]
async fn programme_text_in_and_cross_table_out() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "quali_watch").await;
        unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_TOKEN", "tok-pw-1") };
        let flow = common::deploy_nodes(&env.db, org, json!([
            {"id": "q", "kind": "ontology_query", "config": {"object_type": "certification",
              "filters": [{"key": "id", "op": "eq", "value": "$msg.object.id"}]}},
            {"id": "d", "kind": "document_text"},
            {"id": "w", "kind": "sheet_write"}
        ])).await;
        let node = |id: &str| json!({"org_id": org, "flow_id": flow, "version": 1, "node_id": id});
        let (_, cert) = object(&server, &env.alice, org, "certification", "RS0101", json!({"code": "RS0101"})).await;
        object(&server, &env.alice, org, "certification", "RS1", json!({"code": "RS1"})).await;

        // D415: an action's flow reads the object it names, by id.
        let (st, q) = flow_call(&server, "ontology/query", json!({"node": node("q"), "values": [cert["id"]]})).await;
        assert_eq!((st, q["count"].clone()), (200, json!(1)), "{q}");
        assert_eq!(q["rows"][0]["object"]["id"], cert["id"]);

        // D416: the text of a document of the media library.
        let res = server
            .post("/api/v1/media?filename=programme.txt")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .add_header("Content-Type", "application/octet-stream")
            .bytes(b"Chapitre 01 : Cadrer le projet (2 h)\nParties repondant a C1".to_vec().into())
            .await;
        assert_eq!(res.status_code().as_u16(), 201, "{}", res.text());
        let media = res.json::<Value>()["id"].as_str().unwrap().to_string();
        let (st, t) = flow_call(&server, "document-text", json!({"node": node("d"), "media_id": media})).await;
        assert_eq!(st, 200, "{t}");
        assert!(t["text"].as_str().unwrap().contains("Chapitre 01"), "{t}");
        assert_eq!(t["version"], 1);
        // Another org's media is not found; a write node cannot read.
        let (st, _) = flow_call(&server, "document-text", json!({"node": node("d"), "media_id": uuid::Uuid::new_v4().to_string()})).await;
        assert_eq!(st, 404);
        let (st, _) = flow_call(&server, "document-text", json!({"node": node("w"), "media_id": media})).await;
        assert_eq!(st, 403);

        // D420: a workbook, a new version at each write of the same name.
        let book = json!({"name": "Cross table RS0101", "sheets": [{"name": "RS0101",
            "cells": [{"ref": "B1", "value": "Tableau", "bold": true}, {"ref": "B9", "value": "C1. Cadrer", "wrap": true}],
            "merges": ["B1:E1"], "widths": {"B": 50}}]});
        let (st, w1) = flow_call(&server, "sheet-write", json!({"node": node("w"), "workbook": book})).await;
        assert_eq!(st, 200, "{w1}");
        assert_eq!((w1["version"].clone(), w1["filename"].clone()), (json!(1), json!("Cross table RS0101.xlsx")));
        let (_, w2) = flow_call(&server, "sheet-write", json!({"node": node("w"), "workbook": book})).await;
        assert_eq!((w2["media_id"].clone(), w2["version"].clone()), (w1["media_id"].clone(), json!(2)));
        let mut bad = book.clone();
        bad["sheets"][0]["cells"][0]["ref"] = json!("b1");
        let (st, e) = flow_call(&server, "sheet-write", json!({"node": node("w"), "workbook": bad})).await;
        assert_eq!((st, e["args"]["field"].clone()), (400, json!("cells")), "{e}");
    })
    .await;
}

/// One slice of the press feed, zipped as GDELT serves it.
fn gkg_zip() -> Vec<u8> {
    use std::io::Write;
    let line = |url: &str, orgs: &str, lang: &str, title: &str| {
        let mut c = vec![String::new(); 27];
        c[1] = "20261102121500".into();
        c[3] = "news.example.org".into();
        c[4] = url.into();
        c[13] = orgs.into();
        c[15] = "-2.5,1,2".into();
        c[25] = lang.into();
        c[26] = format!("<PAGE_TITLE>{title}</PAGE_TITLE>");
        c.join("\t")
    };
    let text = [
        line(
            "https://news.example.org/a",
            "globex,10;hooli,40",
            "srclc:fra;eng:Moses",
            "Globex &#xE9;tend son usine",
        ),
        line(
            "https://news.example.org/b",
            "meca dev,5",
            "",
            "Meca Dev recrute",
        ),
        line(
            "https://news.example.org/c",
            "ignored co,5",
            "",
            "Ignored Co ferme",
        ),
        line(
            "https://news.example.org/d",
            "no key co,5",
            "",
            "No Key Co ouvre",
        ),
    ]
    .join("\n");
    let mut out = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut out);
    z.start_file("x.gkg.csv", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(text.as_bytes()).unwrap();
    z.finish().unwrap();
    out.into_inner()
}

/// crm.md D539: the world's press read once, kept for the
/// accounts followed, one news item per article however many runs.
#[tokio::test]
#[serial]
async fn the_press_feed_writes_signals_on_the_accounts_followed() {
    with_app(|server, env| async move {
        use axum::response::IntoResponse;
        use axum::routing::get;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "companies_fr").await;
        install(&server, &env.alice, org, "prospecting_b2b").await;
        install(&server, &env.alice, org, "prospecting_b2b_fr").await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        // The translated twin is absent, like the files the manifest announces too early.
        let app = axum::Router::new().route("/gdeltv2/{file}", get(|axum::extract::Path(f): axum::extract::Path<String>| async move {
            if f.contains("translation") {
                axum::http::StatusCode::NOT_FOUND.into_response()
            } else {
                gkg_zip().into_response()
            }
        }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("data.gdeltproject.org", &base);
        let mk = |title: &'static str, props: Value| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                let (st, o) = object(server, &token, org, "organization", title, props).await;
                assert_eq!(st, 201, "{o}");
                o["id"].as_str().unwrap().to_string()
            }
        };
        let globex = mk("GLOBEX", json!({"siren": "732829320", "account_status": "target"})).await;
        // Known by another name in the press, and by its LEI only.
        let meca = mk("MECAWORKS", json!({"lei": "969500YMMRBQ5N157D72", "account_status": "customer", "press_names": "Meca Dev, MD"})).await;
        mk("IGNORED CO", json!({"siren": "111111111", "account_status": "excluded"})).await;
        mk("NO KEY CO", json!({"account_status": "target"})).await;

        for _ in 0..2 {
            let r = run_pipeline(&server, &env.alice, org, "Press (GDELT)", 120).await;
            assert_eq!(r["state"], "done", "{r}");
        }
        let (_, q) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({"type_key": "news_item"}))).await;
        assert_eq!(q["count"], 2, "two articles, twice the run, nothing else: {q}");
        let (_, l) = call(&server, "GET", &format!("/api/v1/ontology/objects/{globex}/links"), &env.alice, org, None).await;
        assert!(l.to_string().contains("item_about") && l.to_string().contains("Globex étend son usine"), "{l}");
        let (_, l) = call(&server, "GET", &format!("/api/v1/ontology/objects/{meca}/links"), &env.alice, org, None).await;
        assert!(l.to_string().contains("Meca Dev recrute"), "{l}");
        let s = props_of(&env.db, org, "news_item", "ref", "press:siren:732829320:2026-11-02").await;
        assert_eq!((s["state"].as_str(), s["lang"].as_str()), (Some("to_validate"), Some("fra")), "{s}");
        assert_eq!(s["date"], "2026-11-02");
    })
    .await;
}

/// The `watch` pack: an organization's news are the items about it plus
/// those of its own sources (two hops), its shows those it exhibits at,
/// each read by one ontology query, newest first.
#[tokio::test]
#[serial]
async fn the_news_and_shows_of_an_organization_are_one_query_each() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "watch").await;
        let mk = |ty: &'static str, title: &'static str, props: Value| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                let (st, o) = object(server, &token, org, ty, title, props).await;
                assert_eq!(st, 201, "{o}");
                o["id"].as_str().unwrap().to_string()
            }
        };
        let acme = mk("organization", "ACME", json!({})).await;
        let other = mk("organization", "OTHER", json!({})).await;
        let feed = mk("news_source", "ACME newsroom", json!({"url": "https://acme.test/feed.xml", "format": "feed"})).await;
        let own = mk("news_item", "ACME opens a plant", json!({"ref": "https://acme.test/1", "date": "2026-11-10", "state": "to_validate"})).await;
        let press = mk("news_item", "ACME wins a contract", json!({"ref": "https://press.test/2", "date": "2026-11-12", "state": "retained"})).await;
        let noise = mk("news_item", "OTHER hires", json!({"ref": "https://press.test/3", "date": "2026-11-13", "state": "retained"})).await;
        let fair = mk("show", "Industry fair", json!({"start_on": "2027-03-10", "end_on": "2027-03-13", "city": "Lyon", "country": "FR"})).await;
        let link = |kind: &str, from: &str, to: &str| json!({"link_type": kind, "source_id": from, "target_id": to, "attributes": {}});
        for body in [
            link("source_of", &feed, &acme),
            link("from_source", &own, &feed),
            link("item_about", &press, &acme),
            link("item_about", &noise, &other),
            link("exhibits_at", &acme, &fair),
            link("organized_by", &fair, &other),
        ] {
            let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(body)).await;
            assert_eq!(st, 201, "{r}");
        }
        let query = |body: Value| {
            let server = &server;
            let token = env.alice.clone();
            async move {
                let (st, q) = call(server, "POST", "/api/v1/ontology/query", &token, org, Some(body)).await;
                assert_eq!(st, 200, "{q}");
                q["rows"].as_array().unwrap().iter().map(|r| r["object"]["id"].as_str().unwrap().to_string()).collect::<Vec<_>>()
            }
        };
        let about = query(json!({"type_key": "organization", "ids": [acme],
            "traverse": [{"link_type": "item_about", "direction": "in"}], "order_by": "date", "descending": true})).await;
        assert_eq!(about, vec![press.clone()]);
        let own_feed = query(json!({"type_key": "organization", "ids": [acme],
            "traverse": [{"link_type": "source_of", "direction": "in"}, {"link_type": "from_source", "direction": "in"}]})).await;
        assert_eq!(own_feed, vec![own.clone()]);
        let shows = query(json!({"type_key": "organization", "ids": [acme],
            "traverse": [{"link_type": "exhibits_at", "direction": "out"}], "order_by": "start_on"})).await;
        assert_eq!(shows, vec![fair.clone()]);
        // The feed of everything kept, and the shows a groupement organizes.
        let kept = query(json!({"type_key": "news_item", "filters": [{"key": "state", "op": "eq", "value": "retained"}],
            "order_by": "date", "descending": true})).await;
        assert_eq!(kept, vec![noise, press]);
        let organized = query(json!({"type_key": "organization", "ids": [other],
            "traverse": [{"link_type": "organized_by", "direction": "in"}]})).await;
        assert_eq!(organized, vec![fair]);
    })
    .await;
}

/// pipelines.md D975: the org's own feed is read from its host, each item kept
/// once and linked to its source, so to the company the source belongs to.
#[tokio::test]
#[serial]
async fn a_feed_of_the_org_becomes_news_items_of_its_company() {
    with_app(|server, env| async move {
        use axum::routing::get;
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "watch").await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let rss = include_str!("../packs/watch/fixtures/rss.xml");
        let app = axum::Router::new().route("/rss.xml", get(move || async move { rss }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        pnex_backend::services::pipeline_engine::store::route_for_tests("news.example.org", &base);

        let (_, acme) = object(&server, &env.alice, org, "organization", "ACME", json!({})).await;
        let acme = acme["id"].as_str().unwrap().to_string();
        let (st, feed) = object(&server, &env.alice, org, "news_source", "ACME newsroom",
            json!({"url": "https://news.example.org/rss.xml", "format": "feed"})).await;
        assert_eq!(st, 201, "{feed}");
        let link = json!({"link_type": "source_of", "source_id": feed["id"], "target_id": acme, "attributes": {}});
        let (st, r) = call(&server, "POST", "/api/v1/ontology/links", &env.alice, org, Some(link)).await;
        assert_eq!(st, 201, "{r}");

        for _ in 0..2 {
            let r = run_pipeline(&server, &env.alice, org, "News feeds (RSS, Atom)", 120).await;
            assert_eq!(r["state"], "done", "{r}");
        }
        let (_, q) = call(&server, "POST", "/api/v1/ontology/query", &env.alice, org, Some(json!({
            "type_key": "organization", "ids": [acme],
            "traverse": [{"link_type": "source_of", "direction": "in"}, {"link_type": "from_source", "direction": "in"}],
            "order_by": "date", "descending": true}))).await;
        assert_eq!(q["count"], 2, "two items, twice the run: {q}");
        let first = &q["rows"][0]["object"];
        assert_eq!(first["title"], "ACME opens a plant", "{q}");
        assert_eq!(first["properties"]["date"], "2026-11-10", "{q}");
        assert_eq!(first["properties"]["summary"], "A new site in Lyon.", "{q}");
        assert_eq!(first["properties"]["state"], "to_validate", "{q}");
    })
    .await;
}

/// An org that installed these packs before `wikidata` became unique on
/// `organization`: upgrading the layer must not break on its dependency,
/// even with two companies sharing an item.
#[tokio::test]
#[serial]
async fn upgrading_the_layer_on_an_older_base() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        install(&server, &env.alice, org, "companies_fr").await;
        install(&server, &env.alice, org, "prospecting_b2b").await;
        install(&server, &env.alice, org, "prospecting_b2b_fr").await;
        let sql = |s: String| { let db = env.db.clone(); async move { db.execute_unprepared(&s).await.unwrap(); } };
        // As the older packs left it: the property not unique, older versions,
        // no downward copy yet, two companies on one item.
        sql(format!("UPDATE object_type_versions v SET definition = jsonb_set(v.definition, '{{properties}}', \
             (SELECT jsonb_agg(CASE WHEN p ->> 'key' = 'wikidata' THEN p - 'unique' ELSE p END) FROM jsonb_array_elements(v.definition -> 'properties') p)) \
             FROM object_types t WHERE v.object_type_id = t.id AND t.org_id = {org} AND t.key = 'organization' AND v.version = t.current_version")).await;
        sql(format!("UPDATE packs SET version = '1.0.0' WHERE org_id = {org} AND key IN ('investigation', 'companies', 'companies_fr', 'prospecting_b2b', 'prospecting_b2b_fr')")).await;
        sql(format!("DELETE FROM pipelines WHERE org_id = {org} AND name IN ('Direct subsidiaries (GLEIF)', 'Group subsidiaries (GLEIF)', 'Foreign parents and subsidiaries (Wikidata)', 'Press (GDELT)')")).await;
        for t in ["A", "B"] {
            let (st, o) = object(&server, &env.alice, org, "organization", t, json!({"wikidata": "Q1"})).await;
            assert_eq!(st, 201, "{o}");
        }
        // The layer alone, as a person clicks it on the Packs tab: a real
        // duplicate is named, nothing half written behind a cryptic field.
        let up = "/api/v1/ontology/packs/prospecting_b2b_fr/install";
        let (st, r) = call(&server, "POST", up, &env.alice, org, None).await;
        assert_eq!((st, r["error"].as_str(), r["errors"]["args"]["values"].as_str()), (409, Some("ontology-unique-duplicates"), Some("Q1")), "{r}");

        // The duplicate merged, the upgrade goes through its dependencies.
        sql(format!("UPDATE objects SET properties = properties - 'wikidata' WHERE org_id = {org} AND title = 'B'")).await;
        let (st, r) = call(&server, "POST", up, &env.alice, org, None).await;
        assert_eq!(st, 200, "{r}");
        let (_, list) = call(&server, "GET", "/api/v1/pipelines?limit=100", &env.alice, org, None).await;
        for name in ["Direct subsidiaries (GLEIF)", "Foreign parents and subsidiaries (Wikidata)", "Press (GDELT)"] {
            assert!(list.to_string().contains(name), "{name}: {list}");
        }
        let (_, packs) = call(&server, "GET", "/api/v1/ontology/packs?limit=100", &env.alice, org, None).await;
        let stale: Vec<&Value> = packs["results"].as_array().unwrap().iter()
            .filter(|p| !p["installed_version"].is_null() && p["installed_version"] != p["version"]).collect();
        assert!(stale.is_empty(), "dependencies upgraded too: {stale:?}");
        // The item is now a key: a second company on it is refused.
        let (st, _) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org,
            Some(json!({"type_key": "organization", "title": "C", "properties": {"wikidata": "Q1"}}))).await;
        assert_eq!(st, 400, "unique");
    })
    .await;
}
