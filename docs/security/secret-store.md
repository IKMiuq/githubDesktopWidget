# Системное хранилище GitHub credentials

Документ описывает реализацию безопасного хранения GitHub App credentials (Vikunja #12)
по ADR-001 (раздел 6, `docs/architecture/ADR-001-MVP.md`) и PRD (FR-AUTH-3, FR-STORE-2,
FR-STORE-5, SEC-3, SEC-4, AC-AUTH-3, AC-OS-5, AC-SEC-6).

## 1. Границы и состав

Код находится в самостоятельном Rust-крейте `crates/secure-credentials`:

| Компонент | Назначение |
|---|---|
| `GitHubCredentials` | Валидированная запись аккаунта: `account_id` (числовой GitHub user id), access/refresh token, сроки действия. Не реализует `Serialize`/`Deserialize`, `Debug` редактирует токены, `Drop` вызывает `zeroize`. |
| `SecretStore` | Порт предметной области: `store`, `load`, `delete`. Используется сервисом `auth` (Vikunja #13). |
| `GitHubSecretStore<B>` | Реализация `SecretStore` поверх низкоуровневого `SecretBackend`: сериализация, версия схемы, проверка целостности записи, ключи. |
| `SecretBackend` | Низкоуровневый контракт `store_raw` / `load_raw` / `delete_raw` для одного ключа. |
| `KeyringBackend` | Нативный адаптер ОС на `keyring = 3.6.3` с явно включёнными native features. |
| `KeyringSecretStore` | Синоним `GitHubSecretStore<KeyringBackend>` для приложения. |
| `SecretStoreError` | Стабильные коды ошибок без секретных данных в `Display`/`Debug`. |

Модуль не зависит от Tauri, frontend, SQLite, конфигурации и логирования. Интеграция в
shell/IPC и жизненный цикл Device Flow относятся к задачам #9 и #13; здесь фиксируется
контракт, который они используют. Single-flight refresh и оркестрация ротации относятся к
сервису `auth` (#13); хранилище обеспечивает атомарную замену единственной записи.

## 2. Ключ и формат записи

- **Сервис keyring:** `io.github.ikmiuq.githubdesktopwidget` (идентификатор приложения
  из `src-tauri/tauri.conf.json`). Константа `KEYRING_SERVICE_NAME`.
- **Account (keyring user):** строка с десятичным числовым GitHub user id,
  `account_id.to_string()` (например, `"123456"`). Ключ стабилен и не зависит от логина.
- **Одна запись на аккаунт:** значение — единый JSON-объект версии 1:

```json
{
  "v": 1,
  "account_id": 123456,
  "access_token": "<access token>",
  "refresh_token": "<refresh token или null>",
  "expires_at": 1900000000,
  "refresh_expires_at": 1950000000
}
```

- `expires_at` и `refresh_expires_at` — Unix-время в секундах (для expiring user tokens
  GitHub: access ~8 ч, refresh ~6 мес.; `null` для неистекающих токенов).
- Запись обновляется целиком одной операцией keyring (`set_secret`): ротация пары
  access/refresh заменяет старую запись атомарно с точки зрения приложения, старая пара
  не остаётся вторым элементом.
- При чтении проверяются: версия `v == 1` (иначе `UnsupportedVersion`), совпадение
  `account_id` с ключом (иначе `AccountMismatch`), обязательные поля и валидность токенов
  (иначе `InvalidStoredData`). Отсутствующая запись — это `Ok(None)`.

## 3. Платформы и защита от mock-store

`keyring` зафиксирован на версии **3.6.3** (edition 2021, MSRV 1.75, совместим с Rust
1.77.2 проекта). У этой версии нет default features, и при отсутствии платформенной
feature она молча использует mock-хранилище. Поэтому:

1. В `Cargo.toml` явно включены все native features: `apple-native`, `windows-native`,
   `sync-secret-service`, `crypto-rust` (`default-features = false`).
2. `KeyringBackend` сам устанавливает платформенный билдер через cfg-гейтованные модули
   `keyring::macos::default_credential_builder()`,
   `keyring::windows::default_credential_builder()`,
   `keyring::secret_service::default_credential_builder()`. Если native feature не
   включена, соответствующий модуль не компилируется, и сборка падает — mock-store не может
   попасть в release-сборку.
3. Для неподдерживаемой ОС стоит `compile_error!`.
4. Unit-тесты используют собственный in-memory `MockSecretBackend` под `#[cfg(test)]` и не
   обращаются к реальному хранилищу ОС; в release-код он не попадает.

Целевые хранилища:

| ОС | Хранилище | Требования/ограничения |
|---|---|---|
| macOS | Keychain Services (`apple-native`) | Возможны блокировка связки ключей или системный запрос доступа; ошибки доступа возвращаются как `AccessDenied`/`PlatformFailure`. |
| Windows | Credential Manager (`windows-native`) | Обращения сериализуются мьютексом. |
| Linux | Secret Service по D-Bus (`sync-secret-service`, `crypto-rust`) | Нужны запущенный и разблокированный libsecret-совместимый Secret Service provider (например, KWallet с включённым Secret Service или GNOME Keyring) и системная библиотека D-Bus. В headless/без GUI-сессии хранилище недоступно. |

Вызовы `keyring` синхронные и блокирующие; backend сериализует их внутренним `Mutex`
(доступ к Secret Service/Credential Manager из нескольких потоков не рекомендуется).
Вызывающий код (`auth`/shell) обязан выполнять операции из выделенного blocking-потока или
пула, а не из UI-потока и не из async-рантайма напрямую.

## 4. Операции и ошибки

| Операция | Успех | Ошибки |
|---|---|---|
| `store(&GitHubCredentials)` | Валидирует credentials и записывает/заменяет единственную запись. | `InvalidCredentials` (пустой токен, user id 0, управляющие символы), `Unavailable`, `AccessDenied`, `PlatformFailure`, `SerializationFailure`. |
| `load(account_id)` | `Ok(Some(credentials))` или `Ok(None)`, если записи нет. | `InvalidStoredData`, `UnsupportedVersion`, `AccountMismatch`, `InvalidCredentials`, `Unavailable`, `AccessDenied`, `PlatformFailure`. |
| `delete(account_id)` | Удаляет запись; отсутствие записи — успех (идемпотентно). | `InvalidCredentials`, `Unavailable`, `AccessDenied`, `PlatformFailure`. |

`SecretStoreError::code()` возвращает стабильные машинные коды
(`secret_store_unavailable`, `secret_store_access_denied`, `secret_store_platform_failure`,
`secret_store_invalid_data`, `secret_store_unsupported_version`,
`secret_store_account_mismatch`, `secret_store_invalid_credentials`,
`secret_store_serialization_failure`, `secret_store_not_found`). Метод
`is_keychain_unavailable()` покрывает `Unavailable`, `AccessDenied` и `PlatformFailure`;
IPC-слой (#13/#9) мапит их в `keychain_unavailable` и показывает пользователю понятное
локализуемое сообщение.

**Fallback:** только явная ошибка. При недоступном/заблокированном хранилище приложение не
падает, не пишет токены в конфиг, SQLite, UI State, логи, диагностику, экспорт или URL и не
использует plaintext-хранилище; уже закешированные данные остаются доступны в режиме
просмотра (PRD FR-STORE-5, AC-OS-5, SEC-4).

**Disconnect/logout:** `SecretStore::delete(account_id)` удаляет credentials; повторный
вызов безопасен. Удаление account-scoped локальных данных и остановка запросов/таймеров
выполняются сервисами #13/#11/#15 по FR-STORE-5; после re-auth новая запись заменяет
старую.

## 5. Безопасность

- Токены не попадают в `Debug`: `GitHubCredentials` печатает `[REDACTED]`, ошибки не
  содержат секретов, паники на секретах отсутствуют (отравленный `Mutex` восстанавливается
  без паники).
- `GitHubCredentials` и внутренняя `StoredCredentialsV1` очищают токены через `zeroize` при
  `Drop`; буфер сериализованного JSON оборачивается в `Zeroizing<String>`, буфер чтения —
  в `Zeroizing<Vec<u8>>`.
- Крейт не использует logging/tracing и не пишет токены в файлы или stdout.
- `GitHubCredentials` намеренно не реализует `Serialize`/`Deserialize` — токены нельзя
  случайно сериализовать в конфиг, UI State, экспорт или IPC DTO. Внутренняя запись
  keychain сериализуется только в `GitHubSecretStore::store`.
- Валидация отклоняет пустые токены, `account_id == 0` и управляющие символы; запись
  проверяется на соответствие ключу аккаунта.
- В репозитории и тестах используются только синтетические плейсхолдеры; unit-тесты не
  создают файлов и логов с секретами.

## 6. Тесты и проверки

Автоматические unit-тесты (`crates/secure-credentials/src/tests.rs`, 24 теста) с mock
backend покрывают:

- успешный round-trip всех полей, запись без refresh token, значения по умолчанию для
  необязательных полей;
- атомарную замену единственной записи при ротации пары токенов;
- изоляцию аккаунтов по числовому user id;
- `load` отсутствующей записи (`None`) без создания записи;
- идемпотентное удаление при Disconnect и недоступность удалённых credentials;
- ошибки доступа/недоступности хранилища (`Unavailable`, `AccessDenied`, `PlatformFailure`)
  без plaintext-fallback;
- повреждённую запись, отсутствующие обязательные поля, неподдерживаемую версию схемы,
  несовпадение `account_id`, невалидные credentials;
- редактирование токенов в `Debug` и отсутствие секретов в `Display`/`Debug` ошибок;
- стабильные коды ошибок, классификацию `is_keychain_unavailable`, маппинг ошибок
  `keyring`, константы сервиса и ключа;
- конструктор нативного хранилища без обращения к keychain ОС.

Команды (из корня репозитория):

```sh
cargo fmt --manifest-path crates/secure-credentials/Cargo.toml --all -- --check
cargo clippy --manifest-path crates/secure-credentials/Cargo.toml --all-targets --all-features -- -D warnings
cargo test --manifest-path crates/secure-credentials/Cargo.toml --all-targets
```

Нативный доступ к ОС в unit/CI-тестах намеренно не выполняется (он мог бы создать записи
в реальной связке ключей и вызвать системный запрос). Ручная проверка на целевых ОС
(обязательная матрица QA — macOS, Windows 11, Manjaro/Debian KDE Wayland/X11; Ubuntu/Fedora
GNOME — best-effort):

1. Сохранить синтетические credentials через небольшой smoke-бинарь/интеграционный тест
   приложения, убедиться, что системное хранилище запросило доступ, а запись видна в
   Keychain/Credential Manager/Secret Service.
2. Прочитать credentials и сверить поля; проверить отсутствие токенов в `config.json`,
   `ui-state.json`, `cache.db`, логах, диагностике и экспорте настроек.
3. Заблокировать/остановить Secret Service (Linux) или запретить доступ к Keychain
   (macOS) и убедиться в ошибке `keychain_unavailable` без падения и без plaintext-fallback.
4. Выполнить Disconnect и убедиться, что запись удалена из системного хранилища и
   `load(account_id)` возвращает `None`.

## 7. Live-проверка macOS Keychain (Vikunja #12)

Дата и время: 2027-01-01 17:44 UTC (2027-01-01 20:44 MSK).
Хост: macOS 26.3 (build 25D125), `rustc 1.100.1`, `cargo 1.100.1`.
Проверенный коммит: `eb9425b42e70cce3d9ed1c51b31be0a26af14faa`.

Проверка выполнялась временным Cargo-бинарем вне репозитория, который зависит от
`crates/secure-credentials` и использует публичный API `KeyringSecretStore::native()`.
Синтетические credentials (числовой user id `918273645` и плейсхолдеры токенов) не
выводились в stdout и не сохранялись в файлы. Последовательность операций:

| Шаг | Операция | Результат |
|---|---|---|
| 1 | `store` синтетической записи в Keychain (`io.github.ikmiuq.githubdesktopwidget` / `918273645`) | PASS |
| 2 | `load` и сверка всех полей записи (account id, access/refresh token, `expires_at`, `refresh_expires_at`) | PASS |
| 3 | `delete` | PASS |
| 4 | повторный `delete` (идемпотентность Disconnect) | PASS |
| 5 | `load` после удаления вернул `Ok(None)` (запись отсутствует) | PASS |

Первая попытка в песочнице агента завершилась ошибкой записи в Keychain
`UNIX[Operation not permitted]` (доступ к Keychain запрещён ограничениями окружения, не
кодом крейта); после одного cause-based повтора с расширенными правами, одобренными
пользователем, все пять шагов прошли успешно. Секреты и локальные пути в доказательства
не включены.

Проверки кода (из корня репозитория, exit 0):

```sh
cargo fmt --manifest-path crates/secure-credentials/Cargo.toml --all -- --check
cargo clippy --manifest-path crates/secure-credentials/Cargo.toml --all-targets --all-features -- -D warnings
cargo test --manifest-path crates/secure-credentials/Cargo.toml --all-targets
```

Результаты: форматирование — PASS; clippy со строгими предупреждениями — PASS; тесты —
PASS (`24 passed; 0 failed; 0 ignored`).

Windows 11 (Credential Manager) и Linux (Secret Service/D-Bus) на этом хосте недоступны
(хост macOS), их live-проверка не выполнялась и остаётся обязательной отдельной задачей
QA-матрицы (#25/#27); macOS-статус live-проверки закрыт. Unit-тесты по-прежнему
покрывают общую логику и контракт.
