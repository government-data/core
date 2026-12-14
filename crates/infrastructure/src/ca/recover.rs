//! What an expired machine's recovery needs of the CA (decision 0099): that
//! a certificate is one the CA signed, read whatever its dates, and that a
//! proof was signed with that certificate's key. Pure: no clock, no I/O.

use auth_gateway::MachineCertificate;
use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};
use x509_parser::prelude::{FromDer, X509Certificate};

use super::inspect::{certificate_info_der, pem_contents};
use super::Ca;

impl Ca {
    /// `cert_pem` read, if the CA signed it: its issuer is the CA's subject
    /// and its signature verifies with the CA's key. Its dates are not
    /// looked at.
    pub fn issued_certificate(&self, cert_pem: &str) -> Option<MachineCertificate> {
        let ca_der = pem_contents(&self.cert_pem, "CERTIFICATE").ok()?;
        let (_, ca) = X509Certificate::from_der(&ca_der).ok()?;
        let der = pem_contents(cert_pem, "CERTIFICATE").ok()?;
        let (rest, cert) = X509Certificate::from_der(&der).ok()?;
        if !rest.is_empty() || cert.is_ca() || cert.issuer() != ca.subject() {
            return None;
        }
        cert.verify_signature(Some(ca.public_key())).ok()?;
        let info = certificate_info_der(&der).ok()?;
        Some(MachineCertificate {
            organization: info.organization,
            unit: info.unit,
            common_name: info.common_name,
            serial: info.serial,
            not_before: std::time::SystemTime::from(info.not_before),
            not_after: std::time::SystemTime::from(info.not_after),
        })
    }
}

/// Whether `signature` (ECDSA P-256, SHA-256, ASN.1 DER) over `message`
/// verifies with the key of the certificate `cert_pem`.
pub(super) fn proves(cert_pem: &str, message: &[u8], signature: &[u8]) -> bool {
    let Ok(der) = pem_contents(cert_pem, "CERTIFICATE") else {
        return false;
    };
    let Ok((_, cert)) = X509Certificate::from_der(&der) else {
        return false;
    };
    let key = cert.public_key().subject_public_key.data.as_ref();
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key)
        .verify(message, signature)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use auth_gateway::{CertificateSigner, CertificateTerm, MachineRole};
    use rcgen::{CertificateParams, KeyPair, PKCS_ECDSA_P256_SHA256};
    use ring::rand::SystemRandom;
    use ring::signature::{EcdsaKeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};

    use crate::ca::{Ca, DEFAULT_CA_VALIDITY};

    fn ca() -> Ca {
        let made = Ca::create("test", DEFAULT_CA_VALIDITY).unwrap();
        Ca::load(&made.cert_pem, &made.key_pem).unwrap()
    }

    /// A key, and a certificate the CA signed for it.
    fn signed(ca: &Ca) -> (KeyPair, String) {
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let params = CertificateParams::new(Vec::<String>::new()).unwrap();
        let csr = params.serialize_request(&key).unwrap().pem().unwrap();
        let role = MachineRole::Lake;
        let term = CertificateTerm::Day;
        let cert = CertificateSigner::sign(ca, &csr, role, "lake-1", term).unwrap();
        (key, cert.pem)
    }

    fn sign(key: &KeyPair, message: &[u8]) -> Vec<u8> {
        let rng = SystemRandom::new();
        let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let pair = EcdsaKeyPair::from_pkcs8(alg, &key.serialize_der(), &rng).unwrap();
        pair.sign(&rng, message).unwrap().as_ref().to_vec()
    }

    #[test]
    fn only_a_certificate_of_this_ca_is_read() {
        let ca = ca();
        let (_, cert) = signed(&ca);
        let read = ca.issued(&cert).unwrap();
        assert_eq!(read.unit.as_deref(), Some("lake"));
        assert_eq!(read.common_name.as_deref(), Some("lake-1"));
        let other = ca_other();
        assert!(other.issued(&cert).is_none());
        assert!(ca.issued("not a certificate").is_none());
        // The CA's own is not a machine's.
        assert!(ca.issued(&ca.ca_pem()).is_none());
    }

    fn ca_other() -> Ca {
        // Same name, another key: the issuer matches, the signature does not.
        ca()
    }

    #[test]
    fn a_proof_verifies_only_with_the_certificates_key() {
        let ca = ca();
        let (key, cert) = signed(&ca);
        let proof = sign(&key, b"message");
        assert!(ca.proves(&cert, b"message", &proof));
        assert!(!ca.proves(&cert, b"another", &proof));
        let (other_key, _) = signed(&ca);
        assert!(!ca.proves(&cert, b"message", &sign(&other_key, b"message")));
        assert!(!ca.proves(&cert, b"message", b"garbage"));
        assert!(!ca.proves("not a certificate", b"message", &proof));
    }
}
