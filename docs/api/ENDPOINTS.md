# GitHub API endpoints, используемые клиентом #14

Документ фиксирует read-only поверхность `crates/github-api-client` в соответствии
с PRD (разделы 6, 15), feasibility report #6 (разделы 4, 8, 9) и Vikunja #14.

Общие правила для всех REST-запросов:

- `Authorization: Bearer <GitHub App user access token>` (не `token`), если токен
  передан; для публичных данных допустим анонимный режим без заголовка.
- `Accept: application/vnd.github+json`.
- `X-GitHub-Api-Version: 2026-03-10`.
- непустой `User-Agent`.
- Только `GET`; GraphQL — только read-only `POST /graphql` с `query` (мутации и
  подписки отклоняются клиентом до отправки).
- `ETag`/`Last-Modified` + `If-None-Match`/`If-Modified-Since` для REST GET;
  `304` не заменяет данные; `Link`/`X-Poll-Interval`/rate headers сохраняются.
- Пагинация только по `Link` header (`rel="next"`), с проверкой origin и
  защитой от циклов/лимитов.

## Используемые endpoints

| # | Метод / endpoint | Метод клиента | Permission (min) | Пагинация | Conditional / особенности |
|---|---|---|---|---|---|
| A5 | `GET /user/installations` | `list_user_installations`, `paginate_user_installations` | нет (AUTH; user token) | `Link` (page) | ETag/304; ответ `{total_count, installations[]}`; пустой список → install prompt (домен) |
| A6 | `GET /user/installations/{installation_id}/repositories` | `list_installation_repositories`, `paginate_installation_repositories` | `Metadata: read` | `Link` (page) | ETag/304; ответ `{total_count, repository_selection, repositories[]}`; `/installation/repositories` не используется |
| A7 | `GET /user` | `get_authenticated_user` | нет (AUTH) | — | ETag/304; `total_private_repos` может отсутствовать → не выдумывать |
| A8 | `GET /users/{username}` | `get_user` | нет (public read) | — | ETag/304; работает анонимно; 404 → NotFound |
| A9 | `GET /rate_limit` | `get_rate_limit` | нет (AUTH/PUB) | — | ETag/304; вспомогательный, authoritative — заголовки ответов; не считать primary-лимит |
| R1 | `GET /user/repos` | `list_user_repositories`, `paginate_user_repositories` | `Metadata: read` | `Link` (page) | ETag/304; `visibility`/`affiliation`/`type`/`sort`/`direction` |
| R2 | `GET /users/{username}/repos` | `list_user_repositories_for`, `paginate_user_repositories_for` | `Metadata: read` | `Link` (page) | ETag/304; public read возможен без auth |
| R3 | `GET /orgs/{org}/repos` | `list_org_repositories`, `paginate_org_repositories` | `Metadata: read` | `Link` (page) | ETag/304; private/org — после установки/доступа |
| R4 | `GET /repos/{owner}/{repo}` | `get_repository` | `Metadata: read` | — | ETag/304; 301 обрабатывается redirect policy транспорта; 403/404 → typed error |
| R5/E3 | `GET /repos/{owner}/{repo}/events` | `list_repo_events`, `paginate_repo_events` | `Metadata: read` | `Link` (page) | ETag/304; `X-Poll-Interval` в `ResponseMeta::poll_interval`; 300 событий/30 дней (домен) |
| E1 | `GET /users/{username}/events` | `list_user_events`, `paginate_user_events` | нет (public read; private — live) | `Link` (page) | ETag/304; `X-Poll-Interval`; не используется как основной источник уведомлений |
| E2 | `GET /users/{username}/received_events` | `list_received_events` | нет | `Link` (page) | ETag/304; `X-Poll-Interval` |
| I1 | `GET /issues` | `list_issues`, `paginate_issues` | нет (для private — установка + `Issues: read`) | `Link` (page) | `filter=assigned|created|mentioned|...`, `state`, `since`; возвращает Issues и PR — фильтровать по `pull_request` на домене |
| I2 | `GET /orgs/{org}/issues` | `list_org_issues`, `paginate_org_issues` | нет (аналогично I1) | `Link` (page) | ETag/304; org issues только доступных org |
| I3 | `GET /repos/{owner}/{repo}/issues` | `list_repo_issues`, `paginate_repo_issues` | `Issues: read` | `Link` (page) | ETag/304; `issue_field_values` уже в Issue (Priority); PR исключать по `pull_request` |
| I4 | `GET /repos/{owner}/{repo}/issues/{issue_number}` | `get_issue` | `Issues: read` | — | ETag/304; 404/410 → unavailable/removed (без retry) |
| I5 | `GET /repos/{owner}/{repo}/issues/{issue_number}/timeline` | `list_issue_timeline`, `paginate_issue_timeline` | `Issues: read` или `Pull requests: read` | `Link` (page) | ETag/304; события `assigned`, `mentioned`, `review_requested`, ...; `node_id` для дедупа |
| I6 | `GET /repos/{owner}/{repo}/issues/{issue_number}/issue-field-values` | `list_issue_field_values`, `paginate_issue_field_values` | `Issues: read` | `Link` (page) | Только fallback: значения обычно уже в `issue_field_values` Issue; отдельный permission `Issue Fields` не нужен/не запрашивается |
| I7 | `GET /repos/{owner}/{repo}/issues/comments` | `list_repo_issue_comments`, `paginate_repo_issue_comments` | `Issues: read` или `Pull requests: read` | `Link` (page) | ETag/304; `since`/`sort`/`direction`; комментарии не отдельная категория уведомлений |
| I8 | `GET /repos/{owner}/{repo}/issues/{issue_number}/comments` | `list_issue_comments`, `paginate_issue_comments` | `Issues: read` или `Pull requests: read` | `Link` (page) | ETag/304; `since` |
| P1 | `GET /repos/{owner}/{repo}/pulls` | `list_repo_pulls`, `paginate_repo_pulls` | `Pull requests: read` | `Link` (page) | ETag/304; `state`, `head`, `base`, `sort`, `direction` |
| P2 | `GET /repos/{owner}/{repo}/pulls/{pull_number}` | `get_pull` | `Pull requests: read` | — | ETag/304; lifecycle из `draft`/`state`/`merged`/`merged_at`/`closed_at` |
| P3 | `GET /repos/{owner}/{repo}/pulls/{pull_number}/reviews` | `list_pull_reviews`, `paginate_pull_reviews` | `Pull requests: read` | `Link` (page) | ETag/304; состояния `APPROVED`/`CHANGES_REQUESTED`/... как строки (неизвестные — нейтрально) |
| P4 | `GET /repos/{owner}/{repo}/pulls/{pull_number}/requested_reviewers` | `get_requested_reviewers` | `Pull requests: read` | — | ETag/304; ответ `{users[], teams[]}`; team requests не разрешаются в пользователя без `Members` |
| P5 | `GET /repos/{owner}/{repo}/pulls/{pull_number}/comments` | `list_pull_review_comments`, `paginate_pull_review_comments` | `Pull requests: read` | `Link` (page) | ETag/304; `since`/`sort`/`direction`; без отдельной категории уведомлений |
| J1 | `GET /orgs/{org}/projectsV2` | `list_org_projects_v2`, `paginate_org_projects_v2` | `Projects` (organization): read | `Link` (cursor `before`/`after`) | ETag/304; ответ — массив; `q`/`before`/`after`/`per_page`; archived mapping (`state=closed` / item `archived_at`) — #17/#19 |
| J2 | `GET /orgs/{org}/projectsV2/{project_number}` | `get_org_project_v2` | `Projects` (organization): read | — | ETag/304; ответ — объект |
| J3 | `GET /orgs/{org}/projectsV2/{project_number}/fields` | `list_org_project_v2_fields`, `paginate_org_project_v2_fields` | `Projects` (organization): read | `Link` (cursor) | ETag/304; массив; `options[].name` поддерживает `{raw, html}` и строку (`RichText`) |
| J4 | `GET /orgs/{org}/projectsV2/{project_number}/items` | `list_org_project_v2_items`, `paginate_org_project_v2_items` | `Projects` (organization): read | `Link` (cursor) | ETag/304; `q`/`fields`/`before`/`after`/`per_page`; `content_type` (`DraftIssue` и др.), `archived_at`, `fields[]` |
| E4 | `POST /graphql` (только `query`) | `fetch_contributions`, `graphql_query` | нет отдельного (AUTH; private contributions требуют `read:user` — недоступно App) | cursor внутри query — на домене | Нет ETag/304; `Authorization: Bearer`, `Content-Type: application/json`; partial `200` + `errors` → `GraphQlOutcome::Partial`; `rateLimit` body/headers; мутации отклоняются |
| E5 | `GET /search/issues` | `search_issues`, `paginate_search_issues` | нет (результаты ограничены доступом токена) | `Link` (page, max 1000) | ETag/304; `q` обязан содержать настоящий qualifier-токен `is:issue` или `is:pull-request` (не часть строки/цитаты; локальная проверка до запроса; 422 не ретраится); `incomplete_results` в DTO; не вызывать в фоне |
| E6 | `GET /search/repositories` | `search_repositories`, `paginate_search_repositories` | нет (public read) | `Link` (page, max 1000) | ETag/304; `incomplete_results`; не вызывать в фоне каждую минуту |
| X3 | `GET /repos/{owner}/{repo}/releases/latest` | `get_latest_release` | public read; для private нужен `Contents: read` (не запрашивается) | — | ETag/304; только уведомление + URL, без автоскачивания/установки; проверка в #25 |

## Endpoints, которые клиент сознательно НЕ вызывает

| Endpoint / группа | Причина |
|---|---|
| `GET /notifications`, `/notifications/threads/*`, `PUT /notifications`, mark-read | Notifications API только для classic PAT; с GitHub App token недоступен; feed вне MVP; локальные 3 категории — #22 |
| `GET /users/{username}/projectsV2*` | Personal Projects v2 недоступно для GitHub App UAT/IAT/fine-grained PAT; fallback «Нет данных»; PAT не добавляется |
| `GET /installation/repositories`, `/app/installations`, App JWT | Требуют installation token/private key; используется `/user/installations` + `/user/installations/{id}/repositories` |
| `GET /users/{username}/events/orgs/{org}` | Требует org permission `Events: read` (не входит в минимальную матрицу) |
| `GET /orgs/{org}/issue-fields`, `/user/issue-fields` | Требуют отдельный permission `Issue Fields`; Priority берётся из `issue_field_values` Issue / project item `fields[]` |
| `GET /repos/{owner}/{repo}/issues/events*` | Не основной путь; timeline покрывает review-события |
| `DELETE /applications/{client_id}/token`, `/grant` | Требуют client secret; app-side revoke не вызывается; Disconnect — локальный (#12/#13) |
| `POST https://github.com/login/device/code`, `/login/oauth/access_token` (device/refresh) | Device Flow/refresh — задача #13, не #14; client secret не используется |
| Любые write REST (`POST`/`PUT`/`PATCH`/`DELETE` к REST, GraphQL `mutation`) | MVP read-only (SEC-1); UI открывает объект в браузере |

## Контракты mock/integration (связь с feasibility §9)

| Контракт | Покрытие в #14 |
|---|---|
| `C-AUTH-05` | `list_user_installations`/`paginate_user_installations`, `list_installation_repositories`/`paginate_installation_repositories`, типы `Installation`, `InstallationsPage`, `InstallationRepositoriesPage` |
| `C-PROF-01` | `get_authenticated_user`, `get_user`, `GitHubUser`, 304/401/404/403/parse-error тесты |
| `C-REPO-01` | `get_repository`, `list_*_repositories`, `Repository`, 403/404/ETag/пагинация |
| `C-REPO-02`/`C-ACT-01` | `list_repo_events`, `list_user_events`, `list_received_events`, `GitHubEvent`, `X-Poll-Interval`, ETag/304 |
| `C-ISSUE-01` | `list_issues`, `list_org_issues`, `list_repo_issues`, `get_issue`, `Issue`, `IssueFieldValue`, PR-маркер `pull_request` |
| `C-ISSUE-02` | `list_issue_timeline`, `TimelineEvent` (`assigned`/`mentioned`/`review_requested`/...) |
| `C-ISSUE-03` | `list_repo_issue_comments`, `list_issue_comments`, `IssueComment` |
| `C-ISSUE-04` | `issue_field_values` в `Issue`, `single_select_option`, fallback `issue-field-values` |
| `C-PR-01` | `list_repo_pulls`, `get_pull`, `PullRequest` |
| `C-PR-02` | `list_pull_reviews`, `get_requested_reviewers`, `list_pull_review_comments`, `RequestedReviewers` |
| `C-PROJ-01` | `list_org_projects_v2`, `get_org_project_v2`, `list_org_project_v2_fields`, `list_org_project_v2_items`, cursor `Link`, `ProjectV2*`; `archived_at`, `DraftIssue`, single-select fields |
| `C-PROJ-02` | Методы personal Projects отсутствуют; тесты проверяют, что клиент не обращается к `/users/.../projectsV2` |
| `C-ACT-02` | `fetch_contributions`, `CONTRIBUTIONS_QUERY`, `ContributionsData`, partial errors, restricted flags, `rateLimit`; unknown level → `Unknown` |
| `C-SRCH-01` | `search_issues`, `search_repositories`, qualifier check, `SearchResult.incomplete_results`, search rate resource |
| `C-NOTIF-01` | Методы `/notifications*` отсутствуют; тесты журнала не содержат `/notifications` |
| `C-RATE-01` | `RateLimitTracker`, 403 primary reset, 429/403 secondary Retry-After (seconds/HTTP-date), fallback 60 с + backoff+jitter, `/rate_limit` DTO, независимые ресурсы |
| `C-GQL-01` | `graphql_query`, partial `200`, rate-limit `200`/`403`, 401 auth vs permission, mutation guard, отсутствие ETag |
| `C-REL-01` | `get_latest_release`, `Release`; проверка запуска/24 ч — #25 |

## Ограничения и `PENDING-LIVE`

- Все проверки #14 выполнены против mock transport / mock HTTP server; реальные
  credentials и live GitHub не использовались.
- Live-поведение (`L-01..L-16`, в т.ч. authenticated 304, shared 5,000 REST /
  5,000 GraphQL points/hour, search 30/min, Projects v2 с UAT, private/org
  coverage, rate headers) остаётся `PENDING-LIVE` по PRD 14.5 / отчёту #6.
- Клиент не реализует refresh/re-auth: при `401` возвращается
  `GitHubError::Authentication`, а #13/#16 должны выполнить refresh/re-auth без
  401-цикла и сохранить кеш.
- Отрицательный кеш `404` и TTL-кеш GraphQL — ответственность #15/#16; #14
  предоставляет `ErrorKind`, `ValidatorStore` и метаданные ответа.
