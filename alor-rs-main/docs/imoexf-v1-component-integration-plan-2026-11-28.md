# IMOEXF: V1 Component Integration

Date: 2026-11-28. Separate, not implemented by accepted `35a40206` R2a/G1.
The accepted source and USDRUBF pair need no additional general development.
This is a scoped future worker integration, not a new live strategy kind or
permission to deploy. Collect IMOEXF V1 data independently while it is prepared.

## Implementation Progress

The first V1-facing **single-session numerical core** is implemented separately
in `gateway_v1_shadow::components`. It uses the durable Adapter input view,
verified post-cutoff read/barrier, original source IDs/clocks, independent AA/AB
contexts and the unchanged frozen component kernels. It has staged three-arm
WAL/output/checkpoint replay, immutable one-time OI capture, deadline-local
incomplete days and Finalize-time consumed-field revision checks through PAUSE.
Recovery bars may project to historical context, never to forward Live input.

The separate R1 campaign coordinator and CLI now implement dated multi-session
state, exact-plan admission, payload durability seals, sealed output/counters,
restart continuity and post-Finalize analytical flags. See the
[campaign R1 contract](gateway-v1-imo-campaign-r1-2026-11-28.md).
This is still NOT an installation or model admission. Native qualification
evidence and capacity results accompany its scoped source commit separately;
the accepted R2a G3 results must not be relabelled as qualification of this worker.
AA/AB do not wait for OI qualification; missing/invalid OI only closes NEW BO in
the OI arm. Gate validity and price-session quality are independent outputs.
See [single-session core contract](gateway-v1-imo-component-core-2026-11-28.md).

## Frozen Scope

| Arm | MR context | BO context | OI |
| --- | --- | --- | --- |
| IMO_AA | A: completed REGULAR | A | off |
| IMO_AB | A | B: completed REGULAR + eligible DSVD | off |
| IMO_AB_OI | A | B | frozen negative-OI-lag1 gate for NEW BO only |

Preserve frozen model
`a469365d54844879ed63108bc99d45be18ace95d261627b57a94ceb1a4c18135`
and existing component kernels. Author41 SHORT MR k=.16, take=.020, stop=.58;
BO is existing Hybrid k=.53, NOT Author42. No K/stop/window/cost retune.
Quantity one and a separate MR-first/no-overlap slot INSIDE each independent
arm; arms never share positions, quotas, balances or pending actions.

For the frozen 07:00 profile MR signal eligibility includes 10:00, maximum two
entries; it is not forced flat at 10:00. Time exit is 20:00 and inherited
bars-held/breakeven rules stay unchanged. BO observes from the same 07:00 clock,
first eligible signal at +3h, same quotas/stops and 23:30 signal -> 23:40
next-open EOD. Freeze/output parity comes from the kernels/reference, not this
parameter summary. No weekend entries or overnight carry.

A is a calendar session class, not simply Monday-Friday. B uses independently
eligible DSVD, not a Monday grouping inferred from exchange trade date. Preserve
calendar-date boundaries and original UTC labels. Optional 09:50 DSVD bars, if
present, remain eligible for the frozen B context; they are not mandatory source
recovery labels and never trading inputs. Regular service bars stay raw/audit
only. Closed/test/UNKNOWN sessions do not become fallback anchors silently.

## Reuse And Missing Pieces

Reuse `shadow_calendar`, `shadow_component_context`, `shadow_component_reaction`,
the frozen OI snapshot validator and append-only storage/idempotent outbox.
The existing `shadow_component_session` and its dated v4 coordinator demonstrate
kernel/session behavior but are NOT a Gateway V1 multi-session worker. Their
v4 `source_proof`, process pins and 2048-row bounds must not be presented as V1
source qualification. Do not fabricate old v4 proof attributes in a new BarEvent.

The V1 worker should consume the accepted read-only Adapter's durable input
prefix and typed witnesses/outcomes. Add a narrow V1-facing component session
coordinator and separately versioned plan/admission/worker identity. Preserve
the approved R2a two-arm worker's serialized contract and implementation; do not
rename shared-context AA/BB to AB or silently extend that approved experiment.

## Work Packages

1. Freeze three-arm experiment/config/calendar/cost identities and reference
   fixtures. Pin artifact hashes; maintain separate CURRENT live baseline for
   eventual execution comparison. The three price/OI arms are not that baseline.
2. Implement a typed V1 dependency view over original accepted input IDs,
   receipt/publication/durability clocks, original source envelopes and fixed
   ledger frontier. Freeze MR A and BO A/B separately at the reviewed cutoff.
   Audit both selected inputs and selection frontier, not only equal daily OHLC.
3. Add a multi-day coordinator with explicit dated campaign/retention budget.
   Keep raw collection alive through normal reconnect/gaps; one bad day becomes
   incomplete/not-admitted, not an endless process stop. G1 next-day recovery
   never erases D1 or promotes it back to clean. No auto reset/trim/generation.
4. Preserve a single staged/committed transition across all three arms, stable
   outbox IDs and exact restart checkpoints. At Finalize, recheck durable
   pre-cutoff consumed-field revisions against the fixed original ledger view,
   including PAUSE and restart, as accepted in G2. Post-Finalize revisions get
   analytical review flags, never economic/action rewrites.
5. Freeze a verified OI snapshot once for the OI arm, with original qualified
   date, receipt/durable clocks and hashes. Missing/invalid OI disables only new
   OI-arm BO. Price collection and AA/AB proceed; MR/exits stay operational.
   Valid nondecreasing OI is a valid input with gate=false. Price common-clean
   counts and valid-OI common-clean counts are separate, not retroactively filled.
6. Qualify native Linux, owned Redis, sandbox/ACL/prefix recovery and campaign
   performance for this NEW worker/artifact. Submit a focused integration review,
   not a repeat review of unchanged Gateway V1/R2a source. Install/admit only
   after its own explicit operator GO.

## Acceptance And Boundaries

Mandatory tests: independent Monday MR-A/BO-B selections; working-Saturday and
weekday-DSVD calendar fixtures; optional 09:50 present/absent; test/closed dates;
source service rows excluded from regular model state; no fallback over unknown
required anchors; full original H/L and terminal C dependency masks; common MR
priority; pending ownership; stop/take/time ordering; BO observation while MR
owns the slot; terminal no-overnight; future-erasure and unrelated O/V revision
controls; pre-cutoff conflict at Finalize through PAUSE/restart; immutable
committed summaries; source reconnect/new process identity/old prefix mutations;
transport gaps/revisions without fabricated Live provenance; stable outbox IDs.

Compare signal/event/trade AND expected state traces against frozen AA/AB/OI
reference, with counts, reasons, prices/costs, anchors/scale, counters, suppressed
signals and pending owner. Isolated role ACL must reject XADD/EVAL/foreign keys;
no broker credentials/client, Runtime constructor or order publisher may exist
in the worker. Real-source terminal/NTP/receipt qualification is not conferred
by kernel test fixtures or a durable local barrier alone.

Freshness integration decision: inherited component Session Spec caps execution
lag at 300 seconds, whereas R2a's ordinary upper bound is 360. Preserve the
stricter component limit until separately approved; do not widen it during
transport integration. Queue 30 s, health 45 s and terminal model 120 s remain
unchanged upper bounds. Collection recovery 300 s is a different source policy.

Model target: twenty common clean REGULAR sessions per price comparison, with
1/5/20 checkpoints and a dated attempt/capacity cap. No automatic GO or live
replacement. OI quality must not delay launching the two price arms after they
qualify. Existing live, old shadow, RI, source canary and USD H4/W4 are untouched.

References: [frozen engineering contract](moex-calendar-context-oi-shadow-engineering-tz-2026-11-15.md),
[existing component bridge](imoexf-component-session-bridge-contract-2026-11-16.md),
[accepted target work plan](gateway-v1-r2a-g1-target-work-plan-2026-11-28.md).
