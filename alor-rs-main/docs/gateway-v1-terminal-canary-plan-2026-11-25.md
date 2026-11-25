# Gateway V1 Terminal-Bar Canary Plan

Date: 2026-11-25.
Status: architecture agreed; local opt-in implementation candidate prepared in
`feat/gateway-v1-terminal-20261125`. NOT deployed or approved for live use.
See the [implementation and remaining gates](gateway-v1-terminal-implementation-2026-11-25.md).
`gateway_v1` is the candidate release name, not a production-ready image claim.

R0 review held source-only startup. The [R1 response](gateway-v1-r1-review-response-2026-11-25.md)
and [checklist](gateway-v1-r1-canary-checklist-2026-11-25.md) supersede any reading
of local R0 tests as deployment permission. R1/native/target review remains separate.

## Decision

Qualify the next gateway version alongside the unchanged production gateways.
Use its isolated market-data output for the new shadow models after source
verification. Do not add terminal-bar finalization to numerical model code.

```text
ALOR WS -> existing gateways -> existing Redis streams -> live / legacy shadows
        -> gateway_v1 canary -> isolated Redis streams -> new shadow readers
```

The canary runs the FULL common gateway release without a connected strategy
runtime or embedded strategy. Preserve account subscriptions, normal readiness,
CWS authorization, action-scoped execution code and the command consumer. Use a
fresh dedicated Redis instance/volume and a new empty command namespace with no
authorized producer. No strategy intents are fed to this command-capable gateway.
One publisher per instrument stream can later serve multiple independent models.
Keep old gateways, old shadows and their journals as comparison controls.

This clarification supersedes the initial recommendation to require an MD-only
role for gateway_v1. That role was a stronger isolation option, not a technical
prerequisite for terminal finalization. Do not build a reduced gateway variant
merely for this canary. Existing standalone MD-only sources keep their contracts.

The existing November WS sources already reuse gateway transport components,
but they are standalone `alor_shadow_md_ws` adapters, not the ordinary gateway
runner with an enabled terminal feature. Their working finalizer is reusable;
their entire source/admission protocol is not a prerequisite for model signals.

## Why This Line

The deployed legacy topology is gateway -> Redis -> independent runtime readers.
Each runtime has its own consumer group and strategy state. The ordinary router
releases the buffered candle when a greater timestamp arrives. A late ordinary
bar does not, by itself, terminate that router.

The isolated WS-source policy instead has a bounded ordinary collection deadline.
A real delayed bar can therefore stop that source even while the ordinary
gateways continue receiving the same instrument. This is separate from terminal
finalization. Do not reproduce that coupling in the shared gateway candidate.

Old `transport-only` is NOT synonymous with market-data-only: the current runner
constructs command transport, and its Supervisor constructs CWS. However,
`run_transport_only` supplies no embedded strategy, and broker order actions in
this path follow received OrderCommands. Full functionality can therefore be
qualified without strategy order flow. The safety boundary is deployment and
Redis producer isolation, not a claim that the binary cannot trade.

Merely omitting a runtime while reusing an old/live command stream is unsafe:
the command reader can claim pending entries and consume existing history.
A stream name containing `blackhole` is not an access-control mechanism.

## Responsibility Boundary

Gateway owns WS/auth/ACK, reconnect/backfill, original receipt provenance,
ordinary closed-bar publication, terminal scheduling, publication reconciliation,
source readiness and revision audit. Reuse maintained gateway components rather
than a second independently maintained transport implementation.

Numerical models own signals, session/context policy, position/overlap state and
decision journals. Their runtime may enforce input completeness/freshness and
pause model advancement, but must not finalize candles or interpret raw WS ACKs.

Keep the existing `BarEvent` quote contract and interval-BEGIN timestamps.
Terminal release does not change a 23:40 label into a 23:50 label. Instrument
calendars determine actual boundaries; weekday/weekend examples are not universal
holiday rules. Do not add compulsory signal fields to `BarEvent` for admission.
Gateway metadata can remain in a versioned envelope/health/audit contract; it must
not be fabricated from receipt time or silently stripped from stored evidence.

## WP1: Shared Gateway Integration

1. Add an opt-in terminal policy to the full gateway. Defaults preserve existing
   callers, configs, action-scoped execution and stream behavior. A new MD-only
   gateway role is not a required work package for this line.
2. Connect the existing terminal-finalizer core to the maintained MD lifecycle.
   Keep one owner of buffering/release watermarks for next-timestamp and timer
   events. Do not add a second publisher that appends terminal rows to a stream
   concurrently with the gateway.
3. Preserve ordinary next-timestamp behavior. Reuse the core without silently
   applying the standalone source's 300-second fatal collection policy. Any new
   core API/mode must be explicit and keep existing v4-source semantics unchanged.
4. Scheduled terminal release requires an actual validated buffered quote, interval end
   plus grace, current ACK/generation, recovered history, healthy WS/clock and a
   drained input prefix. Missing or uncertain data cannot manufacture a candle.
5. Reconcile durable publication before committing the terminal watermark. Cover
   timer/next-label races, reconnect, unknown XADD outcomes and process restart.
   Do not claim exactly-once delivery merely because in-memory deduplication works.
6. Keep canonical quotes immutable after acceptance. Record later price/volume
   revisions separately; never replay a model decision to hide a broker revision.
7. Preserve the full runner's CWS/account/command wiring. Terminal eligibility
   still requires real MD evidence, not CWS authorization alone. No embedded
   strategy is started. Confirm that account snapshots, existing working orders
   and reconnect events do not independently trigger place/cancel/replace actions.

Initial terminal qualification retains the existing reviewed grace and terminal
freshness bounds. A late ordinary bar is not permission to enlarge terminal bounds.
This is a gateway integration, not a strategy retune or a general event-loop rewrite.

## WP2: Lateness And Recovery

Separate collection health, transport recovery and model input admissibility.
Valid delayed ordinary data must not permanently kill collection solely because
it crosses the old adapter's collection deadline. Preserve measured original
receipt, label, close, publication time and the observed delay.

The model's approved freshness budget still applies. Within that budget, an
ordinary late bar can advance the model once after continuity checks. Outside
it, continue collection, but hold/mark the model session incomplete under an
explicit recovery policy; do not call a late historical replacement timely Live.
Missing required bars, altered accepted prefixes, invalid prices, clock faults
and uncertain publication remain visible faults, not silently skipped intervals.

Use structured safe diagnostics: reason class, symbol/label, expected close,
actual receipt/publication, applied budget, WS generation and recovery phase.
An opaque error digest alone is insufficient for routine operator triage.

## WP3: New Shadow Connection

Use a fresh dedicated Redis instance/volume, new namespaces, publisher identity,
health/audit keys and source state. Never mix two publishers into an existing
live/legacy input stream. Before startup verify command XLEN=0, no pending command
entries and no restored old command history. Do not connect live Redis, even with
a different consumer group: CGs do not isolate broker command flow.

Keep the full command consumer bound only to its empty canary command stream.
Use producer/key ACLs and deployment/network isolation so event publication and
group maintenance cannot grant command XADD rights. There must be no strategy,
job, smoke script or other authorized writer feeding that stream. Shadow readers
receive no broker token and no command-write rights. Verify these permissions in
owned Redis tests; do not probe broker order operations on the real account.

CWS authorization and account/order snapshots are expected full-gateway traffic,
not proof of an emitted order. Monitor command received/executed counters and
acks/request lineage separately. No-command observation does not certify actual
broker execution of the new build; that remains a separate later validation.

The paired numerical worker can keep its read-only XRANGE reader and durable
cursor. Replacing that reader with consumer groups is not necessary for terminal
delivery. If a CG adapter is selected, give each independent model/pair its own
group, ACK only after durable ingest and feed both arms the identical sequence.
A shared group across independent models would distribute rather than broadcast.

Define a versioned adapter/admission contract for the candidate publisher. Current
workers/launchers pin standalone-source manifest/health/version and cannot be
retargeted by changing only a stream name. Preserve original receipts, prefix
verification, frozen context, deduplication and no-historical-forward-decision
rules. Remove source-specific coupling through an explicit adapter, not by
blanket-disabling readiness or forging old `source_proof`/manifest identities.

Keep existing numerical models, parameters, costs, calendars and no-overlap rules.
RI's context worker is a separate family and needs its own compatibility check;
do not silently attach it through the IMOEXF/USDRUBF reaction launcher.

## WP4: Verification Gates

| Scenario | Required result |
| --- | --- |
| Feature off / full runner | Existing gateway/config/command tests unchanged |
| Full runner, empty command source | CWS/account recovery works; no order mutations without OrderCommand |
| Existing account position/order snapshots | No autonomous place/cancel/replace in the transport-only runner |
| Redis/producer isolation | New empty command source; forbidden XADD denied; live command history inaccessible |
| Same ordinary raw WS prefix | Old/new OHLCV, order and origin match |
| Ordinary delays 299/300/301/320 seconds | No collection death solely at old 300s; actual delay preserved |
| Consumer deadline boundary | Admission/hold follows the model budget; no silent budget expansion |
| Next-label absent at session end | One real terminal quote after boundary/grace, if evidence is healthy |
| Missing terminal / unhealthy WS / clock jump | No synthetic bar or clean-session claim |
| Reconnect/history replay | Prefix reconciled; no duplicate forward model decisions |
| Terminal timer vs next label | One accepted terminal publication |
| Append timeout / crash / restart | Durable outcome reconciled before another release |
| Late price/volume correction | Audit retained; accepted quote and frozen context unchanged |
| Weekday/weekend/holiday policies | Instrument-specific boundary, no forbidden model trades |
| Composed Redis and actual worker | Both arms receive the same bars, finish EOD, emit no broker commands |

Use deterministic clocks, owned fake WS and ephemeral Redis for fault injection.
Never inject failures or tests into service Redis/live. Build from a clean scoped
revision, excluding unrelated OI/paper/runtime edits. Pin code/config/artifact
hashes and run compatibility tests, fmt, clippy and native Linux smoke.

## WP5: Parallel Canary And Rollout

1. Record old source/container identities, input cursors and resource baseline.
2. Start one full USDRUBF gateway canary with its dedicated empty Redis and no
   strategy runtime, using the instrument with the reproduced ordinary-delay
   case. No model/live migration or broker order smoke at this step.
3. Check ordinary coverage, measured delays, recovery and a real terminal cycle.
   Then qualify IMOEXF independently; its working old source remains a control.
4. Admit fresh model generations to the candidate input after complete bootstrap
   and adapter checks. Late diagnostic sessions are not full clean sessions.
5. Review initial EOD, five sessions, then at least 20 common clean sessions.
   Record source build/policy per cohort; do not splice old/new counters or erase
   previous incomplete/failed evidence. Calendar policies require their own evidence.
6. Promotion of the common gateway to actual live order execution is a separate
   reviewed GO, flat maintenance window and rollback plan. Model promotion is a
   distinct decision; a better terminal feed does not approve different parameters.

Compare gateways by symbol/label, not Redis IDs: actual independent WS deliveries
may differ. Report ordinary coverage, OHLCV/revisions, receipt/publication lag,
duplicates, gaps, recovery and same-day terminal availability. Distinguish source
drift from model signal drift and execution-contract drift in economic reports.
The corrected terminal bar can legitimately change subsequent closing context;
that is explicit source-contract drift, not automatic parity failure or alpha.

Bound canary CPU/RAM, Redis retention, health cadence and audit growth, including
the full account/snapshot streams. No extra routine REST candle polling. Rollback
stops only new canary/readers and retains their evidence; it must not restart
live, change orders or clear shared Redis.

## Related Contracts

- [Original WS/terminal plan](shadow-ws-terminal-gateway-plan-2026-11-02.md).
- [Existing finalizer and MD-only implementation](shadow-ws-terminal-implementation-2026-11-02.md).
- [Source/admission version index](shadow-source-version-index-2026-11-09.md).
- [Current paired recovery](reaction-shadow-ws-recovery-contract-2026-11-19.md).

This document contains portable engineering decisions only. Host inventory,
account identifiers, exact incident payloads and soak economics stay private.
