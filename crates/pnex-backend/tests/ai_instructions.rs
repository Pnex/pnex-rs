//! AI instructions (ai-instructions.md D1171, agents.md D711): drafts, activation by a
//! person after the diff, secret refusal, pinning on agents, prompt parameters.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL).

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;

struct Env {
    alice: String,
    bob: String,
}

async fn with_db<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env, sea_orm::DatabaseConnection) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    unsafe { std::env::set_var("PNEX_RATE_LIMIT", "off") };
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
            f(server, env, ctx.db.clone()).await;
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
        .unwrap()
}

async fn call(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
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
    (
        status,
        serde_json::from_str(&res.text()).unwrap_or(Value::Null),
    )
}

#[tokio::test]
#[serial]
async fn every_text_is_a_draft_until_a_person_activates_it() {
    with_db(|server, env, _db| async move {
        let org = personal_org(&server, &env.alice).await;
        let (s, skill) = call(
            &server,
            &env.alice,
            org,
            "POST",
            "/api/v1/instructions",
            Some(json!({ "kind": "skill", "name": "code-review", "description": "How we review",
                         "body": "Read the diff first.\n\nThen run the tests." })),
        )
        .await;
        assert_eq!(s, 201, "{skill}");
        assert_eq!(skill["latest_number"], 1);
        assert_eq!(skill["active_number"], Value::Null, "born a draft");
        let id = skill["id"].as_str().unwrap().to_string();
        let one = format!("/api/v1/instructions/{id}");
        // The list searches the name, case-insensitively; `%` is a letter.
        for (term, n) in [("REVIEW", 1), ("deploy", 0), ("%", 0)] {
            let (_, found) = call(&server, &env.alice, org, "GET",
                &format!("/api/v1/instructions?search={term}"), None).await;
            assert_eq!(found["count"], n, "{term}: {found}");
        }

        // Names are file names, unique in the org.
        for (name, status) in [("code-review", 409), ("Code Review", 400), ("a/b", 400)] {
            let (s, _) = call(
                &server,
                &env.alice,
                org,
                "POST",
                "/api/v1/instructions",
                Some(json!({ "kind": "skill", "name": name, "body": "x" })),
            )
            .await;
            assert_eq!(s, status, "{name}");
        }

        // A text shaped like a credential is refused, never stored.
        let token = format!("ghp_{}", "a".repeat(36));
        let (s, e) = call(
            &server,
            &env.alice,
            org,
            "PATCH",
            &one,
            Some(json!({ "expected_version": 1, "body": format!("use {token}") })),
        )
        .await;
        assert_eq!(s, 422, "{e}");
        assert_eq!(e["error"], "instruction-secret");

        // A new text is the next draft, on the version that was read.
        let (s, v2) = call(
            &server,
            &env.alice,
            org,
            "PATCH",
            &one,
            Some(json!({ "expected_version": 1, "body": "Read the diff first.\n\nThen run all the tests." })),
        )
        .await;
        assert_eq!(s, 200, "{v2}");
        assert_eq!(v2["latest_number"], 2);
        assert_eq!(v2["version"], 2);
        let (s, e) = call(
            &server,
            &env.alice,
            org,
            "PATCH",
            &one,
            Some(json!({ "expected_version": 1, "body": "stale" })),
        )
        .await;
        assert_eq!(s, 409);
        assert_eq!(e["error"], "instruction-version-conflict");

        let (_, list) = call(&server, &env.alice, org, "GET", &format!("{one}/versions"), None).await;
        assert_eq!(list["count"], 2, "{list}");
        assert_eq!(list["results"][0]["number"], 2, "newest first");
        assert_eq!(list["results"][0]["activated"], false);
        let (s, d) = call(&server, &env.alice, org, "GET", &format!("{one}/diff?from=1&to=2"), None).await;
        assert_eq!(s, 200, "{d}");
        assert_eq!(d["changed"], 1, "{d}");
        assert_eq!(d["to_version"], 2);
        let (s, e) = call(&server, &env.alice, org, "GET", &format!("{one}/versions/9"), None).await;
        assert_eq!(s, 404);
        assert_eq!(e["error"], "instruction-version-not-found");

        // Activation: on the version read, by a person.
        let (s, _) = call(
            &server,
            &env.alice,
            org,
            "POST",
            &format!("{one}/activate"),
            Some(json!({ "number": 2, "expected_version": 1 })),
        )
        .await;
        assert_eq!(s, 409);
        let (s, active) = call(
            &server,
            &env.alice,
            org,
            "POST",
            &format!("{one}/activate"),
            Some(json!({ "number": 2, "expected_version": 2 })),
        )
        .await;
        assert_eq!(s, 200, "{active}");
        assert_eq!(active["active_number"], 2);
        let (_, v) = call(&server, &env.alice, org, "GET", &format!("{one}/versions/2"), None).await;
        assert_eq!(v["activated"], true);
        assert!(v["sha256"].as_str().unwrap().starts_with("sha256:"));

        // Another org sees nothing of it.
        let other = personal_org(&server, &env.bob).await;
        let (s, _) = call(&server, &env.bob, other, "GET", &one, None).await;
        assert_eq!(s, 404);
        let (_, theirs) = call(&server, &env.bob, other, "GET", "/api/v1/instructions", None).await;
        assert_eq!(theirs["count"], 0);

        let (s, _) = call(&server, &env.alice, org, "DELETE", &one, None).await;
        assert_eq!(s, 204);
        let (s, e) = call(&server, &env.alice, org, "GET", &one, None).await;
        assert_eq!(s, 404);
        assert_eq!(e["error"], "instruction-not-found");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn only_skills_write_drafts_or_activates_them() {
    with_db(|server, env, _db| async move {
        let org = personal_org(&server, &env.alice).await;
        let (_, skill) = call(
            &server,
            &env.alice,
            org,
            "POST",
            "/api/v1/instructions",
            Some(json!({ "kind": "skill", "name": "triage", "body": "Sort by impact." })),
        )
        .await;
        let id = skill["id"].as_str().unwrap().to_string();
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "viewer",
        )
        .await;
        // A viewer reads, never writes nor activates (instructions:write is Member, D1143).
        let (s, _) = call(
            &server,
            &env.bob,
            org,
            "GET",
            &format!("/api/v1/instructions/{id}"),
            None,
        )
        .await;
        assert_eq!(s, 200);
        for (method, path, body) in [
            (
                "POST",
                "/api/v1/instructions".to_string(),
                json!({ "name": "x", "body": "y" }),
            ),
            (
                "PATCH",
                format!("/api/v1/instructions/{id}"),
                json!({ "expected_version": 1, "body": "z" }),
            ),
            (
                "POST",
                format!("/api/v1/instructions/{id}/activate"),
                json!({ "number": 1, "expected_version": 1 }),
            ),
            (
                "POST",
                format!("/api/v1/instructions/{id}/test"),
                json!({ "number": 1, "task": "Sort this." }),
            ),
        ] {
            let (s, e) = call(&server, &env.bob, org, method, &path, Some(body)).await;
            assert_eq!(s, 403, "{method} {path}");
            assert_eq!(e["error"], "access-denied");
        }
        let (s, _) = call(
            &server,
            &env.bob,
            org,
            "DELETE",
            &format!("/api/v1/instructions/{id}"),
            None,
        )
        .await;
        assert_eq!(s, 403);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_prompt_declares_typed_params_its_text_uses() {
    with_db(|server, env, _db| async move {
        let org = personal_org(&server, &env.alice).await;
        let post = |body: Value| {
            call(
                &server,
                &env.alice,
                org,
                "POST",
                "/api/v1/instructions",
                Some(body),
            )
        };
        let client = json!({ "name": "client", "type": "text" });
        let tone = json!({ "name": "tone", "type": "choice", "values": ["formal", "friendly"] });

        // The text and its parameters agree (D1172).
        for (body, field, token) in [
            (
                json!({ "kind": "prompt", "name": "p", "body": "Mail {{client}}" }),
                "body",
                "unknown_param:client",
            ),
            (
                json!({ "kind": "prompt", "name": "p", "body": "Mail", "params": [client] }),
                "params",
                "unused:client",
            ),
            (
                json!({ "kind": "prompt", "name": "p", "body": "{{tone}}",
                     "params": [{ "name": "tone", "type": "choice" }] }),
                "params",
                "invalid:tone",
            ),
            (
                json!({ "kind": "skill", "name": "s", "body": "x", "params": [client] }),
                "params",
                "not_allowed",
            ),
        ] {
            let (s, e) = post(body.clone()).await;
            assert_eq!(s, 400, "{body}: {e}");
            assert_eq!(e["errors"]["fields"][field], token, "{body}: {e}");
        }

        let (s, prompt) = post(json!({
            "kind": "prompt", "name": "follow-up-mail",
            "body": "Write the follow-up mail for {{client}}, {{ tone }}.",
            "params": [client, tone],
        }))
        .await;
        assert_eq!(s, 201, "{prompt}");
        assert_eq!(prompt["kind"], "prompt");
        let id = prompt["id"].as_str().unwrap().to_string();
        let (_, v1) = call(
            &server,
            &env.alice,
            org,
            "GET",
            &format!("/api/v1/instructions/{id}/versions/1"),
            None,
        )
        .await;
        assert_eq!(
            v1["params"][1]["values"],
            json!(["formal", "friendly"]),
            "{v1}"
        );

        // A new text keeps the parameters of the newest version; it must still use them.
        let (s, e) = call(
            &server,
            &env.alice,
            org,
            "PATCH",
            &format!("/api/v1/instructions/{id}"),
            Some(json!({ "expected_version": 1, "body": "Write it for {{client}}." })),
        )
        .await;
        assert_eq!(
            (s, &e["errors"]["fields"]["params"]),
            (400, &json!("unused:tone")),
            "{e}"
        );
        let (s, e) = call(
            &server,
            &env.alice,
            org,
            "PATCH",
            &format!("/api/v1/instructions/{id}"),
            Some(
                json!({ "expected_version": 1, "body": "Write it for {{client}}.",
                         "params": [{ "name": "client", "type": "text" }] }),
            ),
        )
        .await;
        assert_eq!((s, e["latest_number"].as_i64()), (200, Some(2)), "{e}");
        let (_, v2) = call(
            &server,
            &env.alice,
            org,
            "GET",
            &format!("/api/v1/instructions/{id}/versions/2"),
            None,
        )
        .await;
        assert_eq!(v2["params"].as_array().map(Vec::len), Some(1), "{v2}");

        // The kind filter splits the two lists.
        let (_, skill) =
            post(json!({ "kind": "skill", "name": "house-style", "body": "Short." })).await;
        for (kind, name) in [("prompt", "follow-up-mail"), ("skill", "house-style")] {
            let (_, list) = call(
                &server,
                &env.alice,
                org,
                "GET",
                &format!("/api/v1/instructions?kind={kind}"),
                None,
            )
            .await;
            assert_eq!(list["count"], 1, "{kind}: {list}");
            assert_eq!(list["results"][0]["name"], name, "{kind}: {list}");
        }

        assert!(skill["id"].is_string());
    })
    .await;
}

/// A pack ships prompts and skills: drafts at install, a proposal when an upgrade changes
/// the text, refused when the org wrote its own under that name (ai-instructions.md D1176).
#[tokio::test]
#[serial]
async fn a_pack_ships_instructions_as_drafts_then_proposals() {
    use pnex_backend::services::ontology::{packs, OntologyError};
    with_db(|server, env, db| async move {
        let org = personal_org(&server, &env.alice).await;
        let pack = |version: &str, body: &str, params: Value| -> pnex_core::ontology::api::Pack {
            serde_json::from_value(json!({
                "key": "letters", "name": "Letters", "version": version,
                "instructions": [{ "name": "thank-you", "kind": "prompt", "body": body, "params": params }]
            }))
            .unwrap()
        };
        let client = json!([{ "name": "client", "type": "text" }]);
        let read = |path: String| {
            let (server, alice) = (&server, &env.alice);
            async move { call(server, alice, org, "GET", &path, None).await.1 }
        };

        // A text that does not use its parameters is refused before anything is written.
        let bad = packs::install(&db, org, None, &pack("1.0.0", "Thank them.", client.clone())).await;
        assert!(matches!(bad, Err(OntologyError::Invalid { .. })), "{bad:?}");

        let v1 = pack("1.0.0", "Thank {{client}}.", client.clone());
        packs::install(&db, org, None, &v1).await.unwrap();
        let listed = read("/api/v1/instructions?kind=prompt".into()).await;
        let item = listed["results"][0].clone();
        assert_eq!((item["name"].as_str(), item["active_number"].is_null()), (Some("thank-you"), true), "{listed}");
        let id = item["id"].as_str().unwrap().to_string();

        // Same text in a newer pack: nothing to decide.
        packs::install(&db, org, None, &pack("1.1.0", "Thank {{client}}.", client.clone())).await.unwrap();
        assert_eq!(read(format!("/api/v1/instructions/{id}")).await["latest_number"], 1);

        // A new text and a new parameter: a draft and its proposal, active once accepted.
        let more = json!([{ "name": "client", "type": "text" }, { "name": "tone", "type": "text" }]);
        packs::install(&db, org, None, &pack("2.0.0", "Thank {{client}}, {{tone}}.", more.clone())).await.unwrap();
        let after = read(format!("/api/v1/instructions/{id}")).await;
        assert_eq!((after["latest_number"].as_i64(), after["active_number"].is_null()), (Some(2), true), "{after}");
        let inbox = read("/api/v1/proposals?kind=instruction_version".into()).await;
        let p = inbox["results"][0].clone();
        assert_eq!((p["values"]["instruction_id"].as_str(), p["origin"].as_str()), (Some(id.as_str()), Some("pack:letters@2.0.0")), "{inbox}");
        let (st, e) = call(&server, &env.alice, org, "POST",
            &format!("/api/v1/proposals/{}/decision", p["id"].as_str().unwrap()), Some(json!({ "decision": "accept" }))).await;
        assert_eq!(st, 200, "{e}");
        assert_eq!(read(format!("/api/v1/instructions/{id}")).await["active_number"], 2);
        let v2 = read(format!("/api/v1/instructions/{id}/versions/2")).await;
        assert_eq!(v2["params"].as_array().unwrap().len(), 2, "{v2}");

        // The org's own instruction of that name blocks another org's install.
        let org_b = personal_org(&server, &env.bob).await;
        let (st, e) = call(&server, &env.bob, org_b, "POST", "/api/v1/instructions",
            Some(json!({ "kind": "prompt", "name": "thank-you", "body": "Mine." }))).await;
        assert_eq!(st, 201, "{e}");
        let blocked = packs::install(&db, org_b, None, &v1).await;
        assert!(matches!(&blocked, Err(OntologyError::PackKeysTaken { keys }) if keys == &["thank-you"]), "{blocked:?}");
    })
    .await;
}
