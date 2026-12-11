# 0.37.0 — Native Core 02: Financial Ledger & Storage (кандидат)

Прямой перенос части `spyderpay_core/postgres/store.py` в `infrastructure/rust/crates/storage/src/native_ledger.rs`. Используются реальные миграции схемы `sp_*` v9, а не ещё одна модель балансов или snapshot. Существующий Python API, Swift SDK и предыдущие лабораторные контуры сохранены.

Перенесено: `create_account`, owner-scoped `account` (тестовые клиенты), `freeze`, `sandbox_credit`, `transfer`, `reconcile`; общий внутренний posting kernel для двух видов движений. Используются одинаковые actor/idem_key, канонический JSON SHA-256 для плоских запросов, deterministic UUID clearing account, порядок блокировок, проверка traffic gate, лимиты, sealed journals, аудиторские события и outbox. Списание, проводки, idempotency, audit и outbox находятся в одной PostgreSQL-транзакции; неопределённый commit требует повторной проверки только с исходным ключом и payload. Ошибки SQL не раскрываются клиенту.

## Границы

Только loopback `spyderpay_rust_native_ledger` с выделенной ролью и guard, синтетический tenant и доверенные in-process операторы. Никакой HTTP-маршрут не вызывает NativeLedger. OIDC, MFA, compliance, fee movements, invoice/refund, общая миграция существующих данных и переключение runtime ещё не выполнены. Проверка UUID строже Python (каноническая форма); типы ошибок внутренние, не v3 HTTP. `account` ограничен фиксированными customer principals; не является полной заменой ops/merchant read API. Схема не меняется в рабочей базе. Не запускать оба движка для обработки реальных запросов. Реальные деньги запрещены.

## Приёмка

Обновить `.github/workflows/spyderpay-rust.yml` из `infrastructure/rust/ci/rust-foundation.yml.example`. Для отсутствующего lockfile — явный bootstrap, затем зафиксировать полученный Cargo.lock и повторить locked CI. Если lockfile уже есть от предыдущей версии, обновить его через Cargo и зафиксировать. Пятый обязательный PG тест: Python seed -> Rust повторяет Python transfer, исполняет конкурентные одинаковые переводы, проверяет недостаток средств, scope и freeze, создаёт счёт/пополняет/замораживает -> Python повторяет Rust-команды и сверяет число записей, балансы и журнал. Все проверки в новой disposable базе, мигрированной обычными Python v9 миграциями. Успех всего workflow (включая последний Python verify), а не только отчёт build_gate, обязателен. Rust и PostgreSQL не исполнены в текущей среде. До прохождения этого CI и закрытия оставшихся операций блок не принят.
