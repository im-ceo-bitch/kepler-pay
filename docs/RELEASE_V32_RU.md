# 0.32.0 — T03: лабораторный Rust HTTP API

Статус: кандидат к сборке. Не замена `/v3`, не публичный сервер и не коммерческий процессинг. Python остаётся единственным действующим сервером. Swift SDK не изменён. Реальные деньги отключены.

## Контур

Новый отдельный бинарник `spyderpay-lab` использует Axum, CardLab и RuntimeStore (PostgreSQL schema v2). HTTP поддерживает только loopback, `synthetic-only`, три отдельных локальных bearer-токена для Alice, Bob и виртуального продавца. Область доступа определяется сервером, а не входящим JSON. Нельзя использовать эти токены как реальные пользовательские сессии. Не открывать этот порт в интернет, не проксировать и не встраивать токены в распространяемый iOS-билд. OTP доступен только доверенному оператору через CLI, не через HTTP. Нет OIDC/MFA, TLS, отзывов токенов или реального issuer API в этом контуре.

Каждая изменяющая команда выполняется в транзакции с актуальным независимым Anchor. Успешный ответ публикуется после commit. Неуспешный OTP сохраняет число попыток; иные доменные ошибки откатываются. Неизвестный commit, нарушение целостности или устаревший Anchor переводят процесс в остановленное состояние. Автоматический повтор неизвестного списания запрещён. Оператор обязан сохранить последний `LAB_ANCHOR` во внешнем доверенном хранилище; при его потере остановиться и провести сверку. Логи не содержат ключей, токенов или тел запросов. Снимки содержат синтетические секреты, хранить только в защищённой тестовой среде. Лимит 1000 поколений состояния — лабораторный, не промышленный.

## Запуск после успешной Rust CI

Из `infrastructure/rust` с проверенным Cargo.lock:

1. Подготовить новую отдельную БД `spyderpay_rust_runtime` с ролью `spyder_rust_runtime`, SQL `ci/runtime_lab.sql`. Не использовать действующую финансовую базу.
2. Настроить `SPYDERPAY_RUST_LAB_MODE=synthetic-only`, `SPYDERPAY_RUST_RUNTIME_DSN`, `SPYDERPAY_LAB_KEY` (32 случайных байта, 64 строчных hex-символа). Не сохранять секреты в Git. Для запуска HTTP нужны три различные случайные 32-байтные величины `SPYDERPAY_LAB_ALICE_TOKEN`, `SPYDERPAY_LAB_BOB_TOKEN`, `SPYDERPAY_LAB_MERCHANT_TOKEN`, отличные от ключа снимков. `SPYDERPAY_LAB_BIND=127.0.0.1:8082`.
3. Однократно `cargo run --locked -p spyderpay-api --bin spyderpay-lab -- initialize`. Инициализация существующей базы отклоняется. Сохранить полученный generation/digest независимо от БД, установить `SPYDERPAY_LAB_GENERATION` и `SPYDERPAY_LAB_DIGEST`.
4. `cargo run --locked -p spyderpay-api --bin spyderpay-lab -- serve`. После каждой успешной записи сохранять новый Anchor. Для получения тестового OTP оператор обновляет Anchor в отдельной локальной оболочке и вызывает `cargo run --locked -p spyderpay-api --bin spyderpay-lab -- issuer-code <challenge-id>`; не записывать вывод в общий журнал. Не вызывать initialize для восстановления.
5. При неизвестном результате остановиться; не выбирать Anchor из той же БД и не повторять денежную команду автоматически.

## Протокол HTTP

`POST /lab/v1/query` и `POST /lab/v1/command`. Заголовки `Authorization: Bearer <fixture token>` и `Content-Type: application/json`. Тело до 16 КиБ, только известные поля. Успех: `{"data": ..., "sandbox":true,"real_money":false,"currency":"UZS","ledger":"rust_virtual_bank"}`. Ошибка: `{"error":"...","sandbox":true,"real_money":false}`. Суммы — целые тестовые UZS (не тийины); временные метки — Unix seconds UTC. Состояния и значения enum в PascalCase. ID берутся из ответа, а не генерируются интерфейсом. request_id — уникальный ключ намерения, сохранять для повторной проверки. Не все команды идемпотентны (например, создание торговой точки), не повторять их автоматически.

### Query actions

| action | Дополнительные поля |
|---|---|
| cards, activity, catalog, service_accounts, saved_services, mandates | нет |
| balance | card |
| challenge, operation, invoice, payment_link, receipt, service, offer, mandate, mandate_history | id |
| report | desk |

### Command actions

| action | Дополнительные поля |
|---|---|
| link | request_id, fixture (`virtual-card-alice` или `virtual-card-bob`) |
| confirm | challenge, code |
| cancel_challenge | challenge |
| primary, revoke | card |
| prepare_transfer | request_id, source, target, amount |
| prepare_payment | request_id, source, invoice, merchant, amount |
| authenticate | request_id, operation |
| execute | operation, challenge |
| cancel_operation | operation |
| create_invoice | request_id, amount, ttl |
| cancel_invoice | invoice |
| refund | invoice, request_id, amount |
| service_invoice | id, request_id, amount |
| save_service | id, saved (bool) |
| provision_service | owner, category |
| bill_service | id, request_id, amount |
| offer | request_id, amount, cadence, service (null или id) |
| prepare_mandate | request_id, terms (card, offer, merchant, amount, cadence, first, ends, max_runs) |
| mandate_auth | request_id, id |
| approve_mandate | id, challenge |
| pause_mandate, resume_mandate, cancel_mandate | id |
| business_profile, create_store | name |
| create_desk | store, name |
| enable_desk | desk, enabled (bool) |

Cadence: Daily, Weekly, Monthly. Category: Mobile, Internet, Electricity, Gas, Water, Government, Education. Продавец в лаборатории только `virtual-merchant`.

## Swift SDK compatibility matrix

Существующий `WalletAPI.swift` использует `/v3/sandbox/...` и собственные DTO, единицы и состояния. Не менять baseURL на Rust lab в приложении без отдельного совместимого адаптера. Ниже функциональное соответствие, а не равенство wire-протоколов.

| Swift SDK | Rust lab actions | Пробел |
|---|---|---|
| bankCards, beginBankCardLink, confirmBankCard, revokeBankCard | cards, link, confirm, revoke | DTO, авторизация, маршрут |
| prepareSandboxP2P, executeSandboxP2P, sandboxP2PStatus | prepare_transfer, authenticate, confirm, execute, operation | DTO, маршрут, единицы |
| prepareSandboxFunding, confirmSandboxFunding | нет | требуется банковский funding workflow |
| previewSandboxInvoice, prepareSandboxCheckout, sandboxPaymentReceipt | invoice, prepare_payment, receipt | DTO, маршрут |
| sandboxMandates, prepareSandboxMandate, approveSandboxMandate, sandboxMandateHistory | mandates, prepare_mandate, mandate_auth, approve_mandate, mandate_history | DTO, маршрут, постоянный worker |
| sandboxServiceCatalog, sandboxServiceAccounts, sandboxServiceInvoice | catalog, service_accounts, service_invoice | DTO, маршрут, реальные провайдеры |
| merchant-sdk | профиль, торговые точки, кассы, отчёты | авторизация внешних партнёров, заказы и webhook API не открыты |

## Приёмка

Rust не компилировался в локальном окружении: отсутствуют Cargo/rustc и PostgreSQL. Запустить штатный Rust CI (bootstrap lock только при необходимости, затем locked CI). Добавлены тесты строгого JSON, изоляции, обработки HTTP boundary и диспетчеризации платежа. Отдельный тест `lab_http_pg` требует свежей изолированной БД, не запускать после R06 на той же базе. Существующий CI не запускает его автоматически: `cargo test --locked -p spyderpay-api --test lab_http_pg -- --ignored --exact local_http_boundary_and_persistence`. До успешной сборки, PostgreSQL E2E, проверки HTTP и полной `/v3`-паритетности переключение запрещено.
