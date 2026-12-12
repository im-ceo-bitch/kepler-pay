# 0.46.0 — Complete Financial API (частичная интеграция)

Кандидат для **локального синтетического Sandbox**, не релиз платёжной системы. Продолжение 0.45.0. GitHub Actions не изменён.

## 25 новых HTTP-операций

- GET `/v3/cards/bank`, `/v3/cards/bank/challenges/{cid}`; POST отмена challenge.
- GET `/v3/sandbox/movement/activity`, `/v3/sandbox/movement/cards/{cid}/balance`, `/v3/sandbox/movement/p2p/{op}`; POST подготовка P2P и отмена.
- GET `/v3/sandbox/payments/invoices/{iid}/preview`, `/v3/sandbox/payments/checkout/{op}`, `/v3/sandbox/payments/checkout/{op}/receipt`; POST подготовка checkout и отмена.
- GET `/v3/sandbox/autopay/offers/{oid}`, `/v3/sandbox/autopay/mandates`, `/v3/sandbox/autopay/mandates/{mid}`, `/v3/sandbox/autopay/mandates/{mid}/history`; POST подготовка mandate, пауза, отмена.
- GET `/v3/sandbox/services/catalog`, `/v3/sandbox/services/accounts`, `/v3/sandbox/services/accounts/{aid}`; POST сохранение шаблона и создание предложения на оплату задолженности.

Каждая из операций требует действующей синтетической сессии. Сессионная блокировка удерживается до завершения операции метаданных. Идентификаторы запросов используются существующими модулями для защиты от повтора. Схема PostgreSQL не меняется; используются таблицы Native Core. Маршруты подготовки создают только заявки/предложения, не проводки. Действующие переводы `/native/v1/transfers` по-прежнему требуют отдельного proof. Маршруты подтверждения и исполнения P2P/checkout, approval/resume autopay, привязка карт, merchant/partner, реальный OIDC MFA и другие несовместимые маршруты остаются закрытыми. Действующий Python API и SDK не изменены.

Исправлено применение проверок владельца услуги и задолженности в объединённом NativeRuntime (ранее только NativeBusiness). Preview услуги теперь проверяет её владельца. Списки и отмена платёжных заявок разделяют разовые и регулярные операции. Mandates и некоторые статусы привязаны к исходной сессии; восстановление из новой сессии ещё не перенесено.

## Приёмка

Инвентаризация 30 из 120 совпадающих HTTP-метод/путь (25 новых); это **не** эквивалентность авторизации, форматов, финансовой логики и исполнения. Изменены только версии трёх локальных пакетов Cargo.lock, внешние зависимости прежние. Расширен уже обязательный `native_runtime_http_and_shared_ledger` на подготовку, повтор, чужие идентификаторы, отмену, отклонение исполнения и проверку неизменных балансов. Python fixture независимо сверяет журнал, отменённые заявки и отсутствие новых списаний. Rust и PostgreSQL тесты необходимо запустить в CI; локальная Python-регрессия не заменяет эти проверки. Не переключать runtime, не удалять Python. Реальные деньги запрещены.
