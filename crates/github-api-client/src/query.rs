//! Deterministic query-string construction.

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use url::Url;

/// Characters percent-encoded in a single URL path segment. Keeps RFC 3986
/// unreserved characters (`A-Z a-z 0-9 - . _ ~`) readable.
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'A')
    .remove(b'B')
    .remove(b'C')
    .remove(b'D')
    .remove(b'E')
    .remove(b'F')
    .remove(b'G')
    .remove(b'H')
    .remove(b'I')
    .remove(b'J')
    .remove(b'K')
    .remove(b'L')
    .remove(b'M')
    .remove(b'N')
    .remove(b'O')
    .remove(b'P')
    .remove(b'Q')
    .remove(b'R')
    .remove(b'S')
    .remove(b'T')
    .remove(b'U')
    .remove(b'V')
    .remove(b'W')
    .remove(b'X')
    .remove(b'Y')
    .remove(b'Z')
    .remove(b'a')
    .remove(b'b')
    .remove(b'c')
    .remove(b'd')
    .remove(b'e')
    .remove(b'f')
    .remove(b'g')
    .remove(b'h')
    .remove(b'i')
    .remove(b'j')
    .remove(b'k')
    .remove(b'l')
    .remove(b'm')
    .remove(b'n')
    .remove(b'o')
    .remove(b'p')
    .remove(b'q')
    .remove(b'r')
    .remove(b's')
    .remove(b't')
    .remove(b'u')
    .remove(b'v')
    .remove(b'w')
    .remove(b'x')
    .remove(b'y')
    .remove(b'z')
    .remove(b'0')
    .remove(b'1')
    .remove(b'2')
    .remove(b'3')
    .remove(b'4')
    .remove(b'5')
    .remove(b'6')
    .remove(b'7')
    .remove(b'8')
    .remove(b'9')
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Encode one URL path segment (owner, repository, username, org).
pub fn encode_path_segment(value: &str) -> String {
    utf8_percent_encode(value, PATH_SEGMENT).to_string()
}

/// Ordered query parameters. Values are kept as strings so every endpoint
/// builder can expose strongly typed arguments while serialization stays
/// explicit and stable.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueryParams {
    pairs: Vec<(String, String)>,
}

impl QueryParams {
    /// Empty parameter list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a key/value pair.
    pub fn push(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.pairs.push((key.into(), value.into()));
        self
    }

    /// Append only when the option is `Some`.
    pub fn push_opt<T: ToString>(mut self, key: impl Into<String>, value: Option<T>) -> Self {
        if let Some(value) = value {
            self.pairs.push((key.into(), value.to_string()));
        }
        self
    }

    /// Append a boolean as `true`/`false` when it is `Some`.
    pub fn push_bool_opt(mut self, key: impl Into<String>, value: Option<bool>) -> Self {
        if let Some(value) = value {
            self.pairs.push((key.into(), value.to_string()));
        }
        self
    }

    /// Build a query list from an iterator.
    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        Self {
            pairs: pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        }
    }

    /// Returns `true` when no parameters were added.
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// Borrow the raw insertion-ordered pairs.
    pub fn pairs(&self) -> &[(String, String)] {
        &self.pairs
    }

    /// Canonically ordered pairs: stable sort by key, preserving relative
    /// order for repeated keys. Ensures identical logical requests produce
    /// identical URLs (and therefore hit the same ETag cache entry).
    pub fn canonical_pairs(&self) -> Vec<(String, String)> {
        let mut sorted = self.pairs.clone();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        sorted
    }
}

/// Build an API URL from a base URL, an absolute path, and canonical query
/// parameters. The base URL is expected to be an origin (for example
/// `https://api.github.com` or a mock server origin).
pub fn build_url(base: &Url, path: &str, params: &QueryParams) -> Url {
    let base_str = base.as_str().trim_end_matches('/');
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let mut url =
        Url::parse(&format!("{base_str}{path}")).expect("base URL and API path form a valid URL");
    if !params.is_empty() {
        let mut query = url.query_pairs_mut();
        for (key, value) in params.canonical_pairs() {
            query.append_pair(&key, &value);
        }
    }
    url
}

/// Canonical string form of a URL used as a cache key: sorted query pairs,
/// no fragment. Path and origin remain intact.
pub fn canonical_url_string(url: &Url) -> String {
    let mut clone = url.clone();
    clone.set_fragment(None);
    let mut pairs: Vec<(String, String)> = clone
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    clone.set_query(None);
    if !pairs.is_empty() {
        let mut query = clone.query_pairs_mut();
        for (key, value) in &pairs {
            query.append_pair(key, value);
        }
    }
    clone.to_string()
}

/// Endpoint path segments joined with `/`.
pub fn path(segments: &[&str]) -> String {
    let mut out = String::new();
    for segment in segments {
        out.push('/');
        out.push_str(&encode_path_segment(segment));
    }
    if out.is_empty() {
        "/".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_segments_are_encoded() {
        assert_eq!(
            path(&["repos", "octo cat", "hello/world"]),
            "/repos/octo%20cat/hello%2Fworld"
        );
        assert_eq!(path(&[]), "/");
    }

    #[test]
    fn query_canonical_order_is_stable() {
        let params = QueryParams::new()
            .push("state", "all")
            .push("filter", "assigned")
            .push("per_page", "10");
        let base = Url::parse("https://api.github.com").unwrap();
        let url = build_url(&base, "/issues", &params);
        assert_eq!(
            url.as_str(),
            "https://api.github.com/issues?filter=assigned&per_page=10&state=all"
        );
    }

    #[test]
    fn canonical_url_sorts_existing_pairs() {
        let a = Url::parse("https://api.github.com/issues?state=all&filter=assigned").unwrap();
        let b = Url::parse("https://api.github.com/issues?filter=assigned&state=all#frag").unwrap();
        assert_eq!(canonical_url_string(&a), canonical_url_string(&b));
    }
}
