# Gateway V1 Pair R2a: Deterministic Finalization

Date: 2026-11-27. Local development only; no native R2a release qualification,
VPS installation, model admission, source change or promotion.

## Frozen Review Base

The reviewed R2 executable source snapshot is
`b1603c0b2376d4ea150aef335f842188afc4078fc72b0d377b9d96b76da9fa36`.
It is frozen in local commit `adbe005`, together with review/scope notes.
The original review ZIP and historical native evidence remain unchanged.

R2a addresses reviewer G2, not G1 source recovery or the separate new IMOEXF
component integration. Live, accepted gateway, old shadows, working RI and the
weekday-only canary are untouched. Model mathematics, costs, sizing, source
freshness, cutoff and terminal budgets are unchanged.

## Red And Green

The new composed regression finishes all 101 closed bars in both numerical
arms, durably commits their terminal proof, then simulates process loss BEFORE
Finalize. On the first next-day source poll it learns an audit whose original
receipt predates the frozen day's cutoff and changes consumed context H/L/C.

On R2, the exact reproduction failed: USDRUBF selected-context high revision
still yielded `economic_comparison_eligible=true` instead of false. Cross-day
Finalize precedes the normal Ready-only intraday conflict loop.

R2a checks `revisions_at(selected, view.source_transaction, day_cutoff)` inside
the deterministic `Operation::Finalize` itself, after verifying its LedgerView.
An Active day with a consumed-field conflict becomes
`Incomplete/late_selected_context_revision`, never Clean. No fresh transport
Ready is needed to inspect an already durable audit; PAUSE cannot bypass it.
Replay uses that exact stored source transaction, not a newer arbitrary view.

Unchanged behavior:

- Post-cutoff revisions and unused O/V fields do not disqualify the day.
- Frozen engine states/traces, existing output IDs and previous records remain.
- A revision learned AFTER an already committed Finalize does not silently
  rewrite the historical summary on tick or replay. Such facts require separate
  analytical review, not mutation of the original economic journal.
- Existing NotAdmitted/Incomplete reasons are preserved; the patch is not a
  retroactive repair, invented fill, reset or model re-execution.

## Version Boundary

The worker and grant are explicitly `gateway_v1_shadow_pair_r2a` and
`gateway_v1_paired_numerical_admission_r2a`. Typed plan hashes include the new
worker version. R1/R2 grants are rejected before owned-generation creation.
Use a new reviewed generation; no R2 journal migration or in-place replacement.
Reader R0 and accepted Gateway V1 wire formats are unchanged in this branch.

The generic example now has 20 clean target / at most 25 attempts, instead of
60. This is only a safer template ceiling: actual dates, rows, audits, inodes,
capacity and operator admission are still required. It does not authorize a
campaign or expand the reader's fixed bounds.

## Tests And Remaining Gates

`pair/tests/finalization.rs` tests both IMOEXF and USD, both arms, across Ready
and PAUSE, consumed high/final-close changes, unused O/V and post-cutoff controls.
It additionally checks an already committed finalization against a later audit.
Both tests passed locally (236.29 seconds). The broader R2a V1 suite passed
45 / 0 failed / 2 ignored (354.69 seconds); the explicit owned Unix-socket Redis
ACL/socket-loss test passed separately (1 / 0 / 0). The two focused tests are
already included in the 45, not extra counts. All-target clippy with warnings
denied passed. Native R2 evidence is historical and is not R2a qualification.

```sh
cargo test --release --locked --offline -p strategy-runtime --lib gateway_v1_shadow::pair::tests::finalization -- --test-threads=2
cargo test --release --locked --offline -p strategy-runtime --lib gateway_v1_shadow -- --test-threads=4
cargo clippy --locked --offline -p strategy-runtime --all-targets -- -D warnings
cargo fmt --all -- --check
```

Ignored owned-Redis and retained-generation checks are separate. Do not run the
legacy full library against a developer Redis: some helpers hard-code port6379.
Exact full/native release qualification belongs in an isolated owned environment.

G1 has its own source worktree/prototype, not a replacement accepted gateway.
Its actual gateway -> owned Redis -> adapter -> pair integration, source native
qualification, G3 target/load/calendar/capacity gates and separate operator GO
remain mandatory. The newer IMO_AA/IMO_AB/IMO_AB_OI model bridge is not supplied
by this legacy two-policy pair; its explicit integration remains separate.
