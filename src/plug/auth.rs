//! HTTP authentication of the speaker plug: answers a `401` challenge, never more.
//!
//! - Digest (RFC 7616): `SHA-256` (what Shelly Gen2+ asks for after `Shelly.SetAuth`) and
//!   `MD5`, each with its `-sess` variant, `qop=auth` or no `qop` (RFC 2069). `auth-int`,
//!   `SHA-512-256` and `userhash` are not supported.
//! - Basic (RFC 7617), only where the caller allows it (not for Shelly RPC, which is Digest
//!   only: a Basic challenge from a "Shelly" is not one).
//!
//! Credentials are only ever sent in answer to a challenge from the same URL (see
//! `http_get_inner`); nothing here does I/O.

use md5::Md5;
use sha2::{Digest as _, Sha256};

/// Login for the plug.
#[derive(Clone, Copy)]
pub struct Credentials<'a> {
    pub username: &'a str,
    pub password: &'a str,
    /// Basic is acceptable (Tasmota, Shelly Gen1, custom). `false` is Shelly RPC: only what a
    /// Shelly Gen2+ asks for (Digest SHA-256 with `qop=auth`) is answered, so a fake plug cannot
    /// downgrade the answer to MD5 or RFC 2069.
    pub allow_basic: bool,
}

impl std::fmt::Debug for Credentials<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("allow_basic", &self.allow_basic)
            .finish()
    }
}

/// One challenge of a `WWW-Authenticate` header: scheme (lower case) and its parameters
/// (names in lower case, values unquoted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub scheme: String,
    pub params: Vec<(String, String)>,
}

impl Challenge {
    fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Every challenge of the `WWW-Authenticate` header values (a header may hold several,
/// separated by commas: `Digest realm="a", nonce="b", Basic realm="c"`).
pub fn parse_challenges<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<Challenge> {
    let mut out: Vec<Challenge> = Vec::new();
    for value in values {
        let b = value.as_bytes();
        let mut i = 0;
        let mut current: Option<Challenge> = None;
        let token_end = |mut j: usize| {
            while j < b.len() && !matches!(b[j], b' ' | b'\t' | b',' | b'=') {
                j += 1;
            }
            j
        };
        let skip_ws = |mut j: usize| {
            while j < b.len() && matches!(b[j], b' ' | b'\t') {
                j += 1;
            }
            j
        };
        loop {
            while i < b.len() && matches!(b[i], b' ' | b'\t' | b',') {
                i += 1;
            }
            if i >= b.len() {
                break;
            }
            let end = token_end(i);
            if end == i {
                // A stray `=`: skip it.
                i += 1;
                continue;
            }
            let token = value.get(i..end).unwrap_or_default().to_ascii_lowercase();
            let after = skip_ws(end);
            if b.get(after) == Some(&b'=') {
                // `name=value` or `name="quoted"`.
                let mut j = skip_ws(after + 1);
                let mut val = String::new();
                if b.get(j) == Some(&b'"') {
                    j += 1;
                    let mut bytes = Vec::new();
                    while j < b.len() && b[j] != b'"' {
                        if b[j] == b'\\' && j + 1 < b.len() {
                            j += 1;
                        }
                        bytes.push(b[j]);
                        j += 1;
                    }
                    j += 1; // closing quote
                    val = String::from_utf8_lossy(&bytes).into_owned();
                } else {
                    let e = token_end(j);
                    // token68 padding (`abc==`) stays part of the value.
                    let mut e2 = e;
                    while e2 < b.len() && b[e2] == b'=' {
                        e2 += 1;
                    }
                    if let Some(v) = value.get(j..e2) {
                        val.push_str(v);
                    }
                    j = e2;
                }
                if let Some(c) = current.as_mut() {
                    c.params.push((token, val));
                }
                i = j;
            } else {
                if let Some(c) = current.take() {
                    out.push(c);
                }
                current = Some(Challenge {
                    scheme: token,
                    params: Vec::new(),
                });
                i = end;
            }
        }
        if let Some(c) = current {
            out.push(c);
        }
    }
    out
}

/// Hash of a Digest challenge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    Md5,
    Sha256,
}

impl Algorithm {
    fn hex(self, data: &str) -> String {
        match self {
            Self::Md5 => hex(&Md5::digest(data.as_bytes())),
            Self::Sha256 => hex(&Sha256::digest(data.as_bytes())),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(HEX[usize::from(b >> 4)]));
        s.push(char::from(HEX[usize::from(b & 0xf)]));
    }
    s
}

/// The inputs of a Digest `response`.
#[derive(Debug, Clone, Copy)]
pub struct DigestInput<'a> {
    pub algorithm: Algorithm,
    /// `-sess` variant.
    pub sess: bool,
    pub username: &'a str,
    pub realm: &'a str,
    pub password: &'a str,
    pub method: &'a str,
    pub uri: &'a str,
    pub nonce: &'a str,
    pub cnonce: &'a str,
    pub nc: &'a str,
    /// `Some("auth")`, or `None` for an RFC 2069 challenge without `qop`.
    pub qop: Option<&'a str>,
}

/// `response` of RFC 7616 §3.4.1.
pub fn digest_response(d: &DigestInput<'_>) -> String {
    let h = |s: &str| d.algorithm.hex(s);
    let mut ha1 = h(&format!("{}:{}:{}", d.username, d.realm, d.password));
    if d.sess {
        ha1 = h(&format!("{ha1}:{}:{}", d.nonce, d.cnonce));
    }
    let ha2 = h(&format!("{}:{}", d.method, d.uri));
    match d.qop {
        Some(qop) => h(&format!(
            "{ha1}:{}:{}:{}:{qop}:{ha2}",
            d.nonce, d.nc, d.cnonce
        )),
        None => h(&format!("{ha1}:{}:{ha2}", d.nonce)),
    }
}

/// A fresh client nonce: 128 bits from the standard library's random hash keys, the clock
/// and a counter, hashed (no extra dependency; it only has to be unpredictable enough to keep
/// a chosen-plaintext attack by a fake plug from working).
pub fn new_cnonce() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut seed = Vec::with_capacity(48);
    for _ in 0..2 {
        let mut hs = std::collections::hash_map::RandomState::new().build_hasher();
        hs.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        seed.extend_from_slice(&hs.finish().to_le_bytes());
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    seed.extend_from_slice(&now.to_le_bytes());
    seed.extend_from_slice(&std::process::id().to_le_bytes());
    let full = hex(&Sha256::digest(&seed));
    full.get(..32).unwrap_or(&full).to_owned()
}

/// Quoted-string of a header parameter (`"` and `\` escaped; control characters were refused
/// before, and are dropped here as a last guard).
fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars().filter(|c| !c.is_control()) {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for k in 0..4 {
            if k <= chunk.len() {
                let idx = usize::try_from((n >> (18 - 6 * k)) & 63).unwrap_or(0);
                out.push(char::from(A[idx]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Parsed Digest challenge we can answer.
fn digest_of(c: &Challenge) -> Option<(Algorithm, bool, Option<&'static str>)> {
    if c.scheme != "digest" {
        return None;
    }
    c.param("nonce")?;
    let (algorithm, sess) = match c.param("algorithm").map(str::to_ascii_uppercase).as_deref() {
        None | Some("MD5") => (Algorithm::Md5, false),
        Some("MD5-SESS") => (Algorithm::Md5, true),
        Some("SHA-256") => (Algorithm::Sha256, false),
        Some("SHA-256-SESS") => (Algorithm::Sha256, true),
        Some(_) => return None,
    };
    let qop = match c.param("qop") {
        None => None,
        Some(list) => {
            if list
                .split(',')
                .any(|q| q.trim().eq_ignore_ascii_case("auth"))
            {
                Some("auth")
            } else {
                // `auth-int` only: not supported.
                return None;
            }
        }
    };
    Some((algorithm, sess, qop))
}

/// The `Authorization` header value answering `challenges` for `GET uri`, or why none can be
/// made. Digest wins over Basic, SHA-256 over MD5.
pub fn authorization(
    challenges: &[Challenge],
    creds: &Credentials<'_>,
    uri: &str,
    cnonce: &str,
) -> Result<String, String> {
    let mut digests: Vec<(&Challenge, Algorithm, bool, Option<&'static str>)> = challenges
        .iter()
        .filter_map(|c| digest_of(c).map(|(a, s, q)| (c, a, s, q)))
        .filter(|&(_, a, s, q)| creds.allow_basic || (a == Algorithm::Sha256 && !s && q.is_some()))
        .collect();
    // SHA-256 first (stable sort keeps the server's order otherwise).
    digests.sort_by_key(|(_, a, _, _)| *a != Algorithm::Sha256);
    if let Some(&(c, algorithm, sess, qop)) = digests.first() {
        let realm = c.param("realm").unwrap_or_default();
        let nonce = c.param("nonce").unwrap_or_default();
        let nc = "00000001";
        let response = digest_response(&DigestInput {
            algorithm,
            sess,
            username: creds.username,
            realm,
            password: creds.password,
            method: "GET",
            uri,
            nonce,
            cnonce,
            nc,
            qop,
        });
        let alg_name = match (algorithm, sess) {
            (Algorithm::Md5, false) => "MD5",
            (Algorithm::Md5, true) => "MD5-sess",
            (Algorithm::Sha256, false) => "SHA-256",
            (Algorithm::Sha256, true) => "SHA-256-sess",
        };
        let mut h = format!(
            "Digest username={}, realm={}, nonce={}, uri={}",
            quoted(creds.username),
            quoted(realm),
            quoted(nonce),
            quoted(uri)
        );
        if let Some(qop) = qop {
            h.push_str(&format!(", cnonce={}, nc={nc}, qop={qop}", quoted(cnonce)));
        }
        h.push_str(&format!(
            ", algorithm={alg_name}, response={}",
            quoted(&response)
        ));
        if let Some(opaque) = c.param("opaque") {
            h.push_str(&format!(", opaque={}", quoted(opaque)));
        }
        return Ok(h);
    }
    if challenges.iter().any(|c| c.scheme == "basic") {
        if !creds.allow_basic {
            return Err("the plug asks for Basic authentication, which a Shelly RPC plug never does (check the plug type)".into());
        }
        return Ok(format!(
            "Basic {}",
            base64(format!("{}:{}", creds.username, creds.password).as_bytes())
        ));
    }
    if challenges.iter().any(|c| c.scheme == "digest") {
        return Err("the plug asks for a Digest variant that is not supported".into());
    }
    Err("the plug asks for an authentication scheme that is not supported".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 7616 §3.9.1 (and RFC 2617 §3.5 for the classic MD5 one).
    #[test]
    fn rfc_vectors() {
        let base = DigestInput {
            algorithm: Algorithm::Sha256,
            sess: false,
            username: "Mufasa",
            realm: "http-auth@example.org",
            password: "Circle of Life",
            method: "GET",
            uri: "/dir/index.html",
            nonce: "7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v",
            cnonce: "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ",
            nc: "00000001",
            qop: Some("auth"),
        };
        assert_eq!(
            digest_response(&base),
            "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1"
        );
        assert_eq!(
            digest_response(&DigestInput {
                algorithm: Algorithm::Md5,
                ..base
            }),
            "8ca523f5e9506fed4657c9700eebdbec"
        );
        assert_eq!(
            digest_response(&DigestInput {
                algorithm: Algorithm::Md5,
                realm: "testrealm@host.com",
                password: "Circle Of Life",
                nonce: "dcd98b7102dd2f0e8b11d0f600bfb0c093",
                cnonce: "0a4f113b",
                ..base
            }),
            "6629fae49393a05397450978507c4ef1"
        );
    }

    #[test]
    fn challenges_are_parsed() {
        let c = parse_challenges([
            r#"Digest qop="auth", realm="shellyplus1pm-a8032ab12345", nonce="1700000000", algorithm=SHA-256"#,
            r#"Basic realm="x\"y", Digest realm=r, nonce=n, qop="auth,auth-int""#,
        ]);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].scheme, "digest");
        assert_eq!(c[0].param("realm"), Some("shellyplus1pm-a8032ab12345"));
        assert_eq!(c[0].param("algorithm"), Some("SHA-256"));
        assert_eq!(c[1].scheme, "basic");
        assert_eq!(c[1].param("realm"), Some("x\"y"));
        assert_eq!(c[2].param("qop"), Some("auth,auth-int"));
    }

    #[test]
    fn the_shelly_header_is_what_the_device_expects() {
        let c = parse_challenges([
            r#"Digest qop="auth", realm="shellyplus1-abc", nonce="60dc59c6", algorithm=SHA-256"#,
        ]);
        let creds = Credentials {
            username: "admin",
            password: "secret",
            allow_basic: false,
        };
        let h = authorization(&c, &creds, "/rpc/Switch.Set?id=0&on=true", "cn0").unwrap();
        let expected = digest_response(&DigestInput {
            algorithm: Algorithm::Sha256,
            sess: false,
            username: "admin",
            realm: "shellyplus1-abc",
            password: "secret",
            method: "GET",
            uri: "/rpc/Switch.Set?id=0&on=true",
            nonce: "60dc59c6",
            cnonce: "cn0",
            nc: "00000001",
            qop: Some("auth"),
        });
        assert_eq!(
            h,
            format!(
                r#"Digest username="admin", realm="shellyplus1-abc", nonce="60dc59c6", uri="/rpc/Switch.Set?id=0&on=true", cnonce="cn0", nc=00000001, qop=auth, algorithm=SHA-256, response="{expected}""#
            )
        );
        assert!(!h.contains("secret"));
    }

    #[test]
    fn scheme_choice() {
        let creds = Credentials {
            username: "admin",
            password: "pw",
            allow_basic: true,
        };
        let both = parse_challenges([
            r#"Basic realm="r""#,
            r#"Digest realm="r", nonce="n", algorithm=MD5, opaque="o""#,
            r#"Digest realm="r", nonce="n", algorithm=SHA-256"#,
        ]);
        let h = authorization(&both, &creds, "/x", "c").unwrap();
        assert!(h.contains("algorithm=SHA-256"), "{h}");
        let md5 = parse_challenges([r#"Digest realm="r", nonce="n", opaque="o""#]);
        let h = authorization(&md5, &creds, "/x", "c").unwrap();
        assert!(
            h.contains("algorithm=MD5") && h.ends_with(r#"opaque="o""#),
            "{h}"
        );
        assert!(!h.contains("qop"), "RFC 2069 challenge: {h}");
        let basic = parse_challenges([r#"Basic realm="tasmota""#]);
        assert_eq!(
            authorization(&basic, &creds, "/x", "c").unwrap(),
            format!("Basic {}", base64(b"admin:pw"))
        );
        let no_basic = Credentials {
            allow_basic: false,
            ..creds
        };
        assert!(authorization(&basic, &no_basic, "/x", "c").is_err());
        // Shelly RPC: no downgrade to MD5 or to a challenge without qop.
        assert!(authorization(&md5, &no_basic, "/x", "c").is_err());
        let sha_no_qop = parse_challenges([r#"Digest realm="r", nonce="n", algorithm=SHA-256"#]);
        assert!(authorization(&sha_no_qop, &no_basic, "/x", "c").is_err());
        let odd = parse_challenges([r#"Digest realm="r", nonce="n", algorithm=SHA-512-256"#]);
        assert!(authorization(&odd, &creds, "/x", "c").is_err());
        let int = parse_challenges([r#"Digest realm="r", nonce="n", qop="auth-int""#]);
        assert!(authorization(&int, &creds, "/x", "c").is_err());
        assert!(authorization(&parse_challenges(["Bearer"]), &creds, "/x", "c").is_err());
    }

    #[test]
    fn base64_and_quoting() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(
            base64(b"Aladdin:open sesame"),
            "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(quoted(r#"a"b\c"#), r#""a\"b\\c""#);
        let (a, b) = (new_cnonce(), new_cnonce());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
    }
}
