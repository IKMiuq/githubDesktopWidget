//! Link-header pagination, response metadata and conditional fetch results.

use std::collections::HashSet;
use std::time::Duration;

use serde::de::DeserializeOwned;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::client::GitHubClient;
use crate::error::{GitHubError, Result};
use crate::query::canonical_url_string;
use crate::rate_limit::RateLimitSnapshot;

/// Relations parsed from an RFC 8288 `Link` header.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkRelations {
    /// `rel="next"`.
    pub next: Option<String>,
    /// `rel="prev"`.
    pub prev: Option<String>,
    /// `rel="first"`.
    pub first: Option<String>,
    /// `rel="last"`.
    pub last: Option<String>,
}

impl LinkRelations {
    /// True when no rels were present.
    pub fn is_empty(&self) -> bool {
        self.next.is_none() && self.prev.is_none() && self.first.is_none() && self.last.is_none()
    }
}

/// Parse a GitHub `Link` header without manually constructing page URLs.
///
/// Handles multiple links, parameters with quoted values, and commas inside
/// `<...>` URLs.
pub fn parse_link_header(value: &str) -> LinkRelations {
    let mut relations = LinkRelations::default();
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        while index < bytes.len() && matches!(bytes[index], b' ' | b'\t' | b',' | b'\n' | b'\r') {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        if bytes[index] != b'<' {
            // Skip malformed entry up to the next comma outside quotes.
            let mut in_quotes = false;
            while index < bytes.len() {
                match bytes[index] {
                    b'"' => in_quotes = !in_quotes,
                    b',' if !in_quotes => {
                        index += 1;
                        break;
                    }
                    _ => {}
                }
                index += 1;
            }
            continue;
        }
        let url_start = index + 1;
        let Some(rel_end) = value[url_start..].find('>') else {
            break;
        };
        let url = value[url_start..url_start + rel_end].trim().to_string();
        index = url_start + rel_end + 1;

        let mut parts: Vec<String> = Vec::new();
        let mut current = String::new();
        let mut in_quotes = false;
        while index < bytes.len() {
            let ch = value[index..].chars().next().expect("valid char boundary");
            index += ch.len_utf8();
            match ch {
                '"' => {
                    in_quotes = !in_quotes;
                    current.push(ch);
                }
                ',' if !in_quotes => break,
                ';' if !in_quotes => {
                    parts.push(std::mem::take(&mut current));
                }
                _ => current.push(ch),
            }
        }
        parts.push(current);

        for part in parts {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let Some((key, raw_value)) = part.split_once('=') else {
                continue;
            };
            if !key.trim().eq_ignore_ascii_case("rel") {
                continue;
            }
            let rel_value = raw_value.trim().trim_matches('"');
            for rel in rel_value.split_whitespace() {
                match rel.to_ascii_lowercase().as_str() {
                    "next" => relations.next = Some(url.clone()),
                    "prev" => relations.prev = Some(url.clone()),
                    "first" => relations.first = Some(url.clone()),
                    "last" => relations.last = Some(url.clone()),
                    _ => {}
                }
            }
        }
    }
    relations
}

/// Metadata captured from a REST response (success or 304).
#[derive(Debug, Clone, Default)]
pub struct ResponseMeta {
    /// HTTP status code (`200`, `304`, ...).
    pub status: u16,
    /// `ETag` value including quotes.
    pub etag: Option<String>,
    /// `Last-Modified` value.
    pub last_modified: Option<String>,
    /// `X-Poll-Interval` (Events API).
    pub poll_interval: Option<Duration>,
    /// Parsed `Link` relations.
    pub links: LinkRelations,
    /// `Retry-After` when present.
    pub retry_after: Option<Duration>,
    /// Latest rate-limit snapshot for this resource.
    pub rate_limit: Option<RateLimitSnapshot>,
    /// `X-GitHub-Api-Version-Selected`.
    pub api_version_selected: Option<String>,
    /// `X-GitHub-Request-Id`.
    pub request_id: Option<String>,
    /// True when this metadata was produced by a 304 response.
    pub not_modified: bool,
}

impl ResponseMeta {
    /// Verified next-page URL, if any. Callers should prefer [`Paginator`]
    /// which validates and resolves the `Link` header for them.
    pub fn next_url(&self) -> Option<&str> {
        self.links.next.as_deref()
    }
}

/// Result of a REST GET that participates in ETag/conditional requests.
#[derive(Debug, Clone)]
pub enum FetchOutcome<T> {
    /// 200 with a body.
    Modified {
        /// Deserialized response body.
        data: T,
        /// Response metadata including validators and links.
        meta: ResponseMeta,
    },
    /// 304: caller must keep its cached data.
    NotModified {
        /// Response metadata (validators, links, poll interval, rate limit).
        meta: ResponseMeta,
    },
}

impl<T> FetchOutcome<T> {
    /// Response metadata regardless of variant.
    pub fn meta(&self) -> &ResponseMeta {
        match self {
            Self::Modified { meta, .. } | Self::NotModified { meta } => meta,
        }
    }

    /// True for 304.
    pub fn is_not_modified(&self) -> bool {
        matches!(self, Self::NotModified { .. })
    }

    /// Consume the outcome and return the body if modified.
    pub fn into_data(self) -> Option<T> {
        match self {
            Self::Modified { data, .. } => Some(data),
            Self::NotModified { .. } => None,
        }
    }
}

/// Number of logical items in a page payload, used to enforce pagination caps.
pub trait PagePayload {
    /// Count of items represented by this page.
    fn item_count(&self) -> usize;
}

impl<T> PagePayload for Vec<T> {
    fn item_count(&self) -> usize {
        self.len()
    }
}

/// Cursor/link-based paginator that follows `Link: rel="next"` URLs only.
///
/// It never constructs page URLs by hand, validates that the next URL stays
/// on the configured API origin, caps the number of pages/items, and detects
/// cycles so a bad server/Link header cannot cause an infinite loop.
pub struct Paginator<T> {
    client: GitHubClient,
    next_url: Option<Url>,
    seen: HashSet<String>,
    pages_fetched: usize,
    items_fetched: usize,
    max_pages: usize,
    max_items: usize,
    finished: bool,
    truncated: bool,
    _marker: std::marker::PhantomData<T>,
}

impl<T: DeserializeOwned + PagePayload> Paginator<T> {
    pub(crate) fn new(client: GitHubClient, initial_url: Url) -> Self {
        let max_pages = client.config().max_pages;
        let max_items = client.config().max_items;
        Self {
            client,
            next_url: Some(initial_url),
            seen: HashSet::new(),
            pages_fetched: 0,
            items_fetched: 0,
            max_pages,
            max_items,
            finished: false,
            truncated: false,
            _marker: std::marker::PhantomData,
        }
    }

    /// Override page/item caps for this paginator.
    pub fn with_limits(mut self, max_pages: usize, max_items: usize) -> Self {
        self.max_pages = max_pages.max(1);
        self.max_items = max_items.max(1);
        self
    }

    /// Number of pages fetched so far.
    pub fn pages_fetched(&self) -> usize {
        self.pages_fetched
    }

    /// Number of items seen so far.
    pub fn items_fetched(&self) -> usize {
        self.items_fetched
    }

    /// True when a page/item cap stopped pagination before the server's last page.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Next URL that will be requested, if any.
    pub fn next_url(&self) -> Option<&Url> {
        self.next_url.as_ref()
    }

    /// Fetch the next page. `Ok(None)` means there are no more pages (or a
    /// configured cap was reached; check [`Self::is_truncated`]).
    pub async fn next_page(&mut self) -> Result<Option<FetchOutcome<T>>> {
        self.next_page_cancellable(None).await
    }

    /// Fetch the next page with an optional cancellation token.
    pub async fn next_page_cancellable(
        &mut self,
        cancel: Option<&CancellationToken>,
    ) -> Result<Option<FetchOutcome<T>>> {
        if self.finished {
            return Ok(None);
        }
        if self.pages_fetched >= self.max_pages || self.items_fetched >= self.max_items {
            self.truncated = true;
            self.finished = true;
            return Ok(None);
        }
        let Some(url) = self.next_url.clone() else {
            self.finished = true;
            return Ok(None);
        };
        let key = canonical_url_string(&url);
        if self.seen.contains(&key) {
            self.finished = true;
            self.next_url = None;
            return Err(GitHubError::InvalidResponse {
                endpoint: format!("GET {}", url.path()),
                message: "pagination cycle detected in Link header".to_string(),
            });
        }
        // Keep `next_url` and `seen` untouched until the page request succeeds
        // so a transient error (network/timeout/server/cancellation) can be
        // retried on the next call instead of silently ending pagination.
        let outcome = self
            .client
            .get_page_conditional::<T>(url.clone(), cancel)
            .await?;
        let meta = outcome.meta();
        let next = match meta.links.next.as_deref() {
            Some(link) => match self.client.resolve_link(&url, link) {
                Ok(next) => next,
                Err(error) => {
                    self.finished = true;
                    self.next_url = None;
                    return Err(error);
                }
            },
            None => None,
        };
        if let Some(next_url) = next {
            let next_key = canonical_url_string(&next_url);
            if next_key == key || self.seen.contains(&next_key) {
                self.finished = true;
                self.next_url = None;
                return Err(GitHubError::InvalidResponse {
                    endpoint: format!("GET {}", url.path()),
                    message: "pagination cycle detected in Link header".to_string(),
                });
            }
            self.seen.insert(key);
            self.next_url = Some(next_url);
        } else {
            self.seen.insert(key);
            self.finished = true;
            self.next_url = None;
        }
        self.pages_fetched += 1;
        if let FetchOutcome::Modified { data, .. } = &outcome {
            let count = data.item_count();
            self.items_fetched = self.items_fetched.saturating_add(count);
            if self.items_fetched >= self.max_items && self.next_url.is_some() {
                self.truncated = true;
                self.finished = true;
                self.next_url = None;
            }
        }
        Ok(Some(outcome))
    }

    /// Collect all remaining pages in order. Stops on the server's last page,
    /// a configured cap, or an error.
    pub async fn collect_all(&mut self) -> Result<Vec<FetchOutcome<T>>> {
        self.collect_all_cancellable(None).await
    }

    /// Collect all remaining pages with an optional cancellation token.
    pub async fn collect_all_cancellable(
        &mut self,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<FetchOutcome<T>>> {
        let mut pages = Vec::new();
        while let Some(page) = self.next_page_cancellable(cancel).await? {
            pages.push(page);
        }
        Ok(pages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_simple_and_multi_links() {
        let header = r#"<https://api.github.com/user/repos?page=2>; rel="next", <https://api.github.com/user/repos?page=5>; rel="last""#;
        let links = parse_link_header(header);
        assert_eq!(
            links.next.as_deref(),
            Some("https://api.github.com/user/repos?page=2")
        );
        assert_eq!(
            links.last.as_deref(),
            Some("https://api.github.com/user/repos?page=5")
        );
        assert!(links.prev.is_none());
    }

    #[test]
    fn parses_links_with_commas_inside_urls() {
        let header = r#"<https://api.github.com/orgs/octo/projectsV2?after=abc,def&per_page=10>; rel="next""#;
        let links = parse_link_header(header);
        assert_eq!(
            links.next.as_deref(),
            Some("https://api.github.com/orgs/octo/projectsV2?after=abc,def&per_page=10")
        );
    }

    #[test]
    fn parses_quoted_semicolons_and_unquoted_rel() {
        let header = r#"<https://example.test/a?x=1>; rel=next; title="a; b""#;
        let links = parse_link_header(header);
        assert_eq!(links.next.as_deref(), Some("https://example.test/a?x=1"));
    }

    #[test]
    fn malformed_or_empty_header_is_empty() {
        assert!(parse_link_header("").is_empty());
        assert!(parse_link_header("garbage").is_empty());
        assert!(parse_link_header("<not-closed").is_empty());
    }
}
