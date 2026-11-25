# Gateway V1 R1a Native Release Qualification

Preparation/testing only. Installing or starting the source-only gateway still
requires a separate operator decision. Native build permission does not permit
restarting live/legacy shadows or touching their Redis/config/credentials.

## Isolated Build

Export exact committed source and its per-file SHA-256 manifest, not a dirty
working tree. Use a new private directory named for the source SHA, a fresh
target directory, locked dependencies and Rust 1.95.0 on Linux/amd64. Do not
share the R1 negative-probe target with R1a. Reject source changes during testing.

Before allocating build resources record host architecture, free RAM/disk/load,
existing container process/image/start/restart identities and active strategy /
source service MainPID/start/restarts. If headroom is insufficient, do not clean
or stop controls to force qualification. Preserve evidence and report HOLD.

Recommended upper bounds for an isolated build task: one Cargo job, CPU 50%,
MemoryMax 1536 MiB, no swap growth, Nice 19, low I/O priority, finite runtime.
Use a transient, uniquely named build job, never replace an existing service.
Network isolation permits only loopback/owned Unix sockets. Existing Cargo
registry/toolchain may be read but build writes belong only to the new folder.
Do not install dependencies globally or expose broker tokens to test processes.

Required native checks from the exported Rust workspace:

```sh
cargo +1.95.0 fmt --all -- --check
cargo +1.95.0 clippy -p alor-gateway --all-targets --locked --offline -- -D warnings
cargo +1.95.0 test -p alor-gateway --lib --locked --offline
cargo +1.95.0 test -p alor-gateway --lib r1a --locked --offline -- --nocapture
cargo +1.95.0 test -p alor-gateway --test ws_integration --locked --offline
ALOR_TEST_REDIS_SERVER=/absolute/path/to/owned/redis-server \
  cargo +1.95.0 test -p alor-gateway --lib transport_redis::confirmed::tests \
    --locked --offline -- --include-ignored
cargo +1.95.0 build -p alor-gateway --bin alor_gateway_transport_runner \
  --release --locked --offline
```

Do not run all ignored tests: some are unrelated integration/operator probes.
Redis tests spawn their own port-0/persistence-off Unix-socket server. No service
Redis URL or existing data is accepted. An already installed, verified native
fixture image may supply Redis; no unreviewed image pull/package installation.
Record its immutable image ID and actual test executable architecture.

Verify the resulting ELF target, linker/compiler/libc and binary SHA-256. Do not
execute the gateway runner against a broker; compilation and owned fakes suffice
for this phase. Retain raw logs and actual passed/failed/ignored counts. R1
negative probes must fail for the expected reasons, not compiler/network errors.

Repeat protected process/resource checks after qualification. Differences must
be explained before source-only approval. Remove only the owned transient job /
fixture container; retain the source manifest, logs and release binary. Do not
prune shared build caches, Docker images, Redis data or historical evidence.

## Filled Release Manifest

Generate a separate artifact manifest after the source commit is known; do not
attempt to put a commit's own hash inside its committed files.

- Exact source/base/tree SHA and source bundle/per-file hashes.
- Native host/target/compiler/linker/libc, command logs and resource limits.
- Library, R1a, fake WS/CWS and selected owned Redis results, ignored tests explicit.
- Binary SHA-256/path and, if applicable, immutable image digest.
- Config-file, terminal-policy and coverage-policy SHA-256 using actual deserialized defaults.
- Explicit source ordinary-gap budget 300s; terminal grace 10s/lateness 90s/heartbeat 45s/clock divergence 5s unchanged.
- Config role: template/proposed/reviewed target. A template hash is NOT an approved deployment config.
- Protected baseline before/after and native-test completion timestamp.
- Pending gates: actual calendar, dedicated Redis/namespace/ACL/AOF/noeviction/lock, target resources/credential behavior and separate operator canary approval.
- `deployment_authorized=false`, `canary_started=false`, `worker_attached=false`, `live_execution=NOT_APPROVED`.

Null/unavailable artifact fields must have an explicit reason. A prepared recipe,
emulated run or failed SSH attempt must not be labeled native-qualified. Native
PASS qualifies an artifact, not permission to install it or count a clean EOD.

The existing [R1 checklist](gateway-v1-r1-canary-checklist-2026-11-25.md) remains
applicable. First canary, adapter attachment and future live execution retain
separate review/approval boundaries.
