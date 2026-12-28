//! A certificate's serial in one form, for every place that records,
//! reads or compares one: the CA (what it signs, what it reads back from a
//! certificate's DER), Traefik's decimal in the gates' headers, the revoked
//! lists of the core, qd-node and the metrics ports.
//!
//! The form: lowercase hex of the serial's value in whole bytes, with no
//! leading zero byte. DER's sign byte (`00` before a first byte from 0x80)
//! and leading zeros of a fixed-length serial are not part of it. The CA's
//! serials are 16 bytes with the first in 0x40..=0x7f, so every serial
//! recorded so far is already in this form and maps to itself.

/// The serial whose big-endian bytes are `bytes` (a DER integer's content,
/// or a fixed-length serial): its canonical hex. Zero (or nothing) is `00`.
pub fn from_bytes(bytes: &[u8]) -> String {
    let first = bytes.iter().position(|b| *b != 0);
    match first {
        Some(i) => bytes[i..].iter().map(|b| format!("{b:02x}")).collect(),
        None => "00".to_string(),
    }
}

/// A serial written in hex (either case, `:` between bytes allowed, an odd
/// number of digits read as a leading 0): its canonical hex. `None` if it is
/// not hex, longer than 128 digits, or zero (no certificate has serial 0).
pub fn from_hex(text: &str) -> Option<String> {
    let digits: String = text
        .trim()
        .chars()
        .filter(|c| *c != ':')
        .collect::<String>()
        .to_ascii_lowercase();
    if digits.is_empty() || digits.len() > 128 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return None;
    }
    Some(if digits.len() % 2 == 1 {
        format!("0{digits}")
    } else {
        digits.to_string()
    })
}

/// A serial in decimal, as Traefik writes it: its canonical hex. `None` if
/// it is not 1 to 60 digits. Zero is `00`, as [`from_bytes`] says it.
pub fn from_decimal(decimal: &str) -> Option<String> {
    if !(1..=60).contains(&decimal.len()) || !decimal.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // The number in base 256, least significant byte first.
    let mut bytes: Vec<u8> = vec![0];
    for digit in decimal.bytes() {
        let mut carry = u32::from(digit - b'0');
        for byte in &mut bytes {
            let value = u32::from(*byte) * 10 + carry;
            *byte = (value & 0xff) as u8;
            carry = value >> 8;
        }
        if carry > 0 {
            bytes.push(carry as u8);
        }
    }
    bytes.reverse();
    Some(from_bytes(&bytes))
}

/// Whether `a` and `b` name the same serial (both hex, in any of the forms
/// [`from_hex`] reads). Two values that are not serials are never the same.
pub fn same(a: &str, b: &str) -> bool {
    match (from_hex(a), from_hex(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// `bytes` (big-endian, unsigned) in decimal.
    fn decimal(bytes: &[u8]) -> String {
        let mut n = bytes.to_vec();
        let mut digits = Vec::new();
        while n.iter().any(|b| *b != 0) {
            let mut rem = 0u32;
            for b in &mut n {
                let v = (rem << 8) | u32::from(*b);
                *b = (v / 10) as u8;
                rem = v % 10;
            }
            digits.push(b'0' + rem as u8);
        }
        if digits.is_empty() {
            digits.push(b'0');
        }
        digits.reverse();
        String::from_utf8(digits).unwrap()
    }

    fn plain_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// What DER keeps of a positive integer: no leading zero byte but one
    /// before a first byte from 0x80.
    fn der(bytes: &[u8]) -> Vec<u8> {
        let first = bytes
            .iter()
            .position(|b| *b != 0)
            .unwrap_or(bytes.len() - 1);
        let mut out = Vec::new();
        if bytes[first] >= 0x80 {
            out.push(0);
        }
        out.extend_from_slice(&bytes[first..]);
        out
    }

    #[test]
    fn known_values() {
        assert_eq!(from_decimal("255").as_deref(), Some("ff"));
        assert_eq!(from_decimal("256").as_deref(), Some("0100"));
        assert_eq!(from_decimal("0").as_deref(), Some("00"));
        assert_eq!(from_hex("00:AB").as_deref(), Some("ab"));
        assert_eq!(from_hex("0abc").as_deref(), Some("0abc"));
        assert_eq!(from_hex("abc").as_deref(), Some("0abc"));
        assert_eq!(from_hex("00"), None);
        assert_eq!(from_hex("xyz"), None);
        assert_eq!(from_bytes(&[0, 0x80, 1]), "8001");
        assert!(same("00:80:01", "8001"));
        assert!(!same("zz", "zz"));
        for bad in ["", "1a", "-1", " 1", &"9".repeat(61)] {
            assert_eq!(from_decimal(bad), None, "{bad:?}");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2048))]

        /// Every way a serial reaches us gives the same text: the CA's
        /// 16 bytes, the certificate's DER integer, Traefik's decimal and
        /// any hex spelling of it; and the form is a fixed point.
        #[test]
        fn every_form_agrees(mut bytes in any::<[u8; 16]>(), upper in any::<bool>(), colons in any::<bool>()) {
            bytes[15] |= 1;
            let canonical = from_bytes(&bytes);
            prop_assert_eq!(&from_bytes(&der(&bytes)), &canonical);
            prop_assert_eq!(from_decimal(&decimal(&bytes)), Some(canonical.clone()));
            let mut spelled = plain_hex(&bytes);
            if upper {
                spelled = spelled.to_ascii_uppercase();
            }
            if colons {
                spelled = spelled
                    .as_bytes()
                    .chunks(2)
                    .map(|c| std::str::from_utf8(c).unwrap())
                    .collect::<Vec<_>>()
                    .join(":");
            }
            prop_assert_eq!(from_hex(&spelled), Some(canonical.clone()));
            prop_assert_eq!(from_hex(&canonical), Some(canonical.clone()));
            prop_assert!(same(&spelled, &plain_hex(&der(&bytes))));
            prop_assert!(same(&canonical, &decimal_hex(&bytes)));
        }

        /// The serials already recorded (16 bytes, first in 0x40..=0x7f, as
        /// the CA's `random_serial` makes them) are their own canonical form.
        #[test]
        fn recorded_serials_map_to_themselves(mut bytes in any::<[u8; 16]>()) {
            bytes[0] = (bytes[0] & 0x7f) | 0x40;
            let recorded = plain_hex(&bytes);
            prop_assert_eq!(&from_bytes(&bytes), &recorded);
            prop_assert_eq!(from_hex(&recorded), Some(recorded.clone()));
            prop_assert_eq!(from_bytes(&der(&bytes)), recorded.clone());
            prop_assert_eq!(from_decimal(&decimal(&bytes)), Some(recorded));
        }

        /// Different serials never compare equal.
        #[test]
        fn different_serials_differ(a in any::<[u8; 16]>(), b in any::<[u8; 16]>()) {
            prop_assume!(a.iter().any(|x| *x != 0) && b.iter().any(|x| *x != 0));
            prop_assert_eq!(same(&plain_hex(&a), &plain_hex(&b)), from_bytes(&a) == from_bytes(&b));
            prop_assert_eq!(a == b, from_bytes(&a) == from_bytes(&b));
        }
    }

    fn decimal_hex(bytes: &[u8]) -> String {
        from_decimal(&decimal(bytes)).unwrap()
    }
}
