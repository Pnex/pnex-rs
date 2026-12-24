//! `s3.list` and `s3.stat`: names, sizes and dates of objects, never their content.

use std::time::Duration;

use futures_util::TryStreamExt;
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::path::Path;
use object_store::{
    Certificate, ClientOptions, Error, ObjectMeta, ObjectStore, ObjectStoreExt, RetryConfig,
};
use serde_json::{json, Value};

use crate::policy::{Action, Bucket, Request, Tls};
use crate::sql::Rows;

/// A listing is read whole to give the newest first: past this, the prefix is too wide.
const SCAN_MAX: usize = 50_000;

/// The answer of the store can quote the key: only a code leaves this module.
pub(crate) fn code_of(e: Error) -> &'static str {
    let code = match e {
        Error::NotFound { .. } => "not_found",
        Error::PermissionDenied { .. } => "denied_by_source",
        Error::Unauthenticated { .. } => "credentials_refused",
        Error::Precondition { .. } => "changed_while_read",
        e => match refused_status(&e) {
            Some(401 | 403) => "denied_by_source",
            Some(404) => "not_found",
            Some(400..=499) => "query_invalid",
            _ => "source_unreachable",
        },
    };
    tracing::warn!(code, "read refused by the object store");
    code
}

/// The HTTP status of a refused listing, which the library only gives as text.
/// shortcut: reads the words of object_store 0.13.2 (pinned); the test fails if they change.
fn refused_status(e: &Error) -> Option<u16> {
    let mut at = std::error::Error::source(e);
    while let Some(cause) = at {
        let text = cause.to_string();
        if let Some(rest) = text.strip_prefix("Server returned non-2xx status code: ") {
            return rest.get(..3)?.parse().ok();
        }
        at = cause.source();
    }
    None
}

pub(crate) fn open(target: &Bucket, action: &Action) -> Result<AmazonS3, &'static str> {
    let limit = Duration::from_secs(action.timeout_secs);
    let mut client = ClientOptions::new()
        .with_allow_http(target.tls == Tls::Disable)
        .with_connect_timeout(Duration::from_secs(10))
        .with_timeout(limit);
    if let Some(file) = &target.ca_file {
        let pem = std::fs::read(file).map_err(|_| "credentials_unreadable")?;
        for ca in Certificate::from_pem_bundle(&pem).map_err(|_| "credentials_unreadable")? {
            client = client.with_root_certificate(ca);
        }
    }
    AmazonS3Builder::new()
        .with_endpoint(&target.endpoint)
        .with_bucket_name(&target.bucket)
        .with_region(&target.region)
        .with_virtual_hosted_style_request(false)
        .with_access_key_id(crate::secret(&target.access_key_file)?)
        .with_secret_access_key(crate::secret(&target.secret_key_file)?)
        .with_client_options(client)
        .with_retry(RetryConfig {
            max_retries: 1,
            retry_timeout: limit,
            ..Default::default()
        })
        .build()
        .map_err(|_| "query_invalid")
}

pub(crate) fn row(o: &ObjectMeta) -> Value {
    json!({ "key": o.location.as_ref(), "size": o.size, "last_modified": o.last_modified.to_rfc3339() })
}

pub async fn read(
    target: &Bucket,
    action: &Action,
    request: &Request,
) -> Result<Rows, &'static str> {
    match request {
        Request::S3List { prefix } => list(target, action, prefix).await,
        Request::S3Stat { key } => stat(target, action, key).await,
        _ => Err("not_in_policy"),
    }
}

/// The objects under a folder, the newest first.
async fn list(target: &Bucket, action: &Action, prefix: &str) -> Result<Rows, &'static str> {
    let store = open(target, action)?;
    let prefix = Path::parse(prefix).map_err(|_| "param_invalid")?;
    let scan = async {
        let mut found = Vec::new();
        let mut page = store.list(Some(&prefix));
        while let Some(o) = page.try_next().await.map_err(code_of)? {
            if found.len() == SCAN_MAX {
                return Err("prefix_too_wide");
            }
            found.push(o);
        }
        Ok(found)
    };
    let mut found = tokio::time::timeout(Duration::from_secs(action.timeout_secs), scan)
        .await
        .map_err(|_| "timeout")??;
    found.sort_by_key(|o| std::cmp::Reverse(o.last_modified));
    let mut out = Rows::default();
    for o in &found {
        if !out.push(row(o), action.max_rows) {
            break;
        }
    }
    Ok(out)
}

/// One object. No row says that it is absent, which is an answer.
async fn stat(target: &Bucket, action: &Action, key: &str) -> Result<Rows, &'static str> {
    let store = open(target, action)?;
    let key = Path::parse(key).map_err(|_| "param_invalid")?;
    let limit = Duration::from_secs(action.timeout_secs);
    let mut out = Rows::default();
    match tokio::time::timeout(limit, store.head(&key)).await {
        Err(_) => return Err("timeout"),
        Ok(Err(Error::NotFound { .. })) => {}
        Ok(Err(e)) => return Err(code_of(e)),
        Ok(Ok(o)) => {
            out.push(row(&o), action.max_rows);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{Policy, Target};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const EXAMPLE: &str = include_str!("../../../deploy/outpost/policy.example.yaml");

    #[tokio::test]
    async fn a_refused_listing_is_not_an_unreachable_store() {
        let store = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", store.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut c, _)) = store.accept().await {
                let _ = c.read(&mut [0; 4096]).await;
                let no = "HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                let _ = c.write_all(no.as_bytes()).await;
            }
        });
        let key = std::env::temp_dir().join("pnex-outpost-test-s3-key");
        std::fs::write(&key, "made-up").unwrap();
        let policy = Policy::parse(EXAMPLE).unwrap();
        let action = policy
            .actions
            .iter()
            .find(|a| a.target == "backups")
            .unwrap();
        let mut target = Bucket {
            endpoint: at,
            bucket: "backups".into(),
            region: "us-east-1".into(),
            access_key_file: key.clone(),
            secret_key_file: key,
            tls: Tls::Disable,
            ca_file: None,
        };
        assert!(matches!(policy.targets["backups"], Target::S3(_)));
        let code = list(&target, action, "main-db").await.unwrap_err();
        assert_eq!(code, "denied_by_source");
        target.endpoint = "http://127.0.0.1:1".into();
        let code = list(&target, action, "main-db").await.unwrap_err();
        assert_eq!(code, "source_unreachable");
    }
}
