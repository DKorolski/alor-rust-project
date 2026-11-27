# Gateway V1 G1: Opt-In Session Coverage Prototype

Date: 2026-11-27. Separate source worktree. LOCAL PROTOTYPE, NOT ACCEPTED RELEASE.
No VPS change, deployment, source replacement or model attachment. Existing
accepted Gateway V1/canary, live, old shadows and RI remain untouched.

Follow-up implementation: [owned Redis composition](gateway-v1-g1-owned-composition-2026-11-27.md).
The in-memory checks described below are the original source-level prototype;
the follow-up records the separate native-publication/Redis/reader/pair gate and
its limitations. Neither document grants native Linux or target admission.

## Reproduction

The actual native candidate State / Publication protocol produced D1 with one
irreversible missing M10. D1 remained diagnostic, and late historical recovery
did not insert the missing quote behind the immutable publication head.
After night resubscription, a full D2 still failed to obtain TIMELY at its
terminal boundary: the asserted result was None instead of Some(Timely).
Its historical requested prefix still included the D1 irreversible gap.

The reproduction uses native gateway code and its owned in-memory EventSink,
not hand-assigned md_recovery_complete. It is source-level evidence, NOT the
required complete gateway -> Redis -> adapter -> pair integration.

## Narrow Opt-In

`CoveragePolicy.recovery_scope` has two explicit variants:

| Value | Meaning |
| --- | --- |
| `retained_prefix` | Legacy default; required interval and historical-gap guards unchanged |
| `current_session` | New cohort only; current readiness covers the calendar date of the evidence's through label |

The new scope intersects the logical requested interval with that date's MSK
midnight before applying the existing dated coverage windows. It does not
advance a publication cursor, delete a quote, invent a bar or clear irreversible
history. Required current-session gaps, ACK, sequence, clock, queue and terminal
guards are unchanged. `requested_from_utc` still records the original logical
request; `required_from_utc` identifies the explicitly scoped coverage horizon.
The existing 32-day truncation limit applies to the required interval.

Historical D1 canonical envelopes, terminal facts and audit evidence remain
unchanged. A late D1 quote remains audit-only. D2 readiness is NOT proof of D1
completeness, and is not a model-admission grant. A model needing incomplete D1
must still HOLD; resumption after two fresh required regular sessions needs its
own composed regression. Research context eligibility is not changed.

## Compatibility And Pins

The field is omitted when serializing the legacy default. A literal old policy
JSON roundtrip checks exact byte equality, not only equivalent JSON values.
The reader has the same typed enum/field order; native coverage hashes match.
Unknown scope values fail parsing. Ordinary BarEvent and RecoveryEvidence wire
fields are unchanged; no source_proof attribute, signal formula or new strategy
kind is introduced.

The opt-in is part of the coverage hash and immutable namespace pin. Switching
an existing retained-prefix cohort to current-session, or downgrading back in
the same namespace, must fail. Only a separately reviewed source cohort may use
the new policy/binary/manifest. Never edit the running weekday-only canary's
configuration or pinned ACL/manifest to enable it.

Example fragment for a FUTURE isolated source, not an executable launch config:

```toml
[gateway_v1_coverage]
recovery_scope = "current_session"
# Complete reviewed windows/overrides, identities and resource plan still required.
```

This setting belongs to data readiness, not model A/B selection. The actual
instrument/date calendar, DSVD model policy, context cutoff and model quality
remain separate gates. Source startup/restart is still allowed 24/7.

## Local Checks

- Source protocol: D1 gap -> night resubscribe -> full D2 TIMELY, both same-process
  reconnect and restart; D1 prefix/fact unchanged and late quote audit retained.
- Negative control: a gap in D2 itself still prevents TIMELY.
- Legacy control: omitted/default retained-prefix policy keeps historical-gap
  behavior, including the existing B1 previous-session regression.
- Gateway library: 156 passed / 0 failed / 18 ignored. The candidate subset's
  26 tests are included in those 156, not additional counts.
- Reader pin/native hash compatibility test: 1 passed.
- Explicit owned Redis namespace pin probe: 1 passed. Both legacy -> scoped and
  scoped -> legacy changes in an existing cohort fail; a fresh owned namespace
  pins scoped policy idempotently. This is not the full composed G1 scenario.
- All-target clippy for gateway/runtime passed with warnings denied. The owned
  probe must set ALOR_TEST_REDIS_SERVER explicitly; the first invocation without
  it failed before any server was started and was rerun with the owned binary.

The separate source prototype is local commit `e55dcdd`. Combined preparation
commit `74e1e9c` includes deterministic G2/R2a commit `061893e`. Its repeated V1
library subset passed 46 / 0 failed / 2 ignored (346.99 seconds), with the explicit
read-only Unix-socket Redis probe separately passing 1 / 0 / 0. The focused
subsets are not extra full-suite counts. Gateway/runtime all-target clippy and
fmt/diff checks passed. This is still local verification, not a composed G1 or
native Linux release claim; old R2 benchmark results do not qualify this code.

## Required Before Attachment

1. Keep a scoped source freeze distinct from accepted gateway 8352caf and the
   reviewed R2 b160 snapshot. Include deterministic G2/R2a finalization before
   any combined worker qualification; do not deploy the older R2 model driver.
2. Repeat the locally passing owned real Redis composition on the exact native
   Linux source/release, with native publication/health,
   reader WAL and pair: D1 irreversible gap, overnight resubscribe and restart,
   complete D2 with genuine source TIMELY, retained D1 evidence and mandatory-
   anchor HOLD, then model resumption on two fresh regular anchors. Do not set
   Ready synthetically to pass this gate. The separate local follow-up covers
   both instruments, reconnect and component reconstruction, plus negative
   controls; it does not qualify an OS restart, real WS night or target source.
3. Fresh exact native Linux release, owned polling/load and end-to-end restore
   tests, dated calendar/capacity/ACL/UID/manifest preflight and explicit approval.
   Prepare separate DSVD-capable USD and IMO sources; do not mutate old sources.
4. Review this opt-in policy interpretation and resulting source artifact before
   installing a cohort. Passing these local tests is not G1 closure/model GO.

The later IMO_AA/IMO_AB/IMO_AB_OI component worker remains a separate integration.
Source current-session coverage does not turn the legacy R2 pair into A/B.
