//! Which Wysebee Cloud this app talks to.
//!
//! The one the app was built for (agent-app's features, DESKTOP-12: a release build has none
//! and uses [`DEFAULT_URL`]; `local-dev` and `local-selfhost` a cloud on this Mac), handed in
//! by the shell. Nothing at run time changes it: no environment, no window. **An address
//! must be https, or plain http to this computer** ([`secure`]): the link's secret and every
//! call's values and output go there.

pub const DEFAULT_URL: &str = "https://app.wysebee.com";

/// Whether `url` is https, or plain http to loopback (a cloud run on this computer).
pub fn secure(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let (rest, tls) = match (lower.strip_prefix("https://"), lower.strip_prefix("http://")) {
        (Some(rest), _) => (rest, true),
        (_, Some(rest)) => (rest, false),
        _ => return false,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // Userinfo (`user@host`) would let `http://localhost@evil.example` pass as loopback.
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if tls {
        return true;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// An address as typed, ready to use: trimmed, without a trailing `/`. Refused with a
/// sentence when it is not one, or not [`secure`].
pub fn checked(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) || url.contains(['?', '#']) {
        return Err("That is not an address.".into());
    }
    if !secure(url) {
        return Err("The address must start with https:// (plain http:// only for this computer, like http://localhost).".into());
    }
    Ok(url.to_string())
}

/// Where an address came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Default,
    /// The build's own (a development build's cloud on this Mac).
    Build,
}

/// The cloud to use: the build's when it passes the rule, else [`DEFAULT_URL`]. One that
/// does not pass is never used.
pub fn choose(build: Option<&str>) -> (String, Source) {
    match build.filter(|v| !v.trim().is_empty()).map(checked) {
        Some(Ok(url)) => (url, Source::Build),
        Some(Err(_)) => {
            tracing::warn!(source = ?Source::Build, "cloud_url_refused_insecure");
            (DEFAULT_URL.to_string(), Source::Default)
        }
        None => (DEFAULT_URL.to_string(), Source::Default),
    }
}

/// Whether two addresses name the same cloud: the scheme and the host compared without
/// case, a default port (443 for https, 80 for http) as none, a trailing `/` as none. What a
/// link is kept or forgotten by ([`crate::Agent`] opens), so two spellings of one cloud
/// never cost the person their pairing.
pub fn same(a: &str, b: &str) -> bool {
    normal(a) == normal(b)
}

fn normal(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let scheme = scheme.to_ascii_lowercase();
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut authority = authority.to_ascii_lowercase();
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    if authority.ends_with(default_port) {
        authority.truncate(authority.len() - default_port.len());
    }
    format!("{scheme}://{authority}{path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_https_or_http_to_this_computer() {
        for ok in ["https://app.wysebee.com", "HTTPS://Example.com/x", "http://localhost:8000", "http://127.0.0.1", "http://[::1]:8000/api", " http://LOCALHOST "] {
            assert!(secure(ok), "{ok}");
        }
        for bad in ["http://example.com", "http://localhost@evil.example", "http://localhost.evil.example", "http://192.168.1.5:8000", "ftp://localhost", "localhost:8000", "", "https://", "http://", "https://user@host", "http://[::2]"] {
            assert!(!secure(bad), "{bad}");
        }
    }

    #[test]
    fn a_typed_address_is_tidied_or_refused() {
        assert_eq!(checked(" http://localhost:8000/ ").unwrap(), "http://localhost:8000");
        assert_eq!(checked("https://staging.example.com//").unwrap(), "https://staging.example.com");
        assert!(checked("http://example.com").unwrap_err().contains("https://"));
        assert_eq!(checked("https://a b").unwrap_err(), "That is not an address.");
        assert_eq!(checked("https://a.example/?x=1").unwrap_err(), "That is not an address.");
    }

    #[test]
    fn the_builds_or_the_default() {
        assert_eq!(choose(None), (DEFAULT_URL.to_string(), Source::Default));
        assert_eq!(choose(Some("  ")), (DEFAULT_URL.to_string(), Source::Default));
        assert_eq!(choose(Some("https://dev.example/")), ("https://dev.example".to_string(), Source::Build));
        assert_eq!(choose(Some("http://localhost:8001")), ("http://localhost:8001".to_string(), Source::Build));
        // One that does not pass the rule is never used.
        assert_eq!(choose(Some("http://evil.example")), (DEFAULT_URL.to_string(), Source::Default));
    }

    #[test]
    fn two_spellings_of_one_cloud_are_the_same() {
        for (a, b) in [
            ("https://app.wysebee.com", "https://APP.WYSEBEE.COM"),
            ("https://app.wysebee.com", "HTTPS://app.wysebee.com:443/"),
            ("http://localhost:8000", "http://LOCALHOST:8000/"),
            ("http://localhost", "http://localhost:80"),
            ("https://a.example/Cloud", "https://A.example:443/Cloud"),
        ] {
            assert!(same(a, b), "{a} {b}");
        }
        for (a, b) in [
            ("https://app.wysebee.com", "http://app.wysebee.com"),
            ("http://localhost:8000", "http://localhost:8001"),
            ("https://app.wysebee.com", "https://app.wysebee.com:8443"),
            ("https://a.example/Cloud", "https://a.example/cloud"),
            ("not an address", "https://app.wysebee.com"),
        ] {
            assert!(!same(a, b), "{a} {b}");
        }
        assert!(same("not an address", " not an address/"));
    }
}
