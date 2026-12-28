//! `POST /api/v1/manifests/apply` (api.md D1355): a service account sends manifests, the
//! organisation decides who accepts them.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL).

mod common;

use axum_test::TestServer;
use pnex_backend::app::App;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use serde_json::{json, Value};
use serial_test::serial;

struct Env {
    s: TestServer,
    app: loco_rs::app::AppContext,
    alice: String,
    bob: String,
    org: i64,
    other: i64,
}

impl Env {
    async fn call(&self, token: &str, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.in_org(self.org, token, method, path, body).await
    }

    async fn in_org(
        &self,
        org: i64,
        token: &str,
        method: &str,
        path: &str,
        body: Value,
    ) -> (u16, Value) {
        let path = format!("/api/v1{path}");
        let req = match method {
            "GET" => self.s.get(&path),
            "DELETE" => self.s.delete(&path),
            "PUT" => self.s.put(&path).json(&body),
            _ => self.s.post(&path).json(&body),
        };
        let res = req
            .add_header("Authorization", format!("Bearer {token}"))
            .add_header("X-Org-Id", org.to_string())
            .await;
        let body = serde_json::from_slice(res.as_bytes()).unwrap_or(Value::Null);
        (res.status_code().as_u16(), body)
    }

    async fn ok(&self, token: &str, method: &str, path: &str, body: Value) -> Value {
        let (code, v) = self.call(token, method, path, body).await;
        assert!(code < 300, "{method} {path}: {code} {v}");
        v
    }

    /// A service account with a managed role: its id and its key.
    async fn account(&self, name: &str, role: &str) -> (String, String) {
        let path = "/iam/service-accounts";
        let sa = self
            .ok(&self.alice, "POST", path, json!({ "name": name }))
            .await;
        let id = sa["id"].as_str().unwrap().to_string();
        let expires = (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339();
        let keys = format!("{path}/{id}/keys");
        let key = self
            .ok(&self.alice, "POST", &keys, json!({ "expires_at": expires }))
            .await;
        let role = json!({ "service_account_id": id, "managed_role": role });
        self.ok(&self.alice, "POST", "/iam/assignments", role).await;
        (id, key["secret"].as_str().unwrap().to_string())
    }

    /// Adds a custom role that reads and writes secrets and connectors.
    async fn integrator(&self, sa: &str) {
        let role = json!({ "key": format!("int-{}", &sa[..8]), "name": "Integrator",
            "statements": [{ "effect": "allow", "permissions": ["secrets:*", "connectors:*"] }] });
        let role = self.ok(&self.alice, "POST", "/iam/roles", role).await;
        let to = json!({ "service_account_id": sa, "role_id": role["id"] });
        self.ok(&self.alice, "POST", "/iam/assignments", to).await;
    }

    async fn launch(&self, key: &str, document: &str) -> Value {
        self.ok(
            key,
            "POST",
            "/manifests/apply",
            json!({ "document": document }),
        )
        .await
    }

    async fn decide(&self, token: &str, launch: &Value, decision: &str) -> (u16, Value) {
        let path = format!(
            "/proposals/{}/decision",
            launch["proposal_id"].as_str().unwrap()
        );
        let body = json!({ "decision": decision, "seen": launch["digest"] });
        self.call(token, "POST", &path, body).await
    }

    async fn state(&self, launch: &Value) -> Value {
        let path = format!(
            "/manifests/launches/{}",
            launch["proposal_id"].as_str().unwrap()
        );
        self.ok(&self.alice, "GET", &path, Value::Null).await
    }

    async fn setting(&self, account: &str, body: Value) {
        let path = format!("/manifests/approvals/{account}");
        self.ok(&self.alice, "PUT", &path, body).await;
    }

    async fn names(&self, list: &str) -> Vec<String> {
        let v = self.ok(&self.alice, "GET", list, Value::Null).await;
        let rows = v["results"].as_array().unwrap().iter();
        rows.map(|r| r["name"].as_str().unwrap().to_string())
            .collect()
    }
}

async fn text(db: &DatabaseConnection, sql: &str) -> Option<String> {
    db.query_one_raw(Statement::from_string(
        DatabaseBackend::Postgres,
        sql.to_string(),
    ))
    .await
    .unwrap()
    .and_then(|r| r.try_get("", "v").unwrap())
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(Env) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    unsafe { std::env::set_var("PNEX_RATE_LIMIT", "off") };
    unsafe { std::env::set_var("PNEX_AI_ENABLED", "true") };
    // The fake model of a validator listens on a loopback port.
    unsafe { std::env::set_var("PNEX_EGRESS", "open") };
    let token =
        |id: &str, name: &str| common::valid_token(&base, id, name, &format!("{name}@example.com"));
    let alice = token("00000000-0000-0000-0000-00000000000a", "alice");
    let bob = token("00000000-0000-0000-0000-00000000000b", "bob");
    loco_rs::testing::request::request::<App, _, _>(move |s, ctx| async move {
        common::seed_catalogue(&ctx.db).await;
        let mut e = Env {
            s,
            app: ctx,
            alice,
            bob,
            org: 0,
            other: 0,
        };
        let info = e.ok(&e.alice, "GET", "/user-info", Value::Null).await;
        e.org = info["orgs"][0]["id"].as_i64().unwrap();
        let info = e.ok(&e.bob, "GET", "/user-info", Value::Null).await;
        e.other = info["orgs"][0]["id"].as_i64().unwrap();
        f(e).await;
    })
    .await;
}

const SECRET: &str = "apiVersion: pnex.io/v1
kind: Secret
metadata: { name: erp-password }
spec: { value: hunter2hunter2 }
";

fn connector(host: &str) -> String {
    format!(
        "apiVersion: pnex.io/v1
kind: Connector
metadata: {{ name: erp }}
spec:
  kind: postgres
  host: {host}
  port: 5432
  database: erp
  username: reader
  tls: false
  password: {{ secret: erp-password }}
"
    )
}

fn taxonomy(name: &str) -> String {
    format!(
        "apiVersion: pnex.io/v1\nkind: Taxonomy\nmetadata: {{ name: {name} }}\nspec: {{ description: Made by a machine }}\n"
    )
}

const TEAM: &str = "apiVersion: pnex.io/v1\nkind: Team\nmetadata: { name: nights }\nspec: {}\n";

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn without_a_setting_a_person_accepts_the_whole_launch_with_their_own_rights() {
    with_app(|e| async move {
        // A viewer writes nothing: only the person who accepts does.
        let (sa, key) = e.account("ci", "viewer").await;
        let files = format!("{SECRET}---\n{}", connector("localhost"));
        let (code, v) = e.call(&key, "POST", "/manifests/apply", json!({ "document": files })).await;
        assert_eq!((code, v["error"].as_str()), (403, Some("access-denied")), "{v}");
        let member = json!({ "service_account_id": sa, "managed_role": "member" });
        e.ok(&e.alice, "POST", "/iam/assignments", member).await;
        e.integrator(&sa).await;

        let l = e.launch(&key, &files).await;
        assert_eq!(l["state"], "waiting", "{l}");
        assert_eq!(l["changes"].as_array().unwrap().len(), 2, "{l}");
        assert!(!l.to_string().contains("hunter2"), "{l}");
        // The secret does not exist yet, and the rest of the connector is still shown.
        let lines = l["changes"][1]["lines"].to_string();
        assert!(lines.contains("localhost") && lines.contains("erp-password"), "{lines}");
        assert!(e.names("/secrets").await.is_empty());
        // The same files while they wait: the same request.
        assert_eq!(e.launch(&key, &files).await["proposal_id"], l["proposal_id"]);

        // Nobody reads the value, not even in the database.
        let id = l["proposal_id"].as_str().unwrap();
        let p = e.ok(&e.alice, "GET", &format!("/proposals/{id}"), Value::Null).await;
        assert_eq!((&p["kind"], &p["values"]["count"]), (&json!("manifest_apply"), &json!(2)), "{p}");
        let row = format!("SELECT (to_jsonb(l) || to_jsonb(p))::text AS v FROM manifest_launches l JOIN proposals p ON p.id = l.proposal_id WHERE p.id = '{id}'");
        let kept = text(&e.app.db, &row).await.unwrap();
        // "hunter2" as bytea prints in hex.
        assert!(!kept.contains("hunter2") && !kept.contains("68756e74657232"), "{kept}");

        // The account cannot accept its own launch, another org does not see it.
        assert_eq!(e.decide(&key, &l, "accept").await.0, 403);
        let there = format!("/manifests/launches/{id}");
        assert_eq!(e.in_org(e.other, &e.bob, "GET", &there, Value::Null).await.0, 404);
        assert_eq!(e.call(&e.bob, "GET", &there, Value::Null).await.0, 403);

        let (code, p) = e.decide(&e.alice, &l, "accept").await;
        assert_eq!((code, &p["status"]), (200, &json!("accepted")), "{p}");
        assert_eq!(e.names("/secrets").await, ["erp-password"]);
        assert_eq!(e.names("/connectors").await, ["erp"]);
        let l = e.state(&l).await;
        assert_eq!((&l["state"], l["result"].as_array().unwrap().len()), (&json!("applied"), 2), "{l}");
        let left = format!("SELECT count(ciphertext)::text AS v FROM manifest_launches WHERE proposal_id = '{id}'");
        assert_eq!(text(&e.app.db, &left).await.as_deref(), Some("0"), "erased with the decision");

        // The organisation of the file is that of the account, or nothing is filed.
        let (code, v) = e.call(&key, "POST", "/manifests/apply", json!({ "document": taxonomy("lines, org: elsewhere") })).await;
        assert_eq!((code, v["error"].as_str()), (422, Some("manifest-invalid")), "{v}");
        let info = e.ok(&e.alice, "GET", "/user-info", Value::Null).await;
        let own = format!("erp, org: {}", info["orgs"][0]["name"]);
        let named = connector("localhost").replace("name: erp }", &format!("name: {own} }}"));
        assert_eq!(e.launch(&key, &named).await["state"], "unchanged");

        // Already as written: nothing is filed.
        let same = e.launch(&key, &connector("localhost")).await;
        assert_eq!((&same["state"], &same["proposal_id"]), (&json!("unchanged"), &Value::Null), "{same}");

        // The organisation moved since: the differences are read again before the decision.
        let l = e.launch(&key, &connector("db.example.com")).await;
        let old = l.clone();
        let own = connector("other.example.com");
        let (sa2, key2) = e.account("ci2", "member").await;
        e.integrator(&sa2).await;
        let second = e.launch(&key2, &own).await;
        assert_eq!(e.decide(&e.alice, &second, "accept").await.0, 200);
        let (code, v) = e.decide(&e.alice, &l, "accept").await;
        assert_eq!((code, v["error"].as_str()), (409, Some("manifest-changed")), "{v}");
        let l = e.state(&l).await;
        assert!(l.to_string().contains("other.example.com"));
        // Someone else still has the old differences on screen.
        let (code, v) = e.decide(&e.alice, &old, "accept").await;
        assert_eq!((code, v["error"].as_str()), (409, Some("manifest-changed")), "{v}");
        assert_eq!(e.decide(&e.alice, &l, "accept").await.0, 200);

        // Refused: nothing written, nothing kept.
        let l = e.launch(&key, &taxonomy("defects")).await;
        assert_eq!(e.decide(&e.alice, &l, "reject").await.0, 200);
        assert_eq!(e.state(&l).await["state"], "refused");
        assert!(e.names("/taxonomies").await.is_empty());
        let kept = "SELECT count(ciphertext)::text AS v FROM manifest_launches";
        assert_eq!(text(&e.app.db, kept).await.as_deref(), Some("0"));

        // What no one can apply is refused at once; a person has their own way.
        for bad in ["kind: Nope", "a: [", "", &format!("{TEAM}---\n{TEAM}")] {
            let (code, v) = e.call(&key, "POST", "/manifests/apply", json!({ "document": bad })).await;
            assert_eq!((code, v["error"].as_str()), (422, Some("manifest-invalid")), "{bad}: {v}");
        }
        let (code, v) = e.call(&e.alice, "POST", "/manifests/apply", json!({ "document": TEAM })).await;
        assert_eq!((code, v["error"].as_str()), (403, Some("access-key-required")), "{v}");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn an_automatic_launch_keeps_to_the_roles_of_the_account_and_never_touches_access() {
    with_app(|e| async move {
        let (sa, key) = e.account("ci", "member").await;
        let path = format!("/manifests/approvals/{sa}");
        let (code, _) = e
            .call(&key, "PUT", &path, json!({ "automatic": true }))
            .await;
        assert_eq!(code, 403, "a machine does not choose who decides");
        e.setting(&sa, json!({ "automatic": true })).await;
        // Another org does not reach the setting of this account.
        let there = e.in_org(e.other, &e.bob, "GET", &path, Value::Null);
        assert_eq!(there.await.0, 404);
        let body = json!({ "automatic": false });
        assert_eq!(e.in_org(e.other, &e.bob, "PUT", &path, body).await.0, 404);
        // Each account has its own: another one still waits for a person.
        let (_, other) = e.account("other", "member").await;
        let l = e.launch(&other, &taxonomy("elsewhere")).await;
        assert_eq!(l["state"], "waiting", "{l}");
        assert_eq!(e.decide(&e.alice, &l, "reject").await.0, 200);

        let l = e.launch(&key, &taxonomy("defects")).await;
        assert_eq!(
            (&l["state"], &l["result"]),
            (&json!("applied"), &json!(["Taxonomy defects: created"])),
            "{l}"
        );
        let id = l["proposal_id"].as_str().unwrap();
        let p = e
            .ok(&e.alice, "GET", &format!("/proposals/{id}"), Value::Null)
            .await;
        assert_eq!(
            (&p["status"], &p["reason"]),
            (&json!("accepted"), &json!("automatic")),
            "{p}"
        );
        // The door is `apply`: the same write sent directly stays refused.
        let (code, v) = e
            .call(&key, "POST", "/taxonomies", json!({ "name": "x" }))
            .await;
        assert_eq!(
            (code, v["error"].as_str()),
            (403, Some("access-denied")),
            "{v}"
        );

        // Beyond its roles (an admin writes secrets), and for access: a person.
        let l = e.launch(&key, SECRET).await;
        assert_eq!(l["state"], "waiting", "{l}");
        let l = e
            .launch(&key, &format!("{TEAM}---\n{}", taxonomy("other")))
            .await;
        assert_eq!(
            (&l["state"], &l["changes"][0]["action"]),
            (&json!("waiting"), &json!("unknown")),
            "{l}"
        );
        assert_eq!(e.names("/taxonomies").await, ["defects"]);
        // With a role that writes them, this account writes secrets alone.
        e.integrator(&sa).await;
        let written = e.launch(&key, &SECRET.replace("erp", "crm")).await;
        assert_eq!(written["state"], "applied", "{written}");
        assert_eq!(e.names("/secrets").await, ["crm-password"]);
        // The account could not read the team: who decides does, then decides.
        assert_eq!(e.decide(&e.alice, &l, "accept").await.0, 409);
        let shown = e.state(&l).await;
        assert_eq!(shown["changes"][0]["action"], "create", "{shown}");
        let (code, v) = e.decide(&e.alice, &shown, "accept").await;
        assert_eq!(code, 200, "{v}");
        assert_eq!(e.names("/iam/teams").await, ["nights"]);

        // A route refuses halfway: the launch failed, and says so to the machine.
        let bad = taxonomy("broken").replace("Made by a machine", "[hunter3]");
        let l = e
            .launch(&key, &format!("{}---\n{bad}", taxonomy("before")))
            .await;
        assert_eq!(
            (&l["state"], &l["result"]),
            (&json!("failed"), &json!(["Taxonomy before: created"])),
            "{l}"
        );
        assert!(
            l["error"]
                .as_str()
                .unwrap()
                .starts_with("document 2: Taxonomy broken: HTTP 4"),
            "{l}"
        );
        assert!(!l["error"].to_string().contains("hunter3"), "{l}");

        // A revoked key applies nothing any more.
        let keys = "SELECT key_id::text AS v FROM manifest_launches LIMIT 1";
        assert!(text(&e.app.db, keys).await.is_some());
        e.app
            .db
            .execute_unprepared("UPDATE iam_access_keys SET revoked_at = now()")
            .await
            .unwrap();
        assert_eq!(
            e.call(
                &key,
                "POST",
                "/manifests/apply",
                json!({ "document": TEAM })
            )
            .await
            .0,
            401
        );
    })
    .await;
}

/// An Anthropic endpoint that gives `answers` in their order.
async fn fake_model(answers: Vec<&'static str>) -> String {
    let left = std::sync::Arc::new(std::sync::Mutex::new(answers.into_iter()));
    let app = axum::Router::new().fallback(move || {
        let left = left.clone();
        async move {
            let text = left.lock().unwrap().next().expect("an answer is left");
            axum::Json(
                json!({ "id": "m", "type": "message", "role": "assistant", "model": "m",
                "content": [{ "type": "text", "text": text }], "stop_reason": "end_turn",
                "usage": { "input_tokens": 1, "output_tokens": 1 } }),
            )
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_validator_decides_first_then_the_account_or_a_person_applies() {
    with_app(|e| async move {
        let model = fake_model(vec!["REJECT\nNo ticket.", "ACCEPT\nFine.", "ACCEPT\nFine."]).await;
        e.ok(&e.alice, "POST", "/ai/providers", json!({
            "name": "agents", "kind": "anthropic", "base_url": model, "model": "m",
            "api_key": { "value": "sk-test-key-value" }, "usages": ["agent"] })).await;
        let spec = json!({ "level": "internal", "timeout_secs": 120, "llm_calls_max": 5, "tools": [], "max_steps": 2 });
        let v = e.ok(&e.alice, "POST", "/agents", json!({ "name": "checker", "role": "viewer", "spec": spec })).await;
        let checker = json!({ "who": { "kind": "agent", "ref": v["id"] }, "count": 1 });
        let (sa, key) = e.account("ci", "member").await;
        e.setting(&sa, json!({ "routing": { "approval": [checker] } })).await;
        let read = |l: Value| {
            let e = &e;
            async move {
                let id = l["proposal_id"].as_str().unwrap().to_string();
                let sql = format!("SELECT r.job_id::text AS v FROM agent_runs r JOIN proposals p ON p.validation->>'run_id' = r.id::text WHERE p.id = '{id}'");
                let job = text(&e.app.db, &sql).await.expect("handed to the validator");
                let job = uuid::Uuid::parse_str(&job).unwrap();
                let claimed = pnex_backend::services::internal_agents::claim(&e.app.db, Some(job)).await.unwrap().unwrap();
                pnex_backend::services::internal_agents::run_job(&e.app, claimed).await;
                e.state(&l).await
            }
        };

        let l = e.launch(&key, &taxonomy("a")).await;
        assert_eq!(l["state"], "waiting", "{l}");
        assert_eq!(read(l).await["state"], "refused");
        let l = read(e.launch(&key, &taxonomy("a")).await).await;
        assert_eq!(l["state"], "applied", "{l}");
        assert_eq!(e.names("/taxonomies").await, ["a"]);

        // Access never rests on a validator alone.
        let l = e.launch(&key, TEAM).await;
        let p = e.ok(&e.alice, "GET", &format!("/proposals/{}", l["proposal_id"].as_str().unwrap()), Value::Null).await;
        assert!(p["approval"].as_array().is_none_or(Vec::is_empty), "{p}");

        // Nor does what the validator cannot read whole.
        let long = taxonomy("long").replace("Made by a machine", &"x ".repeat(40_000));
        let l = e.launch(&key, &long).await;
        let p = e.ok(&e.alice, "GET", &format!("/proposals/{}", l["proposal_id"].as_str().unwrap()), Value::Null).await;
        assert_eq!((&p["status"], &p["approval"][0]["who"]["kind"]), (&json!("proposed"), &json!("role")), "{p}");
        assert_eq!(e.decide(&e.alice, &l, "reject").await.0, 200);

        // A chain: the validator, then a person.
        let person = json!({ "who": { "kind": "role", "ref": "owner" }, "count": 1 });
        e.setting(&sa, json!({ "routing": { "approval": [checker, person] } })).await;
        let l = read(e.launch(&key, &taxonomy("b")).await).await;
        assert_eq!(l["state"], "waiting", "{l}");
        assert_eq!(e.decide(&e.alice, &l, "accept").await.0, 200);
        assert_eq!(e.names("/taxonomies").await.len(), 2);

        // Two people in order: what the first approved has changed, they approve again.
        let alice = e.ok(&e.alice, "GET", "/user-info", Value::Null).await["id"].clone();
        let one = json!({ "who": { "kind": "role", "ref": "owner" }, "count": 1 });
        e.setting(&sa, json!({ "routing": { "approval": [one, one] } })).await;
        let l = e.launch(&key, &taxonomy("c")).await;
        let id = l["proposal_id"].as_str().unwrap();
        e.app.db.execute_unprepared(&format!("INSERT INTO proposal_approvals (proposal_id, step, user_id) SELECT '{id}', 0, id FROM users WHERE id <> {alice} LIMIT 1")).await.unwrap();
        e.ok(&e.alice, "POST", "/taxonomies", json!({ "name": "c" })).await;
        assert_eq!(e.decide(&e.alice, &l, "accept").await.0, 409);
        let left = format!("SELECT count(*)::text AS v FROM proposal_approvals WHERE proposal_id = '{id}'");
        assert_eq!(text(&e.app.db, &left).await.as_deref(), Some("0"));
    })
    .await;
}

/// The assistant of `user` in a conversation: the person's credentials ride with it.
fn assistant<'a>(
    e: &'a Env,
    user: i64,
    token: Option<&str>,
) -> pnex_backend::services::ai::tools::ToolDeps<'a> {
    use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
    let headers = token.map(|t| {
        let mut h = axum::http::HeaderMap::new();
        h.insert("authorization", format!("Bearer {t}").parse().unwrap());
        h.insert("x-org-id", e.org.to_string().parse().unwrap());
        h
    });
    pnex_backend::services::ai::tools::ToolDeps {
        db: &e.app.db,
        org_id: e.org,
        grants: pnex_backend::services::iam::Grants::managed(&OrgMemberRole::Owner),
        prov: Default::default(),
        o2: None,
        config: Some(&e.app.config),
        app: Some(&e.app),
        actor: Some(pnex_backend::services::ontology::Actor {
            user_id: Some(user),
            role: OrgMemberRole::Owner,
            source_ref: format!("assistant:{user}"),
            ai: Default::default(),
            transitions: Default::default(),
            source_dates: false,
            performer: None,
        }),
        frozen_at: None,
        caller: None,
        scope: None,
        headers,
    }
}

/// « Describe your task » (business-automation.md D1583–D1586): the assistant files the
/// manifests as one request, a person accepts it with their own rights, and nothing is
/// written before.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn the_assistant_proposes_manifests_and_a_person_accepts_them() {
    use pnex_backend::services::ai::tools::execute;
    with_app(|e| async move {
        let alice: i64 = text(&e.app.db, "SELECT id::text AS v FROM users WHERE email = 'alice@example.com'")
            .await
            .unwrap()
            .parse()
            .unwrap();
        let deps = assistant(&e, alice, Some(&e.alice));

        // A secret, a type or access stay written by a person (D1585).
        for doc in [SECRET, &taxonomy("made-by-ai"), TEAM] {
            let args = json!({ "documents": doc, "reason": "x" });
            let err = execute(&deps, "propose_manifests", &args).await.unwrap_err();
            assert_eq!(err.code, Some("manifest-kind-refused"), "{doc}: {}", err.message);
        }
        // An agent run has no person behind it: it proposes nothing.
        let run = assistant(&e, alice, None);
        let args = json!({ "documents": "x", "reason": "x" });
        let err = execute(&run, "propose_manifests", &args).await.unwrap_err();
        assert_eq!(err.code, Some("access-denied"));

        let board = "apiVersion: pnex.io/v1\nkind: Dashboard\nmetadata: { name: on_call }\nspec: { name: On call }\n";
        let args = json!({ "documents": board, "reason": "Tickets go to on call",
            "missing": ["type ticket: install the pack support"] });
        let out = execute(&deps, "propose_manifests", &args).await.unwrap().value;
        assert_eq!(out["state"], "waiting", "{out}");
        let id = out["proposal_id"].as_str().unwrap().to_string();
        assert!(!e.names("/dashboards").await.contains(&"On call".to_string()));

        let p = e.ok(&e.alice, "GET", &format!("/proposals/{id}"), Value::Null).await;
        assert_eq!(p["origin"], format!("assistant:{alice}"));
        assert_eq!(p["evidence"]["missing"][0], "type ticket: install the pack support");
        // Never applied by a machine: no service account stands behind it (D1584).
        let router = e
            .app
            .shared_store
            .get::<pnex_backend::services::mcp::WeakAppRouter>()
            .and_then(|w| w.0.upgrade())
            .unwrap();
        let uuid = uuid::Uuid::parse_str(&id).unwrap();
        let auto = pnex_backend::services::manifest_launches::accept_as_account(
            &e.app, router, e.org, uuid, alice, None,
        )
        .await;
        assert!(auto.is_err());

        let launch = e.state(&json!({ "proposal_id": id })).await;
        let (code, v) = e.decide(&e.alice, &launch, "accept").await;
        assert_eq!(code, 200, "{v}");
        assert!(e.names("/dashboards").await.contains(&"On call".to_string()));

        let args = json!({ "kind": "Dashboard", "name": "on_call" });
        let read = execute(&deps, "get_manifest", &args).await.unwrap().value;
        assert!(read["document"].as_str().unwrap().contains("kind: Dashboard"), "{read}");
        let args = json!({ "kind": "Secret" });
        assert!(execute(&deps, "get_manifest", &args).await.is_err());
    })
    .await;
}
