//! Serials of every shape read back in one form (defect 2026-12-20): the
//! CA's random serials start 0x40..=0x7f, but a serial's hex must not hang
//! on that. Generated 16-byte serials, the first byte anywhere.

use proptest::prelude::*;
use rcgen::{KeyPair, SerialNumber, PKCS_ECDSA_P256_SHA256};

use super::*;

/// Lowercase hex of the serial's value: whole bytes, no leading zero byte.
fn value_hex(bytes: &[u8]) -> String {
    let first = bytes
        .iter()
        .position(|b| *b != 0)
        .unwrap_or(bytes.len() - 1);
    bytes[first..].iter().map(|b| format!("{b:02x}")).collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_signed_serial_reads_back_as_issued(mut bytes in any::<[u8; 16]>()) {
        // Zero is no serial; keep the value positive in DER terms too.
        bytes[15] |= 1;
        let made = Ca::create("serials", DEFAULT_CA_VALIDITY).unwrap();
        let ca = Ca::load(&made.cert_pem, &made.key_pem).unwrap();
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap();
        let mut params = rcgen::CertificateParams::default();
        params.distinguished_name.push(rcgen::DnType::CommonName, "x");
        let csr = params.serialize_request(&key).unwrap().pem().unwrap();
        let machine = MachineIdentity::new("worker", "worker-1", ["worker-1.qd.internal"]).unwrap();
        let issued = ca
            .sign_with_serial(&csr, &machine, Lifetime::MACHINE, SerialNumber::from_slice(&bytes))
            .unwrap();
        let read = certificate_info(&issued.pem).unwrap();
        prop_assert_eq!(&read.serial, &issued.serial);
        prop_assert_eq!(&issued.serial, &value_hex(&bytes));
    }
}
