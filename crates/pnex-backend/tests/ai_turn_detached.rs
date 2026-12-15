//! A client that goes away mid-turn (the assistant drawer closed) never drops the turn:
//! it ends, its answer is stored and the conversation lease is freed.
//!
//! Requires PostgreSQL (TEST_DATABASE_URL). The LLM is a local mock that answers late.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::routing::post;
use axum::{Json, Router};
use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::models::_entities::{ai_conversations, ai_messages};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serial_test::serial;
use tokio::net::TcpListener;
use tokio::sync::Notify;

/// A mock LLM that signals `called` on a request, then answers after `delay`.
async fn slow_llm(delay: Duration, called: Arc<Notify>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock llm");
    let addr = listener.local_addr().expect("addr mock llm");
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move || async move {
            called.notify_one();
            tokio::time::sleep(delay).await;
            Json(serde_json::json!({
                "choices": [{
                    "message": {"content": "late answer", "tool_calls": null},
                    "finish_reason": "stop"
                }]
            }))
        }),
    );
    tokio::spawn(async move { axum::serve(listener, app).await.expect("mock llm") });
    format!("http://{addr}/v1")
}

#[tokio::test]
#[serial]
async fn a_dropped_request_still_ends_and_stores_the_turn() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_AI_ENABLED", "true") };
    let called = Arc::new(Notify::new());
    let llm = slow_llm(Duration::from_millis(800), called.clone()).await;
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
                },
            )
            .await
            .expect("org provider");
            let created = server
                .post("/api/v1/ai/conversations")
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .json(&serde_json::json!({}))
                .await;
            let conv = uuid::Uuid::parse_str(
                created.json::<serde_json::Value>()["id"]
                    .as_str()
                    .expect("conversation id"),
            )
            .expect("uuid");

            // The client gives up while the LLM is still writing: the request is dropped.
            let send = server
                .post(&format!("/api/v1/ai/conversations/{conv}/messages"))
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .json(&serde_json::json!({ "content": "hi" }));
            // Dropped on the LLM call, not after a fixed delay: on a slow runner the turn
            // may not have started yet.
            tokio::select! {
                _ = async { send.await } => panic!("the request was meant to be dropped mid-turn"),
                () = called.notified() => {}
            }

            // The turn ends anyway: the answer is stored and the lease is freed.
            let mut stored = false;
            for _ in 0..50 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let row = ai_conversations::Entity::find_by_id(conv)
                    .one(&ctx.db)
                    .await
                    .expect("conversation")
                    .expect("conversation row");
                let answers = ai_messages::Entity::find()
                    .filter(ai_messages::Column::ConversationId.eq(conv))
                    .filter(ai_messages::Column::Content.eq("late answer"))
                    .all(&ctx.db)
                    .await
                    .expect("messages");
                if row.busy_until.is_none() && !answers.is_empty() {
                    stored = true;
                    break;
                }
            }
            assert!(
                stored,
                "the turn was not stored, or its lease is still held"
            );
        },
    )
    .await;
}
