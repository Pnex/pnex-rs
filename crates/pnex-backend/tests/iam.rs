//! IAM action registry (iam.md D289). Guards of
//! `pnex-api-contract/src/iam.rs`: every operation of the spec and every
//! assistant tool is listed exactly once, every permission they name
//! exists and is used (by an operation, a tool or a handler gate), and no
//! write hides behind a `read` verb.

use std::collections::{BTreeMap, BTreeSet};

use pnex_api_contract::iam::{Access, GATES, OPERATIONS, PERMISSIONS, TOOLS};
use serde_json::Value;

/// operationId → (method, path) of the generated spec.
fn operations() -> BTreeMap<String, (String, String)> {
    let spec: Value = serde_json::from_str(&pnex_backend::openapi::spec_json()).unwrap();
    let mut ops = BTreeMap::new();
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            if let Some(id) = op["operationId"].as_str() {
                ops.insert(id.to_string(), (method.clone(), path.clone()));
            }
        }
    }
    ops
}

fn once<'a>(names: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let twice: Vec<_> = names.filter(|n| !seen.insert(*n)).collect();
    assert!(twice.is_empty(), "listed more than once: {twice:?}");
    seen
}

#[test]
fn every_operation_is_registered_once() {
    let ops = operations();
    let listed = once(OPERATIONS.iter().map(|(id, _)| *id));
    let missing: Vec<_> = ops
        .keys()
        .filter(|id| !listed.contains(id.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "operations missing from pnex-api-contract/src/iam.rs (give each its \
         permission, or the principal kind that calls it): {missing:?}"
    );
    let stale: Vec<_> = listed.iter().filter(|id| !ops.contains_key(**id)).collect();
    assert!(stale.is_empty(), "not in the spec any more: {stale:?}");
}

#[test]
fn every_assistant_tool_is_registered_once() {
    // The dispatch table of the assistant is the source of truth.
    let src = include_str!("../src/services/ai/tools.rs");
    let start = src.find("async fn dispatch(").expect("dispatch()");
    let end = start + src[start..].find("\n}\n").expect("end of dispatch()");
    let dispatched: BTreeSet<&str> = src[start..end]
        .lines()
        .filter_map(|l| l.trim().strip_prefix('"')?.split_once("\" =>"))
        .map(|(name, _)| name)
        .collect();
    let listed = once(TOOLS.iter().map(|(t, _)| *t));
    assert_eq!(
        listed, dispatched,
        "pnex-api-contract/src/iam.rs TOOLS must list exactly the tools of services/ai/tools.rs::execute"
    );
}

#[test]
fn permissions_exist_and_are_used() {
    let known = once(PERMISSIONS.iter().map(|(p, _)| *p));
    let used: BTreeSet<&str> = OPERATIONS
        .iter()
        .filter_map(|(_, a)| match a {
            Access::Org(p) => Some(*p),
            _ => None,
        })
        .chain(TOOLS.iter().filter_map(|(_, p)| *p))
        .chain(GATES.iter().map(|(p, _)| *p))
        .collect();
    let unknown: Vec<_> = used.difference(&known).collect();
    assert!(
        unknown.is_empty(),
        "permissions not in PERMISSIONS: {unknown:?}"
    );
    let unused: Vec<_> = known.difference(&used).collect();
    assert!(unused.is_empty(), "permissions nothing needs: {unused:?}");
    for p in &known {
        let (service, verb) = p.split_once(':').expect("service:verb");
        assert!(
            !service.is_empty()
                && service
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '-' || c == '.')
                && verb.chars().all(|c| c.is_ascii_lowercase()),
            "malformed permission `{p}`"
        );
    }
}

#[test]
fn no_write_hides_behind_a_read_verb() {
    let ops = operations();
    // Reads sent as POST: complex queries (`…/query`) and dry runs that
    // store nothing (tests, validation, previews).
    let read_post = |id: &str, path: &str| {
        path.ends_with("/query")
            || [
                "_test",
                "_validate",
                "_preview",
                "_check",
                "_expand",
                "_test_image",
                "_test_live",
            ]
            .iter()
            .any(|s| id.ends_with(s))
    };
    for (id, access) in OPERATIONS {
        let Access::Org(permission) = access else {
            continue;
        };
        let (method, path) = &ops[*id];
        let verb = permission.split_once(':').unwrap().1;
        if verb == "read" {
            assert!(
                method == "get" || read_post(id, path),
                "{id}: a {method} cannot need `{permission}`"
            );
        }
        if method == "delete" {
            assert!(
                matches!(verb, "delete" | "operate"),
                "{id}: a DELETE needs a `delete` (or `operate`) permission, not `{permission}`"
            );
        }
    }
}

#[test]
fn iam_routes_never_reach_the_mcp() {
    // iam.md §7/§14: neither the MCP nor the assistant manages access.
    use pnex_backend::services::mcp::exposure::EXPOSED;
    for id in EXPOSED {
        assert!(
            !id.starts_with("iam_"),
            "{id}: IAM operations are never exposed to the MCP"
        );
    }
    for (tool, permission) in TOOLS {
        assert!(
            !permission.is_some_and(|p| p.starts_with("iam")),
            "{tool}: the assistant never holds an IAM permission"
        );
    }
}

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serial_test::serial;

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

/// Alice owns a fresh org where Bob is a viewer: both read their rights,
/// only the owner reads the catalogue (viewer → 403 `access-denied`).
#[tokio::test]
#[serial]
async fn me_permissions_follow_the_managed_role() {
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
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
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, _ctx| async move {
            // Bob signs in once so he can be added by email.
            server
                .get("/api/v1/user-info")
                .add_header("Authorization", bearer(&bob))
                .await;
            let org = server
                .post("/api/v1/orgs")
                .add_header("Authorization", bearer(&alice))
                .json(&serde_json::json!({ "name": "Atelier IAM" }))
                .await
                .json::<Value>()["id"]
                .as_i64()
                .unwrap();
            common::join_org(&server, &alice, &bob, org, "bob@example.com", "viewer").await;

            let me = |token: String| {
                let server = &server;
                async move {
                    let res = server
                        .get("/api/v1/iam/me/permissions")
                        .add_header("Authorization", bearer(&token))
                        .add_header("X-Org-Id", org.to_string())
                        .await;
                    assert_eq!(res.status_code(), 200, "{}", res.text());
                    res.json::<Value>()
                }
            };
            let has =
                |v: &Value, p: &str| v["permissions"].as_array().unwrap().iter().any(|x| x == p);
            let owner = me(alice.clone()).await;
            assert_eq!(owner["role"], "owner");
            assert_eq!(
                owner["permissions"].as_array().unwrap().len(),
                PERMISSIONS.len()
            );
            let viewer = me(bob.clone()).await;
            assert_eq!(viewer["role"], "viewer");
            assert!(has(&viewer, "flows:read"));
            assert!(!has(&viewer, "flows:write"));
            assert!(!has(&viewer, "iam:read"));

            let res = server
                .get("/api/v1/iam/permissions?limit=100")
                .add_header("Authorization", bearer(&bob))
                .add_header("X-Org-Id", org.to_string())
                .await;
            assert_eq!(res.status_code(), 403);
            let body = res.json::<Value>();
            assert_eq!(body["error"], "access-denied");
            assert_eq!(body["errors"]["args"]["permission"], "iam:read");

            let res = server
                .get("/api/v1/iam/permissions?search=flows:")
                .add_header("Authorization", bearer(&alice))
                .add_header("X-Org-Id", org.to_string())
                .await;
            assert_eq!(res.status_code(), 200, "{}", res.text());
            let page = res.json::<Value>();
            let flows = PERMISSIONS
                .iter()
                .filter(|(p, _)| p.starts_with("flows:"))
                .count();
            assert_eq!(page["count"].as_u64().unwrap() as usize, flows);
            let read = page["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["key"] == "flows:read")
                .expect("flows:read listed");
            assert_eq!(read["level"], "viewer");
        },
    )
    .await;
}

/// SEC-80: an org route missing from the registry is refused by default;
/// WebSocket and internal routes stay outside the registry.
#[tokio::test]
#[serial]
async fn unregistered_org_route_is_refused() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            let org = server
                .post("/api/v1/orgs")
                .add_header("Authorization", bearer(&alice))
                .json(&serde_json::json!({ "name": "SEC-80" }))
                .await
                .json::<Value>()["id"]
                .as_i64()
                .unwrap();
            async fn probe(_: pnex_backend::auth::OrgContext) -> &'static str {
                "ok"
            }
            let router = axum::Router::new()
                .route("/api/v1/not-registered", axum::routing::get(probe))
                .route("/ws/probe", axum::routing::get(probe))
                .with_state(ctx.clone());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
            let get = |path: &str| {
                reqwest::Client::new()
                    .get(format!("http://{addr}{path}"))
                    .header("Authorization", bearer(&alice))
                    .header("X-Org-Id", org.to_string())
                    .send()
            };
            let res = get("/api/v1/not-registered").await.unwrap();
            assert_eq!(res.status(), 403);
            assert_eq!(res.json::<Value>().await.unwrap()["error"], "access-denied");
            assert_eq!(get("/ws/probe").await.unwrap().status(), 200);
        },
    )
    .await;
}

#[test]
fn every_checked_permission_exists() {
    // `org.can("…")` (backend) and `access::can("…")` / `role_can(_, "…")`
    // (front) must name a permission of the registry.
    let known: BTreeSet<&str> = PERMISSIONS.iter().map(|(p, _)| *p).collect();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let re = |src: &str| -> Vec<String> {
        let mut out = Vec::new();
        for (i, _) in src.match_indices("can(") {
            let tail = &src[i + 4..];
            let tail = tail
                .split_once(", ")
                .filter(|(head, _)| !head.contains('"'))
                .map_or(tail, |(_, t)| t);
            if let Some(rest) = tail.strip_prefix('"') {
                if let Some((lit, _)) = rest.split_once('"') {
                    if lit.contains(':') {
                        out.push(lit.to_string());
                    }
                }
            }
        }
        out
    };
    let mut stack = vec![
        root.join("pnex-backend/src"),
        root.join("pnex-frontend/src"),
    ];
    let mut checked = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let src = std::fs::read_to_string(&path).unwrap();
                // Unit tests name unknown permissions on purpose.
                let src = src.split("#[cfg(test)]").next().unwrap_or_default();
                for p in re(src) {
                    assert!(
                        known.contains(p.as_str()),
                        "{}: unknown permission `{p}`",
                        path.display()
                    );
                    checked += 1;
                }
            }
        }
    }
    assert!(
        checked > 40,
        "the scan found only {checked} permission checks"
    );
}

/// JSON call with the caller's token and org; returns (status, body).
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
        other => panic!("{other}"),
    }
    .add_header("Authorization", bearer(token))
    .add_header("X-Org-Id", org.to_string());
    let res = match body {
        Some(b) => req.json(&b).await,
        None => req.await,
    };
    let status = res.status_code().as_u16();
    (
        status,
        serde_json::from_str(&res.text()).unwrap_or(Value::Null),
    )
}

/// SEC-130: the token of an AI client signs nothing off, whatever the route and the rights of
/// the person behind it, who passes the same door.
#[tokio::test]
#[serial]
async fn an_ai_client_signs_nothing_off() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let client = common::mint_token(&common::TokenSpec {
        sub: "00000000-0000-0000-0000-00000000000a".into(),
        issuer: format!("{base}/auth/v1/"),
        audience: serde_json::json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
        ..Default::default()
    });
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, _ctx| async move {
            let (_, me) = call(&server, "GET", "/api/v1/user-info", &alice, 0, None).await;
            let org = me["orgs"][0]["id"].as_i64().unwrap();
            let ids = regex::Regex::new(r"\{[^}]+\}").unwrap();
            let mut seen = 0;
            for (id, (method, path)) in operations() {
                if !pnex_api_contract::exposure::signed_by_a_person(&id) {
                    continue;
                }
                seen += 1;
                let method = method.to_uppercase();
                let path = ids.replace_all(&path, "00000000-0000-0000-0000-000000000001");
                let body = (method != "GET").then(|| serde_json::json!({}));
                let (st, r) = call(&server, &method, &path, &client, org, body.clone()).await;
                assert_eq!(
                    (st, r["error"].as_str()),
                    (403, Some("access-denied")),
                    "{id}: {r}"
                );
                let (st, r) = call(&server, &method, &path, &alice, org, body).await;
                assert_ne!(st, 403, "{id}: {r}");
            }
            assert!(seen >= 15, "{seen} operations");
        },
    )
    .await;
}

/// Lot I3: a custom role adds to the membership role, a deny through a
/// team takes away, nobody gives what they do not hold, access management
/// stays with owners and admins, and a member who leaves leaves their roles.
#[tokio::test]
#[serial]
async fn custom_roles_teams_and_assignments() {
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let token = |n: &str, c: char| {
        common::valid_token(
            &base,
            &format!("00000000-0000-0000-0000-00000000000{c}"),
            n,
            &format!("{n}@example.com"),
        )
    };
    let (alice, bob, carol) = (token("alice", 'a'), token("bob", 'b'), token("carol", 'c'));
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, _ctx| async move {
            let mut ids = BTreeMap::new();
            for (name, t) in [("bob", &bob), ("carol", &carol)] {
                let me = server
                    .get("/api/v1/user-info")
                    .add_header("Authorization", bearer(t))
                    .await
                    .json::<Value>();
                ids.insert(name, me["id"].as_i64().expect("user id"));
            }
            let org = server
                .post("/api/v1/orgs")
                .add_header("Authorization", bearer(&alice))
                .json(&serde_json::json!({ "name": "Atelier IAM 3" }))
                .await
                .json::<Value>()["id"]
                .as_i64()
                .unwrap();
            for (invitee, email, role) in [
                (&bob, "bob@example.com", "viewer"),
                (&carol, "carol@example.com", "admin"),
            ] {
                common::join_org(&server, &alice, invitee, org, email, role).await;
            }
            let taxonomy = |name: &str| Some(serde_json::json!({ "name": name }));

            // A viewer writes nothing and never reads the access settings.
            let (s, e) = call(
                &server,
                "POST",
                "/api/v1/taxonomies",
                &bob,
                org,
                taxonomy("T0"),
            )
            .await;
            assert_eq!(
                (s, e["errors"]["args"]["permission"].as_str()),
                (403, Some("taxonomies:write"))
            );
            let (s, _) = call(&server, "GET", "/api/v1/iam/roles", &bob, org, None).await;
            assert_eq!(s, 403);

            // Attributes of a member (ontology-evolution.md D1442): set by an admin, never by oneself.
            let of = |who: &str| format!("/api/v1/iam/members/{}/attributes", ids[who]);
            let north =
                || Some(serde_json::json!({ "attributes": { "region": [" north ", "north"] } }));
            let (s, a) = call(&server, "PUT", &of("bob"), &carol, org, north()).await;
            let kept = serde_json::json!({ "attributes": { "region": ["north"] } });
            assert_eq!((s, &a), (200, &kept));
            let (s, a) = call(&server, "GET", &of("bob"), &alice, org, None).await;
            assert_eq!((s, &a), (200, &kept));
            for (who, by, code) in [
                ("bob", &bob, "access-denied"),
                ("carol", &carol, "iam-own-attributes"),
            ] {
                let (s, e) = call(&server, "PUT", &of(who), by, org, north()).await;
                assert_eq!((s, e["error"].as_str()), (403, Some(code)), "{e}");
            }
            for (attributes, field, token) in [
                (
                    serde_json::json!({ "Region": ["north"] }),
                    "attributes.Region",
                    "invalid",
                ),
                (
                    serde_json::json!({ "region": [] }),
                    "attributes.region",
                    "required",
                ),
                (
                    serde_json::json!({ "region": [" "] }),
                    "attributes.region",
                    "required",
                ),
            ] {
                let body = Some(serde_json::json!({ "attributes": attributes }));
                let (s, e) = call(&server, "PUT", &of("bob"), &carol, org, body).await;
                assert_eq!(
                    (s, e["errors"]["fields"][field].as_str()),
                    (400, Some(token)),
                    "{e}"
                );
            }
            let stranger = "/api/v1/iam/members/999999/attributes";
            let (s, e) = call(&server, "PUT", stranger, &alice, org, north()).await;
            assert_eq!(
                (s, e["error"].as_str()),
                (404, Some("iam-member-not-found")),
                "{e}"
            );

            // The row policy of a type: an enum or a reference, set by an admin.
            let ty = serde_json::json!({ "def": { "key": "test_site", "name": "Site",
                "properties": [
                    { "key": "region", "kind": "enum", "values": ["north", "south"] },
                    { "key": "note", "kind": "text" }
                ] } });
            let (s, e) = call(
                &server,
                "POST",
                "/api/v1/ontology/types",
                &alice,
                org,
                Some(ty),
            )
            .await;
            assert_eq!(s, 201, "{e}");
            for properties in [
                serde_json::json!({ "region": "north" }),
                serde_json::json!({}),
            ] {
                let site = serde_json::json!({ "type_key": "test_site", "title": "Site",
                    "properties": properties });
                let path = "/api/v1/ontology/objects";
                let (s, e) = call(&server, "POST", path, &alice, org, Some(site)).await;
                assert_eq!(s, 201, "{e}");
            }
            let policies = "/api/v1/iam/row-policies";
            let of_site = format!("{policies}/test_site");
            let policy = |property: &str, attribute: &str| {
                Some(serde_json::json!({ "property": property, "attribute": attribute }))
            };
            for (body, field) in [
                (policy("note", "region"), "property"),
                (policy("gone", "region"), "property"),
                (policy("region", "Not a key"), "attribute"),
            ] {
                let (s, e) = call(&server, "PUT", &of_site, &alice, org, body).await;
                assert_eq!(
                    (s, e["errors"]["fields"][field].as_str()),
                    (400, Some("invalid")),
                    "{e}"
                );
            }
            let (s, _) = call(
                &server,
                "PUT",
                &of_site,
                &bob,
                org,
                policy("region", "region"),
            )
            .await;
            assert_eq!(s, 403);
            let (s, _) = call(&server, "GET", policies, &bob, org, None).await;
            assert_eq!(s, 403);
            let (s, p) = call(
                &server,
                "PUT",
                &of_site,
                &carol,
                org,
                policy("region", "region"),
            )
            .await;
            assert_eq!((s, p["without_value"].as_i64()), (200, Some(1)), "{p}");
            let (s, l) = call(&server, "GET", policies, &alice, org, None).await;
            assert_eq!((s, &l["results"][0]), (200, &p), "{l}");
            let none = format!("{policies}/unknown");
            let (s, _) = call(
                &server,
                "PUT",
                &none,
                &alice,
                org,
                policy("region", "region"),
            )
            .await;
            assert_eq!(s, 404);
            let (s, _) = call(&server, "DELETE", &of_site, &bob, org, None).await;
            assert_eq!(s, 403);
            for status in [204, 404] {
                let (s, _) = call(&server, "DELETE", &of_site, &alice, org, None).await;
                assert_eq!(s, status);
            }

            // A custom role never holds access management.
            let (s, e) = call(
                &server,
                "POST",
                "/api/v1/iam/roles",
                &alice,
                org,
                Some(serde_json::json!({
                    "key": "sneaky", "name": "Sneaky",
                    "statements": [{ "effect": "allow", "permissions": ["iam:write"] }]
                })),
            )
            .await;
            assert_eq!(s, 400, "{e}");
            assert_eq!(
                e["errors"]["fields"]["statements.0.permissions"],
                "iam_permission:iam:write"
            );

            // Custom role given to the viewer: taxonomies, and nothing else.
            let (s, role) = call(
                &server,
                "POST",
                "/api/v1/iam/roles",
                &alice,
                org,
                Some(serde_json::json!({
                    "key": "topic-editor", "name": "Topic editor",
                    "statements": [{ "effect": "allow", "permissions": ["taxonomies:*"] }]
                })),
            )
            .await;
            assert_eq!(s, 201, "{role}");
            let role_id = role["id"].as_str().unwrap().to_string();
            let (s, a) = call(
                &server,
                "POST",
                "/api/v1/iam/assignments",
                &alice,
                org,
                Some(serde_json::json!({
                    "user_id": ids["bob"], "role_id": role_id
                })),
            )
            .await;
            assert_eq!(s, 201, "{a}");
            assert_eq!(a["role_key"], "topic-editor");
            let (s, _) = call(
                &server,
                "POST",
                "/api/v1/iam/assignments",
                &alice,
                org,
                Some(serde_json::json!({
                    "user_id": ids["bob"], "role_id": role_id
                })),
            )
            .await;
            assert_eq!(s, 409, "same role twice");
            let (s, t) = call(
                &server,
                "POST",
                "/api/v1/taxonomies",
                &bob,
                org,
                taxonomy("T1"),
            )
            .await;
            assert_eq!(s, 201, "{t}");
            let (s, _) = call(
                &server,
                "POST",
                "/api/v1/resources/folders",
                &bob,
                org,
                Some(serde_json::json!({ "name": "F" })),
            )
            .await;
            assert_eq!(s, 403, "only what the role gives");
            let (_, me) = call(
                &server,
                "GET",
                "/api/v1/iam/me/permissions",
                &bob,
                org,
                None,
            )
            .await;
            assert_eq!(me["role"], "viewer");
            assert!(me["permissions"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p == "taxonomies:write"));

            // Optimistic concurrency, then the change applies at once.
            let (s, _) = call(
                &server,
                "PATCH",
                &format!("/api/v1/iam/roles/{role_id}"),
                &alice,
                org,
                Some(serde_json::json!({
                    "statements": [], "expected_version": 7
                })),
            )
            .await;
            assert_eq!(s, 409);
            let (s, r) = call(
                &server,
                "PATCH",
                &format!("/api/v1/iam/roles/{role_id}"),
                &alice,
                org,
                Some(serde_json::json!({
                    "statements": [], "expected_version": 1
                })),
            )
            .await;
            assert_eq!((s, r["version"].as_i64()), (200, Some(2)), "{r}");
            let (s, _) = call(
                &server,
                "POST",
                "/api/v1/taxonomies",
                &bob,
                org,
                taxonomy("T2"),
            )
            .await;
            assert_eq!(s, 403, "an emptied role gives nothing any more");

            // Anti-escalation: an admin cannot give what only an owner holds.
            let (s, e) = call(
                &server,
                "POST",
                "/api/v1/iam/roles",
                &carol,
                org,
                Some(serde_json::json!({
                    "key": "org-killer", "name": "Org killer",
                    "statements": [{ "effect": "allow", "permissions": ["orgs:*"] }]
                })),
            )
            .await;
            assert_eq!(
                (s, e["error"].as_str()),
                (403, Some("iam-escalation")),
                "{e}"
            );
            assert_eq!(e["errors"]["args"]["permission"], "orgs:delete");

            // A deny through a team takes away even from an admin.
            let (s, team) = call(
                &server,
                "POST",
                "/api/v1/iam/teams",
                &alice,
                org,
                Some(serde_json::json!({ "name": "Readers" })),
            )
            .await;
            assert_eq!(s, 201, "{team}");
            let team_id = team["id"].as_str().unwrap().to_string();
            let (_, deny) = call(
                &server,
                "POST",
                "/api/v1/iam/roles",
                &alice,
                org,
                Some(serde_json::json!({
                    "key": "no-topics", "name": "No topics",
                    "statements": [{ "effect": "deny", "permissions": ["taxonomies:write"] }]
                })),
            )
            .await;
            let (s, _) = call(
                &server,
                "POST",
                "/api/v1/iam/assignments",
                &alice,
                org,
                Some(serde_json::json!({
                    "team_id": team_id, "role_id": deny["id"]
                })),
            )
            .await;
            assert_eq!(s, 201);
            let (s, t) = call(
                &server,
                "POST",
                &format!("/api/v1/iam/teams/{team_id}/members"),
                &alice,
                org,
                Some(serde_json::json!({ "user_id": ids["carol"] })),
            )
            .await;
            assert_eq!(
                (s, t["members"].as_array().map(Vec::len)),
                (200, Some(1)),
                "{t}"
            );
            let (s, _) = call(
                &server,
                "POST",
                "/api/v1/taxonomies",
                &carol,
                org,
                taxonomy("T3"),
            )
            .await;
            assert_eq!(s, 403, "denied through the team");
            let (s, _) = call(&server, "GET", "/api/v1/iam/roles", &carol, org, None).await;
            assert_eq!(s, 200, "a deny never locks access management");
            let (s, _) = call(
                &server,
                "DELETE",
                &format!("/api/v1/iam/teams/{team_id}/members/{}", ids["carol"]),
                &alice,
                org,
                None,
            )
            .await;
            assert_eq!(s, 200);
            let (s, _) = call(
                &server,
                "POST",
                "/api/v1/taxonomies",
                &carol,
                org,
                taxonomy("T4"),
            )
            .await;
            assert_eq!(s, 201, "out of the team, out of the deny");

            // Roles list: four managed first, then the custom ones.
            let (_, page) = call(&server, "GET", "/api/v1/iam/roles", &alice, org, None).await;
            let keys: Vec<&str> = page["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["key"].as_str().unwrap())
                .collect();
            assert_eq!(
                keys,
                [
                    "viewer",
                    "member",
                    "admin",
                    "owner",
                    "no-topics",
                    "topic-editor"
                ]
            );

            // Leaving the org takes the member's roles with them.
            let res = server
                .delete(&format!("/api/v1/orgs/{org}/members/{}", ids["bob"]))
                .add_header("Authorization", bearer(&alice))
                .add_header("X-Org-Id", org.to_string())
                .await;
            assert!(res.status_code().is_success(), "{}", res.text());
            let (_, page) = call(
                &server,
                "GET",
                &format!("/api/v1/iam/assignments?user_id={}", ids["bob"]),
                &alice,
                org,
                None,
            )
            .await;
            assert_eq!(page["count"], 0);
            let (s, _) = call(
                &server,
                "DELETE",
                &format!("/api/v1/iam/roles/{role_id}"),
                &alice,
                org,
                None,
            )
            .await;
            assert_eq!(s, 204);
        },
    )
    .await;
}

/// Lot I6: a service account holds nothing but its assignments, reads with
/// its access key and nothing more, never reaches the human routes nor
/// another org, and loses access at once when its key is revoked, expired
/// or the account deleted. The secret is shown once.
#[tokio::test]
#[serial]
async fn service_accounts_and_access_keys() {
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            let me = server
                .get("/api/v1/user-info")
                .add_header("Authorization", bearer(&alice))
                .await
                .json::<Value>();
            let personal = me["orgs"][0]["id"].as_i64().unwrap();
            let org = server
                .post("/api/v1/orgs")
                .add_header("Authorization", bearer(&alice))
                .json(&serde_json::json!({ "name": "Atelier IAM 6" }))
                .await
                .json::<Value>()["id"]
                .as_i64()
                .unwrap();
            let (s, sa) = call(&server, "POST", "/api/v1/iam/service-accounts", &alice, org, Some(serde_json::json!({ "name": "site-app" }))).await;
            assert_eq!(s, 201, "{sa}");
            let sa_id = sa["id"].as_str().unwrap().to_string();
            let keys = format!("/api/v1/iam/service-accounts/{sa_id}/keys");
            let in_days = |d: i64| (chrono::Utc::now() + chrono::Duration::days(d)).to_rfc3339();

            let (s, e) = call(&server, "POST", &keys, &alice, org, Some(serde_json::json!({ "expires_at": in_days(400) }))).await;
            assert_eq!((s, e["errors"]["fields"]["expires_at"].as_str()), (400, Some("max_days:366")));
            let (s, k1) = call(&server, "POST", &keys, &alice, org, Some(serde_json::json!({ "expires_at": in_days(30) }))).await;
            assert_eq!(s, 201, "{k1}");
            let secret = k1["secret"].as_str().unwrap().to_string();
            assert!(secret.starts_with("pnex_sk_") && secret.starts_with(k1["key"]["prefix"].as_str().unwrap()));
            let (_, list) = call(&server, "GET", &keys, &alice, org, None).await;
            assert_eq!(list["count"], 1);
            assert!(!list.to_string().contains(&secret[16..]), "the secret is never read back");

            // The key holder: no X-Org-Id needed, nothing held yet.
            let with_key = |path: String, org_header: Option<i64>| {
                let server = &server;
                let secret = secret.clone();
                async move {
                    let mut req = server.get(&path).add_header("Authorization", format!("Bearer {secret}"));
                    if let Some(o) = org_header {
                        req = req.add_header("X-Org-Id", o.to_string());
                    }
                    let res = req.await;
                    (res.status_code().as_u16(), serde_json::from_str::<Value>(&res.text()).unwrap_or(Value::Null))
                }
            };
            let (s, e) = with_key("/api/v1/dashboards".into(), None).await;
            assert_eq!((s, e["error"].as_str()), (403, Some("access-denied")), "nothing until assigned");

            // Never access management, through a managed role either.
            let (s, e) = call(&server, "POST", "/api/v1/iam/assignments", &alice, org, Some(serde_json::json!({
                "service_account_id": sa_id, "managed_role": "admin"
            }))).await;
            assert_eq!((s, e["errors"]["fields"]["managed_role"].as_str()), (400, Some("not_for_service_account")));
            let (_, role) = call(&server, "POST", "/api/v1/iam/roles", &alice, org, Some(serde_json::json!({
                "key": "site-reader", "name": "Site reader",
                "statements": [{ "effect": "allow", "permissions": ["dashboards:read", "taxonomies:*"] }]
            }))).await;
            let (s, a) = call(&server, "POST", "/api/v1/iam/assignments", &alice, org, Some(serde_json::json!({
                "service_account_id": sa_id, "role_id": role["id"]
            }))).await;
            assert_eq!(s, 201, "{a}");
            assert_eq!(a["service_account_id"].as_str(), Some(sa_id.as_str()));

            let (s, page) = with_key("/api/v1/dashboards".into(), None).await;
            assert_eq!(s, 200, "{page}");
            let (s, _) = with_key("/api/v1/dashboards".into(), Some(org)).await;
            assert_eq!(s, 200, "its own org may be named");
            let (s, e) = with_key("/api/v1/dashboards".into(), Some(personal)).await;
            assert_eq!((s, e["error"].as_str()), (403, Some("org-not-member")), "never another org");
            let (s, _) = with_key("/api/v1/flows".into(), None).await;
            assert_eq!(s, 403, "only what its role gives");
            let (s, e) = with_key("/api/v1/user-info".into(), None).await;
            assert_eq!((s, e["error"].as_str()), (403, Some("access-key-not-allowed")));
            let (s, _) = with_key("/api/v1/iam/roles".into(), None).await;
            assert_eq!(s, 403);
            // Read-only in V1, whatever the role allows.
            let res = server
                .post("/api/v1/taxonomies")
                .add_header("Authorization", format!("Bearer {secret}"))
                .json(&serde_json::json!({ "name": "nope" }))
                .await;
            assert_eq!(res.status_code().as_u16(), 403, "{}", res.text());

            // Never a member: not listed.
            let members = server
                .get(&format!("/api/v1/orgs/{org}/members"))
                .add_header("Authorization", bearer(&alice))
                .add_header("X-Org-Id", org.to_string())
                .await
                .text();
            assert!(!members.contains("service-accounts.invalid"), "{members}");

            // Rotation: two keys at most, revocation is immediate.
            let (s, k2) = call(&server, "POST", &keys, &alice, org, Some(serde_json::json!({ "expires_at": in_days(60) }))).await;
            assert_eq!(s, 201);
            let (s, e) = call(&server, "POST", &keys, &alice, org, Some(serde_json::json!({ "expires_at": in_days(60) }))).await;
            assert_eq!((s, e["error"].as_str()), (409, Some("iam-access-key-limit")));
            let k1_id = k1["key"]["id"].as_str().unwrap();
            let (s, _) = call(&server, "DELETE", &format!("{keys}/{k1_id}"), &alice, org, None).await;
            assert_eq!(s, 204);
            let (s, _) = with_key("/api/v1/dashboards".into(), None).await;
            assert_eq!(s, 401, "revoked");

            // Expired, then deleted with its account.
            let secret2 = k2["secret"].as_str().unwrap().to_string();
            let get2 = || {
                server
                    .get("/api/v1/dashboards")
                    .add_header("Authorization", format!("Bearer {secret2}"))
            };
            assert_eq!(get2().await.status_code().as_u16(), 200);
            use sea_orm::ConnectionTrait;
            ctx.db
                .execute_unprepared(&format!(
                    "UPDATE iam_access_keys SET expires_at = now() - interval '1 second' WHERE id = '{}'",
                    k2["key"]["id"].as_str().unwrap()
                ))
                .await
                .unwrap();
            assert_eq!(get2().await.status_code().as_u16(), 401, "expired");
            let (s, _) = call(&server, "DELETE", &format!("/api/v1/iam/service-accounts/{sa_id}"), &alice, org, None).await;
            assert_eq!(s, 204);
            let (_, page) = call(&server, "GET", "/api/v1/iam/assignments", &alice, org, None).await;
            assert_eq!(page["count"], 0, "its assignments go with it");
        },
    )
    .await;
}

/// D899: every operation of the as_of inventory exists, every operation
/// taking an instant is classified, `timeless` ones are reads.
#[test]
fn as_of_inventory_matches_the_spec() {
    use pnex_api_contract::as_of::{AsOf, SEMANTICS};
    let spec: Value = serde_json::from_str(&pnex_backend::openapi::spec_json()).unwrap();
    let mut by_id = BTreeMap::new();
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            if let Some(id) = op["operationId"].as_str() {
                by_id.insert(id.to_string(), (method.clone(), path.clone(), op.clone()));
            }
        }
    }
    let listed = once(SEMANTICS.iter().map(|(id, _)| *id));
    for (id, sem) in SEMANTICS {
        let (method, path, op) = by_id
            .get(*id)
            .unwrap_or_else(|| panic!("{id}: not in the spec"));
        let read = method == "get" || path.ends_with("/query");
        assert!(read, "{id}: only reads carry a temporal semantics");
        if let AsOf::PointInTime(i) | AsOf::Partial(i, _) = sem {
            if let pnex_api_contract::as_of::Instant::Query(p) = i {
                let has = op["parameters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|x| x["name"] == *p);
                assert!(has, "{id}: no `{p}` query parameter");
            }
        }
        assert_eq!(op["x-pnex-as-of"].as_str(), Some(sem.label()), "{id}");
    }
    // An instant parameter (or body field) without a classification.
    let schemas = &spec["components"]["schemas"];
    let mut unclassified = Vec::new();
    for (id, (method, path, op)) in &by_id {
        let read = method == "get" || path.ends_with("/query");
        let query = op["parameters"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|x| matches!(x["name"].as_str(), Some("as_of" | "at")));
        let body = op["requestBody"]["content"]["application/json"]["schema"]["$ref"]
            .as_str()
            .and_then(|r| r.rsplit('/').next())
            .is_some_and(|n| schemas[n]["properties"].get("as_of").is_some());
        if read && (query || body) && !listed.contains(id.as_str()) {
            unclassified.push(id.clone());
        }
    }
    assert!(
        unclassified.is_empty(),
        "reads taking an instant, missing from pnex-api-contract/src/as_of.rs: {unclassified:?}"
    );
}

/// D898: a point-in-time key reads only with an instant, only what honours
/// it (plus catalogues), never writes; a normal key is unchanged.
#[tokio::test]
#[serial]
async fn point_in_time_keys() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, _ctx| async move {
            let org = server
                .post("/api/v1/orgs")
                .add_header("Authorization", bearer(&alice))
                .json(&serde_json::json!({ "name": "Atelier PIT" }))
                .await
                .json::<Value>()["id"]
                .as_i64()
                .unwrap();
            let (_, sa) = call(&server, "POST", "/api/v1/iam/service-accounts", &alice, org, Some(serde_json::json!({ "name": "backtest" }))).await;
            let sa_id = sa["id"].as_str().unwrap().to_string();
            let (_, role) = call(&server, "POST", "/api/v1/iam/roles", &alice, org, Some(serde_json::json!({
                "key": "research", "name": "Research",
                "statements": [{ "effect": "allow", "permissions": ["ontology:read", "ontology.schema:read", "datasets:read", "dashboards:read", "market-decisions:write"] }]
            }))).await;
            let (s, _) = call(&server, "POST", "/api/v1/iam/assignments", &alice, org, Some(serde_json::json!({
                "service_account_id": sa_id, "role_id": role["id"]
            }))).await;
            assert_eq!(s, 201);
            let keys = format!("/api/v1/iam/service-accounts/{sa_id}/keys");
            let exp = (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339();
            let (s, pit) = call(&server, "POST", &keys, &alice, org, Some(serde_json::json!({ "expires_at": exp, "point_in_time": true }))).await;
            assert_eq!(s, 201, "{pit}");
            assert_eq!(pit["key"]["point_in_time"], true);
            let (_, live) = call(&server, "POST", &keys, &alice, org, Some(serde_json::json!({ "expires_at": exp }))).await;
            assert_eq!(live["key"]["point_in_time"], false, "off by default");
            let pit = pit["secret"].as_str().unwrap().to_string();
            let live = live["secret"].as_str().unwrap().to_string();

            let get = |secret: String, path: String| {
                let server = &server;
                async move {
                    let res = server.get(&path).add_header("Authorization", format!("Bearer {secret}")).await;
                    (res.status_code().as_u16(), serde_json::from_str::<Value>(&res.text()).unwrap_or(Value::Null))
                }
            };
            let code = |v: &Value| v["error"].as_str().map(str::to_string);

            // Catalogue: allowed.
            let (s, b) = get(pit.clone(), "/api/v1/ontology/types".into()).await;
            assert_eq!(s, 200, "{b}");
            // Point-in-time read: the instant is mandatory.
            let (s, e) = get(pit.clone(), "/api/v1/markets/bars?instrument=x&interval=1h".into()).await;
            assert_eq!((s, code(&e).as_deref()), (400, Some("as-of-required")));
            assert_eq!(e["errors"]["args"]["param"], "as_of");
            let (_, e) = get(pit.clone(), "/api/v1/markets/bars?instrument=x&interval=1h&as_of=2026-01-01T00:00:00Z".into()).await;
            assert_ne!(code(&e).as_deref(), Some("as-of-required"));
            // Current-only reads: refused even with an instant.
            let oid = uuid::Uuid::new_v4();
            let (s, e) = get(pit.clone(), format!("/api/v1/ontology/objects/{oid}/impact?as_of=2026-01-01T00:00:00Z")).await;
            assert_eq!((s, code(&e).as_deref()), (400, Some("as-of-unsupported")));
            // A world instant alone is today's knowledge: the key needs `as_of` (D912).
            let (s, e) = get(pit.clone(), format!("/api/v1/ontology/objects/{oid}/links?valid_at=2026-01-01T00:00:00Z")).await;
            assert_eq!((s, code(&e).as_deref()), (400, Some("as-of-required")));
            let (s, e) = get(pit.clone(), "/api/v1/dashboards".into()).await;
            assert_eq!((s, code(&e).as_deref()), (400, Some("as-of-unsupported")));
            // Writes: refused, even the ones a service account may make.
            let res = server
                .post("/api/v1/markets/decisions")
                .add_header("Authorization", format!("Bearer {pit}"))
                .json(&serde_json::json!({}))
                .await;
            assert_eq!(res.status_code().as_u16(), 400, "{}", res.text());
            assert!(res.text().contains("as-of-unsupported"), "{}", res.text());

            // A normal key is unchanged: the present by default.
            let (_, e) = get(live.clone(), "/api/v1/markets/bars?instrument=x&interval=1h".into()).await;
            assert_ne!(code(&e).as_deref(), Some("as-of-required"));
            let (s, _) = get(live.clone(), "/api/v1/dashboards".into()).await;
            assert_eq!(s, 200);
        },
    )
    .await;
}

/// iam.md §17 (D1573–D1577): the directory of an org adds a person through a decision, the
/// person joins at their sign-in, and leaves at once when the directory removes them. An
/// owner is never removed by it, and a revoked token calls no more.
#[tokio::test]
#[serial]
async fn the_directory_adds_and_removes_members() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-0000000000d1",
        "alice",
        "alice@example.com",
    );
    let bob = common::valid_token(
        &base,
        "00000000-0000-0000-0000-0000000000d2",
        "bob",
        "bob@example.com",
    );
    let carol = common::valid_token(
        &base,
        "00000000-0000-0000-0000-0000000000d3",
        "carol",
        "carol@example.com",
    );
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, _ctx| async move {
            let org = server
                .post("/api/v1/orgs")
                .add_header("Authorization", bearer(&alice))
                .json(&serde_json::json!({ "name": "Directory D1573" }))
                .await
                .json::<Value>()["id"]
                .as_i64()
                .unwrap();
            common::join_org(&server, &alice, &bob, org, "bob@example.com", "member").await;
            let (s, _) = call(
                &server,
                "POST",
                "/api/v1/iam/directory/token",
                &bob,
                org,
                None,
            )
            .await;
            assert_eq!(s, 403, "a member issues no token");
            let (s, t) = call(
                &server,
                "POST",
                "/api/v1/iam/directory/token",
                &alice,
                org,
                None,
            )
            .await;
            assert_eq!(s, 201, "{t}");
            let token = t["token"].as_str().unwrap().to_string();
            assert!(token.starts_with("pnex_scim_"));
            let (_, state) = call(&server, "GET", "/api/v1/iam/directory", &alice, org, None).await;
            assert_eq!(
                (state["enabled"].as_bool(), state["automatic"].as_bool()),
                (Some(true), Some(false))
            );

            let scim = |method: &'static str, path: String, token: String, body: Option<Value>| {
                let server = &server;
                async move {
                    let req = match method {
                        "GET" => server.get(&path),
                        "POST" => server.post(&path),
                        "PATCH" => server.patch(&path),
                        "DELETE" => server.delete(&path),
                        other => panic!("{other}"),
                    }
                    .add_header("Authorization", format!("Bearer {token}"));
                    let res = match body {
                        Some(b) => req.json(&b).await,
                        None => req.await,
                    };
                    (
                        res.status_code().as_u16(),
                        serde_json::from_str::<Value>(&res.text()).unwrap_or(Value::Null),
                    )
                }
            };
            let (s, e) = scim(
                "GET",
                "/scim/v2/Users".into(),
                "pnex_scim_nope".into(),
                None,
            )
            .await;
            assert_eq!(
                (s, e["schemas"][0].as_str()),
                (401, Some("urn:ietf:params:scim:api:messages:2.0:Error"))
            );
            let (s, _) = scim("GET", "/scim/v2/Users".into(), alice.clone(), None).await;
            assert_eq!(s, 401, "a person's token is not the directory");
            let (s, e) = scim(
                "GET",
                "/scim/v2/Users?filter=emails%20co%20%22x%22".into(),
                token.clone(),
                None,
            )
            .await;
            assert_eq!((s, e["scimType"].as_str()), (400, Some("invalidFilter")));
            let (s, e) = scim(
                "POST",
                "/scim/v2/Users".into(),
                token.clone(),
                Some(serde_json::json!({"userName": "carol"})),
            )
            .await;
            assert_eq!((s, e["scimType"].as_str()), (400, Some("invalidValue")));

            let carol_body = serde_json::json!({
                "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
                "userName": "Carol@Example.com", "externalId": "c-1", "displayName": "Carol",
                "active": true
            });
            let (s, u) = scim(
                "POST",
                "/scim/v2/Users".into(),
                token.clone(),
                Some(carol_body.clone()),
            )
            .await;
            assert_eq!(
                (s, u["userName"].as_str()),
                (201, Some("carol@example.com")),
                "{u}"
            );
            let id = u["id"].as_str().unwrap().to_string();
            let (s, e) = scim(
                "POST",
                "/scim/v2/Users".into(),
                token.clone(),
                Some(carol_body),
            )
            .await;
            assert_eq!((s, e["scimType"].as_str()), (409, Some("uniqueness")));
            let (_, l) = scim(
                "GET",
                "/scim/v2/Users?filter=userName%20eq%20%22carol@example.com%22".into(),
                token.clone(),
                None,
            )
            .await;
            assert_eq!(l["totalResults"], 1);

            // Waiting for a decision, Carol does not enter.
            let (s, _) = call(
                &server,
                "GET",
                "/api/v1/iam/me/permissions",
                &carol,
                org,
                None,
            )
            .await;
            assert_eq!(s, 403, "not a member before the decision");
            let (_, inbox) = call(
                &server,
                "GET",
                "/api/v1/proposals?status=proposed",
                &alice,
                org,
                None,
            )
            .await;
            let p = inbox["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["kind"] == "member_add")
                .unwrap_or_else(|| panic!("{inbox}"))
                .clone();
            assert_eq!(p["values"]["user_name"], "carol@example.com");
            let decision = format!("/api/v1/proposals/{}/decision", p["id"].as_str().unwrap());
            let (s, _) = call(
                &server,
                "POST",
                &decision,
                &bob,
                org,
                Some(serde_json::json!({"decision": "accept"})),
            )
            .await;
            assert_eq!(s, 403, "a member does not decide who enters");
            let (s, d) = call(
                &server,
                "POST",
                &decision,
                &alice,
                org,
                Some(serde_json::json!({"decision": "accept"})),
            )
            .await;
            assert_eq!((s, d["status"].as_str()), (200, Some("accepted")), "{d}");
            let (s, _) = call(
                &server,
                "GET",
                "/api/v1/iam/me/permissions",
                &carol,
                org,
                None,
            )
            .await;
            assert_eq!(s, 200, "joins at the next call with the verified address");
            let (_, me) = call(
                &server,
                "GET",
                "/api/v1/iam/me/permissions",
                &carol,
                org,
                None,
            )
            .await;
            assert_eq!(me["role"], "viewer", "{me}");

            // A removal applies at once.
            let (s, u) = scim(
                "PATCH",
                format!("/scim/v2/Users/{id}"),
                token.clone(),
                Some(serde_json::json!({
                    "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
                    "Operations": [{"op": "Replace", "path": "active", "value": "False"}]
                })),
            )
            .await;
            assert_eq!((s, u["active"].as_bool()), (200, Some(false)), "{u}");
            let (s, _) = call(
                &server,
                "GET",
                "/api/v1/iam/me/permissions",
                &carol,
                org,
                None,
            )
            .await;
            assert_eq!(s, 403, "out at the next call");

            // Automatic: no decision; an owner is never removed by the directory.
            let (s, _) = call(
                &server,
                "PATCH",
                "/api/v1/iam/directory",
                &alice,
                org,
                Some(serde_json::json!({"automatic": true})),
            )
            .await;
            assert_eq!(s, 200);
            let (s, a) = scim(
                "POST",
                "/scim/v2/Users".into(),
                token.clone(),
                Some(serde_json::json!({"userName": "alice@example.com"})),
            )
            .await;
            assert_eq!(s, 201, "{a}");
            let (s, _) = call(
                &server,
                "GET",
                "/api/v1/iam/me/permissions",
                &alice,
                org,
                None,
            )
            .await;
            assert_eq!(s, 200);
            let (s, e) = scim(
                "DELETE",
                format!("/scim/v2/Users/{}", a["id"].as_str().unwrap()),
                token.clone(),
                None,
            )
            .await;
            assert_eq!((s, e["scimType"].as_str()), (409, Some("mutability")));
            let (s, _) = scim(
                "DELETE",
                format!("/scim/v2/Users/{id}"),
                token.clone(),
                None,
            )
            .await;
            assert_eq!(s, 204);
            let (s, _) = scim("GET", format!("/scim/v2/Users/{id}"), token.clone(), None).await;
            assert_eq!(s, 404);

            // A group gives a role once a person chose it; never above admin, never to an owner.
            let (s, dana) = scim("POST", "/scim/v2/Users".into(), token.clone(), Some(serde_json::json!({"userName": "dana@example.com"}))).await;
            assert_eq!(s, 201, "{dana}");
            let dana_id = dana["id"].as_str().unwrap().to_string();
            let dana_token = common::valid_token(&base, "00000000-0000-0000-0000-0000000000d4", "dana", "dana@example.com");
            let (_, me) = call(&server, "GET", "/api/v1/iam/me/permissions", &dana_token, org, None).await;
            assert_eq!(me["role"], "viewer");
            let (s, g) = scim("POST", "/scim/v2/Groups".into(), token.clone(), Some(serde_json::json!({
                "displayName": "Ops", "members": [{"value": dana_id}, {"value": a["id"]}]
            }))).await;
            assert_eq!((s, g["members"].as_array().map(Vec::len)), (201, Some(2)), "{g}");
            let group = g["id"].as_str().unwrap().to_string();
            let (_, me) = call(&server, "GET", "/api/v1/iam/me/permissions", &dana_token, org, None).await;
            assert_eq!(me["role"], "viewer", "no role before a person chooses one");
            let role = format!("/api/v1/iam/directory/groups/{group}");
            let (s, _) = call(&server, "PUT", &role, &bob, org, Some(serde_json::json!({"role": "admin"}))).await;
            assert_eq!(s, 403, "a member maps no group");
            let (s, e) = call(&server, "PUT", &role, &alice, org, Some(serde_json::json!({"role": "owner"}))).await;
            assert_eq!((s, e["errors"]["fields"]["role"].as_str()), (400, Some("invalid")));
            let (s, v) = call(&server, "PUT", &role, &alice, org, Some(serde_json::json!({"role": "admin"}))).await;
            assert_eq!((s, v["role"].as_str(), v["members"].as_i64()), (200, Some("admin"), Some(2)), "{v}");
            let (_, me) = call(&server, "GET", "/api/v1/iam/me/permissions", &dana_token, org, None).await;
            assert_eq!(me["role"], "admin");
            let (_, me) = call(&server, "GET", "/api/v1/iam/me/permissions", &alice, org, None).await;
            assert_eq!(me["role"], "owner", "an owner keeps their role");
            let (s, _) = scim("PATCH", format!("/scim/v2/Groups/{group}"), token.clone(), Some(serde_json::json!({
                "Operations": [{"op": "remove", "path": format!("members[value eq \"{dana_id}\"]")}]
            }))).await;
            assert_eq!(s, 200);
            let (_, me) = call(&server, "GET", "/api/v1/iam/me/permissions", &dana_token, org, None).await;
            assert_eq!(me["role"], "viewer", "out of the group, back to viewer");
            let (_, list) = call(&server, "GET", "/api/v1/iam/directory/groups", &alice, org, None).await;
            assert_eq!(list["results"][0]["name"], "Ops");

            let (s, _) = call(
                &server,
                "DELETE",
                "/api/v1/iam/directory/token",
                &alice,
                org,
                None,
            )
            .await;
            assert_eq!(s, 204);
            let (s, _) = scim(
                "GET",
                "/scim/v2/ServiceProviderConfig".into(),
                token.clone(),
                None,
            )
            .await;
            assert_eq!(s, 401, "a revoked token calls no more");
        },
    )
    .await;
}
