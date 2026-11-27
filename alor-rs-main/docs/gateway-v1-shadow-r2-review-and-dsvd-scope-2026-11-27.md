# Gateway V1 R2 Review And DSVD Scope Alignment

Date: 2026-11-27. Desk review and local regressions only. No trading-code,
gateway, source-policy, model/config, service, grant or deployment change.

Follow-up: [R2a finalization hardening](gateway-v1-shadow-pair-r2a-finalization-2026-11-27.md)
reproduces and fixes G2 locally after the reviewed `adbe005` baseline. Findings
below describe that original R2 snapshot; they do not claim native R2a or target
acceptance. G1/G3 and the independent IMOEXF component bridge remain pending.

Later local G1 composition work is tracked in
[the owned Redis qualification note](gateway-v1-g1-owned-composition-2026-11-27.md).
This original R2 disposition is retained as historical review context; new local
evidence does not qualify the old R2 binary or authorize source installation.

## Review Disposition

External review: `Gateway_V1_Shadow_Pair_R2_Review_b1603c0b2376_RU.md`.
Document SHA-256:
`8957bd3b8e09362388f6aa9c3a564d5e27b4ed2b422d687c66e898e3c6403f57`.
Reviewed executable source: `b1603c0b2376d4ea150aef335f842188afc4078fc72b0d377b9d96b76da9fa36`.
The original review ZIP and its hash remain unchanged.

Verdict is CONDITIONAL PASS for the R2 architecture and its examined experiment,
not target model attachment. Accepted: strict local availability before cutoff,
expected regular anchors, paired HOLD, R2 identity/version separation and
source/model admission separation. Source-cohort and release preparation may
proceed; actual installation/attachment still needs its own authorization.

Unclosed reviewer gates are static risks / required regression scenarios, NOT
reported production incidents:

- G1: actual owned gateway -> Redis -> adapter -> worker across a D1 source gap,
  overnight recovery and complete D2, including restart. A synthetic model-only
  interruption does not prove source recovery. Preserve D1 defects without
  poisoning all later source sessions; do not bypass reader integrity guards.
- G2: pending finalization after EOD/restart must inspect newly known consumed-
  field pre-cutoff revisions deterministically. Current `Operation::Finalize`
  checks coverage/proof/completion but not `revisions_at`; cross-day finalization
  precedes the normal intraday conflict loop. Reproduce before a minimal fix.
  Controls: post-cutoff and unused O/V changes must not block. Previously
  committed finalizations are not silently rewritten.
- G3: exact native release, actual source/calendar/ACL/UID/manifest qualification,
  dated capacity forecast, owned Redis load and restart-to-Ready measurement.
  Proposed first-campaign ceiling of 25 attempts is conditional on capacity;
  the old example's 60 attempts is not approved by this review.

No finding here authorizes replacing the accepted gateway or changing live,
old shadows, working RI or the weekday-only USDRUBF canary.

## Authoritative Model Matrix

The later three-arm IMOEXF scope is defined in
[the November 15 engineering specification](moex-calendar-context-oi-shadow-engineering-tz-2026-11-15.md),
sections 2-4, and its pinned component/OI research protocols.

For that dated calendar, A means completed REGULAR sessions; B means completed
REGULAR plus admitted DSVD. These are instrument/date classifications, NOT a
weekday-number shortcut. A working Saturday may contribute REGULAR context
without enabling weekend entries; a weekday holiday DSVD is not REGULAR.

| Experiment / Arm | MR Price Context | BO Price Context | OI |
| --- | --- | --- | --- |
| Existing USD H4/W4 `weekday_only` | A/A control's regular context | Same context | Off |
| Existing USD H4/W4 `weekend_context_no_trades` | B/B candidate's eligible weekend context | Same context | Off |
| New `IMO_AA` | A | A | Off |
| New `IMO_AB` | A | B | Off |
| New `IMO_AB_OI` | A | B | Qualified negative prior-REGULAR OI lag1; new BO only |

USD rows retain their existing frozen policy/calendar implementation. The A/A
and B/B notation does NOT upgrade that implementation into the new explicit
calendar or permit H4 -> H3 migration. Preserve H4/W4 identities, histories and
counts; research USD H3/W4 A/B is a different, deferred reference.

For IMO_AB/IMO_AB_OI, independent component snapshots include previous and
previous2 dates, H/L/C/range/return and entry/stop scales. A change in B must not
replace MR's A inputs. The common MR-first/no-overlap slot and original model
formulas/fill/EOD rules remain frozen; mixed-context results are not a sum of
independently traded MR and BO portfolios. This is Author41-short/BO053 reaction,
NOT live High180/riskgate or Author42 BO.
Its research friction is separately pinned to the component reference, not the
older R2 fee-component config. Preserve that cost/model identity at integration;
neither common asset names nor matching K values establish model equivalence.

## What R2 Actually Executes

`gateway_v1_shadow::pair::PairPlan::identities` creates exactly two policies:
`WeekdayOnly` and `WeekendContextNoTrades`. `PairDriver` calls the existing
`shadow_reaction::NumericalSession` once per policy. Each session supplies ONE
previous/previous2 pair to BOTH components. Therefore the R2 IMOEXF path compares
legacy A/A against B/B; it is NOT the later IMO_AB or IMO_AB_OI experiment.

R2 has neither a `FrozenComponents` payload nor a connection to
`shadow_component_session`. A config rename cannot create mixed contexts.
Its weekday/exclusion-based context core also is not the later dated calendar:
for example, it can skip an incomplete weekend candidate, whereas the new
calendar marks an expected missing selected DSVD as unresolved instead of
silently falling back to an older regular anchor.

This is a model-target integration gap, not evidence of a live regression or
an error in the local component model. The R2 review accepts its declared
two-policy scope; that is not acceptance of the later three-arm target.
Do not label an R2 B/B run `IMO_AB`, call it the latest candidate, or transfer
R2 numerical/performance qualification to the three-arm component driver.

## DSVD Data And Freeze Contract

1. Retain raw/audit quotes and original source IDs, publication, collector
   receipt and durability clocks. Context admission and execution admission
   are separate. No new DSVD/weekend trades or invented bars/fills.
2. Select from the reviewed instrument-specific dated calendar. Preserve calendar
   session dates separately from exchange trade dates. UNKNOWN or incomplete
   expected selected dependencies block readiness, not an older-anchor fallback.
3. Regular service labels are excluded using that calendar. A published DSVD
   09:50 M10 label is eligible B context, not an execution opportunity. It is
   optional: native ordinary DSVD coverage is 54 intervals 10:00..18:50; do not
   make 09:50 an extra mandatory recovery candle.
4. Frozen research coverage is >=44/55 ordinary DSVD bins, or >=68/84 for the
   corresponding extended holiday grid, plus the required opening/closing span.
   This is not proof of complete native source recovery. Keep those checks
   distinct and do not change thresholds based on economics.
5. Price context uses first-accepted canonical receipts with both received and
   durable timestamps strictly before the reviewed opening cutoff (07:00 for
   the canonical07 target). Freeze separately selected MR/BO dependencies once.
   Later history/revisions remain audit; they do not rerun past model decisions.
6. For synthetic Monday 2026-11-16, the existing independent fixture expects
   MR A previous=Nov13 / previous2=Nov12, while BO B previous=Nov15 /
   previous2=Nov14. Its modified Sunday 09:50 high changes BO, not MR. These
   fixture dates are not certification of the real future campaign calendar.
7. OI always uses the two selected REGULAR dates, independent of BO's DSVD price
   anchors. Qualified OI is frozen once; missing/invalid OI disables only new
   BO in IMO_AB_OI, not MR, BO observation or exits. AA/AB price comparisons
   must not be miscounted as clean OI comparisons.
8. R2 still needs a separately reviewed DSVD-capable USD source cohort and an
   IMOEXF source. The running weekday-only USD canary is not qualified for this
   role. Do not silently change its pinned policy/ACL. Source collection can
   run 24/7 independently of future model admission.

## Already Implemented, Still To Connect

`shadow_calendar`, `shadow_component_context` and `shadow_component_reaction`
implement the new dated selection and independent features/numerics.
`shadow_component_session` supplies an owned one-session three-arm transaction
bridge. Its existing local coordinator binds the older v4/source_proof source,
NOT Gateway V1 native envelopes. It is not a deployed multi-day V1 worker.

Reuse these frozen component kernels in a separately scoped V1 integration,
preserving original receipt/provenance, cutoff, terminal evidence, revision
handling, stable outbox IDs and common/per-contrast quality masks. A new typed
driver/model identity, grant, end-to-end regression and resource qualification
are required. Do not change the old two-policy pair's meaning or transplant
the v4 source guard to V1 by removing its checks. AA/AB can qualify independently
of a future OI comparison; an OI gate/capture is not needed to collect prices.

## Verification In This Check

All runs were local, release, locked/offline and library-only; no service Redis,
HTTP, VPS, source attachment or model admission was used.

| Filter | Passed | Failed | Ignored |
| --- | --- | --- | --- |
| `shadow_calendar` | 26 | 0 | 0 |
| `shadow_component_context` | 11 | 0 | 0 |
| `shadow_component_reaction` | 9 | 0 | 1 |
| `shadow_component_session` | 14 | 0 | 5 |

Total: 60 passed / 0 failed / 6 ignored. The ignored final-history export and
owned Redis coordinator integrations were not rerun. Tests include independent
MR/BO dates/scales, DSVD09:50, 54-label acceptance, extended 68/84 coverage,
missing DSVD/no fallback, calendar exceptions, OI isolation, restart/immutability
and numerical reference state/event comparisons. G1/G2 end-to-end evidence,
exact new native release and target model admission remain pending.
