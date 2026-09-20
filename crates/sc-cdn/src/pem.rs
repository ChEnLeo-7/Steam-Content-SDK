//! Bounded extraction of certificates from a PEM bundle.
//!
//! The CDN fetch needs explicit trust roots: this SDK never selects system roots implicitly, so the
//! operator names a bundle and this module turns it into DER blocks. Parsing is local and bounded, using
//! the Base64 codec the workspace already carries, so no certificate-parsing dependency is introduced.

use base64::Engine;

/// The label a certificate block must use.
const CERTIFICATE_LABEL: &str = "CERTIFICATE";
/// Largest bundle read, so a mistaken path cannot pull an unbounded file into memory.
pub const MAX_BUNDLE_BYTES: usize = 4 * 1024 * 1024;
/// Largest number of certificates accepted from one bundle.
pub const MAX_CERTIFICATES: usize = 512;

/// A rejected PEM bundle. No error contains bundle text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PemError {
    /// The bundle exceeded [`MAX_BUNDLE_BYTES`].
    BundleTooLarge,
    /// A block had no terminating line.
    UnterminatedBlock,
    /// A block's body was not Base64, or decoded to an empty certificate.
    InvalidBase64,
    /// The bundle held more than [`MAX_CERTIFICATES`] certificates.
    TooManyCertificates,
    /// The bundle held no certificate at all.
    NoCertificates,
}

/// Returns the label of a `BEGIN` header line, with the header's own trailing dashes removed.
///
/// Leaving those dashes on the label makes every end marker unmatchable, which is exactly the defect the
/// first draft of this reader shipped with.
fn header_label(header: &str) -> &str {
    header
        .trim()
        .strip_suffix("-----")
        .unwrap_or(header.trim())
        .trim()
}

/// Extracts the DER bytes of every certificate block in a PEM bundle.
pub fn pem_certificates(bundle: &[u8]) -> Result<Vec<Vec<u8>>, PemError> {
    if bundle.len() > MAX_BUNDLE_BYTES {
        return Err(PemError::BundleTooLarge);
    }
    let text = String::from_utf8_lossy(bundle);
    let mut certificates = Vec::new();
    let mut cursor = 0_usize;
    while let Some(offset) = text[cursor..].find("-----BEGIN ") {
        let begin = cursor + offset;
        let header_end = text[begin..]
            .find('\n')
            .ok_or(PemError::UnterminatedBlock)?
            + begin;
        let label = header_label(&text[begin + 11..header_end]).to_owned();
        let body_start = header_end + 1;
        let end_marker = format!("-----END {label}-----");
        let body_end = text[body_start..]
            .find(&end_marker)
            .ok_or(PemError::UnterminatedBlock)?
            + body_start;
        cursor = body_end + end_marker.len();
        if label != CERTIFICATE_LABEL {
            continue;
        }
        if certificates.len() >= MAX_CERTIFICATES {
            return Err(PemError::TooManyCertificates);
        }
        let body: String = text[body_start..body_end]
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect();
        let der = base64::engine::general_purpose::STANDARD
            .decode(body.as_bytes())
            .map_err(|_| PemError::InvalidBase64)?;
        if der.is_empty() {
            return Err(PemError::InvalidBase64);
        }
        certificates.push(der);
    }
    if certificates.is_empty() {
        return Err(PemError::NoCertificates);
    }
    Ok(certificates)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(label: &str, der: &[u8]) -> String {
        let body = base64::engine::general_purpose::STANDARD.encode(der);
        format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n")
    }

    fn begin(label: &str) -> String {
        format!("-----BEGIN {label}-----")
    }

    fn end(label: &str) -> String {
        format!("-----END {label}-----")
    }

    #[test]
    fn extracts_every_certificate_and_ignores_other_blocks() {
        let bundle = format!(
            "{}{}{}",
            block("CERTIFICATE", b"synthetic-one"),
            block("OTHER BLOCK", b"not-a-certificate"),
            block("CERTIFICATE", b"synthetic-two"),
        );
        let certificates = pem_certificates(bundle.as_bytes()).unwrap();
        assert_eq!(
            certificates,
            vec![b"synthetic-one".to_vec(), b"synthetic-two".to_vec()]
        );
    }

    #[test]
    fn accepts_carriage_returns_and_rejects_bad_bodies() {
        let bundle = format!(
            "{}\r\nc3ludGhldGlj\r\n{}\r\n",
            begin("CERTIFICATE"),
            end("CERTIFICATE")
        );
        assert_eq!(
            pem_certificates(bundle.as_bytes()).unwrap(),
            vec![b"synthetic".to_vec()]
        );
        let bad = format!("{}\n***\n{}\n", begin("CERTIFICATE"), end("CERTIFICATE"));
        assert_eq!(
            pem_certificates(bad.as_bytes()),
            Err(PemError::InvalidBase64)
        );
        let unterminated = format!("{}\nAAAA\n", begin("CERTIFICATE"));
        assert_eq!(
            pem_certificates(unterminated.as_bytes()),
            Err(PemError::UnterminatedBlock)
        );
    }

    #[test]
    fn reports_a_bundle_with_no_certificate_and_an_oversized_one() {
        let other = format!("{}\nAAAA\n{}\n", begin("OTHER BLOCK"), end("OTHER BLOCK"));
        assert_eq!(
            pem_certificates(other.as_bytes()),
            Err(PemError::NoCertificates)
        );
        let oversized = vec![b'x'; MAX_BUNDLE_BYTES + 1];
        assert_eq!(pem_certificates(&oversized), Err(PemError::BundleTooLarge));
    }
}
