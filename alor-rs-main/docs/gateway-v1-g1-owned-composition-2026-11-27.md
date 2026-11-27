# Gateway V1 G1: Owned Redis Composition

Date: 2026-11-27. Local qualification work, not a deployable release or target GO.
Base: `59641e3`, including opt-in G1 coverage and deterministic G2/R2a finalization.
Accepted gateway `8352caf`, reviewed R2 source `b1603c0b2376`, live, old shadows,
working RI and the installed weekday-only source canary are not changed.

## Execution Boundary

The composed test drives the real native `candidate::State`, `Publication` and
`RedisEventSink`. Native code creates the canonical envelopes, immutable pins,
audit facts, terminal outcomes and MD recovery status. The downstream path uses
the actual read-only `redis_source::poll`, durable Adapter journals and R2a
`PairDriver`. It never substitutes a snapshot, hand-builds a canonical envelope,
sets `md_recovery_complete` or retimes stored records to pass a freshness check.

`gateway-v1-qualification` is an opt-in, default-off **test-only** gateway feature.
It exposes synthetic MD ingress and a shared deterministic clock for native
publication and envelope timestamps. The constructor rejects TCP Redis, requires
a temporary Unix socket and `gateway_v1.fixture.*` / `fixture-*` identities.
Health subscription counters mirror the actual candidate ACK/connection state;
coverage and publication status are calculated by native source code.
There is no broker connection, command reader or account-event receiver.

The runtime enables the feature only for its existing gateway **dev-dependency**.
Normal runtime dependencies do not include gateway. Standard gateway builds do
not enable this feature. Never build a deployment artifact using this feature or
`--all-features`; a fixture executable is not a source-only canary release.

Each scenario starts its own Redis child with a new temporary root, Unix socket,
TCP port 0, no RDB/AOF, 64 MiB/noeviction and socket permissions 0700. The owning
fixture kills/waits only that child on drop. It never uses localhost:6379 or a
service URL. The reader has only the exact source read keys/commands, without
write, EVAL, command-stream or foreign-key access.

## Synthetic Timeline

| Stage | Source Result | Model Result |
| --- | --- | --- |
| Bootstrap Nov20-23 | Native history ingress, 310 bars, including two 54-label DSVD dates | Prepared before Nov24 cutoff |
| D1 Nov24 | Missing 07:10, 100 bars; terminal diagnostic, not TIMELY | Incomplete, excluded from economics |
| Night | Disconnect -> Started -> ACK, exact history re-delivery | PAUSE; restore original journals in restart cases |
| Late D1 quote | Audit-only; no insertion behind canonical head | Does not repair D1 or rerun its model |
| D2 Nov25 | Full 101 bars, current-session coverage permits genuine TIMELY | HOLD: D1 is required previous context |
| D3 Nov26 | Full 101 bars and TIMELY | HOLD: D1 is still required previous2 context |
| D4 Nov27 | Full fresh 101 bars and TIMELY | Resume on D3/D2; both arms trade and finalize flat |

Positive cases cover USDRUBF and IMOEXF, each with same-process resubscription
and reconstructed source/reader/pair components. Producer sequence continues
across an epoch change, and resets only for a new gateway generation.

Negative controls use USDRUBF: legacy `retained_prefix` still blocks D2 because
of D1; `current_session` still blocks a gap inside D2 itself. ACK absence and
disconnect produce reader PAUSE. All original D1 bar bytes and append-only
terminal facts, including native UNKNOWN -> LATE progression, remain unchanged.
Restored outbox/seal payloads and counts must match; repeated input must not
duplicate model output. All broker/order/command streams remain empty.

No grace, health, queue, ordinary-gap, model-lateness, context or terminal
threshold is relaxed. Source readiness is not a model-admission grant.

## Reproduction

From `alor-rs-main`, with an explicitly chosen local redis-server binary:

```sh
REDIS_SERVER_BINARY=/absolute/path/to/redis-server cargo test --locked -p strategy-runtime --lib native_gateway_redis_pair_g1 -- --ignored --nocapture --test-threads=1
cargo test --locked -p strategy-runtime --lib gateway_v1_shadow
cargo test --locked -p alor-gateway --lib --no-default-features
cargo check --locked -p alor-gateway --lib --no-default-features
cargo clippy --locked -p alor-gateway -p strategy-runtime --all-targets -- -D warnings
cargo fmt --all -- --check
git diff --check
```

The ignored filter contains two tests, with six scenarios in total. Require
nonzero discovered/executed test counts. The local machine is Mac ARM64; running
this test there is not native Linux/amd64 release qualification.

## Local Verification

Mac ARM64, Rust 1.95, owned Redis 8.0.3. Final-source results:

| Check | Passed | Failed | Ignored |
| --- | --- | --- | --- |
| Composed G1, release, six scenarios inside two tests | 2 | 0 | 0 |
| Runtime full library, release | 648 | 0 | 27 |
| Gateway library, default features off | 156 | 0 | 18 |
| Explicit native Redis publication/pins/audit/outcome regressions | 13 | 0 | 0 |
| Explicit reader read-only ACL/snapshot/socket-loss regression | 1 | 0 | 0 |

Composed G1 took 461.98 seconds during concurrent local verification. This is
test wall time, not a native target latency/throughput qualification. The 13
Redis cases are selected from the gateway library's 18 ignored cases, not an
additional default suite. They also verify default-clock ordinary BarEvent
compatibility and reject in-place coverage/artifact/calendar changes.

All-target gateway/runtime clippy with warnings denied, default-off gateway
check, fmt and diff checks pass. Dependency-tree checks confirm the test feature
is absent from a normal standalone gateway and gateway is absent from the
runtime's normal dependency graph. Full runtime took 495.60 seconds and includes
the G2/R2a durable-audit finalization regressions. The explicit G1 and reader
Redis cases above are selected from its 27 ignored tests; the remaining ignored
exports/long benchmarks/owned integrations were not run by the default suite.

Early fixture development exposed two assertion/ingress mistakes, not source
fixes: resetting sequence on an epoch-only reconnect, and treating the first
native terminal fact as the final materialized outcome. Both were corrected
without changing source behavior or bypassing reader guards.

## Remaining Gates

1. Review the G1 opt-in scope and this composition together with G2/R2a; local
   synthetic PASS alone is not external G1 closure or model-attachment approval.
2. Freeze exact scoped source and build/test a new native Linux/amd64 release
   using a new owned target directory, not old R1/R2 binaries or copied caches.
3. Measure owned polling/load and end-to-end restart/restore; qualify actual
   dated calendar, capacity, ACL, UID/lock and release manifest. Keep first-
   campaign target 20 clean sessions and at most 25 attempts only if capacity fits.
4. Obtain separate approval before any installation, source cohort creation or
   numerical model admission on VPS. Do not mutate installed cohorts' pins.

Limitations: MD/clock are synthetic; component reconstruction is not an OS kill,
systemd recovery, real WS/TLS resubscription or observed night soak. There are
zero actual clean soak sessions in this test. The reader's artifact/manifest
hashes are fixture identities, not release provenance.

The pair here remains the declared legacy AA/BB experiment: USD H4/W4 and IMOEXF
shared MR/BO contexts. The independent IMO_AA/IMO_AB/IMO_AB_OI V1 worker is still
a separate integration. DSVD fixture ingress is not its parity acceptance.
