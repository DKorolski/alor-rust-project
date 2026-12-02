# Timely Intraday Recovery Admission

Status: opt-in shadow input-contract candidate. Not deployed, not owner GO.
Base: `ee1ac7b7346590952b01011fcc017e75652ad625` (qualified IMO OI reader).
Gateway V1, frozen numerical kernels, trading parameters and deadlines are unchanged.

## Incident And Scope

On 2026-12-02 both DSVD sources recovered an intraday WS reset normally.
The closed ordinary M10 labelled 11:00 MSK was immutable `history_gap` with
receipt provenance `recovery`. USD/IMO collector durability was 4/7 seconds
after the 11:10 interval end. Coverage was complete; ACK/epoch/generation and
canonical prefixes were valid. Both numerical groups nevertheless became
sticky INCOMPLETE because their input contract required `forward_complete`.

This patch changes only the common read-only adapter's numerical eligibility
and the two consumers' input audit. It does not change/relabel source frames,
reissue a decision, repair an existing generation, or change model mathematics.
The existing `BarEvent` Replay projection into frozen numerical kernels remains
unchanged; it is not source provenance. Source/WAL/audit retain HistoryGap.

## Explicit Policy

ReaderPlan gains `input_admission_policy`:

```json
{"input_admission_policy":"timely_ordinary_recovery"}
```

Absent or `forward_only` preserves the old behavior. The default is omitted
from serialization: existing plan fingerprints, accepted-input prefix hashes,
output serialization and model digests remain unchanged. Opt-in changes the
plan fingerprint and reader input-prefix chain, so an existing generation
cannot silently upgrade. New plans require separate exact pins and admission.

The new policy admits only an ordinary, non-terminal input whose original
validated envelope has all of:

- origin HistoryGap and exact receipt provenance `recovery`;
- `collection_quality=complete`, within the existing source recovery budget;
- acknowledged, matching receipt/recovery epoch and subscription generation;
- complete recovery, drained publication queue, no truncation, no missing or
  irreversible labels, valid producer sequence and required coverage bounds.

Existing regular-calendar/excluded-date guards, immutable canonical prefix,
selected-context revision checks, current Ready source/read witness, receipt
and durability queue budgets, numerical processing deadline and durable model
seal deadline all remain mandatory. Model drivers process strictly consecutive
labels; no skip/catch-up after a missed deadline is introduced.

Bootstrap, ambiguous provenance, incomplete/late recovery, stale/unready source,
unresolved gaps and HistoryGap terminal frames remain ineligible. Forward
terminal input still requires the original terminal proof and existing timely
model seals. This policy does not grant terminal qualification.

## Audit And Clean Accounting

Only opt-in plans emit `input_audit` in status, durable outputs and day summaries:

- `continuity=forward_only` or `timely_recovered`;
- forward input count, last model label and unique recovered admission entries;
- original origin/provenance, raw envelope and canonical hashes, receipt
  epoch/generation, original receipt, publication, collector receipt/durability
  and decision timestamps, plus the verified read-prefix witness.

Continuity is not a quality claim. A **complete forward-only** session requires
final Clean plus forward_only; a **complete recovered** session requires final
Clean plus timely_recovered. An Active/Incomplete session is never presented
as complete. OI-qualified credit is still independent of price-common credit.

Audit updates are deterministic parts of model transactions and state digests.
Sealed restart revalidates the prefix and preserves audit/record IDs without
numerical re-execution. An unsealed model tail remains INCOMPLETE/non-eligible,
even if its original input recovery was timely. No historical credit is repaired.
Audit history is bounded by the existing per-session model label count.

## Qualification

Targeted tests cover default/explicit-default serialization, pinned-plan
isolation, rejection cases, exact USD/IMO incident envelopes, USD's pending MR
cutoff exit, continuing IMO state with the original frozen PIT OI evidence,
sealed/unsealed restart deduplication, and unchanged full-session numerical
traces/economics for default, opt-in forward-only and opt-in recovered inputs.

```sh
cargo test -p strategy-runtime --features shadow-oi-http --lib timely_recovery
ALOR_RECOVERY_INCIDENT_CAPSULE=/private/exact-capsule.json \
ALOR_RECOVERY_LEGACY_FIXTURE_ROOT=/private/alor-timely-recovery-native/legacy \
  cargo test -p strategy-runtime --features shadow-oi-http --lib \
  timely_recovery -- --include-ignored --test-threads=1
```

The exact incident capsule is private, SHA256
`2a1472394a92bd35e3d14eacc8f623f3bca82aaf2b19c3b6081d60522eabd5e0`.
Raw bar envelopes and numerical operations are captured from immutable WALs.
Test-only health/read polls are reconstructed from recorded Ready/instance
facts; they are not claimed to be retained original wire health messages.
Counterfactual tests create only temporary local generations and never create
production qualifications. Linux qualification must use the same source tree,
native release binaries, exact capsule and owned pre-patch WAL copies; it must
not call broker/production Redis or modify an operating generation.

## Prospective Transition Proposal

Earliest candidate: **2026-12-03 at 07:00 MSK**, only after separate owner GO,
native result acceptance and exact new plan/admission/launch pins. If the
existing pre-open cutoff is missed, defer; do not weaken it or use a late start.

Keep Dec 2's generation, admissions, counters and sticky INCOMPLETE immutable.
At a separately approved between-session switch, stop only the superseded two
new numerical consumers, archive their generations and start new isolated
opt-in reader/model generations with normal historical bootstrap. Both Gateway
V1, weekday-only canary, live, old shadow, RI and OI jobs continue untouched.
Do not copy the old virtual pending position into a new trading session.

Dec 3 through Dec 30 contains **20** regular attempts, not 21. Preserve the
original plans as evidence. A replacement calendar/count plan needs explicit
owner agreement: target 20 common price-clean days in the remaining 20 slots
has no reserve. Do not silently extend the horizon or change accepted budgets.
Existing OI captures can qualify only through their unchanged calendar/model
binding; changing ReaderPlan policy alone does not rebind OI or frozen kernels.

Post-switch acceptance: Ready, correct historical context, automatic Freeze,
consecutive inputs, genuine provenance and clocks in recovery audit, no
duplicate model events/trades, timely EOD proof/seal and separately reported
forward-only/recovered clean economics. No automatic promotion follows.

Merge/push, installation and prospective admission remain unauthorized by this
development task. No G1/G2/G3 cycle or general gateway refactor is reopened.
