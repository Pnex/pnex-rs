//! The identity of the outpost (D1029): it makes its own key, which never leaves this
//! machine, and has the server sign it. The code serves once; then a fresh certificate
//! every day, so that a month without the server cuts nothing.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use rcgen::{CertificateParams, KeyPair};

/// A new key and its signing request, PEM. The server writes the subject itself.
pub fn request() -> Result<(KeyPair, String), String> {
    let make = || -> Result<_, rcgen::Error> {
        let key = KeyPair::generate()?;
        let csr = CertificateParams::default()
            .serialize_request(&key)?
            .pem()?;
        Ok((key, csr))
    };
    make().map_err(|e| format!("key: {e}"))
}

pub fn load(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Replaces the identity in one move: a stop in the middle leaves the old one whole.
pub fn save(path: &Path, pem: &str) -> Result<(), String> {
    let next = path.with_extension("new");
    let write = || -> std::io::Result<()> {
        // A file left by a stop may have other rights: the mode below is for a new one.
        match std::fs::remove_file(&next) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&next)?;
        file.write_all(pem.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&next, path)
    };
    write().map_err(|e| format!("cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_identity_is_for_the_outpost_alone() {
        let dir = std::env::temp_dir().join(format!("outpost-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("identity.pem");
        assert!(!request().unwrap().1.contains("PRIVATE KEY"));
        save(&path, "first").unwrap();
        save(&path, "second").unwrap();
        assert_eq!(load(&path).unwrap(), "second");
        assert!(save(&dir.join("absent/identity.pem"), "x").is_err());
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
