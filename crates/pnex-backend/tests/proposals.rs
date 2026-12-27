//! Proposals (proposals.md D371–D374): one inbox, a decision written
//! through the shared services, a rejected fingerprint never proposed
//! again, a newer proposal of the same target superseding the older, a
//! stale update refused, viewers reading only (R2).
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::ontology::proposal_routing::{sweep, Swept};
use pnex_backend::services::ontology::proposals::propose;
use pnex_core::ontology::proposal::{Assignee, AssigneeKind, ProposalInput, ProposalKind, Routing};
use sea_orm::DatabaseConnection;
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{json, Value};
use serial_test::serial;

struct Env {
    alice: String,
    bob: String,
    db: DatabaseConnection,
    ring: pnex_backend::services::secrets::Keyring,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env) -> Fut,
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
            f(
                server,
                Env {
                    alice,
                    bob,
                    db: ctx.db.clone(),
                    ring: pnex_backend::services::secrets::Keyring::from_config(&ctx.config)
                        .unwrap(),
                },
            )
            .await;
        },
    )
    .await;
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

fn group_link(from: &str, to: &str, nature: &str) -> ProposalInput {
    ProposalInput {
        kind: Some(ProposalKind::LinkCreate),
        type_key: "subsidiary_of".into(),
        source_id: Some(from.into()),
        link_target_id: Some(to.into()),
        values: json!({"nature": nature, "source": "wikidata.org"})
            .as_object()
            .cloned()
            .unwrap(),
        evidence: json!({"url": "https://www.wikidata.org/wiki/Q1"}),
        origin: "import:test@1".into(),
        confidence: Some(60.0),
        ..Default::default()
    }
}

#[tokio::test]
#[serial]
async fn proposals_wait_for_a_human_decision() {
    with_app(|server, env| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let (st, _) = call(&server, "POST", "/api/v1/ontology/packs/prospecting_b2b/install", &env.alice, org, None).await;
        assert_eq!(st, 200);
        let mk = |title: &'static str| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                let (st, o) = call(server, "POST", "/api/v1/ontology/objects", &token, org,
                    Some(json!({"type_key": "organization", "title": title, "properties": {}}))).await;
                assert_eq!(st, 201, "{o}");
                o["id"].as_str().unwrap().to_string()
            }
        };
        let (sub, mother, other) = (mk("Filiale").await, mk("Mère").await, mk("Autre").await);

        // Proposed once: the same fingerprint is not proposed twice.
        let id = propose(&env.db, org, &group_link(&sub, &mother, "wikidata")).await.unwrap().expect("new");
        assert!(propose(&env.db, org, &group_link(&sub, &mother, "wikidata")).await.unwrap().is_none());
        let (st, l) = call(&server, "GET", "/api/v1/proposals", &env.alice, org, None).await;
        assert_eq!((st, l["count"].clone()), (200, json!(1)), "{l}");
        let titles: Vec<&str> = l["results"][0]["refs"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap()).collect();
        assert_eq!(titles.len(), 2);
        assert!(titles.contains(&"Mère"), "{l}");
        let (_, by_object) = call(&server, "GET", &format!("/api/v1/proposals?object_id={mother}"), &env.alice, org, None).await;
        assert_eq!(by_object["count"], 1);
        // By kind: a link proposal is not an update; an unknown kind is refused.
        let (_, by_kind) = call(&server, "GET", "/api/v1/proposals?kind=link_create,link_update", &env.alice, org, None).await;
        assert_eq!(by_kind["count"], 1, "{by_kind}");
        let (_, by_kind) = call(&server, "GET", "/api/v1/proposals?kind=object_update", &env.alice, org, None).await;
        assert_eq!(by_kind["count"], 0, "{by_kind}");
        let (st, _) = call(&server, "GET", "/api/v1/proposals?kind=nope", &env.alice, org, None).await;
        assert_eq!(st, 400);
        // Nothing written before the decision.
        let (_, links) = call(&server, "GET", &format!("/api/v1/ontology/objects/{sub}/links"), &env.alice, org, None).await;
        assert!(!links.to_string().contains("subsidiary_of"), "{links}");

        // A viewer reads, never decides (R2).
        let (st, _) = call(&server, "GET", "/api/v1/user-info", &env.bob, org, None).await;
        assert_eq!(st, 200);
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "viewer").await;
        let (st, _) = call(&server, "GET", "/api/v1/proposals", &env.bob, org, None).await;
        assert_eq!(st, 200);
        let decision = |d: &str| json!({"decision": d});
        let (st, _) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &env.bob, org, Some(decision("accept"))).await;
        assert_eq!(st, 403);

        // Accepted: written through the link service, provenance proposal:<id>.
        let (st, p) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &env.alice, org, Some(decision("accept"))).await;
        assert_eq!((st, p["status"].clone()), (200, json!("accepted")), "{p}");
        assert!(p["decided_by"].as_str().is_some_and(|n| !n.contains('@')), "{p}");
        let (_, links) = call(&server, "GET", &format!("/api/v1/ontology/objects/{sub}/links"), &env.alice, org, None).await;
        let rows = links.as_array().or(links["results"].as_array()).or(links["links"].as_array()).cloned().unwrap_or_default();
        let link = rows.iter().find(|l| l["link_type"] == "subsidiary_of").cloned().expect("written");
        assert_eq!(link["source_ref"], format!("proposal:{id}"));
        assert_eq!(link["attributes"]["nature"], "wikidata");
        // The same decision again is harmless; the other one is refused.
        let (st, _) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &env.alice, org, Some(decision("accept"))).await;
        assert_eq!(st, 200);
        let (st, e) = call(&server, "POST", &format!("/api/v1/proposals/{id}/decision"), &env.alice, org, Some(decision("reject"))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("proposal-decided")), "{e}");

        // Rejected: never proposed again; another value is a new proposal.
        let r = propose(&env.db, org, &group_link(&sub, &other, "wikidata")).await.unwrap().unwrap();
        let (st, p) = call(&server, "POST", &format!("/api/v1/proposals/{r}/decision"), &env.alice, org,
            Some(json!({"decision": "reject", "reason": "pas la bonne mère"}))).await;
        assert_eq!((st, p["reason"].clone()), (200, json!("pas la bonne mère")), "{p}");
        assert!(propose(&env.db, org, &group_link(&sub, &other, "wikidata")).await.unwrap().is_none());

        // A newer proposal of the same target supersedes the older one.
        let first = propose(&env.db, org, &group_link(&other, &mother, "wikidata")).await.unwrap().unwrap();
        let second = propose(&env.db, org, &group_link(&other, &mother, "manual_entry")).await.unwrap().unwrap();
        let (_, old) = call(&server, "GET", &format!("/api/v1/proposals/{first}"), &env.alice, org, None).await;
        assert_eq!(old["status"], "superseded");
        let (st, _) = call(&server, "POST", &format!("/api/v1/proposals/{first}/decision"), &env.alice, org, Some(decision("accept"))).await;
        assert_eq!(st, 409);
        // Accepted with a correction.
        let (st, p) = call(&server, "POST", &format!("/api/v1/proposals/{second}/decision"), &env.alice, org,
            Some(json!({"decision": "accept", "values": {"nature": "declared", "source": "manual entry"}}))).await;
        assert_eq!(st, 200, "{p}");
        let (_, links) = call(&server, "GET", &format!("/api/v1/ontology/objects/{other}/links"), &env.alice, org, None).await;
        assert!(links.to_string().contains("declared"), "{links}");

        // An update on an object that moved since it was read is refused.
        let (_, o) = call(&server, "GET", &format!("/api/v1/ontology/objects/{mother}"), &env.alice, org, None).await;
        let version = o["version"].as_i64().unwrap() as i32;
        let stale = ProposalInput {
            kind: Some(ProposalKind::ObjectUpdate),
            type_key: "organization".into(),
            target_id: Some(mother.clone()),
            values: json!({"country": "FR"}).as_object().cloned().unwrap(),
            base_version: Some(version),
            origin: "llm:test".into(),
            ..Default::default()
        };
        let u = propose(&env.db, org, &stale).await.unwrap().unwrap();
        let (st, _) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{mother}"), &env.alice, org,
            Some(json!({"type_key": "organization", "title": "Mère SA", "properties": {}, "expected_version": version}))).await;
        assert_eq!(st, 200);
        let (st, e) = call(&server, "POST", &format!("/api/v1/proposals/{u}/decision"), &env.alice, org, Some(decision("accept"))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-version-conflict")), "{e}");
        let (_, still) = call(&server, "GET", &format!("/api/v1/proposals/{u}"), &env.alice, org, None).await;
        assert_eq!(still["status"], "proposed", "a refused acceptance changes nothing");
    })
    .await;
}

/// D843: a proposed new object may come with its link, both written on
/// acceptance, nothing before.
#[tokio::test]
#[serial]
async fn a_created_object_comes_with_its_link() {
    with_app(|server, env| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/prospecting_b2b/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200);
        let (_, mother) = call(
            &server,
            "POST",
            "/api/v1/ontology/objects",
            &env.alice,
            org,
            Some(json!({"type_key": "organization", "title": "Mother", "properties": {}})),
        )
        .await;
        let mother = mother["id"].as_str().unwrap().to_string();
        let input = ProposalInput {
            kind: Some(ProposalKind::ObjectCreate),
            type_key: "organization".into(),
            title: Some("New subsidiary".into()),
            link_type: Some("subsidiary_of".into()),
            link_target_id: Some(mother.clone()),
            evidence: json!({"quote": "our new subsidiary"}),
            origin: "test:create".into(),
            ..Default::default()
        };
        let id = propose(&env.db, org, &input).await.unwrap().expect("new");
        let (_, p) = call(
            &server,
            "GET",
            &format!("/api/v1/proposals/{id}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert!(
            p.to_string().contains("Mother"),
            "the link target is shown: {p}"
        );
        let (_, before) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{mother}/links"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(before["count"], 0, "nothing written before the decision");
        let (st, p) = call(
            &server,
            "POST",
            &format!("/api/v1/proposals/{id}/decision"),
            &env.alice,
            org,
            Some(json!({"decision": "accept"})),
        )
        .await;
        assert_eq!(st, 200, "{p}");
        let created = p["applied"].as_str().unwrap();
        let (_, links) = call(
            &server,
            "GET",
            &format!("/api/v1/ontology/objects/{created}/links"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(links["count"], 1, "{links}");
        assert_eq!(links["results"][0]["link_type"], "subsidiary_of");
        assert_eq!(links["results"][0]["target"]["id"], mother.as_str());
        // A link type without its target is refused at once.
        let bad = ProposalInput {
            link_target_id: None,
            title: Some("Other".into()),
            ..input
        };
        assert!(propose(&env.db, org, &bad).await.is_err());
    })
    .await;
}

async fn sql(db: &DatabaseConnection, q: &str) {
    db.execute_raw(Statement::from_string(DbBackend::Postgres, q))
        .await
        .unwrap();
}

#[tokio::test]
#[serial]
async fn a_routed_proposal_reaches_its_assignee_escalates_and_expires() {
    with_app(|server, env| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/prospecting_b2b/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200);
        let mk = |title: &'static str| {
            let (server, token) = (&server, env.alice.clone());
            async move {
                let (st, o) = call(
                    server,
                    "POST",
                    "/api/v1/ontology/objects",
                    &token,
                    org,
                    Some(json!({"type_key": "organization", "title": title, "properties": {}})),
                )
                .await;
                assert_eq!(st, 201, "{o}");
                o["id"].as_str().unwrap().to_string()
            }
        };
        let (a, b, c) = (mk("A").await, mk("B").await, mk("C").await);
        let (st, team) = call(
            &server,
            "POST",
            "/api/v1/iam/teams",
            &env.alice,
            org,
            Some(json!({"name": "Planners"})),
        )
        .await;
        assert_eq!(st, 201, "{team}");
        let team_id = team["id"].as_str().unwrap().to_string();
        let alice: i64 = env
            .db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT id FROM users WHERE email = 'alice@example.com'",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "id")
            .unwrap();
        sql(
            &env.db,
            &format!(
                "INSERT INTO iam_team_members (team_id, user_id) VALUES ('{team_id}', {alice})"
            ),
        )
        .await;
        let to = |kind: AssigneeKind, r: &str| Assignee {
            kind,
            reference: r.into(),
        };

        // To a team, reminded in half an hour, due in an hour, then to the owners.
        let routed = ProposalInput {
            routing: Routing {
                assignee: Some(to(AssigneeKind::Team, &team_id)),
                due_in_s: Some(3_600),
                remind_in_s: Some(1_800),
                expires_in_s: Some(7_200),
                escalate_to: Some(to(AssigneeKind::Role, "owner")),
                ..Default::default()
            },
            ..group_link(&a, &b, "wikidata")
        };
        let id = propose(&env.db, org, &routed).await.unwrap().expect("new");
        let (_, p) = call(
            &server,
            "GET",
            &format!("/api/v1/proposals/{id}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(
            p["assignee"],
            json!({"kind": "team", "ref": team_id, "name": "Planners"}),
            "{p}"
        );
        assert!(
            p["due_at"].is_string() && p["expires_at"].is_string(),
            "{p}"
        );
        let count = |q: &'static str| {
            let server = &server;
            let token = env.alice.clone();
            async move {
                call(
                    server,
                    "GET",
                    &format!("/api/v1/proposals?assigned={q}"),
                    &token,
                    org,
                    None,
                )
                .await
                .1["count"]
                    .clone()
            }
        };
        assert_eq!(count("me").await, 0);
        assert_eq!(count("my_teams").await, 1);
        // Alice, in the team, has it in her bell.
        let kinds = || {
            let server = &server;
            let token = env.alice.clone();
            async move {
                let (_, l) = call(server, "GET", "/api/v1/notices", &token, org, None).await;
                l["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| n["kind"].as_str().unwrap().to_string())
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(kinds().await, ["proposal_request"]);
        let (st, _) = call(
            &server,
            "GET",
            "/api/v1/proposals?assigned=them",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 400);

        // An unknown team, an escalation without a due date: refused.
        let bad = ProposalInput {
            routing: Routing {
                assignee: Some(to(
                    AssigneeKind::Team,
                    "00000000-0000-0000-0000-000000000000",
                )),
                ..Default::default()
            },
            ..group_link(&a, &c, "wikidata")
        };
        assert!(propose(&env.db, org, &bad).await.is_err());
        let bad = ProposalInput {
            routing: Routing {
                escalate_to: Some(to(AssigneeKind::Role, "admin")),
                ..Default::default()
            },
            ..group_link(&a, &c, "wikidata")
        };
        assert!(propose(&env.db, org, &bad).await.is_err());

        // Handed to alice herself: "me" sees it; a viewer may not hand it over (R2).
        let (st, p) = call(
            &server,
            "PATCH",
            &format!("/api/v1/proposals/{id}/routing"),
            &env.alice,
            org,
            Some(json!({"assignee": {"kind": "user", "ref": alice.to_string()}})),
        )
        .await;
        assert_eq!(
            (st, p["assignee"]["kind"].clone()),
            (200, json!("user")),
            "{p}"
        );
        assert_eq!(count("me").await, 1);
        let (st, _) = call(&server, "GET", "/api/v1/user-info", &env.bob, org, None).await;
        assert_eq!(st, 200);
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
            "PATCH",
            &format!("/api/v1/proposals/{id}/routing"),
            &env.bob,
            org,
            Some(json!({"assignee": {"kind": "role", "ref": "admin"}})),
        )
        .await;
        assert_eq!(st, 403);
        let (st, e) = call(
            &server,
            "PATCH",
            &format!("/api/v1/proposals/{id}/routing"),
            &env.alice,
            org,
            Some(json!({"assignee": {"kind": "role", "ref": "no_such_role"}})),
        )
        .await;
        assert_eq!(st, 400, "{e}");

        // Reminder time: one reminder, once.
        sql(
            &env.db,
            &format!(
                "UPDATE proposals SET remind_at = now() - interval '1 minute' WHERE id = '{id}'"
            ),
        )
        .await;
        assert_eq!(
            sweep(&env.db).await.unwrap(),
            Swept {
                reminded: 1,
                ..Default::default()
            }
        );
        assert_eq!(sweep(&env.db).await.unwrap(), Swept::default());

        // Past due: to the owners, once.
        sql(
            &env.db,
            &format!("UPDATE proposals SET due_at = now() - interval '1 minute' WHERE id = '{id}'"),
        )
        .await;
        assert_eq!(
            sweep(&env.db).await.unwrap(),
            Swept {
                escalated: 1,
                ..Default::default()
            }
        );
        assert_eq!(sweep(&env.db).await.unwrap(), Swept::default());
        let (_, p) = call(
            &server,
            "GET",
            &format!("/api/v1/proposals/{id}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(
            (p["assignee"]["ref"].clone(), p["escalated"].clone()),
            (json!("owner"), json!(true)),
            "{p}"
        );

        // Past expiry: expired, handed over no more, and the same values may come again.
        sql(
            &env.db,
            &format!(
                "UPDATE proposals SET expires_at = now() - interval '1 minute' WHERE id = '{id}'"
            ),
        )
        .await;
        assert_eq!(sweep(&env.db).await.unwrap().expired, 1);
        let (_, p) = call(
            &server,
            "GET",
            &format!("/api/v1/proposals/{id}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(p["status"], "expired");
        let (st, e) = call(
            &server,
            "PATCH",
            &format!("/api/v1/proposals/{id}/routing"),
            &env.alice,
            org,
            Some(json!({"due_at": "2030-01-01T00:00:00Z"})),
        )
        .await;
        assert_eq!(
            (st, e["error"].as_str()),
            (409, Some("proposal-decided")),
            "{e}"
        );
        let (_, l) = call(
            &server,
            "GET",
            "/api/v1/proposals?status=expired",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(l["count"], 1);
        // Alice was told at each step, newest first: her reassignment to herself too.
        assert_eq!(
            kinds().await,
            [
                "proposal_expired",
                "proposal_escalated",
                "proposal_reminder",
                "proposal_request",
                "proposal_request"
            ]
        );
        assert!(
            propose(&env.db, org, &routed).await.unwrap().is_some(),
            "an expired fingerprint is free again"
        );
    })
    .await;
}

#[tokio::test]
#[serial]
async fn notices_reach_members_only_and_stay_private() {
    with_app(|server, env| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let id_of = |email: &'static str| {
            let db = env.db.clone();
            async move {
                db.query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    format!("SELECT id FROM users WHERE email = '{email}'"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "id")
                .unwrap()
            }
        };
        let (st, _) = call(&server, "GET", "/api/v1/user-info", &env.bob, org, None).await;
        assert_eq!(st, 200);
        let (alice, bob) = (
            id_of("alice@example.com").await,
            id_of("bob@example.com").await,
        );
        let args = json!({"title": "Pump P-1"}).as_object().unwrap().clone();
        // Bob is not a member yet: only alice is told.
        let told = pnex_backend::services::notices::notify(
            &env.db,
            org,
            &[alice, bob],
            "proposal_request",
            &args,
            Some("/proposals"),
            None,
        )
        .await
        .unwrap();
        assert_eq!(told, vec![alice]);
        pnex_backend::services::notices::notify(
            &env.db,
            org,
            &[alice],
            "proposal_expired",
            &args,
            None,
            None,
        )
        .await
        .unwrap();
        let (st, l) = call(
            &server,
            "GET",
            "/api/v1/notices?unread=true",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!((st, l["count"].clone()), (200, json!(2)), "{l}");
        assert_eq!(l["results"][0]["kind"], "proposal_expired");
        assert_eq!(l["results"][1]["args"]["title"], "Pump P-1");

        // Bob joins: he sees none of alice's, and may not mark them read.
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "viewer",
        )
        .await;
        let (_, l) = call(&server, "GET", "/api/v1/notices", &env.bob, org, None).await;
        assert_eq!(l["count"], 0);
        let first = call(&server, "GET", "/api/v1/notices", &env.alice, org, None)
            .await
            .1["results"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let (st, _) = call(
            &server,
            "POST",
            &format!("/api/v1/notices/{first}/read"),
            &env.bob,
            org,
            None,
        )
        .await;
        assert_eq!(st, 204);
        let (_, l) = call(
            &server,
            "GET",
            "/api/v1/notices?unread=true",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(l["count"], 2, "bob's read changes nothing of alice's");

        // Alice reads one, then all.
        let (st, _) = call(
            &server,
            "POST",
            &format!("/api/v1/notices/{first}/read"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 204);
        let (_, l) = call(
            &server,
            "GET",
            "/api/v1/notices?unread=true",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(l["count"], 1);
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/notices/read",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 204);
        let (_, l) = call(&server, "GET", "/api/v1/notices", &env.alice, org, None).await;
        assert_eq!(l["count"], 2);
        assert!(l["results"][0]["read_at"].is_string() && l["results"][1]["read_at"].is_string());
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/notices/not-a-uuid/read",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 400);

        // The purge drops only what is older than the kept days.
        sql(
            &env.db,
            &format!("UPDATE user_notices SET created_at = now() - interval '100 days' WHERE id = '{first}'"),
        )
        .await;
        pnex_backend::services::notices::purge(&env.db).await.unwrap();
        let (_, l) = call(&server, "GET", "/api/v1/notices", &env.alice, org, None).await;
        assert_eq!(l["count"], 1, "{l}");
    })
    .await;
}

/// A minimal SMTP server: answers every command and keeps `(recipients, data)` of each
/// message.
async fn fake_smtp() -> (
    u16,
    std::sync::Arc<tokio::sync::Mutex<Vec<(String, String)>>>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let keep = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = listener.accept().await else {
                return;
            };
            let keep = keep.clone();
            tokio::spawn(async move {
                let (r, mut w) = sock.into_split();
                let mut lines = BufReader::new(r).lines();
                let _ = w.write_all(b"220 test\r\n").await;
                let (mut rcpt, mut data, mut in_data) = (String::new(), String::new(), false);
                while let Ok(Some(line)) = lines.next_line().await {
                    if in_data {
                        if line == "." {
                            in_data = false;
                            keep.lock().await.push((rcpt.clone(), data.clone()));
                            let _ = w.write_all(b"250 queued\r\n").await;
                        } else {
                            data.push_str(&line);
                            data.push('\n');
                        }
                        continue;
                    }
                    let up = line.to_ascii_uppercase();
                    let reply: &[u8] = if up.starts_with("DATA") {
                        in_data = true;
                        b"354 go\r\n"
                    } else if up.starts_with("QUIT") {
                        let _ = w.write_all(b"221 bye\r\n").await;
                        return;
                    } else {
                        if up.starts_with("RCPT") {
                            rcpt.push_str(&line);
                        }
                        b"250 ok\r\n"
                    };
                    let _ = w.write_all(reply).await;
                }
            });
        }
    });
    (port, seen)
}

/// D1063: a notice leaves by the org's e-mail channel to the member, in their language,
/// with the org's text when it has one, and by the team's shared channel; a member may
/// turn their e-mail off; the proposal lists who was told.
#[tokio::test]
#[serial]
async fn notices_leave_by_email_and_by_the_team_channel() {
    with_app(|server, env| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/prospecting_b2b/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200);
        let mut ids = Vec::new();
        for title in ["A", "B"] {
            let (st, o) = call(
                &server,
                "POST",
                "/api/v1/ontology/objects",
                &env.alice,
                org,
                Some(json!({"type_key": "organization", "title": title, "properties": {}})),
            )
            .await;
            assert_eq!(st, 201, "{o}");
            ids.push(o["id"].as_str().unwrap().to_string());
        }
        let (port, seen) = fake_smtp().await;
        let (st, ch) = call(
            &server,
            "POST",
            "/api/v1/notify/channels",
            &env.alice,
            org,
            Some(
                json!({"kind": "smtp", "name": "mail", "enabled": true, "config": {
                    "host": "127.0.0.1", "port": port, "tls": "none",
                    "from": "pnex@example.com", "to": "team@example.com"
                }}),
            ),
        )
        .await;
        assert_eq!(st, 201, "{ch}");
        let channel = ch["id"].as_str().unwrap().to_string();
        // Only an smtp channel of the org is accepted.
        let (st, _) = call(
            &server,
            "PUT",
            "/api/v1/notify/notice-settings",
            &env.alice,
            org,
            Some(json!({"channel_id": uuid::Uuid::new_v4()})),
        )
        .await;
        assert_eq!(st, 400);
        let (st, _) = call(
            &server,
            "PUT",
            "/api/v1/notify/notice-settings",
            &env.alice,
            org,
            Some(json!({"channel_id": channel})),
        )
        .await;
        assert_eq!(st, 200);
        let (st, team) = call(
            &server,
            "POST",
            "/api/v1/iam/teams",
            &env.alice,
            org,
            Some(json!({"name": "Planners"})),
        )
        .await;
        assert_eq!(st, 201);
        let team_id = team["id"].as_str().unwrap().to_string();
        let (st, t) = call(
            &server,
            "PATCH",
            &format!("/api/v1/iam/teams/{team_id}"),
            &env.alice,
            org,
            Some(json!({"channel_id": channel})),
        )
        .await;
        assert_eq!(
            (st, t["channel_id"].as_str()),
            (200, Some(channel.as_str())),
            "{t}"
        );
        let alice: i64 = env
            .db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT id FROM users WHERE email = 'alice@example.com'",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "id")
            .unwrap();
        sql(
            &env.db,
            &format!(
                "INSERT INTO iam_team_members (team_id, user_id) VALUES ('{team_id}', {alice})"
            ),
        )
        .await;
        let (st, _) = call(
            &server,
            "PATCH",
            "/api/v1/profile",
            &env.alice,
            org,
            Some(json!({"language": "fr"})),
        )
        .await;
        assert_eq!(st, 200);
        // The org's text, used in every language; a broken one is refused.
        let (st, e) = call(
            &server,
            "PUT",
            "/api/v1/notify/notice-templates/proposal_request",
            &env.alice,
            org,
            Some(json!({"subject": "Own {{ title", "body": "b"})),
        )
        .await;
        assert_eq!(
            (st, e["error"].as_str()),
            (400, Some("notify-template-render")),
            "{e}"
        );
        let (st, _) = call(
            &server,
            "PUT",
            "/api/v1/notify/notice-templates/proposal_request",
            &env.alice,
            org,
            Some(json!({"subject": "Own {{ title }}", "body": "In {{ org }}"})),
        )
        .await;
        assert_eq!(st, 200);
        let (_, list) = call(
            &server,
            "GET",
            "/api/v1/notify/notice-templates?lang=fr",
            &env.alice,
            org,
            None,
        )
        .await;
        let rows = list["results"].as_array().unwrap();
        assert_eq!(rows.len(), 5, "{list}");
        let request = rows
            .iter()
            .find(|r| r["purpose"] == "proposal_request")
            .unwrap();
        assert_eq!(request["overridden"], true);
        let reminder = rows
            .iter()
            .find(|r| r["purpose"] == "proposal_reminder")
            .unwrap();
        assert!(
            reminder["subject"].as_str().unwrap().contains("Relance"),
            "{reminder}"
        );
        // Flow templates do not list them.
        let (_, flow_tpls) = call(
            &server,
            "GET",
            "/api/v1/notify/templates",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(flow_tpls["count"], 0, "{flow_tpls}");

        let routed = ProposalInput {
            title: Some("Pump P-9".into()),
            routing: Routing {
                assignee: Some(Assignee {
                    kind: AssigneeKind::Team,
                    reference: team_id.clone(),
                }),
                ..Default::default()
            },
            ..group_link(&ids[0], &ids[1], "wikidata")
        };
        let id = propose(&env.db, org, &routed).await.unwrap().expect("new");
        let tried = pnex_backend::services::notice_sends::sweep(&env.db, &env.ring)
            .await
            .unwrap();
        assert_eq!(tried, 2);
        assert_eq!(
            pnex_backend::services::notice_sends::sweep(&env.db, &env.ring)
                .await
                .unwrap(),
            0,
            "a sent row is never claimed again"
        );
        let mails = seen.lock().await.clone();
        assert_eq!(mails.len(), 2, "{mails:?}");
        let to_alice = mails
            .iter()
            .find(|(r, _)| r.contains("alice@example.com"))
            .unwrap();
        assert!(
            to_alice.1.contains("Subject: Own Pump P-9"),
            "{}",
            to_alice.1
        );
        assert!(
            mails.iter().any(|(r, _)| r.contains("team@example.com")),
            "{mails:?}"
        );

        // Back to the default, in French; alice turns her e-mail off: only the bell.
        let st = server
            .delete("/api/v1/notify/notice-templates/proposal_request")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .add_header("X-Org-Id", org.to_string())
            .await
            .status_code();
        assert_eq!(st, 204);
        let (st, _) = call(
            &server,
            "PATCH",
            &format!("/api/v1/proposals/{id}/routing"),
            &env.alice,
            org,
            Some(json!({"assignee": {"kind": "user", "ref": alice.to_string()}})),
        )
        .await;
        assert_eq!(st, 200);
        pnex_backend::services::notice_sends::sweep(&env.db, &env.ring)
            .await
            .unwrap();
        let mails = seen.lock().await.clone();
        assert_eq!(mails.len(), 3);
        assert!(
            mails[2].1.contains("Une proposition attend votre d"),
            "{}",
            mails[2].1
        );
        let (st, _) = call(
            &server,
            "PATCH",
            "/api/v1/profile",
            &env.alice,
            org,
            Some(json!({"notice_email": false})),
        )
        .await;
        assert_eq!(st, 200);
        let (st, _) = call(
            &server,
            "PATCH",
            &format!("/api/v1/proposals/{id}/routing"),
            &env.alice,
            org,
            Some(json!({"assignee": {"kind": "user", "ref": alice.to_string()}})),
        )
        .await;
        assert_eq!(st, 200);
        assert_eq!(
            pnex_backend::services::notice_sends::sweep(&env.db, &env.ring)
                .await
                .unwrap(),
            0
        );

        let (st, log) = call(
            &server,
            "GET",
            &format!("/api/v1/proposals/{id}/notices"),
            &env.bob,
            org,
            None,
        )
        .await;
        assert!(st == 403 || st == 404, "bob is not a member: {st} {log}");
        let (st, log) = call(
            &server,
            "GET",
            &format!("/api/v1/proposals/{id}/notices"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200, "{log}");
        let rows = log["results"].as_array().unwrap();
        let count = |via: &str| rows.iter().filter(|r| r["via"] == via).count();
        assert_eq!(
            (count("app"), count("email"), count("team")),
            (3, 2, 1),
            "{log}"
        );
        assert!(
            rows.iter()
                .filter(|r| r["via"] != "app")
                .all(|r| r["state"] == "sent"),
            "{log}"
        );
        assert!(!log.to_string().contains("team@example.com"));
    })
    .await;
}

#[tokio::test]
#[serial]
async fn approval_steps_need_each_approver_in_order() {
    use pnex_core::ontology::proposal::ApprovalStep;
    with_app(|server, env| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let (st, _) = call(
            &server,
            "POST",
            "/api/v1/ontology/packs/prospecting_b2b/install",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(st, 200);
        let (st, _) = call(&server, "GET", "/api/v1/user-info", &env.bob, org, None).await;
        assert_eq!(st, 200);
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        let user_id = |email: &'static str| {
            let db = env.db.clone();
            async move {
                db.query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    format!("SELECT id FROM users WHERE email = '{email}'"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<i64>("", "id")
                .unwrap()
            }
        };
        let (alice, bob) = (
            user_id("alice@example.com").await,
            user_id("bob@example.com").await,
        );
        let mut ids = Vec::new();
        for t in ["A", "B", "C"] {
            let (st, o) = call(
                &server,
                "POST",
                "/api/v1/ontology/objects",
                &env.alice,
                org,
                Some(json!({"type_key": "organization", "title": t, "properties": {}})),
            )
            .await;
            assert_eq!(st, 201, "{o}");
            ids.push(o["id"].as_str().unwrap().to_string());
        }
        let step = |kind, r: String, count| ApprovalStep {
            who: Assignee { kind, reference: r },
            count,
        };
        let with = |approval: Vec<ApprovalStep>, to: &str| ProposalInput {
            routing: Routing {
                approval,
                ..Default::default()
            },
            ..group_link(&ids[0], to, "wikidata")
        };
        let decide = |id: uuid::Uuid, token: String, decision: &'static str| {
            let server = &server;
            async move {
                call(
                    server,
                    "POST",
                    &format!("/api/v1/proposals/{id}/decision"),
                    &token,
                    org,
                    Some(json!({"decision": decision, "reason": "checked"})),
                )
                .await
            }
        };

        // Alice, then Bob: in this order.
        let ordered = with(
            vec![
                step(AssigneeKind::User, alice.to_string(), 1),
                step(AssigneeKind::User, bob.to_string(), 1),
            ],
            &ids[1],
        );
        let id = propose(&env.db, org, &ordered).await.unwrap().expect("new");
        let (st, e) = decide(id, env.bob.clone(), "accept").await;
        assert_eq!(
            (st, e["error"].as_str()),
            (403, Some("proposal-not-approver")),
            "{e}"
        );
        let (st, p) = decide(id, env.alice.clone(), "accept").await;
        assert_eq!((st, p["status"].as_str()), (200, Some("proposed")), "{p}");
        assert_eq!(p["approvals"].as_array().map(Vec::len), Some(1), "{p}");
        assert_eq!(p["approvals"][0]["by"], "Alice Martin", "{p}");
        assert_eq!(p["assignee"]["ref"], bob.to_string(), "{p}");
        let (st, _) = decide(id, env.alice.clone(), "accept").await;
        assert_eq!(st, 403);
        let (st, p) = decide(id, env.bob.clone(), "accept").await;
        assert_eq!((st, p["status"].as_str()), (200, Some("accepted")), "{p}");
        assert_eq!(p["approvals"].as_array().map(Vec::len), Some(2), "{p}");
        assert_eq!(p["approval"][1]["who"]["name"], "Bob Dupont", "{p}");

        // Two owners asked, one approved: still open; one rejection by an approver rejects.
        let two = with(vec![step(AssigneeKind::Role, "owner".into(), 2)], &ids[2]);
        let id = propose(&env.db, org, &two).await.unwrap().expect("new");
        let (st, p) = decide(id, env.alice.clone(), "accept").await;
        assert_eq!((st, p["status"].as_str()), (200, Some("proposed")), "{p}");
        let (st, _) = decide(id, env.alice.clone(), "accept").await;
        assert_eq!(st, 403);
        let (st, _) = decide(id, env.bob.clone(), "reject").await;
        assert_eq!(st, 403, "bob is no owner");
        let (st, p) = decide(id, env.alice.clone(), "reject").await;
        assert_eq!((st, p["status"].as_str()), (200, Some("rejected")), "{p}");

        // An agent approves tool calls only.
        let agent = with(
            vec![step(
                AssigneeKind::Agent,
                uuid::Uuid::new_v4().to_string(),
                1,
            )],
            &ids[2],
        );
        assert!(propose(&env.db, org, &agent).await.is_err());
    })
    .await;
}

/// proposals.md D1062, D1065: an enum follows its declared transitions; one asking for
/// approvals becomes a proposal whose acceptance makes it; each change is traced.
#[tokio::test]
#[serial]
async fn declared_transitions_guard_a_status_and_are_traced() {
    with_app(|server, env| async move {
        let org = server
            .get("/api/v1/user-info")
            .add_header("Authorization", format!("Bearer {}", env.alice))
            .await
            .json::<Value>()["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let (st, _) = call(&server, "GET", "/api/v1/user-info", &env.bob, org, None).await;
        assert_eq!(st, 200);
        common::join_org(&server, &env.alice, &env.bob, org, "bob@example.com", "member").await;
        let (st, t) = call(
            &server,
            "POST",
            "/api/v1/ontology/types",
            &env.alice,
            org,
            Some(json!({"def": {
                "key": "work_order", "name": "Work order",
                "properties": [
                    {"key": "technician", "name": "Technician", "kind": "text"},
                    {"key": "status", "name": "Status", "kind": "enum",
                     "values": ["requested", "in_progress", "done", "cancelled"],
                     "transitions": [
                        {"to": "requested"},
                        {"from": "requested", "to": "in_progress", "role": "member", "requires": ["technician"]},
                        {"from": "requested", "to": "cancelled", "role": "admin"},
                        {"from": "in_progress", "to": "done",
                         "approval": [{"who": {"kind": "role", "ref": "owner"}, "count": 1}]}
                     ]}
                ]
            }})),
        )
        .await;
        assert_eq!(st, 201, "{t}");
        let object = |status: &str, technician: Option<&str>, version: Option<i64>| {
            let mut props = json!({"status": status});
            if let Some(t) = technician {
                props["technician"] = json!(t);
            }
            json!({"type_key": "work_order", "title": "Pump P-12", "properties": props,
                   "expected_version": version})
        };
        let (st, e) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(object("done", None, None))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-transition-refused")), "{e}");
        let (st, o) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(object("requested", None, None))).await;
        assert_eq!(st, 201, "{o}");
        let id = o["id"].as_str().unwrap().to_string();
        let put = |token: String, body: Value| {
            let (server, id) = (&server, id.clone());
            async move { call(server, "PUT", &format!("/api/v1/ontology/objects/{id}"), &token, org, Some(body)).await }
        };
        let (st, e) = put(env.alice.clone(), object("done", None, Some(1))).await;
        assert_eq!((st, e["error"].as_str()), (409, Some("ontology-transition-refused")), "{e}");
        assert_eq!(e["errors"]["args"]["from"], "requested", "{e}");
        let (st, e) = put(env.bob.clone(), object("cancelled", None, Some(1))).await;
        assert_eq!((st, e["error"].as_str()), (403, Some("ontology-transition-forbidden")), "{e}");
        let (st, e) = put(env.alice.clone(), object("in_progress", None, Some(1))).await;
        assert_eq!((st, e["errors"]["fields"]["technician"].as_str()), (400, Some("required")), "{e}");
        let (st, o) = put(env.bob.clone(), object("in_progress", Some("Bob"), Some(1))).await;
        assert_eq!((st, o["properties"]["status"].as_str()), (200, Some("in_progress")), "{o}");

        // Done needs an owner's approval: nothing is written, a proposal waits.
        let (st, filed) = put(env.bob.clone(), object("done", Some("Bob"), Some(2))).await;
        assert_eq!(st, 202, "{filed}");
        let proposal = filed["proposal_id"].as_str().unwrap().to_string();
        let (_, o) = call(&server, "GET", &format!("/api/v1/ontology/objects/{id}"), &env.alice, org, None).await;
        assert_eq!(o["properties"]["status"], "in_progress", "{o}");
        let (st, again) = put(env.bob.clone(), object("done", Some("Bob"), Some(2))).await;
        assert_eq!((st, again["proposal_id"].as_str()), (202, Some(proposal.as_str())), "same request, same proposal");
        let (st, p) = call(
            &server,
            "POST",
            &format!("/api/v1/proposals/{proposal}/decision"),
            &env.alice,
            org,
            Some(json!({"decision": "accept"})),
        )
        .await;
        assert_eq!((st, p["status"].as_str()), (200, Some("accepted")), "{p}");
        let (_, o) = call(&server, "GET", &format!("/api/v1/ontology/objects/{id}"), &env.alice, org, None).await;
        assert_eq!(o["properties"]["status"], "done", "{o}");

        let trace = env
            .db
            .query_all_raw(Statement::from_string(
                DbBackend::Postgres,
                format!(
                    "SELECT coalesce(from_value, '') || '>' || to_value AS step, proposal_id::text AS p \
                     FROM object_transition_trace WHERE object_id = '{id}' ORDER BY id"
                ),
            ))
            .await
            .unwrap();
        let steps: Vec<(String, Option<String>)> = trace
            .iter()
            .map(|r| (r.try_get("", "step").unwrap(), r.try_get("", "p").unwrap()))
            .collect();
        assert_eq!(
            steps,
            [
                (">requested".to_string(), None),
                ("requested>in_progress".to_string(), None),
                ("in_progress>done".to_string(), Some(proposal)),
            ]
        );
    })
    .await;
}

/// business-automation.md D1411: a transition names who makes it. A person may stand in for
/// an agent or a flow, a machine never for a person, and no machine for another.
#[tokio::test]
#[serial]
async fn a_transition_is_made_by_its_performer() {
    use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
    use pnex_backend::services::ontology::{objects, proposals, Actor, OntologyError};
    use pnex_core::ontology::api::ObjectInput;
    use pnex_core::ontology::proposal::{
        DecisionKind, ProposalDecision, ProposalInput, ProposalKind,
    };
    use pnex_core::ontology::schema::Performer;
    common::use_real_runtime();
    with_app(|server, env| async move {
        let (_, me) = call(&server, "GET", "/api/v1/user-info", &env.alice, 0, None).await;
        let org = me["orgs"][0]["id"].as_i64().unwrap();
        let def = |transitions: Value| {
            json!({"key": "claim", "name": "Claim",
            "properties": [{"key": "status", "name": "Status", "kind": "enum",
                "values": ["open", "triaged", "signed", "sent"], "transitions": transitions}]})
        };
        let mut steps = json!([
            {"from": "open", "to": "triaged", "by": "agent"},
            {"from": "triaged", "to": "signed", "by": "human"},
            {"from": "signed", "to": "sent", "by": "flow"}
        ]);
        let types = "/api/v1/ontology/types";
        let (st, t) = call(
            &server,
            "POST",
            types,
            &env.alice,
            org,
            Some(json!({"def": def(steps.clone())})),
        )
        .await;
        assert_eq!(
            st, 400,
            "no initial value, so a creation could write any: {t}"
        );
        steps.as_array_mut().unwrap().push(json!({"to": "open"}));
        let (st, t) = call(
            &server,
            "POST",
            types,
            &env.alice,
            org,
            Some(json!({"def": def(steps.clone())})),
        )
        .await;
        assert_eq!(st, 201, "{t}");
        let body = |status: &str, version: Option<i64>| {
            json!({"type_key": "claim", "title": "C-1",
            "properties": {"status": status}, "expected_version": version})
        };
        let (st, o) = call(
            &server,
            "POST",
            "/api/v1/ontology/objects",
            &env.alice,
            org,
            Some(body("open", None)),
        )
        .await;
        assert_eq!(st, 201, "{o}");
        let id = o["id"].as_str().unwrap().to_string();
        let uuid: uuid::Uuid = id.parse().unwrap();
        let (st, r) = call(
            &server,
            "POST",
            "/api/v1/ontology/processes",
            &env.alice,
            org,
            Some(json!({"key": "claim.status", "decisions": [
                {"from": "open", "to": "triaged", "automatic": true},
                {"from": "signed", "to": "sent", "automatic": true}]})),
        )
        .await;
        assert_eq!(st, 201, "{r}");
        let as_one = |performer| Actor {
            performer,
            ..Actor::manual(1, OrgMemberRole::Owner)
        };
        let set = |performer, status: &str, version| {
            let (db, actor) = (env.db.clone(), as_one(performer));
            let input: ObjectInput = serde_json::from_value(body(status, Some(version))).unwrap();
            async move { objects::update(&db, org, &actor, uuid, &input).await }
        };
        let refused = |r: Result<_, OntologyError>, by| {
            assert!(
                matches!(&r, Err(OntologyError::TransitionPerformer { by: b, .. }) if *b == by),
                "{by:?}"
            );
            let _: Result<pnex_core::ontology::api::ObjectView, _> = r;
        };
        refused(set(None, "triaged", 1).await, Performer::Agent);
        refused(
            set(Some(Performer::Flow), "triaged", 1).await,
            Performer::Agent,
        );
        set(Some(Performer::Agent), "triaged", 1).await.unwrap();

        refused(
            set(Some(Performer::Agent), "signed", 2).await,
            Performer::Human,
        );
        // An AI client writes through MCP, whoever signed it in.
        let msg = common::mcp_call(
            "ontology_objects_update",
            json!({"id": id, "body": body("signed", Some(2))}),
        );
        let (st, r) = call(&server, "POST", "/api/v1/mcp", &env.alice, org, Some(msg)).await;
        assert!(
            st == 200 && r.to_string().contains("ontology-transition-performer"),
            "{r}"
        );
        let born: ObjectInput = serde_json::from_value(body("signed", None)).unwrap();
        let born = objects::create(&env.db, org, &as_one(Some(Performer::Agent)), &born).await;
        assert!(
            matches!(born, Err(OntologyError::TransitionRefused { .. })),
            "born signed"
        );
        // Nor does its own token, used without the MCP.
        let own = common::mint_token(&common::TokenSpec {
            sub: "00000000-0000-0000-0000-00000000000a".into(),
            issuer: format!("{}/auth/v1/", std::env::var("RAUTHY_URL").unwrap()),
            audience: json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
            ..Default::default()
        });
        let path = format!("/api/v1/ontology/objects/{id}");
        let (st, r) = call(
            &server,
            "PUT",
            &path,
            &own,
            org,
            Some(body("signed", Some(2))),
        )
        .await;
        assert_eq!(
            (st, r["error"].as_str()),
            (403, Some("ontology-transition-performer")),
            "{r}"
        );
        // It does not open another way to the value either; what it leaves as is passes.
        let mut around = steps.clone();
        around
            .as_array_mut()
            .unwrap()
            .push(json!({"from": "open", "to": "signed"}));
        let path = "/api/v1/ontology/types/claim";
        let put =
            |steps: Value, version: i64| json!({"def": def(steps), "expected_version": version});
        let (st, r) = call(
            &server,
            "PUT",
            path,
            &own,
            org,
            Some(put(around.clone(), 1)),
        )
        .await;
        assert_eq!(
            (st, r["error"].as_str()),
            (403, Some("ontology-transition-performer")),
            "{r}"
        );
        let (st, r) = call(&server, "PUT", path, &own, org, Some(put(steps.clone(), 1))).await;
        assert_eq!(st, 200, "{r}");
        let (st, r) = call(&server, "PUT", path, &env.alice, org, Some(put(around, 2))).await;
        assert_eq!(st, 200, "{r}");
        // An agent may propose it; another agent does not accept it, a person does.
        let filed = proposals::propose(
            &env.db,
            org,
            &ProposalInput {
                kind: Some(ProposalKind::ObjectUpdate),
                type_key: "claim".into(),
                target_id: Some(id.clone()),
                values: json!({"status": "signed"}).as_object().unwrap().clone(),
                base_version: Some(2),
                origin: "agent:a".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .unwrap();
        let accept = ProposalDecision {
            seen: None,
            decision: DecisionKind::Accept,
            reason: None,
            values: None,
        };
        let by_agent = proposals::decide(
            &env.db,
            org,
            &as_one(Some(Performer::Agent)),
            filed,
            &accept,
        )
        .await;
        assert!(matches!(
            by_agent,
            Err(OntologyError::TransitionPerformer { .. })
        ));
        let (st, p) = call(
            &server,
            "POST",
            &format!("/api/v1/proposals/{filed}/decision"),
            &env.alice,
            org,
            Some(json!({"decision": "accept"})),
        )
        .await;
        assert_eq!((st, p["status"].as_str()), (200, Some("accepted")), "{p}");

        refused(
            set(Some(Performer::Agent), "sent", 3).await,
            Performer::Flow,
        );
        set(Some(Performer::Flow), "sent", 3).await.unwrap();
    })
    .await;
}

/// business-automation.md D1412: the org chooses who decides a step made by an agent or a
/// flow. Without a rule one person does; the steps of a rule hold whatever way it came.
#[tokio::test]
#[serial]
async fn the_org_names_the_only_agent_or_flow_of_a_step() {
    use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
    use pnex_backend::services::ontology::{objects, Actor, OntologyError};
    use pnex_core::ontology::api::ObjectInput;
    use pnex_core::ontology::schema::Performer;
    with_app(|server, env| async move {
        let (_, me) = call(&server, "GET", "/api/v1/user-info", &env.alice, 0, None).await;
        let org = me["orgs"][0]["id"].as_i64().unwrap();
        let def = json!({"key": "order", "name": "Order", "properties": [{"key": "status",
            "name": "Status", "kind": "enum", "values": ["open", "checked", "sent"], "transitions": [
                {"to": "open"},
                {"from": "open", "to": "checked", "by": "agent"},
                {"from": "checked", "to": "sent", "by": "flow"}]}]});
        let (st, t) = call(&server, "POST", "/api/v1/ontology/types", &env.alice, org, Some(json!({"def": def}))).await;
        assert_eq!(st, 201, "{t}");
        let spec = json!({"level": "internal", "timeout_secs": 60, "tools": [], "max_steps": 1});
        let mut agents = Vec::new();
        for name in ["checker", "other"] {
            let body = json!({"name": name, "role": "member", "spec": spec});
            let (st, a) = call(&server, "POST", "/api/v1/agents", &env.alice, org, Some(body)).await;
            assert_eq!(st, 201, "{a}");
            agents.push(a["id"].as_str().unwrap().to_string());
        }
        let mut flows = Vec::new();
        for name in ["sender", "other"] {
            let graph = json!({"nodes": [{"id": "n1", "kind": "debug", "config": {}}]});
            let body = json!({"name": name, "graph": graph});
            let (st, f) = call(&server, "POST", "/api/v1/flows", &env.alice, org, Some(body)).await;
            assert_eq!(st, 201, "{f}");
            flows.push(f["id"].as_i64().unwrap());
        }
        let process = |checked: Value, sent: Value| json!({"key": "order.status", "decisions": [
            {"from": "open", "to": "checked", "automatic": true, "agent_id": checked},
            {"from": "checked", "to": "sent", "automatic": true, "flow_id": sent}]});
        let path = "/api/v1/ontology/processes";
        // An agent names a step of agents, a flow one of flows, each of this org.
        for (checked, sent, field) in [
            (json!(flows[0].to_string()), json!(flows[0]), "decisions.0.agent_id"),
            (json!(agents[0]), json!(9_999_999), "decisions.1.flow_id"),
            (json!(uuid::Uuid::new_v4().to_string()), json!(flows[0]), "decisions.0.agent_id"),
        ] {
            let (st, r) = call(&server, "POST", path, &env.alice, org, Some(process(checked, sent))).await;
            assert_eq!(st, 400, "{r}");
            assert!(r.to_string().contains(field), "{field}: {r}");
        }
        let named = process(json!(agents[0]), json!(flows[0]));
        let (st, r) = call(&server, "POST", path, &env.alice, org, Some(named)).await;
        assert_eq!(st, 201, "{r}");
        let (_, read) = call(&server, "GET", "/api/v1/ontology/processes/order.status", &env.alice, org, None).await;
        assert_eq!(read["decisions"][0]["agent_id"], json!(agents[0]), "{read}");

        let body = |status: &str, version: Option<i64>| json!({"type_key": "order", "title": "O-1",
            "properties": {"status": status}, "expected_version": version});
        let (st, o) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(body("open", None))).await;
        assert_eq!(st, 201, "{o}");
        let id: uuid::Uuid = o["id"].as_str().unwrap().parse().unwrap();
        let set = |performer, source_ref: String, status: &str, version| {
            let db = env.db.clone();
            let actor = Actor { performer, source_ref, ..Actor::manual(1, OrgMemberRole::Owner) };
            let input: ObjectInput = serde_json::from_value(body(status, Some(version))).unwrap();
            async move { objects::update(&db, org, &actor, id, &input).await }
        };
        let refused = |r: Result<pnex_core::ontology::api::ObjectView, OntologyError>| {
            assert!(matches!(r, Err(OntologyError::TransitionPerformer { .. })), "{r:?}");
        };
        let agent = Some(Performer::Agent);
        refused(set(agent, format!("agent:{}", agents[1]), "checked", 1).await);
        refused(set(agent, "assistant:1".into(), "checked", 1).await);
        set(agent, format!("agent:{}", agents[0]), "checked", 1).await.unwrap();
        let flow = Some(Performer::Flow);
        let from = |f: i64| pnex_core::flow::flow_source_ref(f, 1, "write");
        refused(set(flow, from(flows[1]), "sent", 2).await);
        set(flow, from(flows[0]), "sent", 2).await.unwrap();
    })
    .await;
}

#[tokio::test]
#[serial]
async fn the_org_chooses_who_decides_a_transition_of_a_machine() {
    use pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole;
    use pnex_backend::services::ontology::{objects, proposals, Actor, OntologyError};
    use pnex_core::ontology::api::ObjectInput;
    use pnex_core::ontology::proposal::{ProposalInput, ProposalKind};
    use pnex_core::ontology::schema::Performer;
    common::use_real_runtime();
    with_app(|server, env| async move {
        let (_, me) = call(&server, "GET", "/api/v1/user-info", &env.alice, 0, None).await;
        let org = me["orgs"][0]["id"].as_i64().unwrap();
        let def = json!({"key": "claim", "name": "Claim",
            "properties": [{"key": "status", "name": "Status", "kind": "enum",
                "values": ["open", "triaged", "signed", "sent", "paid", "refused"], "transitions": [
                {"from": "open", "to": "refused", "role": "owner"},
                {"to": "open"},
                {"from": "open", "to": "triaged", "by": "agent"},
                {"from": "triaged", "to": "signed", "by": "human"},
                {"from": "triaged", "to": "sent", "by": "flow"},
                {"from": "sent", "to": "paid", "by": "agent",
                 "approval": [{"who": {"kind": "role", "ref": "owner"}}]}]},
                {"key": "checked", "name": "Checked", "kind": "enum", "values": ["no", "yes"], "transitions": [
                {"to": "no"},
                {"from": "no", "to": "yes", "by": "agent", "approval": [{"who": {"kind": "role", "ref": "owner"}}]}]}]});
        let (st, t) = call(&server, "POST", "/api/v1/ontology/types", &env.alice, org, Some(json!({"def": def}))).await;
        assert_eq!(st, 201, "{t}");
        let body = |status: &str, version: Option<i64>| json!({"type_key": "claim", "title": "C-1",
            "properties": {"status": status}, "expected_version": version});
        let new = || async {
            let (st, o) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(body("open", None))).await;
            assert_eq!(st, 201, "{o}");
            o["id"].as_str().unwrap().parse::<uuid::Uuid>().unwrap()
        };
        let set = |performer, id, status: &str, version| {
            let actor = Actor { performer: Some(performer), user_id: None, source_ref: "agent:a".into(),
                ..Actor::manual(1, OrgMemberRole::Owner) };
            let (db, input) = (env.db.clone(), body(status, Some(version)));
            let input: ObjectInput = serde_json::from_value(input).unwrap();
            async move { objects::update(&db, org, &actor, id, &input).await }
        };
        let filed = |r: Result<pnex_core::ontology::api::ObjectView, OntologyError>| match r {
            Err(OntologyError::TransitionProposed(p)) => p,
            r => panic!("not a proposal: {r:?}"),
        };
        let status = |id: uuid::Uuid| {
            let (server, env) = (&server, &env);
            async move {
                let path = format!("/api/v1/ontology/objects/{id}");
                call(server, "GET", &path, &env.alice, org, None).await.1["properties"]["status"].clone()
            }
        };
        let accept = |p: uuid::Uuid, token: String| {
            let server = &server;
            async move {
                let path = format!("/api/v1/proposals/{p}/decision");
                call(server, "POST", &path, &token, org, Some(json!({"decision": "accept"}))).await
            }
        };
        let mcp = common::mint_token(&common::TokenSpec {
            sub: "00000000-0000-0000-0000-00000000000a".into(),
            issuer: format!("{}/auth/v1/", std::env::var("RAUTHY_URL").unwrap()),
            audience: json!(["pnex", "https://pnex.example.com/api/v1/mcp"]),
            ..Default::default()
        });
        const PROCESSES: &str = "/api/v1/ontology/processes";
        let process = "/api/v1/ontology/processes/claim.status";
        // Whole settings each time; none at all forgets them.
        let rules = |token: String, rules: Value| {
            let (server, alice) = (&server, env.alice.clone());
            async move {
                let (held, _) = call(server, "GET", process, &alice, org, None).await;
                let body = json!({"key": "claim.status", "decisions": rules});
                match (rules.as_array().unwrap().is_empty(), held) {
                    (true, _) => call(server, "DELETE", process, &token, org, None).await,
                    (_, 200) => call(server, "PUT", process, &token, org, Some(body)).await,
                    _ => call(server, "POST", PROCESSES, &token, org, Some(body)).await,
                }
            }
        };

        // No rule: one person decides, never an AI client with the token of that person.
        let id = new().await;
        let p = filed(set(Performer::Agent, id, "triaged", 1).await);
        assert_eq!(status(id).await, "open", "nothing written");
        let (st, r) = accept(p, mcp.clone()).await;
        assert_eq!((st, r["error"].as_str()), (403, Some("access-denied")), "{r}");
        let (st, r) = accept(p, env.alice.clone()).await;
        assert_eq!((st, r["status"].as_str()), (200, Some("accepted")), "{r}");
        assert_eq!(status(id).await, "triaged");
        filed(set(Performer::Flow, id, "sent", 2).await);

        // Whoever asked the assistant is that person: an org of one is not stuck.
        let asked = new().await;
        let msg = common::mcp_call("ontology_objects_update", json!({"id": asked, "body": body("triaged", Some(1))}));
        let (st, r) = call(&server, "POST", "/api/v1/mcp", &env.alice, org, Some(msg)).await;
        assert_eq!(st, 200, "{r}");
        let (_, open) = call(&server, "GET", "/api/v1/proposals?status=proposed", &env.alice, org, None).await;
        let p = open["results"].as_array().unwrap().iter()
            .find(|p| p["refs"][0]["id"] == json!(asked)).unwrap_or_else(|| panic!("{open}"));
        // The inbox names who asked, and does not take the AI for that person.
        assert!(p["origin"].as_str().unwrap().starts_with("assistant:"), "{p}");
        assert!(p["origin_name"].as_str().is_some_and(|n| !n.is_empty()), "{p}");
        let (st, r) = accept(p["id"].as_str().unwrap().parse().unwrap(), env.alice.clone()).await;
        assert_eq!((st, r["status"].as_str()), (200, Some("accepted")), "{r}");
        assert_eq!(status(asked).await, "triaged");

        // What a rule may name, and who sets it.
        let auto = json!({"from": "open", "to": "triaged", "automatic": true});
        let (st, r) = rules(mcp.clone(), json!([auto])).await;
        assert_eq!((st, r["error"].as_str()), (403, Some("access-denied")), "{r}");
        let validator = json!([{"who": {"kind": "agent", "ref": uuid::Uuid::new_v4()}}]);
        for wrong in [
            json!([{"from": "triaged", "to": "signed", "automatic": true}]),
            json!([{"from": "sent", "to": "paid", "automatic": true}]),
            json!([{"from": "open", "to": "paid"}]),
            json!([auto, auto]),
            json!([{"from": "open", "to": "triaged", "routing": {"approval": validator}}]),
        ] {
            let (st, r) = rules(env.alice.clone(), wrong.clone()).await;
            assert_eq!(st, 400, "{wrong}: {r}");
        }

        // Automatic: written at once. A person still makes the step by hand.
        let (st, r) = rules(env.alice.clone(), json!([auto])).await;
        assert_eq!(st, 201, "{r}");
        let id = new().await;
        set(Performer::Agent, id, "triaged", 1).await.unwrap();
        assert_eq!(status(id).await, "triaged");

        // Late: longer in its state than the delay, from when it entered it (D1482).
        let delays = |due: Value| {
            let body = json!({"key": "claim.status", "decisions": [auto], "due_hours": due});
            call(&server, "PUT", process, &env.alice, org, Some(body))
        };
        for wrong in [json!({"lost": 4}), json!({"triaged": 1_000_000})] {
            assert_eq!(delays(wrong).await.0, 400);
        }
        assert_eq!(delays(json!({"triaged": 2})).await.0, 200);
        let path = format!("{process}/status");
        let triaged = |r: &Value| r["states"].as_array().unwrap().iter()
            .find(|s| s["state"] == "triaged").unwrap().clone();
        let (st, r) = call(&server, "GET", &path, &env.alice, org, None).await;
        assert_eq!(st, 200, "{r}");
        assert_eq!((&triaged(&r)["late"], &triaged(&r)["due_hours"]), (&json!(0), &json!(2)), "{r}");
        env.db.execute_unprepared(&format!("UPDATE object_transition_trace \
            SET created_at = now() - interval '3 hours' WHERE object_id = '{id}'")).await.unwrap();
        let (_, r) = call(&server, "GET", &path, &env.alice, org, None).await;
        assert_eq!(triaged(&r)["late"], 1, "{r}");
        assert_eq!((&r["late"][0]["object"]["id"], r["late"].as_array().unwrap().len()), (&json!(id), 1), "{r}");
        assert!(triaged(&r)["count"].as_i64().unwrap() > 1, "{r}");
        let (st, _) = call(&server, "GET", "/api/v1/ontology/processes/claim.nothing/status", &env.alice, org, None).await;
        assert_eq!(st, 404);

        // Told once per entry in the state (D1483): by name alone, else as one count.
        let told = async |remind: Value| {
            let body = json!({"key": "claim.status", "decisions": [auto],
                "due_hours": {"triaged": 2}, "remind": {"triaged": remind}});
            call(&server, "PUT", process, &env.alice, org, Some(body)).await
        };
        for wrong in [json!({"kind": "agent", "ref": uuid::Uuid::new_v4()}), json!({"kind": "role", "ref": "nobody"})] {
            assert_eq!(told(wrong).await.0, 400);
        }
        let no_delay = json!({"key": "claim.status", "remind": {"triaged": {"kind": "role", "ref": "owner"}}});
        assert_eq!(call(&server, "PUT", process, &env.alice, org, Some(no_delay)).await.0, 400, "no delay, no reminder");
        let (st, r) = told(json!({"kind": "role", "ref": "owner"})).await;
        assert_eq!((st, r["remind"]["triaged"]["ref"].as_str()), (200, Some("owner")), "{r}");
        let late = async || pnex_backend::services::ontology::processes::remind_late(&env.db).await.unwrap();
        let bell = async || {
            let (_, r) = call(&server, "GET", "/api/v1/notices", &env.alice, org, None).await;
            r["results"].as_array().unwrap().iter().filter(|n| n["kind"] == "process_late").cloned().collect::<Vec<_>>()
        };
        assert_eq!((late().await, late().await), (1, 0), "one object, once");
        let first = bell().await;
        assert_eq!((first.len(), &first[0]["args"]["count"]), (1, &json!(1)), "{first:?}");
        assert_eq!(first[0]["link"], format!("/ontology/object/{id}"), "{first:?}");
        env.db.execute_unprepared(&format!("UPDATE object_transition_trace \
            SET created_at = now() - interval '4 hours' WHERE org_id = {org}")).await.unwrap();
        assert!(late().await > 1, "a new entry in the state is told again");
        let all = bell().await;
        assert_eq!((all.len(), all[0]["link"].as_str()), (2, Some("/processes?id=claim.status")), "{all:?}");
        assert_eq!(late().await, 0);

        // Asked while one person decides, accepted once the org asks for a chain (below).
        let (st, r) = rules(env.alice.clone(), json!([])).await;
        assert_eq!(st, 204, "{r}");
        let me_id = env.db.query_one_raw(Statement::from_string(DbBackend::Postgres,
            "SELECT id FROM users WHERE email = 'alice@example.com'")).await.unwrap().unwrap()
            .try_get::<i64>("", "id").unwrap();
        let late = new().await;
        let asker = Actor { performer: Some(Performer::Agent), ..Actor::manual(me_id, OrgMemberRole::Owner) };
        let input: ObjectInput = serde_json::from_value(body("triaged", Some(1))).unwrap();
        let late_p = filed(objects::update(&env.db, org, &asker, late, &input).await);

        // A chain of two people. It holds for a proposal the machine files itself, too.
        let steps = json!([{"who": {"kind": "role", "ref": "owner"}}, {"who": {"kind": "role", "ref": "owner"}}]);
        let chain = json!([{"from": "open", "to": "triaged",
            "routing": {"approval": steps, "due_in_s": 3600}}]);
        let (st, r) = rules(env.alice.clone(), chain.clone()).await;
        assert_eq!(st, 201, "{r}");
        let (_, read) = call(&server, "GET", process, &env.alice, org, None).await;
        assert_eq!(read["decisions"][0]["routing"]["due_in_s"], 3600, "{read}");
        let id = new().await;
        let p = filed(set(Performer::Agent, id, "triaged", 1).await);
        let (st, r) = accept(p, mcp.clone()).await;
        assert_eq!((st, r["error"].as_str()), (403, Some("access-denied")), "{r}");
        let (st, r) = accept(p, env.alice.clone()).await;
        assert_eq!((st, r["status"].as_str()), (200, Some("proposed")), "one of two: {r}");
        assert!(r["due_at"].is_string(), "{r}");
        let id = new().await;
        let own = proposals::propose(&env.db, org, &ProposalInput {
            kind: Some(ProposalKind::ObjectUpdate),
            type_key: "claim".into(),
            target_id: Some(id.to_string()),
            values: json!({"status": "triaged"}).as_object().unwrap().clone(),
            base_version: Some(1),
            origin: "agent:a".into(),
            ..Default::default()
        }).await.unwrap().unwrap();
        let (st, r) = accept(own, env.alice.clone()).await;
        assert_eq!((st, r["approval"].as_array().map(Vec::len)), (200, Some(2)), "{r}");
        assert_eq!(status(id).await, "open", "its steps come first");
        // Nor do the steps its producer names, lighter than those of the org.
        let other = new().await;
        let light = proposals::propose(&env.db, org, &ProposalInput {
            kind: Some(ProposalKind::ObjectUpdate),
            type_key: "claim".into(),
            target_id: Some(other.to_string()),
            values: json!({"status": "triaged"}).as_object().unwrap().clone(),
            base_version: Some(1),
            origin: "flow:1@1:n".into(),
            routing: serde_json::from_value(
                json!({"approval": [{"who": {"kind": "role", "ref": "member"}}]})).unwrap(),
            ..Default::default()
        }).await.unwrap().unwrap();
        let (st, r) = accept(light, env.alice.clone()).await;
        assert_eq!((st, r["status"].as_str(), r["approval"].as_array().map(Vec::len)),
            (200, Some("proposed"), Some(2)), "{r}");
        assert_eq!(r["approvals"].as_array().map_or(0, Vec::len), 0, "no approval carried over: {r}");
        // Steps not given do not count as given, whoever calls the service.
        let boss = Actor::manual(me_id, OrgMemberRole::Owner);
        let d = serde_json::from_value(json!({"decision": "accept"})).unwrap();
        let r = proposals::decide(&env.db, org, &boss, light, &d).await;
        assert!(matches!(r, Err(OntologyError::ProposalNotApprover)), "{r:?}");
        assert_eq!(status(other).await, "open");
        // Whoever asked stays out of a chain that came after.
        let (st, r) = accept(late_p, env.alice.clone()).await;
        assert_eq!((st, r["approval"].as_array().map(Vec::len)), (200, Some(2)), "{r}");
        let (st, r) = accept(late_p, env.alice.clone()).await;
        assert_eq!((st, r["error"].as_str()), (403, Some("proposal-own")), "{r}");
        assert_eq!(status(late).await, "open");
        // Steps named by a producer, given by a member.
        let given = |target: uuid::Uuid, values: Value, role: &str| {
            let p = ProposalInput {
                kind: Some(ProposalKind::ObjectUpdate),
                type_key: "claim".into(),
                target_id: Some(target.to_string()),
                values: values.as_object().unwrap().clone(),
                base_version: Some(1),
                origin: "flow:1@1:n".into(),
                routing: serde_json::from_value(json!({"approval": [{"who": {"kind": "role", "ref": role}}]})).unwrap(),
                ..Default::default()
            };
            let db = env.db.clone();
            async move { proposals::propose(&db, org, &p).await.unwrap().unwrap() }
        };
        // They never stand for the role a transition asks.
        let target = new().await;
        let p = given(target, json!({"status": "refused"}), "member").await;
        let member = Actor::manual(me_id, OrgMemberRole::Member);
        let r = proposals::decide(&env.db, org, &member, p, &d).await;
        assert!(matches!(r, Err(OntologyError::TransitionForbidden { .. })), "{r:?}");
        let r = proposals::decide(&env.db, org, &boss, p, &d).await.unwrap();
        assert_eq!(r.approvals.len(), 1, "recorded with the write: {r:?}");
        // Two steps in one change: all the approvals are asked at once, never in turn.
        let (st, o) = call(&server, "POST", "/api/v1/ontology/objects", &env.alice, org, Some(json!({
            "type_key": "claim", "title": "C-2", "properties": {"status": "open", "checked": "no"}}))).await;
        assert_eq!(st, 201, "{o}");
        let target = o["id"].as_str().unwrap().parse().unwrap();
        let p = given(target, json!({"status": "triaged", "checked": "yes"}), "owner").await;
        let (st, r) = accept(p, env.alice.clone()).await;
        assert_eq!((st, r["approval"].as_array().map(Vec::len)), (200, Some(3)), "{r}");
        let (st, o) = call(&server, "PUT", &format!("/api/v1/ontology/objects/{id}"), &env.alice, org, Some(body("triaged", Some(1)))).await;
        assert_eq!(st, 200, "a person by hand: {o}");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn a_late_reminder_keeps_to_the_rows_of_each_person() {
    with_app(|server, env| async move {
        let (_, me) = call(&server, "GET", "/api/v1/user-info", &env.alice, 0, None).await;
        let org = me["orgs"][0]["id"].as_i64().unwrap();
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;
        let (_, bob) = call(&server, "GET", "/api/v1/user-info", &env.bob, 0, None).await;
        let ok = async |method: &str, path: &str, body: Value| {
            let (st, r) = call(&server, method, path, &env.alice, org, Some(body)).await;
            assert!((200..300).contains(&st), "{path}: {st} {r}");
            r
        };
        let def = json!({"key": "job", "name": "Job", "properties": [
            {"key": "region", "kind": "enum", "values": ["north", "south"]},
            {"key": "status", "kind": "enum", "values": ["open", "done"],
             "transitions": [{"to": "open"}, {"from": "open", "to": "done"}]}]});
        ok("POST", "/api/v1/ontology/types", json!({"def": def})).await;
        let mut ids = Vec::new();
        for region in ["north", "south"] {
            let job = json!({"type_key": "job", "title": format!("Job {region}"),
                "properties": {"region": region, "status": "open"}});
            ids.push(ok("POST", "/api/v1/ontology/objects", job).await["id"].clone());
        }
        let attributes = format!("/api/v1/iam/members/{}/attributes", bob["id"]);
        ok(
            "PUT",
            &attributes,
            json!({"attributes": {"area": ["north"]}}),
        )
        .await;
        ok(
            "PUT",
            "/api/v1/iam/row-policies/job",
            json!({"property": "region", "attribute": "area"}),
        )
        .await;
        ok(
            "POST",
            "/api/v1/ontology/processes",
            json!({"key": "job.status",
            "due_hours": {"open": 1}, "remind": {"open": {"kind": "role", "ref": "member"}}}),
        )
        .await;
        env.db
            .execute_unprepared(&format!(
                "UPDATE objects SET created_at = now() - interval '2 hours' \
            WHERE org_id = {org} AND type_key = 'job'"
            ))
            .await
            .unwrap();
        // The entry in the state counts, not the creation.
        env.db
            .execute_unprepared(&format!(
                "UPDATE object_transition_trace SET created_at = now() - interval '2 hours' \
            WHERE org_id = {org}"
            ))
            .await
            .unwrap();

        assert_eq!(
            pnex_backend::services::ontology::processes::remind_late(&env.db)
                .await
                .unwrap(),
            2
        );
        let told = async |token: &str| {
            let (_, r) = call(&server, "GET", "/api/v1/notices", token, org, None).await;
            let late: Vec<Value> = r["results"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|n| n["kind"] == "process_late")
                .cloned()
                .collect();
            assert_eq!(late.len(), 1, "{r}");
            (late[0]["args"]["count"].clone(), late[0]["link"].clone())
        };
        // The member hears of the one row they read, by name; never of the other.
        let (count, link) = told(&env.bob).await;
        assert_eq!(
            (count, link),
            (
                json!(1),
                json!(format!("/ontology/object/{}", ids[0].as_str().unwrap()))
            )
        );
    })
    .await;
}
