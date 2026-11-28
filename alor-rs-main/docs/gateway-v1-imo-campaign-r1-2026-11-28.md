# V1 IMO Component Campaign R1

Date: 2026-11-28. New numerical worker only; NOT INSTALLED / NOT ADMITTED.
Gateway source `35a40206`, accepted USDRUBF R2a, live micro, old shadow, RI and
weekday-only canary remain unchanged. Accepted G3 is closed; this is not another
R2a load/optimization cycle or a general gateway review.

## Model Identity

`gateway_v1_imo_components` wraps the existing frozen component context/reaction
kernels. Model SHA remains
`a469365d54844879ed63108bc99d45be18ace95d261627b57a94ceb1a4c18135`.
`inspect PLAN.json` validates the plan and exports three model passports without
creating Redis/broker clients, journals or an admission. Passports include
kernel byte hashes, context policy, fixed model parameters, fills and costs.

| Arm | MR | BO | OI |
| --- | --- | --- | --- |
| IMO_AA | Author41 SHORT, regular A | Hybrid .53, regular A | off |
| IMO_AB | identical MR-A | identical BO, regular + DSVD B | off |
| IMO_AB_OI | identical MR-A | identical BO-B | lag1 negative-OI gate for NEW BO only |

Each arm owns an independent MR-first/no-overlap slot and counters. No new
strategy kind, brackets, orders, cash sharing or execution-policy changes.
Signal windows, K/stops/take, BO sixth-bar observation, next-open fills and
no-overnight kernel rules stay frozen. Quantity is one contract. `net_x2_rub`
means doubled friction on the same gross PnL, NOT quantity two.

MR and BO use independent selected previous/previous2 sessions. Regular service
rows stay raw, DSVD optional 09:50 stays eligible B context, and mandatory DSVD
source coverage starts 10:00. No DSVD entries, unknown-calendar fallback or
mixing calendar date with exchange trade date. Each campaign has an explicit
dated horizon, a goal of 20 common price-clean sessions and bounded attempts;
there is no automatic extension, reset or production promotion.

## Durable State And Publication

One new owned generation contains `input/` (the accepted read-only Adapter) and
`model/transactions`, `model/seals`. A separate exact-plan numerical admission
must precede the first cutoff. Initial create is not resume; unknown, partial,
parallel-writer and changed-plan roots are rejected without deleting evidence.
This model restriction does not restrict 24/7 gateway starts/restarts.

Each date has a fresh three-arm intraday state. Finalized summaries retain
their own states, economics and dependency masks; positions, pending actions
and entry counters are never carried into the next model date. An interrupted
day remains incomplete, including any diagnostic open model position. It never
receives a fabricated next-day fill. Complete eligible later sessions may run
when their actual source context is ready, without replacing a missing anchor
with an older convenient one.

For each transition, stage all three arms, fsync the payload/HEAD, then capture
observed payload durability and append/fsync a matching seal/HEAD. A seal binds
the transaction, effective state, clock and record eligibility. No unsealed
outbox is exposed. Restart replays original fixed source frontiers and checks
state/engine checkpoints, seals and stable outbox IDs. At most one unsealed
payload tail can receive a conservative recovered seal; its unproven economic
records are suppressed and the active day becomes incomplete. Torn interior,
hash/identity/cursor/clock faults remain a local HOLD, never a flat fallback.

Post-fsync checks keep queue 30 s, health 45 s, component processing 300 s and
terminal model 120 s independent. A deadline crossing cannot release late
economic records. Transient transport PAUSE and ordinary expiry are not a
gateway failure: the source continues, the bad date is retained, and the next
eligible date is considered. No timestamp relabelling or fabricated Live input.

A timely native terminal fact must be observed and its model proof payload
observed durable by the terminal deadline. Its matching seal must be committed
before publication; the seal attests the post-payload-fsync observation, not
the completion time of its own fsync. Learning an old timely fact on the next morning cannot
manufacture a clean date. Conversely, a previously sealed timely proof allows
Finalize after restart/PAUSE, with a current durable source view rechecking
pre-cutoff consumed H/L and terminal C revisions, including previous2 C.
The accepted proof is not discarded simply because the source is now paused.

Only sealed Finalize summaries contribute counters. Price common-clean and
valid-OI common-clean counts are separate; valid nondecreasing OI is a valid
closed gate. Missing/invalid/uncompiled OI closes only NEW OI-arm BO, never AA/AB,
MR or exits. Capture the qualified OI bytes once at daily Freeze and replay
those bytes, not an external mutable file. There is no late daily re-enable.

Later consumed-field revisions produce stable, deduplicated analytical flags
with source transaction/audit identity and receipt timing. They do not change
old actions, economics, summaries or counters. O/V-only changes do not become
HLC conflicts. A non-canonical scan cache only avoids repeated work when both
audit and finalized-day counts are unchanged; restart always rebuilds the scan.

## Qualification And Operations

Native evidence accompanies the source commit separately, with exact worker
artifact/feature/ELF hashes, model passports, paired state traces, owned Redis
ACL negatives, AOF/socket recovery, mid-session and full-process restores,
sealed counters, real wall durations and allocation/inode/RSS measurements.
Compare the actual campaign path against direct frozen kernels per bar, and
retain the independent frozen numerical-reference tests. Synthetic native
dates/receipts are zero real PIT/soak credit and do not replace natural source
night recovery or a real qualifying EOD.

The bounded qualification campaign has 22 attempts, 20 complete fixture dates,
two intentionally unqualified dates, eligible DSVD/service context, at least
3200 retained bars and 268 harmless revision controls plus a late HLC flag.
Active timings exclude idle/completed ticks. Normal release cold measurements
include complete WAL restore, retained-prefix verification and first successful
Ready/tick. Redis recovery reuses the same worker PID and generation.
The normal worker has no clock override or fixture credential route.
The owned Redis fixture waits for successful PING after AOF loading, not merely
a connected socket. Its controlled seven-second outage exceeds the worker poll
period and exercises a genuine PAUSE; it does not change any model deadline.

Keep existing 4096/2048/4096 reader bounds, 10000 raw ingress records plus 128
barriers within the 64MiB ingress byte bound, and per-log
20000/256MiB limits. Analytical flags have a 4096-record bound. Capacity review
must include source/reader retention separately, all three arms, source and
model journals/seals, output, audit/outcome indexes, blocks/inodes and RSS.
Warn before exhaustion; do not trim, rotate, reset or increase limits silently.
Source collection remains independent when the numerical observation ends.

The CLI accepts only `inspect`, explicit `create`, and `resume`. Parse the
dedicated read-only Redis connection before creating state, reject broker
credentials, reconnect after transient socket/LOADING failures, retain genuine
integrity HOLDs, and log meaningful status changes plus a bounded heartbeat.
No deployment unit, real admission file, merge or push is authorized here.
Next review is focused on this new worker, not unchanged gateway/R2a code.

References: [integration plan](imoexf-v1-component-integration-plan-2026-11-28.md),
[single-session core](gateway-v1-imo-component-core-2026-11-28.md).
