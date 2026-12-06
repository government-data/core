//! An expired machine's recovery (core decision 0099): what the agent
//! signs with its old key to prove it holds it. The API builds the same
//! message (`application::recovery_message`), so the two are checked
//! against each other by `api`'s `tests/node_agent_it.rs`.

use base64::Engine as _;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use sha2::{Digest, Sha256};
use x509_parser::oid_registry::OID_X509_COMMON_NAME;
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::cert::Credentials;

/// What the message starts with: its form, versioned.
const PROOF_CONTEXT: &str = "qd-recover-v1";

/// The context, the nonce, the SHA-256 (lowercase hex) of the signing
/// request exactly as sent, and the machine's name, one per line.
pub fn message(nonce: &str, csr_pem: &str, name: &str) -> Vec<u8> {
    let digest: String = Sha256::digest(csr_pem.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{PROOF_CONTEXT}\n{nonce}\n{digest}\n{name}").into_bytes()
}

/// [`message`] signed with `old`'s key (ECDSA P-256, SHA-256, ASN.1 DER),
/// in base64.
pub fn proof(old: &Credentials, nonce: &str, csr_pem: &str, name: &str) -> Result<String, String> {
    let (_, pem) = x509_parser::pem::parse_x509_pem(old.key_pem.trim().as_bytes())
        .map_err(|_| "the key is not PEM")?;
    let rng = SystemRandom::new();
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &pem.contents, &rng)
        .map_err(|_| "the key is not a PKCS#8 P-256 key")?;
    let signature = key
        .sign(&rng, &message(nonce, csr_pem, name))
        .map_err(|_| "the proof could not be signed")?;
    Ok(base64::engine::general_purpose::STANDARD.encode(signature.as_ref()))
}

/// The certificate's `CN`: the machine's name, which the proof carries.
pub fn common_name(cert_pem: &str) -> Option<String> {
    let (_, pem) = x509_parser::pem::parse_x509_pem(cert_pem.trim().as_bytes()).ok()?;
    let (_, cert) = X509Certificate::from_der(&pem.contents).ok()?;
    let cn = cert.subject().iter_by_oid(&OID_X509_COMMON_NAME).next()?;
    cn.as_str().ok().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};

    use super::*;
    use crate::cert::tests::TestCa;

    #[test]
    fn the_proof_verifies_with_the_old_certificates_key_over_the_message() {
        let old = TestCa::new().credentials(SystemTime::now(), Duration::from_secs(60));
        let proof = proof(&old, "n1", "csr", "node-01").unwrap();
        let signature = base64::engine::general_purpose::STANDARD
            .decode(proof)
            .unwrap();
        let (_, pem) = x509_parser::pem::parse_x509_pem(old.cert_pem.as_bytes()).unwrap();
        let (_, cert) = X509Certificate::from_der(&pem.contents).unwrap();
        let key = cert.public_key().subject_public_key.data.as_ref();
        let key = UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key);
        assert!(key
            .verify(&message("n1", "csr", "node-01"), &signature)
            .is_ok());
        assert!(key
            .verify(&message("n2", "csr", "node-01"), &signature)
            .is_err());
    }

    #[test]
    fn the_message_is_the_context_nonce_digest_and_name() {
        let text = String::from_utf8(message("abc", "", "lake-01")).unwrap();
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(text, format!("qd-recover-v1\nabc\n{empty}\nlake-01"));
    }

    #[test]
    fn the_name_is_the_certificates_common_name() {
        let old = TestCa::new().credentials(SystemTime::now(), Duration::from_secs(60));
        // TestCa signs with rcgen's default subject, which has a CN.
        assert!(common_name(&old.cert_pem).is_some_and(|cn| !cn.is_empty()));
        assert_eq!(common_name("garbage"), None);
    }
}
