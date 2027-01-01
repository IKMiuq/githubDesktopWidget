# github-api-client (Vikunja #14)

Типизированный **read-only** клиент GitHub REST/GraphQL для GitHub Desktop Widget.
Реализует Vikunja #14 в объёме PRD и feasibility report (`docs/PRD.md`,
`docs/architecture/FEASIBILITY-GITHUB-DEVICE-FLOW.md`, ветки #4/#6) без Device Flow,
refresh/rotation, хранения токенов и без каких-либо write-запросов к GitHub.

## Что реализовано

- **Типизированные REST DTO и методы** для используемых endpoints MVP: профиль,
  установки App, репозитории, события, Issues/комментарии/timeline/Issue Fields
  values, Pull Requests/reviews/requested reviewers/comments, organization
  Projects v2, Search, `/rate_limit`, Releases, GraphQL contributions.
  Полный список — [`docs/api/ENDPOINTS.md`](../../docs/api/ENDPOINTS.md).
- **Mock transport** (`MockTransport`) и **fake clock** (`FakeTime`), доступные
  в обычной сборке для контрактных тестов #15/#16/#22/QA.
- **Pagination** по `Link` header (`rel="next"`), без ручной сборки URL страниц:
  cursor (`before`/`after`) и page-пагинация, проверка origin ссылки, защита от
  циклов и лимиты `max_pages`/`max_items`; при временной ошибке загрузки
  страницы состояние не сдвигается, и `next_page()` можно повторить.
- **ETag/conditional requests**: `ETag` + `Last-Modified` кешируются по
  каноническому URL + namespace аккаунта + режиму auth; отправляются
  `If-None-Match`/`If-Modified-Since`; `304` не заменяет данные, сохраняет
  `X-Poll-Interval`/`Link` из кеша для пагинации; `404`/`410` удаляют validator.
- **Централизованный rate limit**: `x-ratelimit-limit/remaining/used/reset/resource`
  раздельно по ресурсам (`core`, `search`, `graphql`, ...), глобальная пауза для
  secondary limits, парсинг `Retry-After` (секунды и HTTP-date),
  `x-ratelimit-reset`, fallback ≥60 с + backoff+jitter.
- **Bounded retries**: экспоненциальный backoff с jitter, `max_retries` (по
  умолчанию 3), таймауты, отмена запроса и всего клиента (`CancellationToken`),
  отсутствие бесконечных циклов. `401`, `403 permission`, `404`, `410`, `422` не
  ретраятся; серия `401` не создаёт 401-цикл.
- **Безопасные типизированные ошибки**: `GitHubError` с `ErrorKind` для
  network/timeout/auth/permission/not_found/gone/validation/rate_limited/server/
  GraphQL/cancelled. Сообщения очищаются от известного токена и паттернов
  `ghu_`/`ghr_`/`ghs_`/`gho_`/`ghp_`/`github_pat_`, обрезаются; `Debug`
  запросов и `SecretString` не печатает секреты; токен очищается (`zeroize`) при
  удалении.
- **GraphQL (read-only)**: `POST /graphql` только для `query`; мутации и
  подписки отклоняются до отправки. `200` с `errors`/partial data не считается
  полным успехом (`GraphQlOutcome::Partial`), `200` с rate-limit ошибкой или
  `rateLimit.remaining = 0` → `RateLimited`; GraphQL не использует ETag/304.
- **Никаких реальных credentials** в коде/тестах: только синтетический
  `test-access-token` в тестовых фикстурах; live-проверки `L-*` не выполнялись
  (`PENDING-LIVE`, см. PRD 14.5).

## Чего сознательно нет

- Device Flow (`/login/device/code`, `/login/oauth/access_token`), refresh,
  rotation, app-side revoke (`DELETE /applications/...`).
- Write-запросов (`POST`/`PUT`/`PATCH`/`DELETE` к REST, GraphQL mutations).
- Notifications API (`/notifications*`), personal Projects v2
  (`/users/{username}/projectsV2*`), `/installation/repositories` с user token,
  org Events (`/users/{username}/events/orgs/{org}`), Issue Fields definitions
  (`/orgs/{org}/issue-fields`, `/user/issue-fields`), `/app/installations`/JWT.

Эти ограничения соответствуют PRD AC-API-2/3, AC-SEC-1 и feasibility report
(разделы 4–5, 8).

## Использование

```rust
use std::sync::Arc;
use github_api_client::*;

let config = ClientConfig::new()
    .with_api_base_url_str("https://api.github.com")?
    .with_user_agent("github-desktop-widget/0.1");

// TokenProvider реализуется в #12/#13 (OS keychain). В тестах — StaticTokenProvider.
let tokens = Arc::new(StaticTokenProvider::bearer("test-access-token").with_namespace("user-42"));
let client = GitHubClient::with_reqwest(config, tokens)?;

match client.get_user("octocat").await? {
    FetchOutcome::Modified { data, meta } => {
        println!("{} (etag={:?})", data.login, meta.etag);
    }
    FetchOutcome::NotModified { meta } => {
        // Данные не изменились: использовать кеш; X-Poll-Interval/Link обновлены.
        println!("304, poll_interval={:?}", meta.poll_interval);
    }
}

// Пагинация по Link header.
let mut paginator = client.paginate_repo_issues(
    "octo", "hello", &IssueListParams { per_page: Some(10), ..Default::default() }
);
while let Some(page) = paginator.next_page().await? {
    match page {
        FetchOutcome::Modified { data, .. } => { /* сохранить страницу в кеш */ }
        FetchOutcome::NotModified { .. } => { /* оставить кеш страницы */ }
    }
}
# Ok::<(), GitHubError>(())
```

Для тестов без сети:

```rust
let transport = MockTransport::new();
transport.push_json(200, &[("etag", "\"v1\"")], &serde_json::json!({"login":"octocat","id":1}));
let deps = ClientDependencies::new(Arc::new(transport.clone()), Arc::new(StaticTokenProvider::bearer("test-access-token")))
    .with_time_source(Arc::new(FakeTime::epoch(1_700_000_000)))
    .with_jitter(Arc::new(FixedJitter(0.5)));
let client = GitHubClient::from_parts(ClientConfig::new(), deps);
```

## Ключевые политики

### Conditional requests / ETag

- Ключ кеша: `namespace + auth|anon + canonical_url` (query сортируется).
  `TokenProvider::cache_namespace()` должен различать аккаунты; для публичного и
  авторизованного доступа ключи разные.
- При наличии validator отправляются `If-None-Match` / `If-Modified-Since`.
  `304` возвращает `FetchOutcome::NotModified`; тело не заменяется. Если `304`
  не содержит `Link`/`X-Poll-Interval`, используются значения из кеша.
- `ValidatorStore` — trait; по умолчанию `MemoryValidatorStore`. #15 может
  подставить SQLite-хранилище через `ClientDependencies::with_validator_store`.
- GraphQL не отправляет conditional-заголовки (у GitHub нет ETag/304 для GraphQL);
  кеш — TTL на стороне #15/#18.

### Rate limits и ошибки

| Ответ | Классификация | Поведение клиента |
|---|---|---|
| `200`/`2xx` | Успех | сохранить ETag/Last-Modified/Link/X-Poll-Interval/rate headers, обновить tracker |
| `304` | Not Modified | не ошибка, данные не заменяются, обновить metadata/расписание |
| `401` | `Authentication` | 1 попытка, без retry-loop; refresh/re-auth — ответственность #13 |
| `403` permission | `PermissionDenied` | без retry; `X-Accepted-GitHub-Permissions` в ошибке |
| `403` rate limit | `RateLimited` | `Retry-After` → reset → ≥60 с + backoff+jitter; пауза в tracker |
| `404` | `NotFound` | без retry, удалить validator; negative cache — уровень #15/#16 |
| `410` | `Gone` | без retry, удалить validator |
| `400`/`422` | `Validation` | без retry |
| `429` | `RateLimited` | как 403 rate limit |
| `5xx`/timeout/network | `Server`/`Timeout`/`Network` | ограниченные retries с backoff+jitter; данные кеша не очищаются |
| GraphQL `200` + `errors` | `GraphQl` / `GraphQlOutcome::Partial` | partial не считается полным успехом |
| GraphQL `200` rate limit | `RateLimited` | `rateLimit` body + headers, без бесконечных retry |
| отмена | `Cancelled` | прерывает transport/backoff-sleep |

- `RetryPolicy::max_retry_wait` (по умолчанию 120 с) ограничивает автоматическое
  ожидание внутри запроса: более длинная пауза возвращается как
  `RateLimited { retry_at, .. }`, а tracker блокирует последующие запросы до
  `retry_at` (без «долбёжки»). Планировщик #16 может использовать
  `client.rate_limit_snapshot(resource)` и `retry_at`.
- `Retry-After` применяется как глобальная пауза аккаунта; исчерпание primary
  (`remaining = 0`) блокирует соответствующий ресурс (`core`/`search`/`graphql`).

### Отмена и таймауты

- `client.cancel_all()` / `shutdown_token()` отменяют все текущие и будущие
  запросы (shutdown приложения).
- `*_cancellable(..., Option<&CancellationToken>)` и
  `Paginator::next_page_cancellable` отменяют отдельный запрос (debounce поиска,
  устаревшие вкладки).
- Таймаут применяется и в `ReqwestTransport` (per-request), и снаружи через
  `tokio::time::timeout`; отмена прерывает и ожидание ответа, и sleep между
  retry.

## Тестирование

```bash
cd crates/github-api-client
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- `src/*` — 18 unit-тестов (парсинг `Link`, `Retry-After`/HTTP-date, backoff/jitter,
  GraphQL mutation guard, redaction, rate-limit tracker, qualifier-токены поиска).
- `tests/mock_transport_tests.rs` — 25 контрактных тестов с `MockTransport` и
  `FakeTime`: заголовки/auth, ETag/304, пагинация/циклы/чужой origin/повтор после
  ошибки, 403/429/5xx, Retry-After, backoff+jitter, bounded retries, отмена,
  классификация ошибок, типизированные DTO, GraphQL partial/rate-limit/401 vs
  permission, отсутствие write-запросов в журнале.
- `tests/http_server_tests.rs` — 9 интеграционных тестов с реальным HTTP через
  `ReqwestTransport` и `wiremock` (mock HTTP server): заголовки, ETag/304,
  пагинация, `Retry-After`, 401/403/404/410/422/503, GraphQL POST, timeout,
  отмена, анонимный public read.
- Все тесты используют синтетический токен и локальный mock; live GitHub не
  вызывается. Live-контракты `L-*` остаются `PENDING-LIVE` по PRD 14.5.

## Интеграция со следующими задачами

- **#13/#12**: реализовать `TokenProvider` поверх OS keychain (без plaintext
  fallback) и передать в `GitHubClient::with_reqwest`; refresh/re-auth остаются в
  #13. `SecretString` не печатает и не логирует токен.
- **#15**: реализовать `ValidatorStore` поверх SQLite (или использовать
  `MemoryValidatorStore` + персистентность), хранить ответы/метаданные по
  `meta.etag`/`meta.links`/`meta.poll_interval`; на `304` не перезаписывать тело.
- **#16**: использовать `ResponseMeta::poll_interval`, `client.rate_limiter()`,
  `ErrorKind`/`retry_at`, отмену по shutdown; не создавать дубликаты in-flight
  запросов (single-flight на уровне планировщика).
- **#17–#22**: DTO в `models.rs`; неизвестные enum-значения (`ContributionLevel`,
  `ProjectV2ContentType`) маппятся в `Unknown`, строковые состояния не ломают
  десериализацию; fallback «Нет данных» — на уровне домена/UI.
