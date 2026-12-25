//! `GET /api/v1/manifests/{kind}/{name}` (D1356): an object as the YAML `pnex apply` takes,
//! read with the caller's rights.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL).

mod common;

use axum_test::TestServer;
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;

async fn call(
    s: &TestServer,
    token: &str,
    org: i64,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let req = match &body {
        Some(b) => s.post(path).json(b),
        None => s.get(path),
    };
    let res = req
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .await;
    let body = serde_json::from_slice(res.as_bytes()).unwrap_or(Value::Null);
    (res.status_code().as_u16(), body)
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn an_object_is_read_as_a_manifest_with_the_rights_of_the_caller() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let token =
        |id: &str, name: &str| common::valid_token(&base, id, name, &format!("{name}@example.com"));
    let alice = token("00000000-0000-0000-0000-00000000000a", "alice");
    let bob = token("00000000-0000-0000-0000-00000000000b", "bob");
    loco_rs::testing::request::request::<App, _, _>(move |s, ctx| async move {
        common::seed_catalogue(&ctx.db).await;
        let (_, info) = call(&s, &alice, 0, "/api/v1/user-info", None).await;
        let org = info["orgs"][0]["id"].as_i64().expect("personal org");
        let org_name = info["orgs"][0]["name"].clone();
        let (_, info) = call(&s, &bob, 0, "/api/v1/user-info", None).await;
        let other = info["orgs"][0]["id"].as_i64().expect("personal org");

        let secret = json!({ "name": "erp-password", "value": "hunter2" });
        let (code, secret) = call(&s, &alice, org, "/api/v1/secrets", Some(secret)).await;
        assert!(code < 300, "{secret}");
        let connector = json!({
            "name": "erp", "kind": "postgres", "host": "localhost", "port": 5432,
            "database": "erp", "username": "reader", "tls": false,
            "password": { "secret_id": secret["id"] },
        });
        let (code, made) = call(&s, &alice, org, "/api/v1/connectors", Some(connector)).await;
        assert!(code < 300, "{made}");

        let by_id = format!(
            "/api/v1/manifests/Connector/{}",
            made["id"].as_str().unwrap()
        );
        let (code, read) = call(&s, &alice, org, &by_id, None).await;
        assert_eq!(code, 200, "{read}");
        assert_eq!(read["name"], "erp");
        let text = read["document"].as_str().unwrap();
        assert!(
            text.contains("kind: Connector") && text.contains("secret: erp-password"),
            "{text}"
        );
        assert!(!text.contains("hunter2"), "{text}");
        assert!(text.contains("port: 5432\n"), "{text}");
        let inject = json!({ "id": "n1", "kind": "inject", "config": { "repeat_secs": 0.5, "payload": { "k": 1 } } });
        let flow = json!({ "name": "Night check", "graph": { "nodes": [inject] } });
        let (code, flow) = call(&s, &alice, org, "/api/v1/flows", Some(flow)).await;
        assert!(code < 300, "{flow}");
        let path = "/api/v1/manifests/Flow/night_check";
        let (_, flow) = call(&s, &alice, org, path, None).await;
        let flow = flow["document"].as_str().unwrap();
        assert!(
            flow.contains("repeat_secs: 0.5\n") && flow.contains("k: 1\n"),
            "{flow}"
        );
        let metadata = |text: &str| serde_saphyr::from_str::<Value>(text).unwrap()["metadata"].clone();
        assert_eq!(metadata(flow)["org"], org_name);
        // Its name does as well, and gives the same file.
        let (_, named) = call(&s, &alice, org, "/api/v1/manifests/Connector/erp", None).await;
        assert_eq!(named, read);

        let none = |(code, e): (u16, Value)| {
            assert_eq!(
                (code, e["error"].as_str()),
                (404, Some("manifest-none")),
                "{e}"
            );
        };
        // Another org does not find it, and its own is the only one a member reads.
        none(call(&s, &bob, other, &by_id, None).await);
        let (code, e) = call(&s, &bob, org, &by_id, None).await;
        assert_eq!(code, 403, "{e}");
        none(call(&s, &alice, org, "/api/v1/manifests/Nothing/erp", None).await);
        none(call(&s, &alice, org, "/api/v1/manifests/Connector/nope", None).await);
        assert_eq!(s.get(&by_id).await.status_code().as_u16(), 401);
    })
    .await;
}

/// A kit exported from one organisation installs in another (hub.md): the channel it
/// names becomes a slot, which the second organisation binds to its own channel.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_kit_moves_objects_to_another_organisation() {
    use pnex_manifests::kit::{self, semver::VersionReq};
    use pnex_manifests::{documents, Contract, Org};
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let token =
        |id: &str, name: &str| common::valid_token(&base, id, name, &format!("{name}@example.com"));
    let alice = token("00000000-0000-0000-0000-00000000000a", "alice");
    let bob = token("00000000-0000-0000-0000-00000000000b", "bob");
    loco_rs::testing::request::request::<App, _, _>(move |s, ctx| async move {
        common::seed_catalogue(&ctx.db).await;
        let org_of = |info: Value| info["orgs"][0]["id"].as_i64().expect("personal org");
        let mine = org_of(call(&s, &alice, 0, "/api/v1/user-info", None).await.1);
        let theirs = org_of(call(&s, &bob, 0, "/api/v1/user-info", None).await.1);
        let channel = |name: &str| {
            json!({"kind": "smtp", "name": name, "enabled": true, "config": {
            "host": "127.0.0.1", "port": 2525, "tls": "none",
            "from": "pnex@example.com", "to": "team@example.com"}})
        };
        let path = "/api/v1/notify/channels";
        let (code, ops) = call(&s, &alice, mine, path, Some(channel("Ops mail"))).await;
        assert!(code < 300, "{ops}");
        let (code, desk) = call(&s, &bob, theirs, path, Some(channel("Night desk"))).await;
        assert!(code < 300, "{desk}");
        let rule = json!({"name": "Pump silent", "channel_id": ops["id"], "condition": {
            "kind": "silence", "device_id": "pump-1", "silent_minutes": 10}});
        let (code, r) = call(&s, &alice, mine, "/api/v1/rules", Some(rule)).await;
        assert!(code < 300, "{r}");

        let contract = Contract::new(
            serde_json::from_str(include_str!("../../../docs/contracts/openapi.json")).unwrap(),
        );
        let handle = tokio::runtime::Handle::current();
        // The engine is synchronous: each of its calls plays one request on the test server.
        let sync = |token: String, org: i64| {
            let (s, handle) = (&s, handle.clone());
            move |m: axum::http::Method, p: &str, b: Option<&Value>| -> anyhow::Result<Value> {
                tokio::task::block_in_place(|| {
                    handle.block_on(async {
                        let req = match (m.as_str(), b) {
                            ("GET", _) => s.get(p),
                            ("DELETE", _) => s.delete(p),
                            ("PUT", Some(b)) => s.put(p).json(b),
                            ("PATCH", Some(b)) => s.patch(p).json(b),
                            (_, b) => s.post(p).json(&b.cloned().unwrap_or(Value::Null)),
                        };
                        let res = req
                            .add_header("Authorization", format!("Bearer {token}"))
                            .add_header("X-Org-Id", org.to_string())
                            .await;
                        let body = serde_json::from_slice(res.as_bytes()).unwrap_or(Value::Null);
                        match res.status_code().is_success() {
                            true => Ok(body),
                            false => anyhow::bail!("{} {p}: {body}", res.status_code()),
                        }
                    })
                })
            }
        };
        let mut from = sync(alice.clone(), mine);
        let mut org = Org::new(contract.clone(), &mut from);
        let any = VersionReq::parse(">=0.0.0").unwrap();
        let wanted = [("Rule".to_string(), "Pump silent".to_string())];
        let (k, files) = kit::export(&mut org, "pump-watch", any, &wanted).unwrap();
        assert_eq!(k.spec.slots.len(), 1, "{:?}", k.spec.slots);
        let slot = k.spec.slots[0].name.clone();
        assert_eq!(
            (slot.as_str(), k.spec.slots[0].kind.as_str()),
            ("notifychannel_ops_mail", "NotifyChannel")
        );
        let text = &files[0].1;
        assert!(
            text.contains("${slot:notifychannel_ops_mail}") && !text.contains("Ops mail"),
            "{text}"
        );

        let mut docs = Vec::new();
        for (file, text) in &files {
            let found = documents(&contract, text).unwrap();
            docs.extend(found.into_iter().map(|d| (file.clone(), d)));
        }
        kit::check(&contract, &k, &docs).unwrap();
        let binds = std::collections::BTreeMap::from([(slot, "Night desk".to_string())]);
        let texts = kit::render(&k, &docs, &binds, &Default::default()).unwrap();
        let docs: Vec<_> = texts
            .iter()
            .flat_map(|(f, t)| {
                documents(&contract, t)
                    .unwrap()
                    .into_iter()
                    .map(|d| (f.clone(), d))
            })
            .collect();
        let mut to = sync(bob.clone(), theirs);
        let mut org = Org::new(contract.clone(), &mut to);
        pnex_manifests::apply(&mut org, &docs, &mut |_| {}).unwrap();

        let (_, rules) = call(&s, &bob, theirs, "/api/v1/rules", None).await;
        let made = &rules["results"][0];
        assert_eq!(
            (made["name"].as_str(), made["channel_id"].clone()),
            (Some("Pump silent"), desk["id"].clone()),
            "{rules}"
        );
    })
    .await;
}

/// A kit of the hub installs from the Kits page (hub.md §3.8, D1518): each slot bound to
/// an object of the org, with the rights of the person, and the install is recorded.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_kit_of_the_hub_installs_with_the_rights_of_the_person() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::remove_var(pnex_backend::services::hub::ENV) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-0000000000a1",
        "alice",
        "alice@example.com",
    );
    loco_rs::testing::request::request::<App, _, _>(move |s, ctx| async move {
        use sea_orm::ConnectionTrait;
        common::seed_catalogue(&ctx.db).await;
        ctx.db
            .execute_unprepared("DELETE FROM system_settings WHERE key = 'hub'")
            .await
            .unwrap();
        let mine = call(&s, &alice, 0, "/api/v1/user-info", None).await.1["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let channel = json!({"kind": "smtp", "name": "Night desk", "enabled": true, "config": {
            "host": "127.0.0.1", "port": 2525, "tls": "none",
            "from": "pnex@example.com", "to": "team@example.com"}});
        let (code, desk) = call(&s, &alice, mine, "/api/v1/notify/channels", Some(channel)).await;
        assert!(code < 300, "{desk}");
        let kit = "apiVersion: pnex.io/v1\nkind: Kit\nmetadata: { name: pump-watch }\nspec:\n  version: 1.0.0\n  pnex: '*'\n  slots: [{ name: ops, kind: NotifyChannel }]\n  params: [{ name: minutes, default: 10 }]\n";
        let rule = "apiVersion: pnex.io/v1\nkind: Rule\nmetadata: { name: Pump silent }\nspec:\n  channel_id: \"${slot:ops}\"\n  condition: { kind: silence, device_id: pump-1, silent_minutes: \"${param:minutes}\" }\n";
        pnex_backend::services::hub::hold(
            pnex_backend::services::hub::PUBLIC,
            "c0ffee",
            vec![
                ("kits/pump-watch/kit.yaml".into(), kit.as_bytes().to_vec()),
                ("kits/pump-watch/README.md".into(), b"# Pump watch\n\nTells when a pump goes silent.".to_vec()),
                ("kits/pump-watch/objects/rule.yaml".into(), rule.as_bytes().to_vec()),
            ],
        );

        let (code, list) = call(&s, &alice, mine, "/api/v1/kits", None).await;
        assert_eq!(code, 200, "{list}");
        assert_eq!(list["results"][0]["description"], "Tells when a pump goes silent.");
        let (code, one) = call(&s, &alice, mine, "/api/v1/kits/pump-watch", None).await;
        assert_eq!(code, 200, "{one}");
        assert_eq!(one["slots"][0]["choices"], json!(["Night desk"]), "{one}");
        assert_eq!(one["objects"][0]["name"], "Pump silent");
        let yaml = one["objects"][0]["yaml"].as_str().unwrap_or_default();
        assert!(yaml.contains("${slot:ops}") && yaml.contains("kind: Rule"), "{yaml}");

        let path = "/api/v1/kits/pump-watch/install";
        let (code, e) = call(&s, &alice, mine, path, Some(json!({"commit": "old"}))).await;
        assert_eq!((code, e["error"].clone()), (409, json!("kit-changed")), "{e}");
        let (code, e) = call(&s, &alice, mine, path, Some(json!({"commit": "c0ffee"}))).await;
        assert_eq!((code, e["error"].clone()), (422, json!("kit-bind")), "{e}");
        let body = json!({"commit": "c0ffee", "binds": {"ops": "Night desk"}, "sets": {"minutes": 15}});
        let (code, done) = call(&s, &alice, mine, path, Some(body)).await;
        assert_eq!(code, 200, "{done}");
        assert_eq!(done["commit"], "c0ffee");

        let (_, rules) = call(&s, &alice, mine, "/api/v1/rules", None).await;
        let r = rules["results"].as_array().unwrap().iter().find(|r| r["name"] == "Pump silent").expect("rule written");
        assert_eq!(r["channel_id"], desk["id"], "{r}");
        assert_eq!(r["condition"]["silent_minutes"], 15, "{r}");
        let (code, installs) = call(&s, &alice, mine, "/api/v1/kits/installs", None).await;
        assert_eq!(code, 200, "{installs}");
        assert_eq!(installs["results"][0]["kit"], "pump-watch");
        assert_eq!(installs["results"][0]["installed_by_name"].is_null(), false, "{installs}");
    })
    .await;
}
