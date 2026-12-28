//! Certificates for computers that have none, such as small containers.

use anyhow::Result;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use std::path::Path;

const VARIABLE: &str = "SSL_CERT_FILE";

/// Puts Mozilla's list into `dir` and points everything to it if the system has no certificates.
/// Without any, not even plain HTTP would work.
///
/// Has to be called before the first thread is started.
pub fn provide(dir: &Path) -> Result<()> {
    if !rustls_native_certs::load_native_certs().certs.is_empty() {
        return Ok(());
    }
    let file = dir.join("certificates.pem");
    let new = dir.join(format!("certificates-{}.pem", std::process::id()));
    std::fs::write(&new, mozilla())?;
    std::fs::rename(&new, &file)?;
    // SAFETY: there is only one thread so far.
    unsafe { std::env::set_var(VARIABLE, &file) };
    Ok(())
}

fn mozilla() -> String {
    let certificates = webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter();
    let texts = certificates.map(|certificate| {
        let text = STANDARD.encode(certificate);
        let lines: Vec<&str> = (0..text.len())
            .step_by(64)
            .map(|at| &text[at..text.len().min(at + 64)])
            .collect();
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            lines.join("\n")
        )
    });
    texts.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_can_be_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("all.pem");
        std::fs::write(&file, mozilla()).unwrap();
        let found = rustls_native_certs::load_certs_from_paths(Some(&file), None);
        assert!(found.errors.is_empty(), "{:?}", found.errors);
        assert_eq!(
            found.certs.len(),
            webpki_root_certs::TLS_SERVER_ROOT_CERTS.len()
        );
    }
}
