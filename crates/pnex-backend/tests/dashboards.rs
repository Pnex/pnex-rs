//! SCADA studio dashboard tests (D24/D40/D41): CRUD + append-only
//! versions, save = live (pointer), 409 optimistic concurrency,
//! restore = re-pointing (media pattern), layout validation
//! (400 `{"violations": [...]}`), org isolation (masked 404), roles
//! (viewer read-only), D14 envelope.
//!
//! Requires PostgreSQL (TEST_DATABASE_URL) — database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serial_test::serial;

struct Env {
    alice: String,
    bob: String,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let env = Env {
        alice: common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000a",
            "alice",
            "alice@example.com",
        ),
        bob: common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000b",
            "bob",
            "bob@example.com",
        ),
    };
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            f(server, env).await;
        },
    )
    .await;
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

async fn personal_org(server: &axum_test::TestServer, token: &str) -> i64 {
    server
        .get("/api/v1/user-info")
        .add_header("Authorization", bearer(token))
        .await
        .json::<serde_json::Value>()["orgs"][0]["id"]
        .as_i64()
        .expect("personal org")
}

/// Minimal valid layout: one gauge + one wire (covers the happy path
/// of validate_layout).
fn layout_json(widget_device: &str) -> serde_json::Value {
    serde_json::json!({
        "canvas": { "width": 1600, "height": 900, "background": "#f8fafc" },
        "widgets": [ {
            "id": "w1", "type": "gauge", "title": "Température",
            "x": 40, "y": 40, "w": 240, "h": 200,
            "source": [ {
                "role": "primary", "metric": "soil_moisture",
                "device_id": widget_device, "window": "1h"
            } ],
            "options": { "unit": "°C", "min": 0.0, "max": 50.0 }
        } ],
        "wires": []
    })
}

async fn create_dashboard(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    name: &str,
) -> serde_json::Value {
    server
        .post("/api/v1/dashboards")
        .add_header("Content-Type", "application/json")
        .add_header("Authorization", bearer(token))
        .add_header("X-Org-Id", org.to_string())
        .json(&serde_json::json!({ "name": name }))
        .await
        .json::<serde_json::Value>()
}

#[tokio::test]
#[serial]
async fn create_save_restore_cycle_and_org_isolation() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;

        // ── Creation: v1 set up front, default layout.
        let created = create_dashboard(&server, &env.alice, org_a, "Atelier").await;
        assert_eq!(created["current_version_number"], 1);
        assert_eq!(created["name"], "Atelier");
        assert_eq!(created["layout"]["canvas"]["width"], 1600);
        let id = created["id"].as_str().unwrap().to_string();

        // ── Save = new version = live (D24).
        let saved = server
            .patch(&format!("/api/v1/dashboards/{id}"))
            .add_header("Content-Type", "application/json")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org_a.to_string())
            .json(&serde_json::json!({
                "expected_version_number": 1,
                "layout": layout_json("soil-01"),
            }))
            .await
            .json::<serde_json::Value>();
        assert_eq!(saved["current_version_number"], 2);
        assert_eq!(saved["layout"]["widgets"][0]["type"], "gauge");

        // ── History: 2 versions, v2 current, append-only.
        let versions = server
            .get(&format!("/api/v1/dashboards/{id}/versions"))
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org_a.to_string())
            .await
            .json::<serde_json::Value>();
        assert_eq!(versions["count"], 2, "{versions}");
        let versions = versions["results"].as_array().unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0]["version_number"], 2);
        assert_eq!(versions[0]["current"], true);
        assert_eq!(versions[1]["version_number"], 1);
        assert_eq!(versions[1]["current"], false);

        // ── Restore v1 (media pattern): the pointer moves back, no v3.
        let restored = server
            .post(&format!("/api/v1/dashboards/{id}/versions/1/restore"))
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org_a.to_string())
            .await
            .json::<serde_json::Value>();
        assert_eq!(restored["current_version_number"], 1);
        let versions = server
            .get(&format!("/api/v1/dashboards/{id}/versions"))
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org_a.to_string())
            .await
            .json::<serde_json::Value>();
        assert_eq!(versions["count"], 2, "{versions}");

        // ── 409: the save targets the current version (the pointer, not the
        // last number) — expected 1, current 1, but a save targeting 2
        // (wrong after the restore) must be rejected.
        let stale = server
            .patch(&format!("/api/v1/dashboards/{id}"))
            .add_header("Content-Type", "application/json")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org_a.to_string())
            .json(&serde_json::json!({
                "expected_version_number": 2,
                "layout": layout_json("soil-01"),
            }))
            .await;
        assert_eq!(stale.status_code(), 409, "stale save → 409");

        // ── Org isolation: bob (other org) sees a masked 404.
        let cross = server
            .get(&format!("/api/v1/dashboards/{id}"))
            .add_header("Authorization", bearer(&env.bob))
            .add_header("X-Org-Id", org_b.to_string())
            .await;
        assert_eq!(cross.status_code(), 404);

        // ── D14 list: bob's org stays empty.
        let list = server
            .get("/api/v1/dashboards")
            .add_header("Authorization", bearer(&env.bob))
            .add_header("X-Org-Id", org_b.to_string())
            .await
            .json::<serde_json::Value>();
        assert_eq!(list["count"], 0);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn layout_violations_and_viewer_roles() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let id = create_dashboard(&server, &env.alice, org, "Invalides").await["id"]
            .as_str()
            .unwrap()
            .to_string();

        // ── Invalid layout: widget off canvas + unknown window →
        // 400 violations (and NO version created).
        let mut bad = layout_json("soil-01");
        bad["widgets"][0]["x"] = serde_json::json!(5000);
        bad["widgets"][0]["source"][0]["window"] = serde_json::json!("7j");
        let rejected = server
            .patch(&format!("/api/v1/dashboards/{id}"))
            .add_header("Content-Type", "application/json")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&serde_json::json!({
                "expected_version_number": 1,
                "layout": bad,
            }))
            .await;
        assert_eq!(rejected.status_code(), 400);
        let body = rejected.json::<serde_json::Value>();
        let violations = body["errors"]["violations"]
            .as_array()
            .expect("violations list");
        assert!(violations.iter().any(|v| v["code"] == "widget_overflow"));
        assert!(violations.iter().any(|v| v["code"] == "bad_window"));
        let versions = server
            .get(&format!("/api/v1/dashboards/{id}/versions"))
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await
            .json::<serde_json::Value>();
        assert_eq!(versions["count"], 1, "no new version: {versions}");

        // ── Dangling wire (unknown widget) rejected too.
        let mut dangling = layout_json("soil-01");
        dangling["wires"] = serde_json::json!([ {
            "id": "t1",
            "from": { "widget_id": "w1", "side": "right" },
            "to": { "widget_id": "inconnu", "side": "left" }
        } ]);
        let rejected = server
            .patch(&format!("/api/v1/dashboards/{id}"))
            .add_header("Content-Type", "application/json")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&serde_json::json!({
                "expected_version_number": 1,
                "layout": dangling,
            }))
            .await;
        assert_eq!(rejected.status_code(), 400);
        let body = rejected.json::<serde_json::Value>();
        assert!(body["errors"]["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["code"] == "dangling_wire"));

        // ── Viewer: read OK, write 403.
        // (bob must exist on the PNEX side: JIT provisioning runs on the
        // first user-info — sites.rs pattern.)
        let _bob_org = personal_org(&server, &env.bob).await;
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "viewer",
        )
        .await;
        let read = server
            .get(&format!("/api/v1/dashboards/{id}"))
            .add_header("Authorization", bearer(&env.bob))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(read.status_code(), 200, "viewer reads the dashboard");
        let denied = server
            .patch(&format!("/api/v1/dashboards/{id}"))
            .add_header("Content-Type", "application/json")
            .add_header("Authorization", bearer(&env.bob))
            .add_header("X-Org-Id", org.to_string())
            .json(&serde_json::json!({
                "expected_version_number": 1,
                "layout": layout_json("soil-01"),
            }))
            .await;
        assert_eq!(denied.status_code(), 403, "viewer does not save");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn save_without_name_valid_and_404_unknown() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;

        // ── Empty name → 400 field by field.
        let bad = server
            .post("/api/v1/dashboards")
            .add_header("Content-Type", "application/json")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&serde_json::json!({ "name": "   " }))
            .await;
        assert_eq!(bad.status_code(), 400);
        assert_eq!(
            bad.json::<serde_json::Value>()["errors"]["fields"]["name"],
            "required"
        );

        // ── 404 on an unknown UUID (same org).
        let missing = server
            .get("/api/v1/dashboards/00000000-0000-0000-0000-000000000001")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(missing.status_code(), 404);

        // ── 404 on restore of a missing version.
        let id = create_dashboard(&server, &env.alice, org, "Vide").await["id"]
            .as_str()
            .unwrap()
            .to_string();
        let missing_version = server
            .post(&format!("/api/v1/dashboards/{id}/versions/9/restore"))
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(missing_version.status_code(), 404);

        // ── Deletion: 204 then 404.
        let deleted = server
            .delete(&format!("/api/v1/dashboards/{id}"))
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(deleted.status_code(), 204);
        let gone = server
            .get(&format!("/api/v1/dashboards/{id}"))
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await;
        assert_eq!(gone.status_code(), 404);
    })
    .await;
}

/// D123: a mobile dashboard is created with its format, the list exposes the
/// format of the current version, and a save can never switch the format.
#[tokio::test]
#[serial]
async fn mobile_format_is_listed_and_immutable() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let mobile = serde_json::json!({
            "format": "mobile",
            "canvas": { "width": 1600, "height": 900 },
            "widgets": [],
            "sections": [ { "id": "s-1", "title": "General", "items": [] } ]
        });
        let created = server
            .post("/api/v1/dashboards")
            .add_header("Content-Type", "application/json")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&serde_json::json!({ "name": "Phone", "layout": mobile }))
            .await
            .json::<serde_json::Value>();
        assert_eq!(created["layout"]["format"], "mobile");
        let id = created["id"].as_str().unwrap().to_string();
        create_dashboard(&server, &env.alice, org, "Desk").await;

        let list = server
            .get("/api/v1/dashboards")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await
            .json::<serde_json::Value>();
        let formats: Vec<(String, String)> = list["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                (
                    d["name"].as_str().unwrap().to_string(),
                    d["format"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert!(
            formats.contains(&("Phone".into(), "mobile".into())),
            "{formats:?}"
        );
        assert!(
            formats.contains(&("Desk".into(), "desktop".into())),
            "{formats:?}"
        );

        // Saving a desktop layout over a mobile dashboard is refused.
        let switched = server
            .patch(&format!("/api/v1/dashboards/{id}"))
            .add_header("Content-Type", "application/json")
            .add_header("Authorization", bearer(&env.alice))
            .add_header("X-Org-Id", org.to_string())
            .json(&serde_json::json!({
                "expected_version_number": 1,
                "layout": layout_json("soil-01"),
            }))
            .await;
        assert_eq!(switched.status_code(), 400);
        let body = switched.json::<serde_json::Value>();
        assert_eq!(
            body["errors"]["violations"][0]["code"], "format_immutable",
            "{body}"
        );
    })
    .await;
}

/// D1350: the key is made from the name, unique in the org, or given once.
#[tokio::test]
#[serial]
async fn a_dashboard_has_a_stable_key() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        // english-guard: allow (accented name)
        let name = "Été — Salle n°2"; // english-guard: allow (accented name)
        let first = create_dashboard(&server, &env.alice, org_a, name).await;
        assert_eq!(first["key"], "ete_salle_n_2");
        let second = create_dashboard(&server, &env.alice, org_a, name).await;
        assert_eq!(second["key"], "ete_salle_n_2_2");
        let digits = create_dashboard(&server, &env.alice, org_a, "42").await;
        assert_eq!(digits["key"], "x_42");
        let other_org = create_dashboard(&server, &env.bob, org_b, name).await;
        assert_eq!(other_org["key"], "ete_salle_n_2");

        let give = |key: &str| {
            server
                .post("/api/v1/dashboards")
                .add_header("Authorization", bearer(&env.alice))
                .add_header("X-Org-Id", org_a.to_string())
                .json(&serde_json::json!({ "name": "Line 1", "key": key }))
        };
        let given = give("line_1").await;
        assert_eq!(given.status_code(), 201);
        assert_eq!(given.json::<serde_json::Value>()["key"], "line_1");
        let taken = give("line_1").await;
        assert_eq!(taken.status_code(), 409);
        assert_eq!(
            taken.json::<serde_json::Value>()["error"],
            "object-key-taken"
        );
        assert_eq!(give("Line 1").await.status_code(), 400);
    })
    .await;
}
