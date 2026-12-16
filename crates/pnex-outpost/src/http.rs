//! `http.get`: does a service answer, how fast, and what its health says.

use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::policy::{Action, Request, Service};
use crate::sql::Rows;

/// A health page is small, and once parsed it takes up to a hundred times its size.
const BODY_MAX: usize = 64 * 1024;

/// Scheme, host and port, and nothing else.
pub fn is_base(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.path() == "/"
            && u.query().is_none()
            && u.fragment().is_none()
    })
}

/// The declared fields of a JSON body. Another body gives none.
fn kept(body: &[u8], fields: &[String]) -> Map<String, Value> {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    fields
        .iter()
        .filter_map(|f| Some((f.clone(), body.get(f)?.clone())))
        .collect()
}

fn why(e: &reqwest::Error) -> &'static str {
    if e.is_timeout() {
        "timeout"
    } else if e.is_connect() {
        "no_connection"
    } else {
        "no_answer"
    }
}

async fn body(mut res: reqwest::Response) -> Result<Vec<u8>, &'static str> {
    let mut body = Vec::new();
    while let Some(part) = res.chunk().await.map_err(|e| why(&e))? {
        if body.len() + part.len() > BODY_MAX {
            return Err("answer_too_large");
        }
        body.extend_from_slice(&part);
    }
    Ok(body)
}

/// A service that does not answer gives a row too: this is what was asked.
pub async fn read(
    target: &Service,
    action: &Action,
    request: &Request,
) -> Result<Rows, &'static str> {
    let Request::HttpGet { path, fields } = request else {
        return Err("not_in_policy");
    };
    let mut url = reqwest::Url::parse(&target.url).map_err(|_| "query_invalid")?;
    url.set_path(path);
    // A redirection is an answer, never followed: it would leave the target.
    let mut http = reqwest::Client::builder()
        .timeout(Duration::from_secs(action.timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy();
    if let Some(file) = &target.ca_file {
        let pem = std::fs::read(file).map_err(|_| "credentials_unreadable")?;
        let ca = reqwest::Certificate::from_pem(&pem).map_err(|_| "credentials_unreadable")?;
        http = http.tls_built_in_root_certs(false).add_root_certificate(ca);
    }
    let http = http.build().map_err(|_| "query_invalid")?;
    let at = chrono::Utc::now().to_rfc3339();
    let started = Instant::now();
    let mut row = json!({ "at": at });
    match http.get(url).send().await {
        Ok(res) => {
            row["status"] = json!(res.status().as_u16());
            row["answered_ms"] = json!(started.elapsed().as_millis() as u64);
            if !fields.is_empty() {
                match body(res).await {
                    Ok(body) => row["fields"] = Value::Object(kept(&body, fields)),
                    Err(code) => row["error"] = json!(code),
                }
            }
        }
        Err(e) => {
            row["status"] = Value::Null;
            row["error"] = json!(why(&e));
        }
    }
    let mut out = Rows::default();
    out.push(row, action.max_rows);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_declared_fields_leave() {
        let body = br#"{"status":"ok","db_password":"private"}"#;
        let row = kept(body, &["status".into(), "version".into()]);
        assert_eq!(Value::Object(row), json!({ "status": "ok" }));
        assert!(kept(b"<html>", &["status".into()]).is_empty());
    }

    #[test]
    fn a_base_is_a_scheme_a_host_and_a_port() {
        assert!(is_base("http://api.app.svc:8080") && is_base("https://example.com"));
        for url in [
            "ftp://a",
            "http://a/x",
            "http://u:p@a",
            "http://a?x=1",
            "api:8080",
            "",
        ] {
            assert!(!is_base(url), "{url}");
        }
    }
}
