//! Media ingest API (media.md D159, D164): stream CRUD, frozen
//! slug, quota, URL rules, secret bound to the URL origin (R9), org
//! isolation (R1) and viewer read-only (R2). Egress refusals are unit
//! tested in `services::media_ingest::streams` (tests run with `open`).
//!
//! Also the `media-source` deploy gate (D163): engine OFF, a deploy
//! answers 503 only AFTER the gates, so 503 = "the gates let it through".
//!
//! Needs PostgreSQL (TEST_DATABASE_URL), database emptied between tests.

mod common;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use serde_json::{json, Value};
use serial_test::serial;

struct Env {
    alice: String,
    bob: String,
}

async fn with_app<F, Fut>(f: F)
where
    F: FnOnce(axum_test::TestServer, Env) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = common::spawn_mock_rauthy().await;
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    unsafe { std::env::set_var("PNEX_FLOW_ENABLED", "false") };
    unsafe {
        std::env::set_var(
            "PNEX_FLOW_STATE_DIR",
            format!("/tmp/pnex-media-ingest-tests-{}", std::process::id()),
        )
    };
    let config: RequestConfig = RequestConfigBuilder::new().build();
    let env = Env {
        alice: common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000a",
            "alice",
            "alice@example.com",
        ),
        bob: common::valid_token(
            &base,
            "00000000-0000-0000-0000-00000000000b",
            "bob",
            "bob@example.com",
        ),
    };
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            f(server, env).await;
        },
    )
    .await;
}

async fn personal_org(server: &axum_test::TestServer, token: &str) -> i64 {
    server
        .get("/api/v1/user-info")
        .add_header("Authorization", format!("Bearer {token}"))
        .await
        .json::<Value>()["orgs"][0]["id"]
        .as_i64()
        .expect("personal org")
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
    let body = serde_json::from_str(&res.text()).unwrap_or(Value::Null);
    (status, body)
}

fn stream(name: &str, url: &str) -> Value {
    json!({ "name": name, "kind": "icecast", "url": url })
}

#[tokio::test]
#[serial]
async fn stream_crud_slug_and_quota() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let url = "https://icecast.radio.example/inter.mp3";

        let (s, a) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            &env.alice,
            org,
            Some(stream("France Inter", url)),
        )
        .await;
        assert_eq!(s, 201, "{a}");
        assert_eq!(a["slug"], "france_inter");
        assert_eq!(a["enabled"], false);
        assert_eq!(a["capture_state"], "stopped");
        assert_eq!(a["has_secret"], false);
        let id = a["id"].as_str().unwrap().to_string();

        // Same name → next free slug; renaming never changes the slug.
        let (s, b) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            &env.alice,
            org,
            Some(stream("France Inter", url)),
        )
        .await;
        assert_eq!(s, 201);
        assert_eq!(b["slug"], "france_inter_2");
        let (s, renamed) = call(
            &server,
            "PATCH",
            &format!("/api/v1/media/streams/{id}"),
            &env.alice,
            org,
            Some(json!({ "name": "Inter" })),
        )
        .await;
        assert_eq!(s, 200);
        assert_eq!(renamed["name"], "Inter");
        assert_eq!(renamed["slug"], "france_inter");

        // Default quota: 3 streams per org.
        let (s, _) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            &env.alice,
            org,
            Some(stream("Culture", url)),
        )
        .await;
        assert_eq!(s, 201);
        let (s, over) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            &env.alice,
            org,
            Some(stream("Musique", url)),
        )
        .await;
        assert_eq!(s, 409);
        assert_eq!(over["error"], "media-stream-limit");

        let (s, list) = call(
            &server,
            "GET",
            "/api/v1/media/streams",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(s, 200);
        assert_eq!(list["count"], 3);

        // Bounds and enum fields.
        for body in [
            json!({ "segment_secs": 5 }),
            json!({ "overlap_secs": 4 }),
            json!({ "audio_retention": "days:0" }),
            json!({ "timezone": "Europe/Paris; x" }),
            json!({ "capture_on": "gpu" }),
        ] {
            let (s, _) = call(
                &server,
                "PATCH",
                &format!("/api/v1/media/streams/{id}"),
                &env.alice,
                org,
                Some(body.clone()),
            )
            .await;
            assert_eq!(s, 400, "{body}");
        }
        let (s, e) = call(
            &server,
            "PATCH",
            &format!("/api/v1/media/streams/{id}"),
            &env.alice,
            org,
            Some(json!({ "capture_on": "device:1" })),
        )
        .await;
        assert_eq!(s, 400);
        // Not a capture box of the org: same answer as an unknown id.
        assert_eq!(e["errors"]["fields"]["capture_on"], "invalid");

        // Enabling needs a profile with a valid ASR model.
        let (s, e) = call(
            &server,
            "PATCH",
            &format!("/api/v1/media/streams/{id}"),
            &env.alice,
            org,
            Some(json!({ "enabled": true })),
        )
        .await;
        assert_eq!(s, 409);
        assert_eq!(e["error"], "media-asr-model-invalid");

        // Segments of a fresh stream: empty page.
        let (s, segs) = call(
            &server,
            "GET",
            &format!("/api/v1/media/streams/{id}/segments"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(s, 200);
        assert_eq!(segs["count"], 0);

        let (s, _) = call(
            &server,
            "DELETE",
            &format!("/api/v1/media/streams/{id}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(s, 204);
        let (s, _) = call(
            &server,
            "GET",
            &format!("/api/v1/media/streams/{id}"),
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(s, 404);

        // The deleted stream is a tombstone: it frees its quota slot, but
        // its slug (the name of its O2 streams) is never given again.
        let (s, again) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            &env.alice,
            org,
            Some(stream("France Inter", url)),
        )
        .await;
        assert_eq!(s, 201, "{again}");
        assert_eq!(again["slug"], "france_inter_3");
        let (_, list) = call(
            &server,
            "GET",
            "/api/v1/media/streams",
            &env.alice,
            org,
            None,
        )
        .await;
        assert_eq!(list["count"], 3);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn url_rules() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        for (url, code) in [
            (
                "https://u:p@radio.example/live.mp3",
                "media-url-has-credentials",
            ),
            (
                "https://radio.example/live.m3u8?token=abc",
                "media-url-has-credentials",
            ),
        ] {
            let (s, e) = call(
                &server,
                "POST",
                "/api/v1/media/streams",
                &env.alice,
                org,
                Some(stream("X", url)),
            )
            .await;
            assert_eq!(s, 400, "{url}");
            assert_eq!(e["error"], code, "{url}");
        }
        let (s, e) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            &env.alice,
            org,
            Some(stream("X", "file:///etc/passwd")),
        )
        .await;
        assert_eq!(s, 400);
        assert_eq!(e["errors"]["fields"]["url"], "invalid");
    })
    .await;
}

#[tokio::test]
#[serial]
async fn secret_stays_bound_to_the_url_origin() {
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let _ = personal_org(&server, &env.bob).await;
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org,
            "bob@example.com",
            "member",
        )
        .await;

        let mut body = stream("Privée", "https://radio.example/private.mp3");
        body["auth_secret"] = json!({ "value": "Bearer s3cr3t" });
        let (s, a) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            &env.alice,
            org,
            Some(body),
        )
        .await;
        assert_eq!(s, 201, "{a}");
        assert_eq!(a["has_secret"], true);
        assert!(!a.to_string().contains("s3cr3t"), "no secret value in DTOs");
        let id = a["id"].as_str().unwrap().to_string();
        let path = format!("/api/v1/media/streams/{id}");

        // A member keeps the origin: same host, other path is fine…
        let (s, _) = call(
            &server,
            "PATCH",
            &path,
            &env.bob,
            org,
            Some(json!({ "url": "https://radio.example/other.mp3" })),
        )
        .await;
        assert_eq!(s, 200);
        // …another host or scheme is not.
        for url in [
            "https://evil.example/x.mp3",
            "http://radio.example/private.mp3",
        ] {
            let (s, e) = call(
                &server,
                "PATCH",
                &path,
                &env.bob,
                org,
                Some(json!({ "url": url })),
            )
            .await;
            assert_eq!(s, 403, "{url}");
            assert_eq!(e["error"], "secret-destination-locked");
        }
        // The owner may move it.
        let (s, _) = call(
            &server,
            "PATCH",
            &path,
            &env.alice,
            org,
            Some(json!({ "url": "https://cdn.radio.example/private.mp3" })),
        )
        .await;
        assert_eq!(s, 200);
        // Clearing the secret is free.
        let (s, cleared) = call(
            &server,
            "PATCH",
            &path,
            &env.bob,
            org,
            Some(json!({ "clear_secret": true })),
        )
        .await;
        assert_eq!(s, 200);
        assert_eq!(cleared["has_secret"], false);
    })
    .await;
}

#[tokio::test]
#[serial]
async fn org_isolation_and_viewer_read_only() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        let org_b = personal_org(&server, &env.bob).await;
        let (_, a) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            &env.alice,
            org_a,
            Some(stream("Inter", "https://radio.example/a.mp3")),
        )
        .await;
        let id = a["id"].as_str().unwrap().to_string();
        let path = format!("/api/v1/media/streams/{id}");

        // Bob on his own org: empty list, hidden 404 on the stream and its
        // segments, no write.
        let (_, list) = call(
            &server,
            "GET",
            "/api/v1/media/streams",
            &env.bob,
            org_b,
            None,
        )
        .await;
        assert_eq!(list["count"], 0);
        for (m, p) in [
            ("GET", path.clone()),
            ("PATCH", path.clone()),
            ("DELETE", path.clone()),
            ("GET", format!("{path}/segments")),
        ] {
            let body = (m == "PATCH").then(|| json!({ "name": "x" }));
            let (s, _) = call(&server, m, &p, &env.bob, org_b, body).await;
            assert_eq!(s, 404, "{m} {p}");
        }

        // A profile cannot point at a model of another org (or no model).
        let (s, e) = call(
            &server,
            "POST",
            "/api/v1/asr/profiles",
            &env.alice,
            org_a,
            Some(json!({ "name": "P", "asr_model_id": "00000000-0000-0000-0000-000000000001" })),
        )
        .await;
        assert_eq!(s, 400);
        assert_eq!(e["errors"]["fields"]["asr_model_id"], "invalid");

        // Viewer: reads, never writes.
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org_a,
            "bob@example.com",
            "viewer",
        )
        .await;
        let (s, _) = call(&server, "GET", &path, &env.bob, org_a, None).await;
        assert_eq!(s, 200);
        for (m, p, body) in [
            (
                "POST",
                "/api/v1/media/streams".to_string(),
                Some(stream("V", "https://radio.example/v.mp3")),
            ),
            ("PATCH", path.clone(), Some(json!({ "name": "V" }))),
            ("DELETE", path.clone(), None),
            (
                "POST",
                "/api/v1/asr/profiles".to_string(),
                Some(json!({ "name": "V" })),
            ),
        ] {
            let (s, e) = call(&server, m, &p, &env.bob, org_a, body).await;
            assert_eq!(s, 403, "{m} {p}");
            assert_eq!(e["error"], "access-denied");
        }
    })
    .await;
}

#[tokio::test]
#[serial]
async fn media_source_deploy_needs_streams_of_the_org() {
    with_app(|server, env| async move {
        let alice_org = personal_org(&server, &env.alice).await;
        let bob_org = personal_org(&server, &env.bob).await;
        let url = "https://icecast.radio.example/inter.mp3";
        for (token, org, name) in [
            (&env.alice, alice_org, "France Inter"),
            (&env.bob, bob_org, "Bob Radio"),
        ] {
            let (s, b) = call(
                &server,
                "POST",
                "/api/v1/media/streams",
                token,
                org,
                Some(stream(name, url)),
            )
            .await;
            assert_eq!(s, 201, "{b}");
        }
        let flow = |streams: Value| {
            json!({ "name": "tx", "graph": { "nodes": [
                { "id": "ms", "kind": "media_source", "config": { "streams": streams },
                  "outputs": [{ "port": 0, "targets": ["dbg"] }] },
                { "id": "dbg", "kind": "debug" }
            ]}})
        };
        let deploy = |body: Value| {
            let server = &server;
            let token = env.alice.clone();
            async move {
                let (s, created) = call(
                    server,
                    "POST",
                    "/api/v1/flows",
                    &token,
                    alice_org,
                    Some(body),
                )
                .await;
                assert_eq!(s, 201, "{created}");
                let id = created["id"].as_i64().expect("flow id");
                call(
                    server,
                    "POST",
                    &format!("/api/v1/flows/{id}/deploy"),
                    &token,
                    alice_org,
                    Some(json!({})),
                )
                .await
            }
        };

        // Another org's slug is unknown here (R1/R3): refused, slug named.
        let (s, body) = deploy(flow(json!(["france_inter", "bob_radio"]))).await;
        assert_eq!(s, 400, "{body}");
        let violations = body["errors"]["violations"].as_array().expect("violations");
        assert_eq!(violations.len(), 1, "{body}");
        assert_eq!(violations[0]["code"], "media-stream-unknown");
        assert_eq!(violations[0]["args"]["stream"], "bob_radio");
        assert_eq!(violations[0]["node_id"], "ms");

        // Own stream: the gate lets it through (503 = engine off).
        let (s, body) = deploy(flow(json!(["france_inter"]))).await;
        assert_eq!(s, 503, "{body}");
    })
    .await;
}

/// Video streams (D175, D160): RTSP needs an rtsp URL, fps is bounded, a
/// video-only stream is enabled without a transcription profile, and a
/// `camera-source` deploys only on a video stream of its own org.
#[tokio::test]
#[serial]
async fn camera_stream_source_needs_a_video_stream_of_the_org() {
    with_app(|server, env| async move {
        let alice_org = personal_org(&server, &env.alice).await;
        let bob_org = personal_org(&server, &env.bob).await;
        let cam = |name: &str| {
            json!({ "name": name, "kind": "rtsp", "url": "rtsp://cam.example.org/h264",
                    "tracks": "video", "enabled": true })
        };
        let post = |token: String, org: i64, body: Value| {
            let server = &server;
            async move {
                call(
                    server,
                    "POST",
                    "/api/v1/media/streams",
                    &token,
                    org,
                    Some(body),
                )
                .await
            }
        };
        // Scheme follows the kind; fps within 1..=5.
        let mut bad = cam("Bad");
        bad["url"] = json!("https://cam.example.org/live");
        let (s, b) = post(env.alice.clone(), alice_org, bad).await;
        assert_eq!(s, 400, "{b}");
        let mut fast = cam("Fast");
        fast["fps"] = json!(9);
        let (s, b) = post(env.alice.clone(), alice_org, fast).await;
        assert_eq!(s, 400, "{b}");

        let (s, b) = post(env.alice.clone(), alice_org, cam("Lobby cam")).await;
        assert_eq!(s, 201, "{b}");
        assert_eq!(b["enabled"], true);
        assert_eq!(b["fps"], 1);
        let (s, b) = post(
            env.alice.clone(),
            alice_org,
            stream("Radio", "https://icecast.radio.example/inter.mp3"),
        )
        .await;
        assert_eq!(s, 201, "{b}");
        let (s, b) = post(env.bob.clone(), bob_org, cam("Bob cam")).await;
        assert_eq!(s, 201, "{b}");

        let deploy = |slug: &str| {
            let server = &server;
            let token = env.alice.clone();
            let body = json!({ "name": format!("cam {slug}"), "graph": { "nodes": [
                { "id": "cs", "kind": "camera_source",
                  "config": { "source": "stream", "stream": slug, "max_fps": 1 },
                  "outputs": [{ "port": 0, "targets": ["dbg"] }] },
                { "id": "dbg", "kind": "debug" }
            ]}});
            async move {
                let (s, created) = call(
                    server,
                    "POST",
                    "/api/v1/flows",
                    &token,
                    alice_org,
                    Some(body),
                )
                .await;
                assert_eq!(s, 201, "{created}");
                let id = created["id"].as_i64().expect("flow id");
                call(
                    server,
                    "POST",
                    &format!("/api/v1/flows/{id}/deploy"),
                    &token,
                    alice_org,
                    Some(json!({})),
                )
                .await
            }
        };
        // Another org's stream, or an audio-only one: refused, slug named.
        for slug in ["bob_cam", "radio"] {
            let (s, body) = deploy(slug).await;
            assert_eq!(s, 400, "{body}");
            assert_eq!(
                body["errors"]["violations"][0]["code"],
                "camera-stream-unknown"
            );
            assert_eq!(body["errors"]["violations"][0]["args"]["stream"], slug);
        }
        // Own video stream: the gate lets it through (503 = engine off).
        let (s, body) = deploy("lobby_cam").await;
        assert_eq!(s, 503, "{body}");
    })
    .await;
}

/// A library file as a stream source (`media_asset`): only a playable file
/// of the org, never on a capture box; the test extract decodes its audio
/// (no realtime pacing for a test). Needs `ffmpeg` on PATH.
#[tokio::test]
#[serial]
async fn library_file_as_a_stream_source() {
    if std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_err()
    {
        eprintln!("ffmpeg missing: skipped");
        return;
    }
    let dir = std::env::temp_dir().join(format!("pnex-stream-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("clip.mp4");
    assert!(std::process::Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i"])
        .arg("testsrc=duration=6:size=320x240:rate=10")
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-f", "mp4"])
        .arg(&clip)
        .status()
        .unwrap()
        .success());
    let mp4 = std::fs::read(&clip).unwrap();
    with_app(|server, env| async move {
        let org = personal_org(&server, &env.alice).await;
        let a = &env.alice;
        let upload = |name: &'static str, ct: &'static str, bytes: Vec<u8>| {
            let server = &server;
            async move {
                let res = server
                    .post(&format!("/api/v1/media?name={name}&filename={name}&content_type={ct}"))
                    .add_header("Authorization", format!("Bearer {a}"))
                    .add_header("X-Org-Id", org.to_string())
                    .add_header("Content-Type", "application/octet-stream")
                    .bytes(bytes.into())
                    .await;
                assert_eq!(res.status_code(), 201, "{}", res.text());
                res.json::<Value>()["id"].as_str().unwrap().to_string()
            }
        };
        let video = upload("clip.mp4", "video%2Fmp4", mp4).await;
        let png = base64::Engine::decode(&base64::engine::general_purpose::STANDARD,
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
            .unwrap();
        let still = upload("still.png", "image%2Fpng", png).await;
        let body = |url: String, extra: Value| {
            let mut b = json!({"name": "Replay", "kind": "media_asset", "url": url, "tracks": "audio+video"});
            if let (Some(o), Some(e)) = (b.as_object_mut(), extra.as_object()) {
                o.extend(e.clone());
            }
            b
        };
        let (s, e) = call(&server, "POST", "/api/v1/media/streams", a, org, Some(body(format!("media:{still}"), json!({})))).await;
        assert_eq!(s, 400, "{e}");
        assert_eq!(e["errors"]["fields"]["url"], "invalid");
        let (s, e) = call(
            &server,
            "POST",
            "/api/v1/media/streams",
            a,
            org,
            Some(body(format!("media:{video}"), json!({"capture_on": "device:1"}))),
        )
        .await;
        assert_eq!(s, 400, "{e}");
        let (s, created) = call(&server, "POST", "/api/v1/media/streams", a, org, Some(body(format!("media:{video}"), json!({})))).await;
        assert_eq!(s, 201, "{created}");
        assert_eq!(created["kind"], "media_asset");
        let id = created["id"].as_str().unwrap();
        let (s, tested) = call(&server, "POST", &format!("/api/v1/media/streams/{id}/test"), a, org, None).await;
        assert_eq!(s, 200, "{tested}");
        assert!(tested["capture_error"].is_null(), "{tested}");
        assert!(tested["audio_ms"].as_u64().unwrap() > 3000, "{tested}");
    })
    .await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Dictation (ai-assistant.md §11): a viewer may transcribe; without a
/// transcription profile the answer is a coded 409, never a 500.
#[tokio::test]
#[serial]
async fn dictation_needs_a_profile_and_is_open_to_viewers() {
    with_app(|server, env| async move {
        let org_a = personal_org(&server, &env.alice).await;
        common::join_org(
            &server,
            &env.alice,
            &env.bob,
            org_a,
            "bob@example.com",
            "viewer",
        )
        .await;
        let res = server
            .post("/api/v1/asr/transcribe?name=note.wav")
            .add_header("Authorization", format!("Bearer {}", env.bob))
            .add_header("X-Org-Id", org_a.to_string())
            .add_header("Content-Type", "audio/wav")
            .bytes(pnex_asr::protocol::CHECK_WAV_FR.to_vec().into())
            .await;
        assert_eq!(res.status_code().as_u16(), 409, "{}", res.text());
        let e: Value = serde_json::from_str(&res.text()).unwrap();
        assert_eq!(e["error"], "media-analysis-no-asr");
    })
    .await;
}
