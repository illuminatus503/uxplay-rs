//! HTTP digest authentication (RFC 2617, MD5) for the `-pw` option.

use crate::bytes::hex;
use crate::crypto;
use md5::{Digest, Md5};
use subtle::ConstantTimeEq;

fn md5_hex(text: &str) -> String {
    hex(&Md5::digest(text.as_bytes()))
}

/// Value of `name` in an `Authorization: Digest …` header.
fn field<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = header.strip_prefix("Digest ")?;
    loop {
        rest = rest.trim_start_matches([' ', ',']);
        let (key, after) = rest.split_once('=')?;
        let (value, after) = match after.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"')?,
            None => after.split_once(',').unwrap_or((after, "")),
        };
        if key.trim() == name {
            return Some(value.trim());
        }
        rest = after;
    }
}

/// Checks the client's answer to the challenge that contained `nonce`.
pub fn verify(method: &str, authorization: &str, nonce: &str, password: &str) -> bool {
    let check = || {
        let get = |name| field(authorization, name);
        if get("nonce")? != nonce {
            return None;
        }
        let user = md5_hex(&format!(
            "{}:{}:{password}",
            get("username")?,
            get("realm")?
        ));
        let request = md5_hex(&format!("{method}:{}", get("uri")?));
        let expected = match get("qop") {
            Some(qop) => {
                let (nc, cnonce) = (get("nc")?, get("cnonce")?);
                md5_hex(&format!("{user}:{nonce}:{nc}:{cnonce}:{qop}:{request}"))
            }
            None => md5_hex(&format!("{user}:{nonce}:{request}")),
        };
        Some(bool::from(
            expected.as_bytes().ct_eq(get("response")?.as_bytes()),
        ))
    };
    check().unwrap_or(false)
}

/// A new nonce, as 32 hexadecimal digits.
pub fn new_nonce() -> Result<String, getrandom::Error> {
    Ok(hex(&crypto::random::<16>()?))
}

/// Value of the `WWW-Authenticate` header.
pub fn challenge(nonce: &str) -> String {
    format!("Digest realm=\"raop\", nonce=\"{nonce}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "Digest username=\"Mufasa\", realm=\"testrealm@host.com\", \
        nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", uri=\"/dir/index.html\", qop=auth, \
        nc=00000001, cnonce=\"0a4f113b\", response=\"6629fae49393a05397450978507c4ef1\", \
        opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"";
    const NONCE: &str = "dcd98b7102dd2f0e8b11d0f600bfb0c093";

    #[test]
    fn rfc2617_example() {
        assert!(verify("GET", HEADER, NONCE, "Circle Of Life"));
        assert!(!verify("GET", HEADER, NONCE, "circle of life"));
        assert!(!verify("PUT", HEADER, NONCE, "Circle Of Life"));
        assert!(!verify("GET", HEADER, "other", "Circle Of Life"));
    }

    #[test]
    fn malformed_headers_are_refused() {
        for header in [
            "",
            "Digest",
            "Digest ",
            "Digest username=\"",
            "Basic abc",
            "Digest =,=,",
        ] {
            assert!(!verify("GET", header, NONCE, "x"));
        }
    }
}
