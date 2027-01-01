//! Typed, read-only GitHub API client for GitHub Desktop Widget (Vikunja #14).
//!
//! # Scope
//!
//! - REST read endpoints used by the MVP (profiles, installations,
//!   repositories, events, issues/timeline/comments, pulls/reviews,
//!   organization Projects v2, search, `/rate_limit`, releases) with typed
//!   DTOs in [`models`].
//! - Read-only GraphQL `viewer.contributionsCollection` with explicit partial
//!   results.
//! - Centralized auth header handling (`Authorization: Bearer ...`),
//!   pagination via `Link`, ETag/Last-Modified conditional requests and 304,
//!   rate-limit/cost tracking, `Retry-After`/reset handling, bounded retries
//!   with exponential backoff + jitter, timeouts and cancellation.
//! - Typed, redacted errors separating network/auth/permission/not-found/
//!   gone/validation/rate-limit/server/GraphQL/cancelled failures.
//! - Mock transport and fake clock for deterministic contract tests.
//!
//! # Out of scope (intentionally)
//!
//! - OAuth Device Flow, refresh/rotation, token storage (Vikunja #12/#13).
//! - Any GitHub write request (`POST`/`PUT`/`PATCH`/`DELETE` outside the
//!   read-only GraphQL query endpoint), Notifications API, personal Projects
//!   v2, `/installation/repositories`, org Events, Issue Fields definitions,
//!   or app-side revoke endpoints.
//! - Real credentials: tests use synthetic tokens only.

pub mod auth;
pub mod cache;
pub mod client;
pub mod endpoints;
pub mod error;
pub mod mock;
pub mod models;
pub mod pagination;
pub mod query;
pub mod rate_limit;
pub mod retry;
pub mod transport;

pub use auth::{SecretString, StaticTokenProvider, TokenProvider};
pub use cache::{cache_key, MemoryValidatorStore, ValidatorEntry, ValidatorStore};
pub use client::{ClientConfig, ClientDependencies, GitHubClient, GraphQlOutcome};
pub use endpoints::{
    CommentParams, CursorParams, IssueListParams, PageParams, ProjectItemParams, ProjectListParams,
    PullListParams, RepositoryListParams, SearchIssuesParams, SearchRepositoriesParams,
    TimelineParams,
};
pub use error::{ErrorKind, GitHubError, GraphQlError, Result};
pub use mock::{FakeTime, MockTransport};
pub use models::*;
pub use pagination::{
    parse_link_header, FetchOutcome, LinkRelations, PagePayload, Paginator, ResponseMeta,
};
pub use query::{build_url, QueryParams};
pub use rate_limit::{
    header_poll_interval, header_retry_after, header_u64, parse_retry_after, parse_rfc3339,
    GraphQlRateLimit, RateLimitSnapshot, RateLimitTracker,
};
pub use retry::{
    FixedJitter, JitterSource, RetryPolicy, SleepFuture, SystemJitter, SystemTimeSource, TimeSource,
};
pub use transport::{
    HttpRequest, HttpResponse, ReqwestTransport, Transport, TransportError, TransportFuture,
};
