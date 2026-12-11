# Spider Pay Foundation — 01/10. Universal Banking Protocol (0.14.0)

Накопительный релиз поверх 0.13.0, включая все файлы предыдущей поставки. Схема БД 9, API v3 и существующие Swift/JS SDK сохранены. `REAL_MONEY_ENABLED=False`. Новый шлюз — внутренний Python-компонент для доверенного банковского worker, не новый публичный HTTP endpoint. Бизнес-логика, согласие, риск-контроль, проводки и финализация остаются в существующем ядре.

## Контракт и маршрутизация

`BankRail` — единый действующий контракт `submit`, `lookup`, `verify_callback`, `fetch_statement`, `statement_batch`. `RailInstruction` и `DispatchResult` сохраняют совместимость. Единица суммы — целые UZS; преобразование к тийинам или иной валюте будет отдельной задачей адаптера и требует тестов. Сейчас шлюз исполняет только `deposit` и `withdrawal`; идентификаторы `card_tokenization`, `card_transfer`, `merchant_payment`, `refund`, `recurring`, `biller_payment` зарезервированы, но отклоняются как неподдерживаемые. Это не заявление о готовности этих операций.

`Route` связывает tenant, уникальный `sandbox-*` provider ID, адаптер, набор поддерживаемых операций, приоритет (меньше — предпочтительнее), диапазон суммы и переключатель доступности. Один provider ID не может принадлежать нескольким tenant в одном шлюзе. Нельзя регистрировать один объект адаптера повторно. Маршрутизация детерминирована: сортировка `(priority, provider_id)`; явный provider ID проверяется без fallback. Валюта UZS, sandbox-only, без реальных PAN или PII. Route не создаёт сетевое подключение сама.

```python
from spyderpay_core.postgres.banking_gateway import BankingGateway, Route, Capability
from spyderpay_core.postgres.dispatch_worker import DispatchWorker
from spyderpay_core.postgres.dispatch import Dispatch

# rail — заранее provisioned SandboxRail или HttpSandboxRail.
# principals/processor — существующие доверенные service principals и PgProcessor.
gateway = BankingGateway([Route('tenant-alpha', rail.provider, rail)])
chosen = gateway.select(bank_ops, Capability.WITHDRAWAL, 20000)
# До create получить существующее согласие именно на chosen, сумму, счёт,
# направление и получателя. create_intent проверяет этот маршрут и вызывает
# Banking.create; согласие/комплаенс нельзя обойти.
# intent = gateway.create_intent(processor, bank_ops, account_id, 'withdrawal',
#                                chosen, 20000, beneficiary_ref, consent_ref, idem)
# Затем независимый bank_review авторизует intent.
worker = DispatchWorker(Dispatch(processor), bank_dispatch, gateway=gateway)
# worker.execute(intent['id'])  # только после разрешения durable claim
# worker.recover(intent['id'])  # только status lookup, не повторная отправка
```

## Инварианты

- Выбор маршрута до согласия; после записи intent используется только сохранённый provider ID. Нельзя менять провайдера при timeout, unknown или отключении маршрута. Claim выдаётся один раз, до вызова транспорта. `accepted` означает принятие запроса, не финальность и не зачисление. Неизвестный результат требует lookup и независимых доказательств.
- `enabled=False` прекращает выбор и новые dispatch, но сохраняет recovery, callback и statement для незавершённых операций. Не удалять route до окончания сверки. При отсутствии закреплённого маршрута — ручное рассмотрение, без отправки через альтернативный банк.
- `gateway.callback_ingress` и `gateway.statement_ingress` проверяют tenant и точную сервисную роль. Реальные процессы и ключи должны быть разделены; локальный симулятор не доказывает независимость банка. Зачисление требует существующего review/settlement, не действия gateway.
- Конфигурация доверенная и задаётся серверным кодом, не пользователем. Во всех процессах и рестартах operator обязан хранить одинаковую привязку provider ID к внешнему аккаунту, namespace, ключам и потоку выписок; нельзя переиспользовать ID для другого банка/аккаунта. Разные tenant должны иметь разные внешние namespace и хранилища; уникальность в памяти одного процесса не является глобальной проверкой конфигурации. Оpaque refs не должны содержать PAN или PII. Никакого авто-retry и автоматического failover после claim.
- Старая форма `DispatchWorker(..., rails={...})` оставлена для совместимости одноконтурных развертываний. Новые workers должны использовать `gateway=...`. Не передавать одновременно оба параметра. Существующий HTTP API принимает явный provider и остаётся прежним; проверка маршрута через gateway.create_intent доступна серверной оркестрации, а worker с gateway контролирует фактическую отправку. Автоматический загрузчик конфигурации, внешний публичный route API и рабочий daemon не добавлены в этом блоке.

## Проверки и границы

`tests/test_banking_gateway_v14.py` проверяет выбор, ограничения, tenant isolation, disabled route, ошибочные capabilities, неизвестный результат и отсутствие повторной отправки через локальные SQLite sandbox rails. `tests/postgres/test_postgres_core.py` дополнен сквозными сценариями с gateway и независимым ingestion, под существующий PostgreSQL CI. Прогон локально без PostgreSQL не заменяет этот CI. Внешний Payme API не вызывается. Следующий блок 02 — публичная sandbox интеграция и расширение виртуального банка; реальные партнёрские доступы не требуются для локального тестирования. UI и дизайн не менялись.

## Установка

В корень исходного `kepler-pay` загрузить только `spyderpay-core-update-v014.zip`. Версию 0.13.0 устанавливать отдельно не надо. Workflow и защищённые bootstrap scripts не изменены. После применения проверить GitHub Actions Verify/Apply, версию 0.14.0 и схему 9. Не использовать для реальных денег.
