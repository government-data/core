//! The one check for every return path the server takes (`next` of the
//! sign-in, an OAuth round trip, an activation link): a path of this site.
//!
//! Decided as a browser will read it (WHATWG URL), not by prefixes alone: a
//! browser drops tab, CR and LF anywhere in a URL and reads `\` as `/`, so
//! `/\t/evil.com` passes a "not `//`" test and still opens `//evil.com`.
//! With every control character and backslash refused, a value that starts
//! with one `/` and not two is a path-absolute reference: it resolves on the
//! page's own origin, whatever follows (the web shell's `localPath` makes the
//! same decision with `new URL`).

/// `value` if it is a path of this site, else `None`.
pub fn local_path(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    let path = bytes.first() == Some(&b'/') && bytes.get(1) != Some(&b'/');
    let clean = !bytes.iter().any(|&b| b < 0x20 || b == 0x7f || b == b'\\');
    (path && clean).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::local_path;
    use proptest::prelude::*;
    use url::Url;

    const SITE: &str = "https://qd.test/login";

    /// The origin a browser on this site would open for `value`.
    fn opens(value: &str) -> String {
        let base = Url::parse(SITE).unwrap();
        base.join(value)
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default()
    }

    #[test]
    fn the_tricks_leave_the_site_and_are_refused() {
        for v in [
            "/\t/evil.com",
            "/\n/evil.com",
            "/\r/evil.com",
            "/\r\n/evil.com/x?y=1",
            "/\\evil.com",
            "//evil.com",
            "https://evil.com",
            "",
        ] {
            assert_eq!(local_path(v), None, "{v:?}");
        }
        for v in ["/\t/evil.com", "/\n/evil.com", "/\\evil.com"] {
            assert_ne!(opens(v), "https://qd.test", "{v:?}");
        }
    }

    #[test]
    fn this_sites_paths_are_kept() {
        for v in [
            "/",
            "/facturacion/?mes=2026-10",
            "/api/oauth/authorize?redirect_uri=https://app.example/cb",
            "/docs/#a//b",
            "/a/../b",
        ] {
            assert_eq!(local_path(v), Some(v));
        }
    }

    fn piece() -> impl Strategy<Value = &'static str> {
        prop::sample::select(vec![
            "/", "/", "//", "\\", "\t", "\n", "\r", " ", "\0", "\x7f", ".", "..", "a", "evil.com",
            ":", "@", "?", "#", "%09", "%2F", "http:", "https://", "é",
        ])
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4096))]

        /// Whatever it accepts stays on the site; whatever it refuses with
        /// no forbidden character is refused because it would leave.
        #[test]
        fn accepted_means_same_origin(lead in prop::bool::weighted(0.8), parts in prop::collection::vec(piece(), 1..8)) {
            let v = format!("{}{}", if lead { "/" } else { "" }, parts.concat());
            match local_path(&v) {
                Some(kept) => {
                    prop_assert_eq!(kept, v.as_str());
                    prop_assert_eq!(opens(&v), "https://qd.test");
                }
                None if v.starts_with('/') && !v.bytes().any(|b| b < 0x20 || b == 0x7f || b == b'\\') => {
                    prop_assert_ne!(opens(&v), "https://qd.test");
                }
                None => {}
            }
        }

        #[test]
        fn any_string(v in any::<String>()) {
            if local_path(&v).is_some() {
                prop_assert_eq!(opens(&v), "https://qd.test");
            }
        }
    }
}
