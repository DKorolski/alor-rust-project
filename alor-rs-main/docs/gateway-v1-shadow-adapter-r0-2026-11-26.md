# Gateway V1: Read-Only Shadow Adapter R0

Дата: 26 ноября 2026. Отдельная ветка от принятого gateway `8352caf`.

Статус: **input reader реализован; deployment и model admission не выполнены**.
Это не утверждение, что остановленные shadow уже возобновились на V1.
Не менять действующие live, старые shadow, работающий RI pair или gateway
ради установки нового reader. Исходный gateway-бинарник не пересобирался.

Продолжение R1: локальный парный numerical worker теперь реализован отдельно,
см. `gateway-v1-shadow-pair-r1-2026-11-26.md`. Проверки и числа ниже относятся
именно к этапу R0; они не подменяют результаты R1 или VPS model admission.

## Реализованный Слой

```text
full Gateway V1 / isolated Redis
  -> GET identities + XRANGE canonical/audit/outcomes + latest health
  -> source WAL / fsynced HEAD
  -> accepted-input journal / actual receipt + durable timestamp
  -> read-only numerical handoff candidates (not model admission)
```

Бинарник `gateway_v1_shadow_reader` не содержит запуска Runtime/Strategy,
модельного worker, broker login, command publisher или order producer.
Он читает единственный reviewed publisher/instrument. Для IMOEXF требуется
свой V1 source: USDRUBF gateway не является источником IMOEXF.

Основные файлы: `strategy-runtime/src/gateway_v1_shadow/` и
`strategy-runtime/src/bin/gateway_v1_shadow_reader.rs`.
Единственное изменение старого context core: существующий guarded `bootstrap`
доступен внутри crate для same-input теста. Алгоритм, сериализация, safeguards
и поведение прежних callers не менялись. Gateway, live configs, RI formula,
K/TP/SL/qty, frozen reaction engines и execution path не менялись.

## Контракт Данных

- Схема 1 `Envelope<BarEvent>`, interval-BEGIN label и ID `label_ms-0`.
  Ключи R0 используют reviewed layout `<publisher>.bars` и `.health`.
- Строгие wire types для `gateway_v1_r1`; unknown contract/fields отвергаются.
  Gateway `c` и runtime `close` отображаются явно. Native policy, canonical
  и terminal-fact hashes проверяются против исходных gateway types в dev-тесте.
  Зависимость от gateway добавлена только для dev-теста, не для reader binary.
- Проверяются publisher, instrument, artifact/policy/coverage pins, original
  subscription epoch/generation/GUID, provenance и receipt/recovery clocks.
  Redis ID и поздний readback не используются как время получения данных.
- Полный retained accepted prefix сверяется на каждом atomic read. Изменение
  старого payload, вставка позади принятого cursor или потеря resume cursor
  дают локальный sticky HOLD. Естественное удаление старого префикса retention
  допустимо только перед сохранённым cursor; accepted WAL остаётся сохранён.
- Audit и terminal ledger/index сверяются, accepted bars не переписываются.
  Revision сама по себе не блокирует источник. Model driver обязан проверить
  выбранные anchor labels и явно указанные потребляемые поля, а не только OHLC
  дня. `context_revision_conflicts` возвращает затронутые labels; mask битов:
  `o=1, h=2, l=4, c=8, v=16`.
- TIMELY проверяется по фактическому canonical hash и source confirmation.
  Поздний durable ingest reader не становится своевременным из-за TIMELY source.
  История/recovery не становятся prospective входом.

Source WAL фиксируется перед accepted-input журналом. Receipt и durable время
второго журнала сэмплируются существующим fsync-протоколом. После restart
существующий receipt сохраняется. Если source HEAD уже durable, а accepted
input ещё отсутствует, он получает текущие clocks; backdating запрещён.
Torn/unknown/checksum-invalid tail не обрезается автоматически.

## Восстановление И Качество Дня

Обычные network/socket errors дают `transport_unavailable` PAUSE и retry.
WS disconnect, не подтверждённые подписки, stale health или incomplete MD
recovery тоже дают PAUSE, а не FAILED generation. После восстановления нужна
повторная проверка retained prefix и pins; restart reader начинается с PAUSE.

Integrity/ACL/schema/prefix/ledger ошибки дают sticky HOLD только reader.
Source collection и live не останавливаются. Ошибка содержит безопасный reason
class и SHA, не raw Redis URL, token или market payload.

Данные продолжают сохраняться при missing/late ordinary bars. Качество дня
рассчитывается отдельно: missing slots, terminal fact/status и actual input
freshness. Неполный D1 не препятствует квалификации полного D2. Нет подмены
пропущенных баров и фиктивного EOD fill. `CompleteInputCandidate` означает
только качество входов, не clean numerical session и не разрешение модели.

Модельный handoff остаётся консервативным: только forward/complete, actual
receipt/commit внутри reviewed budgets, regular weekdays и разрешённая дата.
Модельные freshness budgets не расширяются относительно утверждённой пары;
в reader plan переносятся фактические значения её spec. 28-29 ноября должны
быть явно исключены; raw diagnostic collection может продолжаться 24/7.
Для отсутствующего terminal outcome возвращается отдельное состояние ожидания,
а не автоматически TIMELY. Сбор не ограничивается pre-open окном.

## Проверки

Из корня Rust workspace:

```sh
cargo test --offline -p strategy-runtime --lib gateway_v1_shadow
cargo test --offline -p strategy-runtime --lib gateway_v1_shadow::tests::owned_redis -- --ignored
cargo test --offline -p strategy-runtime --lib
cargo check --offline -p strategy-runtime --bin gateway_v1_shadow_reader
cargo clippy --offline -p strategy-runtime --all-targets -- -D warnings
cargo fmt --all -- --check
git diff --check
```

Owned Redis test поднимает только новый локальный Unix-socket Redis, никогда
не использует `REDIS_URL`, service Redis или broker. Проверяет реальное чтение
с exact-key ACL, запреты XADD/commands/EVAL/XTRIM/чужих ключей и socket loss.
Нужен `redis-server` в PATH либо `REDIS_SERVER_BINARY`.

Same-input state regression проходит полный synthetic 101-bar день через
реальный adapter/WAL/accepted-input projection, после 202 historical context
bars. Для IMOEXF combo и USD H3/W4, H4/W4, обеих context policies сравнивается
полное `NumericalSession.state()` на каждом баре; fixture содержит сделки,
а не только no-signal bars, и проверяет flat/pending к EOD. Это adapter
regression против неизменённого Rust facade, НЕ новый независимый research
parity report и НЕ фактическая полная сессия VPS.

Native Linux reader qualification, target ACL/resources и реальное source
EOD/overnight evidence остаются отдельными проверками. Наличие native
gateway acceptance нельзя выдавать за native acceptance reader.

### Локальный Результат R0

На Mac ARM64, 26 ноября: `gateway_v1_shadow -- --include-ignored` дал
24 passed / 0 failed / 0 ignored, включая отдельный owned Redis ACL/socket
test. Это одна совокупность тестов: отдельный повтор ACL не прибавляет ещё
один независимый тест к 24. Same-input проверка сравнила 606 полных model
states (6 конфигураций/arms по 101 бару), со сделками и EOD, не только OHLCV.
`cargo check`, локальная debug-сборка reader, `clippy --all-targets -D warnings`,
fmt и diff-check прошли. Три negative CLI smoke завершились до создания
generation/network: неправильные аргументы, неподготовленный template и
запрещённый broker credential в environment; synthetic secret не попал в вывод.

Это локальный engineering результат, не native Linux qualification,
не target ACL probe, не допуск модели и не новая source/model clean session.

## Следующие Этапы

1. Завершить реальные terminal/night проверки уже работающего USDRUBF V1.
   Это не требование ждать 20 сессий источника; разработку продолжать параллельно.
2. Выполнить scoped review и native Linux qualification reader. Зафиксировать
   artifact hash, test results и read-only capabilities в отдельном manifest.
3. Подготовить отдельного reader UID, каталог и credential. Проверить exact-key
   ACL на target, CPU/RAM/log/headroom и bounded state. Reader не должен иметь
   broker env, Docker socket, доступ к gateway credential или live Redis.
4. Согласовать новую attachment-конфигурацию. Если target manifest/ExecStartPre
   pin'ят ACL file hash, добавление reader user требует reviewed manifest/GO
   update: нельзя сломать последующий штатный restart gateway скрытым ACL edit.
5. С отдельным GO подключить сначала **source-only input reader** USDRUBF и
   сопоставить его persisted prefix с V1, не запуская численную модель.
6. Реализовать/квалифицировать V1 pair driver: frozen cutoff/context bootstrap,
   consumed-field audit policy, same accepted sequence в двух arms, durable
   model state/outbox, restart без повторных решений, gap/EOD/no-overnight и
   чистые счётчики только нового поколения. Старый `reaction_shadow_worker`
   сейчас нельзя переключить заменой Redis URL или подделкой source_proof.
7. Отдельный model admission USDRUBF; intraday первый день diagnostic.
   Старые журналы/FAILED markers и clean counts сохраняются, но не склеиваются
   с новым cohort. Запуск models не включён в полномочия reader.
8. Отдельно подготовить isolated IMOEXF V1 на принятом gateway-бинарнике:
   свой namespace/Redis/socket/lock/UID/config/health endpoint, MD source-only,
   target preflight и GO. Затем повторить reader/model gates для IMOEXF.
   Работающий RI shadow к этому path без отдельной необходимости не переводить.

Для обеих weekend-context веток отдельно сверить ДСВД-календарь. Weekday-only
source policy с `weekend_end=null` и пустым weekend coverage нельзя автоматически
объявлять достаточной для своевременного воскресного closing context.
Если frozen pair требует ДСВД anchors, source должен собирать и финализировать
их по reviewed календарю до следующего cutoff, хотя модель в выходные не
торгует. Смена policy hash требует нового source cohort; не переписывать pins
работающего canary. Тестовые даты 28-29 ноября исключаются в любом случае.

R0 специально не создаёт VPS unit, CG, Redis user, model grant, новые orders,
fake source manifests или миграцию существующих snapshots.

## Запуск После Отдельных Допусков

Пример plan находится в `configs/examples/gateway-v1-shadow-reader.json`.
Он намеренно невалиден до замены REVIEW_REQUIRED и выбора реального первого
существующего M10 label/нового поколения. Не копировать production credentials
в JSON/CLI/репозиторий. Единственный secret reader получает через отдельный
`GATEWAY_V1_SHADOW_REDIS_URL`; shared gateway environment не подключать.

```sh
gateway_v1_shadow_reader create /etc/owned-reader/plan.json /var/lib/owned-reader/new-generation
gateway_v1_shadow_reader resume /etc/owned-reader/plan.json /var/lib/owned-reader/existing-generation
```

`create` требует новый canonical absolute directory. `resume` не обходит HOLD.
Внешний service должен сохранять stop/HOLD semantics и не делать бесконечный
restart на integrity failure. Логи идут по изменению status либо раз в минуту;
каждый heartbeat Redis не создаёт новый WAL transaction. Границы журнала:
12000 accepted bars, 2048 audit facts, 4096 terminal facts; inherited transaction
WAL ограничен 20000 transactions / 256 MiB. Ротация до лимита планируется явно,
без удаления raw evidence или уже зафиксированных decisions.
