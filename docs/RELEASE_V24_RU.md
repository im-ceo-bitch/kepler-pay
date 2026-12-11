# 0.24.0 — Rust Migration R01 / Foundation

Накопительное обновление поверх 0.23.0. Существующие Python API, финансовые
операции, миграции и клиентские SDK остаются штатным эталоном. Rust пока
не обслуживает пользователей, не пишет в финансовый реестр и не выполняет
миграции. Реальные денежные операции запрещены. Интерфейс не меняется.

## Структура

- `infrastructure/rust/Cargo.toml` — workspace, 3 crates.
- `crates/domain` — целочисленная сумма в целых UZS, проверка границ, версии.
- `crates/storage` — SQLx PostgreSQL, пул из 2 соединений, отдельная read-only
  транзакция, проверка версии 9 и отсутствия standby. Ошибки без DSN.
- `crates/api` — Axum/Tokio, отдельный HTTP-процесс, только test и loopback.
- `ci/probe_role.sql` — минимальные права отдельного тестового логина,
  только SELECT таблицы версии; применяется вручную на одноразовой БД.
- `ci/rust-foundation.yml.example` — шаблон отдельного Rust CI. ZIP не может
  устанавливать workflow. Нужен один проверенный коммит в `.github/workflows/`.

## HTTP (не подключать к существующему gateway)

| Route | Response |
|---|---|
| GET /health/live | 200, `{"alive":true,"real_money":false,"api_version":3}` |
| GET /health/db | 200 только при доступной БД версии 9 без standby; иначе 503 |
| GET /health/ready | всегда 503, `rust_migration_incomplete` |
| /v3/* | 503, никаких платежей или обхода авторизации |
| Другие маршруты | 404 (или 400 для неверного пути) |

Readiness намеренно не эквивалентен штатному Python до R06. Не используйте
его для балансировки клиентского трафика. TLS не используется для локального
экспериментального соединения; внешнее подключение запрещено.

## Проверка на отдельной рабочей машине

1. Установить Rust stable и PostgreSQL 16, использовать одноразовую БД
   `spyderpay_test`, без реальных данных. Можно взять существующий
   `compose.test.yaml`, который привязывает PostgreSQL к 127.0.0.1:5436.
2. Выполнить Python-миграции как отдельный администратор:
   `SPYDERPAY_ENV=test SPYDERPAY_PG_DSN=... python -m tools.migrate_postgres`.
3. Администратором применить `infrastructure/rust/ci/probe_role.sql` в этой БД,
   задать пароль новому `spyder_rust_probe` через менеджер секретов / `\\password`
   в psql. Не давать ему других ролей или прав.
4. `export SPYDERPAY_RUST_MODE=test`, задать `SPYDERPAY_RUST_PG_DSN` в окружении
   (postgresql://spyder_rust_probe:...@127.0.0.1:5436/spyderpay_test,
   пароль URL-encoded; query-параметры не допускаются). Не коммитить секреты.
5. `make rust-check && make rust-test && make rust-pg && make rust-build`.
   Для запуска: `cargo run --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-api`.
   По умолчанию `127.0.0.1:8081`, только IP loopback. Проверить `curl` маршруты выше.
   Завершение Ctrl+C. Не добавлять в systemd штатного процессинга.
6. После первого успешного Cargo resolution проверить и закоммитить Cargo.lock,
   затем использовать `--locked` для воспроизводимых CI сборок. В данном ZIP
   lockfile не сгенерирован, поскольку Cargo недоступен в среде подготовки.

## Границы R01 и критерии R02

- R01 — написание каркаса и тестов, компиляция и PostgreSQL integration требуют
  отдельного запуска Cargo CI; не считать этап прошедшим Rust-приёмку до этого.
- OIDC, HMAC, nonce, idempotency, RBAC, worker и финансовые маршруты не перенесены.
- R02 — транзакционная реализация ledger, идемпотентность и двойная запись,
  banking gateway и Virtual Bank, сравнение результатов с Python. Начать только
  в изолированных тестовых БД; никаких двойных записей в один активный ledger.
- R06 — отдельная проверка паритета, аудита, миграций и контролируемое переключение.
