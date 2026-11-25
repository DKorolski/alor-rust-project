# Full Gateway V1 Terminal-Bar Candidate

Date: 2026-11-25.
Status: local implementation candidate; NOT deployed, NOT approved for live use.
Base revision: `fda4c87c0fe6f2db719341a63d58e123396189b0`.
Branch: `feat/gateway-v1-terminal-20261125`.
The patch is isolated from unrelated OI and strategy-runtime work.

R1 follow-up: this note records the R0 implementation/qualification, not the
current repair's test counts or source-only canary approval. See the
[R1 review response](gateway-v1-r1-review-response-2026-11-25.md) for coverage,
producer fence, epoch and durable-outcome corrections and remaining target gates.

## Scope And Compatibility

This is an opt-in change to the full `alor_gateway_transport_runner`, not a
reduced market-data-only executable. WS/account subscriptions, normal Trading
readiness, persistent CWS authorization, action-scoped execution, command
consumer and existing reconnect/backfill components remain present.

When `[terminal_bar]` is absent or disabled, the existing router/publication path
is used. The standalone `alor_shadow_md_ws` source and its stricter collection
contract are unchanged. No model formulas, strategy parameters or live configs
are modified by this patch.

Initial canary operation MUST have no embedded strategy, no strategy runtime,
no command producer and a fresh dedicated Redis instance/volume. The executable
remains command-capable. Neither transport-only mode nor an empty-looking stream
name is a permission boundary.

## Implemented Data Path

One candidate router owns ordinary and terminal buffers. Ordinary closed bars
still release on a greater interval label. Crossing the standalone source's
300-second collection limit no longer kills this router: original receipt and
observed delay remain visible. Consumer freshness/admission budgets are NOT
relaxed by that collection behavior.

Scheduled terminal release reuses the existing finalizer core. It requires a real buffered
quote, reviewed instrument calendar, interval end plus grace, current WS
generation, bars ACK, healthy heartbeat/clock and a drained input prefix.
Unconfirmed earlier publications must complete first. The MD eligibility check
does not wait for unrelated CWS/account readiness; full Trading readiness still
retains those requirements.

A real greater-timestamp update can still close the terminal interval through
normal next-label semantics before the fallback grace. Grace delays scheduled
finalization, not an already observed next candle.

The WS event owner drives the drained-prefix check. First-tick four-price doji
updates may close the previous interval, but the common closed-bar validator is
unchanged. A terminal rejected by that validator is NOT a clean terminal cycle.
Any policy change for legitimate zero-range closed candles requires its own
review rather than silently changing the existing validator here.

Initial terminal policy is grace 10 seconds, maximum lateness 90 seconds,
heartbeat age 45 seconds and wall/monotonic divergence 5 seconds. These are
qualification limits, not permission to increase model input freshness.
Missing quotes, unhealthy WS, clock faults and overdue terminal publication do
not manufacture a candle. Deadline health also runs independently of a blocked
WS/publication queue.

## Redis Publication Contract

The candidate uses a single-instrument stream with explicit Redis IDs:
`interval_begin_utc * 1000` followed by `-0`. Compare gateways by symbol and bar
label, not by receipt-based stream IDs used by other publishers.

The standard schema-1 `Envelope<BarEvent>` payload remains readable without a
new mandatory `BarEvent` field. Optional top-level `gateway_evidence` records
versioned transport provenance: original receipt, generation and release reason.
It is not a signal input and is not a fabricated standalone-source manifest.

A Lua append/readback path reconciles retries by exact stream ID and checks the
accepted quote/provenance. Local watermarks advance only after confirmation.
A known successful append that confirms after the terminal deadline retains its
canonical row, but reports failure instead of a timely/clean EOD. Unknown outcomes
remain a recovery case; do not blindly append again after the deadline.

Redis confirmation is an acknowledgement/readback guarantee, NOT an fsync or
host-loss guarantee. Target Redis persistence/AOF settings, volume durability and
`noeviction` policy still require deployment qualification.

Late differences never overwrite accepted bars or repeat model callbacks.
They go to `<bars>.audit` with `<bars>.audit_seen` identity deduplication. The
candidate budget is 2048 unique audit identities; exhaustion is a visible
maintenance fault, not unlimited growth or silent deletion. Matching history
replay is not a revision merely because its origin/generation differs.

## Startup Isolation

Before OAuth/WS/CWS startup the runner verifies an explicit stable publisher
starting with `gateway_v1.`, nine distinct transport keys below that publisher,
a matching command-consumer group and an empty command stream. First use requires
an empty dedicated Redis database. A qualified identity allows controlled restart
against its own retained prefix; unrelated shared/live Redis is not allowed.

The terminal policy and actual executable SHA-256 are pinned. A changed build or
calendar requires a new cohort namespace and a fresh dedicated Redis instance;
do not edit identity keys to force acceptance. Source-generation counters and
old/new clean-session totals must not be spliced together.
Run exactly one candidate process per publisher/stream. The identity marker is
not a distributed writer lease; the deployment supervisor must prevent concurrent
duplicate instances.

Use Redis ACL selectors so XADD is permitted only to event/snapshot/audit/ack
streams, never the command stream. Permit command consumption/group maintenance
without command production. Readers get no broker token and no command-write
rights. Do not give canary jobs administrative Redis credentials. Provision and
verify the complete ACL separately on owned Redis before target startup.

## Launch Shape

The example is `configs/examples/gateway-v1.usdrubf.canary.toml`. It is NOT an
approved deployment config. Review its portfolio, activation date, history needs,
unique health port and instrument-specific weekend/holiday overrides first.
The example's four-session history is for source qualification, not a waiver of
any model-specific bootstrap requirements.

Credentials are supplied by the deployment secret store through
`ALOR_REFRESH_TOKEN` and `REDIS_URL`, never checked into configs or placed in CLI
arguments. The following shows namespace/retention wiring only:

```sh
p=gateway_v1.usdrubf.cohort001
./alor_gateway_transport_runner \
  --config gateway-v1.usdrubf.reviewed.toml \
  --gateway-v1-lock-file "/run/gateway-v1/$p.lock" \
  --transport-source "$p" \
  --consumer-group "$p.command_reader" \
  --consumer-name canary \
  --stream-bars "$p.bars" \
  --stream-orders "$p.orders" \
  --stream-trades "$p.trades" \
  --stream-positions "$p.positions" \
  --stream-snapshots "$p.snapshots" \
  --stream-commands "$p.commands" \
  --stream-acks "$p.acks" \
  --stream-health "$p.health" \
  --dlq-prefix "$p.dlq" \
  --trim-maxlen 2000 \
  --trim-maxlen-bars 10000 \
  --trim-maxlen-health 1500
```

These are bounded count limits, not day-based retention. Size Redis/container
limits against measured account/snapshot traffic and host headroom. Verify all
command counters remain zero. Existing account positions and working orders can
appear in subscriptions; their presence is not a command emitted by this canary.

## Verification And Remaining Gates

Local fault-injection coverage includes ordinary delays 299/300/301/320 seconds,
one terminal release, timer/next-label races, reconnect/history replay, missing
quotes/ACK, unhealthy clocks, immutable revisions, rejected/unknown publication,
late queued publication and late confirmation.

The composed fake WS/CWS test exercises the full transport runner with an
existing position/working order, live account subscriptions and CWS authorization.
With no command producer it observes no create/cancel/replace calls. Owned
ephemeral Redis tests cover append retry, restart identity, quote/provenance
conflicts, compatible `BarEvent` decoding, producer ACL denial and audit dedup.
No fault injection uses service Redis or a broker account.

Final checks on the same frozen source:

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| Gateway all-target clippy, `-D warnings` | PASS |
| Full workspace tests, locked/offline | 871 passed, 37 ignored, 0 failed |
| Explicit owned-Redis suite including its ignored checks | 9 passed, 0 failed |
| Linux/amd64 gateway library, locked/offline | 138 passed, 13 ignored, 0 failed |
| Linux/amd64 full WS integration | 5 passed, 1 ignored, 0 failed |
| Tracked diff and new implementation whitespace checks | PASS |

Changed/new Rust/TOML/lock hashes were unchanged during each final run and match
between the local and Linux reports. Existing ignored integration checks are not
claimed as executed. The two deadline regressions cover both a proposal delayed
before append and an append whose acknowledgement arrives after the deadline.

Linux/amd64 Docker execution on the local ARM64 host is emulated, not native VPS
qualification. It used network-disabled owned containers/target volumes, which
were removed afterward. Do not describe it as a real broker or native production
smoke. Full command execution by this new build has not been broker-qualified.

Remaining work before target canary:

1. Review the scoped code, commit the clean source and pin the release artifact.
2. Complete native target Linux qualification and Redis/ACL/resource preflight.
3. Start only the new full USDRUBF gateway with isolated Redis and no models.
4. Verify ordinary coverage, reconnect, command counters and a real terminal cycle.
5. Qualify an explicit reader/admission adapter, then admit new shadow generations.
6. Qualify IMOEXF independently, retaining its working old source as a control.

Current reaction workers still pin standalone-source manifest/health identities.
Changing only their stream name is not enough. Preserve input continuity,
original receipts, frozen context and durable cursors without forging that old
identity. RI needs a separate compatibility check. No worker is attached by this
patch, and no new clean-session count has begun.

Leave old live gateways, legacy shadows and currently working standalone sources
running unchanged. Rollback stops only the new canary/readers, retains their
evidence and never clears shared Redis or mutates broker orders. Live promotion
and model promotion remain separate reviewed decisions after observation.

Related: [canary plan](gateway-v1-terminal-canary-plan-2026-11-25.md),
[source index](shadow-source-version-index-2026-11-09.md).
