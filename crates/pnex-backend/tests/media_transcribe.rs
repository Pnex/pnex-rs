//! Audio model registry and transcription chain (media.md D166–D167)
//! with a fake `pnex-asr` (tests/fixtures/asr): import of a sherpa-style
//! archive, family read from the files, check on the reference sample,
//! profile, enabled stream, capture → queued → transcribed by the worker
//! (run inline: `ForegroundBlocking`); VAD and diarization models (single
//! ONNX files), a silent stream skipped by the VAD. O2 is not configured in the tests,
//! so the chain stops at the transcript write with `o2-failed`: every step
//! before it ran.
//!
//! Needs PostgreSQL (TEST_DATABASE_URL); the capture part needs ffmpeg.

mod common;

use std::time::Duration;

use loco_rs::testing::request::{RequestConfig, RequestConfigBuilder};
use pnex_backend::app::App;
use pnex_backend::models::_entities::{media_segments, media_streams};
use pnex_backend::services::media_ingest::capture::{self, decoder, CaptureSettings};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use serde_json::{json, Value};
use serial_test::serial;

fn fake_runtime() -> String {
    format!(
        "{}/tests/fixtures/asr/fake-pnex-asr.sh",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// sherpa-onnx release layout, dummy weights.
fn parakeet_archive() -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    for name in [
        "encoder.int8.onnx",
        "decoder.int8.onnx",
        "joiner.int8.onnx",
        "tokens.txt",
    ] {
        let mut h = tar::Header::new_gnu();
        h.set_size(4);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        b.append_data(&mut h, format!("sherpa-onnx-test/{name}"), &b"fake"[..])
            .unwrap();
    }
    let raw = b.into_inner().unwrap();
    let mut out = Vec::new();
    std::io::copy(
        &mut bzip2::read::BzEncoder::new(raw.as_slice(), bzip2::Compression::fast()),
        &mut out,
    )
    .unwrap();
    out
}

/// A single ONNX file as sherpa-onnx exports it: `ir_version`, then one
/// metadata entry saying what the model is (dummy weights).
fn onnx_with_meta(key: &str, value: &str) -> Vec<u8> {
    let mut entry = vec![0x0a, key.len() as u8];
    entry.extend_from_slice(key.as_bytes());
    entry.extend_from_slice(&[0x12, value.len() as u8]);
    entry.extend_from_slice(value.as_bytes());
    let mut out = vec![0x08, 0x07, 0x72, entry.len() as u8];
    out.extend(entry);
    out
}

fn silent_wav() -> Vec<u8> {
    capture::segmenter::wav_bytes(&vec![0i16; 12 * 16_000])
}

fn tone_server_wav() -> Vec<u8> {
    let samples: Vec<i16> = (0..12 * 16_000)
        // Same samples each 100 ms: no moment is quieter, so the cut keeps full segments.
        .map(|i| {
            (((i % 1_600) as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 8_000.0) as i16
        })
        .collect();
    capture::segmenter::wav_bytes(&samples)
}

async fn serve_tone() -> String {
    serve_wav(tone_server_wav()).await
}

async fn serve_wav(wav: Vec<u8>) -> String {
    let app = axum::Router::new().route(
        "/ep.wav",
        axum::routing::get(move || {
            let wav = wav.clone();
            async move { ([(axum::http::header::CONTENT_TYPE, "audio/wav")], wav) }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/ep.wav")
}

#[tokio::test]
#[serial]
async fn model_import_check_and_transcription_chain() {
    let models_dir =
        std::env::temp_dir().join(format!("pnex-asr-test-models-{}", std::process::id()));
    unsafe {
        std::env::set_var("PNEX_ASR_BIN", fake_runtime());
        std::env::set_var("PNEX_ASR_MODELS_DIR", &models_dir);
    }
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    let has_ffmpeg = decoder::resolve(&CaptureSettings::from_env().ffmpeg).is_some();
    let url = serve_tone().await;
    let silent_url = serve_wav(silent_wav()).await;
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let org = server
                .get("/api/v1/user-info")
                .add_header("Authorization", format!("Bearer {alice}"))
                .await
                .json::<Value>()["orgs"][0]["id"]
                .as_i64()
                .unwrap();
            let auth = format!("Bearer {alice}");
            let post = |path: &str, body: Value| {
                server
                    .post(path)
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org.to_string())
                    .json(&body)
            };

            // Upload: an archive is a model asset when the client says so.
            let upload = |name: &str, bytes: Vec<u8>| {
                server
                    .post(&format!("/api/v1/media?filename={name}&kind=model"))
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org.to_string())
                    .add_header("Content-Type", "application/octet-stream")
                    .bytes(bytes.into())
            };
            let asset = upload("parakeet.tar.bz2", parakeet_archive()).await;
            assert!(asset.status_code().is_success(), "{}", asset.text());
            let asset_id = asset.json::<Value>()["id"].as_str().unwrap().to_string();
            let junk = upload("junk.tar.bz2", b"BZh9 not an archive".to_vec()).await;
            let junk_id = junk.json::<Value>()["id"].as_str().unwrap().to_string();

            // Import: license required, junk refused, the family is read.
            let res = post(
                "/api/v1/asr/models",
                json!({ "name": "Parakeet", "asset_id": asset_id }),
            )
            .await;
            assert_eq!(res.status_code(), 400);
            assert_eq!(res.json::<Value>()["errors"]["fields"]["license"], "required");
            let res = post(
                "/api/v1/asr/models",
                json!({ "name": "Junk", "asset_id": junk_id, "license": "MIT" }),
            )
            .await;
            assert_eq!(res.status_code(), 400, "{}", res.text());
            assert_eq!(res.json::<Value>()["error"], "asr-model-unsupported");
            let res = post(
                "/api/v1/asr/models",
                json!({ "name": "Parakeet", "asset_id": asset_id, "license": "CC-BY-4.0" }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let model = res.json::<Value>();
            assert_eq!(model["family"], "parakeet_tdt");
            assert_eq!(model["license"], "CC-BY-4.0");
            assert_eq!(model["check"]["status"], "valid", "{model}");
            assert!(model["check"]["rtf"].as_f64().unwrap() > 0.0);
            let wer = model["check"]["wer"].as_f64().unwrap();
            assert!(wer > 0.0 && wer < 1.0, "partial sentence: {wer}");
            let model_id = model["id"].as_str().unwrap().to_string();

            // Audio models stay out of the vision registry, and back.
            let vision = server
                .get("/api/v1/ml/models")
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .await
                .json::<Value>();
            assert_eq!(vision["count"], 0, "{vision}");
            let check = post(&format!("/api/v1/asr/models/{model_id}/check"), json!({})).await;
            assert_eq!(check.status_code(), 200);
            assert!(
                check.json::<Value>().get("carriers").is_none(),
                "no dedicated worker"
            );

            // Dedicated transcription queue: the check also runs there
            // (inline in tests) and is kept per carrier.
            unsafe {
                std::env::set_var("PNEX_ASR_QUEUE_TAG", "asr");
                std::env::set_var("PNEX_ASR_CARRIER", "gpu-test");
            }
            let check = post(&format!("/api/v1/asr/models/{model_id}/check"), json!({})).await;
            unsafe {
                std::env::remove_var("PNEX_ASR_QUEUE_TAG");
                std::env::remove_var("PNEX_ASR_CARRIER");
            }
            assert_eq!(check.status_code(), 200, "{}", check.text());
            let got = server
                .get(&format!("/api/v1/asr/models/{model_id}"))
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .await
                .json::<Value>();
            assert_eq!(got["carriers"][0]["carrier"], "gpu-test", "{got}");
            assert_eq!(got["carriers"][0]["check"]["status"], "valid", "{got}");
            assert!(got["carriers"][0]["check"]["rtf"].as_f64().unwrap() > 0.0);

            // Test by dropping a clip: unknown format refused; a WAV is
            // decoded (ffmpeg) and transcribed by the warm runtime.
            let clip = |name: &str, bytes: Vec<u8>| {
                server
                    .post(&format!("/api/v1/asr/models/{model_id}/test?name={name}"))
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org.to_string())
                    .add_header("Content-Type", "application/octet-stream")
                    .bytes(bytes.into())
            };
            let res = clip("notes.txt", b"hello".to_vec()).await;
            assert_eq!(res.status_code(), 400);
            assert_eq!(res.json::<Value>()["error"], "asr-test-audio-unsupported");
            if has_ffmpeg {
                let res = clip("tone.wav", tone_server_wav()).await;
                assert_eq!(res.status_code(), 200, "{}", res.text());
                let r = res.json::<Value>();
                assert!(r["text"].as_str().unwrap().contains("lune"), "{r}");
                assert_eq!(r["words"][1]["word"], "surface");
                assert_eq!(r["audio_ms"], 12_000);
                assert_eq!(r["truncated"], false);
            }

            // VAD and diarization models (D166, lot 5): single ONNX files,
            // task and family read from their metadata.
            let side = |name: &'static str, key: &'static str, value: &'static str| {
                let up = upload(&format!("{name}.onnx"), onnx_with_meta(key, value));
                let post = &post;
                async move {
                    let asset = up.await;
                    assert!(asset.status_code().is_success(), "{}", asset.text());
                    let id = asset.json::<Value>()["id"].as_str().unwrap().to_string();
                    post(
                        "/api/v1/asr/models",
                        json!({ "name": name, "asset_id": id, "license": "MIT" }),
                    )
                    .await
                }
            };
            let res = side("vad", "model_type", "silero-vad").await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let vad = res.json::<Value>();
            assert_eq!(vad["task"], "vad");
            assert_eq!(vad["family"], "silero");
            assert_eq!(vad["check"]["status"], "valid", "{vad}");
            assert!(vad["check"].get("wer").is_none(), "no WER for a VAD");
            let vad_id = vad["id"].as_str().unwrap().to_string();
            // A segmentation model is checked with an embedding model: none yet.
            let res = side("seg", "model_type", "pyannote-segmentation-3.0").await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let seg = res.json::<Value>();
            assert_eq!(seg["task"], "diarization_segmentation");
            assert_eq!(seg["check"]["status"], "invalid", "{seg}");
            let seg_id = seg["id"].as_str().unwrap().to_string();
            let res = side("emb", "framework", "3d-speaker").await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let emb = res.json::<Value>();
            assert_eq!(emb["task"], "speaker_embedding");
            assert_eq!(emb["check"]["status"], "valid", "{emb}");
            let emb_id = emb["id"].as_str().unwrap().to_string();
            let check = post(&format!("/api/v1/asr/models/{seg_id}/check"), json!({})).await;
            assert_eq!(check.status_code(), 200, "{}", check.text());
            assert_eq!(check.json::<Value>()["check"]["status"], "valid");
            let all = server
                .get("/api/v1/asr/models")
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .await
                .json::<Value>();
            let mut tasks: Vec<&str> = all["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["task"].as_str().unwrap())
                .collect();
            tasks.sort_unstable();
            assert_eq!(
                tasks,
                ["asr", "diarization_segmentation", "speaker_embedding", "vad"]
            );
            let res = server
                .post(&format!("/api/v1/asr/models/{vad_id}/test?name=a.wav"))
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .add_header("Content-Type", "application/octet-stream")
                .bytes(tone_server_wav().into())
                .await;
            assert_eq!(res.status_code(), 400);
            assert_eq!(res.json::<Value>()["error"], "asr-model-unsupported");

            // Profile validation: right task per field, diarization = both.
            for (body, field, token) in [
                (json!({ "name": "X", "asr_model_id": vad_id }), "asr_model_id", "invalid"),
                (
                    json!({ "name": "X", "asr_model_id": model_id, "vad_model_id": model_id }),
                    "vad_model_id",
                    "invalid",
                ),
                (
                    json!({ "name": "X", "asr_model_id": model_id, "diarization_model_id": seg_id }),
                    "diarization_embedding_model_id",
                    "required",
                ),
                (
                    json!({ "name": "X", "asr_model_id": model_id,
                            "diarization_model_id": emb_id, "diarization_embedding_model_id": emb_id }),
                    "diarization_model_id",
                    "invalid",
                ),
                // The language fallback is another speech-to-text model.
                (
                    json!({ "name": "X", "asr_model_id": model_id, "fallback_asr_model_id": model_id }),
                    "fallback_asr_model_id",
                    "invalid",
                ),
                (
                    json!({ "name": "X", "asr_model_id": model_id, "fallback_asr_model_id": vad_id }),
                    "fallback_asr_model_id",
                    "invalid",
                ),
                (
                    json!({ "name": "X", "asr_model_id": model_id, "cluster_threshold": 1.5 }),
                    "cluster_threshold",
                    "invalid",
                ),
            ] {
                let res = post("/api/v1/asr/profiles", body).await;
                assert_eq!(res.status_code(), 400, "{}", res.text());
                assert_eq!(res.json::<Value>()["errors"]["fields"][field], token, "{field}");
            }
            let res = post(
                "/api/v1/asr/profiles",
                json!({
                    "name": "FR diarized", "asr_model_id": model_id, "vad_model_id": vad_id,
                    "diarization_model_id": seg_id, "diarization_embedding_model_id": emb_id,
                    "cluster_threshold": 0.15
                }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let full = res.json::<Value>();
            assert!((full["cluster_threshold"].as_f64().unwrap() - 0.15).abs() < 1e-6, "{full}");
            assert_eq!(full["vad_model_id"], vad_id.as_str());
            assert_eq!(full["diarization_embedding_model_id"], emb_id.as_str());
            let full_id = full["id"].as_str().unwrap().to_string();
            // The org's first profile is its default.
            assert_eq!(full["is_default"], true, "{full}");

            // O77: a model used by a profile is not deleted silently; the
            // forced delete clears it from the profile's optional slot.
            let res = side("vad2", "model_type", "silero-vad").await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let vad2_id = res.json::<Value>()["id"].as_str().unwrap().to_string();
            let res = post(
                "/api/v1/asr/profiles",
                json!({ "name": "Doomed", "asr_model_id": model_id, "vad_model_id": vad2_id }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let doomed = res.json::<Value>();
            assert_eq!(doomed["is_default"], false, "{doomed}");
            let doomed_id = doomed["id"].as_str().unwrap().to_string();
            // Making another profile the default unsets the previous one.
            let res = server
                .patch(&common::fresh(&server, "PATCH", &format!("/api/v1/asr/profiles/{doomed_id}"), auth.clone(), org.to_string()).await)
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .json(&json!({ "is_default": true }))
                .await;
            assert_eq!(res.status_code(), 200, "{}", res.text());
            assert_eq!(res.json::<Value>()["is_default"], true);
            let full = server
                .get(&format!("/api/v1/asr/profiles/{full_id}"))
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .await
                .json::<Value>();
            assert_eq!(full["is_default"], false, "{full}");
            let delete = |force: bool| {
                server
                    .delete(&format!("/api/v1/asr/models/{vad2_id}?force={force}"))
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org.to_string())
            };
            let res = delete(false).await;
            assert_eq!(res.status_code(), 409, "{}", res.text());
            let e = res.json::<Value>();
            assert_eq!(e["error"], "asr-model-in-use");
            assert_eq!(e["errors"]["args"]["profiles"], "Doomed", "{e}");
            let res = delete(true).await;
            assert_eq!(res.status_code(), 204, "{}", res.text());
            let doomed = server
                .get(&format!("/api/v1/asr/profiles/{doomed_id}"))
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .await
                .json::<Value>();
            assert!(doomed["vad_model_id"].is_null(), "{doomed}");

            // Profile + enabled stream.
            let res = post(
                "/api/v1/asr/profiles",
                json!({ "name": "FR", "asr_model_id": model_id }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let profile_id = res.json::<Value>()["id"].as_str().unwrap().to_string();
            let res = post(
                "/api/v1/media/streams",
                json!({
                    "name": "Episode", "kind": "http_file", "url": url,
                    "segment_secs": 10, "asr_profile_id": profile_id, "enabled": true
                }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let stream = res.json::<Value>();
            assert_eq!(stream["enabled"], true);
            let stream_id: uuid::Uuid = stream["id"].as_str().unwrap().parse().unwrap();

            // Transcript search: O2 not configured = empty page; a slug that is
            // not the org's = hidden 404.
            let res = server
                .get("/api/v1/media/transcripts?stream=episode&q=lune")
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .await;
            assert_eq!(res.status_code(), 200, "{}", res.text());
            assert_eq!(res.json::<Value>()["count"], 0);
            let res = server
                .get("/api/v1/media/transcripts?stream=someone_else")
                .add_header("Authorization", auth.clone())
                .add_header("X-Org-Id", org.to_string())
                .await;
            assert_eq!(res.status_code(), 404);

            if !has_ffmpeg {
                eprintln!("ffmpeg not installed: capture part skipped");
                return;
            }

            // Stream test: a first 10 s extract captured and transcribed,
            // nothing stored, the capture state untouched.
            let res = post(
                &format!("/api/v1/media/streams/{stream_id}/test"),
                json!({}),
            )
            .await;
            assert_eq!(res.status_code(), 200, "{}", res.text());
            let t = res.json::<Value>();
            assert!(t.get("capture_error").is_none(), "{t}");
            assert_eq!(t["audio_ms"], 10_000);
            assert!(t["text"].as_str().unwrap().contains("lune"), "{t}");
            let none = media_segments::Entity::find()
                .filter(media_segments::Column::StreamId.eq(stream_id))
                .all(&ctx.db)
                .await
                .unwrap();
            assert!(none.is_empty(), "a test stores nothing");
            let row = media_streams::Entity::find_by_id(stream_id)
                .one(&ctx.db)
                .await
                .unwrap()
                .unwrap();
            let stored = capture::capture_once(&ctx, &row, Duration::from_secs(60))
                .await
                .expect("capture");
            assert_eq!(stored, 2, "0–11 s and 10–12 s");
            let segs = media_segments::Entity::find()
                .filter(media_segments::Column::StreamId.eq(stream_id))
                .all(&ctx.db)
                .await
                .unwrap();
            assert_eq!(segs.len(), 2);
            for s in &segs {
                // Transcribed by the fake runtime, then stopped at the O2 write.
                assert_eq!(s.state, "failed", "{s:?}");
                assert_eq!(s.error.as_deref(), Some("o2-failed"), "{s:?}");
                assert!(
                    s.storage_key.is_some(),
                    "failed segments keep their audio (D161)"
                );
            }

            // VAD (D166): a silent stream is never transcribed, its
            // segments end `skipped_silence` and their audio is purged
            // (retention `none`).
            let res = post(
                "/api/v1/media/streams",
                json!({
                    "name": "Silence", "kind": "http_file", "url": silent_url,
                    "segment_secs": 10, "asr_profile_id": full_id, "enabled": true
                }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let silent_id: uuid::Uuid = res.json::<Value>()["id"].as_str().unwrap().parse().unwrap();
            let row = media_streams::Entity::find_by_id(silent_id)
                .one(&ctx.db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                capture::capture_once(&ctx, &row, Duration::from_secs(60))
                    .await
                    .expect("capture"),
                2
            );
            let quiet = media_segments::Entity::find()
                .filter(media_segments::Column::StreamId.eq(silent_id))
                .all(&ctx.db)
                .await
                .unwrap();
            assert_eq!(quiet.len(), 2);
            for s in &quiet {
                assert_eq!(s.state, "skipped_silence", "{s:?}");
                assert!(s.storage_key.is_none(), "audio purged: {s:?}");
            }
            // Speech with the same profile: VAD, transcription and
            // diarization ran; the chain stops at the O2 write as above.
            let res = post(
                "/api/v1/media/streams",
                json!({
                    "name": "Diarized", "kind": "http_file", "url": url,
                    "segment_secs": 10, "asr_profile_id": full_id, "enabled": true
                }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let diar_id: uuid::Uuid = res.json::<Value>()["id"].as_str().unwrap().parse().unwrap();
            let row = media_streams::Entity::find_by_id(diar_id)
                .one(&ctx.db)
                .await
                .unwrap()
                .unwrap();
            capture::capture_once(&ctx, &row, Duration::from_secs(60))
                .await
                .expect("capture");
            let spoken = media_segments::Entity::find()
                .filter(media_segments::Column::StreamId.eq(diar_id))
                .all(&ctx.db)
                .await
                .unwrap();
            assert_eq!(spoken.len(), 2);
            for s in &spoken {
                assert_eq!(s.error.as_deref(), Some("o2-failed"), "{s:?}");
            }

            // Replay: failed segments with audio go back to the queue (run
            // inline here, they fail again at the O2 write).
            let res = post(
                &format!("/api/v1/media/streams/{stream_id}/segments/retry"),
                json!({}),
            )
            .await;
            assert_eq!(res.status_code(), 200, "{}", res.text());
            assert_eq!(res.json::<Value>()["requeued"], 2);

            // Past the replay window, the pruner deletes their audio.
            let store = pnex_backend::services::media::MediaSettings::from_config(&ctx.config)
                .store()
                .unwrap();
            let prune =
                || pnex_backend::services::media_ingest::segments::prune_audio(&ctx.db, &store);
            assert_eq!(prune().await.unwrap(), 0, "inside the window");
            let old: sea_orm::prelude::DateTimeWithTimeZone =
                (chrono::Utc::now() - chrono::Duration::hours(1)).into();
            media_segments::Entity::update_many()
                .col_expr(
                    media_segments::Column::UpdatedAt,
                    sea_orm::sea_query::Expr::value(old),
                )
                .filter(media_segments::Column::StreamId.eq(stream_id))
                .exec(&ctx.db)
                .await
                .unwrap();
            let keys: Vec<String> = segs.iter().filter_map(|s| s.storage_key.clone()).collect();
            assert_eq!(prune().await.unwrap(), 2);
            for k in keys {
                assert!(!store.exists(&k).await.unwrap(), "{k}");
            }
        },
    )
    .await;
    let _ = std::fs::remove_dir_all(models_dir);
}

/// Batch analysis of a library file (vision.md D211): the
/// `transcribe` step is blocked without a profile, then starts a hidden
/// batch stream on the version (outside the stream list), whose segments
/// sit on the file clock (the version date, even days old: never skipped as
/// backlog), go to the ASR, and close the analysis once. O2 is not
/// configured, so every segment fails at the transcript write and the
/// analysis ends `media-analysis-transcribe-failed`.
#[tokio::test]
#[serial]
async fn file_analysis_transcribes_in_batch() {
    use pnex_backend::models::_entities::media_versions;
    use sea_orm::{ActiveModelTrait, Set};
    let models_dir =
        std::env::temp_dir().join(format!("pnex-asr-batch-models-{}", std::process::id()));
    unsafe {
        std::env::set_var("PNEX_ASR_BIN", fake_runtime());
        std::env::set_var("PNEX_ASR_MODELS_DIR", &models_dir);
    }
    let base = common::spawn_mock_rauthy().await;
    unsafe { std::env::set_var("RAUTHY_URL", &base) };
    let alice = common::valid_token(
        &base,
        "00000000-0000-0000-0000-00000000000a",
        "alice",
        "alice@example.com",
    );
    if decoder::resolve(&CaptureSettings::from_env().ffmpeg).is_none() {
        eprintln!("ffmpeg not installed: skipped");
        return;
    }
    let config: RequestConfig = RequestConfigBuilder::new().build();
    loco_rs::testing::request::request_with_config::<App, _, _>(
        config,
        move |server, ctx| async move {
            common::seed_catalogue(&ctx.db).await;
            let org = server
                .get("/api/v1/user-info")
                .add_header("Authorization", format!("Bearer {alice}"))
                .await
                .json::<Value>()["orgs"][0]["id"]
                .as_i64()
                .unwrap();
            let auth = format!("Bearer {alice}");
            let get = |path: String| {
                server
                    .get(&path)
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org.to_string())
            };
            let post = |path: String, body: Value| {
                server
                    .post(&path)
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org.to_string())
                    .json(&body)
            };
            let upload = |name: &str, kind: &str, bytes: Vec<u8>| {
                server
                    .post(&format!("/api/v1/media?filename={name}&kind={kind}"))
                    .add_header("Authorization", auth.clone())
                    .add_header("X-Org-Id", org.to_string())
                    .add_header("Content-Type", "application/octet-stream")
                    .bytes(bytes.into())
            };

            let res = upload("interview.wav", "audio", tone_server_wav()).await;
            assert!(res.status_code().is_success(), "{}", res.text());
            let audio = res.json::<Value>();
            let audio_id = audio["id"].as_str().unwrap().to_string();
            let transcribe = json!({ "steps": ["transcribe"], "locale": "fr-FR" });

            // No transcription profile yet: offered but blocked, start = 409.
            let state = get(format!("/api/v1/media/{audio_id}/analyses"))
                .await
                .json::<Value>();
            assert_eq!(state["offers"][0]["step"], "transcribe", "{state}");
            assert_eq!(state["offers"][0]["blocked"], "media-analysis-no-asr");
            let res = post(
                format!("/api/v1/media/{audio_id}/analyses"),
                transcribe.clone(),
            )
            .await;
            assert_eq!(res.status_code(), 409, "{}", res.text());
            assert_eq!(res.json::<Value>()["error"], "media-analysis-no-asr");

            let res = upload("parakeet.tar.bz2", "model", parakeet_archive()).await;
            let model_asset = res.json::<Value>()["id"].as_str().unwrap().to_string();
            let res = post(
                "/api/v1/asr/models".into(),
                json!({ "name": "Parakeet", "asset_id": model_asset, "license": "CC-BY-4.0" }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let model_id = res.json::<Value>()["id"].as_str().unwrap().to_string();
            let res = post(
                "/api/v1/asr/profiles".into(),
                json!({ "name": "FR", "asr_model_id": model_id }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());
            let default_profile = res.json::<Value>()["id"].as_str().unwrap().to_string();
            // First by name but not the default: the analysis must not take it.
            let res = post(
                "/api/v1/asr/profiles".into(),
                json!({ "name": "AA", "asr_model_id": model_id, "language": "en" }),
            )
            .await;
            assert_eq!(res.status_code(), 201, "{}", res.text());

            // The file is days old: its segments land days in the past.
            let version_id = pnex_backend::models::_entities::media_assets::Entity::find_by_id(
                audio_id.parse::<uuid::Uuid>().unwrap(),
            )
            .one(&ctx.db)
            .await
            .unwrap()
            .unwrap()
            .current_version_id
            .unwrap();
            let old = chrono::Utc::now() - chrono::Duration::days(3);
            let mut v: media_versions::ActiveModel = media_versions::Entity::find_by_id(version_id)
                .one(&ctx.db)
                .await
                .unwrap()
                .unwrap()
                .into();
            v.created_at = Set(old.into());
            v.update(&ctx.db).await.unwrap();

            let res = post(
                format!("/api/v1/media/{audio_id}/analyses"),
                transcribe.clone(),
            )
            .await;
            assert_eq!(res.status_code(), 202, "{}", res.text());
            let stream = media_streams::Entity::find()
                .filter(media_streams::Column::MediaVersionId.eq(version_id))
                .one(&ctx.db)
                .await
                .unwrap()
                .expect("batch stream");
            assert_eq!(stream.pace, "batch");
            assert_eq!(
                stream.asr_profile_id.map(|p| p.to_string()),
                Some(default_profile),
                "the analysis runs the default profile"
            );
            assert!(stream.enabled && stream.run_id.is_some(), "{stream:?}");
            assert!(stream.slug.starts_with("file_"), "{}", stream.slug);
            let list = get("/api/v1/media/streams".into()).await.json::<Value>();
            assert_eq!(list["count"], 0, "hidden from the stream list: {list}");
            assert_eq!(stream.media_asset_id, Some(audio_id.parse().unwrap()));

            // The run is listed and shown by default (D276); O2 is not
            // configured, so its text is unavailable, never an error.
            let t = get(format!("/api/v1/media/{audio_id}/transcript")).await;
            assert_eq!(t.status_code(), 200, "{}", t.text());
            let t = t.json::<Value>();
            assert_eq!(t["runs"].as_array().unwrap().len(), 1, "{t}");
            assert_eq!(t["runs"][0]["origin"], "pnex");
            assert_eq!(t["runs"][0]["version_id"], version_id.to_string());
            assert!(t["runs"][0]["lang"].is_string(), "{t}");
            assert_eq!(t["run"], t["runs"][0]["id"]);
            assert_eq!(t["run"], stream.run_id.unwrap().to_string());
            assert_eq!(t["unavailable"], true, "{t}");
            let other = uuid::Uuid::new_v4();
            let res = get(format!("/api/v1/media/{audio_id}/transcript?run={other}")).await;
            assert_eq!(res.status_code(), 404);
            let res = get(format!("/api/v1/media/{other}/transcript")).await;
            assert_eq!(res.status_code(), 404);
            // Platform subtitles need the text store: refused, nothing recorded.
            let cues = [pnex_backend::services::media_runs::PlatformCue {
                start_ms: 0,
                end_ms: 2_000,
                text: "bonjour".into(),
            }];
            let stored = pnex_backend::services::media_runs::store_platform_run(
                &ctx,
                org,
                audio_id.parse().unwrap(),
                "fr",
                &cues,
            )
            .await;
            assert!(
                matches!(
                    stored,
                    Err(pnex_backend::services::media_runs::RunError::Store(_))
                ),
                "{stored:?}"
            );
            let t = get(format!("/api/v1/media/{audio_id}/transcript"))
                .await
                .json::<Value>();
            assert_eq!(t["runs"].as_array().unwrap().len(), 1, "{t}");
            // In flight: a relaunch is refused.
            let res = post(
                format!("/api/v1/media/{audio_id}/analyses"),
                transcribe.clone(),
            )
            .await;
            assert_eq!(res.status_code(), 409, "{}", res.text());
            assert_eq!(res.json::<Value>()["error"], "media-analysis-busy");

            // The capture: no `-re`, file clock, ASR queue (inline here).
            let started = std::time::Instant::now();
            let stored = capture::capture_once(&ctx, &stream, Duration::from_secs(60))
                .await
                .expect("capture");
            assert_eq!(stored, 1, "12 s in one 30 s segment");
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "not paced in real time"
            );
            let mut segs = media_segments::Entity::find()
                .filter(media_segments::Column::StreamId.eq(stream.id))
                .all(&ctx.db)
                .await
                .unwrap();
            segs.sort_by_key(|s| s.seq);
            assert_eq!(segs.len(), 1);
            // Position 0 = the date of the run (O2 refuses documents dated
            // days back), however old the version.
            let run_at =
                pnex_backend::services::media_runs::run_base(&ctx.db, stream.run_id.unwrap())
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(
                segs[0].started_at.timestamp_millis(),
                run_at.timestamp_millis()
            );
            assert!(
                run_at > old + chrono::Duration::days(2),
                "not the version date"
            );
            for s in &segs {
                assert_eq!(s.clock_source, "file", "{s:?}");
                // Transcribed, then stopped at the O2 write: not skipped.
                assert_eq!(s.state, "failed", "{s:?}");
                assert_eq!(s.error.as_deref(), Some("o2-failed"), "{s:?}");
            }

            // End of the file (what the capture supervisor does).
            let mut am: media_streams::ActiveModel = stream.clone().into();
            am.enabled = Set(false);
            let stream = am.update(&ctx.db).await.unwrap();
            pnex_backend::services::media_analyses::batch_capture_ended(&ctx, &stream, false).await;
            let state = get(format!("/api/v1/media/{audio_id}/analyses"))
                .await
                .json::<Value>();
            let a = &state["analyses"][0];
            assert_eq!(a["step"], "transcribe", "{state}");
            assert_eq!(a["state"], "failed", "{state}");
            assert_eq!(
                a["error_code"], "media-analysis-transcribe-failed",
                "{state}"
            );
        },
    )
    .await;
}
