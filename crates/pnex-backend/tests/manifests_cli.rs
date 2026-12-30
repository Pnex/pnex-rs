//! The `pnex` binary against a real server: YAML files applied, compared,
//! printed and deleted (api.md §3.5).
//!
//! Requires PostgreSQL (TEST_DATABASE_URL) and the binary:
//! `cargo build -p pnex-cli`, then `PNEX_CLI=target/debug/pnex cargo test
//! -p pnex-backend --test manifests_cli -- --ignored`.

mod common;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use pnex_backend::app::App;
use sea_orm::ConnectionTrait;
use serial_test::serial;

const FILES: &[(&str, &str)] = &[
    // Read first, resolved last: it names the channel and the secret of the files below.
    (
        "a-connector.yaml",
        "kind: Connector
metadata: { name: erp }
spec:
  kind: postgres
  host: localhost
  port: 5432
  database: erp
  username: reader
  tls: false
  password: { secret: erp-password }
",
    ),
    (
        "chart.yaml",
        "kind: Chart
metadata: { name: sales }
spec:
  name: Sales # shown on the page
  data: { query: { sql: \"SELECT 1 AS a\" } }
  echarts: { series: [{ type: bar, encode: { x: a } }] }
",
    ),
    (
        "dashboard.yaml",
        "kind: Dashboard\nmetadata: { name: workshop }\nspec: { name: Atelier n°1 }\n",
    ),
    (
        "flow.yaml",
        "kind: Flow
metadata: { name: night_check }
spec:
  name: Night check
  graph:
    nodes:
      - id: n1
        kind: inject
        config: { repeat_secs: 60.0, payload: { k: 1 } }
        outputs: [{ port: 0, targets: [n2] }]
      - id: n2
        kind: outpost_read
        config:
          outpost: client-a
          read: pods
          version: 1
          params: { namespace: $msg.payload.ns, limit: 5 }
          case_key: $msg.payload.id
          on_error: passthrough
",
    ),
    (
        "function.yaml",
        "kind: Function
metadata: { name: double }
spec:
  name: Double
  language: js
  code: |
    // twice
    function handle(i, m) { return i; }
",
    ),
    (
        "nested/more.yml",
        "kind: Folder
metadata: { name: line_1 }
spec: { name: Line 1 }
---
apiVersion: pnex.io/v1
kind: Team
metadata: { name: Night shift }
spec: { description: Nights }
---
apiVersion: pnex.io/v1
kind: Tour
metadata: { name: visit }
spec: { name: Visit }
---
apiVersion: pnex.io/v1
kind: MapPoint
metadata: { name: gate }
spec: { label: Gate, latitude: 48.85, longitude: 2 }
---
apiVersion: pnex.io/v1
kind: Instruction
metadata: { name: polite-mail }
spec: { kind: skill, description: How to write, body: Be short. }
",
    ),
    (
        "secret.yaml",
        "kind: Secret
metadata: { name: erp-password }
spec: { description: ERP reader, value: hunter2 }
",
    ),
];

struct Cli {
    home: PathBuf,
}

impl Cli {
    /// Output of a command and whether it succeeded.
    async fn run(&self, org: i64, args: &[&str]) -> (bool, String) {
        let mut cmd = std::process::Command::new(std::env::var("PNEX_CLI").expect("PNEX_CLI"));
        cmd.env("XDG_CONFIG_HOME", &self.home)
            .arg("--org")
            .arg(org.to_string())
            .args(args);
        let out = tokio::task::spawn_blocking(move || cmd.output().expect("pnex runs"))
            .await
            .unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(text).unwrap())
    }

    async fn ok(&self, org: i64, args: &[&str]) -> String {
        let (ok, out) = self.run(org, args).await;
        assert!(ok, "pnex {args:?}: {out}");
        assert!(!out.contains("hunter2"), "a secret is shown: {out}");
        out
    }
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A server of its own, a signed-in CLI and the personal org.
async fn start() -> (Cli, i64) {
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let token = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let boot = loco_rs::testing::request::boot_test::<App>().await.unwrap();
    let db = boot.app_context.db.clone();
    common::seed_catalogue(&db).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let service = boot
        .router
        .unwrap()
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await });

    let home = std::env::temp_dir().join(format!("pnex-manifests-{}", std::process::id()));
    write(
        &home,
        "pnex/session.json",
        &serde_json::json!({"url": url, "org": null, "access_token": token,
            "refresh_token": "none", "expires_at": 4_000_000_000_u64})
        .to_string(),
    );
    let http = reqwest::Client::new();
    let info: serde_json::Value = http
        .get(format!("{url}/api/v1/user-info"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let org = info["orgs"][0]["id"].as_i64().expect("personal org");
    // A checked speech model, which has no manifest: its files are not needed here.
    db.execute_unprepared(&format!(
        "SET LOCAL session_replication_role = replica; \
         INSERT INTO ml_models (id, org_id, name, task, asset_id, check_status, source_ref) \
         VALUES ('00000000-0000-0000-0000-0000000000a5', {org}, 'FR', 'asr', \
                 gen_random_uuid(), 'valid', 'test')"
    ))
    .await
    .unwrap();
    (Cli { home }, org)
}

/// One file of each kind the first test does not create, named in the order they need
/// each other.
fn fixtures() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/manifests");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().path())
        .map(|p| {
            (
                p.to_str().unwrap().to_string(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn every_kind_has_an_example() {
    let mut all: String = FILES.iter().map(|(_, text)| *text).collect();
    fixtures().iter().for_each(|(_, text)| all += text);
    for k in pnex_api_contract::kinds::KINDS {
        assert!(
            all.contains(&format!("kind: {}\n", k.kind)),
            "add a file of kind {} to tests/fixtures/manifests",
            k.kind
        );
    }
}

/// Each kind is created, applied again, printed, applied as printed, then deleted.
#[tokio::test(flavor = "multi_thread")]
#[serial]
#[ignore = "needs the pnex binary: set PNEX_CLI"]
async fn every_kind_goes_round() {
    let (cli, org) = start().await;
    let files = fixtures();
    let mut wrong = Vec::new();
    for (file, text) in &files {
        let secret = text.contains("kind: Secret\n");
        let (ok, out) = cli.run(org, &["apply", "-f", file, "--yes"]).await;
        if !ok || !out.contains(": created") {
            wrong.push(format!("create {file}: {out}"));
            continue;
        }
        let (ok, out) = cli.run(org, &["apply", "-f", file, "--yes"]).await;
        if !ok || !(secret || out.contains(": unchanged")) {
            let (_, diff) = cli.run(org, &["diff", "-f", file]).await;
            wrong.push(format!("again {file}: {out}{diff}"));
        }
        let kind = text.split("kind: ").nth(1).unwrap().lines().next().unwrap();
        let (ok, printed) = cli.run(org, &["get", kind]).await;
        write(&cli.home, "printed.yaml", &printed);
        let path = cli.home.join("printed.yaml");
        let path = path.to_str().unwrap();
        let (applied, out) = cli.run(org, &["apply", "-f", path, "--yes"]).await;
        // A secret is printed without its value: nothing to apply.
        if !ok || !secret && (!applied || out.contains(": updated") || out.contains(": created")) {
            let (_, diff) = cli.run(org, &["diff", "-f", path]).await;
            wrong.push(format!("printed {file}: {printed}{out}{diff}"));
        }
        if printed.contains("hunter2") || out.contains("hunter2") {
            wrong.push(format!("secret shown {file}"));
        }
    }
    for (file, _) in files.iter().rev() {
        let (ok, out) = cli.run(org, &["delete", "-f", file, "--yes"]).await;
        if !ok || !out.contains(": deleted") {
            wrong.push(format!("delete {file}: {out}"));
        }
    }
    std::fs::remove_dir_all(&cli.home).unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[tokio::test(flavor = "multi_thread")]
#[serial]
#[ignore = "needs the pnex binary: set PNEX_CLI"]
async fn files_are_applied_compared_and_deleted() {
    let (cli, org) = start().await;
    let home = cli.home.clone();
    let files = home.join("files");
    for (name, text) in FILES {
        write(&files, name, &format!("apiVersion: pnex.io/v1\n{text}"));
    }
    let all = files.to_str().unwrap();

    // Every kind is read, on an org that has none or only what it was given.
    let mut unread = Vec::new();
    for k in pnex_api_contract::kinds::KINDS {
        let (ok, out) = cli.run(org, &["get", k.kind]).await;
        if !ok {
            unread.push(out);
        }
    }
    assert!(unread.is_empty(), "{}", unread.join("\n"));

    let (ok, refused) = cli.run(org, &["apply", "-f", all]).await;
    assert!(!ok && refused.contains("--yes"), "{refused}");
    assert!(cli
        .ok(org, &["diff", "-f", all])
        .await
        .contains("Flow night_check: to create"));

    let out = cli.ok(org, &["apply", "-f", all, "--yes"]).await;
    assert_eq!(out.matches(": created").count(), 11, "{out}");

    // Again: nothing to write but the secret, which no read gives back.
    let out = cli.ok(org, &["apply", "-f", all, "--yes"]).await;
    assert_eq!(out.matches(": unchanged").count(), 10, "{out}");
    assert!(out.contains("Secret erp-password: updated"), "{out}");

    let secret = cli.ok(org, &["get", "Secret"]).await;
    assert!(secret.contains("ERP reader"), "{secret}");

    // What `get` prints applies as it is, and changes nothing.
    let mut printed = String::new();
    for kind in [
        "Connector",
        "Chart",
        "Dashboard",
        "Flow",
        "Function",
        "Folder",
        "Team",
        "Tour",
        "MapPoint",
        "Instruction",
    ] {
        printed += &cli.ok(org, &["get", kind]).await;
    }
    assert!(printed.contains("# shown on the page"), "{printed}");
    assert!(printed.contains("secret: erp-password"), "{printed}");
    write(&home, "printed.yaml", &printed);
    let again = home.join("printed.yaml");
    let again = again.to_str().unwrap();
    let out = cli.ok(org, &["apply", "-f", again, "--yes"]).await;
    assert!(
        !out.contains(": updated") && !out.contains(": created"),
        "{out}"
    );

    // One line changed in a file changes one object, and `diff` shows that line.
    let function = files.join("function.yaml");
    let text = std::fs::read_to_string(&function).unwrap();
    std::fs::write(&function, text.replace("// twice", "// two times")).unwrap();
    let out = cli.ok(org, &["diff", "-f", all]).await;
    assert!(out.contains("+ // two times"), "{out}");
    let out = cli.ok(org, &["apply", "-f", all, "--yes"]).await;
    assert!(out.contains("Function double: updated"), "{out}");

    // `org` in a file wins over `--org`, and one launch may hold several organisations.
    let body = r#"{"name": "Second: site"}"#;
    cli.ok(
        org,
        &["raw", "POST", "/api/v1/orgs", "--body", body, "--yes"],
    )
    .await;
    let file = |name: &str, metadata: &str| {
        let text = format!(
            "apiVersion: pnex.io/v1\nkind: Taxonomy\nmetadata: {metadata}\nspec: {{ description: d }}\n"
        );
        write(&home.join("orgs"), name, &text);
    };
    file("a.yaml", "{ name: here }");
    file("b.yaml", "{ name: there, org: 'Second: site' }");
    file("c.yaml", "{ name: nowhere, org: Third }");
    let orgs = home.join("orgs");
    let orgs = orgs.to_str().unwrap();
    let (ok, out) = cli.run(org, &["apply", "-f", orgs]).await;
    assert!(
        !ok && out.contains("`Third`") && !out.contains("created"),
        "{out}"
    );
    std::fs::remove_file(home.join("orgs/c.yaml")).unwrap();
    let out = cli.ok(org, &["apply", "-f", orgs]).await;
    assert_eq!(out.matches(": created").count(), 2, "{out}");
    assert!(out.contains("Organisation Second: site:"), "{out}");
    assert!(out.contains("Files without `org`:"), "{out}");
    let here = cli.ok(org, &["get", "Taxonomy"]).await;
    assert!(
        here.contains("name: here") && !here.contains("name: there"),
        "{here}"
    );
    assert!(here.contains("  org: "), "{here}");
    let out = cli.ok(org, &["delete", "-f", orgs, "--yes"]).await;
    assert_eq!(out.matches(": deleted").count(), 2, "{out}");

    // Nothing is deleted without being asked.
    let (ok, out) = cli.run(org, &["delete", "-f", all]).await;
    assert!(!ok && out.contains("--yes"), "{out}");
    // The connector goes before its secret: files are read in order.
    let out = cli.ok(org, &["delete", "-f", all, "--yes"]).await;
    assert_eq!(out.matches(": deleted").count(), 11, "{out}");
    let out = cli.ok(org, &["delete", "-f", all, "--yes"]).await;
    assert_eq!(out.matches(": not there").count(), 11, "{out}");
    std::fs::remove_dir_all(&home).unwrap();
}

/// `pnex kit install` of a folder is recorded (D1599): the next install keeps the params
/// of the last one, and stops before it writes over a change of the organisation.
#[tokio::test(flavor = "multi_thread")]
#[serial]
#[ignore = "needs the pnex binary: set PNEX_CLI"]
async fn a_kit_from_a_folder_stops_before_a_change_of_the_org() {
    let (cli, org) = start().await;
    let dir = cli.home.join("pump-watch");
    write(
        &dir,
        "kit.yaml",
        "apiVersion: pnex.io/v1\nkind: Kit\nmetadata: { name: pump-watch }\nspec:\n  version: 1.0.0\n  pnex: '*'\n  params: [{ name: pump }, { name: minutes, default: 10 }]\n",
    );
    write(
        &dir,
        "objects/rule.yaml",
        "apiVersion: pnex.io/v1\nkind: Rule\nmetadata: { name: Pump silent }\nspec:\n  condition: { kind: silence, device_id: \"${param:pump}\", silent_minutes: \"${param:minutes}\" }\n",
    );
    let kit = dir.to_str().unwrap();

    let (ok, out) = cli.run(org, &["kit", "install", kit]).await;
    assert!(!ok && out.contains("pump"), "a required param: {out}");
    let out = cli
        .ok(
            org,
            &["kit", "install", kit, "--set", "pump=pump-7", "--yes"],
        )
        .await;
    assert!(
        out.contains("Rule Pump silent: create") && out.contains("recorded"),
        "{out}"
    );

    // A person of the org raises the silence by hand, outside the kit.
    let edit = cli.home.join("edit.yaml");
    std::fs::write(&edit, "apiVersion: pnex.io/v1\nkind: Rule\nmetadata: { name: Pump silent }\nspec:\n  condition: { kind: silence, device_id: pump-7, silent_minutes: 30 }\n").unwrap();
    cli.ok(org, &["apply", "-f", edit.to_str().unwrap(), "--yes"])
        .await;

    // A rule always needs --yes: it must not let the install write over the change.
    let (ok, out) = cli.run(org, &["kit", "install", kit, "--yes"]).await;
    assert!(!ok, "{out}");
    assert!(
        out.contains("silent_minutes: 30 -> 10") && out.contains("--overwrite"),
        "{out}"
    );
    // The param of the last install is kept; the value of the org becomes a param.
    let out = cli
        .ok(
            org,
            &["kit", "install", kit, "--set", "minutes=30", "--yes"],
        )
        .await;
    assert!(out.contains("Rule Pump silent: unchanged"), "{out}");
}
