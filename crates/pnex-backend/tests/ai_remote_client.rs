//! What a remote client of the assistant needs (ai-assistant.md D1071–D1074): a turn it
//! can follow and resume (`pending`), an org skill on a message, the open object in the
//! page context, and the counting rule in the prompt.
//!
//! Requires PostgreSQL (TEST_DATABASE_URL). The LLM is a local mock: its first call asks
//! for a read tool, its second answers late; every request body is kept.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::routing::post;
use axum::{Json, Router};
use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serial_test::serial;
use tokio::net::TcpListener;

type Seen = Arc<Mutex<Vec<serde_json::Value>>>;

/// Odd calls ask for `describe_ontology`, even calls answer after `delay`.
async fn tool_then_late_llm(delay: Duration, seen: Seen) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock llm");
    let addr = listener.local_addr().expect("addr mock llm");
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<serde_json::Value>| {
            let seen = seen.clone();
            async move {
                let n = {
                    let mut s = seen.lock().expect("seen");
                    s.push(body);
                    s.len()
                };
                if n % 2 == 1 {
                    return Json(serde_json::json!({
                        "choices": [{
                            "message": {"content": null, "tool_calls": [{
                                "id": "call_1",
                                "type": "function",
                                "function": {"name": "describe_ontology", "arguments": "{}"}
                            }]},
                            "finish_reason": "tool_calls"
                        }]
                    }));
                }
                tokio::time::sleep(delay).await;
                Json(serde_json::json!({
                    "choices": [{
                        "message": {"content": "late answer", "tool_calls": null},
                        "finish_reason": "stop"
                    }]
                }))
            }
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.expect("mock llm") });
    format!("http://{addr}/v1")
}

/// The messages the mock received at `index`, the system prompt among them, as text.
fn system_of(seen: &Seen, index: usize) -> String {
    let s = seen.lock().expect("seen");
    let messages = &s[index]["messages"];
    messages
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
#[serial]
async fn a_remote_client_follows_a_turn_with_a_skill_and_an_object() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_AI_ENABLED", "true") };
    let seen: Seen = Arc::default();
    let llm = tool_then_late_llm(Duration::from_millis(1500), seen.clone()).await;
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
            common::seed_catalogue(&ctx.db).await;
            let auth = format!("Bearer {alice}");
            let org = server
                .get("/api/v1/user-info")
                .add_header("Authorization", auth.clone())
                .await
                .json::<serde_json::Value>()["orgs"][0]["id"]
                .as_i64()
                .expect("personal org");
            let ring = pnex_backend::services::secrets::Keyring::from_config(&ctx.config)
                .expect("keyring");
            pnex_backend::services::ai::providers::create(
                &ctx.db,
                &ring,
                org,
                pnex_backend::services::ai::providers::Author {
                    user_id: None,
                    can_write_secrets: true,
                },
                &pnex_core::LlmProviderInput {
                    name: "mock".into(),
                    kind: pnex_core::LlmProviderKind::OpenaiCompat,
                    base_url: Some(llm),
                    model: "test-model".into(),
                    api_key: Some(pnex_core::SecretFieldInput::Value {
                        value: "test-key".into(),
                    }),
                    is_default: true,
                    usages: Vec::new(),
                    timeout_secs: None,
                    capabilities: Default::default(),
                    settings: Default::default(),
                },
            )
            .await
            .expect("org provider");
            let org_h = org.to_string();

            // A skill: a draft first, then the text a person activated.
            let skill = server
                .post("/api/v1/instructions")
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org_h.clone())
                .json(&serde_json::json!({
                    "kind": "skill", "name": "my-day",
                    "description": "Plan the day",
                    "body": "List the overdue activities first."
                }))
                .await
                .json::<serde_json::Value>();
            let skill_id = skill["id"].as_str().expect("skill id").to_string();

            let created = server
                .post("/api/v1/ai/conversations")
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org_h.clone())
                .json(&serde_json::json!({}))
                .await;
            let conv = created.json::<serde_json::Value>()["id"]
                .as_str()
                .expect("conversation id")
                .to_string();
            let send_url = format!("/api/v1/ai/conversations/{conv}/messages");

            // A draft or an unknown skill is refused before any LLM call.
            for (id, token) in [
                (skill_id.clone(), "not_active"),
                (uuid::Uuid::new_v4().to_string(), "not_found"),
            ] {
                let refused = server
                    .post(&send_url)
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org_h.clone())
                    .json(&serde_json::json!({ "content": "hi", "skill_id": id }))
                    .await;
                refused.assert_status_bad_request();
                assert_eq!(
                    refused.json::<serde_json::Value>()["errors"]["fields"]["skill_id"],
                    token
                );
            }
            // An org prompt is the message: a draft, a missing value or values without a
            // prompt are refused before any LLM call (ai-instructions.md D1174).
            let prompt = server
                .post("/api/v1/instructions")
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org_h.clone())
                .json(&serde_json::json!({
                    "kind": "prompt", "name": "day-of",
                    "body": "Plan the day of {{who}}.",
                    "params": [{"name": "who", "type": "text"}]
                }))
                .await
                .json::<serde_json::Value>();
            let prompt_id = prompt["id"].as_str().expect("prompt id").to_string();
            let refuse = |body: serde_json::Value, field: &'static str, token: &'static str| {
                let (server, auth, org_h, send_url) = (&server, auth.clone(), org_h.clone(), send_url.clone());
                async move {
                    let refused = server
                        .post(&send_url)
                        .add_header("Authorization", auth)
                        .add_header("X-Org-Id", org_h)
                        .json(&body)
                        .await;
                    refused.assert_status_bad_request();
                    assert_eq!(refused.json::<serde_json::Value>()["errors"]["fields"][field], token);
                }
            };
            refuse(serde_json::json!({"content": "", "prompt_id": prompt_id, "params": {"who": "Ann"}}), "prompt_id", "not_active").await;
            refuse(serde_json::json!({"content": "", "prompt_id": skill_id, "params": {}}), "prompt_id", "not_found").await;
            refuse(serde_json::json!({"content": "hi", "params": {"who": "Ann"}}), "params", "not_allowed").await;
            server
                .post(&format!("/api/v1/instructions/{prompt_id}/activate"))
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org_h.clone())
                .json(&serde_json::json!({"number": 1, "expected_version": prompt["version"]}))
                .await
                .assert_status_ok();
            refuse(serde_json::json!({"content": "", "prompt_id": prompt_id}), "params", "required:who").await;
            refuse(serde_json::json!({"content": "", "prompt_id": prompt_id, "params": {"who": [1]}}), "params", "invalid:who").await;
            assert!(
                seen.lock().expect("seen").is_empty(),
                "no LLM call on a refusal"
            );

            server
                .post(&format!("/api/v1/instructions/{skill_id}/activate"))
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org_h.clone())
                .json(&serde_json::json!({
                    "number": 1,
                    "expected_version": skill["version"]
                }))
                .await
                .assert_status_ok();

            // The client gives up mid-turn, then follows the turn by polling.
            let object = uuid::Uuid::new_v4();
            let send = server
                .post(&send_url)
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org_h.clone())
                .json(&serde_json::json!({
                    "content": "hi",
                    "skill_id": skill_id,
                    "page": {"object_id": object}
                }));
            // Dropped once the LLM is called: earlier, the server has not started the turn.
            let turn_started = async {
                while seen.lock().expect("seen").is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::select! {
                _ = async { send.await } => panic!("the request was meant to be dropped mid-turn"),
                () = turn_started => {}
            }

            let detail_url = format!("/api/v1/ai/conversations/{conv}");
            let mut followed = false;
            let mut ended = false;
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let detail = server
                    .get(&detail_url)
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org_h.clone())
                    .await
                    .json::<serde_json::Value>();
                match detail.get("pending") {
                    Some(p) => {
                        assert!(p["started_at"].is_string());
                        if p["tool_trace"][0]["name"] == "describe_ontology" {
                            followed = true;
                        }
                    }
                    None if followed => {
                        let last = detail["messages"]
                            .as_array()
                            .and_then(|m| m.last())
                            .cloned();
                        assert_eq!(last.expect("answer")["content"], "late answer");
                        ended = true;
                        break;
                    }
                    None => {}
                }
            }
            assert!(followed, "the pending turn never showed its tool call");
            assert!(ended, "the pending turn never ended with its answer");

            let system = system_of(&seen, 0);
            assert!(
                system.contains("SKILL \"my-day\""),
                "skill missing: {system}"
            );
            assert!(system.contains("List the overdue activities first."));
            assert!(system.contains(&format!("ontology object {object}")));
            assert!(
                system.contains("aggregate_objects"),
                "counting rule missing"
            );
        },
    )
    .await;
}
