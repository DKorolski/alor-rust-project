# Gateway V1 R1 Source-Only Canary Checklist

Status: preparation only. NO deployment or automatic GO.
R0: `3cda579b42d01b138d52876cf22fc714c9a566af`.
R1 source/artifact hashes must be filled from the reviewed release manifest.
Existing live gateways, live models, standalone sources and old shadows remain controls.

## Release Gate

- Review the R1 response and its exact source commit; no dirty or mixed OI/runtime build.
- Build/test on an isolated native Linux/amd64 host with Rust 1.95.0 and the locked dependencies.
- Emulated Linux is additional compatibility evidence, NOT native target qualification.
- Build only from the reviewed source, record compiler/linker/platform, binary/image SHA-256 and config hashes.
- Qualify gateway library, fake WS/CWS, owned Redis and R1 regressions without real credentials or service Redis.
- The release-manifest template is not a release artifact. Missing hashes/native evidence mean HOLD.

Example native build shape, not a deployment command:

```sh
cargo +1.95.0 test -p alor-gateway --lib --locked --offline
cargo +1.95.0 test -p alor-gateway --test ws_integration --locked --offline
cargo +1.95.0 build -p alor-gateway --bin alor_gateway_transport_runner --release --locked --offline
sha256sum target/release/alor_gateway_transport_runner
```

The explicit owned Redis suite requires a local executable under
`ALOR_TEST_REDIS_SERVER`; run only the selected new Redis tests with
`--include-ignored`, never all project's ignored broker/network tests.

## Calendar And Required Input

- Review actual instrument weekdays, weekends, holidays and any session breaks for the cohort dates.
- `[terminal_bar]` owns interval end and grace; `[gateway_v1_coverage]` owns explicitly required M10 windows.
- The example's continuous 07:00..23:50 weekday window is NOT a universal holiday/sparse-feed assertion.
- Windows are start-inclusive/end-exclusive. Exclude legitimate breaks/optional slots explicitly, not after a failed day.
- Check the actual subscription/backfill interval and history sufficiency; source recovery is not model bootstrap certification.
- Do not widen grace 10s, terminal lateness 90s, heartbeat 45s or clock divergence 5s to obtain PASS.
- Unknown/late/missing terminal facts never become clean by replay or by changing the evaluation date.

## Identity And Single Writer

- Allocate a NEW publisher/cohort, dedicated Redis instance/volume and unique health port.
- Allocate distinct state/log directories and a protected, absolute per-publisher lock path.
- The full runner requires `--gateway-v1-lock-file` or `GATEWAY_V1_LOCK_FILE` when V1 is enabled.
- The kernel lock remains held for process lifetime and is released on process termination; no PID file/lease TTL guessing.
- The canonical lock path is pinned in the qualified Redis identity. Another path for the same publisher is rejected.
- Native preflight must prove that a second process cannot enter the same namespace with the same or another lock path.
- Do not bypass these guards by calling a lower-level library Supervisor instead of the reviewed runner.
- Binary, terminal policy and coverage policy changes require a new cohort. Do not edit identity keys to force reuse.

Add this argument to the R0 namespace/trim launch shape only after review:

```text
--gateway-v1-lock-file /run/gateway-v1/<reviewed-cohort>.lock
```

The parent directory must already exist with reviewed ownership and permissions.
This document does not create a systemd unit, secret, Redis volume or running process.

## Redis And Credential Isolation

- New dedicated Redis, no live DB/old volume restoration, no old commands or pending command entries.
- Verify persistence/AOF, free disk, `noeviction`, bounded stream retention and recovery after the chosen persistence policy.
- Redis ACK/readback is not a guarantee of fsync or survival of host loss.
- Use no strategy runtime, embedded strategy, command-producing job or smoke-order tool.
- The gateway is still fully command-capable. An unused command stream or a separate CG is not sufficient isolation.
- Test the COMPLETE candidate ACL on owned Redis first: real pinning/Lua, canonical append, audit/outcomes, event/ack writes and command consumption.
- Deny direct and Lua command XADD and command SET; allow only necessary consumer/group metadata operations.
- Identity SET and audit/outcome index SADD permissions are restricted to their exact keys, not every canary key.
- The code's owned ACL regression is a tested permission contract, not proof of target provisioning/persistence.
- Readers receive no ALOR token, command-write rights or administrative Redis access.
- Supply credentials from the secret store, not files in the review ZIP or CLI token arguments.
- Review shared OAuth/WS/account credential behavior and provider limits; do not assume an extra authorized gateway cannot affect live.

## Baseline And Observation

Record existing control process/artifact identities and resource/latency baseline
without restarting them. Review host CPU/RAM/disk headroom and Redis memory/AOF
before starting only the new USDRUBF source. Account/snapshot streams are part of
the full gateway traffic and must be included in capacity estimates.

Check after startup and during the first session:

- Current generation/epoch/GUID/ACK and declared required-range coverage.
- Original receipt, producer sequence/fence, publication lag, gaps and audit revisions.
- Canonical rows immutable, no duplicate interval ID and no historical forward model decisions.
- Durable terminal outcome, its source/date/label/hash and actual observed confirmation time.
- `commands_received_total`, accepted/processed counters and action-scope sends remain zero; ACK/request lineage is empty.
- Account orders/positions may appear in subscriptions; they must not cause mutations without commands.
- Control gateways retain their processes/configs/positions/orders and normal latency; no adverse resource/credential effect.

The first milestone is one full real USDRUBF session with terminal evidence,
then the nearest real reconnect/history replay and subsequent fresh data. No
fixed night-disconnect time is hardcoded. A reconnect or audit record alone is
not a reason for a new manual generation. Integrity conflicts, lost command
isolation and unresolvable required-input errors remain real HOLD/STOP reasons.

## Rollback And Later Gates

On isolation/resource/integrity failure stop only the new canary, retain its
Redis/audit/outcomes and notify the operator. Do not clear evidence or restart
controls to obtain PASS. Known incomplete EOD remains diagnostic, never silently
included in clean counts. Unknown publication outcomes require factual readback
and controlled integrity recovery; readback does not invent first confirmation.

Worker attachment needs its own adapter/ACL/prefix/parity review. IMOEXF is
qualified independently after USDRUBF; RI has a separate compatibility contract.
Observation checkpoints of first EOD, 5 and 20 common clean sessions are reviews,
not automatic promotion. Live execution and model promotion are separate GO decisions.

See [R1 response](gateway-v1-r1-review-response-2026-11-25.md) and
[adapter design](gateway-v1-shadow-adapter-design-2026-11-25.md).
