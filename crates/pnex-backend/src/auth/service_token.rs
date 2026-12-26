//! Internal service tokens (runtime, notify, cluster): constant-time check.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// `true` when `supplied` (trimmed) equals a non-empty `expected`, compared
/// in constant time. Only the length can leak, never the content.
pub fn matches(supplied: &str, expected: &str) -> bool {
    !expected.is_empty() && bool::from(supplied.trim().as_bytes().ct_eq(expected.as_bytes()))
}

/// The token a runtime process gets instead of the `secret` every worker shares (SEC-107):
/// bound to the fence of its worker, empty outside a worker (a trial, a function test).
/// User code that reads it cannot speak for another worker.
pub fn runtime_token(secret: &str, fence: Option<&str>) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(fence.unwrap_or_default().trim().as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Whether `supplied` is the token of the runtime that stamped `fence`. The secret itself is
/// for the callers of the server, which stamp none.
pub fn matches_runtime(supplied: &str, secret: &str, fence: Option<&str>) -> bool {
    !secret.is_empty()
        && (matches(supplied, &runtime_token(secret, fence))
            || (fence.is_none() && matches(supplied, secret)))
}

#[cfg(test)]
mod tests {
    use super::{matches, matches_runtime, runtime_token};

    #[test]
    fn a_runtime_token_speaks_for_its_own_worker_only() {
        let a = runtime_token("secret", Some("pod-a:1"));
        assert!(matches_runtime(&a, "secret", Some("pod-a:1")));
        for fence in [Some("pod-b:1"), Some("pod-a:2"), None] {
            assert!(!matches_runtime(&a, "secret", fence), "{fence:?}");
        }
        // Outside a worker: no fence can be claimed.
        let free = runtime_token("secret", None);
        assert!(matches_runtime(&free, "secret", None));
        assert!(!matches_runtime(&free, "secret", Some("pod-a:1")));
        // The secret is the server's, never a worker's.
        assert!(matches_runtime("secret", "secret", None));
        assert!(!matches_runtime("secret", "secret", Some("pod-a:1")));
        assert!(!matches_runtime(&runtime_token("", None), "", None));
    }

    #[test]
    fn compares_trimmed_and_fails_closed() {
        assert!(matches(" tok ", "tok"));
        assert!(!matches("tok", "tak"));
        assert!(!matches("to", "tok"));
        assert!(!matches("", ""));
        assert!(!matches("tok", ""));
    }
}
