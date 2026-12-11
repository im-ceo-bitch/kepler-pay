# 0.42.0 — Native Core 07/08: Universal API & System Runtime candidate

## Что изменено

В `spyderpay-api` добавлен opt-in режим `native-synthetic-only`, использующий одну отдельную PostgreSQL v9 базу `spyderpay_rust_native_runtime`. В ней объединены схемы Native Ledger, Bank, Payment, Business и Security. Исходные Python API и shadow/lab режимы не изменены. Реальные деньги и внешняя сеть запрещены.

HTTP (только localhost, синтетический Bearer-токен 64 hex):

| Метод | Путь | Назначение |
|---|---|---|
| GET | `/health/live` | Процесс жив |
| GET | `/health/ready` | Сверка ledger и проверка ключа/схемы; sandbox_ready отдельно от production ready |
| GET | `/health/migration` | Отрицательные флаги cutover, real money, v3 writes |
| GET | `/v3/accounts`, `/native/v1/accounts` | Список счетов своего владельца, JSON форма AccountDirectory Swift |
| GET | `/native/v1/cards` | Карточный каталог и доступные виртуальные карты |
| GET | `/native/v1/services` | Каталог услуг |
| GET | `/native/v1/service-accounts` | Лицевые счета |
| GET | `/native/v1/bank-activity` | Карточная история |
| POST | `/native/v1/transfers` | Тестовый перевод по счёту, JSON source,target,amount (целые UZS), Idempotency-Key |
| POST | `/native/v1/session/revoke` | Отзыв своей сессии, пустое тело |

Перевод проверяет сессию и KYC/AML в одной транзакции. **Это не контракт v3 и не карточный P2P**: нет MFA/approval, OIDC, комиссии карты или transfer resolution/cancel. Все v3 записи закрыты. Для чтения карточных и сервисных данных удерживается блокировка сессии; эти адаптеры нельзя применять к финансовым записям. Не включены HTTP-платежи, возвраты, merchant API и автоплатёжный worker, пока их проверки не перенесены в общий защищённый контур. Не подключать к мобильному приложению как замену v3.

## Приёмка

CI: `native_runtime_fixture.py seed` создаёт отдельную базу с синтетическими картами и ключом `[42;32]`, затем `native_runtime_http_and_shared_ledger` тестирует авторизацию, разделение пользователей, чтение, KYC, перевод, повтор после перезапуска router, отказ v3 записи и отзыв. Независимый `native_runtime_fixture.py verify` сверяет остатки и проводки через Python. Это тестовая инфраструктура, не производственная миграция. Самостоятельный запуск требует предварительно созданной тестовой БД и подготовленных KYC-записей оператором. Нет автоматической выдачи KYC или публичного issuer API.

Для локального теста после подготовки базы, задайте `SPYDERPAY_RUST_MODE=native-synthetic-only`, `SPYDERPAY_RUST_BIND=127.0.0.1:8082`, `SPYDERPAY_RUST_NATIVE_RUNTIME_DSN` (строго локальный DSN с ролью `spyder_rust_native_ledger`, база `spyderpay_rust_native_runtime`) и `SPYDERPAY_NATIVE_BANK_KEY` (hex ключ тестового контура). `cargo run -p spyderpay-api -- issue-session alice` выдаёт одноразово отображаемый токен со сроком 1 час. `cargo run -p spyderpay-api` запускает runtime. Не публиковать токен, не проксировать порт наружу. Тестовый fixture содержит общеизвестный ключ только для CI. При CommitUnknown/Corrupt HTTP runtime блокируется до ручной сверки; этот stop-флаг живёт в памяти процесса, а не на независимом durable control plane. Повторять неопределённый перевод только с тем же ключом и данными после проверки. Не считать перезапуск доказательством разрешения неопределённой операции.

До cutover обязательны Cargo.lock/locked build, PostgreSQL CI, полная совместимость API/авторизации, независимый аудит и миграция данных. Отсутствие Rust toolchain не позволяет подтвердить компиляцию локально. Python остаётся единственным принятым runtime. SQL и тесты не являются доказательством реальной банковской интеграции.
