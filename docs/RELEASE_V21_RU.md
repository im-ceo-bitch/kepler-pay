# Spider Pay 0.21.0 — блок 08/10, Business & Partners

Накопительное обновление 0.20.0. Схема PostgreSQL 9 сохранена. Новая SQLite бизнес-схема и триггеры событий создаются при открытии VirtualBank; существующие счета/балансы сохраняются. REAL_MONEY_ENABLED=False. Старый PostgreSQL B2B `/v3/partner/orders/*` сохранён; новый контур относится только к виртуальному банку. Все суммы в целых UZS.

## Контур бизнеса

Существующий предварительно зарегистрированный OIDC merchant создаёт профиль с синтетическим названием, торговые точки (до 50) и кассы (до 50 на точку). Это не юридическая регистрация предпринимателя/KYC. Создание точки и кассы идемпотентно по UUID; изменённые условия с тем же UUID отклоняются. Владелец явно разрешает конкретному сервисному subject доступ к конкретной кассе. Сервисные ключи выдаёт оператор по существующему v3 контракту, не клиент. Grant разрешает выставление счетов и чтение всех заказов/событий этой кассы; используйте отдельную кассу для каждого партнёра. Отзыв grant прекращает дальнейший доступ, отключение кассы блокирует создание новых заказов, но не аннулирует уже выданные счета; отмена таких счетов — существующий merchant API. Отзыв и отключение доступны при закрытом gate, с MFA. Нет автоматического списания или возврата со стороны партнёра.

Счёт, привязка к заказу и первое событие создаются атомарно. Заказ уникален в пределах кассы, повтор с той же суммой и TTL возвращает тот же счёт, изменённые условия отклоняются. До 30 новых заказов на кассу в минуту. Платёж подтверждает покупатель по существующему OTP/MFA и gate; продавец выполняет возвраты существующим API. Денежный реестр не дублируется.

## API

Префикс `/v3/sandbox/business` (OIDC merchant, membership; для изменений MFA, gate кроме отзывов):

| Метод | Путь | Тело |
|---|---|---|
| POST | /profile | name |
| GET | /directory | — |
| POST | /stores | request_id, name |
| POST | /stores/{id}/desks | request_id, name |
| POST | /desks/{id}/enable | active |
| POST | /desks/{id}/grant | subject, active |
| POST | /orders/create | desk_id, order_id, amount, ttl_minutes |
| POST | /orders/status | desk_id, order_id |
| GET | /desks/{id}/report | — |
| POST | /events | desk_id, after, limit |

Префикс `/v3/partner/sandbox/business` (HMAC v3, service role merchant_partner, grant): POST `/orders/create`, `/orders/status`, `/events` с теми же телами. Клиентский ключ не разрешает debit/refund, выдачу или изменение grant. Отчёт кассы содержит orders, paid_count (включая полностью возвращённые), gross, refunded, net, settlement=virtual_only. Это оборот по счетам кассы, не банковская выплата, не остаток всей организации; не включает иные каналы/регулярные списания.

## Checkout и события

Ответ заказа содержит относительный `checkout_path` с криптографически случайным 256-битным токеном. GET этого точного пути в опциональном Sandbox позволяет без OIDC открыть минимальную HTML-страницу, только название точки, сумму, статус и ссылку spiderpay://sandbox/invoice/... до истечения TTL. Не является браузерной формой ввода карты, не авторизует списание; существующий мобильный flow должен открыть счёт и выполнить OTP. Не выдавайте токен за авторизацию. Не записывайте ссылку в логи/аналитику. Никаких внешних скриптов, callback URL или редиректов. No-store, CSP, DENY, no-referrer. Этот маршрут предназначен для приватной тестовой сети, не открывать на публичном ingress. Приложение с deep-link обработчиком и полноценный Checkout UI остаются на фазу UI.

События `invoice.created`, `invoice.paid`, `invoice.cancelled`, `invoice.expired`, `invoice.refund` сохраняются в той же SQLite транзакции, что и изменение счета/возврат. Частичный возврат даёт state=paid, полный state=refunded. Expiry обновляется лениво при чтении/операциях. Партнёр читает страницу до 20 событий по курсору after, хранит next_cursor после обработки. seq глобальный монотонный номер, пропуски допустимы (видны только события разрешённой кассы). Для private sandbox это допустимый технический cursor; отдельные последовательности для tenant и политика хранения потребуются перед production. Ответ подписан HMAC-SHA256 текущим сервисным ключом, домен `spiderpay-business-event-v1`, канонический массив (desk_id, seq, order_id, invoice_id, kind, state, amount, refunded_total, created, UZS, true, false). Подпись не заменяет TLS и не является независимым банковским доказательством. Node SDK проверяет подписи/сумму/контекст и предоставляет `createBusinessOrder`, `businessOrderStatus`, `businessEvents`; `business-events.mjs` позволяет передать проверенные события в обработчик с сохранением курсора. Обработчик обязан транзакционно сохранять курсор и дедуплицировать (desk_id,seq). Автоматическая исходящая HTTP webhook-доставка, отдельный worker/ack/retry, внешний settlement и юридический onboarding не реализованы; старый PostgreSQL outbox не изменён.

## Запуск и проверка

`SPYDERPAY_BUSINESS_SANDBOX=yes` только в приватном стенде с ранее включённым payment/movement/card sandbox. По умолчанию выключен, запрещён hardened; реальные операции не включаются. API работает на loopback, нужен отдельный контролируемый ingress и edge rate limiting. В новом HTTP-тесте реальная проверка HMAC и middleware, nonce и PostgreSQL gate подменены. `python -m tools.business_lab` — локальная оплата 250 000 UZS, частичный возврат 50 000 UZS, net 200 000 UZS, сумма всех виртуальных балансов 15 млн UZS. `python -m pytest -q tests --ignore=tests/postgres`; `node --test integrations/merchant-sdk/*.test.mjs`; `python -m unittest discover -s scripts/security_gate -v`. Внешний Payme, PostgreSQL E2E, Bandit, реальный OIDC, сетевой mTLS и Xcode/iPhone требуют отдельной приёмки. Никаких партнёрских ключей Uzum Bank не требуется. UI/дизайн не изменены, кроме минимальной технической HTML страницы.
