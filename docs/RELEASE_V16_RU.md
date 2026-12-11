# Spider Pay Foundation 03/10 — Card Management 0.16.0

Накопительный релиз 0.13–0.16. PostgreSQL schema 9 и финансовое ядро не меняются. Существующий NFC/P-256 Spider Card — отдельный протокол; новый `BankCards` не является EMV-картой и не выдаёт платёжное разрешение. Реальные деньги заблокированы.

## 1. Тестовый карточный контур

- Фиксированные синтетические ссылки `virtual-card-alice` (UZCARD •••• 0001), `virtual-card-bob` (HUMO •••• 0002) соответствуют каталогу Virtual Bank v0.15. Последние цифры — условные, не PAN. Назначение фикстур владельцу делает только доверенный локальный оператор; клиент не может заявить себе чужую карту. Одна фикстура — один владелец/tenant на экземпляр базы. Две карты всего на экземпляр; можно назначить обе одному владельцу или разным владельцам.
- Отдельная SQLite БД с транзакционной сериализацией, фиксированной привязкой к секрету, приватными правами файла. Ключ не входит в ZIP. Случайный непрозрачный sandbox-token выдаётся только после успешного OTP, сохраняется на сервере, наружу не передаётся; при отзыве удаляется из активной записи. Это не банковский токен, не криптографическое стирание страниц БД/резервных копий. PAN, CVV, PIN, номер телефона не принимаются.
- OTP — шестизначный HMAC-код, уникальный для challenge и сессии; TTL 180 с, пять попыток, не более пяти новых challenge в минуту на владельца. Не хранится открытым текстом, нет HTTP endpoint выдачи кода. Код доступен только доверенному оператору через локальный CLI. Нет реального SMS.
- Повтор с тем же request_id возвращает исходное состояние, изменённые параметры или сессия отклоняются. Повторное подтверждение не создаёт второй токен. Неверный код расходует попытку в транзакции; истечение/отмена/блокировка терминальны. При отзыве карты ожидающая проверка отменяется; первая активная карта автоматически основная, при удалении основной выбирается оставшаяся. Для повторной привязки требуется новый OTP и выдаётся новый ID.
- `authenticate` моделирует challenge 3DS с конкретным card_id, суммой (целые тестовые UZS) и UUID операции. Это НЕ EMV 3DS SDK, ACS, DS, frictionless routing, CAVV/ECI или банковская авторизация. Результат `verified` исторический, не действующее разрешение на списание; `payment_authority:false` всегда. Нет debit, credit или финансовых проводок, токен пока не участвует в банковском dispatch. Блок 04 должен реализовать проверяемую привязку к движению денег, отдельное согласие и банковский контракт. Ни одно приложение не должно интерпретировать verified как paid.

## 2. API (выключен по умолчанию)

Все операции под `/v3/cards/bank`. Только OIDC customer, проверка текущего membership/session в PostgreSQL; свежая MFA для link/confirm/authenticate/primary/revoke. Общий HTTP boundary v3 проверяет JSON, токены, rate limit и не выводит тело запроса в логи. `GET` без тела; `POST` JSON. Сервисные роли запрещены. Не менять существующий `/v3/cards`.

| Метод | Путь относительно префикса | JSON |
|---|---|---|
| GET | (корень) | — |
| POST | /link | fixture, request_id |
| GET | /challenges/{id} | — |
| POST | /challenges/{id}/confirm | code (6 цифр строкой) |
| POST | /challenges/{id}/cancel | {} |
| POST | /{card_id}/authenticate | request_id, operation_ref, amount |
| POST | /{card_id}/primary | {} |
| POST | /{card_id}/revoke | {} |

UUID lowercase. Состояния challenge: pending/verified/locked/expired/cancelled, поля attempts_remaining, expires_at (Unix seconds), purpose, method, fixture (link), operation_ref/amount (authenticate), sandbox, payment_authority. Восстановление после потерянного POST: тот же request_id и те же параметры/сессия либо status с уже известным challenge_id. Не считать HTTP 200 подтверждением; читать state. При неверном коде pending означает оставшиеся попытки, locked — исчерпаны. Данные directory содержат `cards` и `available` без токенов. После подтверждения перечитать directory.

## 3. Запуск

Локальная лаборатория без регистрации, PostgreSQL или сети:

```sh
python -m tools.bank_card_lab demo
python -m pytest -q tests/test_bank_cards_v16.py
```

Для частного staging с уже настроенным PostgreSQL/IdP: доверенный оператор задаёт `SPYDERPAY_CARD_SANDBOX=yes`, `SPYDERPAY_CARD_SANDBOX_DB` (абсолютный путь к отдельному приватному SQLite-файлу, защищённый каталог), `SPYDERPAY_CARD_SANDBOX_KEY_HEX` (случайный секрет минимум 32 байта, secret manager). Переменные передаются API и локальному инструменту. В hardened runtime включение запрещено. Не включать на публичном сервере, не использовать production-профили и реальные карты. Один экземпляр sandbox, единая локальная БД, без сетевой файловой системы. Не размещать ключ/БД в Git. Перед запуском оператор назначает тестовые фикстуры существующим customer owner ID из IdP membership:

```sh
python -m tools.bank_card_lab provision virtual-card-alice tenant-demo alice
python -m tools.bank_card_lab provision virtual-card-bob tenant-demo bob
python -m tools.bank_card_lab issuer-code <challenge_uuid>
```

Последняя команда показывает OTP только в приватном терминале оператора, не в CI, логах или публичном интерфейсе. Для native SDK (`integrations/wallet-ios`) добавлены типы/валидация и методы 8 маршрутов; дизайн, страницы и основной Wallet repo не изменены. В этой версии CLI и API используют один локальный файл; для масштабирования нужно отдельное проектирование долговечности, аудита, бэкапов, хранения секретов и миграции в промышленную инфраструктуру. Backup PostgreSQL не включает карточную SQLite БД; её нельзя считать финансовым журналом. Не копировать в реальные среды.

## 4. Проверки и внешние блокеры

651 локальный Python-тест (25 новых), 4 security contract, 7 JS SDK, 11 Swift Package (Linux), включая 2 новых. Demo проверяет две привязки, смену основной, challenge и отзыв. HTTP тест использует подмену PostgreSQL/membership и MFA, настоящий OIDC/PG E2E и Xcode/iPhone не проверены. PostgreSQL, psycopg, Bandit отсутствуют локально. GitHub Actions должен пройти до применения архива. Payme внешний sandbox остаётся непроверенным по причинам v0.15. Банковская токенизация, настоящий OTP/SMS и EMV 3DS требуют внешнего провайдера; нет PCI DSS или EMVCo сертификации. PCI SSC запрещает хранить CVV после авторизации (https://www.pcisecuritystandards.org/faqs/1319/); EMVCo описывает прямой challenge клиента с ACS (https://www.emvco.com/dynamic/emv-3-d-secure-whitepaper-v2/challenge-flow/technical-features/). 

Установка: загрузить только `spyderpay-core-update-v016.zip` в корень kepler-pay. Bootstrap и workflows без изменений.
