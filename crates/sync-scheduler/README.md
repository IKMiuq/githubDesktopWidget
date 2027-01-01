# sync-scheduler (Vikunja #16)

Runtime-agnostic планировщик фоновой синхронизации GitHub для GitHub Desktop
Widget. Реализует Vikunja #16 в объёме PRD FR-SYNC-1..8 / AC-SYNC-1..7 и
ADR-001 §7 без Tauri/Svelte, без собственного HTTP-клиента и без собственной
SQLite/JSON-реализации хранилищ.

## Что реализовано

- **Интервалы**: по умолчанию 1 минута (60 с), доступны 5/15/30/60 минут и
  ручной режим (`SyncInterval::Manual`). Ручной режим отключает автоматические
  циклы, но `request_manual` («Обновить сейчас») продолжает работать.
- **Фоновый цикл**: `SyncScheduler::start()` запускает таймер на время работы
  приложения; `shutdown()` отменяет таймеры и in-flight запросы, не запускает
  новые и ждёт остановки с ограниченным таймаутом (5 с). После shutdown
  фоновых запросов и циклов нет.
- **Категорийные очереди и TTL** (ADR-001 §7, PRD FR-SYNC-3):

| Категория | Ресурс кеша | Авто-интервал | Особенности |
|---|---|---|---|
| `Tasks` (Issues/PR) | `issues` | каждый базовый тик | `GET /issues?filter=all&state=open&per_page=100`; ETag/304 |
| `Events` (Activity) | `events` | `max(базовый тик, X-Poll-Interval)` | `GET /users/{login}/events?per_page=100`; серверный poll floor имеет приоритет |
| `Repositories`/profile | `repositories` | `max(базовый тик, 15 мин)` | `GET /user` + первая страница `GET /user/repos?per_page=10`; один атомарный commit |
| `Projects` v2 | `projects` | `max(базовый тик, 5 мин)` | `GET /orgs/{org}/projectsV2?per_page=100`; при пустом списке org — no-op без запросов |
| `Contributions` GraphQL | `contributions` | `max(базовый тик, 30 мин)` | только при открытой Activity (`contributions_enabled`) или вручную; нет ETag; `Partial` не считается успехом |
| Search | — | не планируется | только по вводу пользователя (debounce/cancel), в фоне не вызывается |

- **Single-flight и коалесцирование**: один in-flight на
  `(account_id, category)`; автоматический цикл не дублирует уже идущую
  задачу, ручное обновление во время in-flight ждёт завершения и возвращает
  результат с `coalesced = true` без второго запроса. Ручной запуск обходит
  TTL/backoff расписания, но соблюдает rate limit/`Retry-After`/`X-Poll-Interval`.
- **Интеграция с #14 `github-api-client`**: запросы и retry/backoff/rate-limit
  логика делегированы `GitHubClient`; `GitHubSyncExecutor` только вызывает
  типизированные read-only методы. ETag/`If-None-Match`/304, `Retry-After`,
  `x-ratelimit-*`, `X-Poll-Interval`, bounded retries + jitter и
  `GraphQlOutcome::Partial` обрабатываются клиентом; планировщик учитывает
  `retry_at`, `rate_limit_blocks` трекера, `ResponseMeta::poll_interval` и
  собственный backoff по `RetryPolicy`/`JitterSource` #14.
- **Атомарное обновление кеша**: один успешный fetch категории = один вызов
  `SyncCache::commit(&CacheUpdate)`. При `304` (`data = None`) заменяется
  только sync-метадата, данные не перезаписываются. Ошибка/отмена/`Cancelled`
  не меняют кэш; ошибка транзакции кеша сохраняет предыдущие данные и
  фиксируется в статусе (`last_error`), `last_success_at` не сдвигается.
  Запись ETag/валидаторов в `ValidatorStore` откладывается до успешного
  `commit`: при ошибке кеша staged-валидаторы отбрасываются (или сохраняется
  предыдущий ETag), поэтому 200-payload не может потеряться за последующим
  304. При смешанном ответе Projects v2 (200 для одной org и 304 для другой)
  неизменённые проекты берутся из последнего закоммиченного снимка (или
  дозапрашиваются без условного заголовка), а не теряются при частичной
  замене.
- **Неконкурентный статус**: `status()` — синхронный снимок in-memory
  состояния (не ждёт сеть/кеш), `status_receiver()`/`status_stream()` —
  `watch`-канал обновлений; `SyncStatusDto` — camelCase DTO с RFC 3339
  временами, `last_success_at`, `last_error` (redacted, без токенов/сырых тел),
  `paused_until`, `in_flight`, `next_cycle_at` и статусами категорий.
- **Backoff ошибок**: 401/403 permission/404/410/422 не ретраятся с backoff;
  `5xx`/network/timeout — `effective_interval + exponential_delay(failures-1,
  jitter)`; `RateLimited` — пауза до `retry_at`/`Retry-After` (глобальная для
  secondary/`Retry-After`, ресурсная для primary reset), ручное обновление при
  паузе возвращает `RateLimited { retry_at }` без сна и без запроса. Пауза
  перед fetch также сохраняет актуальный `last_error` с `RateLimited`,
  `retry_at` и `retry_after_ms` вместо прежней/пустой ошибки; истёкшая
  rate-limit пауза не считается активной ошибкой в статусе.

## Переиспользование и границы

- **#12/#13 secure-credentials/github-auth**: планировщик не читает и не хранит
  токены. `GitHubClient` получает уже выданный токен через `TokenProvider`;
  секреты не попадают в статусы, ошибки и DTO.
- **#14 github-api-client**: единственный HTTP-клиент, DTO, `RetryPolicy`,
  `RateLimitTracker`, `TimeSource`/`FakeTime`, `ValidatorStore`, отмена.
- **#15 SQLite cache**: реализация БД остаётся в `src-tauri/src/cache`.
  Планировщик работает через порт `SyncCache`:
  - `commit` с `data = Some(_)` соответствует атомарному
    `Cache::replace_snapshot`/транзакционному upsert категории +
    `record_sync_success` (метаданные `resource = category.resource()`,
    `etag`, `items`, время);
  - `commit` с `data = None` (304) — только `record_sync_success` без замены
    строк;
  - `record_failure` — `record_sync_failure` без изменения кешированных строк и
    `last_succeeded_at`.
  Адаптер над `Cache` подключается в runtime-слое (Tauri shell) отдельной
  задачей интеграции; в этом PR нет Tauri/Svelte-кода и дублирования SQLite.
- **#11 settings**: `SyncSettings` — неизменяемое значение с `account_id`,
  `interval` (1/5/15/30/60/manual) и `contributions_enabled`; файловая
  реализация настроек не дублируется. `SyncInterval::from_seconds` принимает
  только `0` (manual) и `60/300/900/1800/3600`; остальные значения
  отклоняются. `set_interval` позволяет runtime-адаптеру применить изменение
  настроек без перезапуска.
- **#6A API contracts**: read-only запросы только по разрешённой поверхности
  (`/issues`, `/users/{login}/events`, `/user`, `/user/repos`,
  `/orgs/{org}/projectsV2`, `POST /graphql` query); `/notifications*`,
  `/search*`, personal Projects v2 и write-запросы не вызываются. Форма
  `SyncErrorInfo`/`SyncErrorDto` повторяет нормализованные поля ошибок
  контракта (`kind`, `message`, `retryable`, `retry_after_ms`, `retry_at`,
  `resource`, `accepted_permissions`, `endpoint`); локальные ошибки получают
  `cache`/`internal`.
- **PRD/ADR** не изменялись; live-проверки GitHub (`L-*`) остаются
  `PENDING-LIVE` и в тестах не выполняются.

## Использование

```rust
use std::sync::Arc;
use github_api_client::{ClientConfig, GitHubClient, StaticTokenProvider};
use sync_scheduler::*;

// client создаётся в runtime-слое с TokenProvider из #13/#12 и
// SQLite-адаптером #15 для SyncCache.
let client = GitHubClient::with_reqwest(
    ClientConfig::default(),
    Arc::new(StaticTokenProvider::bearer("test-access-token")),
)?;
let executor = Arc::new(GitHubSyncExecutor::new(
    client,
    GitHubSyncConfig::new("octocat"),
));
let deps = SchedulerDependencies::new(
    executor,
    cache_adapter, // Arc<dyn SyncCache> поверх Cache из #15
    Arc::new(github_api_client::SystemTimeSource),
);
let scheduler = Arc::new(SyncScheduler::new(SyncSettings::new(42), deps));
scheduler.start();

let status = scheduler.status(); // не блокирует UI
let manual = scheduler.request_manual(None).await; // «Обновить сейчас»
scheduler.shutdown().await; // при закрытии приложения
# Ok::<(), github_api_client::GitHubError>(())
```

## Тестирование

```bash
cd crates/sync-scheduler
CARGO_NET_OFFLINE=true cargo fmt --all -- --check
CARGO_NET_OFFLINE=true cargo clippy --all-targets --all-features -- -D warnings
CARGO_NET_OFFLINE=true cargo test
```

- `src/*` — unit-тесты: интервалы/ручной режим/настройки, TTL и политики
  категорий, маппинг ошибок и redaction/truncate, DTO статуса без секретов.
- `tests/scheduler_behavior.rs` — fake clock (`FakeTime` и управляемые часы),
  расписание 1/5/15/30/60 + manual, TTL категорий, фоновый цикл и shutdown
  (включая отмену зависшего fetch), single-flight/коалесцирование manual и
  auto, атомарный кэш/304/rollback, backoff и восстановление, `Retry-After`
  пауза, неблокирующий статус с last success/error.
- `tests/github_integration.rs` — интеграция с реальным `GitHubClient` и
  `MockTransport`: ETag/`If-None-Match`/304, `X-Poll-Interval`, `Retry-After`
  429, bounded retry 5xx с тем же fake clock, GraphQL partial vs complete,
  профиль+репозитории одним commit, read-only журнал запросов без
  `/search`, `/notifications` и токенов в URL/статусах.
- `tests/http_integration.rs` — реальный HTTP через `ReqwestTransport` и
  локальный `wiremock`-сервер: заголовки (`Authorization: Bearer`,
  `Accept`, `X-GitHub-Api-Version`, `User-Agent`), ETag/304.
- Все тесты используют только синтетический токен и mock-данные; реальный
  GitHub и OS keychain не вызываются.

## Ограничения MVP

- Runtime-адаптеры (Tauri shell: вызовы `start`/`shutdown`, forwarding
  `sync://status`, адаптер `SyncCache` над `Cache` #15) не входят в этот PR;
  crate не зависит от Tauri/Svelte.
- Endpoint-набор `GitHubSyncExecutor` минимален для MVP (одна выборка на
  категорию, первая страница репозиториев); расширение пагинации/уведомлений
  и domain-mapping — задачи #17/#19/#22 без изменения контракта планировщика.
- Live-проверки `L-*` (authenticated 304, shared rate limits, Projects v2,
  Device Flow и т.д.) остаются `PENDING-LIVE` по PRD §14.5.
