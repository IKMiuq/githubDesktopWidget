# github-auth (Vikunja #13)

Сервис авторизации GitHub App Device Flow для GitHub Desktop Widget. Реализует
backend-часть задачи #13 по PRD (FR-AUTH-1..6, AC-AUTH-1..7, SEC-3),
ADR-001 (раздел 2.1, модуль `auth`, раздел 6) и контрактам #6A
(`docs/api/API-CONTRACTS.md`, C-AUTH-01..04).

Крейт не зависит от Tauri/Svelte и не содержит IPC/UI-слоя. Он переиспользует:

- **#14 `github-api-client`** — `GitHubClient::get_authenticated_user` для
  проверки авторизованного пользователя (`GET /user`) перед сохранением
  credentials, общий `Transport`/`TimeSource`/`JitterSource`/`RetryPolicy`,
  `SecretString` и `TokenProvider` (без дублирования API-клиента и DTO);
- **#12 `secure-credentials`** — единственное хранилище токенов через
  `SecretStore`/`GitHubCredentials` (без plaintext-fallback и без второго
  keychain-хранилища);
- **#6A контракты** — точные OAuth endpoints/параметры Device Flow и refresh,
  официальный `https://github.com/login/device`, коды ошибок и границы
  безопасности;
- **#11 settings/UI State** — не изменяется и не используется для секретов:
  `config.json`/`ui-state.json` не получают auth-полей, `device_code`,
  `user_code` или токенов. Постоянное несекретное состояние интерфейса и
  каталог аккаунта остаются в существующих слоях (#11/#15); сервис хранит
  только эфемерное состояние текущего процесса и credentials в OS keychain.

## Что реализовано

- **Device Flow initiation** (`POST /login/device/code`): публичный `client_id`
  (не App ID), `Accept: application/json`, form-urlencoded, опциональный
  `scope=offline_access` (не расширяет permissions); `client_secret` отсутствует
  в модели запроса.
- **Публичный prompt**: `user_code` + всегда официальный
  `https://github.com/login/device`; произвольный `verification_uri` из ответа
  GitHub игнорируется и не возвращается в UI/статус.
- **Polling** (`POST /login/oauth/access_token`, `grant_type=urn:ietf:params:oauth:grant-type:device_code`):
  один in-flight poll (`try_lock`/single-flight), соблюдение `interval`,
  `authorization_pending`, `slow_down` (+5 с к интервалу; обновляется в
  `DeviceFlowPrompt`), `expires_in` deadline с ограничением sleep остатком окна,
  `expired_token`, `access_denied`, `device_flow_disabled`,
  `incorrect_client_credentials`, `incorrect_device_code`/`bad_verification_code`,
  `unsupported_grant_type`, прочие OAuth-ошибки — терминальные с понятным
  состоянием; сеть/5xx/429 — ограниченный backoff+jitter в пределах
  `expires_in`, без бесконечного retry.
- **Отмена/закрытие**: `cancel()` прерывает `start`/polling и sleep-таймеры,
  очищает `device_code`; `poll()` возвращает `Cancelled`; после отмены запросы
  не выполняются. `disconnect()` также отменяет in-flight refresh.
- **Проверка пользователя через #14**: после получения токена выполняется
  `GET /user` с `Authorization: Bearer ...`, `Accept: application/vnd.github+json`,
  `X-GitHub-Api-Version: 2026-03-10`, непустым `User-Agent`; ключ credentials —
  стабильный числовой `user.id`, логин — из ответа API, не из токена.
- **Хранение**: `GitHubCredentials` сохраняется только через `SecretStore`
  (#12) атомарной записью; при недоступности keychain возвращается понятная
  ошибка (`secret_store_*`, `is_keychain_unavailable()`), токены не попадают в
  другие области, память очищается `zeroize`.
- **Успешный ответ**: корректно обрабатываются `expires_in`/`refresh_token`/
  `refresh_token_expires_in` и их отсутствие; таймстампы считаются от времени
  ответа, отсутствующие значения не синтезируются.
- **Refresh/rotation** (`ensure_fresh_token`, `refresh_after_unauthorized`):
  single-flight, без `client_secret`, новая пара сохраняется атомарно до
  использования, ротация использует новый refresh token; `bad_refresh_token`/
  истечение refresh/`400`/`401` → `ReauthRequired` с сохранением кеша/настроек
  (и без 401-цикла); временные 5xx/сеть — ограниченный retry без ложного
  re-auth; app-side revoke endpoints (`DELETE /applications/...`) не вызываются.
- **Re-auth**: новый Device Flow при `ReauthRequired`/connected; при неудаче/
  отмене сохраняется прежнее состояние; после успеха credentials заменяются,
  `ReauthRequired` снимается.
- **Disconnect**: `disconnect()` очищает память, отменяет активные операции,
  удаляет запись `SecretStore::delete(account_id)` и возвращает
  `Option<AuthAccount>` для удаления account-scoped данных в слое кеша/настроек.
  Повторный вызов идемпотентен; при ошибке keychain память уже очищена, удаление
  можно повторить.
- **Restart-safe state**: `restore_account(account_id, cached_login)` загружает
  credentials из `SecretStore` по числовому user id без сетевых запросов;
  эфемерное состояние Device Flow (`device_code`/`user_code`/prompt) намеренно
  не сохраняется и после перезапуска требует нового `start_device_flow()`.
- **TokenProvider**: `AuthService::token_provider()` возвращает
  `AuthTokenProvider`, который читает актуальный токен из памяти (обновляется
  после refresh), отдаёт `None` при Disconnect/`ReauthRequired` и namespace
  `account-<id>`; токены не попадают в `Debug`/`AuthStatus`.

## Публичный API (кратко)

```rust
let service = AuthService::with_reqwest(config, secret_store)?;
let prompt = service.start_device_flow().await?; // user_code + official URL
let account = service.poll().await?;             // verifies /user + stores
let provider = service.token_provider().unwrap();
service.ensure_fresh_token().await?;             // single-flight refresh
let account = service.disconnect().await?;       // deletes local tokens
```

Ключевые типы: `AuthService`, `AuthConfig` (без поля `client_secret`),
`AuthDependencies`, `AuthStatus`, `AuthState`, `DeviceFlowPrompt`,
`AuthAccount`, `AuthError`, `AuthErrorKind`, `ReauthReason`,
`GitHubOAuthTransport`, `OAuthTransport`, `OFFICIAL_VERIFICATION_URI`.

`AuthState`: `Disconnected`, `Authorizing { prompt }`, `Connected { account }`,
`ReauthRequired { account }`. `AuthStatus`/`DeviceFlowPrompt` не содержат
`device_code`, access/refresh токенов и безопасны для IPC.

## Безопасность и redaction

- `device_code` хранится в `Zeroizing<String>` внутри `Arc`, не попадает в
  prompt/`Debug`/ошибки/статус; OAuth response body оборачивается в
  `Zeroizing<Vec<u8>>`, `HttpRequest::Debug` #14 скрывает тело.
- Токены и `device_code` не попадают в `Debug`/`Display` ошибок, сообщения
  OAuth-ошибок очищаются `redact_text` (#14) + обрезаются; transport-ошибки
  очищаются с известным секретом; `AuthError::UserVerificationFailed` хранит
  только санитизированное сообщение и `ErrorKind`.
- `AuthConfig` физически не имеет `client_secret`; формы запросов не содержат
  `client_secret`, запросы на `/login/oauth/access_token` не имеют
  `Authorization`, а `/user` использует `Bearer`.
- Тесты используют только синтетические плейсхолдеры (`ghu_synthetic*`,
  `ghr_synthetic*`, `device-code-synthetic-*`); реальные токены/аккаунты не
  используются.

## Тесты и проверки

```sh
cargo fmt --manifest-path crates/github-auth/Cargo.toml --all -- --check
cargo clippy --manifest-path crates/github-auth/Cargo.toml --all-targets --all-features -- -D warnings
cargo test --manifest-path crates/github-auth/Cargo.toml --all-targets
```

Покрытие:

- unit-тесты `src/oauth.rs`: парсинг Device Flow/token-ответов, дефолты,
  sanitization ошибок, отсутствие утечки тела в `Debug`;
- `tests/device_flow.rs` (mock transport + fake clock + mock secret backend):
  C-AUTH-01/02 — старт/prompt/официальный URL, pending, slow_down (+5 с),
  success с/без expiring полей, все терминальные ошибки, `expires_in` deadline,
  bounded backoff+jitter, отмена/один in-flight poll, проверка пользователя
  через #14, ошибки верификации, недоступность keychain, restart-restore,
  credential-redaction проверки;
- `tests/refresh_disconnect.rs`: C-AUTH-03/04 — refresh без `client_secret`,
  rotation, single-flight, атомарная замена записи, `bad_refresh_token`/
  missing/expired refresh/`400`/`401` → re-auth без 401-цикла, 5xx retry,
  redaction, Disconnect (удаление, отмена flow/refresh, идемпотентность,
  отсутствие revoke endpoints, ошибка keychain);
- `tests/http_integration.rs` (wiremock + реальный `ReqwestTransport` #14):
  полный Device Flow → `/user` по HTTP, `access_denied`, refresh без
  `client_secret`.

## Live-граница

Как и для #6/#12/#13, live-проверки с реальным тестовым GitHub App
(`L-01/L-02/L-03/L-10/L-11`, включая refresh/rotation/revoke и keychain)
остаются `PENDING-LIVE` по PRD 14.5 и не входят в PR CI. Тесты используют mock
transport/локальный mock HTTP server и синтетические значения.
