//! Common helpers for auth tests: mock JWKS server (replaces Rauthy in
//! CI) and signed token minting.
//!
//! The key `tests/fixtures/jwks_test_key.pem` is an RSA test key, with no
//! value outside automated tests.

#![allow(dead_code)]

/// A test binary runs user Starlark in child processes of itself, like the
/// worker (D1101). libtest owns `main`, so a child serves before it starts:
/// it never runs the suite.
#[ctor::ctor(unsafe)]
fn serve_starlark_children() {
    pnex_core::starlark_isolated::serve_if_child();
}

use axum::routing::get;
use axum::Router;
use tokio::net::TcpListener;

/// Modulus (base64url) of the test key — extracted from the PEM below.
pub const N_B64URL: &str = "ypJs_Sp48i4rlNHndma8e4lQ6SopZWHk3gwFMWxW4E95sfGRrV7_7j4n7XBEP3OJMIP2tTyGaNTLlCszpK3xjYChwZjTGJ51pNxHuWBrwGyVtdat5ewuWoyBEwF_KAhV7VE2pp7ak3tfpV4oJTo6BZ8nXWGOazV-kZn6YZlpMoe0vlCjMZo3lXJrw3Hk15Mf_BG8pdCT7TtL4-WKFJbCVoyH0xyzenInzeW5a_8qMQ8bRk_9NYCOMk_sWIeXY7-Re-2VGATsdp498cHfdZlmoBDjC42Kn7V4ME9809bnOFR1uNJBgrLDnzmpXgoz0pIU4-VsZsuzTe_4zVTvQaUasw";
pub const KID: &str = "test-key-1";

pub fn jwks_body() -> serde_json::Value {
    serde_json::json!({
        "keys": [{
            "kty": "RSA",
            "kid": KID,
            "alg": "RS256",
            "n": N_B64URL,
            "e": "AQAB",
        }]
    })
}

/// Serves the JWKS on a random 127.0.0.1 port; returns the base URL
/// (`http://127.0.0.1:{port}`) to use as `RAUTHY_URL`.
pub async fn spawn_mock_rauthy() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("addr mock");
    let app = Router::new().route(
        "/auth/v1/oidc/certs",
        get(|| async { axum::Json(jwks_body()) }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("mock rauthy");
    });
    format!("http://{}", addr)
}

fn encoding_key() -> jsonwebtoken::EncodingKey {
    jsonwebtoken::EncodingKey::from_rsa_pem(include_bytes!("../fixtures/jwks_test_key.pem"))
        .expect("test PEM key")
}

pub struct TokenSpec {
    pub sub: String,
    pub preferred_username: String,
    pub email: String,
    pub given_name: String,
    pub family_name: String,
    /// Expiry (epoch seconds).
    pub exp: i64,
    pub issuer: String,
    pub audience: serde_json::Value,
    /// `email_verified` claim (Rauthy sets it; SEC-W5 relink guard).
    pub email_verified: bool,
}

/// Test tokens outlive any test: a token minted when a test starts must
/// not expire on a slow runner before the test ends (a 1 h token did).
const TOKEN_LIFETIME_SECS: i64 = 24 * 3600;

impl Default for TokenSpec {
    fn default() -> Self {
        Self {
            sub: "00000000-0000-0000-000000000001".into(),
            preferred_username: "alice".into(),
            email: "alice@example.com".into(),
            given_name: "Alice".into(),
            family_name: "Martin".into(),
            exp: chrono::Utc::now().timestamp() + TOKEN_LIFETIME_SECS,
            email_verified: true,
            issuer: String::new(),
            audience: serde_json::json!(["account", "pnex"]),
        }
    }
}

/// Signs a test access token (RS256, kid `test-key-1`).
pub fn mint_token(spec: &TokenSpec) -> String {
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
    header.kid = Some(KID.into());
    header.typ = Some("JWT".into());
    let claims = serde_json::json!({
        "sub": spec.sub,
        "preferred_username": spec.preferred_username,
        "email": spec.email,
        "given_name": spec.given_name,
        "family_name": spec.family_name,
        "iss": spec.issuer,
        "aud": spec.audience,
        "exp": spec.exp,
        "email_verified": spec.email_verified,
    });
    jsonwebtoken::encode(&header, &claims, &encoding_key()).expect("signature token test")
}

/// Valid token for the given mock + standard user claims.
pub fn valid_token(base_url: &str, sub: &str, username: &str, email: &str) -> String {
    let (given, family) = match username {
        "alice" => ("Alice", "Martin"),
        _ => ("Bob", "Dupont"),
    };
    mint_token(&TokenSpec {
        sub: sub.into(),
        preferred_username: username.into(),
        email: email.into(),
        given_name: given.into(),
        family_name: family.into(),
        // Trailing slash mandatory: the Rauthy issuer is `{base}/auth/v1/`.
        issuer: format!("{base_url}/auth/v1/"),
        ..Default::default()
    })
}

/// "Lean" Rauthy access token (real D19 shape): WITHOUT
/// preferred_username/given_name/family_name — these claims only live in
/// the id_token. Pins the user-info `username` fallback.
pub fn lean_token(base_url: &str, sub: &str, email: &str) -> String {
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
    header.kid = Some(KID.into());
    header.typ = Some("JWT".into());
    let claims = serde_json::json!({
        "sub": sub,
        "email": email,
        // Trailing slash required: Rauthy issuer = `{base}/auth/v1/`.
        "iss": format!("{base_url}/auth/v1/"),
        "aud": ["account", "pnex"],
        "exp": chrono::Utc::now().timestamp() + TOKEN_LIFETIME_SECS,
    });
    jsonwebtoken::encode(&header, &claims, &encoding_key()).expect("signature token test")
}

/// Minimal catalog for tests. Free tier: 3 sensors / 1 actuator /
/// 0 mixed (quotas are quick to test there).
pub async fn seed_catalogue(db: &sea_orm::DatabaseConnection) {
    use pnex_backend::models::_entities::{
        device_capabilities, device_types, mcu_boards, predefined_device_capabilities,
        predefined_devices, sea_orm_active_enums::CapabilityMode, subscription_tiers as tiers,
    };
    use sea_orm::{ActiveModelTrait, Set};

    tiers::ActiveModel {
        name: Set("Free".into()),
        max_sensor_devices: Set(3),
        max_actuator_devices: Set(1),
        // Brick 0: 1 mixed allowed in Free (generic device).
        max_mixed_devices: Set(1),
        min_build_interval_secs: Set(300),
        data_retention_secs: Set(Some(86_400)),
        ..Default::default()
    }
    .insert(db)
    .await
    .expect("tier Free");

    let mut type_ids = std::collections::HashMap::new();
    for name in ["sensor", "actuator", "mixed", "agent"] {
        let t = device_types::ActiveModel {
            name: Set(name.into()),
            ..Default::default()
        }
        .insert(db)
        .await
        .expect("device type");
        type_ids.insert(name, t.id);
    }

    let mut cap_ids = std::collections::HashMap::new();
    for (name, mode) in [
        ("read_temperature", CapabilityMode::Input),
        ("relay", CapabilityMode::Output),
    ] {
        let c = device_capabilities::ActiveModel {
            name: Set(name.into()),
            mode: Set(mode),
            ..Default::default()
        }
        .insert(db)
        .await
        .expect("capability");
        cap_ids.insert(name, c.id);
    }

    let board = mcu_boards::ActiveModel {
        name: Set("esp32".into()),
        soc: Set("esp32".into()),
        ..Default::default()
    }
    .insert(db)
    .await
    .expect("board");
    // Brick 0 : board esp8266 with the catalogue NodeMCU v2 profile
    // (mcu_boards.details), used by generic_esp8266 via services::provisioning.
    let profile = (Some(&pnex_core::catalog::boards::ESP8266_NODEMCU)
        .and_then(|b| b.profile)
        .expect("catalogue nodemcu profile"))();
    let board8266 = mcu_boards::ActiveModel {
        name: Set("esp8266".into()),
        soc: Set("esp8266".into()),
        details: Set(Some(serde_json::to_value(profile).expect("profile json"))),
        ..Default::default()
    }
    .insert(db)
    .await
    .expect("board esp8266");

    for (name, type_name, caps) in [
        ("temp_sensor", "sensor", vec!["read_temperature"]),
        ("relay_1ch", "actuator", vec!["relay"]),
        // Generic ESP32 on the overlay-less board: custom firmware
        // admission (the sketch owns the pins).
        ("generic_esp32", "mixed", vec![]),
        ("mixed_hub_v1", "mixed", vec!["read_temperature", "relay"]),
        // Brick 0: generic device (esp8266 board + overlay).
        ("generic_esp8266", "mixed", vec![]),
        // Edge agent (D95): no board, no pins.
        ("edge_agent", "agent", vec![]),
        // Browser agent (D255): paired from the extension.
        ("browser_agent", "agent", vec![]),
    ] {
        let pd = predefined_devices::ActiveModel {
            name: Set(name.into()),
            revision: Set("v1".into()),
            device_type_id: Set(type_ids[type_name]),
            board_id: Set(if name == "generic_esp8266" {
                board8266.id
            } else {
                board.id
            }),
            ..Default::default()
        }
        .insert(db)
        .await
        .expect("predefined device");
        for cap in caps {
            predefined_device_capabilities::ActiveModel {
                predefined_device_id: Set(pd.id),
                device_capability_id: Set(cap_ids[cap]),
                ..Default::default()
            }
            .insert(db)
            .await
            .expect("lien capability");
        }
    }
}

/// Device side of a `/ws/*` connection, Noise NNpsk0 link included (D156):
/// [`DevWs::connect`] sends the first Noise message and reads the server's
/// answer, like the firmware. When the server refuses the connection
/// instead (close code), the close frame is kept for `receive_message`.
pub struct DevWs {
    pub ws: axum_test::TestWebSocket,
    link: Option<pnex_core::frame::Link>,
    pending: Option<axum_test::WsMessage>,
}

impl DevWs {
    /// Text link (`/ws/device`).
    pub async fn connect(
        server: &axum_test::TestServer,
        url: &str,
        key: &[u8; 32],
        device_id: &str,
    ) -> Self {
        Self::start(server, url, key, device_id, false).await
    }

    /// Binary link (`/ws/camera`).
    pub async fn connect_binary(
        server: &axum_test::TestServer,
        url: &str,
        key: &[u8; 32],
        device_id: &str,
    ) -> Self {
        Self::start(server, url, key, device_id, true).await
    }

    /// Text link with the device token in the `Authorization` header
    /// (D154) instead of the URL.
    pub async fn connect_with_header(
        server: &axum_test::TestServer,
        url: &str,
        token: &str,
        key: &[u8; 32],
        device_id: &str,
    ) -> Self {
        let ws = server
            .get_websocket(url)
            .add_header("Authorization", format!("Bearer {token}"))
            .await
            .into_websocket()
            .await;
        Self::handshake(ws, key, device_id, false).await
    }

    async fn start(
        server: &axum_test::TestServer,
        url: &str,
        key: &[u8; 32],
        device_id: &str,
        binary: bool,
    ) -> Self {
        // Tests still write `?token=…` in their URLs: it is moved to the
        // `Authorization` header, where the server reads it (D154).
        let (url, token) = split_token(url);
        let request = server.get_websocket(&url);
        let request = match token {
            Some(t) => request.add_header("Authorization", format!("Bearer {t}")),
            None => request,
        };
        let ws = request.await.into_websocket().await;
        Self::handshake(ws, key, device_id, binary).await
    }

    async fn handshake(
        mut ws: axum_test::TestWebSocket,
        key: &[u8; 32],
        device_id: &str,
        binary: bool,
    ) -> Self {
        let (init, msg1) = pnex_core::frame::Initiator::start(key, device_id);
        if binary {
            ws.send_message(axum_test::WsMessage::Binary(msg1.into()))
                .await;
        } else {
            ws.send_text(pnex_core::frame::encode_handshake(&msg1))
                .await;
        }
        let answer = ws.receive_message().await;
        let msg2 = match &answer {
            axum_test::WsMessage::Text(t) => pnex_core::frame::decode_handshake(t.as_str()),
            axum_test::WsMessage::Binary(b) => Some(b.to_vec()),
            _ => None,
        };
        match msg2 {
            Some(msg2) => Self {
                ws,
                link: Some(init.finish(&msg2).expect("Noise handshake")),
                pending: None,
            },
            None => Self {
                ws,
                link: None,
                pending: Some(answer),
            },
        }
    }

    fn link(&mut self) -> &mut pnex_core::frame::Link {
        self.link
            .as_mut()
            .expect("connection refused by the server")
    }

    /// Seals a text frame without sending it (replay / tampering tests).
    pub fn seal(&mut self, plain: &str) -> String {
        self.link().seal_text(plain)
    }

    /// Opens a text frame of the server.
    pub fn open(&mut self, raw: &str) -> Option<String> {
        self.link().open_text(raw)
    }

    pub async fn send_plain(&mut self, plain: &str) {
        let wire = self.seal(plain);
        self.ws.send_text(wire).await;
    }

    pub async fn recv_plain(&mut self) -> String {
        let raw = self.ws.receive_text().await;
        self.open(&raw).expect("authenticated server frame")
    }

    /// Seals and sends a binary frame (camera uplink).
    pub async fn send_sealed_bytes(&mut self, plain: &[u8]) {
        let wire = self.link().seal(plain);
        self.ws
            .send_message(axum_test::WsMessage::Binary(wire.into()))
            .await;
    }

    pub async fn send_text(&mut self, raw: String) {
        self.ws.send_text(raw).await;
    }

    pub async fn send_message(&mut self, msg: axum_test::WsMessage) {
        self.ws.send_message(msg).await;
    }

    pub async fn receive_text(&mut self) -> String {
        self.ws.receive_text().await
    }

    /// Next message, the refusal close frame first when the server
    /// refused the connection.
    pub async fn receive_message(&mut self) -> axum_test::WsMessage {
        match self.pending.take() {
            Some(m) => m,
            None => self.ws.receive_message().await,
        }
    }

    pub async fn close(self) {
        self.ws.close().await;
    }
}

/// Splits the `token` parameter out of a device URL: (URL without it,
/// its value). D154 moved the device token to the `Authorization` header.
pub fn split_token(url: &str) -> (String, Option<String>) {
    let Some((path, query)) = url.split_once('?') else {
        return (url.to_string(), None);
    };
    let mut token = None;
    let rest: Vec<&str> = query
        .split('&')
        .filter(|kv| match kv.strip_prefix("token=") {
            Some(v) => {
                token = Some(v.to_string());
                false
            }
            None => true,
        })
        .collect();
    let url = if rest.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", rest.join("&"))
    };
    (url, token)
}

/// One-time ticket opening a browser websocket for `token` in `org`.
pub async fn ws_ticket(server: &axum_test::TestServer, token: &str, org: i64) -> String {
    server
        .post("/api/v1/ws-ticket")
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .await
        .json::<serde_json::Value>()["ticket"]
        .as_str()
        .expect("ws ticket")
        .to_string()
}

/// The media object store of the test configuration (bucket pnex-test).
#[allow(dead_code)]
pub fn media_store() -> std::sync::Arc<dyn pnex_backend::services::media::MediaStore> {
    let config =
        loco_rs::config::Config::new(&loco_rs::environment::Environment::Test).expect("config");
    pnex_backend::services::media::MediaSettings::from_config(&config)
        .store()
        .expect("test S3 store")
}

/// Makes the user of `invitee` a member of `org` with `role` the way the UI
/// does (SEC-72): `inviter` invites `email` from `org`, the invitee accepts.
/// The invitee needs no prior sign-in: accepting provisions them.
#[allow(dead_code)]
pub async fn join_org(
    server: &axum_test::TestServer,
    inviter: &str,
    invitee: &str,
    org: i64,
    email: &str,
    role: &str,
) {
    let res = server
        .post(&format!("/api/v1/orgs/{org}/invitations"))
        .add_header("Authorization", format!("Bearer {inviter}"))
        .add_header("X-Org-Id", org.to_string())
        .json(&serde_json::json!({ "email": email, "role": role }))
        .await;
    assert_eq!(res.status_code(), 202, "invite {email}: {}", res.text());
    let id = res.json::<serde_json::Value>()["id"]
        .as_i64()
        .expect("invitation id");
    let res = server
        .post(&format!("/api/v1/invitations/{id}/accept"))
        .add_header("Authorization", format!("Bearer {invitee}"))
        .await;
    assert_eq!(res.status_code(), 200, "accept {email}: {}", res.text());
}

/// The pipeline worker in this process (pipelines.md D943): the `sql`
/// steps of the shipped pipelines wait on it.
pub fn spawn_pipeline_worker() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let worker = pipeline_worker().await;
        loop {
            match worker.run_next().await {
                Ok(true) => {}
                _ => tokio::time::sleep(std::time::Duration::from_millis(200)).await,
            }
        }
    })
}

pub async fn pipeline_worker() -> pnex_pipeline_worker::Worker {
    use pnex_pipeline_worker::{engine::Limits, Config, Worker};
    let config = Config {
        database_url: std::env::var("TEST_DATABASE_URL")
            .unwrap_or_else(|_| "postgres://pnex:pnex@localhost:5432/pnex_test".into()),
        database_role: None,
        s3_endpoint: "http://localhost:9000".into(),
        s3_bucket: "pnex-test".into(),
        s3_region: "us-east-1".into(),
        s3_access_key: "rustfsadmin".into(),
        s3_secret_key: "rustfsadmin".into(),
        s3_path_style: true,
        limits: Limits {
            memory_bytes: 256 * 1024 * 1024,
            partitions: 1,
            spill_dir: std::env::temp_dir().join("pnex-test-spill"),
            spill_max_bytes: 1024 * 1024 * 1024,
        },
        kinds: Vec::new(),
        transform_timeout: std::time::Duration::from_secs(60),
        pseudonym_key: Some(b"a key for the tests".to_vec()),
    };
    Worker::connect(config).await.expect("pipeline worker")
}

/// An org's pipeline (pipelines.md D934) that replaces `output` with the
/// rows of one query over `inputs` (SQL name → table of the org).
#[allow(dead_code)]
pub fn sql_pipeline(output: &str, inputs: &[(&str, &str)], sql: &str) -> String {
    let q = |s: &str| serde_json::Value::String(s.to_string()).to_string();
    let tables: Vec<String> = inputs
        .iter()
        .map(|(a, t)| format!("{a}: {}", q(t)))
        .collect();
    format!(
        "key: p\nsteps:\n  - sql: {{as: t1, tables: {{{}}}, sql: {}}}\n  - write: {{from: t1, table: {{name: {}, replace: true}}}}\n",
        tables.join(", "),
        q(sql),
        q(output)
    )
}

/// An org's pipeline (pipelines.md D1050) that reads the Table `table` and
/// writes objects with `mapping` (its `objects`, `links`, `observations` and
/// `json_column`): what an import of that Table did.
#[allow(dead_code)]
pub fn objects_pipeline(table: &str, mapping: &str, snapshot: bool) -> String {
    let m: serde_json::Value = serde_saphyr::from_str(mapping).expect("mapping");
    let mut target = serde_json::Map::new();
    for k in ["objects", "links", "observations", "json_column"] {
        if let Some(v) = m.get(k) {
            target.insert(k.into(), v.clone());
        }
    }
    target.entry("objects").or_insert(serde_json::json!([]));
    target.insert("snapshot".into(), snapshot.into());
    format!(
        "key: p\nsteps:\n  - sql: {{as: rows, tables: {{source: {}}}, sql: \"SELECT * FROM source\"}}\n  - write: {{from: rows, objects: {}}}\n",
        serde_json::Value::String(table.into()),
        serde_json::Value::Object(target)
    )
}

#[allow(dead_code)]
async fn api(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    let req = match method {
        "GET" => server.get(path),
        "POST" => server.post(path),
        "PUT" => server.put(path),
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
        serde_json::from_str(&res.text()).unwrap_or_default(),
    )
}

/// Loads `csv` as a new version of the Table `name`, created when missing;
/// returns its id.
#[allow(dead_code)]
pub async fn load_table(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    name: &str,
    csv: &[u8],
) -> String {
    let (st, all) = api(
        server,
        token,
        org,
        "GET",
        "/api/v1/datasets?limit=100",
        None,
    )
    .await;
    assert_eq!(st, 200, "{all}");
    let found = all["results"]
        .as_array()
        .and_then(|a| a.iter().find(|d| d["name"] == name))
        .map(|d| d["id"].as_str().unwrap().to_string());
    let id = match found {
        Some(id) => id,
        None => {
            let body = serde_json::json!({ "name": name });
            let (st, d) = api(server, token, org, "POST", "/api/v1/datasets", Some(body)).await;
            assert_eq!(st, 201, "{d}");
            d["id"].as_str().unwrap().to_string()
        }
    };
    let res = server
        .post(&format!("/api/v1/datasets/{id}/transactions/csv"))
        .add_header("Authorization", format!("Bearer {token}"))
        .add_header("X-Org-Id", org.to_string())
        .bytes(csv.to_vec().into())
        .await;
    assert_eq!(res.status_code().as_u16(), 201, "{}", res.text());
    id
}

/// Creates the org pipeline `name` from `document`; returns its id.
#[allow(dead_code)]
pub async fn create_pipeline(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    name: &str,
    document: &str,
) -> String {
    let body = serde_json::json!({ "name": name, "document": document });
    let (st, p) = api(server, token, org, "POST", "/api/v1/pipelines", Some(body)).await;
    assert_eq!(st, 201, "{p}");
    p["id"].as_str().unwrap().to_string()
}

/// Id of the org pipeline a pack makes of its import `name` (D1050): the copy
/// its install wrote, or one made of the same document when the pack is not
/// installed.
#[allow(dead_code)]
pub async fn pack_pipeline(
    server: &axum_test::TestServer,
    token: &str,
    org: i64,
    name: &str,
) -> String {
    let (st, list) = api(
        server,
        token,
        org,
        "GET",
        "/api/v1/pipelines?limit=100",
        None,
    )
    .await;
    assert_eq!(st, 200, "{list}");
    if let Some(p) = list["results"]
        .as_array()
        .and_then(|a| a.iter().find(|p| p["name"] == name))
    {
        return p["id"].as_str().unwrap().to_string();
    }
    let (pack, import) = pnex_backend::services::ontology::packs::shipped()
        .into_iter()
        .find_map(|p| {
            let i = p.imports.iter().find(|i| i.name == name).cloned();
            i.map(|i| (p, i))
        })
        .unwrap_or_else(|| panic!("no pack import {name}"));
    let doc = pnex_backend::services::ontology::imports::pack_copy(&pack, &import).unwrap();
    let document = serde_json::to_string_pretty(&doc).unwrap();
    create_pipeline(server, token, org, name, &document).await
}

/// Runs the org pipeline `id` on the server and returns its run once ended.
/// `sql` steps need a worker ([`spawn_pipeline_worker`]).
#[allow(dead_code)]
pub async fn run_org_pipeline(
    server: &axum_test::TestServer,
    ctx: &loco_rs::app::AppContext,
    token: &str,
    org: i64,
    id: &str,
) -> serde_json::Value {
    let runs = format!("/api/v1/pipelines/{id}/runs");
    let (st, r) = api(server, token, org, "POST", &runs, None).await;
    assert_eq!(st, 202, "{r}");
    let path = format!("{runs}/{}", r["id"].as_str().unwrap());
    for _ in 0..1200 {
        // Another loop of the test may have taken it.
        let _ = pnex_backend::services::pipelines::run_next(ctx).await;
        let (st, r) = api(server, token, org, "GET", &path, None).await;
        assert_eq!(st, 200, "{r}");
        if r["state"] == "done" || r["state"] == "failed" {
            return r;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("run of {id} never ended");
}

/// Counts of the run's `write` of objects (D1050).
#[allow(dead_code)]
pub fn written(run: &serde_json::Value) -> serde_json::Value {
    run["steps"]
        .as_array()
        .and_then(|s| s.iter().rev().find(|s| s["step"] == "write"))
        .map(|s| s["manifest"]["written"]["counts"].clone())
        .unwrap_or(serde_json::Value::Null)
}

/// A deployed flow of `org` holding `nodes`; returns its id.
pub async fn deploy_nodes(
    db: &sea_orm::DatabaseConnection,
    org: i64,
    nodes: serde_json::Value,
) -> i64 {
    use pnex_backend::models::_entities::{flow_versions, flows};
    use sea_orm::{ActiveModelTrait, Set};
    let flow = flows::ActiveModel {
        name: Set("office".into()),
        status: Set(pnex_core::FLOW_STATUS_DEPLOYED.into()),
        org_id: Set(org),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let version = flow_versions::ActiveModel {
        source_ref: Set("test".into()),
        flow_id: Set(flow.id),
        version_number: Set(1),
        graph: Set(serde_json::json!({ "nodes": nodes })),
        ..Default::default()
    }
    .insert(db)
    .await
    .unwrap();
    let id = flow.id;
    let mut am: flows::ActiveModel = flow.into();
    am.deployed_version_id = Set(Some(version.id));
    am.update(db).await.unwrap();
    id
}

/// Plays the pipeline worker (tested in its own crate): answers the next question with
/// `result`; gives the SQL it got and the tables it could read.
pub async fn answer(
    db: &sea_orm::DatabaseConnection,
    result: serde_json::Value,
) -> (String, serde_json::Value) {
    use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
    for _ in 0..200 {
        let got = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE analysis_queries SET state = 'done', result = $1 \
                 WHERE state = 'queued' AND background RETURNING sql, tables",
                vec![result.clone().into()],
            ))
            .await
            .unwrap();
        if let Some(r) = got {
            return (
                r.try_get("", "sql").unwrap(),
                r.try_get("", "tables").unwrap(),
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no question was asked");
}

/// The sandbox of the MCP scripts is the real runtime, built in the same target directory.
/// Before the app starts: its config reads the variable then.
#[allow(dead_code)]
pub fn use_real_runtime() {
    let test = std::env::current_exe().expect("test binary");
    let runtime = test
        .ancestors()
        .map(|dir| dir.join("pnex-flow-runtime"))
        .find(|path| path.is_file())
        .expect("cargo build -p pnex-flow-runtime first");
    unsafe { std::env::set_var("PNEX_FLOW_RUNTIME_CMD", runtime) };
}

/// The JSON-RPC message of a script that makes one call and returns its answer or its error.
#[allow(dead_code)]
pub fn mcp_call(operation: &str, args: serde_json::Value) -> serde_json::Value {
    let script = format!(
        "try {{ return await pnex.call({operation:?}, {args}) }} catch (e) {{ return {{ refused: e }} }}"
    );
    serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "execute", "arguments": {"script": script}}})
}

/// `path` of an update with the revision the item has now (api.md D1569); any other
/// path as it is. An item that this caller cannot read gets a revision that never
/// matches: the refusals of the route stay visible.
#[allow(dead_code)]
pub async fn fresh(
    server: &axum_test::TestServer,
    method: &str,
    path: &str,
    auth: String,
    org: String,
) -> String {
    let spec: serde_json::Value =
        serde_json::from_str(&pnex_backend::openapi::spec_json()).unwrap();
    let parts: Vec<&str> = path.split('?').next().unwrap().split('/').collect();
    let same = |template: &str| {
        let t: Vec<&str> = template.split('/').collect();
        t.len() == parts.len()
            && t.iter()
                .zip(&parts)
                .all(|(a, b)| a.starts_with('{') || a == b)
    };
    let versioned = !path.contains("expected_revision")
        && spec["paths"]
            .as_object()
            .unwrap()
            .iter()
            .any(|(template, item)| {
                same(template)
                    && item[method.to_lowercase()]["parameters"]
                        .as_array()
                        .is_some_and(|p| p.iter().any(|p| p["name"] == "expected_revision"))
            });
    if !versioned {
        return path.to_string();
    }
    let (parent, last) = path.rsplit_once('/').unwrap();
    // Where the item is read, and what names it there.
    let (read, name) = match path {
        "/api/v1/profile" => ("/api/v1/user-info".to_string(), None),
        "/api/v1/ai/retention/default" => ("/api/v1/ai/retention".to_string(), None),
        _ if last == "settings" => {
            let key = parent.rsplit('/').next().unwrap();
            ("/api/v1/ontology/packs?limit=100".to_string(), Some(key))
        }
        _ if last == "board" || last == "peripherals" => (parent.to_string(), None),
        _ if path.contains("/pois/placements/") => {
            ("/api/v1/pois?limit=100".to_string(), Some(last))
        }
        _ => (path.to_string(), None),
    };
    fn find<'a>(v: &'a serde_json::Value, name: Option<&str>) -> Option<&'a str> {
        let named = |v: &serde_json::Value| match name {
            None => true,
            Some(n) => ["id", "key", "purpose"].iter().any(|k| match &v[*k] {
                serde_json::Value::String(s) => s == n,
                other => other.to_string() == n,
            }),
        };
        match v {
            serde_json::Value::Object(o) => o
                .get("revision")
                .and_then(|r| r.as_str())
                .filter(|_| named(v))
                .or_else(|| o.values().find_map(|v| find(v, name))),
            serde_json::Value::Array(a) => a.iter().find_map(|v| find(v, name)),
            _ => None,
        }
    }
    let get = |url: String| {
        let req = server
            .get(&url)
            .add_header("Authorization", auth.clone())
            .add_header("X-Org-Id", org.clone());
        async move { serde_json::from_str::<serde_json::Value>(&req.await.text()).unwrap_or_default() }
    };
    let mut body = get(read).await;
    let mut name = name;
    // No route reads it alone: its list does.
    if name.is_none() && find(&body, None).is_none() {
        body = get(format!("{parent}?limit=100")).await;
        name = Some(last);
    }
    let revision = match path {
        "/api/v1/profile" => body["profile"]["revision"].as_str(),
        "/api/v1/ai/retention/default" => body["platform_revision"].as_str(),
        _ => find(&body, name),
    };
    format!("{path}?expected_revision={}", revision.unwrap_or("unread"))
}
