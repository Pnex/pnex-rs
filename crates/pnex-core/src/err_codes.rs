//! Machine error codes shared by the backend controllers and the frontend
//! error resolver (`crates/pnex-frontend/src/api/error_i18n.rs`).
//!
//! Doctrine (i18n chantier, 2026-09-22):
//! - every user-facing error carries a machine code;
//! - the frontend resolves `err-<code-kebab>` against its fluent locales
//!   (render time only — `t!` panics outside a reactive render scope);
//! - the human-readable `description`/`message` is the **canonical English
//!   fallback**, displayed verbatim for unregistered codes (documented
//!   exception: runtime diagnostics with arbitrary data — `last_error`,
//!   debug feed, node/starlark errors);
//! - interpolatable data travels in `args` (JSON object of strings), never
//!   pre-rendered into the message.
//!
//! Adding a code = 1 const + entry in `ALL` + the `err-<kebab>` key in BOTH
//! `crates/pnex-frontend/locales/*.ftl` files. Enforced by the cross-checks:
//! `crates/pnex-backend/tests/error_codes.rs` (every literal first argument
//! of `ErrorDetail::new(` must be in `ALL`) and the frontend test
//! `err_codes_resolve_in_en_fr` (every `ALL` code has its key in both
//! locales).

// ── Client-side codes (pnex-frontend, resolved at display time) ──────────

/// Network failure (api/client.rs `send`/`send_bytes`).
pub const CLIENT_NETWORK: &str = "client-network";
/// Response body failed JSON decoding (api/client.rs).
pub const CLIENT_UNREADABLE_BODY: &str = "client-unreadable-body";
/// 2xx response with an empty body where a body was required.
pub const CLIENT_EMPTY_BODY: &str = "client-empty-body";
/// Refresh-token flow failed → session expired.
pub const CLIENT_SESSION_EXPIRED: &str = "client-session-expired";

// ── Flash bridge errors (pnex-frontend `flash.rs`, OTA modal) ────────────

/// The `window.pnexFlash` JS bridge is not loaded (non-secure context).
pub const FLASH_FLASHER_MISSING: &str = "flash-flasher-missing";
/// The bridge did not return a promise (unexpected JS glue).
pub const FLASH_NOT_A_PROMISE: &str = "flash-not-a-promise";
/// Web-serial unavailable or device port lost (bridge-level failure).
pub const FLASH_UNAVAILABLE: &str = "flash-unavailable";

// ── Flow editor client diagnostics (node inspector) ──────────────────────

/// Device API unreachable — nothing can be said about the device.
pub const PIN_CHECK_UNAVAILABLE: &str = "pin_check_unavailable";
/// Device absent from the registry (deleted, or never existed).
pub const DEVICE_DELETED: &str = "device_deleted";
/// Device present but disabled (`active = false`).
pub const DEVICE_INACTIVE: &str = "device_inactive";
/// Device online in DB but not connected (`pinout.connected = false`).
pub const DEVICE_OFFLINE: &str = "device_offline";
/// Pin label absent from the device pinout.
pub const PIN_MISSING: &str = "pin_missing";
/// Pin mode is an output while the node performs a read.
pub const PIN_IS_OUTPUT: &str = "pin_is_output";
/// Pin mode is not an output while the node performs a write.
pub const DEVICE_WRITE_PIN_MODE: &str = "device_write_pin_mode";
/// Input pin with no subscription: the generic firmware publishes nothing.
pub const PIN_NOT_SUBSCRIBED: &str = "pin_not_subscribed";

// ── Controller codes (batch orgs/pois/tours/dashboards/media/functions/annotation_layers) ──

pub const ORG_NAME_DUPLICATE: &str = "org-name-duplicate";
/// The caller is not a member of the `X-Org-Id` organisation (403).
pub const ORG_NOT_MEMBER: &str = "org-not-member";
/// The caller's role does not hold the permission of the operation (403,
/// iam.md §8); `args.permission` names it (`service:verb`).
pub const ACCESS_DENIED: &str = "access-denied";
/// An access key called an operation outside the org ones (profile, org list, MCP, platform) or a socket (403, iam.md §7).
pub const ACCESS_KEY_NOT_ALLOWED: &str = "access-key-not-allowed";
/// A point-in-time access key read without its instant (400, markets-research.md D898).
pub const AS_OF_REQUIRED: &str = "as-of-required";
/// A point-in-time access key called an operation that does not honour `as_of`, or a write (400, D899).
pub const AS_OF_UNSUPPORTED: &str = "as-of-unsupported";
/// Service account not found in the org (404).
pub const IAM_SERVICE_ACCOUNT_NOT_FOUND: &str = "iam-service-account-not-found";
/// A service account of the org already has this name (409).
pub const IAM_SERVICE_ACCOUNT_NAME_TAKEN: &str = "iam-service-account-name-taken";
/// Access key not found, or already revoked (404).
pub const IAM_ACCESS_KEY_NOT_FOUND: &str = "iam-access-key-not-found";
/// Two keys of the service account are active already (409): revoke one first.
pub const IAM_ACCESS_KEY_LIMIT: &str = "iam-access-key-limit";
/// Custom role not found in the org (404).
pub const IAM_ROLE_NOT_FOUND: &str = "iam-role-not-found";
/// Team not found in the org (404).
pub const IAM_TEAM_NOT_FOUND: &str = "iam-team-not-found";
/// Not a member of the org (404).
pub const IAM_MEMBER_NOT_FOUND: &str = "iam-member-not-found";
/// Nobody sets their own attributes (403).
pub const IAM_OWN_ATTRIBUTES: &str = "iam-own-attributes";
/// Assignment not found in the org (404).
pub const IAM_ASSIGNMENT_NOT_FOUND: &str = "iam-assignment-not-found";
/// A custom role of the org already has this key (409).
pub const IAM_ROLE_KEY_TAKEN: &str = "iam-role-key-taken";
/// A team of the org already has this name (409).
pub const IAM_TEAM_NAME_TAKEN: &str = "iam-team-name-taken";
/// The holder already has this role (409).
pub const IAM_ASSIGNMENT_DUPLICATE: &str = "iam-assignment-duplicate";
/// The custom role changed since it was read (409, `args.current`).
pub const IAM_VERSION_CONFLICT: &str = "iam-version-conflict";
/// The caller does not hold a permission the role would give (403, `args.permission`, D293).
pub const IAM_ESCALATION: &str = "iam-escalation";
/// An org-scoped route was called without a valid `X-Org-Id` header (400).
pub const ORG_HEADER_REQUIRED: &str = "org-header-required";
pub const ORG_NOT_EMPTY: &str = "org-not-empty";
/// The org of an `/api/v1/orgs/{id}` path is not the `X-Org-Id` one (403).
pub const ORG_PATH_MISMATCH: &str = "org-path-mismatch";
/// No pending invitation of the caller under this id: unknown, expired,
/// answered, revoked or addressed to another email (404).
pub const ORG_INVITATION_NOT_FOUND: &str = "org-invitation-not-found";
pub const ORG_OWNER_GRANT_FORBIDDEN: &str = "org-owner-grant-forbidden";
pub const ORG_MEMBER_DUPLICATE: &str = "org-member-duplicate";
pub const ORG_OWNER_EDIT_FORBIDDEN: &str = "org-owner-edit-forbidden";
pub const ORG_LAST_OWNER: &str = "org-last-owner";
pub const ORG_OWNER_REMOVE_FORBIDDEN: &str = "org-owner-remove-forbidden";
/// `PATCH /api/v1/profile` without any field.
pub const PROFILE_PATCH_EMPTY: &str = "profile-patch-empty";
pub const POI_DEVICE_ALREADY_PLACED: &str = "poi-device-already-placed";
pub const POI_LINK_DUPLICATE: &str = "poi-link-duplicate";
pub const TOUR_VERSION_CONFLICT: &str = "tour-version-conflict";
pub const TOUR_NOT_PUBLISHED: &str = "tour-not-published";
pub const DASHBOARD_VERSION_CONFLICT: &str = "dashboard-version-conflict";
pub const MEDIA_LAST_VERSION: &str = "media-last-version";
pub const MEDIA_FILE_TOO_LARGE: &str = "media-file-too-large";
/// Upload refused: content not an allowed format, extension not matching
/// it, or format not fitting the asset's kind (media_sniff allowlist).
pub const MEDIA_FORMAT_UNSUPPORTED: &str = "media-format-unsupported";
/// Document indexing (doc-search.md P1): format not indexable.
pub const MEDIA_INDEX_UNSUPPORTED: &str = "media-index-unsupported";
/// Document indexing: container or page count over the extraction limits.
pub const MEDIA_INDEX_TOO_LARGE: &str = "media-index-too-large";
/// Document indexing: file corrupt or unparsable.
pub const MEDIA_INDEX_MALFORMED: &str = "media-index-malformed";
/// Document indexing: bytes missing from the media store.
pub const MEDIA_INDEX_UNREADABLE: &str = "media-index-unreadable";
/// Reindex asked on an asset that is not a document or a table.
pub const MEDIA_INDEX_NOT_A_DOCUMENT: &str = "media-index-not-a-document";
/// File analysis step needing an LLM while none resolves for the org (D213).
pub const MEDIA_ANALYSIS_NO_LLM: &str = "media-analysis-no-llm";
/// File analysis step already queued or running.
pub const MEDIA_ANALYSIS_BUSY: &str = "media-analysis-busy";
/// A media asset of a batch is unknown to the organisation or has no version.
pub const MEDIA_NOT_FOUND: &str = "media-not-found";
/// File analysis step not offered for this kind of file.
pub const MEDIA_ANALYSIS_STEP_INVALID: &str = "media-analysis-step-invalid";
/// Summary impossible: the file yielded no text.
pub const MEDIA_ANALYSIS_NO_TEXT: &str = "media-analysis-no-text";
/// The LLM call of a file analysis failed.
pub const MEDIA_ANALYSIS_LLM_FAILED: &str = "media-analysis-llm-failed";
/// The org's daily AI call cap was reached during a file analysis.
pub const MEDIA_ANALYSIS_QUOTA: &str = "media-analysis-quota";
/// A file analysis stopped with the server (restart while running).
pub const MEDIA_ANALYSIS_INTERRUPTED: &str = "media-analysis-interrupted";
/// A large file analysis was launched without its confirmation.
pub const MEDIA_ANALYSIS_LARGE: &str = "media-analysis-large";
/// No ASR profile with valid models: a file cannot be transcribed (D211).
pub const MEDIA_ANALYSIS_NO_ASR: &str = "media-analysis-no-asr";
/// The audio of the file could not be read or decoded (D211).
pub const MEDIA_ANALYSIS_CAPTURE_FAILED: &str = "media-analysis-capture-failed";
/// Every segment of the file failed its transcription (D211).
pub const MEDIA_ANALYSIS_TRANSCRIBE_FAILED: &str = "media-analysis-transcribe-failed";
/// A speech attribution changed since the version the client read (D272).
pub const MEDIA_ATTRIBUTION_CONFLICT: &str = "media-attribution-conflict";
/// No ready voice profile to compare the speakers with (D275).
pub const MEDIA_ANALYSIS_NO_VOICE_PROFILE: &str = "media-analysis-no-voice-profile";
/// No PNeX transcription with speakers to identify (D275).
pub const MEDIA_ANALYSIS_NO_SPEAKERS: &str = "media-analysis-no-speakers";
/// The voice identification could not run (model, audio) (D275).
pub const MEDIA_ANALYSIS_IDENTIFY_FAILED: &str = "media-analysis-identify-failed";
/// No valid object detection model in the org (D215).
pub const MEDIA_ANALYSIS_NO_DETECTOR: &str = "media-analysis-no-detector";
/// The pictures of the video could not be decoded or analysed (D215).
pub const MEDIA_ANALYSIS_DETECT_FAILED: &str = "media-analysis-detect-failed";
pub const FUNCTIONS_RUNTIME_DISABLED: &str = "functions-runtime-disabled";
/// Delete refused: deployed flows use the function (`args.flows`).
pub const FUNCTION_IN_USE: &str = "function-in-use";
pub const ANNOT_VERSION_CONFLICT: &str = "annot-version-conflict";

// ── Controller codes (batch devices/pins/flows/resources/edge_refs/builds/stitch/fluid/viz/ai/notify) + board/caps display codes ──

/// Board change (O39): the board does not exist.
pub const DEVICE_BOARD_UNKNOWN: &str = "device-board-unknown";
/// Board change (O39): the board carries another chip than the device.
pub const DEVICE_BOARD_SOC_MISMATCH: &str = "device-board-soc-mismatch";
pub const PIN_INVALID_BODY: &str = "pin-invalid-body";
pub const PIN_GPIO_NOT_ADMITTED: &str = "pin-gpio-not-admitted";
pub const PIN_FLOW_CONFLICT: &str = "pin-flow-conflict";
pub const PIN_DEVICE_OFFLINE: &str = "pin-device-offline";
pub const PIN_WRITE_VALUE_REQUIRED: &str = "pin-write-value-required";
pub const PIN_WRITE_VALUE_INVALID: &str = "pin-write-value-invalid";
pub const PIN_WRITE_DUTY_TYPE: &str = "pin-write-duty-type";
pub const PIN_WRITE_DUTY_RANGE: &str = "pin-write-duty-range";
pub const PIN_WRITE_MODE_NOT_OUTPUT: &str = "pin-write-mode-not-output";
pub const PIN_SUBSCRIBE_INTERVAL_REQUIRED: &str = "pin-subscribe-interval-required";
pub const PIN_SUBSCRIBE_INTERVAL_MIN: &str = "pin-subscribe-interval-min";
pub const PIN_SUBSCRIBE_INTERVAL_MAX: &str = "pin-subscribe-interval-max";
pub const PIN_OP_UNKNOWN: &str = "pin-op-unknown";
/// Deploy rejected: the candidate flow writes an output pin already driven
/// by another deployed flow (one write source per output).
pub const PIN_ALREADY_ASSIGNED: &str = "pin-already-assigned";
/// Manual write refused: the pin is written by a deployed flow.
pub const PIN_RESERVED_BY_FLOW: &str = "pin-reserved-by-flow";
pub const FLOW_DEBUG_DISABLED: &str = "flow-debug-disabled";
pub const FLOW_STALE_VERSION: &str = "flow-stale-version";
pub const FLOW_INJECT_NOT_DEPLOYED: &str = "flow-inject-not-deployed";
pub const FLOW_INJECT_NODE: &str = "flow-inject-node";
pub const FLOW_INJECT_UNAVAILABLE: &str = "flow-inject-unavailable";
pub const FLOW_STOP_NOT_DEPLOYED: &str = "flow-stop-not-deployed";
pub const FLOW_START_NOT_STOPPED: &str = "flow-start-not-stopped";
pub const FLOW_NO_DEPLOYED_VERSION: &str = "flow-no-deployed-version";
pub const FLOW_DEVICE_WRITE_VALUES_EMPTY: &str = "flow-device-write-values-empty";
/// The flow runtime is unavailable or did not acknowledge; `args.detail`
/// carries the engine diagnostic verbatim.
pub const FLOW_RUNTIME: &str = "flow-runtime";
pub const RESOURCE_EDGE_DUPLICATE: &str = "resource-edge-duplicate";
/// Kind outside the organisation layer registry (`args.kind`).
pub const RESOURCE_KIND_UNKNOWN: &str = "resource-kind-unknown";
/// A move would make a resource its own ancestor.
pub const RESOURCE_CYCLE: &str = "resource-cycle";
/// Another WiFi entry of the org already uses this SSID (409).
pub const EDGE_SSID_TAKEN: &str = "edge-ssid-taken";
/// Another host entry of the org already uses this host (409).
pub const EDGE_HOST_TAKEN: &str = "edge-host-taken";
/// OTA deployment (edge.md §3.7): an assignment is already active on the device.
pub const OTA_IN_PROGRESS: &str = "ota-in-progress";
/// Device firmware predates OTA support (no `ota` cap announced).
pub const OTA_NOT_READY: &str = "ota-not-ready";
/// No deployable (successful, OTA-stamped) build, or artifact missing.
pub const OTA_NO_ARTIFACT: &str = "ota-no-artifact";
/// Image exceeds the ESP8266 OTA staging budget.
pub const OTA_TOO_LARGE: &str = "ota-too-large";
/// Device already runs at least the target version (force to redeploy).
pub const OTA_SAME_VERSION: &str = "ota-same-version";
/// No deployable build for the requested version.
pub const OTA_VERSION_NOT_FOUND: &str = "ota-version-not-found";
/// No active OTA deployment to cancel.
pub const OTA_NO_ACTIVE: &str = "ota-no-active";
/// Device-token download refused (any authentication failure, 404).
pub const OTA_AUTH_FAILED: &str = "ota-auth-failed";
/// OTA artifact missing from the store at download time.
pub const OTA_ARTIFACT_NOT_FOUND: &str = "ota-artifact-not-found";
/// Org secrets vault (security.md D110–D118).
pub const SECRET_NOT_FOUND: &str = "secret-not-found";
pub const SECRET_IN_USE: &str = "secret-in-use";
pub const SECRET_NOT_REFERENCED: &str = "secret-not-referenced";
pub const SECRET_NAME_TAKEN: &str = "secret-name-taken";
pub const SECRET_WRITE_FORBIDDEN: &str = "secret-write-forbidden";
/// 404 of `GET /manifests/{kind}/{name}`: no such object, or a pack or PneX manages it.
pub const MANIFEST_NONE: &str = "manifest-none";
/// The platform turned the hub of kits off (hub.md D1520).
pub const KIT_HUB_OFF: &str = "kit-hub-off";
/// The hub of kits did not answer, or answered something unreadable.
pub const KIT_HUB_UNREACHABLE: &str = "kit-hub-unreachable";
/// No kit of this name in the hub.
pub const KIT_NONE: &str = "kit-none";
/// The hub moved since the kit was shown: read it again (`args.commit`).
pub const KIT_CHANGED: &str = "kit-changed";
/// This server runs a version out of the kit's range (`args.range`, `args.server`).
pub const KIT_PNEX: &str = "kit-pnex";
/// A pack the kit needs is missing or out of its range (`args.pack`, `args.wanted`).
pub const KIT_PACK: &str = "kit-pack";
/// A slot is not bound, or a bind or a param names nothing of the kit (`args.detail`).
pub const KIT_BIND: &str = "kit-bind";
/// The signature of a kit does not match the key of its tap (hub.md D1589).
pub const KIT_SIGNATURE: &str = "kit-signature";
/// The org has no tap of that name (D1588).
pub const KIT_TAP_NONE: &str = "kit-tap-none";
/// The org has a tap of that name already.
pub const KIT_TAP_TAKEN: &str = "kit-tap-taken";
/// The files sent by `pnex kit install` are no valid kit (hub.md D1599).
pub const KIT_FOLDER_INVALID: &str = "kit-folder-invalid";
/// 413 of the same route: too much to read for one manifest.
pub const MANIFEST_TOO_LARGE: &str = "manifest-too-large";
/// Launches of `apply` by a machine (api.md D1355). Args of the first two: `detail`.
pub const MANIFEST_INVALID: &str = "manifest-invalid";
pub const MANIFEST_APPLY_FAILED: &str = "manifest-apply-failed";
pub const MANIFEST_CHANGED: &str = "manifest-changed";
pub const MANIFEST_APPLYING: &str = "manifest-applying";
pub const MANIFEST_LAUNCHES_FULL: &str = "manifest-launches-full";
pub const MANIFEST_KIND_REFUSED: &str = "manifest-kind-refused";
/// The route is for a service account: a person applies with their own rights.
pub const ACCESS_KEY_REQUIRED: &str = "access-key-required";
/// Strict R9: only owner/admin attach a vault secret to a field or change
/// its destination; others keep it as is. Args: `field`.
pub const SECRET_DESTINATION_LOCKED: &str = "secret-destination-locked";
/// A build of this device is already queued or running.
pub const BUILD_IN_PROGRESS: &str = "build-in-progress";
pub const STITCH_JOB_TERMINAL: &str = "stitch-job-terminal";
pub const STITCH_STATE_UNKNOWN: &str = "stitch-state-unknown";
pub const STITCH_DISABLED: &str = "stitch-disabled";
pub const STITCH_FRAME_TOO_LARGE: &str = "stitch-frame-too-large";
/// CoolProp rejected a fluid, a mixture or a computation; the engine
/// message travels verbatim in `args.detail`.
pub const COOLPROP_ERROR: &str = "coolprop-error";
/// More cycle points than one request accepts (`args.max`).
pub const THERMO_TOO_MANY_POINTS: &str = "thermo-too-many-points";
pub const LLM_PROVIDER_NOT_FOUND: &str = "llm-provider-not-found";
pub const LLM_PROVIDER_NAME_TAKEN: &str = "llm-provider-name-taken";
/// An image call on a provider declared without image input (D1108).
pub const LLM_PROVIDER_NO_IMAGES: &str = "llm-provider-no-images";
/// LLM consumption needs the org's O2, absent or unreachable (D1109).
pub const LLM_USAGE_UNAVAILABLE: &str = "llm-usage-unavailable";
/// Provider test: the provider has no API key set.
pub const LLM_PROVIDER_NO_KEY: &str = "llm-provider-no-key";
/// Provider test: its API key could not be read from the vault.
pub const LLM_PROVIDER_KEY_UNREADABLE: &str = "llm-provider-key-unreadable";
// Geo providers (geo-layers.md §3.4, phase F).
pub const GEO_PROVIDER_NOT_FOUND: &str = "geo-provider-not-found";
pub const GEO_PROVIDER_NAME_TAKEN: &str = "geo-provider-name-taken";
/// No default provider for the capability (args: `capability`).
pub const GEO_NOT_CONFIGURED: &str = "geo-not-configured";
/// The provider's rate limit is reached (args: `retry_after_s`).
pub const GEO_RATE_LIMITED: &str = "geo-rate-limited";
/// The provider failed or answered unexpectedly (detail verbatim).
pub const GEO_PROVIDER_FAILED: &str = "geo-provider-failed";
/// `geo_geocode`: the default geocoder does not allow keeping its answers.
pub const GEO_STORE_FORBIDDEN: &str = "geo-store-forbidden";
// Geo layers (geo-layers.md, phase A).
pub const GEO_LAYER_NOT_FOUND: &str = "geo-layer-not-found";
pub const GEO_LAYER_NAME_TAKEN: &str = "geo-layer-name-taken";
pub const NOTIFY_CHANNEL_NAME_CONFLICT: &str = "notify-channel-name-conflict";
pub const NOTIFY_TEMPLATE_NAME_CONFLICT: &str = "notify-template-name-conflict";
pub const NOTIFY_TEST_BODY_INVALID: &str = "notify-test-body-invalid";
/// Template render failure (preview, channel test, save-time syntax check);
/// the minijinja detail travels verbatim in `args.detail`.
pub const NOTIFY_TEMPLATE_RENDER: &str = "notify-template-render";
/// The channel driver refused the configuration; its English diagnostic
/// travels verbatim in `args.detail`.
pub const NOTIFY_CHANNEL_CONFIG_INVALID: &str = "notify-channel-config-invalid";
/// A required configuration field of the channel kind is missing
/// (`args.field` = field id of the `field_spec`).
pub const NOTIFY_CHANNEL_FIELD_REQUIRED: &str = "notify-channel-field-required";
/// A test send failed upstream (`args.detail` = verbatim transport error).
pub const NOTIFY_TEST_FAILED: &str = "notify-test-failed";
/// The system mail is not configured, is turned off, or the member has no e-mail
/// (proposals.md D1063).
pub const SYSTEM_MAIL_UNSET: &str = "system-mail-unset";
pub const CAPS_OUT_OF_RANGE: &str = "caps-out-of-range";
pub const CAPS_FLASH_PINS: &str = "caps-flash-pins";
pub const CAPS_PSRAM_PINS: &str = "caps-psram-pins";
pub const CAPS_USB_PINS: &str = "caps-usb-pins";
pub const CAPS_CONSOLE_PINS: &str = "caps-console-pins";
pub const CAPS_ADC2_WIFI: &str = "caps-adc2-wifi";
pub const CAPS_ANALOG_ONLY_ON_A0: &str = "caps-analog-only-on-a0";
pub const CAPS_ADC_ONLY_ON_A0: &str = "caps-adc-only-on-a0";
pub const CAPS_STRAPPING_LOW: &str = "caps-strapping-low";
pub const CAPS_STRAPPING_HIGH: &str = "caps-strapping-high";
pub const CAPS_INPUT_ONLY_PIN: &str = "caps-input-only-pin";
pub const CAPS_NO_PULL_UP: &str = "caps-no-pull-up";
pub const CAPS_PWM_UNSUPPORTED_PIN: &str = "caps-pwm-unsupported-pin";
pub const BOARD_RESERVED_SCREEN: &str = "board-reserved-screen";

// ── System / platform administration (D72) ───────────────────────────────

/// Endpoint reserved to platform administrators (`users.platform_admin`).
pub const PLATFORM_ADMIN_REQUIRED: &str = "platform-admin-required";
/// Retention days outside the accepted range (1..=3650).
pub const RETENTION_OUT_OF_RANGE: &str = "retention-out-of-range";
/// SaaS mode: retention follows the subscription and cannot be changed here.
pub const RETENTION_LOCKED_BY_PLAN: &str = "retention-locked-by-plan";
/// The subscription tier asked for an org does not exist.
pub const TIER_UNKNOWN: &str = "tier-unknown";
/// OpenObserve is not configured on this server (no `settings.openobserve`).
pub const O2_NOT_CONFIGURED: &str = "o2-not-configured";
/// OpenObserve rejected or failed a data deletion.
pub const O2_DELETE_FAILED: &str = "o2-delete-failed";
/// OpenObserve does not support time-range deletion on this stream type.
pub const O2_TIME_RANGE_UNSUPPORTED: &str = "o2-time-range-unsupported";
/// Invalid time range (start must be before end).
pub const O2_TIME_RANGE_INVALID: &str = "o2-time-range-invalid";
/// The typed confirmation does not match the organization name.
pub const CONFIRMATION_MISMATCH: &str = "confirmation-mismatch";

// ── Camera & video (vision.md D73–D80) ─────────────────────────────

/// The device is not a camera (no `camera` cap announced yet).
pub const CAMERA_UNKNOWN: &str = "camera-unknown";
/// No frame received yet for this camera (snapshot).
pub const CAMERA_NO_FRAME: &str = "camera-no-frame";
/// The camera device has no live session (D104 live test).
pub const CAMERA_OFFLINE: &str = "camera-offline";
/// Recording range query without a valid `from` < `to` window (or wider
/// than allowed).
pub const CAMERA_RANGE_INVALID: &str = "camera-range-invalid";
/// The requested recording export exceeds the single-file size cap.
pub const CAMERA_EXPORT_TOO_LARGE: &str = "camera-export-too-large";
/// No recording in the requested range.
pub const CAMERA_EXPORT_EMPTY: &str = "camera-export-empty";
/// Deploy gate: another deployed flow already records this camera (one
/// `video-record` per camera).
pub const CAMERA_ALREADY_RECORDED: &str = "camera-already-recorded";
/// A recorded segment upload from the flow runtime is malformed.
pub const VIDEO_SEGMENT_INVALID: &str = "video-segment-invalid";
/// The events storage (OpenObserve logs) is unreachable or failed.
pub const EVENTS_UNAVAILABLE: &str = "events-unavailable";
/// The shared memory store (Valkey) is unreachable or disabled.
pub const MEMORY_UNAVAILABLE: &str = "memory-unavailable";
/// The notification journal (OpenObserve, D86) could not be read.
pub const NOTIFY_JOURNAL_UNAVAILABLE: &str = "notify-journal-unavailable";
/// An event stream name is invalid (`ev_[a-z0-9_]+`).
pub const EVENT_STREAM_INVALID: &str = "event-stream-invalid";
/// No vision model with this id in the org.
pub const ML_MODEL_NOT_FOUND: &str = "ml-model-not-found";
/// The model's ONNX file (media version) is missing.
pub const ML_MODEL_MISSING_BYTES: &str = "ml-model-missing-bytes";
/// The ONNX model could not be loaded (unsupported ops, wrong input size…).
pub const ML_MODEL_LOAD_FAILED: &str = "ml-model-load-failed";
/// Inference failed on the given image (undecodable image, bad output).
pub const ML_MODEL_INFERENCE_FAILED: &str = "ml-model-inference-failed";
/// The model refuses the spec or fails its test inference (D100) — args `{detail}`.
pub const ML_MODEL_INVALID: &str = "ml-model-invalid";

// ── Custom firmware (firmware.md D87–D94) ─────────────────────────

/// Custom firmware compiling is off on this server (settings.firmware.custom.enabled).
pub const FIRMWARE_CUSTOM_DISABLED: &str = "firmware-custom-disabled";
/// The device SoC differs from the project chip family.
pub const FIRMWARE_CHIP_MISMATCH: &str = "firmware-chip-mismatch";
/// A custom firmware project on a model outside the generic family: a
/// predefined board keeps the firmware maintained by PneX.
pub const FIRMWARE_FAMILY_LOCKED: &str = "firmware-family-locked";
/// Library id outside the pinned catalog (`$value` = id).
pub const FIRMWARE_LIB_UNKNOWN: &str = "firmware-lib-unknown";
/// Catalog library not available for the project chip (`$value` = id).
pub const FIRMWARE_LIB_INCOMPATIBLE: &str = "firmware-lib-incompatible";
/// The sketch failed the lexical guard (`violations` = per-line codes).
pub const FIRMWARE_SOURCE_REFUSED: &str = "firmware-source-refused";
/// Devices are attached to the project (`$count`).
pub const FIRMWARE_PROJECT_IN_USE: &str = "firmware-project-in-use";
/// Sketch violation: absolute include path.
pub const FIRMWARE_INCLUDE_ABSOLUTE: &str = "firmware-include-absolute";
/// Sketch violation: `..` in an include path.
pub const FIRMWARE_INCLUDE_PARENT: &str = "firmware-include-parent";
/// Sketch violation: macro-expanded include.
pub const FIRMWARE_INCLUDE_NOT_LITERAL: &str = "firmware-include-not-literal";
/// Sketch violation: `#embed` directive.
pub const FIRMWARE_EMBED: &str = "firmware-embed";
/// Sketch violation: assembler `.incbin`.
pub const FIRMWARE_INCBIN: &str = "firmware-incbin";
/// Sketch larger than MAX_MAIN_CPP_BYTES.
pub const FIRMWARE_SOURCE_TOO_LARGE: &str = "firmware-source-too-large";
/// Stale `expected_revision_number` on a firmware project save.
pub const FIRMWARE_VERSION_CONFLICT: &str = "firmware-version-conflict";
/// Custom command not announced by the device firmware (`$value` = name).
pub const DEVICE_COMMAND_UNKNOWN: &str = "device-command-unknown";

// ── Edge agent (D95) ─────────────────────────────────────────────────────

/// The target device is not an edge agent.
pub const AGENT_NOT_AN_AGENT: &str = "agent-not-an-agent";
/// Action not applicable to an edge agent (firmware build, OTA, pins).
pub const AGENT_UNSUPPORTED_ACTION: &str = "agent-unsupported-action";
/// Distinct keys quota out of range.
pub const AGENT_QUOTA_INVALID: &str = "agent-quota-invalid";
/// Enrollment code unknown, already used or expired (never says which).
pub const AGENT_ENROLL_CODE_INVALID: &str = "agent-enroll-code-invalid";
/// Too many enrollment attempts from this address.
pub const AGENT_ENROLL_RATE_LIMITED: &str = "agent-enroll-rate-limited";
/// Agent binary for the requested platform not shipped with this server.
pub const AGENT_BINARY_NOT_FOUND: &str = "agent-binary-not-found";
/// A per-pod compute pool (CoolProp, vision inference, runtime checks,
/// large uploads) is saturated; the client should retry shortly.
pub const SERVER_BUSY: &str = "server-busy";

// ── Rate limiting ────────────────────────────────────────────────────────

/// Too many requests from this client address on a protected route
/// (`Retry-After` header carries the wait in seconds).
pub const RATE_LIMITED: &str = "rate-limited";
/// Invalid, used or expired runner join token.
pub const RUNNER_JOIN_TOKEN_INVALID: &str = "runner-join-token-invalid";
/// Unknown or revoked runner token.
pub const RUNNER_UNAUTHORIZED: &str = "runner-unauthorized";
/// Runner or job absent from this org.
pub const RUNNER_NOT_FOUND: &str = "runner-not-found";
/// The runner does not hold the job any more.
pub const RUNNER_JOB_NOT_HELD: &str = "runner-job-not-held";
/// Station absent from this org (stations.md).
pub const STATION_NOT_FOUND: &str = "station-not-found";
/// Outpost or read absent from this org.
pub const OUTPOST_NOT_FOUND: &str = "outpost-not-found";
/// An outpost already holds this environment.
/// A read asked directly while it waits for an approval (it-operations.md D1345).
pub const OUTPOST_APPROVAL_REQUIRED: &str = "outpost-approval-required";
pub const OUTPOST_ENVIRONMENT_TAKEN: &str = "outpost-environment-taken";
/// The certificate and the policy name two environments.
pub const OUTPOST_ENVIRONMENT_MISMATCH: &str = "outpost-environment-mismatch";
/// Invalid, used or expired enrolment code.
pub const OUTPOST_CODE_INVALID: &str = "outpost-code-invalid";
/// Certificate signing request not readable.
pub const OUTPOST_CSR_INVALID: &str = "outpost-csr-invalid";
/// Unknown, revoked or expired client certificate.
pub const OUTPOST_UNAUTHORIZED: &str = "outpost-unauthorized";
/// Nobody chose the Table of a subscription yet.
pub const OUTPOST_SERIES_NO_TABLE: &str = "outpost-series-no-table";
/// The subscriptions with a Table add up to more series than an org follows.
pub const OUTPOST_SERIES_LIMIT: &str = "outpost-series-limit";
/// The policy of the outpost lets no detection rule run on this subscription.
pub const OUTPOST_DETECTIONS_CLOSED: &str = "outpost-detections-closed";

// ── Org controls (D125–D127, viz.md) ──────────────────────

/// Another control of the org already uses this key.
pub const CONTROL_KEY_TAKEN: &str = "control-key-taken";
/// Creation with a `key` another object of the kind already has in the org (D1350).
pub const OBJECT_KEY_TAKEN: &str = "object-key-taken";
/// Value refused by the control spec; `args.reason` = machine token of
/// `ControlValueError::code` (`out_of_range`, `off_step`…).
pub const CONTROL_VALUE_INVALID: &str = "control-value-invalid";
/// Two writes of one control closer than `CONTROL_WRITE_MIN_INTERVAL_MS`.
pub const CONTROL_RATE_LIMITED: &str = "control-rate-limited";
/// Delete refused: deployed flows listen to it; `args.flow` = their names.
pub const CONTROL_IN_USE: &str = "control-in-use";
/// Deploy refused: a `control-source` lists a control absent from the org;
/// `args.control` = its id.
pub const CONTROL_UNKNOWN: &str = "control-unknown";
/// Valkey not configured or unreachable: controls cannot be written.
pub const CONTROL_STORE_UNAVAILABLE: &str = "control-store-unavailable";

// ── Assistant (ai-assistant.md D143–D145) ──────────────────────────────

/// Assistant tool refused: the change touches deployed, running flows
/// (D143 flow edit, D144 coupled dashboard widget); `args.flow` = their
/// names. The user stops them in the flow editor, then asks again.
pub const AI_FLOW_RUNNING: &str = "ai-flow-running";
/// A reply is already being written in this conversation (one turn at a
/// time, D145).
pub const AI_CONVERSATION_BUSY: &str = "ai-conversation-busy";
/// Not one of the caller's assistant conversations in this org.
pub const AI_CONVERSATION_NOT_FOUND: &str = "ai-conversation-not-found";
/// The org's assistant retention may only be shorter than the platform
/// value; `args.max` = the platform value in days.
pub const AI_RETENTION_ABOVE_PLATFORM: &str = "ai-retention-above-platform";
/// The assistant is switched off on this server (`PNEX_AI_ENABLED=false`).
pub const AI_DISABLED: &str = "ai-disabled";
/// No default LLM provider in the org (D119: no platform fallback).
pub const AI_NOT_CONFIGURED: &str = "ai-not-configured";
/// The LLM provider refused the API key (401/403).
pub const AI_AUTH_REJECTED: &str = "ai-auth-rejected";
/// The LLM provider is rate-limiting (429).
pub const AI_RATE_LIMITED: &str = "ai-rate-limited";
/// The LLM provider answered an HTTP error; `args.status` = its status.
pub const AI_UPSTREAM: &str = "ai-upstream";
/// The LLM provider did not answer in time.
pub const AI_TIMEOUT: &str = "ai-timeout";
/// The LLM provider is unreachable (DNS, connection, TLS); `args.detail` =
/// the transport error (runtime diagnostic, verbatim).
pub const AI_NETWORK: &str = "ai-network";
/// The LLM provider's answer could not be decoded.
pub const AI_BAD_RESPONSE: &str = "ai-bad-response";
/// Internal failure while an assistant tool ran (details logged server
/// side, never shown: they may carry SQL or identifiers).
pub const AI_TOOL_INTERNAL: &str = "ai-tool-internal";
/// A write tool of a turn that read untrusted outside content (mail, web
/// page, document) was held, not run: the user confirms it in the chat
/// (SEC-71); `args.tool` = the held tool.
pub const AI_CONFIRM_REQUIRED: &str = "ai-confirm-required";
/// The held action to confirm is no longer the latest one of the
/// conversation (a later turn ran, or it was already confirmed).
pub const AI_CONFIRM_STALE: &str = "ai-confirm-stale";
/// A tool the model called is withdrawn from a conversation frozen at an instant (markets-research.md D902): it reads the present or writes. Args: `tool`, `at`.
pub const AI_FROZEN_TOOL: &str = "ai-frozen-tool";
/// A script of the MCP called an operation that does not exist or is not open to it (api.md D1528); `args.operation`.
pub const MCP_OPERATION_UNKNOWN: &str = "mcp-operation-unknown";
/// A limit stopped a script of the MCP; `args.limit` = `cpu`, `output`, `calls`, `time` or `memory`.
pub const MCP_SCRIPT_LIMIT: &str = "mcp-script-limit";
/// The script read content from outside the org, and nobody of the org can decide this write for it; `args.operation`.
pub const MCP_SCRIPT_TAINTED: &str = "mcp-script-tainted";
/// The sandbox of the scripts did not start on this server.
pub const MCP_SCRIPT_UNAVAILABLE: &str = "mcp-script-unavailable";
/// A script updates without the version it read; `args.operation`.
pub const MCP_VERSION_REQUIRED: &str = "mcp-version-required";
/// The assistant only plays saved navigation rules: a draft goes through a
/// proposal the user saves first (SEC-71).
pub const AI_SITE_RECIPE_SAVED_ONLY: &str = "ai-site-recipe-saved-only";
/// A one-time websocket ticket could not be issued (Valkey unreachable).
pub const WS_TICKET_UNAVAILABLE: &str = "ws-ticket-unavailable";
/// No device with this identifier in the org (`args.device_id`).
pub const DEVICE_NOT_FOUND: &str = "device-not-found";
/// The subscription tier allows no more devices of this type (`args.type`).
pub const DEVICE_QUOTA_REACHED: &str = "device-quota-reached";
/// Registering an identifier that is already active in the org.
pub const DEVICE_ALREADY_ACTIVE: &str = "device-already-active";
/// A soldered screen cannot be disabled (`args.name`).
pub const DEVICE_SCREEN_BUILTIN_LOCKED: &str = "device-screen-builtin-locked";
/// Screen kind not declared by the board or model (`args.kind`, `args.declared`).
pub const DEVICE_SCREEN_NOT_DECLARED: &str = "device-screen-not-declared";
/// Neither the board profile nor the model declares a screen.
pub const DEVICE_SCREEN_NONE_DECLARED: &str = "device-screen-none-declared";
/// OpenObserve not configured, failing or timed out for a telemetry read (503).
pub const TELEMETRY_UNAVAILABLE: &str = "telemetry-unavailable";
/// Too many series specs in one telemetry query (`args.max`).
pub const TELEMETRY_BATCH_TOO_LARGE: &str = "telemetry-batch-too-large";
/// Minimum interval between two builds of the org not reached.
pub const BUILD_INTERVAL_NOT_MET: &str = "build-interval-not-met";
/// The build job could not be queued.
pub const BUILD_SUBMIT_FAILED: &str = "build-submit-failed";
/// Function saved against a stale version.
pub const FUNCTION_VERSION_CONFLICT: &str = "function-version-conflict";

// ── Media ingest (media.md P2.13) ─────────────────────────────────

/// Media stream not found (or not in the org).
pub const MEDIA_STREAM_NOT_FOUND: &str = "media-stream-not-found";
/// Org already has the maximum number of media streams.
pub const MEDIA_STREAM_LIMIT: &str = "media-stream-limit";
/// Stream URL carries a credential; use the stream secret instead.
pub const MEDIA_URL_HAS_CREDENTIALS: &str = "media-url-has-credentials";
/// Stream refused or unreachable (no detail on purpose, D160).
pub const MEDIA_STREAM_UNREACHABLE: &str = "media-stream-unreachable";
/// Profile model is not a valid audio model.
pub const MEDIA_ASR_MODEL_INVALID: &str = "media-asr-model-invalid";
/// Capture carrier not available yet (worker/device: later lots).
pub const MEDIA_CAPTURE_UNSUPPORTED: &str = "media-capture-unsupported";
/// Deploy refused: a `media-source` lists a slug that is not a stream of
/// the org; `args.stream` = the slug.
pub const MEDIA_STREAM_UNKNOWN: &str = "media-stream-unknown";
/// Deploy refused: a `camera-source` reads a stream that is not a stream
/// of the org with a video track (D175); `args.stream` = the slug.
pub const CAMERA_STREAM_UNKNOWN: &str = "camera-stream-unknown";
/// ASR profile not found (or not in the org).
pub const ASR_PROFILE_NOT_FOUND: &str = "asr-profile-not-found";
/// An ASR profile of the org already has this name.
pub const ASR_PROFILE_NAME_TAKEN: &str = "asr-profile-name-taken";

/// Audio model not found (or not in the org).
pub const ASR_MODEL_NOT_FOUND: &str = "asr-model-not-found";
/// A model of the org already has this name.
pub const ASR_MODEL_NAME_TAKEN: &str = "asr-model-name-taken";
/// The ASR model is still used by profiles (`args.profiles`, comma-joined
/// names); `?force=true` deletes the model and those profiles.
pub const ASR_MODEL_IN_USE: &str = "asr-model-in-use";
/// The file is not a supported audio model.
pub const ASR_MODEL_UNSUPPORTED: &str = "asr-model-unsupported";
/// The model's runtime (e.g. whisper.cpp) is not compiled into this
/// server's `pnex-asr` build. Args: `family`.
pub const ASR_RUNTIME_UNAVAILABLE: &str = "asr-runtime-unavailable";
/// The audio dropped on a model test cannot be read.
pub const ASR_TEST_AUDIO_UNSUPPORTED: &str = "asr-test-audio-unsupported";
/// The model test could not transcribe (runtime missing or crashed).
pub const ASR_TEST_FAILED: &str = "asr-test-failed";
/// A voice profile attaches to a Person object only.
pub const VOICE_ID_NOT_PERSON: &str = "voice-id-not-person";
/// This person already has a voice profile.
pub const VOICE_ID_PROFILE_EXISTS: &str = "voice-id-profile-exists";
/// Voice profile not found.
pub const VOICE_ID_PROFILE_NOT_FOUND: &str = "voice-id-profile-not-found";
/// Voice sample not found.
pub const VOICE_ID_SAMPLE_NOT_FOUND: &str = "voice-id-sample-not-found";
/// No valid speaker embedding model in the organization.
pub const VOICE_ID_NO_MODEL: &str = "voice-id-no-model";
/// The audio file cannot be read.
pub const VOICE_ID_AUDIO_UNSUPPORTED: &str = "voice-id-audio-unsupported";
/// Not enough speech to build or test a profile.
pub const VOICE_ID_NOT_ENOUGH_SPEECH: &str = "voice-id-not-enough-speech";
/// No generated voice profile to compare with.
pub const VOICE_ID_NOT_READY: &str = "voice-id-not-ready";
/// The speaker embedding could not be computed.
pub const VOICE_ID_FAILED: &str = "voice-id-failed";
/// Transcription search failed on OpenObserve.
pub const MEDIA_TRANSCRIPTS_UNAVAILABLE: &str = "media-transcripts-unavailable";
/// An update without the `expected_revision` of the item it changes (D1569).
pub const ITEM_REVISION_REQUIRED: &str = "item-revision-required";
/// An update on a stale `expected_revision`: someone changed the item since.
pub const ITEM_VERSION_CONFLICT: &str = "item-version-conflict";
/// Taxonomy not found (or not in the org).
pub const TAXONOMY_NOT_FOUND: &str = "taxonomy-not-found";
/// A taxonomy of the org already has this name.
pub const TAXONOMY_NAME_TAKEN: &str = "taxonomy-name-taken";
/// New version written on a stale `expected_version`; `args.current` = the
/// current version.
pub const TAXONOMY_VERSION_CONFLICT: &str = "taxonomy-version-conflict";
/// Deploy refused: a `topic_classify` pins a taxonomy version that is not
/// one of the org; `args.version` = the pinned version.
pub const TAXONOMY_UNKNOWN: &str = "taxonomy-unknown";
/// Time range not found (or not in the org).
pub const TIME_RANGE_NOT_FOUND: &str = "time-range-not-found";
/// Import body over 1 MiB or over 5000 rows; `args.max_kib`, `args.max_rows`.
pub const TIME_RANGE_IMPORT_TOO_LARGE: &str = "time-range-import-too-large";
/// Import body is not a readable CSV (header with `label`) or iCalendar file.
pub const TIME_RANGE_IMPORT_INVALID: &str = "time-range-import-invalid";
/// Deploy refused: a `range_upsert` targets a stream that is not one of the
/// org (also the internal endpoint's answer for a foreign scope).
pub const TIME_RANGE_SCOPE_UNKNOWN: &str = "time-range-scope-unknown";
/// Trades import body over its size or row cap; `args.max_kib`, `args.max_rows`.
pub const ACCOUNT_TRADES_TOO_LARGE: &str = "account-trades-too-large";
/// Trades import is not the canonical CSV; `args.line` (0 = header), `args.column`.
pub const ACCOUNT_TRADES_CSV_INVALID: &str = "account-trades-csv-invalid";

// ── Ontology (ontology.md D176–D191) ─────────────────────────────────────

/// Object, type or link not found in the org ontology.
pub const ONTOLOGY_NOT_FOUND: &str = "ontology-not-found";
/// A type, link type or open link with this key already exists.
pub const ONTOLOGY_ALREADY_EXISTS: &str = "ontology-already-exists";
/// A pack's type or link type keys are the org's own (D1159); `args.keys`.
pub const ONTOLOGY_PACK_KEY_TAKEN: &str = "ontology-pack-key-taken";
/// Optimistic concurrency: written over a stale version; `args.current`.
pub const ONTOLOGY_VERSION_CONFLICT: &str = "ontology-version-conflict";
/// The type still has live objects, references or links.
pub const ONTOLOGY_TYPE_IN_USE: &str = "ontology-type-in-use";
/// A blocked type, property or link type takes nothing new (ontology-evolution.md D1447); args `kind`, `key`.
pub const ONTOLOGY_RETIRED: &str = "ontology-retired";
/// Only a draft or a blocked definition is deleted (D1447); args `kind`, `key`.
pub const ONTOLOGY_STILL_ACTIVE: &str = "ontology-still-active";
/// Rules, deployed flows, dashboards or applications name the object set (D1441); `args.names`.
pub const ONTOLOGY_SET_IN_USE: &str = "ontology-set-in-use";
/// Too many actions asked by one machine wait for a person; `args.cap`.
pub const ONTOLOGY_ASKS_FULL: &str = "ontology-asks-full";
/// The scenario is no longer open, or no longer submitted (D1448); `args.status`.
pub const ONTOLOGY_SCENARIO_CLOSED: &str = "ontology-scenario-closed";
/// The branch is no longer open, or no longer submitted (D1449); `args.status`.
pub const ONTOLOGY_BRANCH_CLOSED: &str = "ontology-branch-closed";
/// The branch holds its most changes (D1449); `args.cap`.
pub const ONTOLOGY_BRANCH_FULL: &str = "ontology-branch-full";
/// Changes of the branch changed on the main version too (D1449); `args.changes`, their ids.
pub const ONTOLOGY_BRANCH_CONFLICT: &str = "ontology-branch-conflict";
/// Changes of the branch still wait for their agreement (D1449); `args.changes`.
pub const ONTOLOGY_BRANCH_WAITING: &str = "ontology-branch-waiting";
/// The scenario plays over a branch not merged yet (D1449).
pub const ONTOLOGY_SCENARIO_BRANCH_OPEN: &str = "ontology-scenario-branch-open";
/// The scenario holds its most steps (D1448); `args.cap`.
pub const ONTOLOGY_SCENARIO_FULL: &str = "ontology-scenario-full";
/// An action of the scenario changed since it was played (D1448); `args.step`, from 1.
pub const ONTOLOGY_SCENARIO_STALE: &str = "ontology-scenario-stale";
/// Stored values would become wrong and no conversion says what becomes of them (D1437);
/// `args.properties`, `args.breaking`.
pub const ONTOLOGY_TYPE_BREAKING: &str = "ontology-type-breaking";
/// The change of a type has an effect: its plan is read first (ontology-evolution.md D1510).
pub const ONTOLOGY_TYPE_PLAN_REQUIRED: &str = "ontology-type-plan-required";
/// The plan read is not the plan of today.
pub const ONTOLOGY_TYPE_PLAN_STALE: &str = "ontology-type-plan-stale";
/// Only a person applies this change of a type.
pub const ONTOLOGY_TYPE_PERSON: &str = "ontology-type-person";
/// The org locked the type: no breaking change.
pub const ONTOLOGY_TYPE_LOCKED: &str = "ontology-type-locked";
/// The caller's role cannot write objects of this type (D188) or is a viewer.
pub const ONTOLOGY_WRITE_FORBIDDEN: &str = "ontology-write-forbidden";
/// System types and objects are edited from their own pages.
pub const ONTOLOGY_SYSTEM_READ_ONLY: &str = "ontology-system-read-only";
/// The link type does not connect objects of these types.
pub const ONTOLOGY_LINK_NOT_ALLOWED: &str = "ontology-link-not-allowed";
/// An open link already takes this place (one-to-one, or a series already bound).
pub const ONTOLOGY_LINK_CARDINALITY: &str = "ontology-link-cardinality";
/// Two objects would be both the same entity and different ones (ontology-identity.md D1403).
pub const ONTOLOGY_IDENTITY_CONFLICT: &str = "ontology-identity-conflict";
/// Only a person may say that these objects are one entity (D1405).
pub const ONTOLOGY_IDENTITY_PERSON: &str = "ontology-identity-person";
/// A claim is corroborated only with two pieces of distinct origins (cases.md K7).
pub const ONTOLOGY_CLAIM_UNSOURCED: &str = "ontology-claim-unsourced";
/// No deployed flow holds an `action-trigger` for this action (D183).
pub const ONTOLOGY_ACTION_NO_FLOW: &str = "ontology-action-no-flow";
/// Conditions of the action do not hold (D1438). `args.refused`: their messages by language;
/// `args.messages`: the English ones.
pub const ONTOLOGY_ACTION_REFUSED: &str = "ontology-action-refused";
/// The object or a link the action wrote changed since, or it was undone already (D1439).
pub const ONTOLOGY_ACTION_CHANGED_SINCE: &str = "ontology-action-changed-since";
/// A filter or an object set changed by someone who is not its author (D1440, D1441).
pub const ONTOLOGY_NOT_AUTHOR: &str = "ontology-not-author";
/// The action bus is unavailable: the action was not sent.
pub const ONTOLOGY_ACTION_UNAVAILABLE: &str = "ontology-action-unavailable";
/// The change journal (OpenObserve) of an object cannot be read (503).
pub const ONTOLOGY_CHANGES_UNAVAILABLE: &str = "ontology-changes-unavailable";
/// The feed cursor is behind what compaction removed: copy again from 0.
pub const CHANGES_CURSOR_EXPIRED: &str = "changes-cursor-expired";
/// No outbox consumer of this key in the org (ontology.md D1061).
pub const OUTBOX_CONSUMER_NOT_FOUND: &str = "outbox-consumer-not-found";
/// An outbox consumer of this key exists already.
pub const OUTBOX_CONSUMER_TAKEN: &str = "outbox-consumer-taken";
/// An outbox node names no consumer.
pub const OUTBOX_NODE_UNSET: &str = "outbox-node-unset";
/// The outside record changed since PneX last wrote or read it: nothing written
/// (ontology.md D1069).
pub const WRITE_BACK_CONFLICT: &str = "write-back-conflict";
/// The consumer's write mapping no longer covers this write.
pub const WRITE_BACK_UNMAPPED: &str = "write-back-unmapped";
/// The object was removed before its write-back was sent.
pub const WRITE_BACK_OBJECT_GONE: &str = "write-back-object-gone";
/// The server stopped during the call: whether the tool wrote is unknown.
pub const WRITE_BACK_OUTCOME_UNKNOWN: &str = "write-back-outcome-unknown";
/// The version call answered without a version where the mapping says.
pub const WRITE_BACK_NO_VERSION: &str = "write-back-no-version";
/// The object, or the linked object, has no identity in the outside system.
pub const WRITE_BACK_NO_EXTERNAL_ID: &str = "write-back-no-external-id";
/// A `:number` mark met an identity that is not a whole number.
pub const WRITE_BACK_NOT_A_NUMBER: &str = "write-back-not-a-number";
/// No application with this id in the org, or the caller is not one.
pub const APP_NOT_FOUND: &str = "app-not-found";
/// The application changed since it was read (`args.current`).
pub const APP_VERSION_CONFLICT: &str = "app-version-conflict";
/// A screen wrote outside what its application permits: a type out of its
/// scope, or an action not in its list (app-builder.md D511).
pub const APP_OUT_OF_SCOPE: &str = "app-out-of-scope";
/// No route of the API at this path (404, never the app's HTML page).
pub const API_ROUTE_NOT_FOUND: &str = "api-route-not-found";
/// An `action-trigger` names a type or action absent from the org schema;
/// `args.object_type`, `args.action`.
pub const ONTOLOGY_ACTION_UNKNOWN: &str = "ontology-action-unknown";
/// Two media versions compared by text (D311) when one is not a document\nwhose text can be read.
pub const MEDIA_DIFF_UNSUPPORTED: &str = "media-diff-unsupported";
/// A proof waits for a browser agent of the org to be online (D308).
pub const EXT_NO_AGENT: &str = "ext-no-agent";
/// A member's connections are not shared into their own personal org:
/// nobody receives them there (crm.md D999).
pub const CONNECTION_SHARE_PERSONAL_ORG: &str = "connection-share-personal-org";
/// The site refused the crawler (401, 403 or 429): the crawl stopped (D307).
pub const CRAWL_BLOCKED: &str = "crawl-blocked";
/// The site's robots.txt forbids the crawl (D307): nothing is read.
pub const CRAWL_ROBOTS_DISALLOWED: &str = "crawl-robots-disallowed";
/// A server crawl could not reach the site or read its robots.txt (D307).
pub const CRAWL_UNREACHABLE: &str = "crawl-unreachable";
/// A notify node reading its recipient from the message targets a channel\nthat is not SMTP with `dynamic_recipients` (D313); refused at deploy.
pub const NOTIFY_DYNAMIC_RECIPIENTS_OFF: &str = "notify-dynamic-recipients-off";
/// Only an org owner or admin lets an SMTP channel send to recipients taken\nfrom flow messages (D313).
pub const NOTIFY_DYNAMIC_RECIPIENTS_ADMIN: &str = "notify-dynamic-recipients-admin";
/// An ontology flow node names a type, key or link type absent from the org\nschema (D312), refused at deploy.
pub const ONTOLOGY_NODE_UNKNOWN: &str = "ontology-node-unknown";
pub const DATASET_UNCHANGED: &str = "dataset-unchanged";
pub const DATASET_RESERVED: &str = "dataset-reserved";
pub const DATASET_ERASURE_PENDING: &str = "dataset-erasure-pending";
/// A compaction of this Table is already running (D1116).
pub const DATASET_COMPACTION_OPEN: &str = "dataset-compaction-open";
/// The view has fewer than two small files in a row of appends: nothing to gather.
pub const DATASET_COMPACTION_NOT_NEEDED: &str = "dataset-compaction-not-needed";
/// The files a compaction covered changed before it could commit; nothing was replaced.
pub const DATASET_COMPACTION_CONFLICT: &str = "dataset-compaction-conflict";
/// The server is stopping: it starts no import run (try again).
pub const IMPORT_SERVER_STOPPING: &str = "import-server-stopping";
/// An import preview with row errors cannot be applied (D301).
pub const IMPORT_HAS_ERRORS: &str = "import-has-errors";
/// A scheduled run whose records lack columns of the mapping, or hold no\nrecord while the previous run had some: refused without writing (D303);\n`args.columns`.
pub const IMPORT_SCHEMA_CHANGED: &str = "import-schema-changed";
/// An import URL that cannot be fetched (refused address, network, HTTP error).
pub const IMPORT_SOURCE_UNREACHABLE: &str = "import-source-unreachable";
/// An import source over its caps: 200 MB decompressed, 50,000 records (D301).
pub const IMPORT_SOURCE_TOO_LARGE: &str = "import-source-too-large";
/// An import source that cannot be read in its format (D301).
pub const IMPORT_SOURCE_UNREADABLE: &str = "import-source-unreadable";
/// The source refuses undeclared clients and the pack setting holding the
/// contact to declare is empty.
pub const IMPORT_CONTACT_REQUIRED: &str = "import-contact-required";
/// The source takes a key and the org's vault does not hold it.
pub const IMPORT_KEY_REQUIRED: &str = "import-key-required";
/// No pipeline of the org has this id (D571).
pub const PIPELINE_NOT_FOUND: &str = "pipeline-not-found";
/// The object of a lineage does not exist in the org, or the caller may not read it (D1089).
pub const LINEAGE_NODE_NOT_FOUND: &str = "lineage-node-not-found";
/// A pipeline of the org already has this name.
pub const PIPELINE_NAME_TAKEN: &str = "pipeline-name-taken";
/// The pipeline changed since it was read (args `current`).
pub const PIPELINE_VERSION_CONFLICT: &str = "pipeline-version-conflict";
/// The document cannot run (`errors.violations`).
pub const PIPELINE_DOCUMENT_INVALID: &str = "pipeline-document-invalid";
/// A run of this pipeline is queued or running.
pub const PIPELINE_RUN_ACTIVE: &str = "pipeline-run-active";
pub const PIPELINE_RUN_NOT_FOUND: &str = "pipeline-run-not-found";
/// An input names no dataset of the org (args `dataset`).
pub const PIPELINE_INPUT_MISSING: &str = "pipeline-input-missing";
/// An input has no committed row yet (args `dataset`).
pub const PIPELINE_INPUT_EMPTY: &str = "pipeline-input-empty";
/// The engine refused the query (args `output`, verbatim `detail`).
pub const PIPELINE_SQL_INVALID: &str = "pipeline-sql-invalid";
/// The query needs more memory than a run has (args `output`).
pub const PIPELINE_MEMORY_EXCEEDED: &str = "pipeline-memory-exceeded";
/// The query outlasted its limit (args `output`, `secs`).
pub const PIPELINE_TIMEOUT: &str = "pipeline-timeout";
/// A run collected, unpacked or wrote more bytes than its org may (`args.max`).
pub const PIPELINE_BUDGET_EXCEEDED: &str = "pipeline-budget-exceeded";
/// The worker kept dying on this run.
pub const PIPELINE_WORKER_LOST: &str = "pipeline-worker-lost";
/// A continuous pipeline is started and stopped, never run (D1607).
pub const PIPELINE_CONTINUOUS: &str = "pipeline-continuous";
/// Only a continuous pipeline is started and stopped.
pub const PIPELINE_NOT_CONTINUOUS: &str = "pipeline-not-continuous";
/// The org has its maximum of continuous pipelines (args `max`).
pub const PIPELINE_STREAM_LIMIT: &str = "pipeline-stream-limit";
/// Rows left the stream before the pipeline read them (args `from`, `until`).
pub const PIPELINE_STREAM_LOST: &str = "pipeline-stream-lost";
/// A continuous pipeline stopped too many times in a row (args `reason`).
pub const PIPELINE_STREAM_BROKEN: &str = "pipeline-stream-broken";
/// A blocking check refused the result (args `output`, `check`, `column`, `value`,
/// `limit`): the previous version stays current (D576).
pub const PIPELINE_CHECK_FAILED: &str = "pipeline-check-failed";
/// A host the pipeline reads pushed back: runs wait (args `host`, `until`, D1080).
pub const PIPELINE_HOST_PAUSED: &str = "pipeline-host-paused";
/// A pipeline upstream is due or failed: this one waits (args `pipeline`, §3.9).
pub const PIPELINE_WAITING_UPSTREAM: &str = "pipeline-waiting-upstream";
/// The last run stopped beating, lost with its pod (D1077).
pub const PIPELINE_RUN_LOST: &str = "pipeline-run-lost";
/// The last run failed without a code of its own.
pub const PIPELINE_RUN_FAILED: &str = "pipeline-run-failed";
pub const BUILD_NOT_FOUND: &str = "build-not-found";
/// The dependencies form a loop (args `through`, D575).
pub const BUILD_CYCLE: &str = "build-cycle";
/// A mapping waits for an import the org no longer has (args `name`, `after`).
pub const BUILD_DEPENDENCY_MISSING: &str = "build-dependency-missing";
/// More steps than a build accepts (args `max`).
pub const BUILD_TOO_LONG: &str = "build-too-long";
/// Who set the schedule may no longer run it: nothing ran.
pub const BUILD_AUTHOR_FORBIDDEN: &str = "build-author-forbidden";
/// A step did not finish in time, usually because no worker takes the queue.
pub const BUILD_TIMEOUT: &str = "build-timeout";
pub const CONNECTOR_NOT_FOUND: &str = "connector-not-found";
/// Decisions of an external model (markets-research.md D894): `as_of` older
/// than two intervals; args `interval`.
pub const MARKET_DECISION_STALE: &str = "market-decision-stale";
/// Another decision of the same model, version, instrument, interval and `as_of`.
pub const MARKET_DECISION_CONFLICT: &str = "market-decision-conflict";
/// The org posted [`crate::markets::decisions::DAILY_MAX`] decisions today; args `max`.
pub const MARKET_DECISIONS_QUOTA: &str = "market-decisions-quota";
/// A bar read would open more files than allowed; args `max`.
pub const MARKET_BARS_TOO_MANY_FILES: &str = "market-bars-too-many-files";
/// A bar read would go through more data than allowed; args `max_bytes`.
pub const MARKET_BARS_TOO_LARGE: &str = "market-bars-too-large";
/// MT5 terminals (markets-research.md D847–D849).
pub const MT5_TERMINAL_NOT_FOUND: &str = "mt5-terminal-not-found";
/// A QR token unknown in the caller's org (parts-docs.md D962).
pub const QR_TAG_NOT_FOUND: &str = "qr-tag-not-found";
/// Only a blank QR tag can be linked (D963).
pub const QR_TAG_NOT_BLANK: &str = "qr-tag-not-blank";
pub const MT5_TERMINAL_NAME_TAKEN: &str = "mt5-terminal-name-taken";
pub const MT5_TERMINAL_VERSION_CONFLICT: &str = "mt5-terminal-version-conflict";
/// The org already has [`crate::mt5::TERMINALS_MAX`] terminals; args `max`.
pub const MT5_TERMINALS_LIMIT: &str = "mt5-terminals-limit";
/// The EA's token is unknown or was replaced by a newer EA.
pub const MT5_TOKEN_INVALID: &str = "mt5-token-invalid";
/// A call of the EA that is not of this API; args `token`.
pub const MT5_BODY_INVALID: &str = "mt5-body-invalid";
/// Too many calls of the terminal waiting; the EA sends again later.
pub const MT5_INBOX_FULL: &str = "mt5-inbox-full";
/// The public address PneX writes into a generated EA is not set.
pub const MT5_BASE_UNKNOWN: &str = "mt5-base-unknown";
pub const CONNECTOR_NAME_TAKEN: &str = "connector-name-taken";
/// The connector changed since it was read (args `current`).
pub const CONNECTOR_VERSION_CONFLICT: &str = "connector-version-conflict";
/// No connection could be made: wrong address, password or database.
pub const CONNECTOR_UNREACHABLE: &str = "connector-unreachable";
/// This address may not be reached, or only by a host on the platform admin's list.
pub const CONNECTOR_HOST_REFUSED: &str = "connector-host-refused";
/// The database refused the query (args `sqlstate`).
pub const CONNECTOR_QUERY_INVALID: &str = "connector-query-invalid";
/// The API refused the connector's credentials (401, 403, or the token endpoint).
pub const CONNECTOR_REST_DENIED: &str = "connector-rest-denied";
/// The API answered with an unexpected status.
pub const CONNECTOR_REST_STATUS: &str = "connector-rest-status";
/// The API answered 404: nothing at that address.
pub const CONNECTOR_REST_NOT_FOUND: &str = "connector-rest-not-found";
/// Not found, or no git server of protocol version 2 there.
pub const CONNECTOR_GIT_REPOSITORY: &str = "connector-git-repository";
/// A branch the repository does not have.
pub const CONNECTOR_GIT_BRANCH: &str = "connector-git-branch";
/// No tag of the repository matches the one asked.
pub const CONNECTOR_GIT_TAG: &str = "connector-git-tag";
/// The API answered something other than JSON.
pub const CONNECTOR_REST_NOT_JSON: &str = "connector-rest-not-json";
/// No array of records where the request says they are.
pub const CONNECTOR_REST_NO_RECORDS: &str = "connector-rest-no-records";
/// A next page pointed to another host.
pub const CONNECTOR_REST_HOST_CHANGED: &str = "connector-rest-host-changed";
/// More pages than the request allows.
pub const CONNECTOR_REST_PAGE_LIMIT: &str = "connector-rest-page-limit";
/// A read in slices met a cursor value lower than the one before: the source
/// does not give its rows in cursor order (args `cursor`, D1090).
pub const CONNECTOR_CURSOR_UNORDERED: &str = "connector-cursor-unordered";
/// A webhook call without a valid signature, or to no webhook: one answer for both.
pub const HOOK_SIGNATURE_INVALID: &str = "hook-signature-invalid";
/// A signed webhook call whose body is not JSON.
pub const HOOK_BODY_INVALID: &str = "hook-body-invalid";
/// None of the events of a webhook call has the fields its series read.
pub const HOOK_EVENTS_UNREADABLE: &str = "hook-events-unreadable";
/// The detection rules take too long on the events of one call.
pub const HOOK_RULES_SLOW: &str = "hook-rules-slow";
/// The webhook's inbox holds too many unread calls.
pub const HOOK_INBOX_FULL: &str = "hook-inbox-full";
/// A webhook connector without a secret yet.
pub const HOOK_SECRET_MISSING: &str = "hook-secret-missing";
/// Reading this data needs a clearance for each of its markings (`args.markings`).
pub const MARKING_REQUIRED: &str = "marking-required";
pub const MARKING_NOT_FOUND: &str = "marking-not-found";
pub const MARKING_KEY_TAKEN: &str = "marking-key-taken";
/// Another marking of the org has this name (case aside).
pub const MARKING_NAME_TAKEN: &str = "marking-name-taken";
/// A marking still carried by data cannot be deleted.
pub const MARKING_IN_USE: &str = "marking-in-use";
pub const CLEARANCE_NOT_FOUND: &str = "clearance-not-found";
/// The governance journal store does not answer.
pub const GOVERNANCE_JOURNAL_UNAVAILABLE: &str = "governance-journal-unavailable";
pub const AUDIT_UNAVAILABLE: &str = "audit-unavailable";
pub const DIRECTORY_GROUP_NOT_FOUND: &str = "directory-group-not-found";
pub const AUDIT_DESTINATION_NOT_FOUND: &str = "audit-destination-not-found";
pub const AUDIT_DESTINATION_TAKEN: &str = "audit-destination-taken";
/// The query cannot be prepared right now (storage or ontology).
pub const ANALYSIS_UNAVAILABLE: &str = "analysis-unavailable";
/// An object type holds more objects than a query reads (`args.type`, `args.max`).
pub const ANALYSIS_TOO_MANY_OBJECTS: &str = "analysis-too-many-objects";
/// A query of the same person is already queued or running.
pub const ANALYSIS_BUSY: &str = "analysis-busy";
/// No such query of the caller.
pub const ANALYSIS_NOT_FOUND: &str = "analysis-not-found";
/// No named query of that key in a pack the org installed (D948).
pub const NAMED_QUERY_NOT_FOUND: &str = "named-query-not-found";
/// No query of this id in the org nor in its packs.
pub const NAMED_REQUEST_NOT_FOUND: &str = "named-request-not-found";
pub const NAMED_REQUEST_NAME_TAKEN: &str = "named-request-name-taken";
/// The query changed since it was read (args `current`).
pub const NAMED_REQUEST_VERSION_CONFLICT: &str = "named-request-version-conflict";
/// The connector a query names is not in the org, or is of another kind (args
/// `connector`).
pub const NAMED_REQUEST_CONNECTOR_MISSING: &str = "named-request-connector-missing";
/// One page alone is past what a query gives (args `rows`, `bytes`).
pub const NAMED_REQUEST_PAGE_TOO_LARGE: &str = "named-request-page-too-large";
/// A try of a write on a database that has no transaction to undo (D1632).
pub const NAMED_REQUEST_NO_UNDO: &str = "named-request-no-undo";
/// A deployed flow plays it (args `flow`).
pub const NAMED_REQUEST_IN_USE: &str = "named-request-in-use";
/// No collection of this id in the org (D1290).
pub const NAMED_REQUEST_COLLECTION_NOT_FOUND: &str = "named-request-collection-not-found";
/// Another collection of the org has this name (D1290).
pub const NAMED_REQUEST_COLLECTION_NAME_TAKEN: &str = "named-request-collection-name-taken";
/// A collection still holds requests or serves a connector (D1290).
pub const NAMED_REQUEST_COLLECTION_NOT_EMPTY: &str = "named-request-collection-not-empty";
/// The query names a table or an object type that does not exist (`args.table`).
pub const ANALYSIS_TABLE_UNKNOWN: &str = "analysis-table-unknown";
/// The query is not one read-only statement the engine accepts (`args.reason`).
pub const ANALYSIS_SQL_INVALID: &str = "analysis-sql-invalid";
/// A step of a notebook cell the engine refused (args `reason`, `output`).
pub const NOTEBOOK_PLAN_INVALID: &str = "notebook-plan-invalid";
/// A notebook document breaks a rule (notebooks.md D1346): `violations` of `path`, `token`.
pub const NOTEBOOK_INVALID: &str = "notebook-invalid";
/// No notebook, or no cell, of this name in the org.
pub const NOTEBOOK_NOT_FOUND: &str = "notebook-not-found";
pub const NOTEBOOK_KEY_TAKEN: &str = "notebook-key-taken";
/// The notebook changed since it was read (args `expected`, `current`).
pub const NOTEBOOK_VERSION_CONFLICT: &str = "notebook-version-conflict";
/// The query ran longer than allowed.
pub const ANALYSIS_TIMEOUT: &str = "analysis-timeout";
/// The rows returned weigh more than allowed.
pub const ANALYSIS_RESULT_TOO_LARGE: &str = "analysis-result-too-large";
/// No such rule in the org.
pub const RULE_NOT_FOUND: &str = "rule-not-found";
/// A rule of the org already has this name.
pub const RULE_NAME_TAKEN: &str = "rule-name-taken";
/// The rule changed since it was read.
pub const RULE_VERSION_CONFLICT: &str = "rule-version-conflict";
pub const IMAGE_REGISTRY_NOT_FOUND: &str = "image-registry-not-found";
pub const IMAGE_REGISTRY_NAME_TAKEN: &str = "image-registry-name-taken";
/// The registry changed since it was read (args `current`).
pub const IMAGE_REGISTRY_VERSION_CONFLICT: &str = "image-registry-version-conflict";
/// No usable answer: wrong address, TLS setting, or a server that is not a registry.
pub const IMAGE_REGISTRY_UNREACHABLE: &str = "image-registry-unreachable";
/// This address may not be reached, or only by a host on the platform admin's list.
pub const IMAGE_REGISTRY_HOST_REFUSED: &str = "image-registry-host-refused";
/// The registry refused the login.
pub const IMAGE_REGISTRY_AUTH_FAILED: &str = "image-registry-auth-failed";
/// The login works but has no right on the repository.
pub const IMAGE_REGISTRY_ACCESS_DENIED: &str = "image-registry-access-denied";
/// An environment still names this registry.
pub const IMAGE_REGISTRY_IN_USE: &str = "image-registry-in-use";
pub const ENVIRONMENT_NOT_FOUND: &str = "environment-not-found";
pub const ENVIRONMENT_VERSION_NOT_FOUND: &str = "environment-version-not-found";
pub const ENVIRONMENT_NAME_TAKEN: &str = "environment-name-taken";
/// The environment changed since it was read (args `current`).
pub const ENVIRONMENT_VERSION_CONFLICT: &str = "environment-version-conflict";
/// The source holds what looks like a credential (args `at`).
pub const ENVIRONMENT_SECRET_IN_DOCKERFILE: &str = "environment-secret-in-dockerfile";
pub const ENVIRONMENT_BUILD_NOT_FOUND: &str = "environment-build-not-found";
/// This deployment has no builder image.
pub const ENVIRONMENT_BUILD_UNAVAILABLE: &str = "environment-build-unavailable";
/// The registry of the environment has no write secret.
pub const ENVIRONMENT_BUILD_NO_WRITE_SECRET: &str = "environment-build-no-write-secret";
/// A build of this environment is not finished.
pub const ENVIRONMENT_BUILD_RUNNING: &str = "environment-build-running";
/// Only a build that produced an image can be activated.
pub const ENVIRONMENT_BUILD_NOT_READY: &str = "environment-build-not-ready";
/// The journal did not take or give the SBOM.
pub const ENVIRONMENT_SBOM_UNAVAILABLE: &str = "environment-sbom-unavailable";
/// This build has no scan yet.
pub const ENVIRONMENT_SCAN_NOT_FOUND: &str = "environment-scan-not-found";
/// No run of the org has this id.
pub const AGENT_RUN_NOT_FOUND: &str = "agent-run-not-found";
/// The environment has no active build to run.
pub const AGENT_RUN_NO_ACTIVE_BUILD: &str = "agent-run-no-active-build";
/// The run has already ended.
pub const AGENT_RUN_ENDED: &str = "agent-run-ended";
/// Unknown run token, or the run is not running.
pub const AGENT_RUN_UNAUTHORIZED: &str = "agent-run-unauthorized";
/// No ready artifact of the org has this id (D729).
pub const AGENT_ARTIFACT_NOT_FOUND: &str = "agent-artifact-not-found";
/// The run declared no artifact of this name.
pub const AGENT_ARTIFACT_NOT_DECLARED: &str = "agent-artifact-not-declared";
/// This output of the run was already sent.
pub const AGENT_ARTIFACT_ALREADY_SENT: &str = "agent-artifact-already-sent";
/// The artifact is over its size limit: refused whole.
pub const AGENT_ARTIFACT_TOO_LARGE: &str = "agent-artifact-too-large";
/// The body of the artifact stopped before its end.
pub const AGENT_ARTIFACT_INTERRUPTED: &str = "agent-artifact-interrupted";
/// The store of artifacts cannot be reached.
pub const AGENT_ARTIFACT_STORAGE_UNAVAILABLE: &str = "agent-artifact-storage-unavailable";
/// A required output of the run was not left.
pub const AGENT_RUN_OUTPUT_MISSING: &str = "agent-run-output-missing";
/// No chain of the org has this id (D716).
pub const AGENT_CHAIN_NOT_FOUND: &str = "agent-chain-not-found";
/// The chain was closed: it takes no more runs.
pub const AGENT_CHAIN_CLOSED: &str = "agent-chain-closed";
/// The chain used its runs, rounds or model calls (args `reason`): a person takes over.
pub const AGENT_CHAIN_EXHAUSTED: &str = "agent-chain-exhausted";
/// A run of the chain is still running: one run at a time (D718, D766).
pub const AGENT_CHAIN_BUSY: &str = "agent-chain-busy";
/// Another active chain holds this subject (args `chain_id`, D718).
pub const AGENT_SUBJECT_TAKEN: &str = "agent-subject-taken";
/// No agent of the org has this id (D757).
pub const AGENT_NOT_FOUND: &str = "agent-not-found";
/// An agent of the org already has this name.
pub const AGENT_NAME_TAKEN: &str = "agent-name-taken";
/// The agent changed since it was read.
pub const AGENT_VERSION_CONFLICT: &str = "agent-version-conflict";
/// The tier of the org allows no more agents.
pub const AGENT_QUOTA: &str = "agent-quota";
/// The agent names no LLM provider of the org.
pub const AGENT_PROVIDER_NOT_FOUND: &str = "agent-provider-not-found";
/// No skill of the org has this id (D711).
pub const INSTRUCTION_NOT_FOUND: &str = "instruction-not-found";
/// The skill has no text with this number.
pub const INSTRUCTION_VERSION_NOT_FOUND: &str = "instruction-version-not-found";
/// A skill of the org already has this name.
pub const INSTRUCTION_NAME_TAKEN: &str = "instruction-name-taken";
/// The skill changed since it was read (args `current`).
pub const INSTRUCTION_VERSION_CONFLICT: &str = "instruction-version-conflict";
/// The text holds what looks like a credential: a skill never carries a secret (D396).
pub const INSTRUCTION_SECRET: &str = "instruction-secret";
/// A rejected version never activates (proposals.md D1139).
pub const INSTRUCTION_VERSION_REJECTED: &str = "instruction-version-rejected";
/// The active version changed since the draft was proposed (D1138); args `active`.
pub const INSTRUCTION_VERSION_STALE: &str = "instruction-version-stale";
/// A rule of a skill draft cites fewer revisions or authors than the skill asks (D1140).
pub const INSTRUCTION_EVIDENCE_SHORT: &str = "instruction-evidence-short";
/// The skill an `llm_text` node names has no active version yet (D1137).
/// The org reached its daily cap of model calls.
pub const AI_QUOTA_REACHED: &str = "ai-quota-reached";
pub const INSTRUCTION_NOT_ACTIVE: &str = "instruction-not-active";
/// A parameter of the prompt has no value (args `name`, ai-instructions.md D1173).
pub const INSTRUCTION_PARAM_MISSING: &str = "instruction-param-missing";
/// A parameter value does not fit its type, or no parameter has this name (args `name`).
pub const INSTRUCTION_PARAM_INVALID: &str = "instruction-param-invalid";
/// The image is over the scan threshold and the org refuses such images (D748).
pub const ENVIRONMENT_SCAN_REFUSED: &str = "environment-scan-refused";
/// The journal of builds cannot be read on this deployment (D759).
pub const ENVIRONMENT_BUILD_LOGS_UNAVAILABLE: &str = "environment-build-logs-unavailable";
/// The journal of runs cannot be read on this deployment (D719).
pub const AGENT_RUN_LOGS_UNAVAILABLE: &str = "agent-run-logs-unavailable";
/// The run has used all its LLM calls.
pub const AGENT_RUN_LLM_BUDGET: &str = "agent-run-llm-budget";
/// A branch output needs a forge PneX speaks: GitHub or GitLab (D388, D752).
pub const AGENT_RUN_FORGE_UNSUPPORTED: &str = "agent-run-forge-unsupported";
/// The egress rule refuses the forge's API.
pub const AGENT_RUN_FORGE_REFUSED: &str = "agent-run-forge-refused";
/// The forge did not open the merge request of the run's branch.
pub const AGENT_RUN_MERGE_REQUEST_FAILED: &str = "agent-run-merge-request-failed";
/// The daily LLM calls of agents of the org are used up.
pub const AGENT_GATEWAY_QUOTA: &str = "agent-gateway-quota";
/// The org has no LLM provider for agents.
pub const AGENT_GATEWAY_NOT_CONFIGURED: &str = "agent-gateway-not-configured";
/// An internal agent called the same tool with the same arguments again: the run ends
/// (`loop_guard`, D380).
pub const AGENT_LOOP_DETECTED: &str = "agent-loop-detected";
/// The tool of an accepted agent proposal refused to run (args `tool`): it stays open.
pub const PROPOSAL_TOOL_FAILED: &str = "proposal-tool-failed";
/// The provider of the org speaks the other protocol.
pub const AGENT_GATEWAY_PROTOCOL_MISMATCH: &str = "agent-gateway-protocol-mismatch";
/// The request body is not a JSON object.
pub const AGENT_GATEWAY_INVALID: &str = "agent-gateway-invalid";
/// The LLM provider could not be reached.
pub const AGENT_GATEWAY_UPSTREAM: &str = "agent-gateway-upstream";
/// No dataset of the org has this id (D569).
pub const DATASET_NOT_FOUND: &str = "dataset-not-found";
/// A dataset of the org already has this name.
pub const DATASET_NAME_TAKEN: &str = "dataset-name-taken";
/// Another load of this dataset is running.
pub const DATASET_TRANSACTION_OPEN: &str = "dataset-transaction-open";
/// A load lost its heartbeat before it could commit.
pub const DATASET_TRANSACTION_ABORTED: &str = "dataset-transaction-aborted";
/// The file is not a CSV the server can read (args `reason`, `line`...).
pub const DATASET_CSV_INVALID: &str = "dataset-csv-invalid";
/// The file sent is not a Parquet file a Table can hold (args `reason`, `column`).
pub const DATASET_PARQUET_INVALID: &str = "dataset-parquet-invalid";
/// An append whose columns are not those of the dataset (args `columns`).
pub const DATASET_SCHEMA_MISMATCH: &str = "dataset-schema-mismatch";
/// The org's dataset storage is full (args `max`).
pub const DATASET_QUOTA: &str = "dataset-quota";
/// The file is over the size a load accepts (args `max`).
pub const DATASET_SOURCE_TOO_LARGE: &str = "dataset-source-too-large";
/// The upload stopped before its end.
pub const DATASET_SOURCE_INTERRUPTED: &str = "dataset-source-interrupted";
/// The version asked for has left its retention.
pub const DATASET_VERSION_PURGED: &str = "dataset-version-purged";
/// The next rows of a `table_consumer` node left with their version (D1242).
pub const TABLE_CURSOR_PURGED: &str = "table-cursor-purged";
/// The runtime stopped too many times on the same page of a `table_consumer` node.
pub const TABLE_PAGE_STUCK: &str = "table-page-stuck";
/// The org has its maximum of deployed `table_consumer` nodes; args `{max}`.
pub const TABLE_CONSUMER_LIMIT: &str = "table-consumer-limit";
/// The object storage holding the datasets is not reachable.
pub const DATASET_STORAGE_UNAVAILABLE: &str = "dataset-storage-unavailable";
/// No such upload on this table.
pub const DATASET_UPLOAD_NOT_FOUND: &str = "dataset-upload-not-found";
/// The upload no longer takes parts.
pub const DATASET_UPLOAD_CLOSED: &str = "dataset-upload-closed";
/// A part over the limit (args `max`).
pub const DATASET_UPLOAD_PART_TOO_LARGE: &str = "dataset-upload-part-too-large";
/// Parts expected and not received (args `missing`, `count`).
pub const DATASET_UPLOAD_PARTS_MISSING: &str = "dataset-upload-parts-missing";
/// Too many uploads in progress in the org (args `max`).
pub const DATASET_UPLOAD_TOO_MANY: &str = "dataset-upload-too-many";
/// The node that calls is not in a deployed flow of the org.
pub const FLOW_NODE_NOT_DEPLOYED: &str = "flow-node-not-deployed";
/// No AI node of the deployed flow matches the call.
pub const FLOW_AI_NODE_ABSENT: &str = "flow-ai-node-absent";
/// The flows of the org made too many ontology calls in a minute.
pub const FLOW_ONTOLOGY_BUDGET: &str = "flow-ontology-budget";
/// The outpost no longer announces this read (its policy changed).
pub const OUTPOST_READ_UNKNOWN: &str = "outpost-read-unknown";
/// A value of the read does not fit what the outpost announces.
pub const OUTPOST_READ_PARAMS: &str = "outpost-read-params";
/// The outpost is not connected: nothing was read.
pub const OUTPOST_OFFLINE: &str = "outpost-offline";
/// Replaced by a newer upload, or left unfinished for a day.
pub const DATASET_UPLOAD_EXPIRED: &str = "dataset-upload-expired";
/// Its conversion was lost with its server, again and again.
pub const DATASET_UPLOAD_LOST: &str = "dataset-upload-lost";
/// No file to read: no extracted entry matches, or no earlier step staged
/// one (D319); `args.entry`.
pub const INGEST_ENTRY_MISSING: &str = "ingest-entry-missing";
/// An import run would close more than the allowed share of what the import
/// holds (D322); `args.closed`, `args.held`, `args.max_pct`.
pub const INGEST_SUSPICIOUS_CLOSURES: &str = "ingest-suspicious-closures";

// ── Site navigation rules (agents.md D323–D326) ───────────────────

/// A site recipe is not valid YAML or breaks a rule; `errors.violations`
/// No such media upload in this org.
pub const MEDIA_UPLOAD_NOT_FOUND: &str = "media-upload-not-found";
/// The media upload no longer takes parts.
pub const MEDIA_UPLOAD_CLOSED: &str = "media-upload-closed";
/// A media part over the limit (args `max`).
pub const MEDIA_UPLOAD_PART_TOO_LARGE: &str = "media-upload-part-too-large";
/// Media parts expected and not received (args `missing`, `count`).
pub const MEDIA_UPLOAD_PARTS_MISSING: &str = "media-upload-parts-missing";
/// Too many media uploads in progress in the org (args `max`).
pub const MEDIA_UPLOAD_TOO_MANY: &str = "media-upload-too-many";
/// A media upload left unfinished for a day.
pub const MEDIA_UPLOAD_EXPIRED: &str = "media-upload-expired";
/// Joining the parts failed again and again, or was lost with its server.
pub const MEDIA_UPLOAD_LOST: &str = "media-upload-lost";
/// The body of a part stopped before its end.
pub const MEDIA_UPLOAD_INTERRUPTED: &str = "media-upload-interrupted";
/// lists `{path, token}` (`steps.3` + `one_of`…).
pub const SITE_RECIPE_INVALID: &str = "site-recipe-invalid";
/// Site recipe not found (or not in the org).
pub const SITE_RECIPE_NOT_FOUND: &str = "site-recipe-not-found";
/// Site recipe run not found (or not in the org).
pub const SITE_RECIPE_RUN_NOT_FOUND: &str = "site-recipe-run-not-found";
/// A run is missing a value of the recipe's `params`; `args.param`.
pub const SITE_RECIPE_PARAM_MISSING: &str = "site-recipe-param-missing";
/// A rule for a browser agent, and the org has none paired (D782).
pub const SITE_RECIPE_NO_AGENT: &str = "site-recipe-no-agent";
/// Runs on browser agents of the org today reached (D782). Args: `max`.
pub const SITE_RECIPE_DAILY_CAP: &str = "site-recipe-daily-cap";
/// The rule needs a person's session: the assistant never plays it (D782).
pub const SITE_RECIPE_NEEDS_SESSION: &str = "site-recipe-needs-session";
/// A flow node could not have its rule played (server unreachable, no
/// object storage, run not journaled).
pub const SITE_RECIPE_UNAVAILABLE: &str = "site-recipe-unavailable";
/// Browser endpoint not found (or not in the org).
pub const BROWSER_ENDPOINT_NOT_FOUND: &str = "browser-endpoint-not-found";
/// A browser endpoint of the org already has this name.
pub const BROWSER_ENDPOINT_NAME_TAKEN: &str = "browser-endpoint-name-taken";
/// Mailbox not found (or not in the org, or not yours to manage).
pub const MAIL_MAILBOX_NOT_FOUND: &str = "mail-mailbox-not-found";
/// A mailbox of the org already has this name.
pub const MAIL_MAILBOX_NAME_TAKEN: &str = "mail-mailbox-name-taken";
/// A `mail_received` node names no mailbox.
pub const MAIL_NO_MAILBOX: &str = "mail-no-mailbox";
/// A `mail_received` node names a mailbox absent from the org; `args.mailbox`.
pub const MAIL_MAILBOX_UNKNOWN: &str = "mail-mailbox-unknown";
/// The deployer may not read this mailbox (mail.md D454); `args.mailbox`.
pub const MAIL_MAILBOX_FORBIDDEN: &str = "mail-mailbox-forbidden";
/// The mailbox has no password in the vault.
pub const MAIL_NO_PASSWORD: &str = "mail-no-password";
/// The mail server did not answer (network, DNS, egress policy); `args.host`.
pub const MAIL_UNREACHABLE: &str = "mail-unreachable";
/// The TLS handshake or the certificate check failed; `args.host`.
pub const MAIL_TLS_FAILED: &str = "mail-tls-failed";
/// The mail server refused the user name or the password.
pub const MAIL_AUTH_FAILED: &str = "mail-auth-failed";
/// A folder of the mailbox does not exist on the server; `args.folder`.
pub const MAIL_FOLDER_UNKNOWN: &str = "mail-folder-unknown";
/// The mail server answered something the client could not read.
pub const MAIL_PROTOCOL: &str = "mail-protocol";
/// More messages than allowed per hour arrived; the mailbox is paused (mail.md D457.4); `args.max`.
pub const MAIL_RATE_EXCEEDED: &str = "mail-rate-exceeded";
/// The message or its attachment is not stored (mail.md M5).
pub const MAIL_ATTACHMENT_NOT_FOUND: &str = "mail-attachment-not-found";
/// The mail server no longer holds the stored message (moved, deleted, or
/// the folder renumbered); nothing was saved.
pub const MAIL_MESSAGE_GONE: &str = "mail-message-gone";
/// The message or attachment exceeds what PneX fetches or stores; `args.max_bytes`.
pub const MAIL_TOO_LARGE: &str = "mail-too-large";
/// The mail carries no meeting invitation (mail.md D466).
pub const MAIL_INVITATION_NOT_FOUND: &str = "mail-invitation-not-found";
/// The mailbox has no SMTP server: it does not send (mail.md D518).
pub const MAIL_SEND_DISABLED: &str = "mail-send-disabled";
/// A flow or an agent may not answer an automatic message (mail.md D457.1).
pub const MAIL_REPLY_TO_AUTOMATIC: &str = "mail-reply-to-automatic";
/// A send triggered by a mail that was itself sent from a mail (mail.md D457.5).
pub const MAIL_SEND_CHAINED: &str = "mail-send-chained";
/// More sends than allowed (per hour, or to one correspondent per day); `args.max` (mail.md D457.4).
pub const MAIL_SEND_LIMIT: &str = "mail-send-limit";
/// The SMTP server refused the message; `args.host`.
pub const MAIL_SEND_REFUSED: &str = "mail-send-refused";
/// No such mail in the outbox, or not a draft any more (mail.md D519).
pub const MAIL_OUTBOX_NOT_FOUND: &str = "mail-outbox-not-found";
/// Web search provider not found (or not in the org).
pub const WEB_SEARCH_PROVIDER_NOT_FOUND: &str = "web-search-provider-not-found";
/// A web search provider of the org already has this name.
pub const WEB_SEARCH_PROVIDER_NAME_TAKEN: &str = "web-search-provider-name-taken";
/// A `web_search` node found no provider (named one missing, or no
/// default); `args.provider` when one was named.
pub const WEB_SEARCH_NO_PROVIDER: &str = "web-search-no-provider";
/// The provider refused or failed the query; `args.status` when it answered.
pub const WEB_SEARCH_UNAVAILABLE: &str = "web-search-unavailable";
/// The org passed its daily number of web searches; `args.cap`.
pub const WEB_SEARCH_QUOTA: &str = "web-search-quota";
/// The query is empty or longer than 400 characters.
pub const WEB_SEARCH_QUERY_INVALID: &str = "web-search-query-invalid";
/// The company register did not answer an `org_resolve` lookup.
pub const ORG_RESOLVE_UNAVAILABLE: &str = "org-resolve-unavailable";
/// The org passed its daily number of company lookups; `args.cap`.
pub const ORG_RESOLVE_QUOTA: &str = "org-resolve-quota";
/// The company name is empty or longer than 255 characters.
pub const ORG_RESOLVE_QUERY_INVALID: &str = "org-resolve-query-invalid";
/// A `web_visit` URL that is not a public http(s) address.
pub const WEB_VISIT_URL_INVALID: &str = "web-visit-url-invalid";
/// The candidate site did not answer, or not with a page.
pub const WEB_VISIT_UNREACHABLE: &str = "web-visit-unreachable";
/// The site's `robots.txt` forbids reading the page.
pub const WEB_VISIT_BLOCKED: &str = "web-visit-blocked";
/// The org passed its daily number of visits; `args.cap`.
pub const WEB_VISIT_QUOTA: &str = "web-visit-quota";
/// A `site_crawl` address that is not an http(s) site (partners.md D407).
pub const SITE_CRAWL_URL_INVALID: &str = "site-crawl-url-invalid";
/// The crawl the message describes is refused (too many rules, a rule too
/// long, a bad regular expression); `args.field`.
pub const SITE_CRAWL_INVALID: &str = "site-crawl-invalid";
/// `document_text`: the document has no text layer (a scan, an image) and
/// the organization has no OCR model (partners.md D416).
pub const DOCUMENT_TEXT_NO_TEXT: &str = "document-text-no-text";
/// `document_text`: the media is not a readable document (format, damage).
pub const DOCUMENT_TEXT_UNREADABLE: &str = "document-text-unreadable";
/// A proposal already decided the other way, or superseded (proposals.md D373).
pub const PROPOSAL_DECIDED: &str = "proposal-decided";
/// The person who filed a proposal tries to accept it (parts-docs.md PD1d).
pub const PROPOSAL_OWN: &str = "proposal-own";
/// The caller is not an approver of the proposal's current step, or approved it already
/// (proposals.md D1064).
pub const PROPOSAL_NOT_APPROVER: &str = "proposal-not-approver";
/// No transition declared by the type goes from the old value to the new one
/// (proposals.md D1062); `args.property`, `args.from` (empty at creation), `args.to`.
pub const ONTOLOGY_TRANSITION_REFUSED: &str = "ontology-transition-refused";
/// The declared transition needs a permission or a role the author lacks (D1062);
/// `args.property`, `args.to`.
pub const ONTOLOGY_TRANSITION_FORBIDDEN: &str = "ontology-transition-forbidden";
/// The declared transition is made by a person, an agent or a flow, and the author is
/// none of those it accepts (D1411); `args.property`, `args.to`, `args.by`.
pub const ONTOLOGY_TRANSITION_PERFORMER: &str = "ontology-transition-performer";
/// Making a property unique (D302) on a type whose objects already share\nvalues; `args.property`, `args.values` (first duplicates, comma-separated).
pub const ONTOLOGY_UNIQUE_DUPLICATES: &str = "ontology-unique-duplicates";
/// A person is attached to a case only once its processing basis is declared
/// (cases.md K38).
pub const CASE_LEGAL_BASIS_REQUIRED: &str = "case-legal-basis-required";
/// A link type marked `member_only` is written only by a member, from a
/// case that holds its source (markets-research.md D742): never by the
/// assistant, an import, a service, or outside a case.
pub const ONTOLOGY_LINK_MEMBER_ONLY: &str = "ontology-link-member-only";
/// A proposal already reviewed the other way: a rejected one is not retained,
/// a retained one is not rejected (cases.md K30).
pub const CASE_PROPOSAL_STALE: &str = "case-proposal-stale";
/// The read log of a case (OpenObserve) cannot be read (503).
pub const CASE_READS_UNAVAILABLE: &str = "case-reads-unavailable";
/// A track file whose times carry no offset needs the recording's time zone.
pub const TRACK_IMPORT_TIMEZONE_REQUIRED: &str = "track-import-timezone-required";
/// A track file without a single usable point.
pub const TRACK_IMPORT_EMPTY: &str = "track-import-empty";
/// Not a GPX document, or a CSV without time, latitude and longitude columns.
pub const TRACK_IMPORT_UNREADABLE: &str = "track-import-unreadable";

// ── Pages (pages.md #21) ─────────────────────────────────────────────────

/// Only the author edits a comment; the author or an admin deletes it.
pub const DOC_COMMENT_NOT_AUTHOR: &str = "doc-comment-not-author";

// ── Version review (ontology.md D1066) ───────────────────────────────────

/// The person who launched an AI write never approves it.
pub const VERSION_APPROVER_IS_LAUNCHER: &str = "version-approver-is-launcher";
/// An AI version not yet approved is not deployed, activated nor run.
pub const VERSION_NEEDS_REVIEW: &str = "version-needs-review";

// ── Vision Lab (vision.md D198–D200) ─────────────────────

pub const LAB_PROJECT_NOT_FOUND: &str = "lab-project-not-found";
pub const LAB_IMAGE_NOT_FOUND: &str = "lab-image-not-found";
pub const LAB_VERSION_NOT_FOUND: &str = "lab-version-not-found";
pub const LAB_CLASS_IN_USE: &str = "lab-class-in-use";
pub const LAB_ANNOTATIONS_CONFLICT: &str = "lab-annotations-conflict";
pub const LAB_BOX_INVALID: &str = "lab-box-invalid";
pub const LAB_BOXES_TOO_MANY: &str = "lab-boxes-too-many";
pub const LAB_NEGATIVE_WITH_BOXES: &str = "lab-negative-with-boxes";
pub const LAB_ASSET_NOT_IMAGE: &str = "lab-asset-not-image";
pub const LAB_DATASET_EMPTY: &str = "lab-dataset-empty";
pub const LAB_EXPORT_TOO_LARGE: &str = "lab-export-too-large";
/// Video import: not an MP4 / MOV with an H.264, H.265 or MJPEG track.
pub const LAB_VIDEO_UNSUPPORTED: &str = "lab-video-unsupported";
pub const LAB_VIDEO_TOO_LARGE: &str = "lab-video-too-large";
/// Video import: the confined decoder failed, stalled or is missing.
pub const LAB_VIDEO_DECODE_FAILED: &str = "lab-video-decode-failed";
/// Interpolation needs an annotated frame before and after in the source.
pub const LAB_INTERPOLATE_NO_KEYFRAMES: &str = "lab-interpolate-no-keyframes";
/// Training (D204): a run of the project is already queued or running.
pub const LAB_TRAIN_BUSY: &str = "lab-train-busy";
/// Training: the base model is not a YOLOX head this trainer can tune
/// (`args.detail` = verbatim diagnostic).
pub const LAB_TRAIN_BASE_INVALID: &str = "lab-train-base-invalid";
/// Training: no box in the training pictures of the version.
pub const LAB_TRAIN_NO_DATA: &str = "lab-train-no-data";
/// Training: the runner stopped (process restarted, pod gone).
pub const LAB_TRAIN_INTERRUPTED: &str = "lab-train-interrupted";
/// Training failed (`args.detail` = verbatim diagnostic).
pub const LAB_TRAIN_FAILED: &str = "lab-train-failed";
pub const LAB_RUN_NOT_FOUND: &str = "lab-run-not-found";
/// Propagation needs an annotated frame before this one in the source.
pub const LAB_PROPAGATE_NO_PREVIOUS: &str = "lab-propagate-no-previous";
/// The review queue of a project holds its maximum of pending pictures.
pub const LAB_REVIEW_FULL: &str = "lab-review-full";

// ── Body-level codes of the shared error shapes (D239) ───────────────────

/// One or more fields are invalid: `errors.fields = {"<field>": "<token>"}`.
pub const FIELD_INVALID_BODY: &str = "field-invalid";
/// The request could not be read (malformed JSON, unknown enum value, bad
/// query or path); `description` carries the parser message.
pub const REQUEST_INVALID: &str = "request-invalid";
/// Flow graph violations: `errors.violations = [...]`.
pub const FLOW_INVALID: &str = "flow-invalid";
/// A node of a retired kind (web-presence.md D359); args `{node, kind,
/// instead}`.
pub const FLOW_NODE_RETIRED: &str = "flow-node-retired";
/// A stored node that no longer reads (unknown kind or broken config), left
/// out of the graph shown; args `{node, kind}`.
pub const FLOW_NODE_UNREADABLE: &str = "flow-node-unreadable";
/// Dashboard layout violations.
pub const DASHBOARD_INVALID: &str = "dashboard-invalid";
/// A chart document breaks a rule (viz.md D1179): `violations` of `path`, `token`.
pub const CHART_INVALID: &str = "chart-invalid";
/// No chart of this id in the org nor in its packs.
pub const CHART_NOT_FOUND: &str = "chart-not-found";
pub const CHART_KEY_TAKEN: &str = "chart-key-taken";
/// The chart changed since it was read (args `expected`, `current`).
pub const CHART_VERSION_CONFLICT: &str = "chart-version-conflict";
/// Token of a violation: the document carries rows (D1181).
pub const CHART_INLINE_DATA: &str = "chart-inline-data";
/// Token of a violation: a URL or an image in an option (D1183).
pub const CHART_EXTERNAL_URL: &str = "chart-external-url";
/// Token of a violation: `rows` on a type that reads the dataset (D1185).
pub const CHART_ROWS_TYPE: &str = "chart-rows-type";
/// A detection rule breaks a rule (detection-rules.md D1460): `violations` of `path`,
/// `token`, and `message` from the Sigma reader.
pub const DETECTION_RULE_INVALID: &str = "detection-rule-invalid";
pub const DETECTION_RULE_NOT_FOUND: &str = "detection-rule-not-found";
pub const DETECTION_RULE_KEY_TAKEN: &str = "detection-rule-key-taken";
/// The rule changed since it was read (args `expected`, `current`).
pub const DETECTION_RULE_VERSION_CONFLICT: &str = "detection-rule-version-conflict";
/// The org holds as many detection rules as it may.
pub const DETECTION_RULE_LIMIT: &str = "detection-rule-limit";
/// The detection rules of the org take their processor: try again.
pub const DETECTION_RULES_BUSY: &str = "detection-rules-busy";
/// A machine's exception lacks its evidence: rejected findings, people or a test case
/// (args `found`, `people`, `cases`).
pub const DETECTION_EXCEPTION_UNPROVEN: &str = "detection-exception-unproven";
/// Other rules answer the filters than when the list was read.
pub const DETECTION_RULES_CHANGED: &str = "detection-rules-changed";
/// Dashboard widget violations.
pub const WIDGET_INVALID: &str = "widget-invalid";
/// Tour document violations.
pub const TOUR_INVALID: &str = "tour-invalid";
/// Annotation layer document violations.
pub const ANNOTATION_LAYER_INVALID: &str = "annotation-layer-invalid";
/// Fluid mixture violations.
pub const MIXTURE_INVALID: &str = "mixture-invalid";

// ── Browser agents (browser-agents.md D254–D269) ───────────────────

/// Browser agent not found (or not in the org).
pub const EXTENSION_AGENT_NOT_FOUND: &str = "extension-agent-not-found";
/// Browser agent mission not found (or not in the org).
pub const EXTENSION_MISSION_NOT_FOUND: &str = "extension-mission-not-found";
/// Mission changed meanwhile (stale `expected_version`); `args.current` = the
/// current version.
pub const EXTENSION_MISSION_VERSION_CONFLICT: &str = "extension-mission-version-conflict";
/// Pairing refused: malformed install key or bad signature (D266).
pub const EXTENSION_PAIR_REFUSED: &str = "extension-pair-refused";
/// This browser install is paired with another organisation: remove the
/// agent there first.
pub const EXTENSION_INSTALL_PAIRED_ELSEWHERE: &str = "extension-install-paired-elsewhere";
/// A browser agent is created by pairing from the extension, never from
/// the device wizard.
pub const EXTENSION_AGENT_PAIR_ONLY: &str = "extension-agent-pair-only";
/// Websocket ticket refused: unknown agent token, bad signature or clock
/// skew.
pub const EXTENSION_TICKET_REFUSED: &str = "extension-ticket-refused";
/// Websocket tickets unavailable (Valkey unreachable).
pub const EXTENSION_TICKET_UNAVAILABLE: &str = "extension-ticket-unavailable";
/// Video not in the registry of this mission, or already captured.
pub const EXTENSION_VIDEO_NOT_FOUND: &str = "extension-video-not-found";
/// Capture upload refused: unknown agent token, bad or reused signature,
/// body not matching its signature.
pub const EXTENSION_UPLOAD_REFUSED: &str = "extension-upload-refused";
/// The org holds as many browser agents (pairing) or missions (creation)
/// as allowed; args: `max`.
pub const EXTENSION_LIMIT_REACHED: &str = "extension-limit-reached";
/// This server ships no browser extension build (`PNEX_EXTENSION_DIST_DIR`).
pub const EXTENSION_DIST_NOT_FOUND: &str = "extension-dist-not-found";
/// Agent state: the selector matched nothing on the page.
pub const EXT_SELECTOR_NOT_FOUND: &str = "ext-selector-not-found";
/// Agent state: the value read is not a number.
pub const EXT_VALUE_NOT_NUMERIC: &str = "ext-value-not-numeric";
/// Agent state: the site asks to sign in (D258).
pub const EXT_LOGIN_REQUIRED: &str = "ext-login-required";
/// Agent state: the site shows a challenge (captcha); never bypassed (D258).
pub const EXT_CHALLENGE: &str = "ext-challenge";
/// Agent state: the site says the pace is too high (D258).
pub const EXT_RATE_LIMITED: &str = "ext-rate-limited";
/// Agent state: the agent's tab is hidden, the mission is paused (D269).
pub const EXT_TAB_HIDDEN: &str = "ext-tab-hidden";
/// Agent state: the video is protected (EME/DRM); never recorded (D260).
pub const EXT_DRM_PROTECTED: &str = "ext-drm-protected";
/// Agent state: the org's video registry is full, new posts are not kept.
pub const EXT_REGISTRY_FULL: &str = "ext-registry-full";
/// Agent state: the site is not allowed yet in the extension (optional host
/// permission, granted by a click in its options page).
pub const EXT_PERMISSION_MISSING: &str = "ext-permission-missing";
/// The address is not one person's profile page on a known social network
/// (search, relations, "people also viewed"…): never captured (D333).
pub const EXT_TARGET_NOT_PROFILE: &str = "ext-target-not-profile";
/// The org captured as many profiles of this network today as allowed
/// (D333); args: `max`.
pub const EXT_PROFILE_DAILY_CAP: &str = "ext-profile-daily-cap";
/// Not a company's employee list on LinkedIn (D779).
pub const EXT_TARGET_NOT_PEOPLE_PAGE: &str = "ext-target-not-people-page";
/// Daily employee list captures of the org reached (D779). Args: `max`.
pub const EXT_PEOPLE_DAILY_CAP: &str = "ext-people-daily-cap";
/// A `pipeline_ask` node asked as many rows today as its config allows (D999). Args: `max`.
pub const PIPELINE_ASK_DAILY_CAP: &str = "pipeline-ask-daily-cap";
/// A row asked by a flow names an object whose subject objected (D341, D999).
pub const PIPELINE_ASK_OPPOSED: &str = "pipeline-ask-opposed";
/// The asked pipeline is not shipped, its pack is not installed, or it has no asked axis (D999).
pub const PIPELINE_ASK_NOT_FOUND: &str = "pipeline-ask-not-found";
/// A row asked by a flow lacks the columns of the pipeline's asked axis (D999). Args: `columns`.
pub const PIPELINE_ASK_ROW_INVALID: &str = "pipeline-ask-row-invalid";
/// Connections of a contact (D976, D977): the caller is not connected to them.
pub const EXT_NOT_CONNECTED: &str = "ext-not-connected";
/// The person has no LinkedIn profile address to explore.
pub const EXT_PERSON_WITHOUT_PROFILE: &str = "ext-person-without-profile";
/// Daily explorations of connections reached (args: `max`).
pub const EXT_CONNECTIONS_DAILY_CAP: &str = "ext-connections-daily-cap";
/// The contact's connections list is not offered (hidden by them).
pub const EXT_CONNECTIONS_HIDDEN: &str = "ext-connections-hidden";
/// The person objected to prospecting: no capture, no re-creation (D341).
pub const PROSPECTING_OPPOSED: &str = "prospecting-opposed";
/// The object was erased: a shell, never edited nor linked again (D446).
pub const ONTOLOGY_ERASED: &str = "ontology-erased";
/// An aggregate ran past its time cap (viz.md D586).
pub const ONTOLOGY_AGGREGATE_TIMEOUT: &str = "ontology-aggregate-timeout";
/// A path search stopped at its cap before finding a path: "no path" would
/// be a guess (ontology-graph-storage.md D589).
pub const ONTOLOGY_PATH_INCOMPLETE: &str = "ontology-path-incomplete";
/// Another live object or open link of the org already holds this external
/// identity (ontology-identity.md D369).
pub const ONTOLOGY_EXTERNAL_ID_TAKEN: &str = "ontology-external-id-taken";
/// The stored external version is not the one the caller read (D369).
pub const ONTOLOGY_EXTERNAL_VERSION_CONFLICT: &str = "ontology-external-version-conflict";

/// No deployed flow of the organization takes this route and method (business-automation.md D1417).
pub const FLOW_API_NOT_FOUND: &str = "flow-api-not-found";
/// A sync call found no answer in time: the run is cancelled (D1423).
pub const FLOW_API_TIMEOUT: &str = "flow-api-timeout";
/// The run of a call ended without an answer.
pub const FLOW_API_FAILED: &str = "flow-api-failed";
/// An exposed flow holds a node that does not act with the caller's rights (D1422).
pub const FLOW_API_NODE_NOT_ALLOWED: &str = "flow-api-node-not-allowed";
/// Another deployed flow of the organization takes this route and method.
pub const FLOW_API_ROUTE_TAKEN: &str = "flow-api-route-taken";
/// A node of an exposed flow acted outside a live run.
pub const FLOW_API_OUTSIDE_RUN: &str = "flow-api-outside-run";
/// `run_as` names a service account the organization does not have (D1422).
pub const FLOW_API_RUN_AS_UNKNOWN: &str = "flow-api-run-as-unknown";
/// The service account of `run_as` already serves another exposure (D1422, Q-BA9).
pub const FLOW_API_RUN_AS_TAKEN: &str = "flow-api-run-as-taken";

// ── Registered codes ─────────────────────────────────────────────────────

/// All registered codes. A code not listed here falls back to the verbatim
/// `description`/`message` on the frontend (never panics).
pub const ALL: &[&str] = &[
    FLOW_API_NOT_FOUND,
    FLOW_API_TIMEOUT,
    FLOW_API_FAILED,
    FLOW_API_NODE_NOT_ALLOWED,
    FLOW_API_ROUTE_TAKEN,
    FLOW_API_OUTSIDE_RUN,
    FLOW_API_RUN_AS_UNKNOWN,
    FLOW_API_RUN_AS_TAKEN,
    RUNNER_JOIN_TOKEN_INVALID,
    RUNNER_UNAUTHORIZED,
    RUNNER_NOT_FOUND,
    RUNNER_JOB_NOT_HELD,
    STATION_NOT_FOUND,
    OUTPOST_NOT_FOUND,
    OUTPOST_APPROVAL_REQUIRED,
    OUTPOST_ENVIRONMENT_TAKEN,
    OUTPOST_ENVIRONMENT_MISMATCH,
    OUTPOST_CODE_INVALID,
    OUTPOST_CSR_INVALID,
    OUTPOST_UNAUTHORIZED,
    OUTPOST_SERIES_NO_TABLE,
    OUTPOST_SERIES_LIMIT,
    OUTPOST_DETECTIONS_CLOSED,
    FIELD_INVALID_BODY,
    REQUEST_INVALID,
    FLOW_INVALID,
    FLOW_NODE_RETIRED,
    FLOW_NODE_UNREADABLE,
    DASHBOARD_INVALID,
    CHART_INVALID,
    CHART_NOT_FOUND,
    CHART_KEY_TAKEN,
    CHART_VERSION_CONFLICT,
    CHART_INLINE_DATA,
    CHART_EXTERNAL_URL,
    CHART_ROWS_TYPE,
    DETECTION_RULE_INVALID,
    DETECTION_RULE_NOT_FOUND,
    DETECTION_RULE_KEY_TAKEN,
    DETECTION_RULE_VERSION_CONFLICT,
    DETECTION_RULE_LIMIT,
    DETECTION_EXCEPTION_UNPROVEN,
    DETECTION_RULES_BUSY,
    DETECTION_RULES_CHANGED,
    WIDGET_INVALID,
    TOUR_INVALID,
    ANNOTATION_LAYER_INVALID,
    MIXTURE_INVALID,
    ONTOLOGY_NOT_FOUND,
    ONTOLOGY_ALREADY_EXISTS,
    ONTOLOGY_PACK_KEY_TAKEN,
    ONTOLOGY_VERSION_CONFLICT,
    ONTOLOGY_TYPE_IN_USE,
    ONTOLOGY_RETIRED,
    ONTOLOGY_STILL_ACTIVE,
    ONTOLOGY_SET_IN_USE,
    ONTOLOGY_ASKS_FULL,
    ONTOLOGY_SCENARIO_CLOSED,
    ONTOLOGY_BRANCH_CLOSED,
    ONTOLOGY_BRANCH_FULL,
    ONTOLOGY_BRANCH_CONFLICT,
    ONTOLOGY_BRANCH_WAITING,
    ONTOLOGY_SCENARIO_BRANCH_OPEN,
    ONTOLOGY_SCENARIO_FULL,
    ONTOLOGY_SCENARIO_STALE,
    ONTOLOGY_TYPE_BREAKING,
    ONTOLOGY_TYPE_PLAN_REQUIRED,
    ONTOLOGY_TYPE_PLAN_STALE,
    ONTOLOGY_TYPE_PERSON,
    ONTOLOGY_TYPE_LOCKED,
    ONTOLOGY_WRITE_FORBIDDEN,
    ONTOLOGY_SYSTEM_READ_ONLY,
    ONTOLOGY_LINK_NOT_ALLOWED,
    ONTOLOGY_LINK_CARDINALITY,
    ONTOLOGY_IDENTITY_CONFLICT,
    ONTOLOGY_IDENTITY_PERSON,
    ONTOLOGY_CLAIM_UNSOURCED,
    ONTOLOGY_ACTION_NO_FLOW,
    ONTOLOGY_ACTION_REFUSED,
    ONTOLOGY_ACTION_CHANGED_SINCE,
    ONTOLOGY_NOT_AUTHOR,
    ONTOLOGY_ACTION_UNAVAILABLE,
    ONTOLOGY_CHANGES_UNAVAILABLE,
    CHANGES_CURSOR_EXPIRED,
    OUTBOX_CONSUMER_NOT_FOUND,
    OUTBOX_CONSUMER_TAKEN,
    OUTBOX_NODE_UNSET,
    WRITE_BACK_CONFLICT,
    WRITE_BACK_UNMAPPED,
    WRITE_BACK_OBJECT_GONE,
    WRITE_BACK_OUTCOME_UNKNOWN,
    WRITE_BACK_NO_VERSION,
    WRITE_BACK_NO_EXTERNAL_ID,
    WRITE_BACK_NOT_A_NUMBER,
    APP_NOT_FOUND,
    APP_VERSION_CONFLICT,
    APP_OUT_OF_SCOPE,
    API_ROUTE_NOT_FOUND,
    ONTOLOGY_ACTION_UNKNOWN,
    MEDIA_DIFF_UNSUPPORTED,
    EXT_NO_AGENT,
    EXT_TARGET_NOT_PROFILE,
    EXT_PROFILE_DAILY_CAP,
    EXT_TARGET_NOT_PEOPLE_PAGE,
    EXT_PEOPLE_DAILY_CAP,
    PIPELINE_ASK_DAILY_CAP,
    PIPELINE_ASK_OPPOSED,
    PIPELINE_ASK_NOT_FOUND,
    PIPELINE_ASK_ROW_INVALID,
    EXT_NOT_CONNECTED,
    EXT_PERSON_WITHOUT_PROFILE,
    EXT_CONNECTIONS_DAILY_CAP,
    EXT_CONNECTIONS_HIDDEN,
    PROSPECTING_OPPOSED,
    ONTOLOGY_ERASED,
    ONTOLOGY_AGGREGATE_TIMEOUT,
    ONTOLOGY_PATH_INCOMPLETE,
    ONTOLOGY_EXTERNAL_ID_TAKEN,
    ONTOLOGY_EXTERNAL_VERSION_CONFLICT,
    CRAWL_BLOCKED,
    CRAWL_ROBOTS_DISALLOWED,
    CRAWL_UNREACHABLE,
    NOTIFY_DYNAMIC_RECIPIENTS_OFF,
    NOTIFY_DYNAMIC_RECIPIENTS_ADMIN,
    ONTOLOGY_NODE_UNKNOWN,
    DATASET_UNCHANGED,
    DATASET_RESERVED,
    DATASET_ERASURE_PENDING,
    DATASET_COMPACTION_OPEN,
    DATASET_COMPACTION_NOT_NEEDED,
    DATASET_COMPACTION_CONFLICT,
    IMPORT_SERVER_STOPPING,
    IMPORT_HAS_ERRORS,
    IMPORT_SCHEMA_CHANGED,
    IMPORT_SOURCE_UNREACHABLE,
    IMPORT_SOURCE_TOO_LARGE,
    IMPORT_SOURCE_UNREADABLE,
    IMPORT_CONTACT_REQUIRED,
    IMPORT_KEY_REQUIRED,
    PIPELINE_NOT_FOUND,
    LINEAGE_NODE_NOT_FOUND,
    PIPELINE_NAME_TAKEN,
    PIPELINE_VERSION_CONFLICT,
    PIPELINE_DOCUMENT_INVALID,
    PIPELINE_RUN_ACTIVE,
    PIPELINE_RUN_NOT_FOUND,
    PIPELINE_INPUT_MISSING,
    PIPELINE_INPUT_EMPTY,
    PIPELINE_SQL_INVALID,
    PIPELINE_MEMORY_EXCEEDED,
    PIPELINE_TIMEOUT,
    PIPELINE_BUDGET_EXCEEDED,
    PIPELINE_WORKER_LOST,
    PIPELINE_CONTINUOUS,
    PIPELINE_NOT_CONTINUOUS,
    PIPELINE_STREAM_LIMIT,
    PIPELINE_STREAM_LOST,
    PIPELINE_STREAM_BROKEN,
    PIPELINE_CHECK_FAILED,
    PIPELINE_HOST_PAUSED,
    PIPELINE_WAITING_UPSTREAM,
    PIPELINE_RUN_LOST,
    PIPELINE_RUN_FAILED,
    BUILD_NOT_FOUND,
    CONNECTOR_NOT_FOUND,
    MARKET_DECISION_STALE,
    MARKET_DECISION_CONFLICT,
    MARKET_DECISIONS_QUOTA,
    MARKET_BARS_TOO_MANY_FILES,
    MARKET_BARS_TOO_LARGE,
    MT5_TERMINAL_NOT_FOUND,
    QR_TAG_NOT_FOUND,
    QR_TAG_NOT_BLANK,
    MT5_TERMINAL_NAME_TAKEN,
    MT5_TERMINAL_VERSION_CONFLICT,
    MT5_TERMINALS_LIMIT,
    MT5_TOKEN_INVALID,
    MT5_BODY_INVALID,
    MT5_INBOX_FULL,
    MT5_BASE_UNKNOWN,
    CONNECTOR_NAME_TAKEN,
    CONNECTOR_VERSION_CONFLICT,
    CONNECTOR_UNREACHABLE,
    CONNECTOR_HOST_REFUSED,
    CONNECTOR_QUERY_INVALID,
    CONNECTOR_REST_DENIED,
    CONNECTOR_REST_STATUS,
    CONNECTOR_REST_NOT_FOUND,
    CONNECTOR_GIT_REPOSITORY,
    CONNECTOR_GIT_BRANCH,
    CONNECTOR_GIT_TAG,
    CONNECTOR_REST_NOT_JSON,
    CONNECTOR_REST_NO_RECORDS,
    CONNECTOR_REST_HOST_CHANGED,
    CONNECTOR_REST_PAGE_LIMIT,
    CONNECTOR_CURSOR_UNORDERED,
    HOOK_SIGNATURE_INVALID,
    HOOK_BODY_INVALID,
    HOOK_EVENTS_UNREADABLE,
    HOOK_RULES_SLOW,
    HOOK_INBOX_FULL,
    HOOK_SECRET_MISSING,
    MARKING_REQUIRED,
    MARKING_NOT_FOUND,
    MARKING_KEY_TAKEN,
    MARKING_NAME_TAKEN,
    MARKING_IN_USE,
    CLEARANCE_NOT_FOUND,
    GOVERNANCE_JOURNAL_UNAVAILABLE,
    AUDIT_UNAVAILABLE,
    DIRECTORY_GROUP_NOT_FOUND,
    AUDIT_DESTINATION_NOT_FOUND,
    AUDIT_DESTINATION_TAKEN,
    ANALYSIS_UNAVAILABLE,
    ANALYSIS_TOO_MANY_OBJECTS,
    ANALYSIS_BUSY,
    ANALYSIS_NOT_FOUND,
    NAMED_QUERY_NOT_FOUND,
    NAMED_REQUEST_NOT_FOUND,
    NAMED_REQUEST_NAME_TAKEN,
    NAMED_REQUEST_VERSION_CONFLICT,
    NAMED_REQUEST_CONNECTOR_MISSING,
    NAMED_REQUEST_PAGE_TOO_LARGE,
    NAMED_REQUEST_NO_UNDO,
    NAMED_REQUEST_IN_USE,
    NAMED_REQUEST_COLLECTION_NOT_FOUND,
    NAMED_REQUEST_COLLECTION_NAME_TAKEN,
    NAMED_REQUEST_COLLECTION_NOT_EMPTY,
    ANALYSIS_TABLE_UNKNOWN,
    ANALYSIS_SQL_INVALID,
    NOTEBOOK_PLAN_INVALID,
    NOTEBOOK_INVALID,
    NOTEBOOK_NOT_FOUND,
    NOTEBOOK_KEY_TAKEN,
    NOTEBOOK_VERSION_CONFLICT,
    ANALYSIS_TIMEOUT,
    ANALYSIS_RESULT_TOO_LARGE,
    RULE_NOT_FOUND,
    RULE_NAME_TAKEN,
    RULE_VERSION_CONFLICT,
    IMAGE_REGISTRY_NOT_FOUND,
    IMAGE_REGISTRY_NAME_TAKEN,
    IMAGE_REGISTRY_VERSION_CONFLICT,
    IMAGE_REGISTRY_UNREACHABLE,
    IMAGE_REGISTRY_HOST_REFUSED,
    IMAGE_REGISTRY_AUTH_FAILED,
    IMAGE_REGISTRY_ACCESS_DENIED,
    IMAGE_REGISTRY_IN_USE,
    ENVIRONMENT_NOT_FOUND,
    ENVIRONMENT_VERSION_NOT_FOUND,
    ENVIRONMENT_NAME_TAKEN,
    ENVIRONMENT_VERSION_CONFLICT,
    ENVIRONMENT_SECRET_IN_DOCKERFILE,
    ENVIRONMENT_BUILD_NOT_FOUND,
    ENVIRONMENT_BUILD_UNAVAILABLE,
    ENVIRONMENT_BUILD_NO_WRITE_SECRET,
    ENVIRONMENT_BUILD_RUNNING,
    ENVIRONMENT_SCAN_NOT_FOUND,
    ENVIRONMENT_SBOM_UNAVAILABLE,
    ENVIRONMENT_BUILD_NOT_READY,
    AGENT_RUN_NOT_FOUND,
    AGENT_RUN_NO_ACTIVE_BUILD,
    AGENT_RUN_ENDED,
    AGENT_RUN_UNAUTHORIZED,
    AGENT_RUN_LLM_BUDGET,
    AGENT_RUN_FORGE_UNSUPPORTED,
    AGENT_RUN_FORGE_REFUSED,
    AGENT_RUN_MERGE_REQUEST_FAILED,
    AGENT_RUN_LOGS_UNAVAILABLE,
    ENVIRONMENT_BUILD_LOGS_UNAVAILABLE,
    ENVIRONMENT_SCAN_REFUSED,
    AGENT_NOT_FOUND,
    AGENT_NAME_TAKEN,
    AGENT_VERSION_CONFLICT,
    AGENT_QUOTA,
    AGENT_PROVIDER_NOT_FOUND,
    INSTRUCTION_NOT_FOUND,
    INSTRUCTION_VERSION_NOT_FOUND,
    INSTRUCTION_NAME_TAKEN,
    INSTRUCTION_VERSION_CONFLICT,
    INSTRUCTION_SECRET,
    INSTRUCTION_VERSION_REJECTED,
    INSTRUCTION_VERSION_STALE,
    INSTRUCTION_EVIDENCE_SHORT,
    AI_QUOTA_REACHED,
    INSTRUCTION_NOT_ACTIVE,
    INSTRUCTION_PARAM_MISSING,
    INSTRUCTION_PARAM_INVALID,
    AGENT_ARTIFACT_NOT_FOUND,
    AGENT_ARTIFACT_NOT_DECLARED,
    AGENT_ARTIFACT_ALREADY_SENT,
    AGENT_ARTIFACT_TOO_LARGE,
    AGENT_ARTIFACT_INTERRUPTED,
    AGENT_ARTIFACT_STORAGE_UNAVAILABLE,
    AGENT_RUN_OUTPUT_MISSING,
    AGENT_CHAIN_NOT_FOUND,
    AGENT_CHAIN_CLOSED,
    AGENT_CHAIN_EXHAUSTED,
    AGENT_CHAIN_BUSY,
    AGENT_SUBJECT_TAKEN,
    AGENT_GATEWAY_QUOTA,
    AGENT_GATEWAY_NOT_CONFIGURED,
    AGENT_LOOP_DETECTED,
    PROPOSAL_TOOL_FAILED,
    AGENT_GATEWAY_PROTOCOL_MISMATCH,
    AGENT_GATEWAY_INVALID,
    AGENT_GATEWAY_UPSTREAM,
    BUILD_CYCLE,
    BUILD_DEPENDENCY_MISSING,
    BUILD_TOO_LONG,
    BUILD_AUTHOR_FORBIDDEN,
    BUILD_TIMEOUT,
    DATASET_NOT_FOUND,
    DATASET_UPLOAD_NOT_FOUND,
    DATASET_UPLOAD_CLOSED,
    DATASET_UPLOAD_PART_TOO_LARGE,
    DATASET_UPLOAD_PARTS_MISSING,
    DATASET_UPLOAD_TOO_MANY,
    FLOW_NODE_NOT_DEPLOYED,
    FLOW_AI_NODE_ABSENT,
    FLOW_ONTOLOGY_BUDGET,
    OUTPOST_READ_UNKNOWN,
    OUTPOST_READ_PARAMS,
    OUTPOST_OFFLINE,
    DATASET_UPLOAD_EXPIRED,
    DATASET_UPLOAD_LOST,
    DATASET_NAME_TAKEN,
    DATASET_TRANSACTION_OPEN,
    DATASET_TRANSACTION_ABORTED,
    DATASET_CSV_INVALID,
    DATASET_PARQUET_INVALID,
    DATASET_SCHEMA_MISMATCH,
    DATASET_QUOTA,
    DATASET_SOURCE_TOO_LARGE,
    DATASET_SOURCE_INTERRUPTED,
    DATASET_VERSION_PURGED,
    TABLE_CURSOR_PURGED,
    TABLE_PAGE_STUCK,
    TABLE_CONSUMER_LIMIT,
    DATASET_STORAGE_UNAVAILABLE,
    INGEST_ENTRY_MISSING,
    INGEST_SUSPICIOUS_CLOSURES,
    SITE_RECIPE_INVALID,
    SITE_RECIPE_NOT_FOUND,
    SITE_RECIPE_RUN_NOT_FOUND,
    SITE_RECIPE_PARAM_MISSING,
    SITE_RECIPE_NO_AGENT,
    SITE_RECIPE_DAILY_CAP,
    SITE_RECIPE_NEEDS_SESSION,
    SITE_RECIPE_UNAVAILABLE,
    BROWSER_ENDPOINT_NOT_FOUND,
    BROWSER_ENDPOINT_NAME_TAKEN,
    MAIL_MAILBOX_NOT_FOUND,
    MAIL_MAILBOX_NAME_TAKEN,
    MAIL_NO_MAILBOX,
    MAIL_MAILBOX_UNKNOWN,
    MAIL_MAILBOX_FORBIDDEN,
    MEDIA_UPLOAD_NOT_FOUND,
    MEDIA_UPLOAD_CLOSED,
    MEDIA_UPLOAD_PART_TOO_LARGE,
    MEDIA_UPLOAD_PARTS_MISSING,
    MEDIA_UPLOAD_TOO_MANY,
    MEDIA_UPLOAD_EXPIRED,
    MEDIA_UPLOAD_LOST,
    MEDIA_UPLOAD_INTERRUPTED,
    MAIL_NO_PASSWORD,
    MAIL_UNREACHABLE,
    MAIL_TLS_FAILED,
    MAIL_AUTH_FAILED,
    MAIL_FOLDER_UNKNOWN,
    MAIL_PROTOCOL,
    MAIL_RATE_EXCEEDED,
    MAIL_ATTACHMENT_NOT_FOUND,
    MAIL_MESSAGE_GONE,
    MAIL_TOO_LARGE,
    MAIL_INVITATION_NOT_FOUND,
    MAIL_SEND_DISABLED,
    MAIL_REPLY_TO_AUTOMATIC,
    MAIL_SEND_CHAINED,
    MAIL_SEND_LIMIT,
    MAIL_SEND_REFUSED,
    MAIL_OUTBOX_NOT_FOUND,
    WEB_SEARCH_PROVIDER_NOT_FOUND,
    WEB_SEARCH_PROVIDER_NAME_TAKEN,
    WEB_SEARCH_NO_PROVIDER,
    WEB_SEARCH_UNAVAILABLE,
    WEB_SEARCH_QUOTA,
    WEB_SEARCH_QUERY_INVALID,
    ORG_RESOLVE_UNAVAILABLE,
    ORG_RESOLVE_QUOTA,
    ORG_RESOLVE_QUERY_INVALID,
    WEB_VISIT_URL_INVALID,
    WEB_VISIT_UNREACHABLE,
    WEB_VISIT_BLOCKED,
    WEB_VISIT_QUOTA,
    SITE_CRAWL_URL_INVALID,
    SITE_CRAWL_INVALID,
    DOCUMENT_TEXT_NO_TEXT,
    DOCUMENT_TEXT_UNREADABLE,
    PROPOSAL_DECIDED,
    PROPOSAL_OWN,
    PROPOSAL_NOT_APPROVER,
    ONTOLOGY_TRANSITION_REFUSED,
    ONTOLOGY_TRANSITION_FORBIDDEN,
    ONTOLOGY_TRANSITION_PERFORMER,
    ONTOLOGY_UNIQUE_DUPLICATES,
    CASE_LEGAL_BASIS_REQUIRED,
    ONTOLOGY_LINK_MEMBER_ONLY,
    CASE_PROPOSAL_STALE,
    CASE_READS_UNAVAILABLE,
    TRACK_IMPORT_TIMEZONE_REQUIRED,
    TRACK_IMPORT_EMPTY,
    TRACK_IMPORT_UNREADABLE,
    WS_TICKET_UNAVAILABLE,
    DEVICE_NOT_FOUND,
    DEVICE_QUOTA_REACHED,
    DEVICE_ALREADY_ACTIVE,
    DEVICE_SCREEN_BUILTIN_LOCKED,
    DEVICE_SCREEN_NOT_DECLARED,
    DEVICE_SCREEN_NONE_DECLARED,
    TELEMETRY_UNAVAILABLE,
    TELEMETRY_BATCH_TOO_LARGE,
    BUILD_INTERVAL_NOT_MET,
    BUILD_SUBMIT_FAILED,
    FUNCTION_VERSION_CONFLICT,
    AGENT_NOT_AN_AGENT,
    AGENT_UNSUPPORTED_ACTION,
    AGENT_QUOTA_INVALID,
    AGENT_ENROLL_CODE_INVALID,
    AGENT_ENROLL_RATE_LIMITED,
    AGENT_BINARY_NOT_FOUND,
    RATE_LIMITED,
    SERVER_BUSY,
    CLIENT_NETWORK,
    CLIENT_UNREADABLE_BODY,
    CLIENT_EMPTY_BODY,
    CLIENT_SESSION_EXPIRED,
    FLASH_FLASHER_MISSING,
    FLASH_NOT_A_PROMISE,
    FLASH_UNAVAILABLE,
    PIN_CHECK_UNAVAILABLE,
    DEVICE_DELETED,
    DEVICE_INACTIVE,
    DEVICE_OFFLINE,
    PIN_MISSING,
    PIN_IS_OUTPUT,
    DEVICE_WRITE_PIN_MODE,
    PIN_NOT_SUBSCRIBED,
    ORG_NAME_DUPLICATE,
    ORG_NOT_MEMBER,
    ACCESS_DENIED,
    ACCESS_KEY_NOT_ALLOWED,
    AS_OF_REQUIRED,
    AS_OF_UNSUPPORTED,
    IAM_SERVICE_ACCOUNT_NOT_FOUND,
    IAM_SERVICE_ACCOUNT_NAME_TAKEN,
    IAM_ACCESS_KEY_NOT_FOUND,
    IAM_ACCESS_KEY_LIMIT,
    IAM_ROLE_NOT_FOUND,
    IAM_TEAM_NOT_FOUND,
    IAM_MEMBER_NOT_FOUND,
    IAM_OWN_ATTRIBUTES,
    IAM_ASSIGNMENT_NOT_FOUND,
    IAM_ROLE_KEY_TAKEN,
    IAM_TEAM_NAME_TAKEN,
    IAM_ASSIGNMENT_DUPLICATE,
    IAM_VERSION_CONFLICT,
    IAM_ESCALATION,
    ORG_HEADER_REQUIRED,
    ORG_NOT_EMPTY,
    ORG_PATH_MISMATCH,
    ORG_INVITATION_NOT_FOUND,
    ORG_OWNER_GRANT_FORBIDDEN,
    ORG_MEMBER_DUPLICATE,
    ORG_OWNER_EDIT_FORBIDDEN,
    ORG_LAST_OWNER,
    ORG_OWNER_REMOVE_FORBIDDEN,
    PROFILE_PATCH_EMPTY,
    POI_DEVICE_ALREADY_PLACED,
    POI_LINK_DUPLICATE,
    TOUR_VERSION_CONFLICT,
    TOUR_NOT_PUBLISHED,
    DASHBOARD_VERSION_CONFLICT,
    MEDIA_LAST_VERSION,
    MEDIA_FILE_TOO_LARGE,
    MEDIA_FORMAT_UNSUPPORTED,
    MEDIA_INDEX_UNSUPPORTED,
    MEDIA_INDEX_TOO_LARGE,
    MEDIA_INDEX_MALFORMED,
    MEDIA_INDEX_UNREADABLE,
    MEDIA_INDEX_NOT_A_DOCUMENT,
    MEDIA_ANALYSIS_NO_LLM,
    MEDIA_ANALYSIS_BUSY,
    MEDIA_NOT_FOUND,
    MEDIA_ANALYSIS_STEP_INVALID,
    MEDIA_ANALYSIS_NO_TEXT,
    MEDIA_ANALYSIS_LLM_FAILED,
    MEDIA_ANALYSIS_QUOTA,
    MEDIA_ANALYSIS_INTERRUPTED,
    MEDIA_ANALYSIS_LARGE,
    MEDIA_ANALYSIS_NO_ASR,
    MEDIA_ANALYSIS_CAPTURE_FAILED,
    MEDIA_ANALYSIS_TRANSCRIBE_FAILED,
    MEDIA_ATTRIBUTION_CONFLICT,
    MEDIA_ANALYSIS_NO_VOICE_PROFILE,
    MEDIA_ANALYSIS_NO_SPEAKERS,
    MEDIA_ANALYSIS_IDENTIFY_FAILED,
    MEDIA_ANALYSIS_NO_DETECTOR,
    MEDIA_ANALYSIS_DETECT_FAILED,
    FUNCTIONS_RUNTIME_DISABLED,
    FUNCTION_IN_USE,
    ANNOT_VERSION_CONFLICT,
    DEVICE_BOARD_UNKNOWN,
    DEVICE_BOARD_SOC_MISMATCH,
    PIN_INVALID_BODY,
    PIN_GPIO_NOT_ADMITTED,
    PIN_FLOW_CONFLICT,
    PIN_DEVICE_OFFLINE,
    PIN_WRITE_VALUE_REQUIRED,
    PIN_WRITE_VALUE_INVALID,
    PIN_WRITE_DUTY_TYPE,
    PIN_WRITE_DUTY_RANGE,
    PIN_WRITE_MODE_NOT_OUTPUT,
    PIN_SUBSCRIBE_INTERVAL_REQUIRED,
    PIN_SUBSCRIBE_INTERVAL_MIN,
    PIN_SUBSCRIBE_INTERVAL_MAX,
    PIN_OP_UNKNOWN,
    PIN_ALREADY_ASSIGNED,
    PIN_RESERVED_BY_FLOW,
    FLOW_DEBUG_DISABLED,
    FLOW_STALE_VERSION,
    FLOW_INJECT_NOT_DEPLOYED,
    FLOW_INJECT_NODE,
    FLOW_INJECT_UNAVAILABLE,
    FLOW_STOP_NOT_DEPLOYED,
    FLOW_START_NOT_STOPPED,
    FLOW_NO_DEPLOYED_VERSION,
    FLOW_DEVICE_WRITE_VALUES_EMPTY,
    FLOW_RUNTIME,
    RESOURCE_EDGE_DUPLICATE,
    RESOURCE_KIND_UNKNOWN,
    RESOURCE_CYCLE,
    EDGE_SSID_TAKEN,
    EDGE_HOST_TAKEN,
    OTA_IN_PROGRESS,
    OTA_NOT_READY,
    OTA_NO_ARTIFACT,
    OTA_TOO_LARGE,
    OTA_SAME_VERSION,
    OTA_VERSION_NOT_FOUND,
    OTA_NO_ACTIVE,
    OTA_AUTH_FAILED,
    OTA_ARTIFACT_NOT_FOUND,
    SECRET_NOT_FOUND,
    SECRET_IN_USE,
    SECRET_NOT_REFERENCED,
    SECRET_NAME_TAKEN,
    SECRET_WRITE_FORBIDDEN,
    MANIFEST_NONE,
    KIT_HUB_OFF,
    KIT_HUB_UNREACHABLE,
    KIT_NONE,
    KIT_CHANGED,
    KIT_PNEX,
    KIT_PACK,
    KIT_BIND,
    KIT_SIGNATURE,
    KIT_TAP_NONE,
    KIT_TAP_TAKEN,
    KIT_FOLDER_INVALID,
    MANIFEST_TOO_LARGE,
    MANIFEST_INVALID,
    MANIFEST_APPLY_FAILED,
    MANIFEST_CHANGED,
    MANIFEST_APPLYING,
    MANIFEST_LAUNCHES_FULL,
    MANIFEST_KIND_REFUSED,
    ACCESS_KEY_REQUIRED,
    SECRET_DESTINATION_LOCKED,
    BUILD_IN_PROGRESS,
    STITCH_JOB_TERMINAL,
    STITCH_STATE_UNKNOWN,
    STITCH_DISABLED,
    STITCH_FRAME_TOO_LARGE,
    COOLPROP_ERROR,
    THERMO_TOO_MANY_POINTS,
    LLM_PROVIDER_NOT_FOUND,
    LLM_PROVIDER_NO_IMAGES,
    LLM_USAGE_UNAVAILABLE,
    LLM_PROVIDER_NAME_TAKEN,
    LLM_PROVIDER_NO_KEY,
    LLM_PROVIDER_KEY_UNREADABLE,
    GEO_PROVIDER_NOT_FOUND,
    GEO_PROVIDER_NAME_TAKEN,
    GEO_NOT_CONFIGURED,
    GEO_RATE_LIMITED,
    GEO_PROVIDER_FAILED,
    GEO_STORE_FORBIDDEN,
    GEO_LAYER_NOT_FOUND,
    GEO_LAYER_NAME_TAKEN,
    NOTIFY_CHANNEL_NAME_CONFLICT,
    NOTIFY_TEMPLATE_NAME_CONFLICT,
    NOTIFY_TEST_BODY_INVALID,
    NOTIFY_TEMPLATE_RENDER,
    NOTIFY_CHANNEL_CONFIG_INVALID,
    NOTIFY_CHANNEL_FIELD_REQUIRED,
    NOTIFY_TEST_FAILED,
    SYSTEM_MAIL_UNSET,
    CAPS_OUT_OF_RANGE,
    CAPS_FLASH_PINS,
    CAPS_PSRAM_PINS,
    CAPS_USB_PINS,
    CAPS_CONSOLE_PINS,
    CAPS_ADC2_WIFI,
    CAPS_ANALOG_ONLY_ON_A0,
    CAPS_ADC_ONLY_ON_A0,
    CAPS_STRAPPING_LOW,
    CAPS_STRAPPING_HIGH,
    CAPS_INPUT_ONLY_PIN,
    CAPS_NO_PULL_UP,
    CAPS_PWM_UNSUPPORTED_PIN,
    BOARD_RESERVED_SCREEN,
    PLATFORM_ADMIN_REQUIRED,
    RETENTION_OUT_OF_RANGE,
    RETENTION_LOCKED_BY_PLAN,
    TIER_UNKNOWN,
    O2_NOT_CONFIGURED,
    O2_DELETE_FAILED,
    O2_TIME_RANGE_UNSUPPORTED,
    O2_TIME_RANGE_INVALID,
    CONFIRMATION_MISMATCH,
    CAMERA_UNKNOWN,
    CAMERA_NO_FRAME,
    CAMERA_OFFLINE,
    CAMERA_RANGE_INVALID,
    CAMERA_EXPORT_TOO_LARGE,
    CAMERA_EXPORT_EMPTY,
    CAMERA_ALREADY_RECORDED,
    VIDEO_SEGMENT_INVALID,
    EVENTS_UNAVAILABLE,
    MEMORY_UNAVAILABLE,
    NOTIFY_JOURNAL_UNAVAILABLE,
    EVENT_STREAM_INVALID,
    ML_MODEL_NOT_FOUND,
    ML_MODEL_MISSING_BYTES,
    ML_MODEL_LOAD_FAILED,
    ML_MODEL_INFERENCE_FAILED,
    ML_MODEL_INVALID,
    FIRMWARE_CUSTOM_DISABLED,
    FIRMWARE_CHIP_MISMATCH,
    FIRMWARE_FAMILY_LOCKED,
    FIRMWARE_LIB_UNKNOWN,
    FIRMWARE_LIB_INCOMPATIBLE,
    FIRMWARE_SOURCE_REFUSED,
    FIRMWARE_PROJECT_IN_USE,
    FIRMWARE_INCLUDE_ABSOLUTE,
    FIRMWARE_INCLUDE_PARENT,
    FIRMWARE_INCLUDE_NOT_LITERAL,
    FIRMWARE_EMBED,
    FIRMWARE_INCBIN,
    FIRMWARE_SOURCE_TOO_LARGE,
    DEVICE_COMMAND_UNKNOWN,
    FIRMWARE_VERSION_CONFLICT,
    CONTROL_KEY_TAKEN,
    OBJECT_KEY_TAKEN,
    CONTROL_VALUE_INVALID,
    CONTROL_RATE_LIMITED,
    CONTROL_IN_USE,
    AI_FLOW_RUNNING,
    AI_CONVERSATION_BUSY,
    AI_CONVERSATION_NOT_FOUND,
    AI_RETENTION_ABOVE_PLATFORM,
    AI_DISABLED,
    AI_NOT_CONFIGURED,
    AI_AUTH_REJECTED,
    AI_RATE_LIMITED,
    AI_UPSTREAM,
    AI_TIMEOUT,
    AI_NETWORK,
    AI_BAD_RESPONSE,
    AI_TOOL_INTERNAL,
    MCP_OPERATION_UNKNOWN,
    MCP_SCRIPT_LIMIT,
    MCP_SCRIPT_TAINTED,
    MCP_SCRIPT_UNAVAILABLE,
    MCP_VERSION_REQUIRED,
    AI_CONFIRM_REQUIRED,
    AI_CONFIRM_STALE,
    AI_FROZEN_TOOL,
    AI_SITE_RECIPE_SAVED_ONLY,
    CONTROL_UNKNOWN,
    CONTROL_STORE_UNAVAILABLE,
    MEDIA_STREAM_NOT_FOUND,
    MEDIA_STREAM_LIMIT,
    MEDIA_URL_HAS_CREDENTIALS,
    MEDIA_STREAM_UNREACHABLE,
    MEDIA_ASR_MODEL_INVALID,
    MEDIA_CAPTURE_UNSUPPORTED,
    MEDIA_STREAM_UNKNOWN,
    CAMERA_STREAM_UNKNOWN,
    ASR_PROFILE_NOT_FOUND,
    ASR_PROFILE_NAME_TAKEN,
    ASR_MODEL_NOT_FOUND,
    ASR_MODEL_NAME_TAKEN,
    ASR_MODEL_IN_USE,
    ASR_MODEL_UNSUPPORTED,
    ASR_RUNTIME_UNAVAILABLE,
    ASR_TEST_AUDIO_UNSUPPORTED,
    ASR_TEST_FAILED,
    VOICE_ID_NOT_PERSON,
    VOICE_ID_PROFILE_EXISTS,
    VOICE_ID_PROFILE_NOT_FOUND,
    VOICE_ID_SAMPLE_NOT_FOUND,
    VOICE_ID_NO_MODEL,
    VOICE_ID_AUDIO_UNSUPPORTED,
    VOICE_ID_NOT_ENOUGH_SPEECH,
    VOICE_ID_NOT_READY,
    VOICE_ID_FAILED,
    MEDIA_TRANSCRIPTS_UNAVAILABLE,
    TAXONOMY_NOT_FOUND,
    TAXONOMY_NAME_TAKEN,
    TAXONOMY_VERSION_CONFLICT,
    ITEM_REVISION_REQUIRED,
    ITEM_VERSION_CONFLICT,
    EXTENSION_AGENT_NOT_FOUND,
    EXTENSION_MISSION_NOT_FOUND,
    EXTENSION_MISSION_VERSION_CONFLICT,
    EXTENSION_PAIR_REFUSED,
    EXTENSION_INSTALL_PAIRED_ELSEWHERE,
    EXTENSION_AGENT_PAIR_ONLY,
    EXTENSION_TICKET_REFUSED,
    EXTENSION_TICKET_UNAVAILABLE,
    EXTENSION_DIST_NOT_FOUND,
    EXTENSION_LIMIT_REACHED,
    EXTENSION_UPLOAD_REFUSED,
    EXTENSION_VIDEO_NOT_FOUND,
    EXT_SELECTOR_NOT_FOUND,
    EXT_VALUE_NOT_NUMERIC,
    EXT_LOGIN_REQUIRED,
    EXT_CHALLENGE,
    EXT_RATE_LIMITED,
    EXT_TAB_HIDDEN,
    EXT_PERMISSION_MISSING,
    EXT_DRM_PROTECTED,
    EXT_REGISTRY_FULL,
    TAXONOMY_UNKNOWN,
    TIME_RANGE_NOT_FOUND,
    LAB_PROJECT_NOT_FOUND,
    LAB_IMAGE_NOT_FOUND,
    LAB_VERSION_NOT_FOUND,
    LAB_CLASS_IN_USE,
    LAB_ANNOTATIONS_CONFLICT,
    LAB_BOX_INVALID,
    LAB_BOXES_TOO_MANY,
    LAB_NEGATIVE_WITH_BOXES,
    LAB_ASSET_NOT_IMAGE,
    LAB_DATASET_EMPTY,
    LAB_EXPORT_TOO_LARGE,
    LAB_VIDEO_UNSUPPORTED,
    LAB_VIDEO_TOO_LARGE,
    LAB_VIDEO_DECODE_FAILED,
    LAB_INTERPOLATE_NO_KEYFRAMES,
    LAB_TRAIN_BUSY,
    LAB_TRAIN_BASE_INVALID,
    LAB_TRAIN_NO_DATA,
    LAB_TRAIN_INTERRUPTED,
    LAB_TRAIN_FAILED,
    LAB_RUN_NOT_FOUND,
    LAB_PROPAGATE_NO_PREVIOUS,
    LAB_REVIEW_FULL,
    TIME_RANGE_IMPORT_TOO_LARGE,
    TIME_RANGE_IMPORT_INVALID,
    ACCOUNT_TRADES_TOO_LARGE,
    ACCOUNT_TRADES_CSV_INVALID,
    TIME_RANGE_SCOPE_UNKNOWN,
    // Pages
    DOC_COMMENT_NOT_AUTHOR,
    VERSION_APPROVER_IS_LAUNCHER,
    VERSION_NEEDS_REVIEW,
    CONNECTION_SHARE_PERSONAL_ORG,
];

/// True when the code is registered (translatable through `err-<kebab>`).
pub fn exists(code: &str) -> bool {
    ALL.contains(&code)
}

/// Fluent display key for a code (`client-network` → `err-client-network`).
/// snake_case segments become kebab (`pin_not_subscribed` →
/// `err-pin-not-subscribed`).
pub fn fluent_key(code: &str) -> String {
    format!("err-{}", code.replace('_', "-"))
}

// ── Field-status machine tokens ({"<field>": "<token>"} bodies) ──────────

/// `{"name": "required"}` — the generic-required field error.
pub const FIELD_REQUIRED: &str = "required";
/// `{"name": "max_length:255"}` — length token, `:N` suffix becomes the
/// `$value` fluent arg of `err-max-length`.
pub const FIELD_MAX_LENGTH: &str = "max_length";
/// `{"uuid": "invalid-uuid"}` — format token for identifier fields.
pub const FIELD_INVALID_UUID: &str = "invalid-uuid";
/// `{"kind": "invalid"}` — value outside the accepted set or format.
pub const FIELD_INVALID: &str = "invalid";
/// `{"filters.0.value": "currency-required"}`: a money property compares to an amount
/// in a currency, never to a bare number.
pub const FIELD_CURRENCY_REQUIRED: &str = "currency-required";
/// `{"name": "unique"}`: the value is already used in the organisation.
pub const FIELD_UNIQUE: &str = "unique";
/// `{"wifi_credential_id": "not-found"}` — the referenced object does not
/// exist in the org.
pub const FIELD_NOT_FOUND: &str = "not-found";
/// `{"object_sets.x.traverse": "out-of-scope"}`: reaches types or links
/// outside the application's scope (D434).
pub const FIELD_OUT_OF_SCOPE: &str = "out-of-scope";
