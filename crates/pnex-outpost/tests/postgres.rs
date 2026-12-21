//! A named read against a real PostgreSQL, with a reader role of its own.
//! Needs TEST_DATABASE_URL, whose role may create roles.

use std::io::Write;
use std::sync::{Arc, Mutex};

use chrono::{Duration, Utc};
use pnex_core::outposts::{OutpostAction, OutpostOutcome, OutpostResult};
use pnex_outpost::audit::Audit;
use pnex_outpost::engine::Engine;
use pnex_outpost::policy::Policy;
use serde_json::json;
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, Executor, PgConnection};

#[derive(Clone, Default)]
struct Journal(Arc<Mutex<Vec<u8>>>);

impl Write for Journal {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Journal {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

fn database_url() -> String {
    std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://pnex:pnex@localhost:5432/pnex_test".to_string())
}

const SETUP: &str = "
DROP SCHEMA IF EXISTS outpost_test CASCADE;
CREATE SCHEMA outpost_test;
CREATE TABLE outpost_test.licenses (id int, site_id int, label text);
INSERT INTO outpost_test.licenses VALUES (1, 14, 'a'), (2, 14, 'b'), (3, 14, 'c'), (4, 15, 'd');
CREATE FUNCTION outpost_test.wipe() RETURNS int LANGUAGE sql VOLATILE
  AS 'DELETE FROM outpost_test.licenses RETURNING 1';
DO $$ BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'pnex_outpost_test') THEN
    CREATE ROLE pnex_outpost_test LOGIN NOSUPERUSER PASSWORD 'outpost-test';
  END IF;
END $$;
GRANT USAGE ON SCHEMA outpost_test TO pnex_outpost_test;
GRANT SELECT ON outpost_test.licenses TO pnex_outpost_test;
";

fn policy(allow_primary: bool) -> Policy {
    let at: PgConnectOptions = database_url().parse().unwrap();
    // A folder of its own: the limits already used are kept in it.
    let dir = std::env::temp_dir().join(format!("outpost-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let secret = dir.join("password");
    std::fs::write(&secret, "outpost-test\n").unwrap();
    let action = |name: &str, sql: &str| {
        json!({
            "use": "sql.select", "name": name, "version": 1, "target": "db", "sql": sql,
            "timeout_secs": 1, "max_rows": 2, "approval": "none",
        })
    };
    let mut by_site = action(
        "by-site",
        "SELECT id, label FROM outpost_test.licenses WHERE site_id = {{site_id}} ORDER BY id;",
    );
    by_site["params"] = json!([{ "name": "site_id", "type": "integer" }]);
    // JSON is YAML.
    let doc = json!({
        "apiVersion": "pnex.io/outpost/v1",
        "environment": "test",
        "server": { "url": "https://localhost", "ca_file": "/none", "identity_file": secret.with_file_name("identity.pem") },
        "limits": { "actions_per_hour": 100, "rows_per_day": 100 },
        "targets": { "db": {
            "kind": "postgres", "host": at.get_host(), "port": at.get_port(),
            "database": at.get_database().unwrap(), "username": "pnex_outpost_test",
            "password_file": secret, "tls": "disable", "allow_primary": allow_primary,
        }},
        "actions": [
            by_site,
            action("hidden-delete", "WITH d AS (DELETE FROM outpost_test.licenses RETURNING id) SELECT id FROM d"),
            action("writing-function", "SELECT outpost_test.wipe() AS n"),
            action("two-statements", "SELECT 1 AS n) q; DELETE FROM outpost_test.licenses; SELECT * FROM (SELECT 1 AS n"),
            action("slow", "SELECT 1 AS n FROM pg_sleep(5)"),
        ],
    });
    Policy::parse(&doc.to_string()).expect("a valid policy")
}

async fn play(e: &mut Engine<Journal>, name: &str, params: serde_json::Value) -> OutpostResult {
    let now = Utc::now();
    let a = OutpostAction {
        id: uuid::Uuid::new_v4().to_string(),
        environment: "test".into(),
        name: name.into(),
        version: 1,
        params: params.as_object().unwrap().clone(),
        requested_by: "user:1".into(),
        on_behalf_of: None,
        case_id: "case-1".into(),
        proposal_id: None,
        expires_at: (now + Duration::minutes(5)).to_rfc3339(),
    };
    e.handle(&a, now).await
}

// One test: its parts share the schema.
#[tokio::test]
async fn only_the_named_read_gives_rows() {
    let mut admin = PgConnection::connect(&database_url()).await.unwrap();
    admin.execute(SETUP).await.unwrap();
    let journal = Journal::default();
    let engine = |allow| Engine::new(policy(allow), Audit::new(journal.clone(), "test")).unwrap();
    let mut e = engine(true);

    let r = play(&mut e, "by-site", json!({ "site_id": 14 })).await;
    assert_eq!(r.outcome, OutpostOutcome::Succeeded, "{:?}", r.code);
    assert_eq!(
        r.rows,
        vec![
            json!({ "id": 1, "label": "a" }),
            json!({ "id": 2, "label": "b" })
        ]
    );
    assert!(r.truncated);
    // The name of the target in the policy, never where it is.
    let things: Vec<_> = r.things.iter().map(|t| (&*t.kind, &*t.name)).collect();
    assert_eq!(things, [("postgres", "db")]);
    let text = journal.text();
    assert!(text.contains("action_started") && text.contains(&r.id));
    assert!(!text.contains("\"label\""), "the journal holds no row");

    for name in ["hidden-delete", "writing-function", "two-statements"] {
        let r = play(&mut e, name, json!({})).await;
        assert_eq!(r.outcome, OutpostOutcome::Failed, "{name}");
    }
    let r = play(&mut e, "slow", json!({})).await;
    assert_eq!(r.code.as_deref(), Some("timeout"));
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM outpost_test.licenses")
        .fetch_one(&mut admin)
        .await
        .unwrap();
    assert_eq!(left, 4, "no row was deleted");

    let r = play(&mut engine(false), "by-site", json!({ "site_id": 14 })).await;
    assert_eq!(r.code.as_deref(), Some("target_is_primary"));

    admin
        .execute(
            "DROP SCHEMA outpost_test CASCADE; DROP OWNED BY pnex_outpost_test; \
             DROP ROLE pnex_outpost_test",
        )
        .await
        .unwrap();
}
