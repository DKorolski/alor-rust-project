# Gateway V1 Pair R2: Context Acceptance and Review

Date: 2026-11-27. Development/qualification only; no target installation,
reader attachment or numerical model grant. Live, existing shadows and the
accepted running Gateway V1 remain unchanged.

Post-review update, 2026-11-27: independent R2 review is CONDITIONAL PASS;
target model attachment remains HOLD. The later IMOEXF A/A, A/B and A/B+OI
contract is NOT implemented by this two-policy A/A-versus-B/B worker.
See [review disposition and DSVD scope alignment](gateway-v1-shadow-r2-review-and-dsvd-scope-2026-11-27.md)
for the separate component integration gate and the unclosed G1/G2/G3 checks.
The original reviewed ZIP/source identity and results below remain historical
evidence, not a changed or relabelled release.

## Scope

R1 native qualification applies only to snapshot
`eade52124ca0b8765c4602ae9c28ce33cd3e33018c4840f8e383c326e25b8c0d`.
It is historical evidence, NOT native qualification of this R2 change.

The composed test reproduced an R1 admission defect: the source published a
regular closing bar in time, but its collector received it at/after the next
07:00 cutoff. The unchanged context core correctly quarantined this late local
receipt, then selected older eligible anchors. R1 checked only that two anchors
existed, so it could create numerical sessions using older regular dates.

R2 adds a paired admission guard: the weekday-only arm's previous/previous2
dates must be the two expected regular dates according to the plan calendar
and exclusions. Both arms are NotAdmitted if these mandatory regular inputs
are unavailable. Source Ready does not override collector receipt/durability.
The source still collects; neither historical data nor a fictitious model fill
repairs that day. Frozen fallback candidates remain available in the context
journal for audit but are never passed to a numerical session.

This is inside the new pair driver only. No change to the shared context
selection algorithm, frozen numerical models, K/TP/SL/waits, costs, quantities,
BarEvent, accepted gateway, live registry or broker execution path.

### Explicit Version Boundary

- Model journal: `gateway_v1_shadow_pair_r2`.
- Grant: `gateway_v1_paired_numerical_admission_r2`.
- Plan fingerprint: SHA-256 of the typed `(worker_version, plan)` serialization.
- R1 grants are rejected before creating a generation. R1 model journals are
  not migrated, reset or silently reopened as R2. Use a new reviewed generation.
- The input reader stays R0. Gateway/source and numerical model admission are
  separate; this version boundary adds no gateway startup time restriction.

## Composed Evidence

The small pinned expected-context contract is
`strategy-runtime/tests/fixtures/gateway_v1_pair_context_r2.json`.
It contains synthetic dates/expectations, not live trading records.

Run the actual reader -> durable input -> context -> numerical driver path for
both IMOEXF combo and USDRUBF H4/W4:

| Case | Required Result |
| --- | --- |
| Previous regular close received at cutoff -1 second | Active; previous/previous2 = 2026-11-26 / 25 |
| Same source TIMELY close received at cutoff or +5 seconds | NotAdmitted; reject inherited 2026-11-25 / 24 fallback |
| Eligible 2026-12-05/06 weekend -> Monday 07 | Weekday arm uses Dec 4/3; weekend arm uses Dec 6/5 |
| Published DSVD 09:50 extreme | Preserved in raw and eligible context, 55 labels; no weekend executions |
| Excluded 2026-11-28/29 -> Monday 30 | Raw retained, both model arms use Nov 27/26 |
| Restart after freeze/hold | Same selected dates/hold, no duplicate decision or late context repair |

Golden dates are literal independent expectations, not calculated by the guard
under test. Full per-bar comparisons against the unchanged Rust numerical
facade remain regression evidence, not a new independent research parity claim.

### Retained-Generation Probe

The explicitly ignored `v1_pair_twenty_session_retained_generation` runs two
owned synthetic generations, USDRUBF and IMOEXF, with 20 complete session markers
each, eligible/excluded weekend context, actual model trades in both arms,
mid-session restart and full retained-WAL restart. It checks flat/pending EOD,
stable outbox IDs, unchanged summaries and continued source collection after
the model budget completes. It reports journal size/file count, callback wall
time, final restore time and RSS observation.

The fixture clock is synthetic. These are ZERO actual soak sessions and no
target model permission. Fixture construction/snapshot costs are included in
callback timings. Native measurements, intended service limits and review are
needed before declaring a target performance budget accepted.

This is not an idle-poll/Redis load benchmark. The actual reader revalidates its
bounded retained prefix every five seconds. The unchanged bounds are 4,096 bars,
2,048 audits and 4,096 terminal outcomes. With 101 weekday / 55 weekend labels,
20 clean sessions fit in the tested fixture, but 60 attempted regular sessions
are NOT guaranteed to fit in one generation. A row-budget breach is local HOLD,
not permission to trim accepted evidence or silently reopen a new generation.
The gateway continues independently. Approve campaign capacity/lifecycle and an
owned read-only poll-load probe before target attachment; do not call this an
unbounded 24/7 reader qualification.

```sh
cargo test --offline -p strategy-runtime --lib gateway_v1_shadow
cargo test --offline -p strategy-runtime --lib gateway_v1_shadow::tests::owned_redis -- --ignored
cargo clippy --offline -p strategy-runtime --all-targets -- -D warnings
cargo fmt --all -- --check
```

Do NOT use unfiltered `--include-ignored` for all V1 tests in R2: the retained
generation probe needs an explicit NEW owned output directory and is separate.

```sh
V1_PAIR_BENCH_ROOT=/absolute/new/owned/output cargo test --offline --release -p strategy-runtime --lib v1_pair_twenty_session_retained_generation -- --ignored --nocapture --test-threads=1
```

Create the output parent first. The test creates new instrument subdirectories,
refuses reuse and retains only its own synthetic journals. Never point it at
a live/old shadow generation, Redis or an unreviewed directory.

## Reviewer Gate

Independent engineering/architecture review is required BEFORE target attachment
or model GO, after local evidence and the native retained-generation report.
The source-only gateway can keep collecting independently during review.

Questions to decide explicitly:

1. Confirm local receipt/durability cutoff and fail-closed expected regular
   dates. A producer-TIMELY late collector receipt must not become a historical
   availability claim. A quarantined regular close may suppress multiple model
   days until two fresh complete regular sessions are available; do not silently
   repair that memory or choose an older anchor.
2. Confirm common paired HOLD even if the weekend arm has two eligible DSVD
   anchors. Preserve experimental comparability and the frozen 44/55 eligibility
   rule; distinguish it from native source coverage/recovery completeness.
3. Confirm R2 grant/fingerprint/journal boundaries, no automatic R1 migration,
   replay idempotency, retained evidence and supervisor behavior on integrity exit.
4. Review measured retained-generation restore/queue/RSS/disk bounds against the
   intended target limits; neither 20 synthetic markers nor unit success is GO.
5. Review the subsequent source/UID/ACL/manifest plan. The current weekday-only
   USDRUBF canary cannot be silently changed into a DSVD source. IMOEXF needs its
   own isolated V1 source. Adding an ACL user must not break pinned restart guards.
6. Confirm build provenance. The first R2 harness attempt selected an old R1
   Cargo test executable from a copied cache. Its zero-test long-run result was
   rejected, not accepted as R2 evidence. The corrected probe invalidates only
   its own workspace artifacts and requires a freshly built executable, all four
   new test names, exact nonzero test counts and R2 report versions. This does
   not change source bytes or invalidate the separate historical R1 result.

After review: scoped source freeze and exact native R2 release qualification,
target preflight and explicit attachment/model decisions. No service changes,
source policy replacement, command writer, broker credentials, trading retune
or automatic promotion are authorized by this document.

### Results

Exact R2 executable source snapshot:
`b1603c0b2376d4ea150aef335f842188afc4078fc72b0d377b9d96b76da9fa36`
(235 pinned source/fixture files). Engineering notes and launch examples have
separate hashes in the review export. No scoped commit or installation yet.

| Check | R2 Result |
| --- | --- |
| Local full library | 645 passed, 0 failed, 25 ignored |
| Local V1 reader/pair subset | 43 passed, 0 failed, 2 ignored |
| Explicit owned Unix-socket Redis ACL/loss test | 1 passed, Redis 8.0.3; no service Redis |
| Local all-target clippy / fmt / diff check | PASS |
| Native fresh executable inventory | 671 tests, four new R2 names verified |
| Native composed pair subset | 20 passed, 0 failed, 1 ignored |
| Native retained-generation benchmark | 1 passed, 0 failed; both instruments completed; not release qualification |

The subset/explicit results are not added to the full-library count. Historical
R1's 41/643 numbers are not R2 acceptance. The Mac retained probe completed
USDRUBF (66.446 s restore) but its IMOEXF run was interrupted; that incomplete
run is not a two-instrument PASS. The separate completed native report is the
two-instrument retained-generation evidence. Qualification/target/model
decisions remain distinct.

Native Linux/amd64, Rust 1.95.0, no emulation, one CPU quota and owned files only:

| Metric | USDRUBF | IMOEXF |
| --- | --- | --- |
| Synthetic complete session markers | 20 | 20 |
| Trades, weekday / weekend-context arm | 20 / 20 | 40 / 40 |
| Final retained-generation restore | 114.794 s | 95.637 s |
| Maximum fixture accept + tick | 738 ms | 907 ms |
| Generation bytes | 40,495,085 | 37,773,368 |
| Generation files | 15,605 | 15,605 |

The sequential test process observed peak RSS 275,456 KiB (269 MiB), not a
separate per-arm peak. The two-instrument test took 1,004.709 seconds. It checks
stable output IDs/summaries, mid-session and final replay, flat/pending EOD and
continued raw collection after the model budget. Its synthetic clock does not
make wall-clock restoration costs disappear or grant a real-time deadline.
Approve startup/restart and polling limits explicitly before target attachment.

Protected before/after container identities, PIDs, images, restart/OOM counters
and selected service identities were exactly equal, without dropping scheduled
job differences. Post-probe headroom: 5,894 MiB available RAM, 8 MiB swap used,
41.41 GiB free disk. No running service was installed, changed or restarted.

The engineering-only review archive is named
`alor-gateway-v1-shadow-pair-r2-review-2026-11-27-b1603c0b2376.zip`.
It includes exact source hashes, base and R2-only diffs, literal fixtures,
sanitized verification summaries, Russian review questions and a result
template. No raw WAL, private inventories, credentials, binaries, build cache,
broker ledger or actual soak economics are exported. Its SHA-256 sidecar and
`verify_package.py` validate the export. Independent review is needed now; this
is NOT a native R2 release qualification or target/model GO.
