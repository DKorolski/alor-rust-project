# OI: Изолированное Доверие TLS

Scope: только feature-gated `oi_shadow_capture` и collect-only launcher.
Стратегии, gateway HTTP/WS, model source, Redis, NTP и broker paths не меняются.
Это восстановление доступности источника, не изменение модели или PIT contract.

MOEX [официально сообщила о переходе сервисов на НУЦ](https://www.moex.com/n103530?nt=107).
[Инструкция для интеграций](https://www.moex.com/kak-sohranit-dostup-k-servisam-birzhi)
направляет за корневым сертификатом на [Госуслуги](https://www.gosuslugi.ru/crt).
Нельзя отключать TLS verification или брать trust anchor из недоверенной
peer-chain, письма, стороннего зеркала. Self-signed корень в переданной сервером
цепочке сам по себе не является основанием ему доверять.

## Контракт Конфигурации

Старые configs без `tls` сохраняют прежнее поведение с built-in roots.
Дополнительный root включается явно только для fixed ISS client:

```json
{
  "tls": {
    "additional_root_ca": {
      "path": "/etc/oi-capture/trust/reviewed-root.crt",
      "sha256": "<reviewed SHA-256 of the exact PEM file bytes>"
    }
  }
}
```

Это fragment config, не полный launcher manifest. Путь абсолютный/canonical,
без symlinks, файл regular и не group/world writable, не более16 KiB.
Допускается ровно один PEM certificate, проверяется X509 parsing.
SHA-256 берётся из отдельно проверенного release artifact, не из файла
непосредственно перед проверкой как способ автоматического доверия.

Файл для эксплуатации root-owned/read-only. Его CA=true, назначение,
issuer, срок действия и происхождение проверяются при review; валидный PEM
с совпавшим hash не доказывает легитимность произвольно выбранного CA.

В частности, fingerprint DER у Russian Trusted Root CA:
`D2:6D:2D:02:31:B7:C3:9F:92:CC:73:85:12:BA:54:10:35:19:E4:40:5D:68:B5:BD:70:3E:97:88:CA:8E:CF:31`.
Это НЕ SHA-256 PEM-файла для поля `sha256`; конвертация/переводы строк меняют
file hash. Официальный download следует выбирать со страницы Госуслуг,
получать по уже проверенному HTTPS и сверять независимо от peer-chain.
CA update требует новых pins/release manifest, не происходит на старте.

Дополнительный CA не устанавливается через `update-ca-certificates` и не
попадает в глобальные environment trust overrides. Reqwest проверяет цепочку,
hostname и срок серверного сертификата как обычно. Endpoint остаётся строго
`https://iss.moex.com/.../IMOEXF.json`, GET-only, без redirects/proxy/auth/cookies.
Смена ОС trust не является заменой client config: client использует Rustls.

Launcher проверяет CA pin до native/HTTP, требует одинаковый TLS policy во
всех датированных configs и probe. Release manifest продолжает закреплять
binary, calendar, configs и bounded20-date horizon. Смысл Plan/model/calendar
и сроки06:45..06:55/clock uncertainty/durable commit не меняются.

## Диагностика И Совместимость

Rustls error выделяется как `failure=tls`, включая вложение в `io::Error`.
В attempts/probe сохраняется ограниченный `failure_detail` без URL и
управляющих символов; DNS/connect остаются network с доступной cause chain.
`additional_root_ca_sha256` описывает настроенный дополнительный root,
не утверждает, что именно этот anchor был выбран peer chain builder.

Report и краткий stdout launcher содержат transport failure. Нельзя считать
service green по наличию процесса: capture `okay=false`/exit1 остаётся отказом.
Новые optional поля attempts совместимы с ранее записанными records; старые
байты, hashes, квалификации и query budget не переписываются.

Тестовые CA из `strategy-runtime/fixtures/oi_tls` синтетические, не для
эксплуатации; signing key отсутствует. Нельзя путать их с reviewed root.

## Проверка И Rollout

Проверено24 ноября: Linux workspace887 passed/29 ignored; Python203 passed/
24 skipped; focused OI59 Rust и14 Python tests, clippy feature-on/off PASS.
На изолированном VPS collector probe под существующим nonroot sandbox
получил HTTP200 и прошёл clock/schema/HTTP Date, оставаясь non-PIT.
Контрольный тот же бинарник без дополнительного root сообщил tls/UnknownIssuer.
Protected processes, bytes production store, OS CA bundle и timer не изменились.
Изменены только OI release и его run/probe units. Следующий плановый collect
25 ноября06:45 МСК требует отдельного подтверждения фактического PIT success;
сегодняшний source_unavailable не заменён поздним положительным результатом.

1. Сохранить старый release/unit, store hash inventory и protected process IDs.
2. Собрать scoped Linux artifact и прогнать Rust/Python tests, fmt/clippy.
3. Подготовить новый immutable release с CA/config/binary pins, сохранив
исходные calendar/model/store/report roots и даты расписания.
4. Проверить non-PIT probe под существующим UID/systemd sandbox, не collect.
Успех: HTTP200, native clock/schema/HTTP Date PASS, `qualified=false`,
`allow_new_bo=false`, broker emission/model integration=false.
5. Сверить побайтно production store и protected processes. Переключить только
collect-only service и его probe, не включать новые model arms.
6. Оставить неуспешную сегодняшнюю Qualification неизменной. Следующий
плановый collect проверяется в своё утреннее окно, не задним числом.

Успешный probe доказывает transport readiness сейчас, не будущий PIT success.
Связь с реальными HTTP Date/durability/clock подтверждается отдельно утром.
Для retry/restart frozen failure не удаляется и лимит attempts не обнуляется.

Rollback: вернуть manifest/unit предыдущего только OI release, daemon-reload
без рестарта live/MD, оставить store/reports. Не откатывать часы, не расширять
TLS trust на весь сервер, не делать FLUSHDB и не заменять неуспешный день.
