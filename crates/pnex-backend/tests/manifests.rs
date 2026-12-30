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
        let (k, files, local) = kit::export(&mut org, "pump-watch", any, &wanted).unwrap();
        assert_eq!(k.spec.slots.len(), 1, "{:?}", k.spec.slots);
        let slot = k.spec.slots[0].name.clone();
        assert_eq!(
            (slot.as_str(), k.spec.slots[0].kind.as_str()),
            ("notifychannel", "NotifyChannel")
        );
        let text = &files[0].1;
        assert!(
            text.contains("${slot:notifychannel}") && !text.contains("Ops mail"),
            "{text}"
        );
        // The pump stays as written: the author makes it a param (D1598).
        assert_eq!(
            local,
            ["objects/rule.pump_silent.yaml: `condition.device_id`: `pump-1`"],
            "{local:?}"
        );
        assert!(kit::readme("pump-watch", &local).contains("## Before you share"));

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

/// A kit sent from a folder by `pnex kit install` is recorded (D1599): its next install
/// keeps the choices of the last one, and shows what the org changed since.
#[tokio::test(flavor = "multi_thread")]
#[serial]
async fn a_kit_from_a_folder_is_recorded_and_its_update_shows_changes() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-0000000000a1",
        "alice",
        "alice@example.com",
    );
    loco_rs::testing::request::request::<App, _, _>(move |s, ctx| async move {
        use sea_orm::ConnectionTrait;
        common::seed_catalogue(&ctx.db).await;
        let mine = call(&s, &alice, 0, "/api/v1/user-info", None).await.1["orgs"][0]["id"]
            .as_i64()
            .unwrap();
        let channel = json!({"kind": "smtp", "name": "Night desk", "enabled": true, "config": {
            "host": "127.0.0.1", "port": 2525, "tls": "none",
            "from": "pnex@example.com", "to": "team@example.com"}});
        let (code, desk) = call(&s, &alice, mine, "/api/v1/notify/channels", Some(channel)).await;
        assert!(code < 300, "{desk}");
        // `pump` has no default: every install sets it (D1597).
        let kit = "apiVersion: pnex.io/v1\nkind: Kit\nmetadata: { name: pump-watch }\nspec:\n  version: 1.0.0\n  pnex: '*'\n  slots: [{ name: ops, kind: NotifyChannel }]\n  params: [{ name: pump }, { name: minutes, default: 10 }]\n";
        let rule = "apiVersion: pnex.io/v1\nkind: Rule\nmetadata: { name: Pump silent }\nspec:\n  channel_id: \"${slot:ops}\"\n  condition: { kind: silence, device_id: \"${param:pump}\", silent_minutes: \"${param:minutes}\" }\n";
        let files = json!([
            {"path": "kit.yaml", "text": kit},
            {"path": "objects/rule.yaml", "text": rule},
        ]);
        let (query, install) = ("/api/v1/kits/folder/query", "/api/v1/kits/folder/install");

        let (code, e) = call(&s, &alice, mine, query, Some(json!({"files": [{"path": "kit.yaml", "text": "kind: Nope"}]}))).await;
        assert_eq!((code, e["error"].clone()), (422, json!("kit-folder-invalid")), "{e}");
        let first = json!({"files": files, "binds": {"ops": "Night desk"}});
        let (code, e) = call(&s, &alice, mine, query, Some(first)).await;
        assert_eq!((code, e["error"].clone()), (422, json!("kit-bind")), "{e}");
        assert!(e["description"].as_str().unwrap_or_default().contains("pump"), "{e}");

        let first = json!({"files": files, "binds": {"ops": "Night desk"}, "sets": {"pump": "pump-7", "minutes": 15}});
        let (code, plan) = call(&s, &alice, mine, query, Some(first.clone())).await;
        assert_eq!(code, 200, "{plan}");
        assert_eq!((plan["installed"].clone(), plan["objects"][0]["action"].clone()), (Value::Null, json!("create")), "{plan}");
        let (code, done) = call(&s, &alice, mine, install, Some(first)).await;
        assert_eq!((code, &done["tap"]), (200, &json!("folder")), "{done}");
        assert_eq!(done["commit"], plan["digest"], "{done}");

        // A person of the org raises the silence by hand, outside the kit.
        ctx.db
            .execute_unprepared("UPDATE rules SET condition = jsonb_set(condition, '{silent_minutes}', '30') WHERE name = 'Pump silent'")
            .await
            .unwrap();
        let next = json!({"files": [{"path": "kit.yaml", "text": kit.replace("1.0.0", "1.1.0")}, {"path": "objects/rule.yaml", "text": rule}]});
        let (code, plan) = call(&s, &alice, mine, query, Some(next.clone())).await;
        assert_eq!(code, 200, "{plan}");
        assert_eq!(plan["installed"], "1.0.0", "{plan}");
        assert_eq!(plan["binds"], json!({"ops": "Night desk"}), "the choices of the last install");
        assert_eq!(plan["sets"], json!({"pump": "pump-7", "minutes": 15}), "{plan}");
        let o = &plan["objects"][0];
        assert_eq!((o["action"].clone(), o["conflict"].clone()), (json!("update"), json!(true)), "{plan}");
        assert_eq!(o["lines"], json!(["spec.condition.silent_minutes: 30 -> 15"]), "{plan}");
        // Setting the value as a param keeps it: nothing is left to overwrite.
        let kept = json!({"files": next["files"], "sets": {"minutes": 30}});
        let (_, plan) = call(&s, &alice, mine, query, Some(kept.clone())).await;
        assert_eq!(plan["objects"][0]["action"], "unchanged", "{plan}");
        let (code, done) = call(&s, &alice, mine, install, Some(kept)).await;
        assert_eq!((code, &done["version"]), (200, &json!("1.1.0")), "{done}");

        // No org names a tap `folder`.
        let tap = json!({"name": "folder", "url": "https://git.example.com/kits.git"});
        let (code, e) = call(&s, &alice, mine, "/api/v1/kits/taps", Some(tap)).await;
        assert_eq!(code, 400, "{e}");
    })
    .await;
}

/// A throwaway cosign key pair (`cosign generate-key-pair`, private key deleted) and its
/// `sign-blob` of the digest of the kit below.
const TAP_KEY: &str = "-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEzW238kXp4260pQkOE8aCeXvUMFr+
qXOKQTNJAsoOpgeyTdMS2/4QEGQepnvZkyAaXoX//6PaU6cPFwQ0BpjIhA==
-----END PUBLIC KEY-----
";
const TAP_SIG: &str = "MEUCIQC1v/EmkYm0bWSHJJU+4AewpInenrkYRdQsz8JjAcfFegIgCp5Nv7cyEYkesECp7GpWyDaZQjoSiuoCw9EPmmKSgSE=";

async fn send(
    s: &TestServer,
    token: &str,
    org: i64,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let req = match method {
        "GET" => s.get(path),
        "POST" => s.post(path),
        "PATCH" => s.patch(path),
        "DELETE" => s.delete(path),
        other => panic!("{other}"),
    };
    let req = match body {
        Some(b) => req.json(&b),
        None => req,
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
async fn a_tap_of_the_org_lists_its_kits_with_their_signature() {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::remove_var(pnex_backend::services::hub::ENV) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-0000000000a1",
        "alice",
        "alice@example.com",
    );
    let bob = common::valid_token(
        &base,
        "00000000-0000-0000-0000-0000000000b2",
        "bob",
        "bob@example.com",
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
        let _ = call(&s, &bob, 0, "/api/v1/user-info", None).await;
        common::join_org(&s, &alice, &bob, mine, "bob@example.com", "member").await;
        let channel = json!({"kind": "smtp", "name": "Night desk", "enabled": true, "config": {
            "host": "127.0.0.1", "port": 2525, "tls": "none",
            "from": "pnex@example.com", "to": "team@example.com"}});
        let (code, desk) = call(&s, &alice, mine, "/api/v1/notify/channels", Some(channel)).await;
        assert!(code < 300, "{desk}");

        let taps = "/api/v1/kits/taps";
        let url = "https://git.example.com/ops/kits";
        let tap = json!({"name": "ops", "url": url, "public_key": TAP_KEY});
        let (code, _) = send(&s, &bob, mine, "POST", taps, Some(tap.clone())).await;
        assert_eq!(code, 403, "a member adds no tap");
        for (wrong, field) in [
            (json!({"name": "hub", "url": url}), "name"),
            (json!({"name": "ops", "url": "http://git.example.com/ops/kits"}), "url"),
            (json!({"name": "ops", "url": url, "public_key": "not a key"}), "public_key"),
        ] {
            let (code, e) = send(&s, &alice, mine, "POST", taps, Some(wrong)).await;
            assert_eq!((code, &e["errors"]["fields"][field]), (400, &json!("invalid")), "{e}");
        }
        let (code, made) = send(&s, &alice, mine, "POST", taps, Some(tap.clone())).await;
        assert_eq!((code, &made["token_set"]), (201, &json!(false)), "{made}");
        let (_, list) = send(&s, &bob, mine, "GET", taps, None).await;
        let names: Vec<&str> = list["results"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["hub", "ops"]);
        assert_eq!(list["results"][0]["builtin"], true);
        let (code, e) = send(&s, &alice, mine, "POST", taps, Some(tap)).await;
        assert_eq!((code, e["error"].clone()), (409, json!("kit-tap-taken")), "{e}");

        let kit = "apiVersion: pnex.io/v1\nkind: Kit\nmetadata: { name: pump-watch }\nspec:\n  version: 1.0.0\n  pnex: '*'\n  slots: [{ name: ops, kind: NotifyChannel }]\n  params: [{ name: minutes, default: 10 }]\n";
        let rule = "apiVersion: pnex.io/v1\nkind: Rule\nmetadata: { name: Pump silent }\nspec:\n  channel_id: \"${slot:ops}\"\n  condition: { kind: silence, device_id: pump-1, silent_minutes: \"${param:minutes}\" }\n";
        let readme = "# Pump watch\n\nTells when a pump goes silent.";
        let files = |dir: &str, sig: Option<&str>, readme: &str| {
            let mut f = vec![
                (format!("kits/{dir}/kit.yaml"), kit.replace("pump-watch", dir).into_bytes()),
                (format!("kits/{dir}/README.md"), readme.as_bytes().to_vec()),
                (format!("kits/{dir}/objects/rule.yaml"), rule.as_bytes().to_vec()),
            ];
            if let Some(sig) = sig {
                f.push((format!("kits/{dir}/kit.sig"), sig.as_bytes().to_vec()));
            }
            f
        };
        let mut all = files("pump-watch", Some(TAP_SIG), readme);
        // The same signature on another kit: what the CI signed is not this.
        all.extend(files("tampered", Some(TAP_SIG), readme));
        all.extend(files("plain", None, readme));
        pnex_backend::services::hub::hold(url, "c1", all);

        let (code, list) = call(&s, &alice, mine, "/api/v1/kits?tap=ops", None).await;
        assert_eq!(code, 200, "{list}");
        let state = |name: &str| {
            list["results"].as_array().unwrap().iter().find(|k| k["name"] == name).map(|k| (k["tap"].clone(), k["signature"].clone())).unwrap()
        };
        assert_eq!(state("pump-watch"), (json!("ops"), json!("verified")));
        assert_eq!(state("tampered").1, json!("invalid"));
        assert_eq!(state("plain").1, json!("unsigned"));

        let (code, e) = call(&s, &alice, mine, "/api/v1/kits/tampered/install", Some(json!({"commit": "c1", "tap": "ops", "binds": {"ops": "Night desk"}}))).await;
        assert_eq!((code, e["error"].clone()), (422, json!("kit-signature")), "{e}");
        let body = json!({"commit": "c1", "tap": "ops", "binds": {"ops": "Night desk"}});
        let (code, done) = call(&s, &alice, mine, "/api/v1/kits/pump-watch/install", Some(body)).await;
        assert_eq!((code, &done["tap"]), (200, &json!("ops")), "{done}");
        let (code, e) = call(&s, &alice, mine, "/api/v1/kits?tap=nope", None).await;
        assert_eq!((code, e["error"].clone()), (404, json!("kit-tap-none")), "{e}");

        // What the install wrote goes back out as a kit: the channel it does not hold is a slot.
        let share = "/api/v1/kits/share";
        let objects = json!([{"kind": "Rule", "name": "Pump silent"}]);
        let (code, e) = send(&s, &alice, mine, "POST", share, Some(json!({"name": "Bad Name", "objects": objects}))).await;
        assert_eq!((code, &e["errors"]["fields"]["name"]), (400, &json!("invalid")), "{e}");
        let (code, e) = send(&s, &alice, mine, "POST", share, Some(json!({"name": "pump-out", "objects": [{"kind": "Nope", "name": "x"}]}))).await;
        assert_eq!(code, 400, "{e}");
        let (code, e) = send(&s, &alice, mine, "POST", share, Some(json!({"name": "pump-out", "objects": [{"kind": "Rule", "name": "Nobody"}]}))).await;
        assert_eq!((code, e["error"].clone()), (404, json!("manifest-none")), "{e}");
        let res = s
            .post(share)
            .json(&json!({"name": "pump-out", "objects": objects}))
            .add_header("Authorization", format!("Bearer {alice}"))
            .add_header("X-Org-Id", mine.to_string())
            .await;
        assert_eq!(res.status_code().as_u16(), 200, "{}", res.text());
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(res.as_bytes().to_vec())).unwrap();
        let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["pump-out/README.md", "pump-out/kit.yaml", "pump-out/objects/rule.pump_silent.yaml"]);
        let mut text = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("pump-out/kit.yaml").unwrap(), &mut text).unwrap();
        assert!(text.contains("kind: NotifyChannel"), "{text}");
        // A key that holds kits:share is still no person: what leaves the org is chosen by one.
        let (_, sa) = send(&s, &alice, mine, "POST", "/api/v1/iam/service-accounts", Some(json!({"name": "sharer"}))).await;
        let sa_id = sa["id"].as_str().unwrap().to_string();
        let expires = (chrono::Utc::now() + chrono::Duration::days(30)).to_rfc3339();
        let (_, key) = send(&s, &alice, mine, "POST", &format!("/api/v1/iam/service-accounts/{sa_id}/keys"), Some(json!({"expires_at": expires}))).await;
        let (code, _) = send(&s, &alice, mine, "POST", "/api/v1/iam/assignments", Some(json!({"service_account_id": sa_id, "managed_role": "member"}))).await;
        assert_eq!(code, 201);
        let secret = key["secret"].as_str().unwrap().to_string();
        let (code, e) = send(&s, &secret, mine, "POST", share, Some(json!({"name": "pump-out", "objects": objects}))).await;
        assert_eq!((code, e["error"].clone()), (403, json!("access-denied")), "{e}");

        // The org turns the hub of the platform off for itself, not for others.
        let hub = "/api/v1/kits/taps/hub";
        let (code, _) = send(&s, &bob, mine, "PATCH", hub, Some(json!({"enabled": false}))).await;
        assert_eq!(code, 403);
        let (code, _) = send(&s, &alice, mine, "PATCH", hub, Some(json!({"enabled": false}))).await;
        assert_eq!(code, 200);
        let (code, e) = call(&s, &alice, mine, "/api/v1/kits", None).await;
        assert_eq!((code, e["error"].clone()), (503, json!("kit-hub-off")), "{e}");
        let (code, _) = send(&s, &alice, mine, "DELETE", hub, None).await;
        assert_eq!(code, 400, "hub is turned off, never removed");
        let (code, _) = send(&s, &alice, mine, "DELETE", "/api/v1/kits/taps/ops", None).await;
        assert_eq!(code, 204);
        let (_, list) = send(&s, &bob, mine, "GET", taps, None).await;
        assert_eq!(list["results"].as_array().map(Vec::len), Some(1), "{list}");
        assert_eq!(list["results"][0]["enabled"], false, "{list}");
    })
    .await;
}
