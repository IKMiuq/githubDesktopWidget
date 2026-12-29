# Technical Feasibility Report — GitHub App Device Flow

| Поле | Значение |
|---|---|
| Задача | Vikunja #6 — «Подтвердить GitHub App Device Flow, permissions и ограничения API» |
| Статус документа | **Предварительный (preliminary)** technical feasibility report; задача #6 **не закрывается** этим документом |
| Дата проверки | 2026-12-30 (MSK) / 2026-12-29 (UTC); официальные источники и безопасные probe — 2026-12-29 UTC |
| Роль | System Architect / Backend Security |
| Область | GitHub.com (не GitHub Enterprise Server), desktop-приложение, read-only MVP |
| Связанные документы | `docs/PRD.md` (версия с решениями владельца от 2026-12-30, коммит `3b2afdb`; этим отчётом не изменялся), задачи #4, #5, #12, #13, #14, #15, #16, #17, #22, #25, #26 |
| Секреты | Не использовались. Реальные GitHub App, client ID, client secret, private key, PAT и access/refresh tokens не создавались и не запрашивались |
| Продуктовые рамки (PRD 2026-12-30) | Уведомления MVP — только 3 утверждённые категории: упоминание, назначение исполнителем Issue/PR, запрос ревью пользователю на PR; лимит ≤1 системного уведомления на объект (Issue/PR) за 10 минут фактически прошедшего времени; недоступное/неподтверждённое → «Нет данных»; Q-4/Q-5 закрыты, остальные категории вне MVP |
| Итог | **Conditional Go**: Device Flow и минимальная read-only матрица подтверждены официальной документацией; остаются обязательные live-проверки с тестовым GitHub App, а также технические ограничения (personal Projects v2, Notifications API, private contributions, team review requests, полнота источника упоминаний в комментариях/review) |

## 0. Как читать документ и статусы подтверждения

Документ фиксирует только то, что подтверждено официальной документацией GitHub и/или минимальным безопасным запросом без секретов. Всё, что требует реального GitHub App client ID и пользовательского токена, честно помечено как `PENDING-LIVE` и вынесено в блокеры раздела 11.

| Обозначение | Значение |
|---|---|
| `DOC` | Подтверждено официальной документацией GitHub (REST/GraphQL reference и guides, ссылки в разделе 10). Для REST-эндпоинтов проверялись также встроенные в официальные страницы метаданные операции: `userToServerRest` (GitHub App user access token), `serverToServer` (installation token), `fineGrainedPat`, `allowsPublicRead`, список permissions. |
| `DOC+PROBE` | Дополнительно подтверждено минимальным безопасным запросом без токена (зафиксировано в разделе 10.2). |
| `PENDING-LIVE` | Официальная документация есть, но фактическое поведение с реальным GitHub App user access token и/или реальным App ID не проверено в этой задаче (нет секретов/токенов по условию). |
| `UNAVAILABLE` | Официальная документация явно указывает, что endpoint не работает с GitHub App user access token (и/или с GitHub App токенами вообще). |

Сокращения покрытия в матрице endpoints:

- `AUTH` — требуется user access token; публичного доступа нет.
- `PUB` — публичные ресурсы GitHub доступны с user access token (у GitHub App есть implicit public read при действии от имени пользователя); установка App на аккаунт для публичных ресурсов не обязательна. Для части endpoints публичный доступ без авторизации также подтверждён probe/документацией.
- `PRIV*` — приватные репозитории/ресурсы: нужна установка GitHub App на аккаунт-владелец, выбор репозиториев (`All`/`Only select`), доступ пользователя к ресурсу и нужное read-only permission. Иначе API возвращает `403`/`404` или ресурс отсутствует в списках.
- `ORG*` — ресурсы организации (private org repos, org Projects v2): нужна установка App на организацию, одобрение владельцем организации запрошенных permissions и доступ пользователя. Иначе `403`/`404` или ресурс не возвращается.
- `N/A` — endpoint недоступен с выбранным типом токена; для MVP не используется, данные не обещаются.

> Важно: `*` в `PRIV*`/`ORG*` — обязательное условие установки и выдачи permission. Установка App и авторизация пользователя — **разные действия**; Device Flow авторизует пользователя, но не устанавливает App на аккаунт/организацию.
>
> Терминология fallback: в обновлённом PRD (2026-12-30) для недоступных, отсутствующих или неподтверждённых данных используется **«Нет данных»** (EN «No data»), а не 0/пустое место/выдуманное значение. В таблицах отчёта `partial`/«частичное/ограниченное состояние» — техническое описание того же fallback (UI показывает «Нет данных» и пояснение ограничения), если явно не указано иное.

## 1. Ключевые выводы

1. **GitHub App Device Flow поддерживается официально.** Для GitHub App включается флажок **Enable Device Flow** в настройках приложения (`Settings → Developer settings → GitHub Apps → Edit → Identifying and authorizing users`). Используется публичный `client_id` (не `app_id`), client secret для Device Flow не нужен; `Callback URL` для Device Flow игнорируется. Устройство/пользователь получают `device_code`/`user_code`, пользователь вводит код на `https://github.com/login/device`, приложение опрашивает `POST https://github.com/login/oauth/access_token` с `grant_type=urn:ietf:params:oauth:grant-type:device_code`.
2. **Авторизация и установка разделены.** Device Flow создаёт user access token (`ghu_...`). Публичные ресурсы доступны через implicit public read; приватные репозитории, приватные Issues/PR и приватные org Projects требуют установки App на аккаунт/организацию и выдачи permissions. Onboarding должен включать шаг установки App и проверку `GET /user/installations`; одного Device Flow недостаточно для приватных данных.
3. **Минимальная матрица — 4 read-only permission:**
   - Repository permissions: **Metadata — read**, **Issues — read**, **Pull requests — read**;
   - Organization permissions: **Projects — read**.
   Профиль, публичные события и публичные contributions не требуют дополнительных GitHub App permissions (или используют implicit public read); `Profile` permission — write-only и не запрашивается; `Email addresses`, `Contents`, `Actions`, `Administration`, `Members`, `Events` не запрашиваются. Write permissions отсутствуют.
4. **Refresh без client secret для Device Flow возможен.** Официальная документация: при refresh `client_secret` требуется, **кроме случая, когда токен был получен через Device Flow**. Access token живёт 8 часов, refresh token — 6 месяцев (значение `refresh_token_expires_in=15897600` с); refresh ротируется: старые access и refresh токены перестают работать. Приложение обязано делать refresh single-flight и атомарно сохранять новую пару.
5. **App-side revoke без client secret недоступен.** `DELETE /applications/{client_id}/token` и `DELETE /applications/{client_id}/grant` требуют Basic auth `client_id:client_secret`. Публичный desktop-клиент не должен иметь client secret, поэтому отзыв выполняется пользователем в GitHub UI (`Settings → Integrations → Applications → Authorized GitHub Apps → Revoke`) или локальным Disconnect с удалением токенов из keychain; приложение обнаруживает отзыв по `401` и переходит в re-auth без удаления кеша (явный Disconnect — отдельный сценарий по PRD: удаление токенов и account-scoped локальных данных по FR-STORE-5).
6. **Notifications REST API недоступен с GitHub App user token.** Официальная документация: `/notifications`, `/notifications/threads/{thread_id}`, `/repos/{owner}/{repo}/notifications` и mark-read endpoints работают только с classic PAT (`notifications`/`repo` scopes); GitHub App user/installation tokens и fine-grained PAT не поддерживаются. В MVP — только локальный центр и нативные OS-уведомления по **трём утверждённым PRD категориям**: упоминание, назначение исполнителем Issue/PR, запрос ревью пользователю на PR; остальные категории (статус, новые PR, review-статус, комментарии, Actions) вне MVP. Для назначения и direct user review request официальные endpoints/события подтверждены; для упоминаний body-mentions подтверждаются `filter=mentioned`/timeline `mentioned`/search `mentions:`, но упоминания в комментариях/review требуют live-подтверждения. Недоступная/неподтверждённая категория не реализуется, не обещается и показывает «Нет данных». Лимит: ≤1 системного уведомления на объект (Issue/PR) за 10 минут; дедуп; локальная отметка; PAT не добавляется.
7. **Organization Projects v2 доступны, personal user Projects v2 — нет.** REST endpoints `/orgs/{org}/projectsV2*` работают с GitHub App user access token при Organization permission `Projects: read`. REST endpoints `/users/{username}/projectsV2*` официально **не работают** с GitHub App user token, GitHub App installation token и fine-grained PAT. Для personal Projects v2 у GitHub Apps нет account/user permission `Projects`; GraphQL-доступ с user token требует отдельной live-негативной проверки, но по документации ожидается недоступность. Fallback: показывать доступные org/team Projects, personal-секцию показывать как «Нет данных»/ограничение, не обещать personal Projects v2 без отдельного решения (и без PAT в MVP).
8. **Private/internal contributions не гарантированы.** GraphQL `ContributionsCollection` включает вклад из private/internal репозиториев только при наличии `read:user` scope. У GitHub App user token нет OAuth scopes (`scope` в ответе всегда пустой; для GitHub Apps scopes не управляют permissions). Ожидаемо доступны публичные contributions; private/internal — `PENDING-LIVE`; fallback — показывать доступные периоды/«Нет данных» для недоступного и явно помечать неполноту, не синтезировать цифры.
9. **Rate limits и polling — ключевой архитектурный риск.** GitHub App user access token расходует общий лимит пользователя: 5,000 REST-запросов/час и 5,000 GraphQL points/час (shared с другими токенами/приложениями пользователя). Search — 30 запросов/мин (authenticated), `/rate_limit` — отдельный endpoint без списания primary limit. Conditional `GET` с `ETag/If-None-Match` не списывает primary REST limit **только если запрос корректно авторизован и получен `304`** (без Authorization наш probe показал списание лимита даже при `304`). GraphQL не имеет документированного ETag/304. Events API имеет `X-Poll-Interval` (в probe — `60`), лимит 300 событий/30 дней и задержку 30 секунд–6 часов; уведомления MVP должны строиться на Issues/PR polling (три категории), а не на Events API. Дефолтная минутная синхронизация должна быть категорийной и учитывать ETag/304, `Retry-After`, `x-ratelimit-reset`, `X-Poll-Interval` и стоимость GraphQL; лимит 10 минут на объект не меняет частоту синхронизации.
10. **Безопасное хранение — только системное защищённое хранилище ОС.** Access и refresh tokens хранятся в macOS Keychain / Windows Credential Manager / Linux Secret Service (libsecret/KWallet) через Rust-абстракцию (кандидат — crate `keyring`), не попадают в конфиг, UI State, SQLite, логи, диагностику, экспорт, frontend/IPC и URL. При недоступности хранилища — понятная ошибка, без plaintext-fallback. Linux Secret Service может отсутствовать/быть заблокирован; вызовы синхронные/блокирующие; при сборке без native feature `keyring` использует mock-store — это нужно исключить проверкой сборки.
11. **Device Flow имеет отдельный security-caveat.** GitHub best practices прямо предупреждают, что Device Flow не требует redirect URI и может использоваться для фишинга/имитации приложения; включать его следует осознанно, показывать только официальный `verification_uri` (`https://github.com/login/device`), не открывать произвольные URL из ответа и не позволять пользователю вводить код на стороннем сайте. PRD уже выбрал Device Flow; риск и митигации фиксируются здесь и должны быть учтены в #13/#12.
12. **Вердикт:** MVP технически реализуем на GitHub App Device Flow с read-only матрицей из 4 permissions, при условии:
    - регистрации тестового GitHub App и включения Device Flow (блокер AUTH);
    - live-подтверждения permission/coverage и lifecycle сценариев с тестовым аккаунтом/организацией;
    - принятия fallback «Нет данных»/ограничение для personal Projects v2, Notifications API, private contributions, team review requests и неподтверждённых источников упоминаний;
    - live-подтверждения источников и тестовых данных для трёх утверждённых категорий уведомлений (упоминание, назначение исполнителем, запрос ревью);
    - реализации безопасного keychain-хранилища и категорийного планировщика с ETag/304/backoff.

## 2. Регистрация GitHub App и Device Flow

### 2.1. Чек-лист регистрации (DOC; фактическая регистрация — PENDING-LIVE)

1. Владелец: личный аккаунт или организация, где владелец имеет право управлять Apps. Для теста: `Settings → Developer settings → GitHub Apps → New GitHub App`.
2. **Basic information:** имя (уникальное, до 34 символов), описание, Homepage URL (можно URL репозитория). Callback URL не нужен и игнорируется при Device Flow; Setup URL не нужен.
3. **Identifying and authorizing users:**
   - `Request user authorization (OAuth) during installation` — **не включать** (это web flow с callback; наш путь — Device Flow);
   - `Enable Device Flow` — **включить** (можно при создании или позже в `Identifying and authorizing users`).
4. **Expire user authorization tokens:** оставить включённым (GitHub strongly recommends; новые приложения на GitHub.com с 5 января 2027 года поддерживают только expiring user tokens). Если приложение зарегистрировано до этой даты и expiry отключён, код всё равно должен корректно обрабатывать ответ без `expires_in`/`refresh_token`, но для MVP рекомендуется включить expiry. Доступен также `scope=offline_access` в Device Flow для принудительного получения expiring token, если expiry выключен в настройках.
5. **Webhook:** `Active` — **снять** (у desktop-приложения нет входящего HTTP-сервера; webhook-события, включая `github_app_authorization`, приниматься не будут; отзыв обнаруживается по `401`). `Subscribe to events` — ничего не выбирать.
6. **Permissions:** выставить ровно минимальную read-only матрицу из раздела 3:
   - Repository: `Metadata` — Read-only; `Issues` — Read-only; `Pull requests` — Read-only;
   - Organization: `Projects` — Read-only;
   - Account permissions — No access; остальные — No access.
7. **Where can this app be installed?**
   - для теста/закрытой проверки — `Only on this account`;
   - для распространения MVP — `Any account` (иначе другие пользователи/организации не смогут установить приложение; сделать private-приложение публичным после установки на чужие аккаунты нельзя). Решение о видимости — продуктово-организационное.
8. Создать приложение. **Client ID** — публичный идентификатор, его можно хранить в конфигурации сборки/приложения. **Client secret и private key** не нужны для Device Flow user token; **не** встраивать их в desktop-приложение, репозиторий, логи или экспорт. App ID и Client ID — разные значения.
9. **Установка App (отдельный шаг):** `Install App` → выбрать аккаунт/организацию → `All repositories` или `Only select repositories` → `Install`. При установке на организацию владелец организации одобряет organization/repository permissions. При последующем добавлении repository/organization permissions установки не получают новые права, пока владелец аккаунта/организации не одобрит их; account permissions требуют одобрения каждым пользователем. Это нужно учитывать в UX (понятное сообщение о необходимости переустановки/одобрения прав).

### 2.2. Device Flow: протокол, ответы и ошибки (DOC; live=PENDING-LIVE)

| Шаг | Запрос | Параметры | Успешный ответ (JSON при `Accept: application/json`) |
|---|---|---|---|
| 1. Запрос кодов | `POST https://github.com/login/device/code` | `client_id` (обязательно); `scope` — для GitHub Apps допустим только `offline_access` (не permissions; нужен только чтобы принудительно получить expiring token, если expiry выключен в настройках) | `device_code` (40 символов), `user_code` (8 символов с дефисом, например `WDJB-MJHT`), `verification_uri` = `https://github.com/login/device`, `expires_in` = 900 по умолчанию, `interval` = 5 по умолчанию |
| 2. Показ кода | — | Показать `user_code`, `verification_uri`; открыть системный браузер на `https://github.com/login/device`; предложить копирование кода | — |
| 3. Polling токена | `POST https://github.com/login/oauth/access_token` | `client_id`, `device_code`, `grant_type=urn:ietf:params:oauth:grant-type:device_code`; опционально `repository_id` (ограничить токен одним репозиторием — не требуется для MVP) | `access_token` (`ghu_...`), `token_type: bearer`, `scope: ""`; при expiring token: `expires_in: 28800`, `refresh_token` (`ghr_...`), `refresh_token_expires_in: 15897600` (в документации описано как 6 месяцев) |
| 4. Refresh | `POST https://github.com/login/oauth/access_token` | `client_id`, `grant_type=refresh_token`, `refresh_token`; `client_secret` **не требуется, если токен получен через Device Flow** (в остальных случаях — требуется) | Новая пара access+refresh; старые access и refresh токены становятся недействительными (ротация) |
| 5. Re-auth | повторить шаг 1 | — | При `bad_refresh_token`/истечении refresh token (6 месяцев)/отзыве — новый Device Flow без удаления кеша и настроек |

**Polling-ограничения и ошибки Device Flow:**

| Правило/ошибка | Поведение |
|---|---|
| Интервал | Опрашивать `POST /login/oauth/access_token` не чаще, чем указано в `interval` (по умолчанию 5 с). Не делать параллельных poll-запросов; один in-flight poll. |
| `authorization_pending` | Пользователь ещё не ввёл код; ждать `interval` и повторить. |
| `slow_down` | Добавляет +5 секунд к минимальному интервалу (использовать обновлённый `interval` из ответа/увеличивать на 5 с); не игнорировать. |
| `expired_token` | `device_code`/`user_code` истекли (по умолчанию 900 с); остановить polling, предложить запустить Device Flow заново. |
| `access_denied` | Пользователь отменил авторизацию; код больше не использовать; остановить polling; понятное сообщение. |
| `device_flow_disabled` | В настройках App не включён Device Flow; показать ошибку конфигурации, не повторять бесконечно. |
| `incorrect_client_credentials` / `incorrect_device_code` / `bad_verification_code` / `unsupported_grant_type` | Терминальные ошибки; остановить polling; залогировать только тип ошибки без секретов. |
| Сеть/5xx | Backoff+jitter с ограниченным числом повторов; не превышать окно `expires_in`; по истечении — новый код только по действию пользователя. |
| Отмена/закрытие | Отмена пользователем или полное завершение приложения немедленно останавливает polling и таймеры; никаких запросов после выхода. |
| Rate limits | 50 отправок кода пользователем в час на приложение (OAuth device flow docs; применимость к GitHub App — подтвердить live); 2,000 OAuth access token запросов/час на GitHub Apps/OAuth apps (secondary limit). |
| Формат ответа | По умолчанию `application/x-www-form-urlencoded`; для предсказуемого JSON передавать `Accept: application/json`. `device_code` и токены не логировать; `user_code` можно показывать только в UI авторизации. |

**Безопасный минимальный probe (без секретов):** `POST /login/device/code` и `POST /login/oauth/access_token` с заведомо несуществующим `client_id` и `Accept: application/json` вернули `HTTP 404 {"error":"Not Found"}` (оба endpoint). Это не позволяет проверить документированные коды `device_flow_disabled`, `authorization_pending`, `slow_down` и т.п.; для них нужен реальный тестовый App client ID и live-проверка (блокер). Подробности — раздел 10.2.

### 2.3. Установка App и обнаружение доступных ресурсов (DOC; live=PENDING-LIVE)

- После Device Flow выполнить `GET /user/installations` (user token only, permission не требуется). Ответ содержит установки, доступные пользователю, с `account` (`User`/`Organization`), `permissions` и `repository_selection`.
- Для каждой установки: `GET /user/installations/{installation_id}/repositories` (требует `Metadata: read`) — список репозиториев, доступных пользователю в рамках установки, с `permissions`. Это предпочтительный источник для списка репозиториев виджета, разделения личный/рабочий и проверки coverage.
- Если установок нет или нужной организации нет — показать инструкцию установить App (через страницу приложения/Install App) и обновить данные после установки. Без установки доступны только публичные ресурсы (implicit public read) и профиль.
- `GET /installation/repositories` — **installation access token only**; с user access token не использовать. Installation tokens/private key/JWT в desktop-приложении не применяются.
- Если пользователь удалён из организации, SSO-сессия не активна или организация удалила установку, доступ пропадает; периодически перепроверять `/user/installations` и обрабатывать `401/403/404` как частичные/недоступные данные (best practices GitHub рекомендуют регулярно проверять установки).

## 3. Минимальная permission matrix

### 3.1. Запрашиваемые permissions (все — read-only)

| Permission | Тип | Уровень | Зачем нужен (обоснование) | Где используется | Если permission отсутствует / fallback |
|---|---|---|---|---|---|
| **Metadata** | Repository | read | Доступ к метаданным репозиториев и спискам доступных репозиториев; необходим для discovery, сортировки по активности, определения owner/private/org и repo events | `GET /user/installations/{id}/repositories`, `GET /user/repos`, `GET /users/{username}/repos`, `GET /orgs/{org}/repos`, `GET /repos/{owner}/{repo}`, `GET /repos/{owner}/{repo}/events` | Скрыть приватные репозитории/метаданные; показать публичные через public read; для недоступных данных — «Нет данных»; не запрашивать дополнительные права |
| **Issues** | Repository | read | Чтение Issues, timeline событий, комментариев и issue field values (включая Priority); основа категорий уведомлений «Назначение исполнителем» (Issue) и «Упоминание» (Issue/комментарии), а также UI задач | `GET /issues`, `GET /orgs/{org}/issues`, `GET /repos/{owner}/{repo}/issues`, `GET .../issues/{n}`, `GET .../issues/{n}/timeline`, `GET .../issues/{n}/issue-field-values`, `GET .../issues/comments` | Скрыть Issues/«Без проекта» и зависящие категории уведомлений; Projects/PR могут отображаться частично; UI показывает «Нет данных»/ограничение |
| **Pull requests** | Repository | read | Чтение Pull Requests, review-состояний, запросов ревью и review-комментариев; основа PR-группы, категории «Запрос ревью», review-состояний в Tasks и упоминаний в PR/review | `GET /repos/{owner}/{repo}/pulls`, `GET .../pulls/{n}`, `GET .../pulls/{n}/reviews`, `GET .../pulls/{n}/requested_reviewers`, `GET .../pulls/{n}/comments` | Скрыть PR-группу и зависящие категории уведомлений; Issues/Projects остаются; UI показывает «Нет данных»/ограничение |
| **Projects** | Organization | read | Чтение organization/team Projects v2: список проектов, поля (включая single-select Priority), элементы и их поля; project-first вкладка Tasks для рабочих проектов | `GET /orgs/{org}/projectsV2`, `GET .../projectsV2/{n}`, `GET .../fields`, `GET .../items` | Скрыть рабочие/организационные проекты; показать доступные проекты и сообщение об ограничении. Personal Projects v2 при этом всё равно недоступны (см. 3.2 и 5.4) |

**Итого: 4 permission, все read-only.** Write permissions не запрашиваются; MVP не делает create/update/delete запросов к GitHub.

### 3.2. Что сознательно НЕ запрашивается

| Permission/scope | Почему не запрашивается |
|---|---|
| `Profile` (account, write) | Единственное документированное применение — обновление профиля (`PATCH /user`); чтение профиля через `GET /user` и `GET /users/{username}` не требует этого permission |
| `Email addresses` | Email не нужен для Profile/UI MVP; не запрашиваем |
| `Contents` | Не нужен: файлы/диффы/клонирование не входят в MVP; `GET /pulls/{pull_number}` работает при наличии **либо** `Pull requests: read`, **либо** `Contents: read` — выбираем `Pull requests: read`. Для Releases публичного репозитория проекта достаточно public read |
| `Actions` | Нужен только для чтения workflow runs; в минимальную матрицу не входит; Q-5 закрыт — GitHub Actions и другие дополнительные категории уведомлений вне MVP |
| `Administration`, `Organization members`, `Events` (organization) | Не нужны для профиля/репозиториев/Issues/PR/Projects; org Events нужен только для `/users/{username}/events/orgs/{org}` (не используется) |
| `Issue Fields` (organization/user, read) | Не нужен: issue endpoints возвращают `issue_field_values` внутри объекта Issue; project fields доступны с `Projects: read`. Не запрашивать ради уменьшения прав |
| Любые write permissions | MVP строго read-only (SEC-1, SEC-2 PRD) |
| PAT (classic/fine-grained) и OAuth scopes (`read:user`, `read:project`, `repo`, `notifications` и т.п.) | В MVP не используются; GitHub Apps не используют OAuth scopes для permissions (кроме опционального `offline_access`, который не даёт прав). PAT как альтернатива — Q-9 и вне MVP |

## 4. Матрица endpoints: подтверждённость, permissions, coverage, fallback и контракт

Каждая строка ссылается на контракт из раздела 9 (`C-...`), где описаны mock-сценарии, фикстуры и live-проверки. Для всех endpoints, требующих токен, live-подтверждение с реальным GitHub App — в разделе 11 (blocker).

### 4.1. Авторизация, установка, профиль и rate limit

| # | Endpoint / API | Подтверждение | Min permissions | Public / private / org coverage | Fallback | Mock/integration contract |
|---|---|---|---|---|---|---|
| A1 | `POST https://github.com/login/device/code` | `DOC`; probe с несуществующим `client_id` → `404 {"error":"Not Found"}`; live=`PENDING-LIVE` | нет (публичный `client_id`) | `AUTH` (начало авторизации; не данные) | Без Device Flow авторизация не реализуется — блокер; PAT не fallback | `C-AUTH-01`: success JSON `{device_code,user_code,verification_uri,expires_in:900,interval:5}`; fake client 404; network/5xx; no tokens/secrets in logs; live L-01 |
| A2 | `POST https://github.com/login/oauth/access_token` (`grant_type=urn:ietf:params:oauth:grant-type:device_code`) | `DOC`; probe invalid → `404`; live=`PENDING-LIVE` | нет | `AUTH` (выдача user token) | Терминальные ошибки → показать причину и новый код; сеть → backoff в пределах `expires_in` | `C-AUTH-02`: `authorization_pending`, `slow_down` (+5s), `expired_token`, `access_denied`, `device_flow_disabled`, `incorrect_client_credentials`, `incorrect_device_code`/`bad_verification_code`, `unsupported_grant_type`; success `ghu_` + `expires_in`/`ghr_`; fake clock; cancel; live L-02/L-03 |
| A3 | `POST https://github.com/login/oauth/access_token` (`grant_type=refresh_token`) | `DOC` (client secret не нужен для device-flow токена); live=`PENDING-LIVE` | нет | `AUTH` (обновление токена) | `bad_refresh_token`/истечение/отзыв → Device Flow re-auth, кеш сохранить | `C-AUTH-03`: rotation (старый refresh/access недействителен), single-flight, атомарная запись в keychain, no client_secret, 400/401 → re-auth, 5xx → ограниченный retry; live L-10 |
| A4 | `DELETE /applications/{client_id}/token`, `DELETE /applications/{client_id}/grant` | `DOC` (`UNAVAILABLE` для публичного клиента: требует Basic auth `client_id:client_secret`) | нет (требует client secret) | `N/A` | Не вызывать из desktop без client secret; Disconnect = удалить токены локально + остановить запросы; пользователь может отозвать авторизацию в GitHub Settings; приложение ловит `401` и делает re-auth | `C-AUTH-04`: assert отсутствие вызова revoke-endpoint и отсутствие client secret в binary/config; Disconnect удаляет keychain entries, отменяет запросы, останавливает scheduler; live L-11 (ручной revoke в GitHub UI → 401) |
| A5 | `GET /user/installations` | `DOC`; live=`PENDING-LIVE` | нет | `AUTH`; возвращает установки на User/Organization, доступные пользователю | Пустой список → onboarding-шаг «Install App»; ошибка/403 → частичное состояние | `C-AUTH-05`: fixtures User+Org installations, permissions, `repository_selection`, pagination; 200/304/401/403; empty → install prompt; live L-04 |
| A6 | `GET /user/installations/{installation_id}/repositories` | `DOC`; live=`PENDING-LIVE` | `Metadata: read` | `AUTH`; `PRIV*`/`ORG*` — репозитории установки, где у пользователя есть доступ | Показать только доступные; если требует установки — ссылка/инструкция; не вызывать `/installation/repositories` с user token | `C-AUTH-05`: fixtures pages, `permissions`, private/public; 200/304/403/404; pagination; live L-05 |
| A7 | `GET /user` | `DOC`; probe без auth → `401`; live=`PENDING-LIVE` | нет | `AUTH`; профиль текущего пользователя; приватные поля ответа (например, `total_private_repos`) для GitHub App token — `PENDING-LIVE` (docs упоминают `read:user` для OAuth/PAT) | Показать публичные поля из `GET /users/{username}`; счётчики private репозиториев не выдумывать; при недоступности — нейтральное/частичное состояние или счётчики доступных репозиториев | `C-PROF-01`: 200 public/private-limited fixture; 304; 401→reauth; 403; no token in logs; live L-05 |
| A8 | `GET /users/{username}` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | нет | `PUB` (публичный профиль; может работать без auth); `PRIV*` не отдаёт приватные данные | Публичный профиль/аватар/bio/username; публичные счётчики; partial state | `C-PROF-01`: 200 fixture, 404; fallback on error; live L-05 |
| A9 | `GET /rate_limit` | `DOC+PROBE` (unauth 200; core limit 60, search 10, graphql 0 для анонима); live=`PENDING-LIVE` для authenticated | нет | `AUTH`/`PUB` (unauth тоже доступен, но с малым лимитом) | Не полагаться только на `/rate_limit`; использовать `x-ratelimit-*` заголовки как authoritative; при 404/ошибке — продолжать по заголовкам | `C-RATE-01`: 200 resources core/graphql/search; 304; headers; not counting primary (docs; can count secondary); live L-12 |

### 4.2. Репозитории и события репозиториев

| # | Endpoint / API | Подтверждение | Min permissions | Public / private / org coverage | Fallback | Mock/integration contract |
|---|---|---|---|---|---|---|
| R1 | `GET /user/repos` | `DOC`; live=`PENDING-LIVE` | `Metadata: read` | `AUTH`; `PUB` + `PRIV*`/`ORG*` (репозитории с явным доступом пользователя; фактическая выдача для UAT — live) | Основной источник — `/user/installations/{id}/repositories`; при ошибке — public repos + partial state | `C-REPO-01`: pagination Link, visibility/affiliation/type/sort, 304, 401/403/422; no private leak for public-only; live L-05/L-06 |
| R2 | `GET /users/{username}/repos` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Metadata: read` | `PUB` (публичные репозитории пользователя; unauth public read тоже возможен); `PRIV*` не гарантируется/не является целью | Публичные репозитории; private — только через installations; не выдумывать количество | `C-REPO-01`: public fixture, Link pagination, 200; 404; no auth required test; live L-05 |
| R3 | `GET /orgs/{org}/repos` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Metadata: read` | `PUB` публичные репо организации; `ORG*` приватные орг-репо после установки на org и доступа пользователя | Показать доступные/публичные; часть орг-репо может отсутствовать; не запрашивать Members/Administration | `C-REPO-01`: org fixture public/private, type/sort, pagination; 200; live L-06 |
| R4 | `GET /repos/{owner}/{repo}` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Metadata: read` | `PUB`; `PRIV*`/`ORG*` после установки и доступа пользователя | Если 404/403 — скрыть репозиторий, не повторять штормом; negative cache | `C-REPO-01`: 200 fixture (`private`, `owner.type`, `pushed_at`, `updated_at`, `permissions`), 301 redirect, 403, 404; live L-05/L-06 |
| R5 | `GET /repos/{owner}/{repo}/events` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Metadata: read` | `PUB`; `PRIV*`/`ORG*` после установки и доступа | Публичные события/partial; не использовать как единственный источник Activity/уведомлений | `C-REPO-02`: 200 fixture, ETag/304, `X-Poll-Interval`, 300/30d limit; 403/404; live L-07 |

### 4.3. Issues, комментарии, timeline и Issue Fields (Priority)

| # | Endpoint / API | Подтверждение | Min permissions | Public / private / org coverage | Fallback | Mock/integration contract |
|---|---|---|---|---|---|---|
| I1 | `GET /issues` | `DOC` (endpoint не требует permission; private ресурсы всё равно ограничены правами App/установкой); live=`PENDING-LIVE` | нет (для приватных Issues фактически нужны установка и `Issues: read`) | `AUTH`; доступные пользователю репозитории: `PUB`, `PRIV*`, `ORG*`; возвращает и Issues, и PR (фильтровать по `pull_request`) | Использовать `/repos/.../issues` по установленным репозиториям; не показывать недоступные; partial | `C-ISSUE-01`: filter=assigned/created/mentioned/all, state=all, since, пагинация, PR-отфильтрованы; 304; 404/422; live L-08 |
| I2 | `GET /orgs/{org}/issues` | `DOC`; live=`PENDING-LIVE` | нет (аналогично I1) | `AUTH`; `ORG*` (org issues, доступные пользователю) | Орг-задачи только для доступных орг; иначе не показывать; fallback на repo issues | `C-ISSUE-01`: org fixture, filter/state/since, pagination, 404; live L-08 |
| I3 | `GET /repos/{owner}/{repo}/issues` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Issues: read` | `PUB`; `PRIV*`/`ORG*` после установки, выбора репо и доступа | Показать доступные Issues; недоступные — пустое/частичное состояние; PR исключать из Issue-метрик | `C-ISSUE-01`: state/assignee/since/sort/issue_field_values/labels/type, Link pagination; 200/301/404/422; PR-фильтр; live L-08 |
| I4 | `GET /repos/{owner}/{repo}/issues/{issue_number}` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Issues: read` | `PUB`; `PRIV*`/`ORG*` после установки/доступа; 404 для недоступных/приватных | 404/410 — пометить задачу недоступной/удалённой, не retry-шторм; сохранить кеш аккуратно | `C-ISSUE-01`: 200 fixture с `state`, `created_at`, `updated_at`, `closed_at`, `assignees`, `issue_field_values`; 304; 301/404/410; live L-08 |
| I5 | `GET /repos/{owner}/{repo}/issues/{issue_number}/timeline` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Issues: read` **или** `Pull requests: read` (у нас есть оба) | `PUB`; `PRIV*`/`ORG*` после установки/доступа; timeline для Issue и PR | Если timeline недоступна — fallback на сравнение `state`/`updated_at`/`assignees` и `/reviews`; 404/410 — partial | `C-ISSUE-02`: события `assigned`, `unassigned`, `closed`, `reopened`, `review_requested`, `review_request_removed`, `reviewed`, `review_dismissed`, `commented`, `mentioned`; `node_id` для дедупликации; pagination; 200/400/404/410; live L-09 |
| I6 | `GET /repos/{owner}/{repo}/issues/{issue_number}/issue-field-values` | `DOC`; live=`PENDING-LIVE` | `Issues: read` | `PUB` (с учётом visibility поля); `PRIV*`/`ORG*` после установки/доступа | Issue endpoints уже возвращают `issue_field_values`; при отсутствии/скрытии поля — нейтральное состояние, приоритет не выдумывать | `C-ISSUE-04`: values fixture с `data_type=single_select`, `single_select_option.name`; 200/301/404/410; live L-08/L-15 |
| I7 | `GET /repos/{owner}/{repo}/issues/comments` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Issues: read` **или** `Pull requests: read` | `PUB`; `PRIV*`/`ORG*` после установки/доступа | Комментарии не дают отдельной категории уведомлений (вне MVP); используются только для проверки упоминаний в комментариях (категория «Упоминание»); если live не подтвердит — не обещать, «Нет данных»; ошибка категории не ломает остальные | `C-ISSUE-03`: since/sort/direction/pagination; 200/404/422; body-парсинг/fixtures `@username`; live L-09 |

**Priority (Issue Fields):** при включённых Issue Fields GitHub создаёт default-поле `Priority` (single-select: `Urgent`, `High`, `Medium`, `Low`); поля настраиваемые — имя/опции можно менять/удалять. Приоритет показываем только если найдено поле с распознаваемым именем/опцией (например, `Priority` + одно из `Urgent/High/Medium/Low`, регистронезависимо и только при однозначном single-select). Распознаваемое отображение по PRD FR-TASKUI-4 (ред. 2026-12-30): `Urgent`/`High` → высокий, `Medium` → средний, `Low` → низкий; неизвестные/неоднозначные значения приоритетом не считаются. При отсутствии, переименовании, скрытом Restricted-поле или неоднозначности — «Нет данных»/нейтральный индикатор, сортировка по новизне/активности, задачи с неизвестным приоритетом идут после задач с известным приоритетом. Дополнительный permission `Issue Fields` не нужен: значения приходят в `issue_field_values` вместе с Issue (`Issues: read`), а project fields — с `Projects: read`.

### 4.4. Pull Requests, reviews и review requests

| # | Endpoint / API | Подтверждение | Min permissions | Public / private / org coverage | Fallback | Mock/integration contract |
|---|---|---|---|---|---|---|
| P1 | `GET /repos/{owner}/{repo}/pulls` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Pull requests: read` | `PUB`; `PRIV*`/`ORG*` после установки/доступа | Показать только доступные PR; при 403/404 — скрыть/partial; PR не смешивать с Issue-метриками | `C-PR-01`: state=open/closed/all, sort/direction, Link pagination; нет параметра `since` (инкремент через issues `since`/sort); 304/422; live L-08 |
| P2 | `GET /repos/{owner}/{repo}/pulls/{pull_number}` | `DOC` (`allowsPublicRead=true`; permission: `Pull requests: read` **или** `Contents: read` — выбираем первый, `Contents` не запрашиваем); live=`PENDING-LIVE` | `Pull requests: read` (достаточно) | `PUB`; `PRIV*`/`ORG*` после установки/доступа; 404 для недоступных | 404 — скрыть/partial; состояния Draft/Open/Merged/Closed выводить только из надёжных полей (`draft`, `state`, `merged`, `merged_at`, `closed_at`) | `C-PR-01`: 200 fixture полей состояния/ревью; 304; 404/406/422/500/503; live L-08 |
| P3 | `GET /repos/{owner}/{repo}/pulls/{pull_number}/reviews` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Pull requests: read` | `PUB`; `PRIV*`/`ORG*` после установки/доступа | Review-состояние в UI Tasks (FR-TASKS-9) только при надёжных данных, иначе «Нет данных»; изменение review-статуса как уведомление — вне MVP; reviews также нужны для проверки упоминаний в review body (категория «Упоминание») | `C-PR-02`: chronological reviews с `state` (APPROVED/CHANGES_REQUESTED/COMMENTED/DISMISSED/PENDING), `submitted_at`, `user`, `commit_id`, `body`; dedup по review id; live L-08/L-09 |
| P4 | `GET /repos/{owner}/{repo}/pulls/{pull_number}/requested_reviewers` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Pull requests: read` | `PUB`; `PRIV*`/`ORG*` после установки/доступа | Direct user review requests детектируются; team requests (`requested_teams`) без Members permission не разрешить в состав — не обещать/«Нет данных» | `C-PR-02`: `users[]`/`teams[]` fixtures; пустой список; 200; live L-09/L-14 |
| P5 | `GET /repos/{owner}/{repo}/pulls/{pull_number}/comments` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Pull requests: read` | `PUB`; `PRIV*`/`ORG*` после установки/доступа | Отдельная категория комментариев вне MVP; используется только для проверки упоминаний в review comments (категория «Упоминание»); если live не подтвердит — не обещать, «Нет данных»; ошибка не ломает остальные | `C-PR-02`: since/sort/pagination; 200; body fixtures `@username`; live L-09 |

### 4.5. Projects v2

| # | Endpoint / API | Подтверждение | Min permissions | Public / private / org coverage | Fallback | Mock/integration contract |
|---|---|---|---|---|---|---|
| J1 | `GET /orgs/{org}/projectsV2` | `DOC+PROBE` (unauth `GET /orgs/github/projectsV2` → `200`, cursor Link); live=`PENDING-LIVE` для UAT/private | `Projects` (organization): read | `PUB` (публичные org-проекты; public read подтверждён probe); `ORG*` приватные org/team-проекты — установка на org + одобрение прав + доступ пользователя | Показать только доступные org/team-проекты; personal-проекты — см. J5/J6; не запрашивать недоступные | `C-PROJ-01`: cursor pagination (`before`/`after`/Link), `state` open/closed, `public`, `owner`; 200/304/401/403; live L-10 |
| J2 | `GET /orgs/{org}/projectsV2/{project_number}` | `DOC`; live=`PENDING-LIVE` | `Projects` (organization): read | `PUB`; `ORG*` после установки на org/доступа | 403/404 → скрыть проект; partial | `C-PROJ-01`: 200 fixture, 304/401/403; live L-10 |
| J3 | `GET /orgs/{org}/projectsV2/{project_number}/fields` | `DOC`; live=`PENDING-LIVE` | `Projects` (organization): read | `PUB`; `ORG*` после установки/доступа | Если fields недоступны — показывать только title/counters item'ов без приоритета/статусов; partial | `C-PROJ-01`: fields fixture (`id`, `name`, `data_type=single_select`, `options[]`); pagination; 200/304/401/403; live L-10/L-15 |
| J4 | `GET /orgs/{org}/projectsV2/{project_number}/items` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Projects` (organization): read | `PUB`; `ORG*` после установки/доступа; items содержат `content_type` Issue/PullRequest/DraftIssue, `archived_at`, `fields[]` | Показать доступные items; archived items (у которых `archived_at != null`) не смешивать с активными; Draft Issues не включать в Issue-метрики; partial при 403/404 | `C-PROJ-01`: cursor pagination, `q`, `fields`, `content_type`, `archived_at`, `fields[]` value; `304`; 401/403; live L-10 / L-15 |
| J5 | `GET /users/{username}/projectsV2`, `GET /users/{username}/projectsV2/{project_number}` | `DOC` (`UNAVAILABLE`: «does not work with GitHub App user access tokens, GitHub App installation access tokens, or fine-grained PAT»); live-негативная проверка GraphQL — `PENDING-LIVE` | Нет пользовательского permission Projects у GitHub Apps; endpoint не поддерживает UAT/IAT | `N/A` для personal Projects v2 | Personal-проекты не обещать: показывать секцию «Личные проекты» с пустым/ограниченным состоянием и понятным сообщением; показывать доступные org/team-проекты. Требуется продуктовое решение/фиксация fallback (без PAT в MVP) | `C-PROJ-02`: mock 401/403/404 как unavailable; UI не вызывает endpoint; live L-11 (подтвердить negative и GraphQL) |
| J6 | `GET /users/{username}/projectsV2/{project_number}/fields`, `.../items`, `.../items/{item_id}`, `.../views/{view_number}/items` | `DOC` (`UNAVAILABLE` для UAT/IAT/fine-grained PAT); live-негативная проверка — `PENDING-LIVE` | — | `N/A` | То же, что J5: fallback/ограничение; не запрашивать | `C-PROJ-02`: mock unavailable; live L-11 |

> Примечание по API version: Projects v2 REST endpoints присутствуют в актуальной документации с `X-GitHub-Api-Version: 2026-03-10`; в probe без версии/с `2022-11-28` сервер вернул заголовок `x-github-api-version-selected: 2026-03-10`. Контракт MVP должен явно фиксировать `X-GitHub-Api-Version: 2026-03-10` и проверять совместимость в live-тесте.
>
> Примечание по «архивным проектам» (AC-TASKS-5 PRD): в документированной REST-схеме Project v2 есть `state` (`open`/`closed`) и `is_template`, но нет отдельного поля `archived`; `archived_at` есть у **item** проекта (`ProjectV2Item.archived_at`), в GraphQL — `ProjectV2.closed` и `ProjectV2Item.isArchived`. Нужно уточнить domain mapping для «архивных проектов» (скрывать `closed`/`archived` по умолчанию, показывать через поиск/фильтр) и подтвердить live, если GitHub вернёт архивные проекты/поля; это задача #17/#19, не блокер AUTH.

### 4.6. Activity, contributions и поиск

| # | Endpoint / API | Подтверждение | Min permissions | Public / private / org coverage | Fallback | Mock/integration contract |
|---|---|---|---|---|---|---|
| E1 | `GET /users/{username}/events` | `DOC+PROBE` (unauth `octocat` → `200`, `ETag`, `X-Poll-Interval: 60`, `304` по `If-None-Match`); live=`PENDING-LIVE` для private events с user token | нет | `PUB` (публичные события; authenticated as self — private events, точный состав с GitHub App UAT — live); `PRIV*`/`ORG*` не гарантируются документально для private events без установки/прав | Показывать публичные события с честной пометкой о неполноте/задержке; не выдавать за real-time; fallback на локально обнаруженные события Issues/PR | `C-ACT-01`: 200 fixture типов событий, ETag/304, `X-Poll-Interval`, Link pagination, лимит 300/30d; 401/403; live L-07 |
| E2 | `GET /users/{username}/received_events` | `DOC`; live=`PENDING-LIVE` | нет | `PUB`; private events — только при self-auth/доступе, live | То же, что E1; события «received» — дополнительный срез, не единственный источник | `C-ACT-01`: 200 fixture, ETag/304, X-Poll-Interval, pagination; live L-07 |
| E3 | `GET /repos/{owner}/{repo}/events` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | `Metadata: read` | `PUB`; `PRIV*`/`ORG*` после установки/доступа | Показывать доступные repo events; не использовать для уведомлений из-за задержки/лимита | `C-REPO-02` / `C-ACT-01`: 200 fixture, ETag/304, X-Poll-Interval; 403/404; live L-07 |
| E4 | `POST https://api.github.com/graphql` → `viewer.contributionsCollection(from,to).contributionCalendar` / `contributionYears` | `DOC` (GraphQL reference: private/internal contributions only with `read:user` scope); live=`PENDING-LIVE` | Нет документированного GitHub App permission; публичные contributions ожидаемы; private/internal требуют `read:user` scope, недоступный GitHub Apps | `AUTH`; `PUB` (публичные contributions); private/internal — не гарантируется/ожидаемо недоступно | Показывать публичные периоды/календарь; для недоступного/неполного — «Нет данных»/пометка неполноты; не синтезировать count; private contributions — fallback/«Нет данных» | `C-ACT-02`: query cost, calendar days/years, restricted flags, partial data/errors, 401/403/502/504; no ETag; cache TTL; live L-12/L-13 |
| E5 | `GET /search/issues` | `DOC+PROBE` (unauth `q=is:issue is:open` → `200`, `x-ratelimit-resource: search`, limit 10/min; docs: authenticated 30/min; для GitHub App UAT обязателен `is:issue` или `is:pull-request`, иначе `422`); live=`PENDING-LIVE` | нет (результаты ограничены доступом токена; permission не требуется) | `PUB`; `PRIV*`/`ORG*` только в пределах доступных/установленных ресурсов; утечки недоступных быть не должно | Раздельные запросы `is:issue` и `is:pull-request`; также адресный поиск упоминаний `mentions:USER` (категория «Упоминание», live-подтверждение); при 422/403/rate limit — локальный кеш/«Нет данных»; debounce/cancel | `C-SRCH-01`: 200 fixture, separate issue/PR, `mentions:USER`, 422 без qualifier, 403/429, `incomplete_results`, max 1000, pagination, no private leak; live L-09/L-14 |
| E6 | `GET /search/repositories` | `DOC` (`allowsPublicRead=true`); live=`PENDING-LIVE` | нет | `PUB`; `PRIV*`/`ORG*` в пределах доступа токена | Локальный кеш репозиториев/фильтрация; «Нет данных»/частичное состояние; не обещать search без лимитов | `C-SRCH-01`: 200 fixture, pagination, 422/403/429, no private leak; live L-14 |

### 4.7. Notifications (недоступны) и вспомогательные endpoints

| # | Endpoint / API | Подтверждение | Min permissions | Public / private / org coverage | Fallback | Mock/integration contract |
|---|---|---|---|---|---|---|
| N1 | `GET /notifications` | `DOC` (`UNAVAILABLE`: only classic PAT; probe без auth → `401`); live-негативная проверка с UAT — `PENDING-LIVE` | — | `N/A` | **Не использовать в MVP.** Только локальный центр и нативные уведомления по 3 утверждённым категориям при подтверждённой доступности; недоступное → «Нет данных»; не обещать GitHub Notifications feed; classic PAT не добавлять | `C-NOTIF-01`: mock `401/403`; assert endpoint не вызывается в sync; 3 категории/дедуп/лимит 10 мин; live L-14 |
| N2 | `GET /repos/{owner}/{repo}/notifications`, `GET /notifications/threads/{thread_id}`, `PUT /notifications` (mark read) и др. | `DOC` (`UNAVAILABLE`: only classic PAT) | — | `N/A` | Локальная отметка «прочитано»; никаких PUT/PATCH в GitHub; не вызывать | `C-NOTIF-01`: mock `401/403`; assert no write requests; live L-14 |
| X1 | `GET /orgs/{org}/issue-fields`, `GET /user/issue-fields` | `DOC` (требуют `Issue Fields` org/user read) | не входят в минимальную матрицу | `PUB`/`ORG*` только при отдельном permission | Не запрашивать; для Priority достаточно `issue_field_values` в Issue и `fields[]` в project items; при необходимости — отдельное решение | `C-ISSUE-04` (опционально): не вызывать в MVP; fallback neutral |
| X2 | `GET /repos/{owner}/{repo}/issues/events`, `GET /repos/{owner}/{repo}/issues/events/{event_id}` | `DOC` (`Issues: read`; event types docs: часть review-событий только в timeline) | `Issues: read` | `PUB`; `PRIV*`/`ORG*` после установки/доступа | Не основной путь: для точных уведомлений использовать timeline; issue events — fallback/диагностика | `C-ISSUE-02` (fallback): 200/404/410; не обещать review events, которых нет в issue events |
| X3 | `GET /repos/{owner}/{repo}/releases/latest`, `GET /repos/{owner}/{repo}/releases` | `DOC` (UAT/IAT/FGP; `Contents: read` для fine-grained метаданных; `allowsPublicRead=true`); live=`PENDING-LIVE` | для публичного репо проекта — public read без auth; для приватного — `Contents: read` (не входит в минимальную матрицу) | `PUB` (публичный репозиторий проекта); `PRIV*` только с `Contents: read` | Вне основного объёма #6 (проверка обновлений — #25, PRD: при запуске и каждые 24 ч работы приложения + вручную, не связано с 60-сек sync): использовать публичный статус релиза/страницу релиза; не расширять permissions ради этого | `C-REL-01` (вспомогательно, #25): 200/404/403/429; only notify + open release URL; no auto-download/install/restart; проверка в #25 |

## 5. Недоступные данные и fallback (не обещать в MVP)

| Данные/функция | Причина/подтверждение | Fallback в MVP |
|---|---|---|
| **GitHub Notifications feed** (`/notifications*`, mark read, subscription, thread) | Официально только classic PAT (`notifications`/`repo` scopes); GitHub App UAT/IAT и fine-grained PAT не поддерживаются. Причины GitHub-уведомлений (`assign`, `mention`, `review_requested`, `ci_activity`, `state_change`, …) через этот API недоступны | Только локальный центр и нативные OS-уведомления для трёх утверждённых категорий (упоминание, назначение исполнителем, запрос ревью) при подтверждённой доступности; недоступное/неподтверждённое — «Нет данных», без уведомления; локальная отметка прочитанного; не обещать feed; PAT не добавлять (Q-9) |
| **Personal (user-owned) Projects v2** | REST `/users/{username}/projectsV2*` официально не работает с GitHub App UAT/IAT/fine-grained PAT; у GitHub Apps нет account permission `Projects`. GraphQL `user.projectsV2` с UAT — ожидаемо ограничен/недоступен, нужна live-негативная проверка | Показывать только доступные org/team Projects v2; секцию «Личные проекты» показывать как «Нет данных»/ограничение; не подменять PAT; зафиксировать ограничение |
| **Private/internal contributions** | GraphQL `ContributionsCollection`: private/internal вклад учитывается только с optional `read:user` scope; GitHub Apps не используют OAuth scopes и не имеют `read:user` | Показывать публичные contributions и доступные периоды; для недоступного — «Нет данных»/пометка неполноты; не синтезировать числа; live-подтвердить, отображаются ли aggregate restricted counts при включённой пользователем настройке |
| **Team review requests** | Для `requested_teams` нужно определить членство пользователя в команде; permission `Members` (org) не входит в минимальную матрицу | Для категории «Запрос ревью» подтверждаем только direct user review requests (`requested_reviewers.users` / timeline `reviewed` requirement to viewer); team-часть не обещать/«Нет данных»/ограничение; live-проверить и зафиксировать |
| **Organization-specific private activity** (`/users/{username}/events/orgs/{org}`) | Требует Organization permission `Events: read` (не входит в минимальную матрицу) | Использовать пользовательские/public events и repo events (`Metadata: read`); для недоступного — «Нет данных»; при необходимости отдельное решение о расширении permissions |
| **GitHub Actions notifications / workflow runs** | Нужен `Actions: read` (не входит в минимальную матрицу); Notifications API reason `ci_activity` недоступен через App token; Q-5 закрыт — категория вне MVP | Не обещать и не реализовывать в MVP; «Нет данных»/отсутствие уведомления |
| **Issue Fields definitions endpoints** | `/orgs/{org}/issue-fields`, `/user/issue-fields` требуют `Issue Fields` org/user read | Не запрашивать: Priority берётся из `issue_field_values` Issue и `fields[]` project item; при отсутствии/скрытии — «Нет данных»/нейтральное состояние |
| **Installation-wide и App-JWT endpoints** (`GET /installation/repositories`, `/app/installations`, JWT) | Требуют installation access token/private key; private key нельзя поставлять в desktop | Использовать `/user/installations` и `/user/installations/{id}/repositories` с user token; private key не создавать/не встраивать |
| **Любые write-операции** | MVP read-only (SEC-1); permissions только read | Открывать объект в системном браузере; пользователь выполняет действия на GitHub; приложение не делает write-запросов и не меняет состояние на GitHub |
| **Classic PAT / OAuth scopes** | Не входят в MVP; PAT только как отложенный вопрос Q-9; `read:user`/`read:project`/`notifications` не запрашиваются | Не добавлять PAT; при недоступности данных — fallback из этой таблицы, «Нет данных» и явное ограничение |

## 6. Уведомления MVP: три утверждённые категории и вне-MVP категории

PRD (редакция 2026-12-30, FR-NOTIF-2/5.9, Q-4/Q-5 закрыты) допускает в MVP только три категории локальных/нативных уведомлений: **упоминание**, **назначение исполнителем Issue/PR**, **запрос ревью текущему пользователю на PR**. Каждая категория включается только при подтверждённой в #6 доступности источника/API/permissions; недоступная/неподтверждённая категория не реализуется, не обещается, не создаёт уведомлений и показывает «Нет данных». Полноценный GitHub Notifications API/feed и classic PAT отсутствуют. Нативные OS-уведомления показывает само desktop-приложение (только пока оно запущено), источник — локальные события, обнаруженные при синхронизации; отметка «прочитано» — только локально; запросов на изменение состояния GitHub нет.

### 6.1. Матрица трёх утверждённых категорий (событие → источник → permissions → обязательность → fallback → тест)

| Категория | Событие | Источник/API (план для #6) | Permissions | Подтверждённость #6 | Обязательность в MVP | Fallback при недоступности | Тест/данные для live-подтверждения |
|---|---|---|---|---|---|---|---|
| **Упоминание** | Текущий пользователь упомянут (`@username`) в Issue/PR body, комментарии или review | (1) `GET /issues?filter=mentioned&state=all&since=...` — документированный фильтр «issues mentioning you» (возвращает и PR; private/org ограничены установкой/доступом; endpoint permissions не требует, но Issues/Pull requests read нужны для приватных ресурсов); (2) timeline/issue event `mentioned` — документирован как «actor was @mentioned in issue or pull request body», поддерживается для Issues и PR, требует `Issues: read` **или** `Pull requests: read`; (3) адресный поиск `GET /search/issues` с `is:issue`/`is:pull-request` + `mentions:USER` (qualifier документирован; для GitHub App UAT обязательны раздельные запросы; 30 req/min; максимум 1 000 результатов; индекс/задержка поиска); (4) комментарии/review: `GET /repos/{repo}/issues/comments`, `/pulls/{n}/comments`, `/pulls/{n}/reviews` — только разбор тела (body) и/или поиск; отдельного документированного события «упоминание в комментарии/review» в timeline нет | `Issues: read` или `Pull requests: read` (в матрице запрошены оба); `Metadata: read` для доступа к репо; установка для private/org | **Частично DOC, в целом `PENDING-LIVE`:** body-mentions подтверждены `filter=mentioned`/timeline `mentioned`/search; упоминания в комментариях и review требуют live-проверки (`filter=mentioned`, search и timeline могут покрывать не все случаи; парсинг body — эвристика). **Если live не подтвердит надёжное обнаружение упоминаний в комментариях/review, категория не может считаться полностью подтверждённой и не реализуется/не обещается — UI «Нет данных»** | Обязательно только при подтверждённой доступности; иначе категория не реализуется и не обещается | «Нет данных» в категории/локальном центре; нативное уведомление не создаётся; ограничение документируется; без синтеза/симуляции | TC-NOTIF-1; live L-09: тестовые упоминания в Issue body, PR body, Issue comment, PR comment, review body и review comment; проверить `filter=mentioned`, timeline `mentioned`, `search/issues?q=...mentions:USER`; дедуп по object/comment/review id + mentioned user; baseline при первом sync |
| **Назначение исполнителем** | Текущий пользователь назначен исполнителем (`assignee`) Issue **или** PR | `GET /issues?filter=assigned&state=all&since=...` (assigned to you; возвращает и PR, фильтровать по `pull_request` при необходимости); `GET /repos/{repo}/issues?assignee=USER&state=all&since=...`; timeline/issue event `assigned` (`assignee` = viewer, event `id`/`node_id`; поддерживается для Issues и Pull requests); `assignees` в объектах Issue/PR; для PR — `GET /repos/{repo}/pulls`/`pulls/{n}` | `Issues: read` или `Pull requests: read` (в матрице оба); `Metadata: read`; установка для private/org | `DOC` endpoints/события; live `PENDING-LIVE` (точный payload `assigned`, работа `since`, self-assignment/PR-назначение) | Обязательно только при подтверждённой доступности; иначе не реализуется и не обещается | «Нет данных»; нативное уведомление не создаётся; ограничение документируется | TC-NOTIF-2; live L-09: второй пользователь назначает viewer на Issue и на PR; проверить `filter=assigned`, `assigned` event, `assignee` payload; baseline; дедуп по event `node_id` или object+assignee; self-assignment отметить отдельно |
| **Запрос ревью** | Текущему пользователю отправлен запрос ревью на Pull Request | `GET /repos/{repo}/pulls/{n}/requested_reviewers` (`users[]`; `teams[]` — team-часть см. ограничение); timeline/issue event `review_requested` (`requested_reviewer` = viewer; `review_requester`); данные PR `requested_reviewers`; опционально GraphQL `reviewRequests` (PENDING-LIVE) | `Pull requests: read`; `Metadata: read`; установка для private/org | Direct user request (`users[]`/timeline `review_requested` с `requested_reviewer`=viewer) — `DOC`, live `PENDING-LIVE`. **Team review requests (`requested_teams`) не подтверждены:** для сопоставления с пользователем нужно членство в команде (`Members` org read не входит в минимальную матрицу). Категория «Запрос ревью» в PRD означает именно запрос **текущему пользователю** (не запрос на PR автора) | Обязательно только при подтверждённой доступности; иначе не реализуется и не обещается; для team-запросов — «Нет данных»/ограничение, не обещать | «Нет данных»/ограничение для team-части; нативное уведомление не создаётся для неподтверждённого; ограничение документируется | TC-NOTIF-3; live L-09: второй пользователь запрашивает viewer reviewer на PR; проверить `requested_reviewers.users`, timeline `review_requested`; team request — проверить фактический payload и невозможность определить членство без дополнительных прав; дедуп по event `node_id`/`ReviewRequest.id` + reviewer |

**Правила доставки, дедупликации и лимита (PRD FR-NOTIF-4, Q-4):**

- Дедупликация: одно и то же событие не создаёт повторных уведомлений между синхронизациями; ключи — стабильные GitHub ID (event `node_id`/id, Issue/PR node ID, comment/review id) + тип события.
- Жёсткий лимит: **не более одного системного уведомления на один объект (Issue/PR) за 10 минут фактически прошедшего времени** (скользящее окно по UTC-инстантам); последующие события по тому же объекту в пределах окна не создают новое системное уведомление и остаются в локальном центре. Лимит **не меняет** частоту синхронизации GitHub (по умолчанию 60 секунд). Проверка fake clock: 9 мин 59 с / 10 мин 00 с / 10 мин 01 с (#22; контракт `C-NOTIF-01`).
- Первый sync после подключения/установки — baseline: существующие назначения/упоминания/запросы ревью не должны вызывать шторм нативных уведомлений (события могут быть показаны в локальном центре по правилам #22; продуктовое/QA-подтверждение).
- Ошибка одной категории/источника не останавливает остальные; недоступная категория не создаёт уведомлений, показывает «Нет данных»; при отказе ОС событие остаётся в локальном центре; офлайн показывает локальные события/кеш.
- Ограничения: нет webhook-сервера (локальное приложение не принимает входящие события), доставка зависит от интервала синхронизации и задержек GitHub API; уведомления работают только пока приложение запущено; после полного завершения таймеры/запросы прекращаются.

### 6.2. Категории вне MVP (PRD FR-NOTIF-2, Q-5 закрыт): не реализовывать и не обещать

| Категория/событие | Решение PRD | Техническая заметка (не входит в MVP/уведомления) |
|---|---|---|
| Изменение статуса/состояния Issue (OPEN/CLOSED), custom project status | **Вне MVP** (FR-NOTIF-2); нативное уведомление не создаётся | Технически доступно через Issue `state`/timeline `closed`/`reopened`/project items, но не реализуется как категория уведомлений |
| Новый PR, «требующий внимания» | **Не отдельная категория уведомлений**; PRD FR-TASKS-9 определяет «требует внимания» в UI Tasks только при подтверждённом review-состоянии: Review requested текущему пользователю или Changes requested для PR пользователя; иначе нейтрально/«Нет данных» | UI Tasks может использовать `requested_reviewers`/`reviews`/timeline; уведомления по новым PR вне MVP |
| Изменение review-статуса PR с участием пользователя | **Вне MVP** (FR-NOTIF-2) | Reviews/timeline/`reviewDecision` могут использоваться для review-состояния PR в UI (FR-TASKS-9), но не как категория уведомлений |
| Комментарии к Issue/PR/review | **Вне MVP** | Endpoints `/issues/comments`, `/pulls/{n}/comments`, `/pulls/{n}/reviews` доступны; тела комментариев/review могут участвовать только в детекции категории «Упоминание» при live-подтверждении; отдельные уведомления о комментариях не создаются |
| GitHub Actions / workflow runs | **Вне MVP** | Требует `Actions: read` (не в минимальной матрице); Notifications API `ci_activity` недоступен; не обещать |
| Запрос ревью на PR автора (не текущему пользователю) | **Не входит в категорию PRD** «запрос ревью текущему пользователю на PR» | При необходимости — только UI/данные PR; уведомление не создавать |

## 7. Lifecycle токенов, refresh, re-auth, revoke и безопасное хранение

### 7.1. Состояния авторизации

| Состояние | Условие входа | Поведение |
|---|---|---|
| `Disconnected` | Нет токенов в keychain / пользователь вышел | Onboarding с `Connect GitHub`; кеш может быть пустым; никаких запросов к GitHub |
| `DeviceFlowPending` | Запрошены `device_code`/`user_code` | Показ кода/ссылки; polling по правилам раздела 2.2; отмена/истечение/отказ → `Disconnected`/ошибка; токены ещё не сохранены |
| `AuthorizedNoInstall` | Токен получен, `GET /user/installations` пуст или нет нужных аккаунтов | Доступны публичные данные/профиль; onboarding-шаг «Install App»; `Connect` считается выполненным, но UI объясняет ограничение |
| `Connected` | Валидный access token; установки/разрешения доступны | Синхронизация по категориям; ETag/304; refresh до истечения или по 401; UI показывает доступные данные и ограничения |
| `Refreshing` | Обнаружен близкий expiry или получен 401 | Single-flight refresh; входящие запросы ждут; при успехе — атомарно сохранить новую пару и повторить запрос один раз; при ошибке — `ReauthRequired` |
| `ReauthRequired` | Refresh невозможен/`bad_refresh_token`/refresh истёк (6 месяцев)/повторный 401/403 auth | Кеш/настройки сохраняются; UI в режиме просмотра кеша; предложить повторный Device Flow; остановить auth-зависимую синхронизацию, не спамить запросами |
| `Disconnected` (явный) | Пользователь нажал Disconnect | Отменить запросы/таймеры; удалить access/refresh tokens из keychain; обнулить память; удалить account-scoped локальные данные согласно PRD FR-STORE-5 (в отличие от автоматического истечения/отзыва, где кеш и настройки сохраняются по FR-AUTH-5) |

### 7.2. Refresh, rotation, re-auth: контракт

- **Proactive refresh:** если в ответе есть `expires_in` и `refresh_token`, хранить expiry timestamp (не секрет) и обновлять заранее (например, за 5–10 минут до истечения; точное окно — ADR/реализация). При старте/выходе из сна проверять expiry; если истёк — refresh.
- **Reactive refresh:** при `401` на API-запросе попытаться выполнить refresh **один раз** (если есть refresh token), затем повторить исходный запрос один раз. Если повторный `401`/refresh не удался — `ReauthRequired`, остановить категорию/синхронизацию, показать приглашение; кеш не удалять.
- **Single-flight:** одновременно только один refresh; остальные запросы ждут результат; не запускать параллельные refresh (иначе ротация инвалидирует токены). Таймаут refresh-запроса и ограниченные повторы только для сетевых/5xx.
- **Rotation:** старые access и refresh токены перестают работать после успешного refresh; новая пара должна быть сохранена до использования нового access token (атомарная запись в keychain; при сбое записи — не продолжать с несохранённой парой/не оставлять несогласованное состояние; single JSON entry в keychain предпочтительнее двух раздельных записей).
- **Ошибки refresh:** `bad_refresh_token`/`invalid_grant`/отсутствие refresh token/истечение 6 месяцев → Device Flow re-auth; сеть/5xx → backoff+jitter, ограниченное число попыток, сохранить кеш/токен до исчерпания; при повторной неудаче — re-auth.
- **Re-auth:** новый Device Flow; после успеха заменить токены, перепроверить `/user/installations` и доступные permissions; кеш/настройки сохранить; если пользователь отозвал доступ — после re-auth данные снова доступны; если изменились permissions App — установки могут требовать одобрения.
- **Проверка permissions/установок:** периодически (например, при старте/после re-auth/по таймеру) обновлять `/user/installations`; при исчезновении организации/репозитория удалять/помечать недоступные данные; не считать stale cache актуальным.

### 7.3. Revoke / Disconnect / завершение сессии

- **App-side revoke:** `DELETE /applications/{client_id}/token` (один токен) и `DELETE /applications/{client_id}/grant` (вся авторизация) требуют Basic auth `client_id:client_secret`. Публичный desktop-клиент не может их безопасно использовать; **не встраивать client secret**. В коде не должно быть вызова этих endpoints с секретом.
- **Отзыв пользователем:** GitHub UI `Settings → Integrations → Applications → Authorized GitHub Apps → Revoke`; владелец организации может удалить установку App (это блокирует доступ к ресурсам организации, но не обязательно отзывает пользовательскую авторизацию). После отзыва API вернёт `401`; приложение переходит в `ReauthRequired`, сохраняет кеш и показывает приглашение. Webhook `github_app_authorization` в MVP недоступен (нет сервера), поэтому обнаружение — по `401`.
- **Явный Disconnect в приложении:** по действию пользователя: остановить планировщик, отменить in-flight HTTP, удалить токены из keychain, обнулить память, очистить account-scoped локальные данные (согласно PRD FR-STORE-5; FR-AUTH-5 о сохранении кеша относится к истечению/отзыву, а не к явному Disconnect), сбросить состояние в `Disconnected`. Пользователю можно показать ссылку на GitHub Settings для отзыва авторизации/удаления установки, но само приложение не вызывает revoke endpoint.
- **Завершение работы приложения:** нормальный выход не удаляет токены (сессия сохраняется для следующего запуска); отменяет все запросы/таймеры, дожидается завершения задач с ограниченным таймаутом, обнуляет токены в памяти; не оставляет фоновых процессов/трея/запросов после выхода (PRD FR-WIN-9). Аварийное завершение не должно оставлять токены в логах/дампах; keychain-запись остаётся согласованной (single entry).
- **Утечка/компрометация:** при подозрении — удалить токены локально, пользователь отзывает авторизацию в GitHub UI; при необходимости сменить client secret/private key владельцем App (в desktop их нет); не логировать токены и не отправлять телеметрию.

### 7.4. Безопасное хранение токенов

**Требования (обязательны для #12/#13):**

1. Только системное защищённое хранилище ОС: macOS Keychain (Keychain Services, generic password, per-user), Windows Credential Manager (`CredWrite`/`CredRead`, per-user/logon session), Linux Secret Service (D-Bus: GNOME Keyring/KWallet; spec Secret Service API). Ссылки — раздел 10.1.
2. Ключ записи: service = имя приложения (например, bundle id/`github-desktop-widget`), account = стабильный числовой GitHub user `id` (не `login`, не email — login может меняться; best practices GitHub). Для мультиаккаунта в будущем — отдельные записи по user id; в MVP один активный аккаунт.
3. Хранить единый версионированный JSON-секрет в одной keychain-записи (`{v, access_token, refresh_token, expires_at, refresh_expires_at, account_id}`) либо эквивалент с атомарным обновлением; не разделять access/refresh на две несогласованные записи. Секреты не писать в конфиг, UI State, SQLite, кеш, логи, диагностику, экспорт, резервные копии, frontend/localStorage, Tauri IPC, URL, сообщения об ошибках, трейсы.
4. Rust/Tauri: токены доступны только backend-модулю (Rust); frontend получает только auth-статус/профиль; команды IPC не возвращают токены; логи/ошибки проходят redaction (включая `ghu_`/`ghr_` и известные значения токенов); `zeroize`/очистка памяти при удалении/замене; не выводить токены в `Debug`/panic/ошибки HTTP-клиента; отключить телеметрию/автоотправку логов.
5. Кандидат библиотеки: crate `keyring` (docs.rs; версию зафиксировать в ADR #5/#12): `apple-native` (macOS Keychain), `windows-native` (Windows Credential Manager), `sync-secret-service` (Linux Secret Service; синхронные вызовы, отдельный поток, `libdbus` или `vendored`). Если не включить native feature, `keyring` использует **mock store** — это допустимо только в unit-тестах; production-сборка должна использовать native-хранилище (проверка сборки/теста).
6. Linux: Secret Service может отсутствовать/быть заблокирован (headless, нет keyring daemon, не разблокирован); вызовы синхронные/блокирующие (десятки–сотни мс); при недоступности — понятная ошибка с рекомендацией разблокировать/установить keyring, **без plaintext-fallback** на файл/конфиг/лог. Допустим только эфемерный in-memory режим с явным предупреждением, если продукт это разрешит; по умолчанию — не сохранять токен и показать ошибку.
7. Windows: Credential Manager привязан к logon session/пользователю; учитывать предупреждение `keyring` о многопоточности (доступ к одной credential — из одного потока/сериализованно).
8. macOS: Keychain может быть заблокирован/спросить доступ; имена service/account не должны быть пустыми; ошибки keychain показывать понятно, не падать.
9. Проверки: unit-тесты с mock keyring (set/get/delete, ошибки locked/denied, ротация, атомарность, zeroize); OS-интеграционные тесты (macOS/Windows/Linux) на реальном keychain с тестовым токеном (не коммитить); поиск секретов в конфиге/UI State/SQLite/логах/экспорте/бэкапах; проверка, что release-сборка не использует mock-store; тест Disconnect/удаления записи; тест недоступности хранилища (приложение не падает, токен не пишется на диск).

## 8. Rate limits, conditional requests, Retry-After и polling restrictions

### 8.1. Лимиты (DOC; authenticated значения — live-проверка)

| Ресурс/операция | Лимит | Примечания |
|---|---|---|
| REST primary, GitHub App user access token | 5,000 запросов/час **на пользователя** | Общий бюджет с другими GitHub App/OAuth app/PAT пользователя; 15,000/час только для App, принадлежащего GitHub Enterprise Cloud организации (не рассчитывать на это). Заголовки `x-ratelimit-limit/remaining/used/reset/resource`; значения могут различаться между регионами; ориентироваться на заголовки |
| GraphQL primary | 5,000 points/час на пользователя | Общий бюджет пользователя; стоимость query = запросы connections / 100 (мин. 1); 10,000 points/час для GHEC-org-owned App; node limits: `first`/`last` 1–100, не более 500,000 nodes; таймаут 10 с (502/504 + списание points) |
| REST primary, installation token | 5,000/час (масштабируется до 12,500) | **Не используется** (нет installation token/private key) |
| REST unauthenticated | 60/час на IP | Используется только для публичных проверок/обновлений; не основной путь |
| Search REST | 30 запросов/мин authenticated (все search endpoints, кроме code — 10/мин); 10/мин unauth | Отдельный `x-ratelimit-resource: search`; probe подтвердил 10/мин для анонима и заголовок search; результаты до 1,000, по 100/стр.; не polling-ить search каждую минуту |
| `GET /rate_limit` | Не списывает primary limit; может списывать secondary | Возвращает ресурсы `core`, `search`, `graphql`; не полагаться на точное `remaining`, authoritative — заголовки ответов |
| Secondary limits | ≤100 параллельных запросов (общее для REST+GraphQL); ≤900 points/мин на REST endpoint; ≤2,000 points/мин на GraphQL endpoint; ≤90 с CPU/60 с; ≤2,000 OAuth access token запросов/час для GitHub Apps/OAuth apps | `403` или `429`; `Retry-After` (если есть); иначе при `x-ratelimit-remaining: 0` — до `x-ratelimit-reset`; иначе ≥60 с + экспоненциальный backoff; продолжение запросов под лимитом может привести к бану |
| Device Flow | `interval` (default 5 с) между poll; `slow_down` добавляет 5 с; `expires_in` 900 с; 50 code submissions/час на приложение (OAuth docs; live-подтвердить для App); 2,000 OAuth token запросов/час secondary | Не превышать `interval`; один in-flight poll; уважать `slow_down` |
| Events API | До 300 событий / 30 дней; задержка 30 с–6 ч; `X-Poll-Interval` (probe: 60 с) | Не real-time; использовать ETag/If-None-Match; уважать `X-Poll-Interval` (может увеличиваться при нагрузке) |

### 8.2. Обработка ошибок и Retry-After

| Ответ | Классификация | Действие |
|---|---|---|
| `200` | Успех; сохранить ETag/Last-Modified, `X-Poll-Interval`, `Link`, rate headers; обновить last_success | Записать кеш атомарно; обновить расписание категории |
| `304` | Not Modified | Не заменять данные; обновить `X-Poll-Interval`/ETag; не считать ошибкой; **primary REST limit не списывается только при корректной авторизации** (probe без auth показал списание: remaining 38→37) |
| `401` | Невалидный/истёкший/отозванный токен | Попытка refresh один раз (если есть refresh token); иначе `ReauthRequired`; сохранить кеш/настройки; остановить auth-зависимую синхронизацию; не повторять 401-цикл (серия невалидных попыток может временно привести к `403` для всех запросов пользователя — S17) |
| `403` (rate limit) | Primary/secondary rate limit | Если `retry-after` — ждать указанные секунды; если `x-ratelimit-remaining: 0` — до `x-ratelimit-reset`; иначе ≥60 с + backoff+jitter; поставить на паузу категорию/аккаунт; не долбить |
| `403` (permission) | «Resource not accessible by integration» / `X-Accepted-GitHub-Permissions` | Не retry-ить; пометить capability/endpoint недоступным; показать partial/fallback; записать в лог только тип/endpoint без токена; проверить установку/permissions |
| `404` | Нет доступа/приватный ресурс/не найден | Скрыть/пометить unavailable; negative cache (не запрашивать на каждом poll); не путать с пустым списком; проверить установку/репозиторий |
| `410` | Удалённый Issue/устаревший API version | Убрать/пометить stale; не retry; проверить `X-GitHub-Api-Version` |
| `422` | Validation/поиск без `is:issue`/`is:pull-request`/невалидный query | Исправить запрос/показать пустое состояние; не retry-ить |
| `429` | Rate limit | Как 403 rate limit: `Retry-After`/reset/≥60 с/backoff |
| `5xx`, `502`, `504`, timeout | Временная ошибка/таймаут | Backoff+jitter, ограниченное число попыток; сохранить кеш; показать ненавязчивый индикатор; GraphQL timeout может списать points |
| GraphQL `200` с `errors`/partial `data` | Частичный ответ/ошибка валидации/ресурсный лимит; при превышении primary rate limit GraphQL также может вернуть HTTP `200` с ошибкой и `x-ratelimit-remaining: 0` (S42) | Использовать только полные данные; partial пометить; не считать успешным полный sync; проверять `x-ratelimit-remaining`/ошибку; не retry бесконечно |
| GraphQL `401` (insufficient permissions по docs) | Недостаточно прав/невалидный токен | Отличить auth (refresh/re-auth) от permissions; пометить недоступным; fallback на REST endpoint с `X-Accepted-GitHub-Permissions` |
| GraphQL `403` | Secondary rate limit (или иная ошибка) | Как rate limit; `Retry-After`/backoff |
| Сеть/офлайн | Нет соединения | Показать кеш; не очищать кеш; backoff; возобновить автоматически при восстановлении сети (PRD SYNC) |

### 8.3. Conditional requests, ETag и кеширование

- Для REST `GET`: сохранять `ETag` (включая кавычки) и/или `Last-Modified` в метаданных кеша для каждого endpoint + набора параметров; отправлять `If-None-Match`/`If-Modified-Since`; при `304` не заменять тело, обновлять метаданные/расписание.
- Документация GitHub: `304` не списывает primary rate limit, **если запрос корректно авторизован** (`Authorization`); probe без авторизации показал, что `304` всё равно списал лимит (38→37). В live-тесте нужно подтвердить authenticated `304` (ожидается без списания).
- Держать запросы стабильными (одинаковые параметры/сортировка/размер страницы), чтобы чаще получать `304`; избегать нестабильной сортировки (`sort=updated`) при пагинации, если нужен стабильный кеш; не парсить URL вручную — использовать `Link` header.
- Events API оптимизирован для polling: ETag + `X-Poll-Interval` (probe: 60 с); учитывать 300 событий/30 дней.
- GraphQL: **нет документированного ETag/If-None-Match/304**; кешировать в SQLite по TTL/updatedAt, запрашивать минимальный набор полей, использовать `rateLimit { cost remaining resetAt }` для бюджета; не polling-ить `contributionsCollection` каждую минуту; не использовать мутации.
- Условные запросы для `POST/PUT/PATCH/DELETE` не поддерживаются (и write-запросов в MVP нет).

### 8.4. Polling restrictions и планировщик

1. **Дефолтный интервал 1 минута — не «полный опрос всех endpoints каждую минуту».** Планировщик категорийный:
   - уведомления/задачи (Issues/PR/timeline/reviews) — чаще, с ETag/304 и `since`/инкрементальной выборкой;
   - репозитории/профиль/установки — реже (TTL больше);
   - Projects v2 — по TTL/при раскрытии/по мере изменения;
   - GraphQL contributions — существенно реже (стоимость points; без 304), только по TTL/при открытой вкладке/ручном обновлении;
   - search — только по вводу пользователя (debounce, отмена устаревших запросов), не в фоне.
   Точные интервалы — ADR #5/#16; ограничения: не превышать пользовательский интервал, уважать `X-Poll-Interval`, `Retry-After`, rate limits, не создавать параллельных дублирующих задач.
2. **Уважать `X-Poll-Interval`:** для Events endpoint'ов не опрашивать чаще указанного значения (probe: 60 с; может увеличиваться); хранить next_poll_at на endpoint/категорию.
3. **Один in-flight запрос на категорию/endpoint/аккаунт;** новые ручные обновления не создают дубликат; результаты отменённых запросов не перезаписывают новые; API-клиент поддерживает отмену/таймауты.
4. **Backoff+jitter:** при 429/403 rate limit/5xx/сетевых ошибках; глобальная пауза до `retry-after`/`reset`; ограниченное число retries; после исчерпания — показать ошибку/устаревание, не бесконечный цикл.
5. **Ручное «Обновить сейчас»:** ставит приоритетную задачу, но соблюдает rate limit/`Retry-After`; при 403/429 показывает понятное сообщение и время следующей попытки; не сбрасывает кеш.
6. **Отмена при завершении:** полное закрытие приложения/выход останавливает таймеры, отменяет HTTP-запросы, не запускает новые; после выхода фоновых запросов/уведомлений нет (PRD WIN/SYNC/NOTIF). Никаких webhook-серверов/входящих портов в MVP; polling — осознанный выбор локального приложения без backend.
7. **Бюджет:** 5,000 REST/час ≈ 83 запроса/мин на пользователя (shared); при 1-минутной синхронизации без ETag/304 полный опрос быстро исчерпает лимит. ETag/304 + категорийные TTL + GraphQL cost control обязательны; в live-тесте фиксировать `x-ratelimit-*` и стоимость query; при исчерпании — пауза, не продолжать запросы.

## 9. Mock и integration test contract

### 9.1. Общие соглашения

- **Без реальных секретов:** в фикстурах и тестах использовать синтетические значения (`test-access-token`, `test-refresh-token`), а не реальные `ghu_`/`ghr_`/PAT. Проверка redaction должна знать тестовое значение и отдельно проверять паттерны `ghu_`/`ghr_` на синтетических примерах. Тестовые токены не коммитить в конфиг/логи; live-тесты — только с переменными окружения/локальным keychain и не в PR CI.
- **Mock HTTP server:** базовые URL конфигурируемые (`GITHUB_API_BASE`, `GITHUB_OAUTH_BASE`); проверять method, path, query, headers:
  - REST: `Authorization: Bearer <token>` (не `token`), `Accept: application/vnd.github+json`, `X-GitHub-Api-Version: 2026-03-10`, непустой `User-Agent`, `If-None-Match` при наличии кеша;
  - OAuth device/refresh: `Accept: application/json`, `Content-Type: application/x-www-form-urlencoded`, `client_id`, без `client_secret` в refresh (для device-flow token) и без секретов в логах;
  - GraphQL: `POST /graphql`, `Authorization: Bearer`, `Content-Type: application/json`, тело `{query, variables}`.
- **Проверять:** кеш/ETag/304; `Link`/cursor пагинацию; `X-Poll-Interval`; rate headers/`Retry-After`; single-flight/отмену/таймауты; отсутствие параллельных дубликатов; отсутствие токенов в логах/ошибках/конфиге/БД/экспорте; отсутствие любых write-запросов (assert по журналу mock-сервера); fake clock для backoff/интервалов; shutdown отменяет всё.
- **Live integration:** отдельный тестовый GitHub App с 4 read-only permissions и включённым Device Flow; тестовый аккаунт + тестовая организация + второй пользователь для назначений/ревью; public/private репозитории; org Project v2; Issue Fields Priority; фиксировать redacted-транскрипты и заголовки; не использовать production-аккаунт; токены не коммитить. Live-тесты помечены `L-*` и обязательны до закрытия #6 (раздел 11).

### 9.2. Каталог контрактов

| Contract ID | Endpoint'ы | Mock-сценарии/фикстуры (обязательные) | Ключевые проверки | Live |
|---|---|---|---|---|
| `C-AUTH-01` | A1 `POST /login/device/code` | 200 JSON с `device_code`/`user_code`/`verification_uri=https://github.com/login/device`/`expires_in=900`/`interval=5`; 404 (`{"error":"Not Found"}` для несуществующего client_id — probe); 5xx/таймаут/обрыв; опционально `device_flow_disabled`/`invalid_client` | Нет секретов в запросе/логах; `user_code` показывается, `device_code` не логируется; таймаут/отмена | L-01 |
| `C-AUTH-02` | A2 poll `POST /login/oauth/access_token` | 200 `{error:"authorization_pending"}`; `slow_down` (интервал увеличивается на 5 с, использовать новый); `expired_token`; `access_denied`; `device_flow_disabled`; `incorrect_client_credentials`; `incorrect_device_code`/`bad_verification_code`; `unsupported_grant_type`; success `{access_token:"test-access-token", token_type:"bearer", scope:"", expires_in:28800, refresh_token:"test-refresh-token", refresh_token_expires_in:15897600}`; success без expires/refresh (non-expiring, если приложение так настроено) | Fake clock: не чаще `interval`, +5 с на `slow_down`, остановка на `expires_in`; один in-flight; отмена/закрытие окна прекращает polling; 5xx/сеть — ограниченный backoff; ни одного запроса с `client_secret` | L-02, L-03 |
| `C-AUTH-03` | A3 refresh | 200 новая пара; 400/401 `bad_refresh_token`; 5xx/таймаут; отсутствие `client_secret` в теле; ротация (после использования старого refresh — ошибка) | Single-flight; повтор исходного запроса один раз; атомарная запись в keychain/mock; старые токены заменены; при ошибке → `ReauthRequired`, кеш цел; ограниченные retry | L-10 |
| `C-AUTH-04` | A4 revoke/disconnect | Mock 401 для отозванного токена; assert отсутствия вызова `DELETE /applications/{client_id}/token` и `DELETE /applications/{client_id}/grant`; mock ошибок keychain при удалении | Disconnect удаляет keychain entries, отменяет запросы, останавливает таймеры, очищает память; в бинаре/конфиге нет client secret; 401 → re-auth без удаления кеша; никаких write-запросов | L-11 |
| `C-AUTH-05` | A5/A6 installations | `/user/installations`: `User` + `Organization`, `permissions`, `repository_selection`, пагинация; пустой список; 401/403; `/user/installations/{id}/repositories`: страницы, `permissions`, public/private | Пустой список → install prompt; private/org не показываются до установки; 403/404 → partial; повторная проверка после install/re-auth | L-04, L-05 |
| `C-PROF-01` | A7/A8 profile | 200 private-limited/public fixture (`login`, `id`, `avatar_url`, `name`, `bio`, `html_url`, `public_repos`, опционально `total_private_repos`); 304; 401; 403; 404 | Счётчики не выдумываются; fallback на публичный профиль; токен не в логах; ошибка не ломает UI | L-05 |
| `C-REPO-01` | R1–R4 repos | `/user/repos`/`/users/...`/`/orgs/...`/`/repos/...`: страницы Link, `private`, `owner.type`, `pushed_at`, `updated_at`, `permissions`; 304; 301; 403/404; 422 | Только доступные репозитории; личные/рабочие разделяются по owner/installation; 404 negative cache; сортировка по активности; нет Contents-запросов | L-05, L-06 |
| `C-REPO-02` | R5 repo events | 200 массив событий; ETag + `If-None-Match` → 304; `X-Poll-Interval`; пустой массив; 403/404 | 304 не заменяет данные; next poll ≥ `X-Poll-Interval`; не используется для уведомлений; latency/300-ограничение учтены | L-07 |
| `C-ISSUE-01` | I1–I4 issues list/get | Fixtures списков/деталей: `state`, `assignees`, `labels`, `milestone`, `created_at`, `updated_at`, `closed_at`, `pull_request` (для PR), `issue_field_values`; `GET /issues?filter=assigned&state=all&since=...` и `filter=mentioned` (assigned/mentioned, PR-фильтр); пагинация; `since`; 304; 301/404/410/422 | PR исключаются из Issue-метрик; 404/410 → partial/removed; `since` не теряет изменения; пустое ≠ ошибка; private/403 → partial/«Нет данных»; baseline без ложных уведомлений | L-08 |
| `C-ISSUE-02` | I5 timeline | 200 массив событий типов `assigned`, `unassigned`, `closed`, `reopened`, `review_requested`, `review_request_removed`, `reviewed`, `review_dismissed`, `commented`, `mentioned`; `exclude`; pagination; 400/404/410 | Дедуп по event `id`/`node_id`; baseline при первом sync; события без прав не запрашиваются; review events только из timeline (issue events их не содержат); `mentioned` трактуется как body-mention (комментарии/review — только после live-подтверждения) | L-09 |
| `C-ISSUE-03` | I7 issue comments (упоминания в комментариях) | 200 comments, `since`, пагинация; 404/422; body fixtures с `@viewer`, без упоминания, экранированный/код-блок; comment id/node_id | Не создавать отдельную категорию комментариев (вне MVP); использовать только для категории «Упоминание» при подтверждении; ошибка не ломает остальные; дедуп comment/event id; иначе «Нет данных» | L-09 |
| `C-ISSUE-04` | I6 + Priority | Issue с `issue_field_values` (`issue_field_name=Priority`, `data_type=single_select`, значения `Urgent/High/Medium/Low`); отсутствие поля; renamed/custom/ambiguous; Restricted/скрытое поле; project item fields single_select; 301/404/410 | Приоритет только при надёжном значении; иначе нейтрально/сортировка по новизне/активности; никаких дополнительных `Issue Fields` запросов | L-08, L-15 |
| `C-PR-01` | P1/P2 pulls list/get | PR fixtures: draft/open/merged/closed; `state`, `draft`, `merged`, `merged_at`, `closed_at`, `created_at`, `updated_at`, `user`, `assignees`, `requested_reviewers`; 304; 404/406/422/500/503; пагинация | Lifecycle-состояния выводятся раздельно; review-статус не выдумывается; 404/403 → partial; `Pull requests: read` достаточно (без Contents) | L-08 |
| `C-PR-02` | P3/P4/P5 reviews/reviewers/comments | Reviews: `APPROVED`/`CHANGES_REQUESTED`/`COMMENTED`/`DISMISSED`/`PENDING`, `submitted_at`, `user`, `commit_id`, `body`; requested reviewers: `users[]` (viewer/other) и `teams[]`; comments: since + body; 200 | Дедуп по review id/event node_id; direct user review request → категория «Запрос ревью»; team requests не обещать/«Нет данных»; PENDING не считать уведомлением; reviews/body — для review state UI (FR-TASKS-9) и возможного упоминания в review/comment при live-подтверждении; изменение review-статуса как уведомление вне MVP | L-08, L-09 |
| `C-PROJ-01` | J1–J4 org Projects v2 | List projects (state open/closed, public, owner, Link cursor); fields (`single_select` options); items (`content_type` Issue/PullRequest/DraftIssue, `archived_at`, `fields[]` значения, `content`/null); 304/401/403; пагинация `before/after` | Draft Issues не в Issue-метриках; archived items отделяются; priority только из распознаваемого single-select; cursor не теряет/не дублирует; 403/404 → partial/ограничение | L-10, L-15 |
| `C-PROJ-02` | J5/J6 personal Projects v2 | Mock unavailable (`403`/`404`/`401`); GraphQL `user.projectsV2`/`viewer.projectsV2` negative fixture (pending live); UI state | Endpoint не вызывается в обычном sync; UI показывает «Нет данных»/ограничение; не подменяет PAT; нет бесконечных retry | L-11 |
| `C-ACT-01` | E1–E3 + R5 events | Events fixture типов `PushEvent`, `IssuesEvent`, `PullRequestEvent`, `PullRequestReviewEvent`, `CreateEvent` и др.; ETag/304; `X-Poll-Interval: 60`; Link; 300/30d; 401/403/503 | Не real-time; пустое ≠ ошибка; дедуп по event id; не используется как единственный источник уведомлений; уважение `X-Poll-Interval` | L-07 |
| `C-ACT-02` | E4 GraphQL contributions | 200 `contributionCalendar` (weeks/days, counts/levels), `totalContributions`, `contributionYears`, restricted flags; partial `errors`; 401/403/502/504; timing/cost | Публичные/permission-доступные данные; private/partial помечаются; нет ETag; кеширование/TTL; не polling каждую минуту; `rateLimit` учтён | L-12, L-13 |
| `C-SRCH-01` | E5/E6 search | 200 issues/repos; `is:issue` и `is:pull-request` раздельно; `mentions:USER` (адресный поиск упоминаний); 422 без qualifier для GitHub App UAT; `incomplete_results=true`; max 1000; 403/429; Link; search rate headers | Debounce/cancel; только доступные ресурсы; 422 не retry; не вызывать search в фоне каждую минуту; private не утекают; `mentions:` не считать единственным/полным источником без live-подтверждения | L-09, L-14 |
| `C-NOTIF-01` | N1/N2 notifications + локальные 3 категории | Mock 401/403 для `/notifications*`; assert журнал запросов не содержит `/notifications*`; локальные события только 3 категорий (упоминание, назначение исполнителем Issue/PR, запрос ревью пользователю); dedup по стабильным ID; fake clock 9:59/10:00/10:01 для ≤1 системного уведомления на объект/10 мин; события в окне остаются в локальном центре; недоступная/неподтверждённая категория → «Нет данных», нативного уведомления нет; локальная отметка прочитано | Никаких вызовов Notifications API и write-запросов; только 3 категории; лимит 10 мин не меняет частоту sync; ошибка одной категории не ломает остальные; UI не обещает GitHub feed/недоступные категории | L-09, L-14 |
| `C-RATE-01` | A9 + все REST | 403 primary (`x-ratelimit-remaining: 0`, reset); 403/429 secondary (`retry-after`); 5xx/502/504; 304 авторизованный/неавторизованный; разные `x-ratelimit-resource`; `/rate_limit` response; fake clock | Пауза до reset/`retry-after`/≥60 с; backoff+jitter; нет бесконечных retry; ручной refresh соблюдает; заголовки authoritative; shutdown отменяет таймеры | L-12 |
| `C-GQL-01` | GraphQL общий | 200 `data`; 200 `data`+`errors` partial; 200 с ошибкой primary rate limit и `x-ratelimit-remaining: 0`; 401 insufficient permissions; 403 secondary rate limit; 502/504 timeout; `rateLimit { cost limit remaining resetAt }` | Не считать partial/200-error полным успехом; проверять заголовки/ошибки; различать 401 auth vs permissions; нет ETag; variables/узел-лимиты; стоимость query; fallback на REST | L-12/L-13 |
| `C-REL-01` | X3 releases (вспомогательно, #25) | 200 latest release JSON (`tag_name`, `html_url`, `body`, `published_at`); 404/403/429; public read без auth | Только уведомление + открытие URL; никакой авто-загрузки/установки/автоперезапуска; проверка при запуске и каждые 24 ч + вручную, не в 60-сек sync; не расширять permissions MVP; проверить в #25 | L-16 (в #25) |

### 9.3. Live integration test plan (`L-*`)

Выполняется только на тестовом GitHub App/аккаунте/организации; секреты и токены не коммитятся и не попадают в отчёт — прикладываются только redacted-транскрипты/заголовки. До выполнения этих проверок соответствующие строки матрицы остаются `PENDING-LIVE`.

| ID | Сценарий | Ожидаемый результат / доказательство |
|---|---|---|
| L-01 | Регистрация тестового App по 2.1; Device Flow успешный (`Connect GitHub` → код → подтверждение) | Получены `ghu_...`, `expires_in=28800`, `ghr_...`, `refresh_token_expires_in=15897600`; токены только в keychain; `GET /user` 200; нет client secret в приложении |
| L-02 | Device Flow negative: отмена пользователем; повторный poll после истечения/неверный код; проверка `slow_down` (mock или реальный частый poll); `device_flow_disabled` (временно выключить флаг на тестовом App) | Понятные состояния/сообщения; polling останавливается; нет бесконечного цикла; после выключения флага — `device_flow_disabled` |
| L-03 | Refresh: дождаться/смоделировать близкое истечение; выполнить refresh один раз; повторно использовать старый refresh | Новая пара сохранена атомарно; старый refresh/access отвергаются; нет параллельных refresh; `bad_refresh_token` → `ReauthRequired` |
| L-04 | Установка App на тестовый аккаунт (выбранные репозитории) и тестовую организацию; до/после установки вызвать `/user/installations` и `/user/installations/{id}/repositories` | До установки — публичные данные/install prompt; после — private/org репозитории в списке с `permissions` |
| L-05 | Профиль: `GET /user`, `GET /users/{username}`; проверить публичные/приватные счётчики репозиториев | Поля профиля отображаются; приватные счётчики только при наличии; при отсутствии — нейтральное/частичное состояние без выдуманных чисел |
| L-06 | Coverage репозиториев: public repo без установки; private repo установленного аккаунта; private org repo установленной организации; чужой/недоступный repo | Public — доступен; private/org — только после установки/прав/доступа; недоступный — `404`/скрыт; нет утечек |
| L-07 | Activity/events: `/users/{username}/events`, `/received_events`, `/repos/{repo}/events`; повторить с `If-None-Match` под auth; проверить `X-Poll-Interval`, 300/30d, private events | 200/304; authenticated 304 не списывает `x-ratelimit-remaining`; next poll ≥ `X-Poll-Interval`; private events доступны/ограничены согласно подтверждённой матрице |
| L-08 | Issues/PR: списки/детали, `since`, PR-фильтр по `pull_request`, lifecycle Draft/Open/Merged/Closed, priority из Issue Fields; private/org/issues без прав | Корректная фильтрация PR из Issue-метрик; состояния и Priority соответствуют данным; 403/404 → partial; `issue_field_values` присутствуют/отсутствуют ожидаемо |
| L-09 | Уведомления (3 категории): второй пользователь упоминает viewer в Issue body / PR body / Issue comment / PR comment / review body / review comment; назначает viewer на Issue и на отдельный PR; запрашивает viewer ревью на PR; проверять `filter=mentioned`, `filter=assigned`, timeline `mentioned`/`assigned`/`review_requested`, search `mentions:USER`, `requested_reviewers`, дедуп и лимит 10 мин | Для назначения и direct user review request — корректные события/ID; для упоминаний — зафиксировать, какие случаи (body/comment/review) реально обнаруживаются; comment/review-mention без надёжного API → категория не обещается/«Нет данных»; team review request не разрешается в пользователя без прав (ожидаемое ограничение); baseline без ложных уведомлений; дубликатов нет; лимит 10 мин на объект проверен |
| L-10 | Org Projects v2: список/поля/items организации с org Project v2; cursor пагинация; Draft Issue; archived item; priority single-select | Позитив: проекты/поля/items читаются с `Projects` org read; cursor не теряет/не дублирует; Draft/archived обрабатываются; Priority только при распознаваемом значении; fields/items permissions подтверждены |
| L-11 | Personal Projects v2 negative: REST `/users/{username}/projectsV2*` с App UAT; GraphQL `viewer.projectsV2`/`user.projectsV2`; отзыв авторизации в GitHub UI → `401`; явный Disconnect | REST — документированный отказ/недоступность; GraphQL — зафиксировать фактический `401`/ошибку/пусто; UI показывает ограничение; отзыв → `ReauthRequired` с сохранением кеша; Disconnect удаляет токены/останавливает запросы |
| L-12 | Rate limits: authenticated `GET /rate_limit`, заголовки REST/GraphQL (core/graphql/search), `rateLimit.cost`, authenticated 304, `Retry-After`/`reset` (mock или контролируемый тест), `/rate_limit` | `core` 5,000/час (shared), GraphQL 5,000 points/час, search 30/мин auth; 304 auth не списывает primary; backoff/пауза работают; нет бесконечных retry |
| L-13 | Contributions GraphQL: публичные contributions; пользователь с включёнными private contributions; проверить restricted fields/ошибки/стоимость | Публичные данные корректны; private/internal отражаются как partial/недоступные согласно факту; числа не синтезируются; нет polling каждую минуту; `rateLimit` учитывается |
| L-14 | Search: `is:issue`/`is:pull-request` раздельно; `mentions:USER`; запрос без qualifier (ожидается `422` для App UAT); `/search/repositories`; Notifications API с App token (ожидается `401`/`403`) | 422 без qualifier подтверждён; результаты только доступные; `mentions:USER` проверен как источник упоминаний; Notifications endpoints не вызываются в sync; лимиты search соблюдаются |
| L-15 | Issue Fields: репозиторий с включёнными Issue Fields и Priority; переименованное/удалённое/скрытое поле; project single-select Priority | Распознавание только надёжного значения; иначе нейтральный индикатор; `issue_field_values`/project fields доступны без `Issue Fields` permission |
| L-16 | Releases (в #25): публичный релиз проекта; проверить запуск/24 ч/вручную; при необходимости private repo | Уведомление о версии + открытие страницы релиза; никакой авто-загрузки/установки/автоперезапуска; проверка не связана с 60-сек sync; публичный repo читается без Contents permission; #6 не расширяет permissions |

## 10. Проверки, доказательства и воспроизводимость

### 10.1. Официальные источники (GitHub Docs / платформенные docs, доступ 2026-12-29 UTC / 2026-12-30 MSK)

| ID | Тема | URL |
|---|---|---|
| S1 | Регистрация GitHub App | https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/registering-a-github-app |
| S2 | Изменение настроек App, Enable Device Flow | https://docs.github.com/en/apps/maintaining-github-apps/modifying-a-github-app-registration |
| S3 | Выбор permissions, implicit public read, GraphQL 401 | https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/choosing-permissions-for-a-github-app |
| S4 | Публичность/приватность App | https://docs.github.com/en/apps/creating-github-apps/registering-a-github-app/making-a-github-app-public-or-private |
| S5 | Установка собственного App | https://docs.github.com/en/apps/using-github-apps/installing-your-own-github-app |
| S6 | Авторизация GitHub Apps (authorize vs install) | https://docs.github.com/en/apps/using-github-apps/authorizing-github-apps |
| S7 | Действие от имени пользователя, ограничения доступа | https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/authenticating-with-a-github-app-on-behalf-of-a-user |
| S8 | Генерация user access token, Device Flow, ошибки | https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app |
| S9 | Refresh user access tokens | https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/refreshing-user-access-tokens |
| S10 | OAuth Device Flow (формат, ошибки, 50/час) | https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps |
| S11 | Building a CLI with a GitHub App (Device Flow tutorial) | https://docs.github.com/en/apps/creating-github-apps/writing-code-for-a-github-app/building-a-cli-with-a-github-app |
| S12 | Best practices for creating a GitHub App | https://docs.github.com/en/apps/creating-github-apps/about-creating-github-apps/best-practices-for-creating-a-github-app |
| S13 | Token expiration and revocation | https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/token-expiration-and-revocation |
| S14 | Revoking authorization of GitHub Apps (user UI) | https://docs.github.com/en/apps/using-github-apps/reviewing-and-revoking-authorization-of-github-apps |
| S15 | REST OAuth authorizations (`DELETE /applications/...`) | https://docs.github.com/en/rest/apps/oauth-applications |
| S16 | Permissions required for GitHub Apps | https://docs.github.com/en/rest/authentication/permissions-required-for-github-apps |
| S17 | Authenticating to the REST API | https://docs.github.com/en/rest/authentication/authenticating-to-the-rest-api |
| S18 | Rate limits for the REST API | https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api |
| S19 | Best practices for using the REST API (conditional requests, polling) | https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api |
| S20 | Troubleshooting the REST API (403/404, X-Accepted-GitHub-Permissions, User-Agent) | https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api |
| S21 | API Versions (2026-03-10 / 2022-11-28) | https://docs.github.com/en/rest/about-the-rest-api/api-versions |
| S22 | REST users (`GET /user`, `/users/{username}`) | https://docs.github.com/en/rest/users/users |
| S23 | REST installations (`/user/installations`, `/installation/repositories`) | https://docs.github.com/en/rest/apps/installations |
| S24 | REST repositories (`/user/repos`, org/user repos, `/repos/{owner}/{repo}`, events) | https://docs.github.com/en/rest/repos/repos |
| S25 | REST issues (`/issues`, repo issues, get issue) | https://docs.github.com/en/rest/issues/issues |
| S26 | REST timeline events | https://docs.github.com/en/rest/issues/timeline |
| S27 | REST issue comments | https://docs.github.com/en/rest/issues/comments |
| S28 | REST issue field values | https://docs.github.com/en/rest/issues/issue-field-values |
| S29 | REST pull requests | https://docs.github.com/en/rest/pulls/pulls |
| S30 | REST pull request reviews | https://docs.github.com/en/rest/pulls/reviews |
| S31 | REST requested reviewers | https://docs.github.com/en/rest/pulls/review-requests |
| S32 | REST pull request review comments | https://docs.github.com/en/rest/pulls/comments |
| S33 | REST Projects v2 projects | https://docs.github.com/en/rest/projects/projects |
| S34 | REST Projects v2 fields | https://docs.github.com/en/rest/projects/fields |
| S35 | REST Projects v2 items | https://docs.github.com/en/rest/projects/items |
| S36 | REST events (Activity) | https://docs.github.com/en/rest/activity/events |
| S37 | REST notifications (classic PAT only) | https://docs.github.com/en/rest/activity/notifications |
| S38 | REST search | https://docs.github.com/en/rest/search/search |
| S39 | Issue event types (timeline events) | https://docs.github.com/en/rest/using-the-rest-api/issue-event-types |
| S40 | GitHub event types | https://docs.github.com/en/rest/using-the-rest-api/github-event-types |
| S41 | REST rate limit endpoint | https://docs.github.com/en/rest/rate-limit/rate-limit |
| S42 | GraphQL rate limits, query/node limits | https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api |
| S43 | Forming calls with GraphQL | https://docs.github.com/en/graphql/guides/forming-calls-with-graphql |
| S44 | GraphQL Users reference (ContributionsCollection) | https://docs.github.com/en/graphql/reference/users |
| S45 | GraphQL Projects reference (ProjectV2/Item/Field) | https://docs.github.com/en/graphql/reference/projects |
| S46 | GraphQL Pulls reference (ReviewRequest, PullRequestReview) | https://docs.github.com/en/graphql/reference/pulls |
| S47 | GraphQL Issues reference (IssueField types) | https://docs.github.com/en/graphql/reference/issues |
| S48 | GraphQL Search reference | https://docs.github.com/en/graphql/reference/search |
| S49 | Using the API to manage Projects (`read:project`, token types) | https://docs.github.com/en/issues/planning-and-tracking-with-projects/automating-your-project/using-the-api-to-manage-projects |
| S50 | Managing issue fields (default Priority) | https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/managing-issue-fields |
| S51 | `keyring` Rust crate docs (platform stores, caveats, mock) | https://docs.rs/crate/keyring/3.6.3 |
| S52 | Apple Keychain Services | https://developer.apple.com/documentation/security/keychain-services |
| S53 | Microsoft `CredWriteW` (Windows Credential Manager) | https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credwritew |
| S54 | freedesktop Secret Service API | https://specifications.freedesktop.org/secret-service/latest/ |
| S55 | GitHub Releases REST (вспомогательно, #25) | https://docs.github.com/en/rest/releases/releases |
| S56 | Searching issues/PR: qualifier `mentions:` / `team:` / `involves:` | https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests |

### 10.2. Минимальные безопасные запросы (без токенов/секретов)

Все запросы выполнены 2026-12-29 UTC (2026-12-30 MSK) без `Authorization`, с синтетическим/несуществующим `client_id` там, где применимо. Реальные токены/секреты не использовались.

| Probe | Запрос/условия | Результат |
|---|---|---|
| P-01 | `GET https://api.github.com/rate_limit` без auth | `200`; `x-ratelimit-limit: 60`, `x-ratelimit-resource: core`; в теле `core.limit=60`, `search.limit=10`, `graphql.limit=0` |
| P-02 | `GET https://api.github.com/users/octocat/events?per_page=1` с `X-GitHub-Api-Version: 2026-03-10` | `200`; `etag: "71430a..."`; `x-poll-interval: 60`; `x-github-api-version-selected: 2026-03-10`; `x-ratelimit-limit: 60` |
| P-03 | Повтор P-02 с `If-None-Match` (тот же ETag) | `304`, пустое тело, `x-poll-interval: 60`; **без Authorization** `x-ratelimit-remaining` уменьшился `38 → 37` (подтверждает, что exemption для 304 в docs относится к авторизованным запросам); authenticated 304 — live |
| P-04 | `GET https://api.github.com/orgs/github/projectsV2?per_page=1` без auth (2026-03-10 и 2022-11-28) | `200` (публичные org Projects v2), cursor `Link` (`after=...`), `x-github-api-version-selected: 2026-03-10` |
| P-05 | `GET https://api.github.com/users/octocat/projectsV2?per_page=1` без auth | `200`, `[]` (публичный список personal проектов; сам personal projects REST для App UAT всё равно `UNAVAILABLE` по документации) |
| P-06 | `GET https://api.github.com/user` без auth | `401 {"message":"Requires authentication", ...}` |
| P-07 | `GET https://api.github.com/notifications` без auth | `401 {"message":"Requires authentication", ...}` (отсутствие auth не доказывает поддержку UAT; `UNAVAILABLE` подтверждено docs S37) |
| P-08 | `GET https://api.github.com/repos/octocat/Hello-World/issues?per_page=1` с `X-GitHub-Api-Version: 2026-03-10` без auth | `200`, `etag`, `Link` pagination; публичный issues read подтверждён |
| P-09 | `GET https://api.github.com/search/issues?q=is:issue+is:open` без auth | `200`; `x-ratelimit-resource: search`, `x-ratelimit-limit: 10` (unauth); `Link` pagination |
| P-10 | `POST https://api.github.com/graphql` без auth | `403` с сообщением о превышении rate limit; `x-ratelimit-resource: graphql`, `x-ratelimit-limit: 0`; анонимный GraphQL недоступен (ожидаемо) |
| P-11 | `POST https://github.com/login/device/code` и `/login/oauth/access_token` с синтетическим несуществующим `client_id`, `Accept: application/json` | `404 {"error":"Not Found"}` на обоих endpoint; коды `authorization_pending`/`device_flow_disabled` и т.п. без реального App не проверить — `PENDING-LIVE` |

### 10.3. Как воспроизвести проверку permission-метаданных

Официальные REST-страницы GitHub Docs содержат в HTML `__NEXT_DATA__` с массивом `restOperations`: `verb`, `requestPath`, `title`, `progAccess` (`userToServerRest`, `serverToServer`, `fineGrainedPat`, `permissions`, `allowsPublicRead`), а также секцию «Fine-grained access tokens for ...» с явным текстом «works with GitHub App user access tokens / does not work with ...». Проверка выполнялась так (пример для Projects items; без секретов):

```bash
# 1) Получить официальную страницу с фиксированной версией API
curl -sS 'https://docs.github.com/en/rest/projects/items?apiVersion=2026-03-10' -o /tmp/projects-items.html

# 2) Извлечь progAccess для каждого endpoint (Python 3, только stdlib)
python3 - <<'PY'
import json, re
s = open('/tmp/projects-items.html').read()
data = json.loads(re.search(r'<script id="__NEXT_DATA__" type="application/json">(.*?)</script>', s, re.S).group(1))
for op in data['props']['pageProps']['restOperations']:
    pa = op.get('progAccess', {})
    print(op['verb'].upper(), op['requestPath'], pa.get('userToServerRest'), pa.get('permissions'))
PY
```

Ожидаемый результат для Projects items: org endpoints — `userToServerRest=true`, permission `"Projects" organization permissions: read`; user endpoints — `userToServerRest=false`, permissions пусто, а в HTML-секции указано «does not work with GitHub App user access tokens...». Аналогично проверены все страницы из S22–S38; итог сведён в разделы 3–4. Дополнительно использовался официальный reference permissions (S16) и GraphQL reference (S44–S48).

### 10.4. Что НЕ проверено live (и почему)

- Фактическая регистрация GitHub App, включение Device Flow, получение реального client ID — не выполнялись (нет доступа к аккаунту/секретам; по условию секреты не использовать).
- Реальный Device Flow: `authorization_pending`, `slow_down`, `expired_token`, `access_denied`, `device_flow_disabled`, успешная выдача `ghu_`/`ghr_`, истечение кода 900 с.
- Все запросы с реальным GitHub App user access token: `401` после отзыва, `403` permission, `404` private, `304` authenticated, `x-ratelimit-limit=5000` и shared budget, `graphql` points, `search` 30/мин authenticated, `/user/installations` после установки, private/org coverage.
- Refresh rotation в реальном GitHub (8 часов/6 месяцев), revoke endpoint (не используется), поведение при отзыве авторизации в GitHub UI.
- Projects v2: org Projects с UAT (позитив) и personal Projects с UAT/GraphQL (негатив), Issue Fields Priority в реальном репозитории, review requests/reviewDecision, timeline события и `updated_at` при review.
- Три утверждённые категории уведомлений: `filter=mentioned`/timeline `mentioned`/`search mentions:` для упоминаний в body и (особенно) в комментариях/review; `filter=assigned`/timeline `assigned` для Issue и PR; `requested_reviewers.users`/timeline `review_requested` для direct user review requests и team review requests (`requested_teams`); дедупликация и лимит ≤1 системного уведомления на объект/10 минут (fake clock 9:59/10:00/10:01).
- Notifications API с App token (ожидается `403`/недоступность), private contributions, team review requests.
- OS keychain на Linux/macOS/Windows (отдельная задача #12), Tauri IPC, redaction и отсутствие секретов в артефактах.

## 11. Блокеры, открытые решения и статус задачи #6

### 11.1. Блокеры (мешают закрыть #6)

1. **Нет зарегистрированного тестового GitHub App и client ID.** Без него нельзя подтвердить Device Flow (включая `device_flow_disabled`, `authorization_pending`, `slow_down`) и выполнить live-матрицу. Требуется действие владельца репозитория/аккаунта: зарегистрировать App по чек-листу 2.1, включить Device Flow, выставить 4 read-only permissions, установить на тестовый аккаунт и тестовую организацию, сообщить публичный client ID (не секрет) и результат live-проверок. Это блокер AUTH по PRD 14.2 #1.
2. **Live-проверки permissions/coverage/lifecycle/источников уведомлений не выполнены** (раздел 10.4). Нужны тестовый пользователь, второй пользователь для назначений/ревью/упоминаний, тестовая организация с org Project v2, public/private репозитории, Issue Fields Priority, а также тестовые упоминания в Issue/PR body, комментариях и review. До этого строки со статусом `PENDING-LIVE` остаются предварительными; независимая QA-проверка матрицы и негативных сценариев (QA из #6) ещё впереди.
3. **Personal Projects v2 недоступны с GitHub App user token.** REST `/users/{username}/projectsV2*` официально не поддерживает UAT/IAT/fine-grained PAT; у GitHub Apps нет user/account permission `Projects`; GraphQL-доступ требует live-негативной проверки, но по документации не подтверждён. Это конфликтует с PRD-требованием секции «Личные проекты»; нужно зафиксировать fallback «Нет данных»/ограничение (показывать только org/team Projects). PAT в MVP не добавлять (Q-9).
4. **Private/internal contributions не гарантированы.** GraphQL требует `read:user` scope для private/internal contributions; GitHub Apps не используют scopes; live-проверка нужна для подтверждения публичного/частичного поведения и restricted counts. Fallback — публичные/«Нет данных»/частичные данные без синтеза.
5. **Уведомления (3 утверждённые категории):** Notifications API недоступен (classic PAT only) — окончательное ограничение; Q-4/Q-5 закрыты PRD 2026-12-30 (только упоминание, назначение исполнителем Issue/PR, запрос ревью текущему пользователю; лимит ≤1 системного уведомления на объект за 10 минут; остальные категории вне MVP). Остаётся подтвердить live источник и тестовые данные для каждой из трёх категорий: (а) назначение — endpoints/timeline `assigned` подтверждены DOC, но live payload/Issue+PR/self-assignment не проверены; (б) запрос ревью — direct user request подтверждён DOC, live не проверен; **team review requests (`requested_teams`) не подтверждены** без `Members`/членства в команде — нужен fallback «Нет данных»/ограничение; (в) **упоминания** — body-mentions подтверждены `filter=mentioned`/timeline `mentioned`/search `mentions:`, но упоминания в комментариях и review требуют live-проверки; если надёжный источник не подтвердится, категория не реализуется/не обещается, UI показывает «Нет данных» (PRD 5.9/AC-API-5). Эти пункты не блокируют AUTH, но блокируют финальную приёмку NOTIF.
6. **Безопасное хранилище и Tauri-интеграция** проверяются в #12 (и ADR #5): Linux Secret Service availability/locked, native features `keyring` (не mock), single-thread/blocking caveats, redaction, отсутствие секретов в конфиге/SQLite/логах/экспорте, поведение при недоступности. Нужны OS-тесты.
7. **Device Flow security-caveat:** GitHub best practices предупреждает о фишинге/имитации приложения через Device Flow (нет redirect URI). PRD выбрал Device Flow; нужно явно принять риск и митигации (показывать только `https://github.com/login/device`, не открывать произвольный `verification_uri`, предупреждать о проверке имени App, минимальные permissions, rate limits, отсутствие client secret/private key). Решение оставлено на владельца/архитектуру, но не блокирует начало реализации после регистрации App.
8. **Domain mapping «архивных проектов»:** PRD AC-TASKS-5 требует скрывать архивные проекты, но в документированной схеме Projects v2 нет отдельного project-поля `archived` (есть `state: open/closed`, item `archived_at`/`isArchived`, GraphQL `closed`). Нужно согласовать mapping в #17/#19 и проверить live; не блокирует AUTH.

### 11.2. Что можно начинать после регистрации App

- Реализацию Device Flow экрана и polling-контроллера по контрактам `C-AUTH-01..03` (mock-тесты можно писать уже сейчас).
- Rust-модуль secure storage по разделу 7.4 (с mock-store в unit-тестах; native — в интеграционных).
- API-клиент с ETag/304, пагинацией, rate-limit/Retry-After, типизированными ошибками и mock-контрактами C-*; REST-first для профиля/репозиториев/Issues/PR/org Projects v2; GraphQL только для contributions (и, при подтверждении, reviewDecision/GraphQL Projects).
- Onboarding с шагом установки App и проверкой `/user/installations`; UI-ограничения/«Нет данных» для personal Projects v2, Notifications feed, private contributions, team review requests и неподтверждённых источников упоминаний.
- QA-план и тест-кейсы (#26) по контрактам C-* и live-матрице L-*.

### 11.3. Статус

Задача #6 **не закрывается** этим отчётом: добавлен комментарий с ссылкой на документ, commit SHA и списком блокеров; задача остаётся в работе до выполнения live-проверок с тестовым GitHub App и независимой QA-проверки матрицы/негативных сценариев.

## Appendix A. GraphQL: примеры запросов и контракт

Все GraphQL-запросы — только `query`, без мутаций. Заголовки: `Authorization: Bearer <user access token>`, `Content-Type: application/json`, `User-Agent`; endpoint `POST https://api.github.com/graphql` (S43). Версионирование REST через `X-GitHub-Api-Version` к GraphQL не документировано; не полагаться на него. GraphQL не поддерживает документированные conditional requests/ETag/304; ошибки/частичные данные могут приходить с HTTP 200; недостаток permissions документирован как `401` (S3) — live-проверить.

### A.1. Contribution calendar (E4; `C-ACT-02`)

```graphql
query ContributionCalendar($from: DateTime!, $to: DateTime!) {
  viewer {
    login
    contributionsCollection(from: $from, to: $to) {
      contributionCalendar {
        totalContributions
        weeks {
          contributionDays {
            date
            contributionCount
            contributionLevel
          }
        }
      }
      contributionYears
      hasAnyRestrictedContributions
      earliestRestrictedContributionDate
      latestRestrictedContributionDate
    }
  }
  rateLimit {
    limit
    remaining
    used
    resetAt
    cost
  }
}
```

- Параметры: `$from`/`$to` — ISO-8601 DateTime, по одному календарному году/периоду; для предыдущих лет использовать `contributionYears` и отдельные запросы (не один огромный запрос).
- Ожидаемо: публичные contributions; private/internal — только при `read:user` scope (у GitHub App UAT нет) → `PENDING-LIVE`, ожидаемо partial/without private details; restricted flags не синтезировать.
- Контракт: 200 `data`; partial `data`+`errors`; `401` недостаточно прав/токен; `403` secondary limit; `502/504` timeout; кешировать по TTL; не polling каждую минуту; учитывать cost/node limits (S42).

### A.2. Review decision (опционально для P3/C-PR-02; `PENDING-LIVE`)

```graphql
query PullRequestReviewState($owner: String!, $repo: String!, $number: Int!) {
  repository(owner: $owner, name: $repo) {
    pullRequest(number: $number) {
      number
      state
      isDraft
      merged
      mergedAt
      closedAt
      reviewDecision
      author { login }
      assignees(first: 10) { nodes { login } }
      reviewRequests(first: 20) {
        nodes {
          requestedReviewer {
            __typename
            ... on User { login }
            ... on Team { slug }
          }
        }
      }
      reviews(first: 50) {
        nodes {
          id
          state
          submittedAt
          author { login }
        }
      }
    }
  }
  rateLimit { remaining resetAt cost }
}
```

- Использовать только после live-подтверждения, что GraphQL `reviewDecision`/`reviewRequests`/`reviews` работают с GitHub App user token и `Pull requests: read`; иначе оставаться на REST reviews/timeline (C-PR-02). `reviewDecision`/review-состояния нужны для UI Tasks (FR-TASKS-9: «требует внимания» только при подтверждённом Review requested текущему пользователю или Changes requested для PR пользователя), а не как отдельная категория уведомлений (она вне MVP).
- Team review request (`... on Team`) не разрешать в членство пользователя без `Members` permission; для категории «Запрос ревью» подтверждать только direct user review requests, team-часть не обещать/«Нет данных».

### A.3. Personal Projects v2 (J5/J6; `PENDING-LIVE`, ожидается недоступность)

```graphql
query ViewerPersonalProjects {
  viewer {
    projectsV2(first: 20) {
      nodes { id number title }
    }
  }
}
```

- Не использовать в production-пути до live-негативной проверки; ожидаемый результат — `401`/ошибка доступа/пустой список; UI не должен показывать personal-проекты как поддерживаемые.

## Appendix B. Быстрый чек-лист перед реализацией AUTH (#13)

- [ ] Создан тестовый GitHub App; включён `Enable Device Flow`; `Expire user authorization tokens` включён; webhook выключен.
- [ ] Permissions: Repository `Metadata: read`, `Issues: read`, `Pull requests: read`; Organization `Projects: read`; ничего write; Account permissions отсутствуют.
- [ ] App установлен на тестовый пользовательский аккаунт и тестовую организацию с нужными репозиториями; пользователь авторизован через Device Flow.
- [ ] В коде/сборке нет client secret/private key; хранится только публичный client ID; `Callback URL` не требуется.
- [ ] Access/refresh tokens хранятся только в OS keychain; mock-store не попадает в release; redaction/zeroize проверены.
- [ ] Реализованы: polling `interval`/`slow_down`/`expires_in`, refresh single-flight/rotation, `401` → re-auth, явный Disconnect, отсутствие запросов после выхода.
- [ ] Учтены: personal Projects v2 недоступны, Notifications API недоступен, private contributions partial/«Нет данных», team review requests ограничены; уведомления MVP — только 3 утверждённые категории (упоминание, назначение исполнителем Issue/PR, запрос ревью пользователю), лимит ≤1 системного уведомления на объект/10 минут, дедуп; недоступное/неподтверждённое → «Нет данных»; UI не обещает недоступное.
- [ ] Mock-контракты C-* покрыты unit/интеграционными тестами; live-проверки L-* выполнены и приложены; QA независимо проверил матрицу и негативные сценарии.
