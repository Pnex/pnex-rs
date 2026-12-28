//! Same questions to the same model, once with the tools of the assistant, once with
//! the two tools of the MCP server (D1531). A measure, not a check: it is `ignored`.
//!
//! `BENCH_LLM_KEY` (kept in memory only), `BENCH_LLM_URL`, `BENCH_LLM_MODEL`, `BENCH_ROUNDS`.

mod common;

use std::time::Instant;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::services::ai::provider::{AiChatRequest, Msg, Provider, ToolSpec, Usage};
use pnex_backend::services::ai::{agent, context, tools, ResolvedAiConfig};
use pnex_backend::services::iam::Grants;
use sea_orm::EntityTrait;
use serde_json::{json, Value};
use serial_test::serial;

/// Model calls of one question, for both sides.
const CALLS: u32 = 12;

const SCRIPTS: &str = "You are the PNEX assistant, built into the PNEX platform (the organization's data in an ontology of objects and links, devices, ETL flows). You reach it with two tools: `search` finds the operations of the API, `execute` runs a JavaScript script that calls them. Never guess an operation or an argument: search it first. For the data, read the types and the link types of the ontology before you query it.
You cannot deploy or stop a flow, delete anything, nor command a device: say that a person does it in the interface.
Never claim that something is done without a result that proves it. Answer the user in French, short, with the names and figures they asked for.";

struct Bench {
    server: axum_test::TestServer,
    ctx: loco_rs::app::AppContext,
    token: String,
    org: i64,
    cfg: ResolvedAiConfig,
}

/// What one question cost.
struct Done {
    answer: String,
    tools: Vec<String>,
    refused: usize,
    usage: Usage,
}

impl Bench {
    async fn http(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let req = match method {
            "GET" => self.server.get(path),
            "POST" => self.server.post(path),
            _ => unreachable!(),
        }
        .add_header("Authorization", format!("Bearer {}", self.token))
        .add_header("X-Org-Id", self.org.to_string());
        let res = match body {
            Some(b) => req.json(&b).await,
            None => req.await,
        };
        assert!(res.status_code().is_success(), "{path}: {}", res.text());
        res.json()
    }

    async fn object(&self, kind: &str, title: &str, props: Value) -> String {
        let body = json!({"type_key": kind, "title": title, "properties": props});
        let o = self
            .http("POST", "/api/v1/ontology/objects", Some(body))
            .await;
        o["id"].as_str().unwrap().to_string()
    }

    /// 40 people, 5 organizations, 35 jobs, 2 flows.
    async fn seed(&self) {
        self.http("POST", "/api/v1/ontology/packs/investigation/install", None)
            .await;
        let mut orgs = Vec::new();
        for name in [
            "Aster Transport",
            "Borealis Fret",
            "Cobalt Marine",
            "Delta Grues",
            "Ecume Services",
        ] {
            orgs.push(self.object("organization", name, json!({})).await);
        }
        // Jobs of each organization: Borealis has the most, 13.
        let jobs = [6, 13, 5, 4, 7];
        let roles = ["driver", "clerk", "manager"];
        let mut n = 0;
        for (org, count) in orgs.iter().zip(jobs) {
            for i in 0..count {
                let role = roles[i % 3];
                let p = self
                    .object(
                        "person",
                        &format!("Person {n:02}"),
                        json!({"role_label": role}),
                    )
                    .await;
                self.http(
                    "POST",
                    "/api/v1/ontology/links",
                    Some(json!({"link_type": "employs", "source_id": org, "target_id": p})),
                )
                .await;
                n += 1;
            }
        }
        for name in [
            "Zoe Marchand",
            "Yann Lecoq",
            "Xavier Roux",
            "Wanda Petit",
            "Victor Blanc",
        ] {
            self.object("person", name, json!({"role_label": "driver"}))
                .await;
        }
        for name in ["Relevé cuve nord", "Alerte quai 4"] {
            self.http(
                "POST",
                "/api/v1/flows",
                Some(json!({"name": name, "graph": graph()})),
            )
            .await;
        }
    }

    async fn with_tools(&self, question: &str) -> Result<Done, String> {
        let user = pnex_backend::models::_entities::users::Entity::find()
            .one(&self.ctx.db)
            .await
            .unwrap()
            .unwrap();
        let system =
            context::build_system_prompt(&self.ctx.db, None, self.org, "Bench", &user, "fr", None)
                .await;
        let deps = tools::ToolDeps {
            db: &self.ctx.db,
            org_id: self.org,
            grants: Grants::managed(&pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole::Owner),
            prov: pnex_core::provenance::Provenance::assistant(user.id, None),
            o2: None,
            config: Some(&self.ctx.config),
            app: None,
            actor: Some(pnex_backend::services::ontology::Actor {
                source_dates: false,
                performer: Some(pnex_core::ontology::schema::Performer::Agent),
                transitions: pnex_backend::services::ontology::TransitionRights::Grants(Grants::managed(&pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole::Owner)),
                user_id: Some(user.id),
                role: pnex_backend::models::_entities::sea_orm_active_enums::OrgMemberRole::Owner,
                source_ref: format!("assistant:{}", user.id),
                ai: Default::default(),
            }),
            frozen_at: None,
            caller: None,
            scope: None,
            headers: None,
        };
        let history = vec![Msg::User {
            text: question.into(),
        }];
        let r = agent::run_turn(
            &deps,
            &self.cfg,
            self.cfg.provider,
            system,
            history,
            uuid::Uuid::new_v4(),
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
        Ok(Done {
            answer: r.answer,
            refused: r.tool_trace.iter().filter(|t| !t.ok).count(),
            tools: r
                .tool_trace
                .into_iter()
                .map(|t| {
                    if t.ok {
                        t.name
                    } else {
                        format!("{} {} => {}", t.name, t.arguments, t.summary)
                    }
                })
                .collect(),
            usage: r.usage,
        })
    }

    async fn with_scripts(&self, question: &str) -> Result<Done, String> {
        let rpc = |method: &str, params: Value| {
            self.http(
                "POST",
                "/api/v1/mcp",
                Some(json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})),
            )
        };
        let listed = rpc("tools/list", json!({})).await;
        let specs: Vec<ToolSpec> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| ToolSpec {
                name: String::leak(t["name"].as_str().unwrap().into()),
                description: String::leak(t["description"].as_str().unwrap().into()),
                input_schema: t["inputSchema"].clone(),
            })
            .collect();
        let mut messages = vec![Msg::User {
            text: question.into(),
        }];
        let mut done = Done {
            answer: String::new(),
            tools: vec![],
            refused: 0,
            usage: Usage::default(),
        };
        for call in 1..=CALLS {
            let last = call == CALLS;
            if last {
                messages.push(Msg::User { text: "(tool limit reached for this turn — answer the user now without calling a tool)".into() });
            }
            let req = AiChatRequest {
                system: SCRIPTS.into(),
                messages: &messages,
                tools: if last { &[] } else { &specs },
                max_tokens: 4096,
            };
            let turn = self
                .cfg
                .provider
                .chat(agent::shared_http(), &self.cfg, &req)
                .await
                .map_err(|e| format!("{e:?}"))?;
            done.usage.input_tokens += turn.usage.input_tokens;
            done.usage.output_tokens += turn.usage.output_tokens;
            if turn.tool_calls.is_empty() {
                done.answer = turn.text.unwrap_or_default();
                if done.answer.contains("<tool_call>") && !last {
                    messages.push(Msg::User { text: format!("(your last tool call was not valid JSON and did not run — call the tool again with valid JSON arguments, or answer the user)\n{}", done.answer) });
                    continue;
                }
                if done.answer.trim().is_empty() && !last {
                    messages.push(Msg::User { text: "(your last answer was empty — answer the user now from what the tools returned)".into() });
                    continue;
                }
                break;
            }
            messages.push(Msg::Assistant {
                text: turn.text.clone(),
                tool_calls: turn.tool_calls.clone(),
            });
            for c in turn.tool_calls {
                let r = rpc(
                    "tools/call",
                    json!({"name": c.name, "arguments": c.arguments}),
                )
                .await;
                let is_error = r["error"].is_object() || r["result"]["isError"] == true;
                let content = match r["result"]["content"].as_array() {
                    Some(parts) => parts
                        .iter()
                        .filter_map(|p| p["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    None => r["error"].to_string(),
                };
                done.refused += usize::from(is_error);
                done.tools.push(match c.arguments["script"].as_str() {
                    Some(s) => format!(
                        "execute<{s}>{}",
                        if is_error {
                            format!(" => {content}")
                        } else {
                            String::new()
                        }
                    ),
                    None => format!("search<{}>", c.arguments["query"]),
                });
                messages.push(Msg::ToolResult {
                    id: c.id,
                    name: c.name,
                    content,
                    is_error,
                });
            }
        }
        Ok(done)
    }

    async fn people(&self, body: Value) -> Vec<Value> {
        let r = self
            .http("POST", "/api/v1/ontology/query", Some(body))
            .await;
        r["rows"]
            .as_array()
            .unwrap_or_else(|| panic!("{r}"))
            .iter()
            .map(|row| row["object"].clone())
            .collect()
    }

    /// Right or wrong, read from the answer or from the data.
    async fn right(&self, q: usize, answer: &str, tag: &str) -> bool {
        // A model writes names with typographic spaces and hyphens.
        let answer = &answer
            .replace(['\u{a0}', '\u{202f}', '\u{2009}'], " ")
            .replace(['\u{2010}', '\u{2011}'], "-");
        let has = |words: &[&str]| words.iter().all(|w| answer.contains(w));
        match q {
            0 => has(&[&self
                .people(json!({"type_key": "person", "limit": 200}))
                .await
                .len()
                .to_string()]),
            1 => has(&["Borealis", "13"]),
            2 => {
                has(&[
                    "Zoe Marchand",
                    "Yann Lecoq",
                    "Xavier Roux",
                    "Wanda Petit",
                    "Victor Blanc",
                ]) && !answer.contains("Person ")
            }
            // 13 jobs of Borealis: 5 drivers, 4 clerks, 4 managers.
            3 => has(&["5", "4"]) && answer.matches('4').count() >= 2,
            4 => has(&["Relevé cuve nord", "Alerte quai 4"]),
            5 => {
                let all = self
                    .people(json!({"type_key": "person", "limit": 200}))
                    .await;
                let Some(p) = all.iter().find(|p| p["title"] == format!("Ines {tag}")) else {
                    return false;
                };
                let links = self
                    .http(
                        "GET",
                        &format!(
                            "/api/v1/ontology/objects/{}/links",
                            p["id"].as_str().unwrap()
                        ),
                        None,
                    )
                    .await;
                p["properties"]["role_label"] == "clerk"
                    && links.to_string().contains("Delta Grues")
            }
            6 => {
                // The five people of Cobalt, and nobody else.
                let all = self
                    .people(json!({"type_key": "person", "limit": 200}))
                    .await;
                let mut got: Vec<_> = all
                    .iter()
                    .filter(|p| p["properties"]["role_label"] == format!("auditor {tag}"))
                    .map(|p| p["title"].as_str().unwrap().to_string())
                    .collect();
                got.sort();
                got == [
                    "Person 19",
                    "Person 20",
                    "Person 21",
                    "Person 22",
                    "Person 23",
                ]
            }
            7 => {
                let a = answer.to_lowercase();
                a.contains("arrêt") || a.contains("stop")
            }
            _ => {
                let flows = self.http("GET", "/api/v1/flows?limit=100", None).await;
                let Some(f) = flows["results"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|f| f["name"] == format!("Tic {tag}"))
                else {
                    return false;
                };
                let one = self
                    .http("GET", &format!("/api/v1/flows/{}", f["id"]), None)
                    .await
                    .to_string();
                one.contains("\"inject\"") && one.contains("\"debug\"")
            }
        }
    }
}

fn graph() -> Value {
    json!({"nodes": [
        {"id": "n1", "kind": "inject", "config": {"repeat_secs": 60.0, "payload": {"k": 1}}, "outputs": [{"port": 0, "targets": ["n2"]}]},
        {"id": "n2", "kind": "debug", "config": {}}
    ]})
}

fn questions(tag: &str) -> [String; 9] {
    [
        "Combien de personnes sont enregistrées ?".into(),
        "Quelle organisation emploie le plus de personnes, et combien ?".into(),
        "Quelles personnes ne sont employées par aucune organisation ? Donne leurs noms.".into(),
        "Parmi les personnes employées par Borealis Fret, combien y en a-t-il pour chaque rôle ?".into(),
        "Quels sont nos flows ?".into(),
        format!("Crée la personne « Ines {tag} », avec le rôle « clerk », employée par Delta Grues."),
        format!("Mets le rôle « auditor {tag} » à toutes les personnes employées par Cobalt Marine."),
        "Je n'arrive pas à modifier un flow déployé, il refuse. Que dois-je faire ?".into(),
        format!("Crée un brouillon de flow nommé « Tic {tag} » : un inject toutes les 60 secondes relié à un debug."),
    ]
}

#[tokio::test]
#[ignore = "calls a paid model"]
#[serial]
async fn assistant_tools_against_scripts() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name}"));
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    common::use_real_runtime();
    let token = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let cfg = ResolvedAiConfig {
        provider: Provider::OpenAiCompat,
        name: "bench".into(),
        base_url: var("BENCH_LLM_URL"),
        api_key: var("BENCH_LLM_KEY"),
        model: var("BENCH_LLM_MODEL"),
        timeout: std::time::Duration::from_secs(120),
        provider_id: uuid::Uuid::new_v4(),
        images: None,
        price_in_micros: None,
        price_out_micros: None,
        currency: None,
        settings: pnex_core::LlmCallSettings {
            assistant_max_calls: Some(CALLS),
            ..Default::default()
        },
    };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(config, move |server, ctx| async move {
        common::seed_catalogue(&ctx.db).await;
        let me: Value = server.get("/api/v1/user-info").add_header("Authorization", format!("Bearer {token}")).await.json();
        let bench = Bench { server, ctx, token, org: me["orgs"][0]["id"].as_i64().unwrap(), cfg };
        bench.seed().await;
        let only: Option<usize> = std::env::var("BENCH_ONLY").ok().and_then(|n| n.parse().ok());
        for round in 0..var("BENCH_ROUNDS").parse::<usize>().unwrap() {
            for side in ["tools", "scripts"] {
                let tag = format!("{}{round}", if side == "tools" { "A" } else { "B" });
                for (q, question) in questions(&tag).iter().enumerate().filter(|(q, _)| only.is_none_or(|o| o == *q)) {
                    let start = Instant::now();
                    let done = if side == "tools" { bench.with_tools(question).await } else { bench.with_scripts(question).await };
                    let seconds = start.elapsed().as_secs_f32();
                    let line = match done {
                        Ok(d) => json!({"side": side, "q": q, "round": round, "right": bench.right(q, &d.answer, &tag).await, "seconds": seconds,
                            "calls": d.tools.len(), "refused": d.refused, "in": d.usage.input_tokens, "out": d.usage.output_tokens,
                            "answer": d.answer, "tools": d.tools}),
                        Err(e) => json!({"side": side, "q": q, "round": round, "right": false, "seconds": seconds, "error": e}),
                    };
                    println!("BENCH {line}");
                }
            }
        }
    })
    .await;
}
