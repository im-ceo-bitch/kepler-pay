# Bilateral sandbox v1 (предложение для сертификации)

Только sandbox. Все запросы/ответы: UTF-8 JSON с отсортированными ключами, без пробелов, ASCII escape для Unicode, без NaN/Infinity, точное совпадение с Python `sandbox_rail.canonical`. Общие поля `provider` (sandbox-*), `request_id` (32 hex), response повторяет оба. Content-Type application/json, успешный ответ HTTP 200. Максимальный body запроса 16 KiB, ответа 256 KiB. Подпись `X-Rail-Signature` — HMAC-SHA256 hex по canonical JSON array `['spyderpay-bank-sandbox-v1', channel, timestamp, sha256(raw_body).hexdigest()]`; `X-Rail-Timestamp` десятичное Unix seconds, ±120 с. Каналы `request:submit`, `request:lookup`, `request:statement`, `response:submit`, `response:lookup`, `response:statement`, `callback`. Четыре независимых ключа (request, response, statement, callback); mTLS дополнительно. Провайдер проверяет request_id/replay, сохраняет reference + instruction_digest до ответа, при повторе того же reference сравнивает все неизменные параметры. Ни один тестовый ключ не поставляется.

| Path | Дополнительные поля запроса | Дополнительные поля ответа |
|---|---|---|
| `/sandbox/v1/instructions` | reference, instruction_digest, direction, amount, currency, beneficiary_ref | reference, state (`accepted`/`unknown`) |
| `/sandbox/v1/status` | reference | reference, state |
| `/sandbox/v1/statements` | cursor (null или opaque reference) | previous_cursor, batch (null или объект) |

`accepted` не означает settled. Любая неоднозначность — unknown, query existing reference. `batch` содержит batch_ref, opening, closing, credits, debits, rows (1–25), digest (из `clearing.validate_batch`), cursor. Cursor следующий, не равен предыдущему. Пустая страница: batch=null. Ряд и callback: event_ref, provider_ref, direction (`deposit`/`withdrawal`), amount (целое UZS), beneficiary_ref, status (`settled`/`failed`). Callback дополнительно содержит provider; не содержит request_id. Отдельные event_ref для каналов. Replay callback дедуплицируется существующим PostgreSQL evidence flow при ingestion. Противоречивые события — ручное расследование; не выдавать новый reference для того же поручения.

Курсор и statement digest не доказывают непрерывность всех выписок: требуется отдельная сверка opening/closing и сравнение с независимой банковской выпиской через `partner_reconciliation.reconcile`.
