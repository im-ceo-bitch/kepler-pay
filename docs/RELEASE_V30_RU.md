# T01 — Rust Build Stabilization (0.30.0)

Статус: кандидат на сборку, не подтверждённая приёмка. Rust-сервер остаётся диагностическим, Python — единственный действующий платёжный runtime.

## Установка

1. Загрузить `spyderpay-core-update-v030.zip` в корень kepler-pay и дождаться успешного Permanent Secure ZIP Update.
2. Отдельно добавить файл `infrastructure/rust/ci/rust-foundation.yml.example` как `.github/workflows/spyderpay-rust.yml` (или использовать отдельно поставляемый YAML). Распаковщик намеренно не изменяет `.github`.
3. В Actions → SpyderPay Rust T01 acceptance → Run workflow выбрать `bootstrap_lock=true`, только если Cargo.lock отсутствует. Используется Rust 1.93.1 и три изолированных PostgreSQL-проверки.
4. Скачать артефакт `rust-t01-...`: если проверка прошла, добавить полученный `Cargo.lock` в `infrastructure/rust/Cargo.lock`. Не добавлять непроверенный lock и не публиковать базы или секреты.
5. Повторить workflow с `bootstrap_lock=false` (либо дождаться запуска по push lock-файла). Принимать T01 только по успешному locked CI с PostgreSQL.

Первичный bootstrap не даёт разрешения на переключение runtime. Любая ошибка останавливает приёмку, отчёт сохраняется в артефакте при наличии. При наличии Cargo.lock bootstrap откажется его менять. Обычные сборки используют `--locked`.

## Локально

`make rust-bootstrap-lock` — одноразовое получение lockfile и локальная сборка; `make rust-verify` — проверка с существующим lockfile; `make rust-acceptance` — проверка с тремя свежими локальными БД. Для PostgreSQL использовать только одноразовые CI-учётные данные и отдельные базы из `ci/*.sql`, не рабочую БД.

## Ограничения

В среде подготовки нет Cargo/rustc/PostgreSQL, внешний DNS недоступен. Cargo.lock не подделан и не включён: его должен разрешить Cargo. Rust check/test/release и PostgreSQL E2E не запущены. Нет автоматического деплоя, изменения финансовой логики или активации реальных денег. T02 и последующие этапы не заменяют приёмку T01.
