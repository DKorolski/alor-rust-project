# V1 IMO Component Core

Date: 2026-11-28. Local implementation milestone; NOT DEPLOYED / NOT ADMITTED.
Gateway V1 operational source stays `35a40206`. The accepted pair, gateway,
live runtimes, old shadow, RI and weekday-only canary are unchanged.

The separate [campaign R1 wrapper](gateway-v1-imo-campaign-r1-2026-11-28.md)
now supplies the multi-session admission/seal/publication layer described below.
This page continues to describe the lower-level numerical core, not a grant.

## Scope

`gateway_v1_shadow::components` is a one-session numerical bridge over the
accepted durable read-only Adapter. It does not create connections, broker
clients, Runtime/Strategy/Intent objects or order publishers. There is no new
executable, scheduler, deployment unit or automatic admission path.

The plan binds the complete ReaderPlan/target identity, copied dated calendar
artifact and pin, date, frozen model hash and execution lag. Its fingerprint
is separate from R2a AA/BB. A regular weekday target requires the frozen
07:00..23:50 grid; source recovery bins must match the dated model calendar.
DSVD optional 09:50 is eligible B context but not a required source bin.
UNKNOWN days and source/model coverage mismatch are rejected, not replaced
with inferred weekdays or an older convenient anchor.

## Freeze And Processing

Create a local session before its cutoff. Freeze only after a fresh verified
post-cutoff read/health and an Adapter-owned sealed receipt barrier, before the
first decision bar closes. Record the source transaction/prefix witness.
History uses original collector receipt/durable clocks; a later bootstrap is
not retroactively present before cutoff. The context projection may normalize
HistoryGap to History, but the complete original envelope/origin remains pinned
in the source WAL. Numerical inputs still require actual forward provenance.

Freeze MR-A/BO-A for IMO_AA and MR-A/BO-B for IMO_AB and IMO_AB_OI independently.
Each Engine owns a separate MR-first/no-overlap slot and its own quotas. Kernels,
costs, thresholds, windows and exit/fill semantics are not changed.
OI snapshot bytes are copied/verified once in Freeze and replayed from the WAL.
Absent, invalid or uncompiled OI closes only new OI-arm BO; valid nondecreasing
OI is valid input with a closed gate. Neither case blocks AA/AB or MR/exits.

Keep ordinary component processing at most 300 seconds late, not R2a's 360.
Queue/health/terminal upper bounds stay 30/45/120 seconds. Transient transport
PAUSE does not fail the log; after a real missed deadline the day is incomplete.
Do not synthesize Live, skip a model bin or replay a late economic decision.
Idle polls do not append empty model transactions. Staged transitions commit
all three arms atomically, with stable record/outbox identities and checkpoint
witnesses. Restart replays against the exact original committed source views.
Core quality is numerical only. Its WAL does not yet add the R2a campaign
durable-time seal for a write that crosses a freshness deadline. A future
worker must add/verify those seals before publishing output or counting a real
clean date; a core `Clean` value alone is never operational clean-session proof.

Finalize rechecks durable pre-cutoff revisions of every selected previous-day
H/L and terminal C, plus previous2 terminal C. Equal daily OHLC is insufficient.
Unconsumed O/V or post-cutoff corrections do not rewrite a frozen decision.
The check still runs when the source is PAUSED and after restart. Clean EOD
additionally needs every prospective input, complete flat kernels, a fresh
verified source read and a timely native terminal fact. Committed summaries
remain immutable. Analytical flags for later revisions belong to the pending
campaign layer, not a re-execution of this session.

## Verification And Next Gate

Regression coverage includes independent MR-A/BO-B dates, optional DSVD 09:50,
frozen per-bar state/event/trade/cost reference, mid-day and finalized restart,
no forward promotion of recovery, 300-second limit, PAUSE/idle idempotency,
consumed H revision despite equal daily OHLC, O/V controls, target/calendar pins
and missing/invalid/qualified frozen OI behavior. Synthetic receipt/clock tests
are not real source/PIT or prospective clean-session evidence.

Before any numerical launch, finish the campaign coordinator and separate
admission/worker contract, post-fsync deadline seals and sealed publication,
read-only Redis/sandbox/credential negatives,
post-Finalize flags and native full-campaign restart/performance/retention tests.
Submit only that new integration for focused review when ready; no general
review of unchanged gateway bytes is required. Request separate model GO with
actual target pins, own EOD/reconnect evidence and the dated capacity manifest.

Parent plan: [IMO integration](imoexf-v1-component-integration-plan-2026-11-28.md).
