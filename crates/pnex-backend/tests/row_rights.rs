//! Row policies (ontology-evolution.md D1442): a member reads the objects of a type whose property
//! holds one of the values of their attribute, and no read of the API tells of the others.

use std::time::Duration;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;

mod common;

/// In every text of the object out of the member's rows.
const SECRET: &str = "Quarry";

async fn raw(
    server: &axum_test::TestServer,
    method: &str,
    path: &str,
    token: &str,
    org: i64,
    body: Option<Value>,
) -> (u16, String) {
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
        "PATCH" => server.patch(path),
        "DELETE" => server.delete(path),
        other => panic!("{other}"),
    }
    .add_header("Authorization", format!("Bearer {token}"))
    .add_header("X-Org-Id", org.to_string());
    let sent = async {
        match body {
            Some(b) => req.json(&b).await,
            None => req.await,
        }
    };
    // A stream never ends: what it holds is not read here.
    match tokio::time::timeout(Duration::from_secs(5), sent).await {
        Ok(res) => (
            res.status_code().as_u16(),
            String::from_utf8_lossy(res.as_bytes()).into_owned(),
        ),
        Err(_) => (0, String::new()),
    }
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
    let (status, text) = raw(server, method, path, token, org, body).await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// Every `GET` of the contract with `id` in the place of each identifier.
fn reads(id: &str) -> Vec<String> {
    let spec: Value = serde_json::from_str(&pnex_backend::openapi::spec_json()).unwrap();
    let now = chrono::Utc::now();
    let mut out = Vec::new();
    for (path, item) in spec["paths"].as_object().unwrap() {
        let Some(op) = item.get("get") else { continue };
        let mut path = path.clone();
        let mut query = Vec::new();
        for p in op["parameters"].as_array().into_iter().flatten() {
            let name = p["name"].as_str().unwrap();
            if p["in"] == "path" {
                let value = match name {
                    "type_key" => "test_site",
                    "kind" => "object:test_site",
                    "property" => "note",
                    _ => id,
                };
                path = path.replace(&format!("{{{name}}}"), value);
                continue;
            }
            if p["in"] != "query" {
                continue;
            }
            let format = p["schema"]["format"].as_str();
            let value = match (name, format) {
                ("q" | "text" | "search" | "query", _) => SECRET.to_string(),
                ("label", _) => "spot".into(),
                ("system", _) => "erp".into(),
                ("external_id", _) => "EXT-1".into(),
                ("object" | "object_id", _) => id.into(),
                _ if p["required"] != true => continue,
                ("from", Some("date-time")) => (now - chrono::Duration::hours(1)).to_rfc3339(),
                (_, Some("date-time")) => now.to_rfc3339(),
                (_, Some("uuid")) => id.into(),
                _ => "1".into(),
            };
            query.push((name.to_string(), value));
        }
        if !query.is_empty() {
            let query = form_urlencoded::Serializer::new(String::new())
                .extend_pairs(&query)
                .finish();
            path = format!("{path}?{query}");
        }
        out.push(path);
    }
    out
}

/// An org with its owner Alice and its member Bob: server, tokens, org, id of Bob.
async fn with_member<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, String, String, i64, i64) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let token = |n: &str, c: char| {
        let sub = format!("00000000-0000-0000-0000-00000000000{c}");
        common::valid_token(&base, &sub, n, &format!("{n}@example.com"))
    };
    let (alice, bob) = (token("alice", 'a'), token("bob", 'b'));
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, _ctx| async move {
            let (_, me) = call(&server, "GET", "/api/v1/user-info", &bob, 0, None).await;
            let bob_id = me["id"].as_i64().expect("user id");
            let new = Some(json!({ "name": "Rows" }));
            let (_, org) = call(&server, "POST", "/api/v1/orgs", &alice, 0, new).await;
            let org = org["id"].as_i64().unwrap();
            common::join_org(&server, &alice, &bob, org, "bob@example.com", "member").await;
            f(server, alice, bob, org, bob_id).await;
        },
    )
    .await;
}

#[tokio::test]
#[serial]
async fn no_read_tells_of_an_object_out_of_the_rows() {
    with_member(|server, alice, bob, org, bob_id| async move {
        let made = async |path: &str, body: Value| {
            let (s, v) = call(&server, "POST", path, &alice, org, Some(body)).await;
            assert!(s == 200 || s == 201, "{path}: {s} {v}");
            v
        };
        let def = json!({ "key": "test_site", "name": "Site", "properties": [
                { "key": "region", "kind": "enum", "values": ["north", "south"] },
                { "key": "note", "kind": "text" }
            ] });
        made("/api/v1/ontology/types", json!({ "def": def })).await;
        let near = json!({ "key": "test_near", "name": "near",
                "from_types": ["test_site"], "to_types": ["test_site"] });
        made("/api/v1/ontology/link-types", near).await;
        let site = async |title: &str, region: &str| {
            let body = json!({ "type_key": "test_site", "title": title,
                    "properties": { "region": region, "note": format!("{title} gate") } });
            let o = made("/api/v1/ontology/objects", body).await;
            o["id"].as_str().unwrap().to_string()
        };
        let open = site("Open Field", "north").await;
        let hidden = site("Hidden Quarry", "south").await;
        let far = site("Far Field", "north").await;
        let near =
            |a: &str, b: &str| json!({ "link_type": "test_near", "source_id": a, "target_id": b });
        let links = "/api/v1/ontology/links";
        let link = made(links, near(&open, &hidden)).await["id"].clone();
        made(links, near(&hidden, &far)).await;
        let labels = format!("/api/v1/resources/object:test_site/{hidden}/labels");
        let spot = Some(json!({ "labels": { "spot": null } }));
        let (s, e) = call(&server, "PUT", &labels, &alice, org, spot).await;
        assert_eq!(s, 200, "{e}");
        let external = format!("/api/v1/ontology/objects/{hidden}/external-ids/erp");
        let id = Some(json!({ "external_id": "EXT-1", "direction": "in" }));
        let (s, e) = call(&server, "PUT", &external, &alice, org, id).await;
        assert_eq!(s, 200, "{e}");

        let attributes = format!("/api/v1/iam/members/{bob_id}/attributes");
        let north = Some(json!({ "attributes": { "area": ["north"] } }));
        let (s, e) = call(&server, "PUT", &attributes, &alice, org, north).await;
        assert_eq!(s, 200, "{e}");
        let policy = "/api/v1/iam/row-policies/test_site";
        let by_region = Some(json!({ "property": "region", "attribute": "area" }));
        let (s, e) = call(&server, "PUT", policy, &alice, org, by_region).await;
        assert_eq!(s, 200, "{e}");

        // Each read of the contract, with the hidden object then its neighbour. The
        // admin sees the secret on enough of them for the member's silence to count.
        let mut told = Vec::new();
        let mut shown = std::collections::BTreeSet::new();
        for id in [&hidden, &open] {
            for path in reads(id) {
                let (_, text) = raw(&server, "GET", &path, &bob, org, None).await;
                // The caller wrote the id of the first round in the path.
                let named = id == &open && text.contains(hidden.as_str());
                if named || text.contains("Hidden Quarry") {
                    told.push(path.clone());
                }
                let (_, text) = raw(&server, "GET", &path, &alice, org, None).await;
                if text.contains("Hidden Quarry") {
                    shown.insert(path);
                }
            }
        }
        assert!(told.is_empty(), "reads that tell of the object: {told:#?}");
        assert!(shown.len() >= 8, "the admin sees it on: {shown:#?}");

        // Counted nowhere, and never crossed.
        let of_type = json!({ "type_key": "test_site" });
        let count = json!({ "query": of_type, "metrics": [{ "key": "n", "op": "count" }] });
        for (who, n) in [(&alice, 3), (&bob, 2)] {
            let query = "/api/v1/ontology/query";
            let (_, r) = call(&server, "POST", query, who, org, Some(of_type.clone())).await;
            assert_eq!(r["count"], json!(n), "{r}");
            let query = "/api/v1/ontology/aggregate/query";
            let (_, r) = call(&server, "POST", query, who, org, Some(count.clone())).await;
            let got = r["groups"][0]["values"]["n"]["value"].as_f64();
            assert_eq!(got, Some(f64::from(n)), "{r}");
        }
        let path = format!("/api/v1/ontology/path?from={open}&to={far}");
        let (s, _) = call(&server, "GET", &path, &alice, org, None).await;
        assert_eq!(s, 200);
        let (s, _) = call(&server, "GET", &path, &bob, org, None).await;
        assert_eq!(s, 404, "the path goes through the hidden object");
        let graph = format!("/api/v1/ontology/objects/{open}/graph?depth=2");
        let (_, g) = call(&server, "GET", &graph, &bob, org, None).await;
        assert_eq!(g["nodes"].as_array().map(Vec::len), Some(1), "{g}");

        // A member creates nothing they would not see, nor sends an object out of sight.
        for region in [json!({ "region": "south" }), json!({})] {
            let body = json!({ "type_key": "test_site", "title": "New", "properties": region });
            let path = "/api/v1/ontology/objects";
            let (s, e) = call(&server, "POST", path, &bob, org, Some(body)).await;
            let field = &e["errors"]["fields"]["properties.region"];
            assert_eq!((s, field), (400, &json!("invalid")), "{e}");
        }
        let path = format!("/api/v1/ontology/objects/{open}");
        let (_, o) = call(&server, "GET", &path, &bob, org, None).await;
        for (region, want) in [("south", 400), ("north", 200)] {
            let body = json!({ "type_key": "test_site", "title": "Open Field",
                    "properties": { "region": region }, "expected_version": o["version"] });
            let (s, e) = call(&server, "PUT", &path, &bob, org, Some(body)).await;
            assert_eq!(s, want, "{e}");
        }

        // Out of the rows, the object does not exist for a write either.
        let edge = format!("/api/v1/resources/edges/{link}");
        for (method, path, body) in [
            ("POST", links.to_string(), near(&far, &hidden)),
            (
                "PUT",
                format!("{links}/{link}"),
                json!({ "attributes": {} }),
            ),
            ("POST", format!("{links}/{link}/close"), json!({})),
            ("PATCH", edge.clone(), json!({ "placement": {} })),
            ("DELETE", edge, json!({})),
        ] {
            let (s, e) = call(&server, method, &path, &bob, org, Some(body)).await;
            assert!(
                s == 404 || (method == "DELETE" && s == 403),
                "{path}: {s} {e}"
            );
        }
        let object = format!("/api/v1/ontology/objects/{hidden}");
        for method in ["GET", "DELETE"] {
            let (s, e) = call(&server, method, &object, &bob, org, None).await;
            assert!(
                s == 404 || (method == "DELETE" && s == 403),
                "{method}: {s} {e}"
            );
        }
    })
    .await;
}

/// The market screens read their own types with their own SQL: same rows, same markings.
#[tokio::test]
#[serial]
async fn market_screens_keep_to_the_rows() {
    with_member(|server, alice, bob, org, bob_id| async move {
        let ok = async |method: &str, path: &str, body: Value| {
            let (s, v) = call(&server, method, path, &alice, org, Some(body)).await;
            assert!(s < 300, "{path}: {s} {v}");
            v
        };
        let install = "/api/v1/ontology/packs/world_events/install";
        let (s, e) = call(&server, "POST", install, &alice, org, None).await;
        assert!(s < 300, "{e}");
        let day = chrono::Utc::now().date_naive().to_string();
        let mut ids = Vec::new();
        for (title, kind) in [
            ("Port attack", "attack"),
            ("Hidden Quarry", "blockade"),
            ("Marked raid", "attack"),
        ] {
            let body = json!({ "type_key": "geo_event", "title": title, "properties": {
                "ref": title, "kind": kind, "event_at": day, "status": "confirmed",
                "source_kind": "manual", "location": { "lon": 30.0, "lat": 50.0 } } });
            let o = ok("POST", "/api/v1/ontology/objects", body).await;
            ids.push(o["id"].as_str().unwrap().to_string());
        }
        let markings = "/api/v1/governance/markings";
        ok("POST", markings, json!({ "key": "hr", "name": "HR" })).await;
        let marked = format!("/api/v1/ontology/objects/{}/markings", ids[2]);
        ok("POST", &marked, json!({ "markings": ["hr"] })).await;
        let attributes = format!("/api/v1/iam/members/{bob_id}/attributes");
        let held = json!({ "attributes": { "watch": ["attack"] } });
        ok("PUT", &attributes, held).await;
        let by_kind = json!({ "property": "kind", "attribute": "watch" });
        ok("PUT", "/api/v1/iam/row-policies/geo_event", by_kind).await;

        let map = "/api/v1/markets/world-events?west=20&south=40&east=40&north=60".to_string();
        let session = format!("/api/v1/markets/sessions/{day}");
        // The owner sees both kinds, without the event marked above their clearance.
        for (who, titles) in [
            (&alice, vec!["Hidden Quarry", "Port attack"]),
            (&bob, vec!["Port attack"]),
        ] {
            for (path, list) in [(&map, "results"), (&session, "world_events")] {
                let (s, r) = call(&server, "GET", path, who, org, None).await;
                let mut got: Vec<&str> = r[list]
                    .as_array()
                    .unwrap_or_else(|| panic!("{path}: {s} {r}"))
                    .iter()
                    .map(|e| e["title"].as_str().unwrap())
                    .collect();
                got.sort_unstable();
                assert_eq!(got, titles, "{path}");
            }
            let (_, r) = call(&server, "GET", &map, who, org, None).await;
            assert_eq!(r["count"], json!(titles.len()), "{r}");
            // The count of the type is the reader's own, marked event included.
            let (_, t) = call(
                &server,
                "GET",
                "/api/v1/ontology/types/geo_event",
                who,
                org,
                None,
            )
            .await;
            assert_eq!(t["object_count"], json!(titles.len() + 1), "{t}");
        }
        // What Bob reads, shown to the owner: nobody acts as Bob.
        let reach = format!("/api/v1/iam/row-policies/members/{bob_id}");
        let (s, r) = call(&server, "GET", &reach, &alice, org, None).await;
        assert_eq!(s, 200, "{r}");
        let row = &r["results"][0];
        assert_eq!(
            (
                row["type_key"].as_str(),
                row["visible"].as_i64(),
                row["total"].as_i64()
            ),
            (Some("geo_event"), Some(2), Some(3)),
            "{r}"
        );
        assert_eq!(row["hidden"][0]["title"], "Hidden Quarry", "{r}");
        let (s, _) = call(&server, "GET", &reach, &bob, org, None).await;
        assert_eq!(s, 403, "a member never reads what another one reads");
        let nobody = "/api/v1/iam/row-policies/members/987654321";
        let (s, r) = call(&server, "GET", nobody, &alice, org, None).await;
        assert_eq!(
            (s, r["error"].as_str()),
            (404, Some("iam-member-not-found")),
            "{r}"
        );
    })
    .await;
}

/// A derived value counts what the reader sees, and says "partial" without the number hidden
/// (ontology-evolution.md D1444).
#[tokio::test]
#[serial]
async fn a_derived_value_counts_only_the_rows_of_its_reader() {
    with_member(|server, alice, bob, org, bob_id| async move {
        let made = async |path: &str, body: Value| {
            let (s, v) = call(&server, "POST", path, &alice, org, Some(body)).await;
            assert!(s == 200 || s == 201, "{path}: {s} {v}");
            v
        };
        let def = json!({ "key": "test_site", "name": "Site",
            "properties": [{ "key": "region", "kind": "enum", "values": ["north", "south"] }],
            "derived": [{ "key": "near_count", "name": "Near sites",
                "path": [{ "link_type": "test_near", "direction": "out" }], "op": "count" }] });
        made("/api/v1/ontology/types", json!({ "def": def })).await;
        let near = json!({ "key": "test_near", "name": "near",
                "from_types": ["test_site"], "to_types": ["test_site"] });
        made("/api/v1/ontology/link-types", near).await;
        let site = async |title: &str, region: &str| {
            let body = json!({ "type_key": "test_site", "title": title,
                    "properties": { "region": region } });
            made("/api/v1/ontology/objects", body).await["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let (open, south, north) = (
            site("Open", "north").await,
            site("South", "south").await,
            site("North", "north").await,
        );
        for to in [&south, &north] {
            let link = json!({ "link_type": "test_near", "source_id": open, "target_id": to });
            made("/api/v1/ontology/links", link).await;
        }
        let attributes = format!("/api/v1/iam/members/{bob_id}/attributes");
        let area = Some(json!({ "attributes": { "area": ["north"] } }));
        assert_eq!(
            call(&server, "PUT", &attributes, &alice, org, area).await.0,
            200
        );
        let policy = Some(json!({ "property": "region", "attribute": "area" }));
        let (s, e) = call(
            &server,
            "PUT",
            "/api/v1/iam/row-policies/test_site",
            &alice,
            org,
            policy,
        )
        .await;
        assert_eq!(s, 200, "{e}");

        let object = format!("/api/v1/ontology/objects/{open}");
        let (_, o) = call(&server, "GET", &object, &alice, org, None).await;
        assert_eq!(o["derived"]["near_count"], json!({ "value": 2.0 }), "{o}");
        let (_, o) = call(&server, "GET", &object, &bob, org, None).await;
        assert_eq!(
            o["derived"]["near_count"],
            json!({ "value": 1.0, "partial": true }),
            "{o}"
        );
        let q = json!({ "type_key": "test_site", "ids": [open], "derived": ["near_count"] });
        let (s, r) = call(
            &server,
            "POST",
            "/api/v1/ontology/query",
            &bob,
            org,
            Some(q),
        )
        .await;
        assert_eq!(s, 200, "{r}");
        let got = &r["rows"][0]["object"]["derived"]["near_count"];
        assert_eq!(got, &json!({ "value": 1.0, "partial": true }), "{r}");
    })
    .await;
}

/// D1451: a composed link crosses an intermediate object; one the reader does not see breaks
/// it, on the object read and in a query. It is never written.
#[tokio::test]
#[serial]
async fn a_composed_link_needs_every_object_on_its_path() {
    with_member(|server, alice, bob, org, bob_id| async move {
        let made = async |path: &str, body: Value| {
            let (s, v) = call(&server, "POST", path, &alice, org, Some(body)).await;
            assert!(s == 200 || s == 201, "{path}: {s} {v}");
            v
        };
        for (key, props) in [
            ("test_person", json!([])),
            ("test_project", json!([])),
            ("test_assignment", json!([{ "key": "region", "kind": "enum", "values": ["north", "south"] }])),
        ] {
            made("/api/v1/ontology/types", json!({ "def": { "key": key, "name": key, "properties": props } })).await;
        }
        let link = |key: &str, from: &str, to: &str| {
            json!({ "key": key, "name": key, "from_types": [from], "to_types": [to] })
        };
        made("/api/v1/ontology/link-types", link("test_holds", "test_person", "test_assignment")).await;
        made("/api/v1/ontology/link-types", link("test_on", "test_assignment", "test_project")).await;
        let mut works_on = link("test_works_on", "test_person", "test_project");
        works_on["path"] = json!([{ "link_type": "test_holds", "direction": "out" },
                                  { "link_type": "test_on", "direction": "out" }]);
        made("/api/v1/ontology/link-types", works_on).await;

        let obj = async |type_key: &str, title: &str, props: Value| {
            let body = json!({ "type_key": type_key, "title": title, "properties": props });
            made("/api/v1/ontology/objects", body).await["id"].as_str().unwrap().to_string()
        };
        let ana = obj("test_person", "Ana", json!({})).await;
        let (p1, p2) = (obj("test_project", "P1", json!({})).await, obj("test_project", "P2", json!({})).await);
        let a1 = obj("test_assignment", "A1", json!({ "region": "north" })).await;
        let a2 = obj("test_assignment", "A2", json!({ "region": "south" })).await;
        let edge = |t: &str, s: &str, d: &str| json!({ "link_type": t, "source_id": s, "target_id": d });
        for (t, s, d) in [("test_holds", &ana, &a1), ("test_holds", &ana, &a2), ("test_on", &a1, &p1), ("test_on", &a2, &p2)] {
            made("/api/v1/ontology/links", edge(t, s, d)).await;
        }
        let (s, _) = call(&server, "POST", "/api/v1/ontology/links", &alice, org, Some(edge("test_works_on", &ana, &p1))).await;
        assert!(s >= 400, "a composed link is never written");

        let attributes = format!("/api/v1/iam/members/{bob_id}/attributes");
        let area = Some(json!({ "attributes": { "area": ["north"] } }));
        assert_eq!(call(&server, "PUT", &attributes, &alice, org, area).await.0, 200);
        let policy = Some(json!({ "property": "region", "attribute": "area" }));
        let (s, e) = call(&server, "PUT", "/api/v1/iam/row-policies/test_assignment", &alice, org, policy).await;
        assert_eq!(s, 200, "{e}");

        let reached = |o: &Value| -> Vec<String> {
            o["composed"].as_array().into_iter().flatten()
                .filter(|c| c["link_type"] == "test_works_on")
                .flat_map(|c| c["objects"].as_array().unwrap().iter().map(|x| x["title"].as_str().unwrap().to_string()))
                .collect()
        };
        let person = format!("/api/v1/ontology/objects/{ana}");
        let (_, o) = call(&server, "GET", &person, &alice, org, None).await;
        assert_eq!(reached(&o), ["P1", "P2"], "{o}");
        let (_, o) = call(&server, "GET", &person, &bob, org, None).await;
        assert_eq!(reached(&o), ["P1"], "A2 is hidden from Bob: {o}");
        let (_, o) = call(&server, "GET", &format!("/api/v1/ontology/objects/{p2}"), &alice, org, None).await;
        assert_eq!(reached(&o), ["Ana"], "read from the other end: {o}");
        assert_eq!(o["composed"][0]["direction"], "in");

        let on_p2 = json!({ "type_key": "test_person",
            "filters": [{ "key": "test_works_on", "op": "eq", "value": p2 }] });
        let count = async |who: &str| {
            let (s, r) = call(&server, "POST", "/api/v1/ontology/query", who, org, Some(on_p2.clone())).await;
            assert_eq!(s, 200, "{r}");
            r["count"].as_i64().unwrap()
        };
        assert_eq!((count(&alice).await, count(&bob).await), (1, 0));

        // A traversal crosses it the same way, from either end.
        let walk = async |who: &str, from: &str, id: &str, direction: &str| -> Vec<String> {
            let q = json!({ "type_key": from, "ids": [id],
                "traverse": [{ "link_type": "test_works_on", "direction": direction }] });
            let (s, r) = call(&server, "POST", "/api/v1/ontology/query", who, org, Some(q)).await;
            assert_eq!(s, 200, "{r}");
            let mut t: Vec<String> = r["rows"].as_array().unwrap().iter()
                .map(|x| x["object"]["title"].as_str().unwrap().to_string()).collect();
            t.sort();
            t
        };
        assert_eq!(walk(&alice, "test_person", &ana, "out").await, ["P1", "P2"]);
        assert_eq!(walk(&bob, "test_person", &ana, "out").await, ["P1"], "A2 is hidden from Bob");
        assert_eq!(walk(&alice, "test_project", &p2, "in").await, ["Ana"]);

        // The case graph draws it between two members, never through a hidden object.
        let (st, p) = call(&server, "POST", "/api/v1/ontology/packs/investigation/install", &alice, org, None).await;
        assert!(st < 300, "{p}");
        let case = obj("case", "Staffing", json!({ "status": "open", "legal_basis": "contract" })).await;
        for o in [&ana, &p1, &p2] {
            let (st, w) = call(&server, "POST", &format!("/api/v1/cases/{case}/attach"), &alice, org,
                Some(json!({ "object_id": o }))).await;
            assert_eq!(st, 200, "{w}");
        }
        let drawn = async |who: &str| -> Vec<String> {
            let (st, r) = call(&server, "GET", &format!("/api/v1/cases/{case}/relations"), who, org, None).await;
            assert_eq!(st, 200, "{r}");
            let mut t: Vec<String> = r["results"].as_array().unwrap().iter()
                .filter(|l| l["composed"] == true)
                .map(|l| format!("{}>{}", l["source"]["title"].as_str().unwrap(), l["target"]["title"].as_str().unwrap()))
                .collect();
            t.sort();
            t
        };
        assert_eq!(drawn(&alice).await, ["Ana>P1", "Ana>P2"]);
        assert_eq!(drawn(&bob).await, ["Ana>P1"], "A2 is hidden from Bob");
    })
    .await;
}
