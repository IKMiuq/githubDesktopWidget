//! ETag/Last-Modified validator storage.

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::Duration;

use crate::pagination::LinkRelations;

/// Cached conditional-request metadata for one endpoint + parameter set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValidatorEntry {
    /// `ETag` value including quotes.
    pub etag: Option<String>,
    /// `Last-Modified` value.
    pub last_modified: Option<String>,
    /// `Link` relations from the last 200 response, used to continue
    /// pagination when a 304 omits `Link`.
    pub links: LinkRelations,
    /// `X-Poll-Interval` from the last response, if any.
    pub poll_interval: Option<Duration>,
}

impl ValidatorEntry {
    /// True when there is something worth caching.
    pub fn has_data(&self) -> bool {
        self.etag.is_some()
            || self.last_modified.is_some()
            || !self.links.is_empty()
            || self.poll_interval.is_some()
    }
}

/// Pluggable validator cache. Vikunja #15 can back this with SQLite; the
/// default is a small in-memory store.
pub trait ValidatorStore: Send + Sync {
    /// Look up cached validators for a cache key.
    fn get(&self, key: &str) -> Option<ValidatorEntry>;
    /// Store validators for a cache key.
    fn put(&self, key: &str, entry: ValidatorEntry);
    /// Remove validators (for example after 404/410 or Disconnect).
    fn remove(&self, key: &str);
}

/// In-memory validator store safe for concurrent use.
#[derive(Debug, Default)]
pub struct MemoryValidatorStore {
    entries: RwLock<HashMap<String, ValidatorEntry>>,
}

impl MemoryValidatorStore {
    /// Create an empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of cached entries.
    pub fn len(&self) -> usize {
        self.entries
            .read()
            .expect("validator store lock poisoned")
            .len()
    }

    /// True when empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Remove everything (for example on Disconnect).
    pub fn clear(&self) {
        self.entries
            .write()
            .expect("validator store lock poisoned")
            .clear();
    }
}

impl ValidatorStore for MemoryValidatorStore {
    fn get(&self, key: &str) -> Option<ValidatorEntry> {
        self.entries
            .read()
            .expect("validator store lock poisoned")
            .get(key)
            .cloned()
    }

    fn put(&self, key: &str, entry: ValidatorEntry) {
        let mut entries = self.entries.write().expect("validator store lock poisoned");
        if entry.has_data() {
            entries.insert(key.to_string(), entry);
        } else {
            entries.remove(key);
        }
    }

    fn remove(&self, key: &str) {
        self.entries
            .write()
            .expect("validator store lock poisoned")
            .remove(key);
    }
}

/// Build an ETag cache key from canonical URL, account namespace and auth mode.
pub fn cache_key(canonical_url: &str, namespace: &str, authenticated: bool) -> String {
    format!(
        "{}|{}|{}",
        namespace,
        if authenticated { "auth" } else { "anon" },
        canonical_url
    )
}
