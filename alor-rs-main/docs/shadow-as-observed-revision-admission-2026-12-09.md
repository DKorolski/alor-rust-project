# As-observed revision admission for numerical shadow campaigns

Status: scoped prospective candidate; deployment, merge/push and live promotion
require separate authorization. Gateway and numerical kernels are unchanged.

## Contract

The immutable, qualified canonical prefix is the numerical input. A later broker
revision is evidence about that input, not a replacement for it. Under the
explicit `as_observed_with_revision_audit` policy, a selected H/L/closing-C
revision is recorded without rejecting Freeze, invalidating a running model,
replaying callbacks or withholding operational clean credit.

No price tolerance, provenance relabeling, context replacement or historical
re-credit is introduced. Actual source integrity, coverage, provenance, ACK/epoch,
context readiness, receipt/durability/model deadlines, terminal proof and OI
qualification retain their existing checks. Timely ordinary recovery remains a
separate input policy. Missing OI does not block the two price-only IMO models.

The policy applies only to the USD H4/W4 independent pair and the IMO component
campaign. USD branch-local admission/state/counters remain independent. IMO
retains `canonical_source_ids_v1` masks: H/L only for consumed previous context
bars and final closing C for consumed previous/previous2 anchors. Optional slots
absent from the selected canonical context are not dependencies.

## Three Separate Results

1. Operational completeness and primary economics: the existing quality,
   independent clean counters, price-common/OI-common counters, sealed trades,
   commissions and PnL. Revisions alone do not remove this credit.
2. Selected-context revision impact: `revision_audit` reports the explicit policy,
   source transaction as-of, unique selected audit count, operational clean and
   strict revision-free eligibility. USD flags retain branch attribution and
   actual receipt clocks. New-policy IMO flags additionally identify changed
   fields and affected arms. Audit hash, canonical label, source transaction and
   original receipt time support joining the immutable original/observed data.
3. Strict revision-free analytical eligibility: `revision_analytics` is an as-of
   projection over new-policy sessions, separate from immutable Finalize. It
   provides per-arm and common eligible dates and counts. Arm economics split
   net x1 RUB into operational-clean, revision-free-clean and selected-revision
   clean cohorts. Their sums are sample-selection sensitivity, **not** a causal
   estimate or a counterfactual replay with revised prices. Common dates are
   intersections; do not sum overlapping model alternatives as a portfolio.

A revision first discovered after Finalize may remove a date from the as-of
revision-free projection. It never rewrites the sealed summary or its economics.
The as-of source watermark and immutable flags must accompany exported results.
Historical strict/unfrozen sessions are counted separately and are not silently
reclassified into the new analytical cohort. Non-clean/missing-OI arm results do
not enter qualified economic cohorts.

## Freeze-Local Versioning and Resume

No fields are added to original plans/admissions or reader identity. Opt-in is
explicit in the qualified worker environment:

```text
ALOR_SHADOW_REVISION_ADMISSION_POLICY=as_observed_with_revision_audit
```

Absent configuration means `strict_selected_context_v0`. Unknown or malformed
values fail before opening the generation. The USD opt-in also requires the
already accepted independent H4/W4 mode.

The first future Freeze records `freeze_as_observed_with_revision_audit_v1` in
the numerical WAL. The operation, not the current environment, selects replay
semantics. Historical Freeze/Observe/Finalize use their original strict rules;
optional new fields are omitted from their serialized outputs and witnesses.
Mixed strict/new WALs resume with the original headers, plans and generation.
Enabling the option during a strict session does not upgrade or reopen it.

The same-generation new-policy prefix must not run with implicit strict defaults.
The driver refuses further ticks without explicit opt-in after replaying such a
prefix. Old binaries cannot understand the new operation. There is no automatic
downgrade, reset or rollback after the first new-policy Freeze. An exceptional
manual recovery requires a separate reviewed procedure.

## Focused Qualification

The scoped tests cover:

- selected H/L/closing-C revisions of arbitrary size, canonical immutability and
  unchanged frozen context/checkpoints/trades relative to unrevised input;
- revision during running/pending state, duplicate suppression and restart;
- delayed discovery before/after Finalize without rewriting outputs or counters;
- independent USD attribution, per-arm IMO dependency masks and missing OI;
- strict/new mixed WAL and downgrade refusal;
- missing terminal/late inputs still incomplete, existing negative source and
  recovery regressions, and the OI reader compatibility regressions;
- actual owned evidence for both December 7 and 9: old strict results replay
  unchanged, while an in-memory hypothetical new Freeze is audited separately.

Actual evidence tests are ignored by default and require owned WAL copies under
`ALOR_AS_OBSERVED_OWNED_ROOT`, organized as `dec7/{usd,imo}` and `dec9/{usd,imo}`
with immutable evidence files. They must never open production generations.
Synthetic/reference runs do not issue production qualifications or clean credit.
Native qualification uses an isolated, resource-bounded Linux build directory,
without broker access or production Redis access. G1/G2/G3 are not reopened.

Legacy operational reference: `AlorUsdrubfHybridStrategy::on_bar` and
`HybridIntradayRuntimeStrategy::on_bar` return before state changes for already
processed timestamps. The existing USD `duplicate_bar_is_ignored` test includes
a changed duplicate price. This supports the first-observation/no-replay
operational principle; it is not full mathematical parity with these candidates.

## Prospective Migration Proposal

Earliest proposed effective session: December 10, 2026, following the real sealed
EOD of December 9. No action is armed by this document or by qualification.

After independent owner GO for each exact release:

1. Pin scoped source, native ELF, original plan/admission/claim, current release,
   generation, environment option and a new append-only continuity grant. Keep
   all original approvals, previous pins and historical results.
2. Before stopping anything, require the actual sealed December 9 EOD and
   recorded counters, unchanged prefix/controls, reader isolation and qualified
   anchors. The December 9 USD NotAdmitted outcome is not reopened. Do not invent
   an expected IMO EOD result before it happens. A failed precondition leaves
   that worker running.
3. Stop only the independently authorized numerical worker after EOD. Resume the
   same generation with the pinned new ELF and explicit opt-in. Do not reset,
   copy unfinished state into another generation, or start a second writer.
4. Verify actual prefix revalidation/Ready, one writer, identical historical WAL
   and summaries/counters, correct release pins, and protected fleet inventory.
   If a failure occurs after stop, preserve evidence and notify the operator;
   do not automatically downgrade or reset.
5. At the next ordinary Freeze, verify the new operation/policy, original context
   and receipt clocks, then report operational and revision-free results
   separately. Existing deadlines, campaign horizon and attempts remain fixed.

The two numerical replacements are independent and may be named as authorized
exceptions in each other's protected-inventory checks. Source gateways, live,
old shadows, RI, OI collectors, frozen kernels and execution are not restarted or
modified. No merge/push is authorized by this proposal.
