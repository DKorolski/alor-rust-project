# Canonical Context Dependencies: IMOEXF Patch and USD Admission Proposal

Status: scoped engineering candidate, not deployment authorization.
Baseline: `d4a7ab7` (timely ordinary recovery + compatible OI reader).

## Scope

Only the IMO component coordinator's historical revision dependency mask changes.
Frozen context/reaction kernels, coverage rules, source provenance, ordinary
recovery policy, execution lateness budgets, OI reader and terminal deadlines do
not change. Gateway V1, live, legacy shadows, RI and OI collectors are untouched.
USD Pair receives diagnostic regression coverage, not a new admission policy.

## Dependency Contract

For each actually selected MR/BO component context:

- Previous session: H/L of every canonical row consumed by the frozen anchor,
  plus C of its last canonical row.
- Previous2 session: only C of its last canonical row.
- Resolve each `source_sequence` through the immutable accepted-input cache and
  verify the matching frozen `source_id`. Reject missing/mismatched identities.
- Never substitute calendar-expected labels for consumed source IDs.
- Do not add a late audit-only optional bin to the canonical anchor or replay
  the model because that bin was subsequently observed.
- A genuine revision of a consumed H/L/final C remains a conflict, including
  a non-extreme H/L revision that leaves daily OHLC unchanged.
- O/V and non-final historical C remain outside this mask. No price tolerance.
- Missing mandatory context and insufficient coverage still prevent admission.

The December 7 incident fixture contains all 15 observed IMO audit facts and the
original sealed Freeze. The calendar mask falsely selected an absent optional
Sunday 09:50 row; the canonical source-ID mask has no conflict on the same input.
This is not a change to the frozen numerical model.

## WAL Versioning and Same-Generation Continuity

Each new IMO Freeze operation explicitly records
`dependency_mask="canonical_source_ids_v1"`.

An old Freeze without that field deserializes as `expected_calendar_v0` and
reserializes without the field. Its old dependency map, output, state digest,
transaction hash and seal must therefore replay exactly. Unknown versions fail
closed. Existing active sessions retain the policy already recorded by Freeze.
There is no code path that re-freezes or upgrades a previously rejected day.

Plan/header/admission fingerprints and model hashes are unchanged. This allows
a new binary to resume the same generation **only after** owned-copy replay
proves historical prefix, seals, counters and context equality. Deployment still
needs an exact binary pin and separately approved continuity grant preserving
original plan/admission/owner grant, generation claim and release lineage.

Preferred prospective boundary: after December 7 EOD, before December 8 Freeze.
Keep the two historical clean sessions and December 7 Incomplete unchanged.
The new operation version applies to newly created future Freeze transactions.
Do not extend horizon, reset attempt counters, revise historical economics or
transfer a rejected day's virtual state. If owned-copy replay fails, do not
force a resume: prepare a new generation with explicit lineage and new owner GO.
An old binary cannot safely read a new versioned Freeze; no automatic downgrade.

The closest future session is conditional on completion of qualification,
review/owner GO and a maintenance window, not a promise to deploy by a deadline.

## USD Pair: Native Diagnostic Requirement

USD already builds its selected-field mask from actual source sequences. Its
December 7 native replay must confirm weekday anchors December 4/3 and weekend
anchors December 6/5. The Saturday final C revision is a real weekend previous2
closing dependency. It remains a conflict; absent optional audit-only rows must
not enter the USD mask. No tolerance, revision suppression or historical clean
credit is introduced.

## Separate Proposal: Independent USD Branch Admission

Not implemented or authorized by this patch. A small explicit v2 policy could
retain one reader, immutable input WAL and scheduler, but replace the shared
`Option<[NumericalSession; 2]>` admission with two branch-local slots:

1. Freeze both branches against the same cutoff/read witness. Retain each
   branch's own frozen anchors, dependency mask and admission reason.
2. Admit a branch only if its coverage, context and selected-field revision
   checks pass. An invalid weekend context does not remove a valid weekday
   engine. No synthetic engine/trade/zero-PnL is emitted for a rejected branch.
3. Keep input-prefix/identity integrity and transport/deadline guards shared.
   A shared-source failure can still invalidate both branches. A late-discovered
   pre-cutoff branch-specific conflict affects only its dependent branch.
4. Journal independent state, pending/position, next slot, quality and recovery
   audit per branch. No overlap or ownership state is shared between models.
5. Finalize per-branch economics/counters independently. Increment common-clean
   only when **both** branches meet the original complete-session requirements
   on the same date. A partial pair is diagnostic/non-common, never a zero round.
6. Preserve current paired semantics on old operations. Introduce a separately
   pinned prospective v2 admission transition, with native mixed-WAL replay or
   a new generation/explicit lineage if compatibility cannot be demonstrated.

Required future fixtures: weekday active/weekend rejected; reverse case; both
active; both rejected; branch pending exit across transport pause/restart;
late-discovered branch revision; shared-prefix failure; EOD common-clean
intersection. This proposal is not permission to change today's USD rejection.

## Focused Qualification and Release Evidence

Use only owned local/native fixtures and copied WALs. Native qualification must
include the exact saved December 7 Freeze/audits, genuine USD closing revision,
old WAL reopening with two clean sessions and today's rejection unchanged,
mixed legacy/canonical future Freeze restart, negative H/L/final-C regressions,
coverage/identity failures, recovery negatives, missing/immutable OI and ordinary
session numerical equality. Copies must not create production qualifications.

Release evidence is a separate private manifest containing exact source/base
commits, scoped diff and hashes, native ELF hashes, command logs, copied-WAL
inventory, unchanged frozen-kernel hashes, resource bounds and protected fleet
before/after. Do not commit credentials, private observation captures or broker
artifacts. Native build/test approval is not installation or model admission.

No G1/G2/G3 reopening, general refactor, merge/push or live promotion.
