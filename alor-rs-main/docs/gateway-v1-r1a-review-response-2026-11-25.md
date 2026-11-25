# Gateway V1 R1a: Ответ На Повторный Review

Дата: 25.11.2026. Base: `36f6de0335ccd764194d5388d536d4749bafc07c`.
Scope: только R1a-01/02, их regressions и подготовка release qualification.
Точный новый SHA, результаты и hashes находятся в review/release manifest.
Никакого автоматического допуска source, worker attachment или live execution.

## R1a-01: Граница ACK Timeout

`alor-gateway/src/ws_hub.rs::read_until_guid`.

В opt-in V1 deadline ограничивает ожидание следующего кадра/producer tick, но
не отменяет разбор и FIFO send уже полученного кадра. После завершения send
проверяется тот же абсолютный deadline: непрерывный поток не продлевает ACK
budget. Original receipt сохраняется; sequence equality не ослабляется.
Fence отправляет тот же owner; отдельный publisher/timer не добавлен.

Закрытый consumer завершает send с явной ошибкой, не оставляет вечного ожидания.
Открытый, но не читающий consumer создает backpressure; ACK timer не должен
выдавать потерю такого кадра за обычный retry. Consumer failure не считается
валидной последовательностью; последующее восстановление требует recovery.

Legacy Trading и standalone MD-only сохраняют прежний внешний timeout.
CWS и broker execution не изменены.

Парные regression probes в `ws_hub/tests/market_data_only/r1a.rs`:

- Bars ACK активен, FIFO capacity=1 заполнен, raw принят во время account ACK wait, send удержан дольше ACK budget; исходный кадр доставлен до возврата timeout.
- Аналогичный pre-ACK history/bars retry; следующий subscription epoch сохраняет непрерывную sequence в том же connection generation.
- Проверяются исходный receipt, next sequence, generation/epoch и fence.
- Закрытый consumer дает ограниченный по времени failure.

На исходном R1 два backpressure/timeout probes падают. На R1a они должны пройти;
точные команды, counts и необработанные test logs входят в evidence пакета.

## R1a-02: Обычный Gap Не Удерживает День

`gateway_v1.rs::CoveragePolicy`, `router/candidate.rs::{flush,event,emit}`,
`router/publication.rs::confirmed_recovery`.

Введен отдельный source-only `ordinary_gap_recovery_seconds`: default 300,
reviewed диапазон 1..300. Deadline считается от конца отсутствующего интервала:
`missing_begin + 600 + budget`. Reconnect/restart не перезапускает этот срок.
Это НЕ model freshness, НЕ разрешение retrospective advance и НЕ terminal
lateness 90s. Торговые окна, модельные параметры и terminal budgets неизменны.

После истечения bounded recovery следующие фактически полученные closed bars
выпускаются с `collection_quality=diagnostic_gap`, `missing_labels` и
`irreversible_missing_labels`. Уже известный irreversible gap не блокирует
дальнейший дневной сбор. Потерянные свечи не синтезируются и не вставляются
за watermark. Поздний repair идет только в audit, без переписывания payload
или evidence принятых строк и без превращения affected session в clean.

При reconnect неопубликованные observations сохраняются в пределах текущего
процесса вместе с оригинальным receipt/epoch. Старый epoch не доказывает forward
terminal. При process restart irreversible gaps восстанавливаются из фактического
canonical head evidence; узкая переподписка не может их молча забыть.

Неподтвержденный RAM-buffer не объявлен durable raw store. Если процесс погиб
до canonical append, broker recovery имеет новый честный receipt; при отсутствии
истории остается gap/UNKNOWN, а не выдуманная исходная availability. Полная
проверка model-selected context остается отдельным adapter gate B7.

Regressions в `router/candidate/tests/r1a.rs` покрывают 07:20 gap, repair до
budget, последующие intraday бары, immutable prefix и audit позднего repair,
reconnect без повторной выдачи нужного observation, restart с узким from_ts,
diagnostic collection до EOD и отсутствие ложного TIMELY.

На исходном R1 четыре probes показывают удержание/потерю контекста. Положительный
repair и closed-consumer scenarios проходят уже на R1. Все восемь парных probes
на новом SHA должны быть зелеными. Отдельный policy-test проверяет default,
границы 1..300 и запрет неявного расширения бюджета.

## Qualification И Остаточные Gates

R0 B1-B4 regressions, общий gateway/WS suite, legacy off/absent, fake CWS,
selected owned Redis, fmt/clippy и workspace прогоняются отдельно. Пересекающиеся
suites не суммируются. Negative R1 и positive R1a используют РАЗНЫЕ Cargo target
directories: общий target между worktrees не является надежным source evidence.

Linux/amd64 Docker на Mac ARM64 остается emulated check. Native qualification
допущена владельцем только в отдельной build-папке VPS, не как установка
gateway. Нужны clean source SHA, native toolchain/architecture, ресурсная
изоляция, test results, release binary hash и protected baseline до/после.
Неуспешное SSH соединение не является выполненным native preflight.

Manifest должен отдельно указывать фактически заполненные source/artifact hashes,
native qualification и еще не выполненные target calendar/ACL/AOF/credential
gates. Нельзя заменять эти gates локальным PASS или пустым command stream.

Действующие live, старые shadow, standalone sources, математические модели,
K/TP/SL/qty/cost и `BarEvent` не изменены. Read-only adapter разрабатывается
отдельной линией по [принятому design](gateway-v1-shadow-adapter-design-2026-11-25.md),
без подключения к источнику или запуска моделей из этого patch.

См. [native release protocol](gateway-v1-r1a-native-release-2026-11-25.md) и
[canary checklist](gateway-v1-r1-canary-checklist-2026-11-25.md).
