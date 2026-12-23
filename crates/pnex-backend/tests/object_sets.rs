//! Saved filters and object sets (ontology-evolution.md D1440, D1441): who sees, changes and inherits
//! one, and that sharing a query never shows an object the reader may not see.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use axum_test::TestServer;
use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::ontology::object_sets::{self, Reader};
use pnex_backend::services::ontology::redact::Redaction;
use pnex_backend::services::ontology::OntologyError;
use sea_orm::ConnectionTrait;
use serde_json::{json, Value};
use serial_test::serial;

const SETS: &str = "/api/v1/ontology/object-sets";

async fn call(
    server: &TestServer,
    method: &str,
    path: &str,
    token: &str,
    org: i64,
    body: Option<Value>,
) -> (u16, Value) {
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
        "DELETE" => server.delete(path),
        _ => unreachable!(),
    }
    .add_header("Authorization", format!("Bearer {token}"))
    .add_header("X-Org-Id", org.to_string());
    let res = match body {
        Some(b) => req.json(&b).await,
        None => req.await,
    };
    let text = res.text();
    (
        res.status_code().as_u16(),
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// Names of the sets a member may use.
async fn names(server: &TestServer, token: &str, org: i64) -> Vec<String> {
    let (st, r) = call(server, "GET", SETS, token, org, None).await;
    assert_eq!(st, 200, "{r}");
    let rows = r["results"].as_array().unwrap();
    assert_eq!(r["count"], rows.len());
    rows.iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect()
}

fn filter(name: &str, more: Value) -> Option<Value> {
    let mut body = json!({ "name": name, "query": { "type_key": "test_site", "limit": 7 } });
    for (k, v) in more.as_object().unwrap() {
        body[k] = v.clone();
    }
    Some(body)
}

#[tokio::test]
#[serial]
async fn a_filter_is_shared_and_a_set_belongs_to_the_org() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let token = |n: u8, name: &str| {
                let sub = format!("00000000-0000-0000-0000-0000000000{n:02x}");
                common::valid_token(&base, &sub, name, &format!("{name}@example.com"))
            };
            let alice = token(1, "alice");
            let people = [
                ("bob", "member", token(2, "bob")),
                ("carol", "admin", token(3, "carol")),
                ("dave", "viewer", token(4, "dave")),
            ];
            let me = |t: String| {
                let req = server
                    .get("/api/v1/user-info")
                    .add_header("Authorization", format!("Bearer {t}"));
                async move { req.await.json::<Value>() }
            };
            let org = me(alice.clone()).await["orgs"][0]["id"].as_i64().unwrap();
            for (name, role, t) in &people {
                let email = format!("{name}@example.com");
                common::join_org(&server, &alice, t, org, &email, role).await;
            }
            let [(_, _, bob), (_, _, carol), (_, _, dave)] = people;
            let site = json!({ "def": { "key": "test_site", "name": "Site", "properties": [] } });
            let (st, e) = call(
                &server,
                "POST",
                "/api/v1/ontology/types",
                &alice,
                org,
                Some(site),
            )
            .await;
            assert_eq!(st, 201, "{e}");
            let (_, page) = call(
                &server,
                "GET",
                &format!("/api/v1/orgs/{org}/members"),
                &alice,
                org,
                None,
            )
            .await;
            let members = page["results"].as_array().expect("members");
            let id_of = |name: &str| {
                members
                    .iter()
                    .find(|m| m.to_string().contains(&format!("{name}@example.com")))
                    .and_then(|m| m["user_id"].as_i64())
                    .unwrap_or_else(|| panic!("{name} in {page}"))
            };

            // What cannot be saved: a query that cannot run, a stranger, a name missing.
            for (field, body) in [
                (
                    "type_key",
                    json!({ "query": { "type_key": "no_such_type" } }),
                ),
                (
                    "shared",
                    json!({ "shared": [{ "kind": "user", "ref": "999999" }] }),
                ),
                ("name", json!({ "name": " " })),
                ("key", json!({ "key": "Not a key" })),
            ] {
                let (st, e) = call(&server, "POST", SETS, &bob, org, filter("bad", body)).await;
                assert_eq!(st, 400, "{field}: {e}");
                assert!(e["errors"].to_string().contains(field), "{field}: {e}");
            }

            // Kept for oneself: nobody else sees it, not even an owner.
            let (st, own) = call(&server, "POST", SETS, &bob, org, filter("mine", json!({}))).await;
            assert_eq!(st, 201, "{own}");
            assert_eq!(
                (&own["mine"], &own["query"]["limit"]),
                (&json!(true), &Value::Null)
            );
            let own_path = format!("{SETS}/{}", own["id"].as_str().unwrap());
            for t in [&alice, &carol, &dave] {
                assert!(names(&server, t, org).await.is_empty());
                let (st, _) = call(&server, "GET", &own_path, t, org, None).await;
                assert_eq!(st, 404);
                let (st, _) = call(&server, "DELETE", &own_path, t, org, None).await;
                assert_eq!(st, 404);
            }

            // Shared with a person, then with a team.
            let (st, team) = call(
                &server,
                "POST",
                "/api/v1/iam/teams",
                &alice,
                org,
                Some(json!({ "name": "Readers" })),
            )
            .await;
            assert_eq!(st, 201, "{team}");
            let team_id = team["id"].as_str().unwrap().to_string();
            let path = format!("/api/v1/iam/teams/{team_id}/members");
            let (st, e) = call(
                &server,
                "POST",
                &path,
                &alice,
                org,
                Some(json!({ "user_id": id_of("carol") })),
            )
            .await;
            assert_eq!(st, 200, "{e}");
            let to = json!({ "shared": [{ "kind": "user", "ref": id_of("dave").to_string() },
                                        { "kind": "team", "ref": team_id }] });
            let (st, shared) = call(
                &server,
                "POST",
                SETS,
                &bob,
                org,
                filter("shared", to.clone()),
            )
            .await;
            assert_eq!(st, 201, "{shared}");
            let shared_path = format!("{SETS}/{}", shared["id"].as_str().unwrap());
            assert_eq!(names(&server, &dave, org).await, ["shared"]);
            assert_eq!(names(&server, &carol, org).await, ["shared"]);
            assert!(names(&server, &alice, org).await.is_empty());

            // Who uses it changes nothing, an admin included, and does not read with whom.
            let mut change = filter("renamed", to).unwrap();
            change["expected_version"] = json!(1);
            for t in [&dave, &carol] {
                let (_, seen) = call(&server, "GET", &shared_path, t, org, None).await;
                assert_eq!(
                    (&seen["editable"], &seen["shared"]),
                    (&json!(false), &Value::Null)
                );
                let (st, e) =
                    call(&server, "PUT", &shared_path, t, org, Some(change.clone())).await;
                assert_eq!(
                    (st, &e["error"]),
                    (403, &json!("ontology-not-author")),
                    "{e}"
                );
                let (st, _) = call(&server, "DELETE", &shared_path, t, org, None).await;
                assert_eq!(st, 403);
            }
            let (st, e) = call(
                &server,
                "PUT",
                &shared_path,
                &bob,
                org,
                Some(change.clone()),
            )
            .await;
            assert_eq!((st, &e["version"]), (200, &json!(2)), "{e}");
            let (st, e) = call(
                &server,
                "PUT",
                &shared_path,
                &bob,
                org,
                Some(change.clone()),
            )
            .await;
            assert_eq!(
                (st, &e["error"]),
                (409, &json!("ontology-version-conflict")),
                "{e}"
            );

            // A machine neither opens a filter nor changes one others use.
            let machine = Reader {
                org_id: org,
                user_id: id_of("bob"),
                admin: false,
                person: false,
            };
            let id = shared["id"].as_str().unwrap().parse().unwrap();
            change["expected_version"] = json!(2);
            let input = serde_json::from_value(change.clone()).unwrap();
            let refused =
                object_sets::update(&ctx.db, &machine, id, &input, Redaction::default()).await;
            assert!(matches!(refused, Err(OntologyError::NotAuthor)));

            // A set of the org: a viewer names none, its key is unique and stays.
            let set = filter("All sites", json!({ "key": "all_sites" }));
            let (st, _) = call(&server, "POST", SETS, &dave, org, set.clone()).await;
            assert_eq!(st, 403);
            let (st, sites) = call(&server, "POST", SETS, &bob, org, set.clone()).await;
            assert_eq!(st, 201, "{sites}");
            let (st, e) = call(&server, "POST", SETS, &carol, org, set).await;
            assert_eq!(
                (st, &e["error"]),
                (409, &json!("ontology-already-exists")),
                "{e}"
            );
            assert_eq!(names(&server, &alice, org).await, ["All sites"]);
            let sites_path = format!("{SETS}/{}", sites["id"].as_str().unwrap());
            let mut renamed = filter("Sites", json!({ "expected_version": 1 })).unwrap();
            let (st, _) = call(
                &server,
                "PUT",
                &sites_path,
                &carol,
                org,
                Some(renamed.clone()),
            )
            .await;
            assert_eq!(st, 400, "a set keeps its key");
            renamed["key"] = json!("all_sites");
            let (st, e) = call(&server, "PUT", &sites_path, &carol, org, Some(renamed)).await;
            assert_eq!(
                (st, &e["mine"]),
                (200, &json!(false)),
                "an admin changes a set: {e}"
            );

            // Two queries side by side.
            let mut ids = Vec::new();
            for title in ["North", "South", "Northeast"] {
                let site = json!({ "type_key": "test_site", "title": title, "properties": {} });
                let (st, o) = call(&server, "POST", "/api/v1/ontology/objects", &alice, org, Some(site)).await;
                assert_eq!(st, 201, "{o}");
                ids.push(o["id"].clone());
            }
            let text = |t: &str| json!({ "type_key": "test_site", "text": t });
            for (part, shown) in [("both", &ids[2]), ("only_left", &ids[0]), ("only_right", &ids[1])] {
                let body = json!({ "left": text("north"), "right": { "type_key": "test_site", "ids": [ids[1], ids[2]] }, "part": part });
                let (st, r) = call(&server, "POST", &format!("{SETS}/compare/query"), &dave, org, Some(body)).await;
                assert_eq!(st, 200, "{r}");
                assert_eq!(r, json!({ "both": 1, "only_left": 1, "only_right": 1, "ids": [shown] }));
            }

            // A query starts from a set of the org, then narrows it.
            let north = filter("North", json!({ "key": "north", "query": text("north") }));
            let (st, e) = call(&server, "POST", SETS, &bob, org, north).await;
            assert_eq!(st, 201, "{e}");
            let query = "/api/v1/ontology/query";
            for (body, want) in [
                (json!({ "object_set": "north" }), vec![&ids[0], &ids[2]]),
                (json!({ "object_set": "north", "text": "east" }), vec![&ids[2]]),
                (json!({ "object_set": "north", "ids": [ids[1]] }), vec![]),
            ] {
                let (st, r) = call(&server, "POST", query, &dave, org, Some(body)).await;
                assert_eq!((st, &r["count"]), (200, &json!(want.len())), "{r}");
                let got: Vec<_> = r["rows"].as_array().unwrap().iter().map(|o| &o["object"]["id"]).collect();
                assert_eq!(got, want);
            }
            let total = json!({ "query": { "object_set": "north" }, "metrics": [{ "key": "n", "op": "count" }] });
            let (st, r) = call(&server, "POST", "/api/v1/ontology/aggregate/query", &dave, org, Some(total)).await;
            assert_eq!((st, &r["groups"][0]["values"]["n"]["value"]), (200, &json!(2.0)), "{r}");
            let lost = Some(json!({ "object_set": "no_such_set" }));
            let (st, e) = call(&server, "POST", query, &dave, org, lost).await;
            assert_eq!(st, 400, "{e}");
            let chain = filter("Chain", json!({ "key": "chain", "query": { "object_set": "north" } }));
            let (st, e) = call(&server, "POST", SETS, &bob, org, chain).await;
            assert_eq!(st, 400, "a set names no other set: {e}");
            let rule = |set: &str| json!({ "name": format!("New in {set}"), "condition": { "kind": "objects", "type_key": "test_site", "object_set": set } });
            let (st, e) = call(&server, "POST", "/api/v1/rules", &alice, org, Some(rule("north"))).await;
            assert!(st == 200 || st == 201, "{st} {e}");
            let (st, e) = call(&server, "POST", "/api/v1/rules", &alice, org, Some(rule("no_such_set"))).await;
            assert_eq!(st, 400, "{e}");

            // What names a set keeps it from being deleted; a set of an application that has
            // the same name is another set.
            let used = filter("Used", json!({ "key": "used" }));
            let (st, used) = call(&server, "POST", SETS, &bob, org, used).await;
            assert_eq!(st, 201, "{used}");
            let used_path = format!("{SETS}/{}", used["id"].as_str().unwrap());
            let (st, r) = call(&server, "POST", "/api/v1/rules", &alice, org, Some(rule("used"))).await;
            assert!(st == 200 || st == 201, "{st} {r}");
            let db = &ctx.db;
            db.execute_unprepared(&format!(
                r#"WITH f AS (INSERT INTO flows (name, status, org_id) VALUES ('A flow', 'deployed', {org}) RETURNING id),
                     v AS (INSERT INTO flow_versions (source_ref, flow_id, version_number, graph)
                       SELECT 'test', id, 1, '{{"nodes":[{{"id":"q","kind":"ontology_query","config":{{"object_set":"used"}}}}]}}' FROM f RETURNING id)
                   SELECT 1"#
            ))
            .await
            .unwrap();
            db.execute_unprepared("UPDATE flows SET deployed_version_id = (SELECT id FROM flow_versions WHERE flow_id = flows.id) WHERE name = 'A flow'").await.unwrap();
            for (name, objects) in [
                ("A screen", json!({ "object_set": "used" })),
                ("A dashboard", json!({ "query": { "object_set": "used" } })),
            ] {
                let objects: pnex_core::ontology::aggregate::ObjectsSource = serde_json::from_value(objects).unwrap();
                let layout = json!({ "widgets": [{ "source": { "objects": objects } }] });
                db.execute_unprepared(&format!(
                    "WITH d AS (INSERT INTO dashboards (id, name, key, org_id, current_version_number) \
                       VALUES (gen_random_uuid(), '{name}', '{name}', {org}, 1) RETURNING id) \
                     INSERT INTO dashboard_versions (id, source_ref, dashboard_id, version_number, layout) \
                       SELECT gen_random_uuid(), 'test', id, 1, '{layout}' FROM d"
                ))
                .await
                .unwrap();
            }
            let app = pnex_core::apps::ObjectSetDef {
                query: pnex_core::ontology::api::OntologyQuery { object_set: Some("used".into()), ..Default::default() },
                ..Default::default()
            };
            let app = json!({ "mine": app });
            db.execute_unprepared(&format!(
                "INSERT INTO apps (id, org_id, key, name, object_sets) VALUES (gen_random_uuid(), {org}, 'app', 'An app', '{app}')"
            ))
            .await
            .unwrap();
            for (undo, names) in [
                ("DELETE FROM apps", "A dashboard, A flow, An app, New in used"),
                ("UPDATE dashboards SET name = 'gone', current_version_number = 0 WHERE name = 'A dashboard'", "A dashboard, A flow, New in used"),
                ("UPDATE flows SET deployed_version_id = NULL", "A flow, New in used"),
                ("DELETE FROM rules WHERE name = 'New in used'", "New in used"),
            ] {
                let (st, e) = call(&server, "DELETE", &used_path, &bob, org, None).await;
                assert_eq!((st, &e["error"], &e["errors"]["args"]["names"]), (409, &json!("ontology-set-in-use"), &json!(names)), "{e}");
                db.execute_unprepared(undo).await.unwrap();
            }
            let (st, e) = call(&server, "DELETE", &used_path, &bob, org, None).await;
            assert_eq!(st, 204, "{e}");

            // Another org reads nothing of it.
            let (_, other) = (0, me(bob.clone()).await);
            let home = other["orgs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["id"] != org)
                .unwrap()["id"]
                .as_i64()
                .unwrap();
            assert!(names(&server, &bob, home).await.is_empty());
            let (st, _) = call(&server, "GET", &shared_path, &bob, home, None).await;
            assert_eq!(st, 404);

            // Bob leaves: their own filter goes, the others wait for an admin.
            let path = format!("/api/v1/orgs/{org}/members/{}", id_of("bob"));
            let (st, e) = call(&server, "DELETE", &path, &alice, org, None).await;
            assert_eq!(st, 204, "{e}");
            assert_eq!(names(&server, &alice, org).await, ["North", "renamed", "Sites"]);
            let (st, _) = call(
                &server,
                "PUT",
                &shared_path,
                &dave,
                org,
                Some(change.clone()),
            )
            .await;
            assert_eq!(st, 403);
            let (st, taken) = call(&server, "PUT", &shared_path, &alice, org, Some(change)).await;
            assert_eq!((st, &taken["mine"]), (200, &json!(true)), "{taken}");
            let (st, _) = call(&server, "DELETE", &shared_path, &alice, org, None).await;
            assert_eq!(st, 204);
            assert!(names(&server, &dave, org).await == ["North", "Sites"]);
        },
    )
    .await;
}
