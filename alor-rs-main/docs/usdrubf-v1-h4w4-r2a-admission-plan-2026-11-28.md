# USDRUBF H4/W4 R2a: Admission Proposal

Date: 2026-11-28. Accepted source `35a40206`, Source ID `b14c6e734330`.
Status: ACTUAL TARGET PINNED, NOT ADMITTED. No model installation/start
authorization is implied. The separately accepted DSVD source-only launch
continues 24/7 and is not waiting for this admission.

## Candidate Identity

Use the accepted standalone `gateway_v1_shadow_pair` R2a worker, not a trading
runtime or broker adapter. Preserve Previous-day07 H4/W4: context and session
clock 07:00, MR horizon four hours, BO wait four hours, MR start delay zero.
Do not substitute H3/W4 or inherit unrelated live/research parameters.

Run two isolated economic arms from one accepted read-only source view:

- A `weekday_only`: MR and BO use eligible regular sessions only.
- B `weekend_context_no_trades`: both MR and BO may use eligible DSVD context;
  no entries on DSVD or excluded/test dates.

Both arms retain the frozen reaction model, costs, MR-first/no-overlap slot,
entry counters and exits. This is numerical shadow, not a bracket-execution
experiment. Price/volume, previous/previous2 anchors, counters, pending owner,
suppressed signals, terminal witness and final day quality remain auditable.
Optional DSVD 09:50 may participate where permitted by the frozen context
policy, but is not an obligatory source recovery label or an entry bar.

## Independent Gates

Source-only collection can start 24/7 after its own target preflight and
separate operator GO, before model admission. A partial first date is diagnostic;
its own timely terminal proof can qualify independently of a full model day.
Do not keep a healthy source stopped while waiting for G3 or a model cutoff.

Before requesting numerical admission require all of the following:

1. Actual new DSVD-capable cohort identity, accepted binary SHA and ABI, immutable
   root-owned release/config, independent namespace, UID, paths and writer lock.
   Weekday-only canary and existing production sources are not substitutes.
2. Actual dedicated Redis AOF/noeviction/persistence readback and ACL negatives.
   Reader cannot write, evaluate Lua, trim, acknowledge, access foreign keys or
   publish commands. Gateway cannot publish commands, including through Lua.
3. Dated source calendar, coverage/terminal policy hashes and retained prefix
   reviewed for the complete proposed campaign, including DSVD and closed dates.
   No unresolved required context gap or mutation of accepted canonical bars.
4. Own real terminal proof and natural overnight reconnect/ACK/prefix recovery.
   Historical corrections remain audit facts; assess consumed context rather
   than blocking merely because an audit row or WS generation changed.
5. G3 measured with concurrent owned Redis load and exact release bytes, full
   cold restart to verified Ready and first tick, warm recovery, polling and
   dated capacity. Synthetic fixtures do not count as prospective source days.
6. Separate owner decision for the exact final target-pinned plan, generation,
   first prospective session and admission hash before its 07:00 cutoff.

Draft shape validation is not target attestation. Keep the original unpinned
draft immutable, including its zero target-manifest hash. A separate actual
target-pinned plan now matches the deployed target manifest, native artifact,
terminal/coverage and frozen H4/W4 model hashes; native typed validation passed.
It contains no grant. False authorization, empty owner and zero issued timestamp
remain in the unsigned admission template until separate approval. Never
manufacture a usable admission just to validate configuration.

## Dated Proposal

The private proposal freezes bootstrap from 24 November, first qualifying
source terminal 30 November and a conditional first numerical date 1 December.
If prerequisite evidence or operator GO is not ready, defer the first numerical
date explicitly; do not use diagnostic late start or backdate a grant.

Source bootstrap and numerical retained view are distinct. For the proposed
1 December start, the two required preceding regular sessions are 27 and
30 November. The reader may retain from 27 November while the source collects
from 24 November. This is a bounded initial view, not ongoing context pruning.
Excluded diagnostic/test dates still consume raw source/snapshot capacity:
reserve all possible M10 labels on those dates, not zero merely because they
cannot trade or become anchors. Reforecast from actual target counts before
admission; do not silently discard raw observations to make the budget fit.

28-November readback: 407 source bars / 101 retained reader bars per source,
zero revisions and terminal outcomes at that observation. Conservative dated
projection: 3514 source / 3207 reader bars through 30 December, including all
remaining raw test slots and reserved service/headroom labels. Source warning
3277 may be reached in the full test-slot scenario; review before 3686, hard
reader snapshot bound 4096. Do not interpret a source warning as permission to
stop its accepted 24/7 collection automatically. Reforecast/review model
admission and retention first. Audit/outcome limits remain 2048/4096.

Target 20 common clean sessions, at most 22 regular-session attempts through
30 December. This horizon includes the amended 5/6 December DSVD; 28/29 November
test data is excluded. December 31 and any January continuation are NOT approved
terminal/model dates. A source can continue diagnostic collection outside the
horizon; any model extension requires a new dated calendar/capacity review.

Forecast includes bootstrap, every mandatory regular/DSVD label, optional
labels, revisions/indexes and reserved headroom. Keep existing 4096/2048/4096
snapshot limits, local transaction/byte bounds and individual timing deadlines.
Warn at 80%, plan a stop/review before 90%. Do not auto-trim/reset/extend to make
a campaign fit. Bad days can prevent achieving 20 clean sessions within 22
attempts; this is an observation outcome, not permission to extend silently.

## Startup And Observation

Only after separate admission, create the new paired generation once using the
accepted worker. Resume the same generation after transient failure; preserve
its WAL/seals/outbox. Never reset to turn an incomplete date into a clean date.
First source Ready includes current-prefix verification; it is not inferred
from a directory, a running PID or an old health response.

Keep queue 30 s, health 45 s, ordinary model 360 s and terminal model 120 s.
Source gap recovery 300 s is a separate collection policy, not a model waiver.
An incomplete session is retained and the worker recovers to the next eligible
session. Integrity/storage faults remain HOLD. Source collection continues
independently when the model reaches its attempt/clean-session budget.

Review first EOD/reconnect, then 1/5/20 common clean sessions. Count complete
eligible paired dates, not uptime, decisions or fixture markers. Deduplicate
economics by durable output identity; preserve superseded/diagnostic facts but
exclude them from clean economics. No automatic production GO after 20 sessions.

## Stop And Rollback

Model-only rollback stops only its new worker and retains state read-only;
source collection remains running. Source rollback stops only the new owned
cohort after permission and archives its identity/Redis/state without touching
existing live, RI, old shadows or weekday-only canary. Never use shared FLUSH,
wildcard deletion or a production consumer group. Installation, admission and
merge/push each require their own explicit approval.
