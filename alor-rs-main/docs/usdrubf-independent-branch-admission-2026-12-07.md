# USDRUBF H4/W4: Independent Branch Admission V1

Status: scoped implementation for qualification and separate deployment review.
No deployment, model reset, merge/push or live promotion is authorized by this
document. Existing mathematical kernels, model parameters and deadlines are
unchanged. This is a numerical shadow admission change, not an execution change.

## Scope And Ownership

The two frozen branches keep their original definitions:

- arm 0: `weekday_only`;
- arm 1: `weekend_context_no_trades`.

One `PairWorker`, one adapter/input WAL, one model WAL and the existing process
writer lock remain. There is no second reader, consumer group or broker client.
Regular model sessions still use 07:00..23:49; DSVD data can supply context but
cannot generate weekend model trades. The immutable plan, admission and creator
claim are not rewritten to enable the new semantics.

Only the approved USDRUBF Previous-day07 H4/W4 worker enables future independent
admission. The library default remains paired V0. H3/W4 and IMO legacy Pair do
not opt in. The separate IMO components worker is outside this patch.

## Prospective Versioning

New sessions use explicit WAL operations `freeze_independent_branches_v1` and
`skip_independent_branches_v1`. Existing `freeze` / `skip` operations always
replay with paired V0 semantics, including historic joint rejection.

Enabling V1 while a V0 day is active does not convert it. New branch fields are
absent from V0 output/summary serialization and the V0 state digest stays the
same. A mixed WAL must reconstruct every legacy output and seal unchanged.
Unknown operation versions fail closed. After a V1 operation, an old binary
cannot resume the new WAL; automatic downgrade/reset is forbidden.

`branch_context_revisions_v1` and `branch_revision_audit_v1` are sealed in the
same model WAL. Branch states, dependencies and analytical flags participate in
the new state digest, not a separate mutable snapshot.

## Freeze And Context Dependencies

Both stores receive the same canonical source prefix and the existing cutoff
receipt barrier. Each branch freezes its own context using the unchanged
`Store` selector and `NumericalSession` kernel.

Dependencies are resolved from each frozen anchor's actual canonical
`source_sequences` (with the existing bootstrap source offset):

- previous anchor: every consumed H/L, plus the final closing C;
- previous2 anchor: final closing C only;
- O/V and interior C are not selected fields;
- audit-only optional slots absent from the frozen canonical anchor are not
  dependencies.

No price tolerance is introduced. Non-extreme but consumed H/L still count.
Canonical bars are never rewritten to observed audit revisions.

The weekday branch retains the expected two preceding regular-session guard.
Its failure no longer blocks an otherwise ready weekend-context branch. The
weekend branch retains its own frozen eligibility/coverage rules; this patch
does not add an extra DSVD selection or freshness policy.

A selected-field conflict known before the 07:00 cutoff rejects only dependent
branches. A branch without a valid context has no numerical engine, pending
owner, position or economic result. Rejection is not represented as a zero-PnL
trade/day.

## Intraday, Finalize And Revisions

Only Active branches observe a canonical bar, once, in the original order.
Branch-local pending orders and virtual positions stay in separate numerical
engines. Record IDs retain the original plan/date/arm/kind/index formula.

Shared source integrity, prefix, ACK/epoch, coverage, provenance, queue age,
durability and model deadlines remain mandatory. Independent admission cannot
bypass them. A shared input failure invalidates all still-Active branches; an
already rejected branch keeps its original rejection.

`timely_ordinary_recovery` is unchanged. Forward and recovered receipts retain
their real clocks and provenance in each consuming branch's input audit.

If an audit is learned later but its original receipt is before the cutoff,
only an Active dependent branch becomes sticky Incomplete. Unaffected engines
continue, including pending exits. Finalize checks branch dependencies again,
even after restart while the source is paused.

Selected-field revisions with receipt at/after cutoff create analytical flags
only. Revisions learned after a committed Finalize never rewrite its summary,
economics, counters or clean credit. Flags are deduplicated by plan/date/arm/
audit hash and bounded; no model is called again for a revision.

At EOD each branch independently requires all expected bars, timely terminal
proof and a complete, flat numerical engine for Clean. Incomplete residual
state remains diagnostic in its sealed trace; it is not carried into the next
session. The next Freeze creates new session engines from canonical context.

## Output And Counters

V1 publishes `branches[2]` in outputs and summaries, including quality,
admission, observed bars, terminal proof, trace, input audit and economics.
The legacy top-level `traces` is null for V1; reporting must read branch traces.
Traces retain state/owner/pending and state hash; append-only records retain
events and trades. Rejected branches have null trace/economics and expose their
frozen context separately. Historical economics remain null where unavailable.

Per-branch counters are derived from sealed summaries, not independently
incremented mutable state. They include attempts, admitted/rejected/incomplete,
clean, forward-only/recovered clean, and legacy versus independent attempts.
Legacy paired results contribute their actual historical common status; they
are never retrospectively upgraded into independent successes.

One session consumes one shared campaign attempt. Existing top-level
`clean_sessions` / `economic_comparison_eligible` remain common-clean: both
branches must be Clean on the same date. Individual success cannot extend the
attempt budget or horizon, and cannot produce common credit by union of dates.

## Qualification And Migration Gate

The focused suite covers the accepted matrix: each conflict direction, both
rejected, optional/irrelevant fields, canonical non-extreme H/L, ordinary-day
numerical equivalence, shared guards, timely recovery with pending exit,
unsealed tails, partial EOD, paused-source Finalize, late audit, no duplicates,
and mixed V0/V1 WAL restart. Actual saved 07 December Freeze is replayed as a
counterfactual alongside unchanged legacy results. Synthetic/owned tests do not
create production qualifications or historical clean credit.

Before a separately approved rollout, require native Linux results and an
exact binary/source manifest, then target preflight of the existing generation:
sealed EOD, unchanged original controls/claim, original counters and WAL prefix,
Ready source, writer isolation and resource budget. Create a separate
continuity grant and release pins, preserving all original approvals.

Preferred migration is same-generation resume after EOD and before the next
Freeze. The first V1 Freeze applies only to the next prospective session.
Do not install this binary into the IMO rollout. If exact mixed-WAL continuity
cannot be proven, stop and propose a new explicit lineage without resetting
the campaign budget. Never silently create a replacement generation.

Postflight must prove actual verified Ready/first tick, prefix integrity, one
writer, historical counters and summaries unchanged, and protected processes
unchanged. Deployment requires separate owner GO; the reviewed IMO rollout
must not wait for this USD qualification.
