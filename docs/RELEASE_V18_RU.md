# Spider Pay Foundation 05/10 — Payment Engine 0.18.0

Накопительное обновление 0.13–0.18. PostgreSQL schema 9, существующие wallet invoices, wallet QR/POS, ledger, возвраты и approval не изменены. Новый карточный Checkout — отдельный локальный виртуальный реестр; он не зачисляет средства на PostgreSQL-счёт merchant, не подтверждает партнёрский заказ v0.13 и не является настоящим эквайрингом. UI, публичный веб Checkout и фискализация не включены.

## Контракт виртуальной оплаты

Продавец с OIDC-ролью merchant создаёт счёт (уникальный request_id, целые UZS, TTL 1–60 мин). Покупатель из того же tenant открывает preview по UUID или по содержимому тестовой ссылки `spiderpay://sandbox/invoice/<uuid>` (это данные для QR, не зарегистрированная universal link и не готовый сканер). Клиент проверяет продавца и сумму и сохраняет request_id перед prepare. Сервер выдаёт неизменяемый checkout UUID, срок не более пяти минут и фиксированную сумму. Клиент запускает прежний `/v3/cards/bank/{card_id}/authenticate` с `operation_ref` = checkout UUID и `amount` = total. После симулированного OTP execute требует MFA, действующую membership, открытый stop gate, живую карту, ту же сессию, проверенный непросроченный challenge с точными реквизитами. Списание с fixture и зачисление на виртуальный счёт продавца атомарны в одном SQLite transaction. Только один checkout может оплатить счёт. Повтор с тем же challenge возвращает исходное состояние; при потерянном ответе сначала GET checkout, не создавать новый счёт. Продавец может отменить pending invoice, клиент — pending checkout. Чек доступен только плательщику после оплаты; сохраняет исходную сумму и текущую сумму возвратов, `fiscal=false`. Продавец может сделать несколько возвратов до полной суммы оригинальной операции, на исходную fixture даже после отзыва привязки (назначение fixture неизменно). Каждый возврат имеет собственный request_id, повтор с другой суммой запрещён. Возврат требует MFA и открытого stop gate; после полного возврата invoice=refunded, checkout=paid (историческое состояние операции).

Тестовая комиссия карточной оплаты 0%, максимальная сумма 1 млн UZS, скользящий лимит оплат 2 млн UZS на fixture за 24 часа, пять checkout prepare в минуту. Это отдельный лимит карточного Checkout, не общий лимит P2P/funding/кошелька. Коммерческие тарифы не утверждены. Виртуальные merchant balance нельзя выводить через PG payout. Сумма всех fixture, резерва, комиссий P2P и virtual merchant balances остаётся 15 млн UZS. Независимый replay проверяет каждую историю оплаты/возврата и остатки, включая совместные P2P/funding. Это тестовая сверка, а не защищённый промышленный бухгалтерский журнал.

## HTTP API

Все пути ниже под `/v3/sandbox/payments`, только при `SPYDERPAY_PAYMENT_SANDBOX=yes` с card/movement sandbox; hardened runtime запрещён. Текущие OIDC/PG membership обязательны; реальные PAN/CVV не принимаются. Строгие JSON-модели. Для create/cancel_invoice и денежных действий требуется MFA. Возвраты и исполнение проверяют stop gate.

| Метод | Путь | Тело | Роль |
|---|---|---|---|
| POST | /invoices | request_id, amount, ttl | merchant |
| GET | /invoices/{id} | — | merchant |
| POST | /invoices/{id}/cancel | {} | merchant |
| GET | /invoices/{id}/preview | — | customer |
| POST | /checkout | request_id, invoice_id, card_id, expected_merchant, expected_amount | customer |
| GET | /checkout/{id} | — | customer |
| POST | /checkout/{id}/execute | challenge_id | customer |
| POST | /checkout/{id}/cancel | {} | customer |
| GET | /checkout/{id}/receipt | — | customer |
| POST | /invoices/{id}/refund | request_id, amount | merchant |
| GET | /merchant/balance | — | merchant |

Swift SDK: шесть клиентских методов (preview, prepare, status, execute, cancel, receipt), строгая проверка идентичности операции, виртуального реестра и нефискального чека. Существующие JavaScript merchant SDK и PG partner API не изменялись. Отдельный merchant SDK для виртуального Checkout пока не добавлен.

## Приёмка

`python -m tools.payment_lab` — реальная локальная симуляция оплаты 150000 и возвратов 50000+100000 UZS. `python -m pytest -q tests/test_payments_v18.py` — concurrency, idempotency, OTP, roles, invoice expiry, refund, tamper detection и HTTP boundary с подставной membership/gate. PG/OIDC live не проверены. `swift test` в integrations/wallet-ios проверяет контракт на Linux, не iOS UI. Для миграции SQLite существующие балансы сохраняются, новые таблицы создаются при открытии VirtualBank. После новых оплат downgrade до v0.17 не поддерживается. Прежние условия приватного односерверного тестового окружения и совместных резервных копий сохраняются; SQLite full replay рассчитан только на небольшой объём fixture. Внешняя Payme sandbox, реальный OIDC/PostgreSQL, Bandit, production, iOS Xcode build, публичный Checkout и банковская сертификация остаются отдельными задачами. Никаких настоящих денег.

Установка: только `spyderpay-core-update-v018.zip` в корень kepler-pay. Permanent GitHub workflow и защищённый bootstrap не изменялись.
