# Gateway V1 R1: Ответ На Review R0

Дата: 25.11.2026. Статус: локальный кандидат для повторного review, НЕ deployment GO.
R0: `3cda579b42d01b138d52876cf22fc714c9a566af`.
Точный R1 commit и frozen-source проверки находятся в identity/verification пакета.

Ни live/старые shadow/VPS, ни модели, K/TP/SL/qty/cost, ни `BarEvent` не изменены.
Полный gateway и action-scoped execution сохранены. Изменения включаются только
через opt-in terminal path. Отдельный read-only adapter пока описан, не подключен.

## Воспроизведение R0

В отдельном checkout точного R0 добавлен только модуль `r0_review_repro` к
`router/candidate/tests.rs`. Все четыре проверки дали ожидаемый exit 101:

| Finding | Минимальный R0 repro | Наблюдение |
| --- | --- | --- |
| B1 | Нет обязательных 23:20/23:30 после reconnect; есть terminal 23:40, очередь пуста | R0 выпускает terminal несмотря на отсутствие recovery coverage |
| B2 | `WsRx` обработан, pre-cutoff raw update удержан до timer | R0 замораживает прежнюю цену до получения уже принятого producer-ом обновления |
| B3 | Resubscribe 23:42, recovery snapshot 23:40 | Возрастной cutoff помечает history как Live |
| B4 | Каноническая строка записана, confirmation позднее deadline, затем restart | Восстанавливается head, но исчезает известный late outcome |

R0 repro source/patch и результаты входят в новый пакет. Это намеренно красный
review-repro, не неустраненные падения R1 и не источник для deployment.

## B1: FIXED, Declared Coverage

`gateway_v1.rs::CoveragePolicy`, `Coverage::evidence`,
`router/candidate.rs::{recovery,flush,tick}`.

Добавлены отдельные факты ACK/epoch, обязательного диапазона и опустошения
publication queue. Обязательные slots задаются reviewed окнами с исключениями
по датам и сверяются с terminal calendar. Перерывы/необязательные бары нельзя
автоматически считать пропусками. Готовность MD не зависит от account/CWS.

Required range не сужается до текущего дня: учитывается заявленный recovery
prefix, включая предыдущую сессию. Защитный предел проверки 32 дня не дает
ложного PASS: усечение явно отражается в evidence/health и запрещает complete.
Это ресурсный предел collector, не изменение model freshness/lookback.

До deadline восстанавливаемый текущий gap удерживает публикацию будущих slots,
сохраняя наблюдения. После необратимого продвижения отсутствующий старый label
идет в audit, а не вставляется назад. Неполнота остается явной; доступные данные
могут собираться диагностически без ложного terminal proof. Повторная history
существующих canonical rows проверяется readback и не считается новым gap.

R1 regressions: missing/recovered same-day prefix, previous-session gap,
legal break, incomplete collection after deadline, existing-prefix reconnect.
Полная проверка model-selected context до worker attachment остается B7.

## B2: FIXED, Producer Fence

`ws_hub.rs::send_raw_event`, `gateway_v1/producer.rs::{frame,fence}`,
`router/candidate.rs::event` и `supervisor.rs`.

V1 передает raw+original receipt одним событием. Fence выпускается тем же WS
task после завершения отправки всех предшествующих принятых кадров. Через
supervisor/router он идет в том же FIFO; router проверяет through-sequence.
Отдельный supervisor timer с `is_empty()` больше не является доказательством.
Producer-fence работает также при ожидании account ACK в том же WS task;
неподтвержденная account-подписка не блокирует уже подтвержденный MD путь.
Bootstrap/recovery публикация ожидает ACK действующей bars subscription.

Тест искусственно блокирует raw send в заполненном канале и проверяет raw перед
fence. Второй тест отклоняет fence, пропускающий receipt, затем применяет update
до валидного cutoff. При backlog поздняя фактическая confirmation не становится
TIMELY. Это as-observed ordering, не обещание exchange-final OHLCV.

## B3: FIXED, Epoch And Provenance

`gateway_v1/producer.rs`, `ws_hub.rs::{subscribe_all,send_and_ack,read_until_guid}`,
`router/candidate.rs::event`.

Каждая bars subscription/retry получает отдельные epoch и GUID при сохранении
connection generation. Новый epoch сбрасывает ACK; stale ACK не подтверждает
новую подписку. Начальный/recovery текущий интервал не становится Live по
эвристике последних двадцати минут. Неоднозначные observations не разрешают
prospective advance. Receipt/epoch/GUID/provenance сохранены в versioned envelope.

ACK и реальное наблюдение нового формирующегося интервала подтверждают forward
путь. Позднее уточнение уже наблюдавшегося forward-интервала не теряет lineage,
но ранее не наблюдавшийся закрытый interval не объявляется своевременным Live.
Scheduled fallback и greater-timestamp используют текущие epoch/recovery facts.

Сохранены pre-ACK observations, remote Close/EOF recovery и account routing.
R1 regressions: same-connection epoch, old/rejected ACK, recent history,
forming/closed provenance, reconnect history, account/CWS composed test.
При выключенном V1 прежняя классификация и standalone MD-only остаются прежними.

## B4: FIXED, Durable Outcomes

`gateway_v1/outcome.rs`, `router/publication.rs`,
`transport_redis/confirmed/outcomes.rs`, `supervisor.rs::check_terminal_deadline`.

Отдельный append-only stream `<bars>.terminal_outcomes` и dedupe index
`<bars>.terminal_seen` хранят versioned facts по source/instrument/date/label.
Факт связывает ID/hash payload+evidence, receipt/cutoff, coverage/epoch, deadline,
observed confirmation и TIMELY/LATE/MISSING/UNKNOWN. До append сохраняется UNKNOWN
attempt; expected hash не выдается за observed canonical row.

После ACK фиксируется фактически наблюденное confirmation time, с проверкой
wall/monotonic divergence. Restart не выводит время из ID/head/readback. Crash
между append и достаточным durable outcome остается UNKNOWN. Поздняя queued
публикация/confirmation сохраняется, но не делает день чистым и сама по себе не
убивает collection. HistoryGap-only terminal не доказывает timely forward EOD.

Факты неизменяемы, материализованный health выбирает нужную дату; прошлые ошибки
сохраняются отдельно и не подавляют диагностику следующей сессии. Более поздний
readback не стирает прежнюю известную confirmation. Проверяется binding к
canonical row и integrity ledger/index. ACK/readback по-прежнему НЕ равен fsync.

R1 regressions: timely/late/missing/unknown, late confirmation, lost ACK после
реального append, restart, HistoryGap-only row, смена даты, отсутствие дублей;
owned Redis проверяет persistence в рамках работающего сервера и binding.
Host-loss/AOF durability и native restart preflight не заявлены как выполненные.

## Остальные Замечания

| ID | Статус | Исправление / остаточный gate |
| --- | --- | --- |
| B5 | FIXED | Конфликтующий pending observation сохраняется в audit; frozen quote не заменяется. Regression проверяет изменение до canonical append |
| B6 | FIXED локально | Startup и append проверяют stream/index cardinality, hashes, dedupe; loss/corruption дают явный integrity failure. Lua не считается rollback-транзакцией; безопасные index-loss fault injections на owned Redis |
| B7 | DEFERRED до attachment | Source head не объявлен полной prefix/state parity. Adapter обязан проверить actual selected range, order/hash/receipt и context; в R1 не добавляется общий history store |
| B8 | FIXED code + target gate | Kernel writer lock на весь процесс, защищенный absolute path и Redis pin пути. Второй процесс и другой путь проверяются локально; target UID/permissions/replica/entrypoint проверяются до canary |
| B9 | DEFERRED soak gate | Audit budget 2048 сохранен; terminal facts budget 4096, health summary ограничен 32 датами. Не расширять автоматически и не удалять evidence ради PASS; измерять headroom |
| B10 | DEFERRED target gate | Full account/WS/OAuth traffic сохранен, не объявлен бесплатным по ресурсам или credential concurrency. Native/target resource и credential preflight обязательны |

Complete owned ACL-test исполняет настоящие pin/Lua/canonical/audit/outcome
операции и event/ack writes, разрешает command consumption, но отклоняет direct
и Lua command XADD и command SET. Это не заменяет проверку ACL после provisioning
или Redis/host restart на целевой машине.

## Verification И Следующее Решение

Навигация по R1 (пути относительно `alor-rs-main/`):

| Finding | Code / regression anchor |
| --- | --- |
| B1 | `alor-gateway/src/gateway_v1.rs:267`; `alor-gateway/src/router/candidate.rs:100`; `router/candidate/tests.rs::b1_*` |
| B2 | `alor-gateway/src/gateway_v1/producer.rs:121`; `alor-gateway/src/ws_hub/tests/market_data_only.rs:10`; account-wait test там же:127 |
| B3 | `alor-gateway/src/gateway_v1/producer.rs:80`; closed/unseen regression `alor-gateway/src/ws_hub/tests/market_data_only.rs:165` |
| B4 | `alor-gateway/src/router/publication.rs:268`; `alor-gateway/src/router/publication.rs:325`; `alor-gateway/src/transport_redis/confirmed/outcomes.rs:44` |
| B5/B6 | `alor-gateway/src/router/publication.rs:197`; `alor-gateway/src/transport_redis/confirmed.rs:41` |
| B8 | `alor-gateway/src/gateway_v1/writer_lock.rs:15`; runner requires and pins the kernel lock path |

Точные frozen-source команды, toolchain/platform, passed/failed/ignored и SHA
даны в verification пакета. R0 expected failures не суммируются с green R1 tests;
workspace/lib/focused suites также не суммируются как независимые проверки.
Linux/amd64 Docker на ARM64 host — emulation, НЕ native target qualification.

Нужен отдельный reviewer verdict R1, затем native release/target preflight и
согласование USDRUBF source-only canary. Никаких broker mutation probes,
автозапуска canary, worker attachment или live promotion этот ответ не разрешает.

Связанные документы: [canary checklist](gateway-v1-r1-canary-checklist-2026-11-25.md),
[release manifest template](gateway-v1-r1-release-manifest.template.json),
[adapter design](gateway-v1-shadow-adapter-design-2026-11-25.md).
