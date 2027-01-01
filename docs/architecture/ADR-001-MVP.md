# ADR-001 — Архитектура MVP GitHub Desktop Widget

| Поле | Значение |
|---|---|
| Статус | **Proposed** (требует независимого Code Review и QA-проверки и owner decision gate по shell/runtime и frontend; см. раздел 12) |
| Задача | Vikunja #5 — «Зафиксировать архитектуру MVP и технические ADR» |
| Дата | 2026-12-30 |
| Область | Только архитектурные решения MVP; продуктовые требования не переписываются и не расширяются |
| Связанные документы | `docs/PRD.md` v1.2 (ветка `4-unified-mvp-prd`, PR #4); `docs/architecture/FEASIBILITY-GITHUB-DEVICE-FLOW.md` (задача #6, коммит `ecc9d6d`, live-проверки `PENDING-LIVE`) |
| Секреты | Не используются; client secret/private key/PAT в архитектуре отсутствуют |

## 1. Контекст и решение

Приложение — локальный кроссплатформенный desktop-виджет (Windows 11, macOS, Linux) без собственного
облачного backend, с cache-first интерфейсом и фоновой синхронизацией read-only данных GitHub через
GitHub App Device Flow. Продуктовые границы, лимиты и fallback («Нет данных») заданы PRD; этот ADR
фиксирует границы модулей, IPC, данные, хранение, планировщик, тестирование и ограничения; выбор
shell/runtime и frontend-технологии вынесен на отдельное решение владельца.

**Зафиксированная основа:** runtime-agnostic core (Rust) — домен, GitHub API, хранение, настройки,
синхронизация, уведомления, логирование и безопасность. **Ожидает решения владельца:** shell/runtime
(кандидат — Tauri 2) и frontend-технология (кандидат — Svelte 5 + TypeScript/Vite). Они **не выбраны
и не являются обязательными** для продукта; до утверждения владельцем никакая реализация не может
зависеть от Tauri, Svelte или иного неутверждённого runtime/frontend-стека.

- **Core (Rust, фиксируется этим ADR):** headless backend без привязки к shell/UI: domain, auth,
  GitHub API, SQLite, settings/UI State, sync scheduler, notifications, логирование; доступ к ОС —
  только через traits/порты. Требования к возможностям ОС (keychain, файловая система, SQLite, окно,
  автозапуск, уведомления, системный URL handler) не зависят от конкретного runtime.
- **Shell/runtime (кандидат — Tauri 2, не выбран):** нативный доступ к ОС, единый
  процесс-координатор, малый размер поставки без обязательного Node/Chromium; зрелые crates для HTTP,
  SQLite, keyring и сериализации. Выбор runtime и набора плагинов/адаптеров — за владельцем; сравнение
  кандидатов ниже, решения по ним не приняты.
- **Frontend (кандидат — Svelte 5 + TypeScript/Vite, не выбран):** лёгкий рендер и малый runtime,
  строгая типизация IPC-DTO, виртуализация/ленивая загрузка длинных списков; i18n EN/RU и темы
  реализуются на уровне UI. Фреймворк и сборка UI — за владельцем; UI работает только через
  IPC-контракт раздела 3.
- **Явно фиксируем:** границы core, IPC-контракт, хранение, планировщик и безопасность обязательны
  независимо от выбранных shell/runtime и frontend; Tauri 2 и Svelte 5 — кандидаты, а не решение.

### 1.1. Альтернативы

| Вариант | Плюсы | Ограничения и оценка для MVP (решение владельца ожидается) |
|---|---|---|
| **Tauri 2 + Rust + Svelte/TS** (кандидат) | Малый runtime и установщик; нативные адаптеры ОС и keychain; Rust для auth/сети/SQLite/планировщика; системный WebView | Не выбран и не обязателен; различия WebView на ОС (см. риски); часть Tauri-плагинов требует проверки на Linux/Windows |
| Wails v3 + Go + Svelte/React | Малый runtime; Go-backend; знакомый web UI | Меньше зрелость v3 и экосистемы keychain/оконных адаптеров под целевую Linux-матрицу; Rust-кандидат для core как единый язык backend/безопасности |
| Qt 6 / C++ | Нативные окна и предсказуемый WebView-независимый UI | Выше стоимость разработки UI, локализации и тестирования; тяжелее стек для команды и CI; не оправдано масштабом MVP |
| Electron + Chromium/Node | Единый Chromium, зрелая экосистема | Противоречит приоритету Lightweight First (встроенный Chromium/Node, RAM/размер); нет необходимости ради MVP |

Обязательные сравнительные PoC/benchmark Tauri vs Qt **не блокируют MVP** (решение владельца, PRD
FR-NFR-4) и не являются выбором runtime. Выбор shell/runtime и frontend-технологии фиксирует
владелец до реализации runtime-зависимых частей (см. раздел 12). Числовые бюджеты не выдумываются:
baseline и пороги регрессии фиксируются после появления MVP-профиля по протоколу PRD 5.16; до этого
действует качественное требование Lightweight First и отсутствие busy-loop/постоянного мониторинга
ресурсов.

## 2. Компонентная схема (C4-уровень контейнеров/компонентов)

```mermaid
flowchart TB
  subgraph UI["Frontend (технология ожидает решения владельца)"]
    Views["Экраны: Activity, Tasks, Profile, Settings, Notifications"]
    Stores["UI stores, i18n EN/RU, виртуализация"]
    IPCClient["IPC-клиент: типизированные вызовы/события"]
    Views --> Stores --> IPCClient
  end

  IPC["IPC-контракт (runtime-agnostic): allowlist commands + events; DTO без секретов"]
  IPCClient <--> IPC

  subgraph Rust["Rust core (headless, runtime-agnostic, не зависит от shell/UI)"]
    App["App service / use-cases"]
    Auth["Auth: Device Flow, refresh single-flight, reauth"]
    Api["GitHub API client: REST/GraphQL, ETag/304, rate limits"]
    Domain["Domain: модели, mapping, сортировка, пороги 24/72ч"]
    Sync["Sync scheduler: категории, single-flight, cancel"]
    Notif["Notifications: 3 категории, dedup, baseline, лимит 10 мин"]
    Store["Cache store: SQLite, миграции, транзакции"]
    Cfg["Settings + UI State: версионируемые файлы"]
    Log["Логи: tracing, redaction, ротация 5×5 МБ"]
    App --> Auth & Sync & Cfg & Notif
    Sync --> Api & Domain & Store & Cfg
    Notif --> Domain & Store & Cfg
    Auth --> Domain
    Api --> Domain
  end
  IPC <--> App

  subgraph Ports["Порты/адаптеры (traits в core, реализации в shell)"]
    OS["Platform adapters: окно, монитор, автозапуск, URL handler, OS notifications"]
    Keychain["SecretStore: keyring (macOS Keychain / Windows Credential Manager / Linux Secret Service)"]
  end
  Auth --> Keychain
  Notif --> OS
  App --> OS

  GitHub["GitHub API / OAuth Device Flow"]:::ext
  Api <-->|"HTTPS только чтение"| GitHub
  Auth <-->|"Device Flow / refresh"| GitHub
  classDef ext fill:#eee,stroke:#888;
```

Собственного сервера разработчика, webhook-сервера и входящих портов нет: все запросы идут напрямую
к GitHub API; телеметрия и автоотправка логов отсутствуют.

### 2.1. Модули, ответственность и правила зависимостей

| Модуль core (Rust) | Ответственность | Публичный интерфейс (контракт) | Зависит от |
|---|---|---|---|
| `domain` | Чистые модели, маппинг GitHub → UI, приоритеты, сортировка «приоритет → последняя активность», пороги 24/72 ч по UTC-инстантам, дедуп, правила уведомлений | Типы `Account`, `WorkItem`, `Project`, `TaskView`, `NotificationEvent`, функции `map_*`, `sort_tasks`, `parse_priority`, `NotificationPolicy`; без I/O | — |
| `auth` | GitHub App Device Flow, refresh single-flight с ротацией, re-auth, Disconnect, AuthState | `AuthService::{status, start_device_flow, poll, cancel, ensure_fresh_token, disconnect}`; события состояния | `domain`, `SecretStore`, `OAuthTransport`, `Clock` |
| `github` | REST/GraphQL клиент, заголовки `Authorization: Bearer`, `X-GitHub-Api-Version: 2026-03-10`, `User-Agent`, ETag/304, `Link`/cursor, rate-limit/Retry-After, отмена/таймауты | `GitHubClient` с типизированными методами по контрактам `C-*`; возвращает `ApiError` (классифицированный) | `domain`, `TokenProvider`, `HttpTransport`, `Clock` |
| `storage` | SQLite-пул, миграции, репозитории кеша/уведомлений/метаданных синхронизации | `CacheStore` (транзакционные `upsert_*`, `query_*`, `migrate`, `clear_cache`, `delete_account_data`) | `rusqlite`, `domain` |
| `settings` | Основной конфиг и отдельный UI State: defaults, версия схемы, миграции, атомарная запись, импорт/экспорт | `SettingsStore::{load, save, export, import_validated}`; `UiStateStore::{load, save_debounced, reset}` | файловая система |
| `sync` | Централизованный планировщик, категорийные TTL, single-flight, очередь ручного обновления, отмена, backoff | `SyncScheduler::{start, shutdown, request_manual, status_stream}` | `github`, `storage`, `settings`, `domain`, `Clock` |
| `notifications` | Локальный центр и нативные уведомления только для 3 подтверждённых категорий; baseline, dedup, лимит ≤1/10 мин на объект | `NotificationService::{evaluate_sync_result, mark_read, list}` | `domain`, `storage`, `Notifier`, `Clock` |
| `platform` (traits) + `shell` | Окно, геометрия/монитор, drag 50–70%, автозапуск, системный URL handler, OS notifications, пути данных, tray-less lifecycle | `WindowAdapter`, `AutostartAdapter`, `Notifier`, `UrlOpener`, `PathProvider` | shell/runtime и ОС только в реализации; конкретный runtime (кандидат — Tauri 2) ожидает решения владельца |
| `logging` | Структурированные локальные логи, redaction, ротация 5×5 МБ (лимит 25 МБ) | `init_logging`, `Redactor`, `Diagnostics` | `settings`, ФС |
| `ipc` | Единственная граница frontend↔backend: allowlist commands/events (транспорт — после выбора shell/runtime), валидация DTO, маппинг ошибок | Команды/события раздела 3 (runtime-agnostic) | все сервисы |

**Правила зависимостей:**

1. `domain` не зависит от I/O, shell/runtime, frontend-стека, сети и БД; доменные тесты быстрые и
   детерминированные.
2. Frontend не обращается к GitHub, файлам, SQLite и keychain напрямую; только `ipc`→сервисы.
3. Токены доступны только `auth`/`SecretStore`; `github` получает токен через `TokenProvider` и не
   пишет его в DTO, логи, ошибки или URL. Frontend получает только `AuthStatus`.
4. `sync` — единственный владелец фоновых таймеров GitHub-синхронизации и очередей запросов;
   ручное обновление идёт через него, а не создаёт параллельный цикл.
5. `core` runtime-agnostic: не импортирует типы Tauri или иного конкретного shell/runtime/frontend;
   ОС-интеграции скрыты за traits и подменяются в тестах. Никакая реализация не может зависеть от
   неутверждённого runtime.
6. Зависимости направлены сверху вниз (`ipc → services → domain/ports`), циклов нет.

## 3. Границы frontend/backend и IPC-контракт

**Frontend (технология ожидает решения владельца; кандидат — Svelte/TS)** отвечает за представление,
темы/прозрачность/масштаб, i18n EN/RU, виртуализацию и локальное UI-состояние представления,
отображение состояний `fresh/stale/unavailable/no_data` (включая «Нет данных»), вызов IPC и подписку
на события. **Backend (Rust core, runtime-agnostic)** отвечает за auth, секреты, сеть, rate limits,
планировщик, SQLite, конфиг/UI State, логи, ротацию, платформенные адаптеры, уведомления и проверку
обновлений.

IPC-контракт ниже фиксирует намерение и не привязан к конкретному runtime: транспорт (кандидат —
Tauri IPC) определяется после решения владельца; никакая реализация не может зависеть от Tauri или
иного неутверждённого runtime/frontend-стека.

IPC — только явный allowlist; generic `fetch`/FS/keychain-команды фронтенду не выдаются.
Все DTO сериализуются через типизированные контракты, версионируются и не содержат секретов.

**Команды (запрос/ответ):**

| Команда | Назначение |
|---|---|
| `bootstrap()` | Настройки, UI State, AuthStatus, сводка свежести кеша для cache-first старта |
| `auth_status()`, `auth_start_device_flow()`, `auth_cancel()`, `auth_disconnect()` | Управление Device Flow и аккаунтом; `device_code` не возвращается в UI/логи |
| `get_activity(range)`, `get_tasks(filter)`, `get_profile()`, `search(query, types)` | Чтение из кеша/сервисов; возвращают `View { items, data_state, last_success_at }` |
| `sync_now(scope?)` | Приоритетное ручное обновление через общий планировщик (с соблюдением лимитов) |
| `set_settings(patch)`, `set_ui_state(patch)` | Валидируемые изменения конфига/UI State |
| `export_settings()`, `import_settings(payload)`, `reset_ui_state()` | Экспорт/импорт без секретов и кеша; ошибка импорта не перезаписывает конфиг |
| `clear_cache()`, `delete_local_data()` | Очистка кеша / Disconnect с удалением токенов и account-scoped данных |
| `open_external(url)`, `check_updates()`, `open_logs_folder()`, `copy_diagnostics()` | Системный URL handler; проверка обновлений; раздел «Информация» |

**События (backend → frontend):** `auth://changed`, `sync://status`, `cache://invalidate {scopes}`,
`notifications://new`, `update://available`, `settings://changed`. События не содержат токенов,
сырых HTTP-тел и приватных данных сверх минимального DTO.

**Ошибки IPC:** `{ code, message_key, retryable, retry_after_ms?, object? }`, где `code` — закрытый
набор (`auth_required`, `rate_limited`, `permission_denied`, `not_found`, `offline`, `keychain_unavailable`,
`validation_failed`, `internal`). UI локализует `message_key`; сырые тексты ошибок/токены не
пробрасываются. Ошибка одной категории/экрана не роняет приложение.

## 4. Потоки данных: cache-first и фоновая синхронизация

```mermaid
sequenceDiagram
  participant UI as Frontend UI (стек ожидает решения)
  participant IPC as IPC contract (runtime-agnostic)
  participant App as Rust App/Use-cases
  participant DB as SQLite cache
  participant S as Sync scheduler
  participant API as GitHub API
  participant SC as SecretStore

  UI->>IPC: bootstrap()
  IPC->>App: load settings/UI State/auth status
  App->>DB: read cached views + sync_state
  DB-->>UI: cached data + freshness (cache-first)
  App->>SC: auth status / token only inside Rust
  App->>S: start(categories) / request_manual(priority)
  S->>API: conditional GET/GraphQL (ETag, since, cursor)
  API-->>S: 200/304/ошибка/лимит
  S->>DB: атомарная транзакция + sync_state
  S-->>UI: cache://invalidate + sync://status
  S->>App: sync result for notifications
  App->>DB: dedup/baseline/notification events
  App-->>UI: notifications://new (если разрешено)
```

1. **Старт:** загрузить конфиг/UI State (при повреждении — безопасные defaults), открыть SQLite,
   немедленно показать кеш, восстановить окно/вкладку, затем запустить синхронизацию. Без сети
   интерфейс не блокируется; кеш не очищается; после восстановления сети синхронизация
   возобновляется автоматически.
2. **Синхронизация:** категорийная, не «полный опрос всех endpoints каждую минуту». Результат
   пишется атомарно; устаревшие/отменённые ответы не перезаписывают более новые (revision/ETag
   check). UI получает событие инвалидации scope и перечитывает затронутое представление.
3. **Ручное «Обновить сейчас»:** коалесцируется с уже идущим запросом категории, соблюдает
   `Retry-After`/reset/rate limits, не сбрасывает кеш, показывает время следующей попытки при
   ограничении.
4. **Поиск:** только по вводу пользователя (debounce, отмена устаревших запросов), не в фоне;
   `is:issue`/`is:pull-request` раздельно; `incomplete_results` → частичное/«Нет данных».
5. **Завершение:** остановить таймеры, отменить in-flight HTTP, дождаться остановки с ограниченным
   таймаутом, обнулить токены в памяти; токены в keychain сохраняются до явного Disconnect.

## 5. Модели данных и SQLite

Основные доменные модели (Rust, стабильные GitHub ID + `node_id` для дедупликации):

- **Account** (`account_id` = числовой GitHub user id, `login`, профиль) — один активный аккаунт в
  MVP, но все таблицы и ключи секретов содержат `account_id` для будущего multi-account.
- **Installation** (`installation_id`, тип аккаунта, permissions, repository_selection),
  **Repository** (`github_id`, `node_id`, `full_name`, `owner_type`, `private`, `installation_id`,
  активность/сортировка, флаг pinned хранится в UI State).
- **ProjectV2** (`node_id`, owner, title, state/архивный mapping, url), **ProjectField**,
  **ProjectItem** (`content_type`: Issue/PullRequest/DraftIssue, `content_id`, `archived_at`,
  значения single-select полей); Draft Issues не входят в Issue-метрики.
- **WorkItem** (Issue/PR): `node_id`, номер, репозиторий, заголовок, состояние/lifecycle
  (Draft/Open/Merged/Closed), assignees, reviewers, `review_decision` (если подтверждён),
  `priority` (Urgent/High → высокий, Medium → средний, Low → низкий, иначе `Unknown`),
  `created_at`, `updated_at`,
  `last_activity_at`, `is_new` (<24 ч), `is_inactive` (>72 ч) — пороги считаются по фактически
  прошедшим часам между UTC-инстансами; сортировка: приоритет → последняя активность,
  tie-breaker `created_at` убыв. → node ID возр.
- **Event / ActivityEvent**, **ContributionCalendar** (дни/уровни, флаг partial/restricted),
  **SearchResult** (тип, репозиторий/URL), **NotificationEvent** (категория `mention | assigned |
  review_requested`, объект, событие, `read_local`, `delivered_system_at`).
- **Settings** и **UiState** — независимые версионируемые JSON-документы; **ApiCacheMeta**
  (endpoint key, ETag/Last-Modified, `next_poll_at`, `last_success_at`, ошибка).

**SQLite-схема (кеш):** `schema_migrations`, `http_cache`, `accounts` (только несекретный профиль),
`installations`, `repositories`, `projects`, `project_fields`, `project_items`, `issues`,
`pull_requests`, `timeline_events`, `activity_events`, `contributions`, `notifications`,
`sync_state`. Свойства: WAL, foreign keys, `busy_timeout`, транзакция на sync-батч, ключи с
`account_id`, индексы по `node_id`/сортировкам; режим read/write только из core (Rust), не из
frontend. Секреты, токены, PAT, client secret в SQLite отсутствуют. Поиск не требует предзагрузки
всего: кеш + адресные запросы.

**Миграции:** `PRAGMA user_version`/таблица миграций; forward-only миграции в транзакции с откатом
при ошибке; тесты на чистой и предыдущей БД. При повреждении кеша БД пересоздаётся (данные
перезагружаются из GitHub) без потери конфига/токенов; автоматическое резервное копирование
конфига/UI State/кеша вне MVP. Ошибка миграции не уничтожает исходные данные.

## 6. Хранение: конфиг, UI State, секреты, логи

Четыре независимые области (PRD 5.12):

1. **Основной конфиг** (`config.json`, `schema_version`): тема, язык, интервалы, прозрачность,
   масштаб, автозапуск, категории уведомлений, монитор. Атомарная запись (temp + fsync + rename);
   повреждение → defaults без удаления токенов/кеша; импорт валидирует версию/значения.
2. **UI State** (`ui-state.json`, отдельный файл): вкладка, раскрытые группы, фильтры, поиск,
   сортировка, закрепления/порядок, геометрия/монитор (постоянная часть экспортируется; временная
   — нет). Запись debounce + атомарно; сброс не трогает конфиг/токены.
3. **SQLite-кеш** (`cache.db`): только данные GitHub и метаданные синхронизации; не экспортируется.
4. **Секреты:** только системное защищённое хранилище ОС; физически не смешиваются с остальными
   областями и не попадают в frontend/localStorage/IPC/URLы/логи/диагностику/экспорт/ошибки.

**Secret store (обязательно для #12/#13):**

- Кандидат — crate `keyring` с native features: macOS Keychain, Windows Credential Manager, Linux
  Secret Service (libsecret/KWallet); версия фиксируется в #12. Mock-store допустим только в
  unit-тестах; release-сборка обязана использовать native-хранилище (проверка сборки/теста).
- Одна версионированная запись на аккаунт: ключ `service = app identifier`,
  `account = GitHub numeric user id`; значение — единый JSON `{v, access_token, refresh_token,
  expires_at, refresh_expires_at, account_id}`. Атомарное обновление записи; single-flight refresh
  с ротацией; `zeroize`/очистка памяти при замене/удалении; никаких токенов в `Debug`/panic/логах.
- Refresh для Device Flow выполняется **без client secret**; app-side revoke endpoints не
  вызываются. `401` → одна попытка refresh, затем `ReauthRequired` с сохранением кеша; явный
  Disconnect удаляет запись и account-scoped данные.
- Linux: Secret Service может отсутствовать/быть заблокирован, вызовы синхронные/блокирующие →
  выделенный поток/пул; при недоступности — понятная ошибка, **без plaintext-fallback**.
  Windows: доступ к credential сериализован; macOS: учитывать блокировку/запрос Keychain.

**Логи и диагностика:** локальные файлы с уровнями DEBUG/INFO/WARN/ERROR, ротация не более 5 файлов
по 5 МБ (целевой лимит 25 МБ) с удалением старейшего; redaction токенов/паролей/чувствительных URL;
без автосбора/отправки и телеметрии. Пути данных/логов определяются платформенным адаптером
(`PathProvider`) под каждую ОС и показываются в разделе «Информация»; конкретный runtime и каталог —
после решения владельца (для кандидата Tauri — `app_data_dir`).

## 7. Планировщик, отмена, таймауты, rate limits и ошибки

**Планировщик:** один координирующий компонент с таймерами до ближайшего `next_poll_at`, без
периодического busy-loop; один in-flight на ключ (`account_id + category + endpoint_key`). Ключи
объединяют endpoint и параметры запроса. Пользовательский интервал (1/5/15/30/60 мин или ручной)
задаёт базовый темп «горячих» категорий; остальные категории используют TTL/условия (начальные
значения фиксируются в #16 и покрываются тестами):

| Категория | Политика синхронизации | Условные запросы |
|---|---|---|
| Issues/PR/timeline/reviews (включая уведомления) | каждый базовый тик; `since`/инкрементально; при ручном — приоритет | ETag/If-None-Match, `Link` |
| Events (Activity) | каждый базовый тик, но не чаще `X-Poll-Interval` | ETag/304, `Link` |
| Repositories / profile / installations | TTL ~15 мин (или старше базового интервала), плюс старт/re-auth/вручную | ETag/304, `Link` |
| Projects v2 | TTL ~5 мин + при раскрытии проекта/вручную; cursor-пагинация | ETag/304 |
| Contributions GraphQL | TTL ~30 мин только при открытой Activity + вручную; не каждую минуту | нет ETag; TTL + `rateLimit` |
| Поиск | только по вводу (debounce, отмена устаревших) | без фонового polling |
| Проверка обновлений | при запуске, каждые 24 ч и вручную; отдельно от sync | public Releases, без расширения permissions |

**Отмена/таймауты:** HTTP-клиент поддерживает cooperative cancellation (per-request token и общий
shutdown), connect/overall-таймауты, отмену поиска и устаревших запросов; при закрытии окна/выходе
отменяются все задачи, новые не стартуют. **Rate limits:** общий бюджет аккаунта (REST 5 000/час,
GraphQL 5 000 points/час, search 30/мин — authenticated значения `PENDING-LIVE`); учитываются
`x-ratelimit-*`, `Retry-After`, `X-Poll-Interval`; глобальная/категорийная пауза, backoff+jitter с
ограниченным числом retry; `GET /rate_limit` — вспомогательно, авторитетны заголовки.

**Классификация ошибок:** `401` — refresh один раз → при неудаче `ReauthRequired` без 401-цикла;
`403` permission — не retry, capability помечается недоступной; `403/429` rate limit — пауза;
`404` — negative cache/скрыть; `410` — удалить/пометить stale; `422` — не retry; `5xx`/timeout/сеть —
backoff+jitter, кеш сохраняется, индикатор ненавязчив; GraphQL `200` с `errors`/partial не считается
полным успехом. Все ответы read-only; mock-тесты отдельно проверяют отсутствие write-запросов и
мутаций. При недоступности/неподтверждённости данных UI показывает «Нет данных», а не 0.

## 8. Уведомления и платформенные адаптеры

- Только три категории: упоминание, назначение исполнителем Issue/PR, запрос ревью пользователю на
  PR; источник — Issue/PR polling/timeline/reviews/etc. в объёме подтверждённой доступности
  (live-проверки #6 — `PENDING-LIVE`). Notifications API `/notifications*` не вызывается.
- Первый sync задаёт baseline без шторма; дедупликация по стабильным ID; не более одного системного
  уведомления на объект (Issue/PR) за 10 минут фактически прошедшего времени; события внутри окна
  остаются в локальном центре; отметка «прочитано» только локальная; лимит не меняет частоту sync.
- Неподтверждённые/недоступные категории не обещаются и не создают уведомлений (UI — «Нет данных»).
  При отказе/неподдержке ОС нативный adapter не роняет приложение — событие остаётся в локальном
  центре.
- **Platform adapters:** окно без always-on-top/трея, drag только за центральные 50–70% заголовка,
  min 360×480 logical px + прокрутка, восстановление геометрии/монитора/DPI, один экземпляр,
  автозапуск (вкл. по умолчанию, отключаем, после ручного выхода не перезапускает до входа),
  системный URL handler, OS notifications, пути данных/логов. Desktop-layer/bottom-level —
  best-effort; fallback — обычное окно. Реализации — платформенные плагины/нативные вызовы в `shell`
  (кандидат — Tauri-плагины; конкретный runtime ожидает решения владельца); core работает через
  traits.

## 9. Готовность к будущему multi-account (без реализации в MVP)

Все записи кеша, `sync_state`, уведомлений и секретов ключуются `account_id`; `TokenProvider` и
`GitHubClient` scope-ированы аккаунтом; ключ keychain — `user id`; scheduler индексирует задачи по
`(account_id, category, endpoint)`. В MVP активен один аккаунт и нет UI переключения; это не
добавляет функциональность, но исключает миграцию схемы при будущем расширении.

## 10. Стратегия тестирования и подмены GitHub API

- **Rust unit (core):** domain mapping, сортировка, приоритеты, границы 24/72 ч по фактически прошедшим
  UTC-часам, дедуп/baseline/лимит 10 мин (fake clock 9:59/10:00/10:01), redaction, миграции SQLite,
  CRUD/транзакции/восстановление, валидация config/UI State/импорта, state machine auth.
- **Integration с mock HTTP:** контракты `C-AUTH-01..05`, `C-PROF-01`, `C-REPO-01/02`,
  `C-ISSUE-01..04`, `C-PR-01/02`, `C-PROJ-01/02`, `C-ACT-01/02`, `C-SRCH-01`, `C-NOTIF-01`,
  `C-RATE-01`, `C-GQL-01`; configurable `GITHUB_API_BASE`/`GITHUB_OAUTH_BASE`; проверка заголовков
  (Bearer, Accept, API version, User-Agent, If-None-Match), ETag/304, `Link`/cursor,
  `X-Poll-Interval`, `Retry-After`, 401/403/404/410/422/429/5xx, GraphQL partial, отмены,
  single-flight, shutdown, отсутствие write-запросов/мутаций. Секреты в фикстурах только
  синтетические; native keychain подменяется mock-store только в unit-тестах.
- **Frontend:** unit/component-тесты (стек и test runner ожидают решения владельца; кандидат —
  Vitest + Testing Library для Svelte) на состояния загрузки/пусто/«Нет данных»/ошибки, i18n EN/RU,
  настройки, уведомления, переключение вкладок и виртуализацию; IPC-контракты типизированы и
  проверяются на согласованность DTO.
- **CI/QA:** format, lint (clippy для Rust core; линтер frontend — после выбора технологии, кандидат —
  ESLint), unit/integration, сборка shell для выбранного runtime (кандидат — Tauri) для целевых ОС;
  без реальных секретов. До решения владельца runtime-зависимые шаги сборки не закрепляются.
  Live-проверки `L-*` — отдельно, на тестовом GitHub App/аккаунте/организации, redacted-доказательства,
  не в PR CI; OS-матрица (Windows 11, macOS, Manjaro/Debian Stable KDE Wayland/X11; Ubuntu/Fedora
  GNOME — дополнительные) — ручные/интеграционные проверки #10/#25/#27. Независимые Code Review и QA —
  до статуса «Принято» (исполнитель не принимает свою работу).

## 11. Риски, ограничения и открытые зависимости

1. **WebView различия (в случае выбора webview-рантайма, кандидат — Tauri):** системные WebView
   (WebKitGTK, WKWebView, WebView2) по-разному поддерживают прозрачность, шрифты, анимации, drag-зоны
   и позиционирование. Требуется проверка на матрице ОС; fallback — непрозрачный фон/обычное окно;
   поведение документируется, а не обещается.
2. **Окна и Linux:** Wayland обычно не даёт клиенту задавать координаты окна; desktop-layer/
   bottom-level зависит от DE/WM/compositor (X11 EWMH, Layer Shell); always-on-top запрещён.
   Конкретные версии ОС/пакеты/сессии — техническая зависимость #5/#10/#25; поддержка не
   заявляется без теста. Автозапуск и упаковка различаются по ОС.
3. **GitHub API (`PENDING-LIVE` #6):** Device Flow, refresh/rotation/revoke, private/org coverage,
   Projects v2 и источники трёх категорий уведомлений не проверены live. Ограничения по
   документации: Notifications API недоступен для App token; personal Projects v2 REST
   `UNAVAILABLE` (GraphQL negative — live); private/internal contributions требуют `read:user`
   (недоступен Apps); team review requests без `Members` не подтверждаются; упоминания в
   комментариях/review требуют live. Fallback — «Нет данных»/ограничение; PAT не добавляется;
   permissions не расширяются. Device Flow имеет security caveat: показывать только официальный
   `https://github.com/login/device`, не открывать произвольный `verification_uri`, предупреждать
   о проверке имени App, не логировать `device_code`/токены.
4. **Rate limits:** общий бюджет пользователя (5 000 REST/час, 5 000 GraphQL points/час, search
   30/мин authenticated) может исчерпаться другими приложениями; без ETag/304 и категорийных TTL
   минутный sync быстро упирается в лимит. GraphQL не имеет ETag/304; Events не real-time.
5. **Keychain:** Linux Secret Service может отсутствовать/быть заблокирован; при недоступности —
   понятная ошибка без plaintext-fallback. Синхронные вызовы keyring — только в отдельном потоке;
   mock-store не должен попасть в release.
6. **Benchmark:** сравнительные замеры кандидатов shell/runtime (Tauri vs Qt) не требуются для MVP и
   не являются выбором runtime; baseline/пороги регрессии фиксируются после MVP-профиля по PRD 5.16.
   До этого числовые цели не заявляются.
7. **Границы MVP:** нет multi-account UI, write-операций, GitHub Notifications feed, auto-update,
   автоматического резервного копирования, отдельных настроек шрифта/плотности/скругления,
   собственного backend и телеметрии.
8. **Неутверждённый runtime/frontend:** shell/runtime (кандидат — Tauri 2) и frontend-технология
   (кандидат — Svelte 5) не выбраны; преждевременная привязка к ним усложнит альтернативы. Митигация —
   runtime-agnostic core, traits/порты, IPC-контракт и owner decision gate (раздел 12);
   runtime-зависимые реализации не начинаются до решения владельца.

## 12. Статус и блокеры приёмки

- ADR фиксирует архитектурные границы и контракты (core/IPC) для параллельной реализации и
  **не реализует код** и не переписывает PRD.
- **Owner decision gate (до реализации runtime/frontend-зависимых частей):**
  - Выбор shell/runtime (кандидат — Tauri 2) и frontend-технологии (кандидат — Svelte 5 +
    TypeScript/Vite) — за владельцем продукта; отдельное решение/ADR требуется до начала
    runtime-зависимой реализации. Ни Tauri 2, ни Svelte 5 не считаются выбранными или обязательными.
  - До решения core остаётся runtime-agnostic: domain, GitHub API, storage, settings, sync,
    notifications, logging, security и IPC-контракт не зависят от Tauri/Svelte/иного runtime; никакая
    реализация не может зависеть от неутверждённого runtime или frontend-стека.
  - Runtime-зависимые адаптеры (`shell`, транспорт IPC, UI), их тесты и CI-сборки не считаются
    окончательными до утверждения runtime; при выборе иных технологий обновляется только
    runtime/frontend-часть ADR, границы core и контракты сохраняются.
  - Статус ADR остаётся `Proposed`.
- **Блокер:** независимый Code Review (архитектурные риски) и QA-проверка превратимости решений в
  тесты **недоступны в рамках этой задачи** (один исполнитель, ревьюер не назначен). Поэтому
  статус — `Proposed`, а не `Accepted`; Vikunja #5 не переводится в Done/«Принято».
- Зависимость от #6: live-проверки GitHub API остаются `PENDING-LIVE`; реализация AUTH/NOTIF и
  соответствующие тесты не считаются окончательно подтверждёнными до их выполнения.
- После независимого review/QA обновить статус ADR и матрицу трассируемости в PR/задаче #5.
