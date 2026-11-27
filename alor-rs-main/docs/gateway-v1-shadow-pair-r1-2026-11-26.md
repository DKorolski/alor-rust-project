# Gateway V1: Paired Numerical Worker R1

Date: 2026-11-26. Additive implementation on the isolated adapter worktree,
based on accepted gateway source `8352caf`. This document complements the R0
input-reader note, not the accepted gateway release manifest.

Historical R1 note: current development is R2; see
`gateway-v1-shadow-pair-r2-context-acceptance-2026-11-27.md`. Its new regular-date
guard, versioned plan fingerprint and grant require separate qualification.
R1 native results below are not transferred to R2 or its current templates.

Status: local implementation and native Linux artifact qualification completed
on 2026-11-27. Review and target/model gates remain pending. No VPS attachment,
model admission, source policy edit, service restart or live change is implied.

## Scope and Non-Goals

`gateway_v1_shadow_pair` consumes the existing read-only V1 input adapter and
runs the unchanged frozen `NumericalSession` facade in two independent arms:
`weekday_only` and `weekend_context_no_trades`. Both use the same accepted input
sequence. No weekend trades. No Runtime/Strategy/Intent construction or Redis
command writes. RI's working prospective pair remains unchanged.

Approved model identities are IMOEXF reaction07 combo and USDRUBF Previous-day07
H4/W4; H3/W4 is a separate attribution control, never a replacement for H4/W4.
IMOEXF frozen costs are point value 10, tick value 5, two components and
`rate_per_component_per_side=0.00006575119054451348`. The synthetic 0.001 rate
is rejected for this worker. Reaction-next-open fills are numerical, not broker
fills, brackets or live PnL. No K, TP, SL, quantity or execution path changes.

Only existing context-core `bootstrap` and `freeze` visibility is widened to
`pub(crate)`; their algorithms and existing callers are unchanged. There is
no new gateway code or new BarEvent/source-proof requirement in this patch.

## Ownership and Restart

An owned generation has exactly two children:

```text
input/source + input/accepted       # R0 original source / accepted evidence
model/transactions + model/seals   # paired numerical WAL and durable witness
```

Input source WAL precedes the accepted-input journal; both precede model
observation. Model transactions stage both arms, then publish one fsynced HEAD.
A separate post-HEAD seal records when durable model publication was observed.
Only sealed outbox records are readable. Stable IDs bind plan, date, arm,
event/trade type and ordinal. Consumers deduplicate these IDs; never sum repeated
status or cumulative model state as new trades.

Restart reconstructs all model transitions and verifies state hashes against
the retained input prefix. Pending entries/exits and current owner survive.
No order or virtual fill is issued again just because a process restarted.
An unsealed final model transaction can be recovered once, but an observation
or terminal-proof recovered this way makes that model day diagnostic. Torn or
checksum-invalid logs, changed source identity/prefix and invalid ACL are local
sticky HOLDs; no automatic deletion, truncate, reset or flat fallback.

## Context Cutoff and Freshness

The numerical model starts at 07:00 MSK on regular weekdays. Initial context
bootstrap must finish before the first model cutoff. It needs two complete
regular prior sessions plus eligible intervening weekend context, not 120 days.
This restriction is for initial model admission only: Gateway V1 and the R0
reader remain 24/7, including initial intraday startup and natural restarts.
An existing model generation may resume at any time, subject to freshness.

At each 07:00 cutoff, require a successful atomic source read that started at
or after cutoff and contains fresh post-cutoff health. Seal the actual ingress
barrier once, freeze both contexts against it, and never backdate a read/receipt.
A crash between source barrier and model freeze reuses that exact sealed prefix;
new arrivals are ingested after the freeze, not retroactively added to anchors.

Provider revisions are audit-only and never rewrite accepted prices or rerun
the model. Before admission, inspect the selected prior-session labels and
their consumed fields: previous-session H/L on all contributing bars and final
C, previous2 final C only. Union both arms' dependencies. Prior O/V, intermediate
closes and previous2 range do not block these Previous-day/Author41 models.
A pre-cutoff conflict in a consumed field of selected context
blocks that day; a late-discovered such conflict makes the day incomplete.
Unrelated or post-cutoff revisions do not refreeze context or stop the source.

Every observation checks fresh source health, original forward/complete
evidence, collector receipt/durability and model queue age. History/recovery
cannot become prospective entries. A native TIMELY terminal fact does not
prove that the consumer learned it in time. Model terminal proof and its durable
seal must also meet the model budget. Ordinary/terminal default budgets remain
360/120 seconds after interval end; queue/health default budgets are 30/45.

## Recovery and Day Quality

Network/Redis LOADING/stale-health/incomplete-recovery causes a temporary PAUSE.
Reconnect requires the same pins and retained prefix; it neither resets the
models nor creates new decisions. If a required model bar/deadline is missed,
mark that day incomplete and continue retaining raw/context evidence. No
fabricated EOD fill, interpolation or retrospective trade is used to clean it.

Freshness is checked again at commit. Crossing the clock boundary between
eligibility and commit is a temporary retry or incomplete model day, not a
corrupt-storage HOLD. Freeze retry cannot ingest new inputs past its original
sealed cutoff; clock regression and invalid evidence remain integrity faults.

A clean day requires both arms to observe all 101 eligible M10 labels, learn
native TIMELY terminal proof within budget, durably commit in time, and reach
actual numerical flat/no-pending EOD. Final summary alone grants economic
comparison eligibility. Intraday events are provisional. An incomplete D1 does
not globally disable D2: complete source prices can still form D2 context.
This does not turn an incomplete *source* into complete native recovery proof.

The plan targets 20 clean sessions, with a separate attempt budget. Reaching it
does not authorize live promotion. Keep old FAILED generations and counters
separate; no addition of old clean counts to the new cohort.

## Important Target Blocker

The running USDRUBF canary was admitted with `weekend_end=null` and empty weekend
coverage. It is NOT sufficient for this paired weekday/weekend experiment.
The worker rejects that policy. Do not edit its pinned identity in place.
Prepare a separately reviewed DSVD-capable source cohort with weekday 07:00 to
23:50 and weekend 10:00 to 19:00 collection/finalization. Models still do not
trade weekends. Test dates 2026-11-28/29 stay diagnostic and excluded.

IMOEXF needs its own accepted V1 source, not USDRUBF data. Source policy,
artifact/target pins, read-only UID/ACL and resource preflight require separate
approval. Updating an ACL file pinned by gateway ExecStartPre requires a
reviewed manifest update; do not break the existing gateway's next restart.

## Commands After Separate Approval

Templates intentionally fail closed; they are not deployable authorizations:
`configs/examples/gateway-v1-shadow-pair.json` and
`configs/examples/gateway-v1-shadow-pair-admission.json`.
Use `Config::fingerprint()` and `PairPlan::fingerprint()` to bind the exact
typed model/plan. Do not substitute the hash of formatted JSON text.
No broker environment, shared gateway credentials or Docker socket are allowed.

```sh
gateway_v1_shadow_pair create /etc/owned-pair/plan.json /etc/owned-pair/admission.json /var/lib/owned-pair/new-generation
gateway_v1_shadow_pair resume /etc/owned-pair/plan.json /etc/owned-pair/admission.json /var/lib/owned-pair/existing-generation
```

The only secret input is dedicated read-only `GATEWAY_V1_SHADOW_REDIS_URL`.
No live Redis or command access. Read-only Redis operations/ACL are unchanged
from R0: GET, XRANGE/XREVRANGE, SMEMBERS, MULTI/EXEC and connection negotiation.
No CG claim/ACK, EVAL, XADD, XTRIM or writable broker route.

Status logs change on meaningful state transitions or every 60 seconds.
Per-bar full state and event/trade deltas are in the local numerical WAL, not
repeated info logs. Retain this WAL for parity/restart triage. Monitor source
snapshot limits (4096 retained bars per read, 2048 audit facts), accepted journal
and inherited per-log 20000-transaction / 256 MiB budgets. Plan a new generation
before a bound is exhausted; do not trim evidence during this experiment.

The nested input status deliberately retains R0 `model_admitted=false`: the
reader cannot grant a model. Numerical admission/progress belongs to the separate
model status and exact-plan admission file. Keep that operator-owned file and
plan read-only to the worker; only its generation directory is writable.

Do not discard a supplied DSVD 09:50 auction label from raw/context storage.
The frozen context core permits it; weekend context completeness remains its
existing 44/55 rule, first label at or before 10:00, last label at 18:50. Weekday
pre-07:00 service bars never enter model state. Neither case enables weekend
numerical executions. Review instrument-specific closed-day overrides explicitly.

## Qualification and Next Gate

Run from the Rust workspace, against synthetic data and owned Redis only:

```sh
cargo test --offline -p strategy-runtime --lib gateway_v1_shadow -- --include-ignored
cargo test --offline -p strategy-runtime --lib
cargo build --offline -p strategy-runtime --bin gateway_v1_shadow_pair
cargo clippy --offline -p strategy-runtime --all-targets -- -D warnings
cargo fmt --all -- --check
git diff --check
```

Prefix-state comparisons are regression checks against the unchanged Rust
numerical facade, not a new independent Python/research parity claim. Trace
output includes anchors/context, counters, BO observer, position/pending owner,
suppressed signals and full-state hash, separately from incremental economics.

Before deployment: native Linux qualification of these exact adapter/worker
sources and binaries, manifest hashes, target read-only ACL/clock/resources,
real source terminal/night recovery evidence, review and explicit attachment
GO. Source admission, terminal qualification, full-session quality and numerical
model admission remain independent. No live model promotion is included.

### Remaining Numerical Acceptance

Before signing a target model grant, add/review these composed cases; the short
synthetic regressions alone do not qualify them:

- Late collector delivery of the previous regular session's closing bar across
  the next cutoff. Check expected previous/previous2 dates explicitly; native
  source readiness must not silently authorize an older regular anchor fallback.
  Distinguish producer recovery, collector receipt and numerical-day completeness.
- A real eligible DSVD weekend to Monday and excluded 2026-11-28/29 to Monday:
  paired anchor dates, 09:50 raw handling, terminal timing, consumed-field masks
  and no weekend executions, not just source-policy validation.
- A 20-session retained generation, including disk replay: peak memory, journal
  sizes, restore time and model queue age under the intended target limits.

The external supervisor must not repeatedly restart an integrity exit. Transport
recovery is in-process; preserve the generation and require operator review on
integrity/storage failure. A process restart is not an admission override.

### Local R1 Result

Mac ARM64: 41/41 focused tests, including the explicitly enabled owned Redis
test; complete runtime library 642 passed, 0 failed, 24 deliberately ignored.
These sets overlap; do not add their passed counts. All-target Clippy with
`-D warnings`, both local debug binaries, fmt and diff checks passed. Six negative
CLI probes (both executables: usage, unapproved template, forbidden broker env)
failed safely before generation creation, without leaking the synthetic secret.

The 17 R1 tests cover full paired USD H4/W4 EOD, IMOEXF and H3/W4 prefix states,
genuine pending MR across restart, same-generation reconnect, paired grant and
single writer, source cutoff freshness, consumed-field revisions, incomplete D1
and complete D2, late learned terminal proof, model-HEAD/seal crash and corrupted
model WAL, exact consumed-field masks and commit-boundary freshness/freeze
retry. R0's 24 tests remain included unchanged in scope.

Native Linux qualification is a separate owned no-network build/test job. Until
its result and target review are accepted, this is not deployment permission.

### Native Linux Result

Exact source snapshot:
`eade52124ca0b8765c4602ae9c28ce33cd3e33018c4840f8e383c326e25b8c0d`,
233 pinned source/fixture files, unchanged before/after. Base is `8352caf`;
this is an uncommitted scoped candidate, not a new accepted gateway release.

- Linux/amd64, native Rust 1.95.0, no emulation, locked/offline build.
- Focused release tests on the owned native filesystem: 40 passed, 1 explicitly
  ignored. That Redis test then passed separately: 41 unique focused tests.
- Complete library in an isolated no-network container: 643 passed, 0 failed,
  24 deliberately ignored. Linux has one additional platform-specific test.
- All-target Clippy `-D warnings`, fmt, both release binaries and native CLI
  argument-rejection/ABI probes passed. No broker credentials or service Redis.
- Read-only ACL/socket-loss test passed using a new Redis 7.4.8 process from an
  already local pinned image. Neither production ACL nor test assertions were
  weakened to accommodate the legacy test image's missing CLIENT SETINFO.

Release binary SHA-256:

```text
gateway_v1_shadow_reader 8561b55a2a455220edea2782cee9a8f83e9390e6d0e49aaf8daf455ddc2b4a45
gateway_v1_shadow_pair   7d79a6dd652c23c5491ac4586e55250411caa5eeedae54bdccbff89637bfd584
```

Historical failed harness runs are retained, not counted as passes. The first
full run lacked an owned localhost Redis for four existing runtime tests and
two tracked CSV samples for another test. The corrected fixture supplied them
without changing Rust, and kept relative report outputs out of frozen sources.
The legacy Redis ACL failure is retained separately as well.

All container identities/PIDs/images/restart counters and all steady gateway,
runtime and RI shadow unit controls matched. Raw snapshots are not byte-equal:
the successful scheduled OI oneshot advanced its 06:45 invocation from November
26 to 27. Only its ExecMainStartTimestamp changed; timer/type/result and inactive
PID/restart fields were reviewed and recorded, not silently ignored.

The completed manifest, full logs, fixture identities and this control review
are retained in private qualification evidence, not runtime/soak artifacts for
origin. Installation, source-reader attachment and numerical model GO remain
false. The composed acceptance cases above and target preflight are still required.
