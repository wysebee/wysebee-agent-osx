//! The REST API tools' vault and their one op, `rest_get` (2026-12-15, the owner's call;
//! `wysebee-cloud/docs/protocol/rest-api.md`, DESKTOP-5 and DESKTOP-7).
//!
//! The person keeps **credentials** here, on this app's Vault tab (CLOUD-81's design, after
//! review): each a name of theirs, a **base URL** (a Jira or Confluence site,
//! `https://api.bitbucket.org`, or one of their own APIs), how the token is sent (`basic` with a
//! user or email, or `bearer`) and the token. The token goes **only into the Keychain**
//! ([`crate::secrets::VaultSecrets`], under the credential's [`Entry::id`]); the state file keeps
//! the rest — never the token. The vault is the person's on this Mac: it needs no pairing and
//! **outlives signing out**. A pairing's agent may use a credential only once the person allows
//! it here (a grant, forgotten with the pairing). Wysebee Cloud and the AI app never see a token:
//! no op reads the vault, the poll reports each credential's id, name, base URL and kind only,
//! and what `rest_get` answers has the token hidden ([`hide`]).
//!
//! `rest_get` `{credential, path, query}` ([`Request`]): the credential with that id (refused if
//! there is none, or if this pairing may not use it), **one GET with no body** to its base URL +
//! `path` with `query`, only when that URL's origin and path are the base URL's own
//! ([`target`]); the `Authorization` header built from the credential; **no redirect followed**;
//! the answer `{status, body}`, the body cut at [`MAX_BODY_CHARS`] characters, the token and any
//! `Authorization` value hidden from it.

use std::sync::LazyLock;

use base64::Engine as _;
use regex::Regex;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// At most this many credentials.
pub const MAX_ENTRIES: usize = 20;
/// A credential's name's longest, in characters.
pub const MAX_NAME: usize = 60;
/// A base URL's longest, in characters (Wysebee Cloud's).
pub const MAX_URL: usize = 300;
/// A path's longest, in characters (Wysebee Cloud's).
pub const MAX_PATH: usize = 2000;
/// At most this many query parameters (Wysebee Cloud's).
pub const MAX_QUERY: usize = 50;
/// A token's longest, in characters.
pub const MAX_TOKEN: usize = 4096;
/// A user's (an email's) longest, in characters.
pub const MAX_USER: usize = 254;
/// The body is cut at this many characters.
pub const MAX_BODY_CHARS: usize = 200_000;
/// What is read of a body at most, in bytes: enough for [`MAX_BODY_CHARS`] of any text.
pub const MAX_BODY_BYTES: usize = 4 * MAX_BODY_CHARS;
/// What stands where a token was.
pub const HIDDEN: &str = "[hidden]";

/// How an entry's token is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    /// `Authorization: Basic base64(user:token)` — Atlassian's API tokens, with the account's email.
    Basic,
    /// `Authorization: Bearer token`.
    Bearer,
}

impl Auth {
    pub fn parse(text: &str) -> Result<Auth, String> {
        match text {
            "basic" => Ok(Auth::Basic),
            "bearer" => Ok(Auth::Bearer),
            _ => Err("A token is sent as 'basic' (a user or email and the token) or 'bearer'.".into()),
        }
    }
}

/// One credential as the state file keeps it: never its token, which is in the Keychain under
/// its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Made here ([`new_id`]), never reused: what the cloud's settings and `rest_get` name.
    pub id: String,
    /// The person's name for it ("Acme Jira").
    pub name: String,
    pub base_url: String,
    pub auth: Auth,
    /// Basic's user or email; empty for bearer.
    #[serde(default)]
    pub user: String,
}

/// Whether `url`'s host is this computer (a REST API run here; the tests' fake server).
fn loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|h| h.eq_ignore_ascii_case("localhost") || h.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback()))
}

/// A base URL in the one form that names its entry: https (plain http only to this computer,
/// as [`crate::cloud::secure`] allows), a host, no user, password, query or fragment, the
/// scheme and host lowercase, without a final `/`. Wysebee Cloud saves the same form (bar the
/// case), so the `entry` of a call and what the person typed here meet.
pub fn canonical(text: &str) -> Result<String, String> {
    let text = text.trim();
    let bad = || format!("A base URL is an https address of at most {MAX_URL} characters, with no name, password, query or #, like https://your-team.atlassian.net.");
    if text.is_empty() || text.chars().count() > MAX_URL || text.chars().any(|c| c.is_whitespace() || c.is_control() || "?#\\".contains(c)) {
        return Err(bad());
    }
    let url = Url::parse(text).map_err(|_| bad())?;
    let secure = url.scheme() == "https" || (url.scheme() == "http" && loopback(&url));
    if !secure || url.host().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(bad());
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

/// A new credential's id: 16 random lowercase hex digits.
pub fn new_id() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Checks a credential's id as a call names it: `[a-z0-9]{8,32}`.
pub fn checked_id(id: &str) -> Result<&str, String> {
    if (8..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()) {
        Ok(id)
    } else {
        Err("'credential' is the id of a credential in Wysebee Agent's vault, as the tool's settings name it.".into())
    }
}

/// Checks a credential's name as typed: one line, 1 to [`MAX_NAME`] characters.
pub fn checked_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!("Give it a name of at most {MAX_NAME} characters, like Acme Jira."));
    }
    Ok(name.to_string())
}

/// Checks a token as typed: one line of printable characters, no spaces.
pub fn checked_token(token: &str) -> Result<&str, String> {
    let token = token.trim();
    if token.is_empty() || token.chars().count() > MAX_TOKEN || token.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("Paste the token: one piece of at most {MAX_TOKEN} characters, with no spaces."));
    }
    Ok(token)
}

/// Checks basic's user as typed (bearer has none).
pub fn checked_user(auth: Auth, user: &str) -> Result<String, String> {
    let user = user.trim();
    match auth {
        Auth::Bearer => Ok(String::new()),
        Auth::Basic if user.is_empty() || user.chars().count() > MAX_USER || user.chars().any(|c| c.is_control() || c == ':') => {
            Err(format!("Basic needs the user or email the token belongs to: at most {MAX_USER} characters, no ':'."))
        }
        Auth::Basic => Ok(user.to_string()),
    }
}

/// The `Authorization` header's value for `entry` with `token`.
pub fn authorization(entry: &Entry, token: &str) -> String {
    match entry.auth {
        Auth::Bearer => format!("Bearer {token}"),
        Auth::Basic => format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{}:{token}", entry.user))),
    }
}

/// What looks like a token: Atlassian's (`ATATT…`, `ATBB…`, `ATCTT…`). Wysebee Cloud's pattern.
static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:ATATT|ATBB|ATCTT)[A-Za-z0-9_\-=+/]{8,}").unwrap());
/// An `Authorization` header's value, however it is quoted or written. Wysebee Cloud's pattern.
static AUTH_HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)(authorization[\s"'\\:=\[]{1,16})(?:basic|bearer|token)\s+[A-Za-z0-9._~+/=-]+"#).unwrap());
/// A credential after its scheme anywhere. Wysebee Cloud's pattern; its look-ahead (a digit or
/// a symbol in the value, so "Bearer tokens" in prose stays) is checked in [`hide`].
static CREDENTIAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(basic|bearer|token)(\s+)([A-Za-z0-9._~+/=-]{8,})").unwrap());

/// A hex digit, in either case.
fn hex(n: u8) -> String {
    let c = char::from_digit(u32::from(n), 16).expect("a digit");
    if c.is_ascii_digit() {
        c.to_string()
    } else {
        format!("[{c}{}]", c.to_ascii_uppercase())
    }
}

fn hex_byte(b: u8) -> String {
    format!("{}{}", hex(b >> 4), hex(b & 15))
}

/// What matches `secret` however an answer writes it, each character on its own: as it is,
/// percent-encoded (`%2f` or `%2F`), as a JSON `\u` escape, or JSON-escaped (`\/`, `\"`, `\\`)
/// — so a mix of them, or a body cut short mid-JSON, keeps nothing of it.
fn pattern(secret: &str) -> Regex {
    let mut p = String::new();
    for ch in secret.chars() {
        let mut buf = [0u8; 4];
        let text = ch.encode_utf8(&mut buf);
        let mut alts = vec![regex::escape(text), text.bytes().map(|b| format!("%{}", hex_byte(b))).collect()];
        let mut units = [0u16; 2];
        alts.push(ch.encode_utf16(&mut units).iter().map(|u| format!(r"\\u{}{}", hex_byte((u >> 8) as u8), hex_byte(*u as u8))).collect());
        if matches!(ch, '"' | '\\' | '/') {
            alts.push(regex::escape(&format!("\\{ch}")));
        }
        p.push_str(&format!("(?:{})", alts.join("|")));
    }
    regex::RegexBuilder::new(&p).size_limit(1 << 27).build().expect("a secret's pattern")
}

/// `text` with each of `secrets` (the token, the header's value) — however written, as
/// [`pattern`] reads it — and anything that looks like a token hidden. Wysebee Cloud hides them
/// again.
pub fn hide(text: &str, secrets: &[&str]) -> String {
    let mut text = text.to_string();
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        text = pattern(s).replace_all(&text, HIDDEN).into_owned();
    }
    let text = TOKEN.replace_all(&text, HIDDEN);
    let text = AUTH_HEADER.replace_all(&text, |c: &regex::Captures| format!("{}{HIDDEN}", &c[1]));
    CREDENTIAL
        .replace_all(&text, |c: &regex::Captures| {
            if c[3].chars().any(|ch| ch.is_ascii_digit() || "=+/._~-".contains(ch)) {
                format!("{}{}{HIDDEN}", &c[1], &c[2])
            } else {
                c[0].to_string()
            }
        })
        .into_owned()
}

/// Whether a path could leave the base URL: a dot segment, an empty one, a `\` or a control
/// character.
fn leaves(path: &str) -> bool {
    path.contains('\\') || path.contains("//") || path.split('/').any(|s| s == ".." || s == ".") || path.chars().any(|c| c.is_control())
}

/// One percent-decoding of `text`, as a server would read it.
fn decoded(text: &str) -> String {
    percent_encoding::percent_decode_str(text).decode_utf8_lossy().into_owned()
}

/// A path under the base URL, checked as Wysebee Cloud checks it: as written, and as a server
/// that decodes it once, twice or three times would read it (`/%2e%2e/admin` is `/../admin`).
pub fn checked_path(path: &str) -> Result<&str, String> {
    if !path.starts_with('/') || path.chars().count() > MAX_PATH {
        return Err(format!("path must start with / and be at most {MAX_PATH} characters."));
    }
    let refused = || "path must stay under the base URL: no '..', '//', '?', '#', '\\' or spaces, nor them percent-encoded (give parameters in query).".to_string();
    if path.chars().any(|c| "?# ".contains(c)) || leaves(path) {
        return Err(refused());
    }
    let mut seen = path.to_string();
    for _ in 0..3 {
        let next = decoded(&seen);
        if next == seen {
            return Ok(path);
        }
        if leaves(&next) {
            return Err(refused());
        }
        seen = next;
    }
    // Still encoded after three readings: refused rather than guessed at.
    if decoded(&seen) != seen {
        return Err(refused());
    }
    Ok(path)
}

/// One `rest_get`, as read from the call.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The credential's id.
    pub credential: String,
    pub path: String,
    pub query: Vec<(String, String)>,
}

/// Reads a `rest_get`'s arguments `{credential, path, query}`.
pub fn request(args: &Value) -> Result<Request, String> {
    let credential = checked_id(args.get("credential").and_then(Value::as_str).unwrap_or(""))?.to_string();
    let path = checked_path(args.get("path").and_then(Value::as_str).unwrap_or(""))?.to_string();
    let empty = Map::new();
    let query = match args.get("query") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(q)) if q.len() <= MAX_QUERY => q,
        Some(_) => return Err(format!("'query' is an object of at most {MAX_QUERY} parameters.")),
    };
    let mut pairs = vec![];
    for (k, v) in query {
        let v = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => return Err(format!("query's '{k}' must be a string, number or true/false.")),
        };
        pairs.push((k.clone(), v));
    }
    Ok(Request { credential, path, query: pairs })
}

/// The URL a request goes to: `base_url + path` with its query — only when its origin is the
/// base URL's and its path stays under the base URL's.
pub fn target(base_url: &str, req: &Request) -> Result<Url, String> {
    let base = Url::parse(base_url).map_err(|e| e.to_string())?;
    let mut url = Url::parse(&format!("{base_url}{}", req.path)).map_err(|_| "path is not well formed.".to_string())?;
    if !req.query.is_empty() {
        url.query_pairs_mut().extend_pairs(req.query.iter());
    }
    let prefix = base.path().trim_end_matches('/');
    let under = url.path() == prefix || url.path().starts_with(&format!("{prefix}/"));
    if url.origin() != base.origin() || !under {
        return Err("path must stay under the base URL.".into());
    }
    Ok(url)
}

/// The HTTP client `rest_get` uses: no redirect followed, no cookies kept.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().expect("an HTTP client")
}

/// Cuts `text` at [`MAX_BODY_CHARS`] characters.
fn cut(text: String) -> String {
    match text.char_indices().nth(MAX_BODY_CHARS) {
        None => text,
        Some((at, _)) => format!("{}\n…[truncated at {MAX_BODY_CHARS} characters]", &text[..at]),
    }
}

/// The GET itself: `{status, body}`, or why it failed; the token hidden from both.
pub async fn get(client: &reqwest::Client, url: Url, entry: &Entry, token: &str, version: &str, limit: std::time::Duration) -> Result<Value, String> {
    let header = authorization(entry, token);
    let encoded = header.split_once(' ').map(|(_, v)| v).unwrap_or_default().to_string();
    // The whole header first, so it reads as one [hidden].
    let secrets = [header.as_str(), encoded.as_str(), token];
    let failed = |e: reqwest::Error| hide(&format!("The request to {} failed: {}", entry.base_url, e.without_url()), &secrets);
    let sent = client
        .get(url)
        .header(reqwest::header::AUTHORIZATION, &header)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, format!("WysebeeAgent-Mac/{version}"))
        .timeout(limit)
        .send();
    let mut response = sent.await.map_err(failed)?;
    let status = response.status().as_u16();
    let mut bytes = vec![];
    while bytes.len() < MAX_BODY_BYTES {
        match response.chunk().await.map_err(failed)? {
            Some(chunk) => bytes.extend_from_slice(&chunk),
            None => break,
        }
    }
    Ok(json!({"status": status, "body": body(bytes, &secrets)}))
}

/// What is sent of a body read as `bytes`: the secrets hidden, then — when the read stopped at
/// [`MAX_BODY_BYTES`] — the end dropped where a secret cut short there could have begun (a
/// piece of one is not hidden: it does not match), then cut at [`MAX_BODY_CHARS`] characters.
fn body(mut bytes: Vec<u8>, secrets: &[&str]) -> String {
    let stopped = bytes.len() >= MAX_BODY_BYTES;
    bytes.truncate(MAX_BODY_BYTES);
    let mut text = hide(&String::from_utf8_lossy(&bytes), secrets);
    if stopped {
        // A character is written in at most 12 bytes (`%hh` × 4, or two `\uhhhh`).
        let room = 12 * secrets.iter().map(|s| s.chars().count()).max().unwrap_or(0);
        let mut at = text.len().saturating_sub(room);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        text.truncate(at);
        text.push_str(&format!("\n…[cut where the {MAX_BODY_BYTES}-byte limit was reached]"));
    }
    cut(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_cut_short_by_the_byte_limit_leaves_nothing_of_it() {
        let token = "custom_opaque_secret_12345";
        // 4-byte characters up to the limit, the token straddling it.
        let mut bytes = "😀".repeat((MAX_BODY_BYTES - 6) / 4).into_bytes();
        bytes.extend_from_slice(b"xx");
        bytes.extend_from_slice(token.as_bytes());
        let out = body(bytes, &[token]);
        assert!(!out.contains("custom") && !out.contains("😀x"), "{}", &out[out.len() - 80..]);
        assert!(out.ends_with("😀\n…[cut where the 800000-byte limit was reached]"));
        // Of a short read nothing is dropped; ASCII stopped at the limit: its end, then a note.
        assert_eq!(body(b"ok custom_opaque_secret_12345".to_vec(), &[token]), "ok [hidden]");
        let mut ascii = vec![b'a'; MAX_BODY_BYTES - 3];
        ascii.extend_from_slice(b"cus");
        let out = body(ascii, &[token, ""]);
        assert!(!out.contains("cus") && out.starts_with("aaa"));
        // Text with no character boundary where the drop starts.
        let mut odd = vec![b'a'];
        odd.extend("é".repeat(MAX_BODY_BYTES / 2).into_bytes());
        assert!(body(odd, &["abc"]).starts_with("aé"));
    }

    #[test]
    fn a_base_url_has_one_form_or_is_refused() {
        assert_eq!(canonical(" https://Acme.Atlassian.net/ ").unwrap(), "https://acme.atlassian.net");
        assert_eq!(canonical("https://api.example.com/v1//").unwrap(), "https://api.example.com/v1");
        assert_eq!(canonical("HTTPS://api.example.com:8443/v1").unwrap(), "https://api.example.com:8443/v1");
        assert_eq!(canonical("http://127.0.0.1:9000").unwrap(), "http://127.0.0.1:9000");
        assert_eq!(canonical("http://localhost/x").unwrap(), "http://localhost/x");
        assert_eq!(canonical("http://[::1]:8000").unwrap(), "http://[::1]:8000");
        assert_eq!(canonical("http://127.9.9.9").unwrap(), "http://127.9.9.9");
        for bad in ["", "http://example.com", "https://user:pw@example.com", "https://user@example.com", "https://example.com/?a=1", "https://example.com/#x", "https://exa mple.com", "https://example.com\\x", "ftp://example.com", "example.com", "mailto:a@b.c", "https://", "http://localhost.evil.example"] {
            assert!(canonical(bad).is_err(), "{bad}");
        }
        assert!(canonical(&format!("https://example.com/{}", "a".repeat(MAX_URL))).is_err());
    }

    #[test]
    fn a_token_a_user_and_how_it_is_sent_are_checked() {
        assert_eq!(checked_token("  ATATT3xFfGF0abc  ").unwrap(), "ATATT3xFfGF0abc");
        for bad in ["", "two words", "line\nbreak", &"x".repeat(MAX_TOKEN + 1)] {
            assert!(checked_token(bad).is_err(), "{bad}");
        }
        assert_eq!(checked_user(Auth::Basic, " sam@example.com ").unwrap(), "sam@example.com");
        assert_eq!(checked_user(Auth::Bearer, "ignored").unwrap(), "");
        for bad in ["", "a:b", "a\nb", &"x".repeat(MAX_USER + 1)] {
            assert!(checked_user(Auth::Basic, bad).is_err(), "{bad}");
        }
        assert_eq!(Auth::parse("basic").unwrap(), Auth::Basic);
        assert_eq!(Auth::parse("bearer").unwrap(), Auth::Bearer);
        assert!(Auth::parse("digest").is_err());
        let basic = Entry { id: "abcdefgh".into(), name: "Acme".into(), base_url: "https://a.atlassian.net".into(), auth: Auth::Basic, user: "sam@example.com".into() };
        assert_eq!(authorization(&basic, "t0k"), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("sam@example.com:t0k")));
        assert_eq!(authorization(&Entry { auth: Auth::Bearer, user: String::new(), ..basic.clone() }, "t0k"), "Bearer t0k");
        // The state file keeps a credential as it is; bearer's may have no user.
        let text = serde_json::to_string(&basic).unwrap();
        assert_eq!(text, r#"{"id":"abcdefgh","name":"Acme","base_url":"https://a.atlassian.net","auth":"basic","user":"sam@example.com"}"#);
        assert_eq!(serde_json::from_str::<Entry>(r#"{"id":"abcdefgh","name":"X","base_url":"https://x","auth":"bearer"}"#).unwrap().user, "");
    }

    #[test]
    fn tokens_are_hidden_however_they_appear() {
        assert_eq!(hide("the secret is s3cr3t-value, again s3cr3t-value", &["s3cr3t-value", ""]), "the secret is [hidden], again [hidden]");
        assert_eq!(hide("key ATATT3xFfGF0abcdefgh here", &[]), "key [hidden] here");
        assert_eq!(hide(r#"{"Authorization": "Basic c2FtOnQwaw=="}"#, &[]), r#"{"Authorization": "[hidden]"}"#);
        assert_eq!(hide(r#"{"headers":{"authorization":["Bearer abc.def.ghi"]}}"#, &[]), r#"{"headers":{"authorization":["[hidden]"]}}"#);
        assert_eq!(hide("echo: Bearer abcdef12345", &[]), "echo: Bearer [hidden]");
        assert_eq!(hide("Bearer tokens are sent as a header", &[]), "Bearer tokens are sent as a header", "prose stays");
        // Escaped in JSON, encoded in a URL, or spelled with \u escapes: hidden all the same.
        let t = "abc/def12345\"q";
        assert_eq!(hide(r#"{"token":"abc\/def12345\"q"}"#, &[t]), r#"{"token":"[hidden]"}"#);
        assert_eq!(hide(r#"{"token":"\u0061bc/def12345\"q", "list": ["x", "abc/def12345\"q"], "n": 1}"#, &[t]), r#"{"token":"[hidden]", "list": ["x", "[hidden]"], "n": 1}"#);
        assert_eq!(hide(r#"{"abc/def12345\"q": true}"#, &[t]), r#"{"[hidden]": true}"#, "a key too");
        assert_eq!(hide(r#"cut short: {"token":"abc\/def12345\"q"#, &[t]), r#"cut short: {"token":"[hidden]"#);
        assert_eq!(hide("?t=abc%2Fdef12345%22q&x=1", &[t]), "?t=[hidden]&x=1");
        // JSON with no secret in it is left as it was written.
        assert_eq!(hide("{ \"a\" : 1 }", &[t]), "{ \"a\" : 1 }");
        // Partly encoded, in either case, or mixed with JSON escapes, cut short or not.
        let b = "abc/def-12345";
        for spelled in ["abc%2Fdef-12345", "abc%2fdef%2d12345", "%61bc\\/def-12345", "\\u0061bc/def%2D12345", "abc\\u002Fdef-12345"] {
            assert_eq!(hide(&format!("[{spelled}]"), &[b]), "[[hidden]]", "{spelled}");
        }
        assert_eq!(hide(r#"cut {"t":"\u0061bc\/def-123"#, &[b]), r#"cut {"t":"\u0061bc\/def-123"#, "only the whole secret");
        // Not ASCII: its UTF-8 bytes percent-encoded, or its UTF-16 units escaped.
        assert_eq!(hide("é%C3%A9\\u00e9", &["éé"]), "[hidden]\\u00e9");
        assert_eq!(hide("x\\ud83d\\ude00y", &["😀"]), "x[hidden]y");
        assert_eq!(hide("Basic authentication is used", &[]), "Basic authentication is used", "a long word with no digit or symbol stays");
    }

    #[test]
    fn a_path_stays_under_the_base_url_as_written_and_decoded() {
        for ok in ["/rest/api/2/issue/ENG-1", "/2.0/repositories/my%20team/repo", "/v1/items/42", "/a/%2541", "/%252541"] {
            assert_eq!(checked_path(ok).unwrap(), ok);
        }
        for bad in ["", "rest", "/a/../b", "/a/./b", "//evil.example/x", "/a?x=1", "/a#x", "/a b", "/a\\b", "/a\u{7}", "/%2e%2e/admin", "/%252e%252e/admin", "/%25252e%25252e/x", "/a%2f%2fb", "/%2525252e", "/a/%252e"] {
            assert!(checked_path(bad).is_err(), "{bad}");
        }
        assert!(checked_path(&format!("/{}", "a".repeat(MAX_PATH))).is_err());
    }

    #[test]
    fn a_request_is_read_and_its_url_stays_with_its_base_url() {
        let req = request(&json!({"credential": "a1b2c3d4e5f60718", "path": "/rest/api/3/search/jql", "query": {"jql": "project = ENG & x", "maxResults": 25, "all": true}})).unwrap();
        assert_eq!(req.credential, "a1b2c3d4e5f60718");
        let url = target("https://acme.atlassian.net", &req).unwrap();
        assert_eq!(url.as_str(), "https://acme.atlassian.net/rest/api/3/search/jql?jql=project+%3D+ENG+%26+x&maxResults=25&all=true");
        let plain = request(&json!({"credential": "abcdefgh", "path": "/items"})).unwrap();
        assert_eq!((plain.query.len(), target("https://api.example.com/v1", &plain).unwrap().as_str()), (0, "https://api.example.com/v1/items"));
        assert_eq!(request(&json!({"credential": "abcdefgh", "path": "/x", "query": null})).unwrap().query, vec![]);
        for bad in [json!({"path": "/x"}), json!({"credential": "short", "path": "/x"}), json!({"credential": "UPPERCASE1", "path": "/x"}), json!({"credential": "a".repeat(33), "path": "/x"}), json!({"credential": "https://x.example", "path": "/x"})] {
            assert!(request(&bad).unwrap_err().contains("'credential'"), "{bad}");
        }
        assert!(request(&json!({"credential": "abcdefgh", "path": "/../x"})).is_err());
        assert!(request(&json!({"credential": "abcdefgh", "path": "/x", "query": [1]})).unwrap_err().contains("object"));
        assert!(request(&json!({"credential": "abcdefgh", "path": "/x", "query": {"a": {"b": 1}}})).unwrap_err().contains("'a'"));
        // A path that would leave the base URL's own, were it not refused before.
        let req = |path: &str| Request { credential: "abcdefgh".into(), path: path.into(), query: vec![] };
        assert_eq!(target("https://api.example.com/v1", &req("s/x")).unwrap_err(), "path must stay under the base URL.");
        assert_eq!(target("https://api.example.com", &req(".evil.example/x")).unwrap_err(), "path must stay under the base URL.");
        assert_eq!(target("https://api.example.com", &req(":99999/x")).unwrap_err(), "path is not well formed.");
        assert!(target("not a url", &req("/x")).is_err());
    }

    #[test]
    fn a_credential_has_a_random_id_and_a_name() {
        let (a, b) = (new_id(), new_id());
        assert!(a != b && checked_id(&a).is_ok() && a.len() == 16);
        assert_eq!(checked_name("  Acme Jira ").unwrap(), "Acme Jira");
        for bad in ["", "   ", "two\nlines"] {
            assert!(checked_name(bad).is_err(), "{bad:?}");
        }
        assert!(checked_name(&"n".repeat(MAX_NAME + 1)).is_err());
    }

    #[test]
    fn a_long_body_is_cut() {
        assert_eq!(cut("short".into()), "short");
        let long = cut("é".repeat(MAX_BODY_CHARS + 5));
        assert_eq!(long, format!("{}\n…[truncated at {MAX_BODY_CHARS} characters]", "é".repeat(MAX_BODY_CHARS)));
    }
}
