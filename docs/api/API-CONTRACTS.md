# API-контракты и матрица permissions (Backend)

| Поле | Значение |
|---|---|
| Задача | Vikunja #6A (Backend) |
| Статус | Контракт для разработки и mock-тестов; live-проверки — `PENDING-LIVE` |
| Область | Read-only REST/GraphQL, GitHub App permissions, границы Device Flow, DTO/ошибки, pagination/ETag/rate limits, ожидания mock transport |
| Источники | [PRD](../PRD.md) v1.2 §6, §8, §14.5; [ADR-001](../architecture/ADR-001-MVP.md) §3, §7, §10; [FEASIBILITY](../architecture/FEASIBILITY-GITHUB-DEVICE-FLOW.md) §2–§9; реализация #14 `crates/github-api-client` / [ENDPOINTS.md](ENDPOINTS.md) (merged PR #11, `4f76aa9`); реализация #12 `crates/secure-credentials` / [secret-store.md](../security/secret-store.md) |
| Границы | Документ architecture-neutral: не выбирает runtime/UI/framework и не заменяет PRD/ADR |
| Секреты | Только синтетические плейсхолдеры; реальные токены, `client_secret` и private key не используются |

Документ синхронизирован с уже влитыми #14 (`crates/github-api-client`, merge PR #11,
commit `4f76aa9`, включая QA-исправления) и #12 (`crates/secure-credentials`,
[secret-store.md](../security/secret-store.md)). Если реализация расходится с PRD/ADR,
источник истины — PRD/ADR; изменение контракта оформляется отдельным согласованным PR.

## 1. Инварианты

- MVP работает **строго read-only**: REST — только `GET`; GraphQL — только `query`.
  GraphQL `mutation`/`subscription` отклоняются клиентом до отправки запроса.
- Никаких write-запросов, PAT, `client_secret`, private key, installation token/JWT и
  app-side revoke endpoints. Публичные данные допускают анонимный `GET`; GraphQL требует
  user token.
- Токен передаётся в API-клиент только через `TokenProvider` и уходит в заголовке
  `Authorization: Bearer <token>`. Токен не попадает в DTO, URL, кеш, логи, сообщения
  ошибок, `Debug`-вывод и экспорт.
- Ошибки типизированы и не маскируются выдуманными значениями: недоступные/неполные данные
  дают partial-состояние или «Нет данных», а не `0`.
- Контракт не зависит от выбранного UI/IPC/runtime: он описывает границу backend-ядра и
  GitHub API.

## 2. GitHub App permissions

Запрашиваются ровно **4 read-only permission**; account permissions — none.

| Permission | Тип | Уровень | Где используется | Fallback при отсутствии/недоступности |
|---|---|---|---|---|
| **Metadata** | Repository | read | `/user/installations/{id}/repositories`, `/user/repos`, `/users/{username}/repos`, `/orgs/{org}/repos`, `/repos/{owner}/{repo}`, `/repos/{owner}/{repo}/events` | Скрыть private/org метаданные; публичные данные доступны через implicit public read; остальное — «Нет данных» |
| **Issues** | Repository | read | `/issues`, `/orgs/{org}/issues`, `/repos/{owner}/{repo}/issues`, `GET .../issues/{n}`, `.../timeline`, `.../issue-field-values`, `.../issues/comments`, `.../issues/{n}/comments` | Скрыть Issues и зависящие от них категории/метрики; Projects/PR могут оставаться частично; «Нет данных»/ограничение |
| **Pull requests** | Repository | read | `/repos/{owner}/{repo}/pulls`, `GET .../pulls/{n}`, `.../reviews`, `.../requested_reviewers`, `.../comments` | Скрыть PR-группу и зависящие категории; Issues/Projects остаются; «Нет данных»/ограничение |
| **Projects** | Organization | read | `/orgs/{org}/projectsV2`, `GET .../projectsV2/{n}`, `.../fields`, `.../items` | Скрыть недоступные org/team проекты; personal Projects v2 всё равно недоступны; «Нет данных»/ограничение |

Дополнительные правила:

- Авторизация (Device Flow) и установка App — разные действия. Private/org данные требуют
  установки App на аккаунт/организацию и одобрения permissions; discovery — только
  `GET /user/installations` и `GET /user/installations/{installation_id}/repositories` с
  user token. `GET /installation/repositories` с user token не используется.
- Не запрашиваются: `Profile` (write-only), `Email addresses`, `Contents`, `Actions`,
  `Administration`, `Members`, `Events` (organization), `Issue Fields` (org/user), любые
  write permissions, OAuth scopes и PAT.
- `priority` берётся из `issue_field_values` в Issue и/или single-select `fields[]` item
  проекта; отдельный permission `Issue Fields` не нужен.
- Недоступность permission — не повод расширять права: capability помечается недоступной,
  UI/домен показывают partial/«Нет данных». Live-подтверждение coverage — `PENDING-LIVE`.

## 3. Read-only REST/GraphQL операции

Общие заголовки REST `GET`: `Accept: application/vnd.github+json`,
`X-GitHub-Api-Version: 2026-03-10`, непустой `User-Agent`, `Authorization: Bearer ...`
при наличии токена, `If-None-Match`/`If-Modified-Since` при наличии validator.
GraphQL: `POST /graphql`, `Accept: application/json`, `Content-Type: application/json`,
`Authorization: Bearer ...`, тело `{ "query": "<query>", "variables": { ... } }`.

Точные endpoint IDs (A5/A6, R1–R5, E1–E6, I1–I8, P1–P5, J1–J4, X3) и соответствие методам
#14 — в [ENDPOINTS.md](ENDPOINTS.md).

| Группа | Endpoint(ы) | Методы #14 | Min permission | Особенности/fallback |
|---|---|---|---|---|
| Установки | `GET /user/installations`, `GET /user/installations/{installation_id}/repositories` | `list_user_installations`, `paginate_user_installations`, `list_installation_repositories`, `paginate_installation_repositories` | нет / `Metadata: read` | ETag/304, `Link`; пустой список установок → шаг установки; private/org скрыты до установки |
| Профиль | `GET /user`, `GET /users/{username}` | `get_authenticated_user`, `get_user` | нет | ETag/304; `total_private_repos` может отсутствовать — не выдумывать; fallback на публичный профиль |
| Репозитории | `GET /user/repos`, `GET /users/{username}/repos`, `GET /orgs/{org}/repos`, `GET /repos/{owner}/{repo}` | `list_user_repositories`, `paginate_user_repositories`, `list_user_repositories_for`, `paginate_user_repositories_for`, `list_org_repositories`, `paginate_org_repositories`, `get_repository` | `Metadata: read` | ETag/304, `Link`; только доступные репозитории; 403/404 → partial/скрыть; private не утекают |
| События | `GET /users/{username}/events`, `GET /users/{username}/received_events`, `GET /repos/{owner}/{repo}/events` | `list_user_events`, `paginate_user_events`, `list_received_events`, `list_repo_events`, `paginate_repo_events` | нет / `Metadata: read` | ETag/304, `X-Poll-Interval`, `Link`; до 300 событий/30 дней; не real-time и не единственный источник уведомлений; для `received_events` отдельного `paginate_*` нет |
| Issues | `GET /issues`, `GET /orgs/{org}/issues`, `GET /repos/{owner}/{repo}/issues`, `GET /repos/{owner}/{repo}/issues/{issue_number}` | `list_issues`, `list_org_issues`, `list_repo_issues`, `get_issue`, `paginate_*` | нет (private — установка + `Issues: read`) / `Issues: read` | ETag/304, `Link`; `GET /issues` возвращает и PR — фильтровать по `pull_request`; 404/410 → unavailable/removed без retry |
| Timeline/comments | `GET .../issues/{issue_number}/timeline`, `GET .../issues/{issue_number}/issue-field-values`, `GET .../issues/comments`, `GET .../issues/{issue_number}/comments` | `list_issue_timeline`, `list_issue_field_values`, `list_repo_issue_comments`, `list_issue_comments`, `paginate_*` | `Issues: read` (timeline/comments — также `Pull requests: read`) | ETag/304, `Link`; события `assigned`/`mentioned`/`review_requested` и др.; `node_id` для дедупа; комментарии не отдельная категория уведомлений |
| Pull Requests | `GET /repos/{owner}/{repo}/pulls`, `GET .../pulls/{pull_number}`, `.../reviews`, `.../requested_reviewers`, `.../comments` | `list_repo_pulls`, `get_pull`, `list_pull_reviews`, `get_requested_reviewers`, `list_pull_review_comments`, `paginate_*` | `Pull requests: read` | ETag/304, `Link`; lifecycle из `draft`/`state`/`merged`/`merged_at`/`closed_at`; `requested_teams` не разрешать в пользователя без `Members` |
| Organization Projects v2 | `GET /orgs/{org}/projectsV2`, `GET .../projectsV2/{project_number}`, `.../fields`, `.../items` | `list_org_projects_v2`, `get_org_project_v2`, `list_org_project_v2_fields`, `list_org_project_v2_items`, `paginate_*` | `Projects` (organization): read | ETag/304, cursor `Link` (`before`/`after`); `archived_at` item, `content_type` включая `DraftIssue`; Draft Issues не в Issue-метриках |
| Rate limit | `GET /rate_limit` | `get_rate_limit` | нет | Вспомогательный endpoint; авторитетны заголовки ответов, не полагаться только на `/rate_limit` |
| Поиск | `GET /search/issues`, `GET /search/repositories` | `search_issues`, `search_repositories`, `paginate_*` | нет | `q` для issues обязан содержать настоящий top-level qualifier-токен `is:issue` или `is:pull-request` (не подстроку/не внутри цитаты; иначе локальная ошибка `invalid_request` до запроса; 422 от GitHub без retry); `incomplete_results` в DTO; максимум 1 000 результатов; не вызывать в фоне |
| Релизы | `GET /repos/{owner}/{repo}/releases/latest` | `get_latest_release` | public read | Только уведомление + URL; для private нужен `Contents: read` (не запрашивается); проверка — #25 |
| Contribs GraphQL | `POST /graphql`: `viewer { login contributionsCollection(from, to) { ... } }` + `rateLimit { limit remaining used resetAt cost }` | `fetch_contributions`, `graphql_query` | нет отдельного; private/internal требуют `read:user` (недоступен Apps) | Нет ETag/304; `200` с `errors` → `GraphQlOutcome::Partial`; restricted/partial не синтезировать; TTL/не polling каждую минуту |

Сознательно **не вызываются**:

- `GET /notifications*`, threads, `PUT /notifications` (Notifications API только для classic
  PAT; вне MVP, локальные 3 категории уведомлений — #22);
- `GET /users/{username}/projectsV2*` (personal Projects v2 недоступны App token);
- `GET /installation/repositories`, `/app/installations`, App JWT/installation token;
- `GET /users/{username}/events/orgs/{org}` (нужен org `Events: read`);
- `GET /orgs/{org}/issue-fields`, `GET /user/issue-fields` (отдельный permission не нужен);
- `GET /repos/{owner}/{repo}/issues/events*` (основной путь — timeline);
- `DELETE /applications/{client_id}/token|grant` (требует `client_secret`);
- Device Flow endpoints (`/login/device/code`, `/login/oauth/access_token`) — граница auth-сервиса
  (#13; хранение токенов — #12), не API-клиента;
- любые write REST (`POST`/`PUT`/`PATCH`/`DELETE`) и GraphQL `mutation`/`subscription`.

## 4. Границы Device Flow

Device Flow, refresh и rotation принадлежат auth-сервису (#13), а безопасное хранение
токенов — #12 (`crates/secure-credentials`), не API-клиенту. API-клиент получает только
уже выданный bearer token.

| Шаг | Контракт | Правила/ошибки |
|---|---|---|
| Запрос кодов | `POST https://github.com/login/device/code`, `Accept: application/json`, `Content-Type: application/x-www-form-urlencoded`, `client_id` (публичный Client ID, не App ID), опционально `scope=offline_access` | Ответ: `device_code`, `user_code`, `verification_uri` (`https://github.com/login/device`), `expires_in=900`, `interval=5`. Показывать только официальный `https://github.com/login/device`; не открывать произвольный `verification_uri`; `device_code` не логировать |
| Polling | `POST https://github.com/login/oauth/access_token` с `client_id`, `device_code`, `grant_type=urn:ietf:params:oauth:grant-type:device_code` | Не чаще `interval`; один in-flight poll на попытку. `authorization_pending` — ждать `interval`; `slow_down` — увеличить интервал на +5 с; `expired_token` — остановить и запросить новый код; `access_denied` — остановить, сообщение пользователю; `device_flow_disabled` — ошибка конфигурации без бесконечного retry; `incorrect_client_credentials`/`incorrect_device_code`/`bad_verification_code`/`unsupported_grant_type` — терминальные ошибки. Сеть/5xx — ограниченный backoff+jitter в пределах `expires_in` |
| Успех | Ответ: `access_token` (`ghu_...`), `token_type: bearer`, `scope: ""`, при expiring token: `expires_in: 28800`, `refresh_token` (`ghr_...`), `refresh_token_expires_in: 15897600` | Не логировать токены; сохранять только в системном хранилище секретов; корректно обрабатывать ответ без `expires_in`/`refresh_token` |
| Refresh | `POST https://github.com/login/oauth/access_token` с `client_id`, `grant_type=refresh_token`, `refresh_token`; `client_secret` **не требуется** для Device Flow token | Single-flight; ротация инвалидирует старую пару; атомарная запись в keychain; `bad_refresh_token`/истечение/отзыв → re-auth с сохранением кеша и настроек |
| Re-auth / отзыв | Новый Device Flow при `401`/истечении refresh/отзыве в GitHub UI | На `401` — максимум одна попытка refresh, затем `ReauthRequired`; серия `401` не создаёт 401-цикл; app-side revoke не вызывается |
| Disconnect | Явное действие пользователя | Удалить токены локально через `SecretStore` (#12), отменить in-flight запросы, остановить таймеры; account-scoped данные удаляются по правилам #11/#13/#15 (FR-STORE-5) |

Токены и `client_id`/`client_secret`: client secret и private key физически отсутствуют в
приложении/репозитории; токены — только в системном хранилище секретов, с `zeroize` и
redacted `Debug`; в тестах — только синтетические значения. Все live-проверки Device
Flow/refresh/rotation/revoke (L-01..L-03, L-10, L-11) — `PENDING-LIVE`.

Хранение токенов (#12, `crates/secure-credentials`, [secret-store.md](../security/secret-store.md))
реализовано как одна версионированная запись на аккаунт в native OS keychain (macOS Keychain
Services, Windows Credential Manager, Linux Secret Service) с ключом по числовому GitHub user
id, без plaintext fallback и без mock-store в release. `GitHubCredentials` не реализует
`Serialize`/`Deserialize` (токены не попадают в конфиг/UI/кеш/IPC), `Debug` редактирует
токены, `Drop` вызывает `zeroize`; ошибки хранилища используют стабильные коды
`secret_store_*` и не содержат секретов.

## 5. DTO и ошибки

### 5.1. DTO

DTO десериализуются толерантно: отсутствующие/необязательные поля остаются `None`/пустыми
коллекциями, неизвестные поля игнорируются, неизвестные enum-значения маппятся в `Unknown`
(`ProjectV2ContentType`, `ContributionLevel`). Даты/время — строки в формате GitHub
(RFC 3339), не преобразуются в локальное время на уровне DTO.

| DTO | Назначение / ключевые поля |
|---|---|
| `GitHubUser`, `SimpleUser` | Профиль и краткий пользователь: `login`, `id`, `node_id`, `avatar_url`, `html_url`, `name`, `bio`, `public_repos`, `total_private_repos` (optional), `type` → `account_type` |
| `Installation`, `InstallationsPage`, `InstallationRepositoriesPage` | `total_count`, `installations[]`, `repository_selection`, `repositories[]`, `permissions`, `account` |
| `Repository`, `RepositoryPermissions` | `id`, `node_id`, `full_name`, `private`, `owner`, `visibility`, `pushed_at`, `updated_at`, `permissions`, `topics` |
| `GitHubEvent` | `id`, `type` → `event_type`, `actor`, `repo`, `payload`, `public`, `created_at` |
| `Issue`, `IssueFieldValue`, `IssueFieldOption` | `number`, `title`, `state`, `assignees`, `labels`, `milestone`, `created_at`, `updated_at`, `closed_at`, `pull_request` (маркер PR), `issue_field_values[]` (`issue_field_name`, `data_type`, `single_select_option`) |
| `TimelineEvent` | `id`, `node_id`, `event`, `actor`, `created_at`, `assignee`, `requested_reviewer`, `requested_team`, `state`, `source`; неизвестные поля сохраняются в `extra` |
| `IssueComment` | `id`, `node_id`, `body`, `user`, `created_at`, `updated_at`, `html_url` |
| `PullRequest`, `PullRequestReview`, `RequestedReviewers`, `PullRequestComment` | `state`, `draft`, `merged`, `merged_at`, `closed_at`, `requested_reviewers`, `requested_teams`, `head`/`base` (`ref` → `ref_name`), reviews (`state`, `submitted_at`, `user`, `commit_id`, `body`) |
| `ProjectV2`, `ProjectV2Field`, `ProjectV2Item`, `ProjectV2ContentType` | `title`, `number`, `state`, `public`, `owner`; поля `data_type`, `options[]` (`RichText` = строка или `{raw, html}`); item `content_type` (`Issue`/`PullRequest`/`DraftIssue`/`Unknown`), `archived_at`, `fields[]` |
| `SearchResult<T>` | `total_count`, `incomplete_results`, `items[]` (для issues/repositories) |
| `RateLimitOverview`, `RateLimitInfo`, `GraphQlRateLimit` | `resources.{core,search,graphql,extra}`, `limit`, `remaining`, `used`, `reset`; GraphQL: `resetAt`, `cost` |
| `Release` | `tag_name`, `html_url`, `body`, `published_at`, `prerelease`, `draft` |
| `ContributionsData`, `ContributionCalendar`, `ContributionDay`, `ContributionLevel` | `viewer.login`, `contributionCalendar.totalContributions`, `weeks[].contributionDays[]` (`date`, `contributionCount`, `contributionLevel` → `Unknown` при неизвестном), `contributionYears`, restricted-флаги, `rateLimit` |

Транспортные/результирующие обёртки:

- `FetchOutcome<T>`: `Modified { data, meta }` (2xx с телом) или `NotModified { meta }` (304 —
  тело не заменяется; использовать кеш). `meta: ResponseMeta` содержит `status`, `etag`,
  `last_modified`, `poll_interval`, `links { next, prev, first, last }`, `retry_after`,
  `rate_limit`, `api_version_selected`, `request_id`, `not_modified`.
- `GraphQlOutcome<T>`: `Complete { data, rate_limit }` или `Partial { data: Option<T>,
  errors, rate_limit }`; `Partial` не считается полным успехом.
- `Paginator<T>` (`T: PagePayload`): постраничная выдача `FetchOutcome<T>` по
  `Link rel="next"` с проверкой origin/циклов, лимитами `max_pages`/`max_items` и
  признаком `is_truncated()`.

### 5.2. Ошибки

В крейте #14 ошибка — типизированный enum `GitHubError` с `kind() -> ErrorKind`,
`is_retryable()` и `retry_at()`:

| `ErrorKind` | Причина | Retryable | Ожидаемое состояние/fallback |
|---|---|---|---|
| `network` | Нет соединения/DNS/TLS/обрыв | да | Показать кеш; backoff; возобновить при сети |
| `timeout` | Таймаут запроса | да | Кеш/ненавязчивый индикатор; backoff |
| `authentication` | `401`/невалидный/отозванный токен | нет | Одна попытка refresh в auth-слое, затем re-auth; кеш сохранить |
| `permission_denied` | `403` permission/`X-Accepted-GitHub-Permissions` | нет | Capability недоступна; partial/«Нет данных» |
| `not_found` | `404` (нет доступа/не установлено/не найдено) | нет | Скрыть/negative cache; не путать с пустым списком |
| `gone` | `410` (удалённый ресурс/версия API) | нет | Пометить stale/удалить validator |
| `validation` | `400`/`422` (например, `422` от GitHub для issues-search; локальная проверка qualifier даёт `invalid_request`) | нет | Исправить запрос/пустое состояние; не retry |
| `rate_limited` | `403`/`429` primary/secondary | да (по `retry_at`) | Пауза до `retry_at`/`Retry-After`/reset; не «долбить» |
| `server` | `5xx` после ограниченных retry | да | Backoff+jitter; кеш сохранить |
| `graph_ql` | GraphQL `200` с `errors` без usable data | нет | Partial/«Нет данных»; не считать полным успехом |
| `cancelled` | Отмена запроса/завершение приложения | нет | Не менять состояние/кеш |
| `invalid_request` | Некорректный локальный запрос (mutation, плохой URL/search) | нет | Ошибка разработки/валидации |
| `invalid_response` | Некорректный JSON/Link/ответ | нет | Ограничение/ошибка без retry |
| `unexpected_status` | Прочий неожиданный HTTP-статус | нет | Ошибка без retry |

Гарантии формы ошибок: `endpoint` — метод и полный URL настроенного API base без query string,
fragment и userinfo (для ошибок цикла пагинации — `GET <path>`); `message`
редактируется (`[REDACTED]` для известного токена, `Bearer ...`/`token ...` и префиксов
`ghu_`/`ghr_`/`ghs_`/`gho_`/`ghp_`/`github_pat_`) и обрезается до 512 символов; токены,
заголовки авторизации и сырые тела запросов не сохраняются. Для передачи на границу
backend допустима нейтральная нормализованная форма (не привязана к runtime/IPC;
значения `kind` — `snake_case` имени `ErrorKind`; `endpoint`, `status`,
`accepted_permissions`, `resource`, `retry_at` присутствуют только когда применимы):

```json
{
  "kind": "permission_denied",
  "message": "<redacted>",
  "endpoint": "GET https://api.github.com/repos/{owner}/{repo}/issues",
  "status": 403,
  "retryable": false,
  "retry_after_ms": null,
  "retry_at": null,
  "resource": null,
  "accepted_permissions": "issues"
}
```

GraphQL-ошибки: `200` с `errors` и `rateLimit.remaining=0`/ошибкой rate limit →
`RateLimited`; `200` с `errors` и частичным `data` → `GraphQlOutcome::Partial`; `200` с
`errors` без `data` → `GitHubError::GraphQl`; `401` с insufficient permissions →
`PermissionDenied`, иначе `Authentication`; `403` с признаками rate limit → `RateLimited`,
иначе `PermissionDenied`.

## 6. Pagination, ETag и rate limits

### 6.1. Пагинация

- Использовать только `Link` (`rel="next"`) из ответа; вручную URL страниц не собирать.
  Поддерживаются page-пагинация и cursor-пагинация (`before`/`after`) Projects v2.
- Проверять, что next URL остаётся на origin настроенного API base; обнаружение цикла и
  лимиты `max_pages` (по умолчанию 100) / `max_items` (по умолчанию 10 000) останавливают
  обход без бесконечного цикла; `is_truncated() == true` сигнализирует об обрезке. При
  временной ошибке загрузки страницы `next_url`/`seen` не сдвигаются, повторный
  `next_page()` повторяет запрос.
- При `304` использовать `Link`/`X-Poll-Interval` из кеша, если ответ их не прислал;
  `Paginator` продолжает обход по сохранённым связям.
- Поиск ограничен 1 000 результатов; `incomplete_results` сохраняется в DTO и трактуется
  как неполнота, а не полный успех.

### 6.2. ETag и условные запросы

- Ключ validator-кеша: `"{namespace}|{auth|anon}|{canonical_url}"`; query-параметры
  сортируются, fragment отбрасывается. Namespace различает аккаунты; public и
  authenticated кеши не смешиваются.
- При наличии `ETag`/`Last-Modified` отправляются `If-None-Match`/`If-Modified-Since`.
  `304` возвращает `FetchOutcome::NotModified`, не заменяет данные и сохраняет
  `ETag`/`Last-Modified`/`Link`/`X-Poll-Interval`; `404`/`410` удаляют validator.
- GraphQL не имеет ETag/304: кеширование только по TTL/`updatedAt` на стороне вызывающего
  слоя; conditional-заголовки для GraphQL не отправляются.
- `ValidatorStore` подменяемый (in-memory по умолчанию, SQLite — #15).

### 6.3. Rate limits, backoff и отмена

- Авторитетны заголовки `x-ratelimit-limit/remaining/used/reset/resource` (ресурсы `core`,
  `search`, `graphql`, ...), раздельно по ресурсам; `Retry-After` — секунды или HTTP-date.
  `GET /rate_limit` вспомогательный; GraphQL body `rateLimit` — fallback, не перекрывает
  более свежие заголовки, кроме случая исчерпания.
- Primary лимит: `remaining = 0` → пауза до `reset`; secondary: `Retry-After`, иначе
  минимум 60 с + экспоненциальный backoff+jitter. `RetryPolicy` по умолчанию:
  `max_retries = 3`, `base_delay = 1 с`, `max_delay = 60 с`, `max_retry_wait = 120 с`,
  jitter включён. Ожидание дольше `max_retry_wait` не блокирует запрос, а возвращается как
  `RateLimited { retry_at }`; tracker глобально/по ресурсу блокирует последующие запросы до
  `retry_at` без «долбёжки».
- Таймауты по умолчанию: REST 30 с, GraphQL 30 с. Отмена (`cancel_all`/per-request
  `CancellationToken`) прерывает transport, ожидание ответа и sleep между retry; при
  shutdown новые запросы не стартуют.
- Планировщик (#16) обязан учитывать `ResponseMeta::poll_interval` (`X-Poll-Interval`),
  `rate_limit_snapshot`, `retry_at`, не создавать дубли in-flight на категорию/endpoint и
  не опрашивать search/GraphQL contributions в фоне каждую минуту.

### 6.4. Классификация ответов

| Ответ | Результат/поведение |
|---|---|
| `2xx` | Успех; сохранить метаданные/validator, обновить rate tracker |
| `304` | `NotModified`; тело не заменяется; не ошибка |
| `401` | `Authentication`; одна попытка refresh в auth-слое; без retry-цикла |
| `403` permission | `PermissionDenied`; без retry; `accepted_permissions` при наличии |
| `403`/`429` rate limit | `RateLimited`; пауза/backoff по правилам 6.3 |
| `404` | `NotFound`; без retry; удалить validator; negative cache на уровне #15/#16 |
| `410` | `Gone`; без retry; удалить validator; stale/removed |
| `400`/`422` | `Validation`; без retry |
| `5xx`/timeout/network | `Server`/`Timeout`/`Network`; ограниченные retry с backoff+jitter |
| GraphQL `200`+`errors`/partial | `GraphQlOutcome::Partial` или `GitHubError::GraphQl`/`RateLimited`; не полный успех |
| Отмена | `Cancelled`; состояние/кеш не меняются |

## 7. Ожидания mock transport и контрактных тестов

### 7.1. Инструменты и общие правила

В `crates/github-api-client` (#14) уже есть `MockTransport`, `FakeTime`, `FixedJitter`,
`StaticTokenProvider` и тесты `tests/mock_transport_tests.rs` /
`tests/http_server_tests.rs`. Любые новые mock-тесты обязаны:

- работать без сети и без реальных credentials; использовать синтетический токен
  (`test-access-token`/плейсхолдер) и локальный mock HTTP server/`MockTransport`;
- проверять method/path/query и заголовки: `Authorization: Bearer ...` (не `token`),
  `Accept: application/vnd.github+json`, `X-GitHub-Api-Version: 2026-03-10`, непустой
  `User-Agent`, `If-None-Match`/`If-Modified-Since` при наличии validator, а для GraphQL —
  `Content-Type: application/json`;
- использовать `FakeTime` для backoff/`Retry-After`/`X-Poll-Interval` и `FixedJitter` для
  детерминированного backoff; проверять, что sleep не выполняется дольше нужного и что
  отмена прерывает ожидание;
- проверять журнал запросов: отсутствие write REST, GraphQL `mutation`/`subscription`,
  `/notifications*`, personal `/users/{username}/projectsV2*`,
  `/installation/repositories`, `/app/installations`, `/orgs/{org}/issue-fields`,
  `/user/issue-fields`, `DELETE /applications/...`;
- проверять отсутствие токена в URL, DTO, ошибках, логах, `Debug`-выводе и кеше; на
  `MockTransport` пустая очередь возвращает transport-ошибку, а не сетевой запрос;
  `clear()`/`requests()` позволяют изолировать сценарии.

### 7.2. Минимальные mock-сценарии по контрактам

| Contract | Обязательные mock-сценарии/проверки |
|---|---|
| `C-AUTH-01` | `POST /login/device/code` 200 с `device_code`/`user_code`/`verification_uri`/`expires_in`/`interval`; 404/5xx/таймаут; отсутствие секретов в запросе/логах; `device_code` не логируется |
| `C-AUTH-02` | Polling: `authorization_pending`, `slow_down` (+5 с), `expired_token`, `access_denied`, `device_flow_disabled`, `incorrect_*`/`bad_verification_code`/`unsupported_grant_type`; успех с `ghu_...`/refresh/expires и без них; fake clock; один in-flight; отмена; нет `client_secret` |
| `C-AUTH-03` | Refresh: новая пара, ротация (старый refresh недействителен), single-flight, атомарная запись, `bad_refresh_token` → re-auth, без `client_secret`, ограниченный retry 5xx |
| `C-AUTH-04` | Нет вызова `DELETE /applications/...`; Disconnect удаляет ключи/останавливает запросы; 401 → re-auth без потери кеша; в конфиге/бинаре нет client secret |
| `C-AUTH-05` | `/user/installations` (User+Org, permissions, repository_selection, пагинация, пустой список → install prompt, 304/401/403) и `/user/installations/{id}/repositories` (private/public, pagination, 403/404) |
| `C-PROF-01` | `/user` и `/users/{username}`: 200 fixtures, опциональный `total_private_repos`, 304, 401, 403, 404; счётчики не выдумываются |
| `C-REPO-01` | `/user/repos`, `/users/{name}/repos`, `/orgs/{org}/repos`, `/repos/{owner}/{repo}`: Link-пагинация, `private`/owner, `pushed_at`/`updated_at`, 301/304/403/404/422, отсутствие утечки private |
| `C-REPO-02` | Repo events: 200, ETag/`If-None-Match` → 304, `X-Poll-Interval`, пустой массив, 403/404; 304 не заменяет данные |
| `C-ISSUE-01` | `/issues`, `/orgs/{org}/issues`, `/repos/.../issues`, `GET .../issues/{n}`: фильтры `filter`/`state`/`since`, PR-маркер `pull_request`, `issue_field_values`, пагинация, 304/301/404/410/422 |
| `C-ISSUE-02` | Timeline: `assigned`/`unassigned`/`closed`/`reopened`/`review_requested`/`review_request_removed`/`reviewed`/`mentioned`/`commented`, `node_id`, пагинация, 400/404/410 |
| `C-ISSUE-03` | Issue comments: `since` (repo-wide также `sort`/`direction`), пагинация, body с `@viewer` и без, 404/422; ошибка не ломает остальные категории |
| `C-ISSUE-04` | Priority из `issue_field_values` (`single_select`) и project `fields[]`; отсутствие/переименование/неоднозначность/Restricted → нейтрально; никаких запросов к `issue-fields` definitions |
| `C-PR-01` | Pulls list/get: draft/open/merged/closed, `state`/`draft`/`merged`/`merged_at`/`closed_at`, пагинация, 304/404/406/422/500/503; PR не смешиваются с Issue-метриками |
| `C-PR-02` | Reviews (`APPROVED`/`CHANGES_REQUESTED`/`COMMENTED`/`DISMISSED`/`PENDING`), requested reviewers (`users[]`/`teams[]`), review comments; team requests не разрешаются в пользователя; дедуп по id |
| `C-PROJ-01` | Org Projects v2 list/get/fields/items: cursor `before`/`after`, `state`, `public`, `options[]`, `content_type` (Issue/PR/DraftIssue), `archived_at`, `fields[]`, 304/401/403, cursor без потерь/дублей |
| `C-PROJ-02` | Personal Projects endpoints отсутствуют в клиенте; журнал запросов не содержит `/users/.../projectsV2`; mock 401/403/404 трактуется как unavailable/«Нет данных» |
| `C-ACT-01` | Events fixtures, ETag/304, `X-Poll-Interval`, Link, лимит 300/30d, 401/403/503; не real-time и не единственный источник уведомлений |
| `C-ACT-02` | GraphQL contributions: complete, partial `errors`, unknown level → `Unknown`, restricted flags, 401/403/502/504, `rateLimit` body/headers; нет ETag/conditional-заголовков |
| `C-SRCH-01` | Search issues/repos: настоящий top-level `is:issue`/`is:pull-request` (не подстрока/цитата), `mentions:USER`, локальная ошибка `invalid_request` без qualifier и 422 без retry, `incomplete_results`, 403/429, Link, search rate headers |
| `C-NOTIF-01` | Журнал не содержит `/notifications*` и write-запросов; только 3 локальные категории, dedup по стабильным ID, baseline, лимит ≤1 системного уведомления на объект за 10 минут (fake clock 9:59/10:00/10:01) |
| `C-RATE-01` | 403 primary (`remaining=0`/reset), 403/429 secondary (`Retry-After` seconds/HTTP-date), 5xx/502/504, 304 auth/anon, независимые `x-ratelimit-resource`, `/rate_limit` DTO, backoff+jitter, отсутствие бесконечных retry |
| `C-GQL-01` | 200 data, 200 data+errors partial, 200 rate-limit, 401 auth vs permissions, 403 rate limit, 502/504 (server) и timeout, `rateLimit.cost/remaining/resetAt`, mutation/subscription guard, нет ETag |
| `C-REL-01` | `GET /repos/{owner}/{repo}/releases/latest`: 200/404/403/429, public read без auth; только уведомление + URL, без автоскачивания/установки/перезапуска; проверка вне 60-сек sync (#25) |

### 7.3. Live-граница

Все сценарии раздела 7 выполняются на mock transport/mock HTTP server без реального
GitHub. Live-проверки `L-01..L-16` (Device Flow, refresh/rotation/revoke, private/org
coverage, Projects v2, три категории уведомлений, authenticated 304/rate limits/search/API
version/keychain, releases) остаются `PENDING-LIVE` по PRD §14.5 / отчёту #6 и не входят в
PR CI; до их выполнения соответствующие возможности не считаются подтверждёнными. Исключение
по уже влитому #12: macOS Keychain live-check выполнен и зафиксирован в
[secret-store.md](../security/secret-store.md) §7; Windows/Linux keychain остаются
`PENDING-LIVE`/QA-матрица (#25/#27).
