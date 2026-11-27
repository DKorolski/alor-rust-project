# Gateway V1 Read-Only Shadow Adapter Design

Status: R0 input reader implemented in a separate scoped work/review line;
not deployed or model-admitted. R1 gateway acceptance does not admit the reader.
See [implementation and remaining gates](gateway-v1-shadow-adapter-r0-2026-11-26.md).

## Topology

```text
full gateway V1 -> dedicated Redis canonical bars + evidence/audit/outcomes
               -> read-only adapter / durable accepted-input journal
               -> virtual frozen baseline and approved candidate arms
               -> independent numerical state / decision / paper journals
```

Keep live and legacy shadows unchanged as controls. Both new numerical arms
must receive the same accepted sequence, including explicit completeness and
availability information. No broker credentials, order commands or transport
client capable of mutation belongs in the reader/model processes.

## Source Mapping

Keep schema-1 `Envelope<BarEvent>` and interval-BEGIN labels. Parse the optional
envelope `gateway_evidence` through an explicit versioned V1 adapter, not through
the standalone source's old manifest/proof/grant schema.

Required bindings include publisher/cohort, instrument/timeframe, binary and
policy identities, terminal and required-slot calendar, immutable prefix,
original receipt, generation, subscription epoch/GUID, provenance, producer
sequence/cutoff, canonical payload/evidence hash and terminal outcome facts.
Reject unknown or internally inconsistent contracts rather than invent defaults.

The canonical stream ID is `begin_label_ms-0`; independent old/new gateways may
use different ID conventions. Compare sources by instrument and M10 BEGIN label.
Never infer first availability/receipt from a Redis stream ID or late readback.

Forward provenance means confirmed current subscription with an observed forward
interval, not a small age of a history timestamp. Bootstrap/recovery/ambiguous
inputs can restore approved context but cannot produce retrospective prospective
decisions. `DataOrigin` alone is not the V1 admission contract.

## Cursor And Restart

An XRANGE reader is sufficient; changing to consumer groups is not required.
Durably journal accepted inputs/state before advancing the cursor. Restart
replays only to restore state; deduplicate interval identities and decision keys.
Do not append a late bar behind an accepted prefix or rewrite previously frozen
context after a broker revision.

If CGs are chosen, independent models/pairs get independent groups; ACK follows
durable ingest. A shared CG distributes work and is not broadcast. Preserve the
original experiment/generation boundaries instead of splicing old/new clean counts.

## Admission And Recovery

Validate the actual model-required context range and selected anchor sessions,
not merely the current stream head, gateway Trading readiness or EOD status.
Check ID/order/hash/receipt, declared mandatory slots, source epochs, terminal
outcomes and revision facts. Required slots must match the frozen model calendar;
the source's bounded coverage report is not full model-state parity certification.

TIMELY/LATE/MISSING/UNKNOWN are source observations, not unconditional worker
clean-day decisions. A TIMELY canonical confirmation whose proof/consumer input
arrives too late may still be unusable under the worker freshness budget. Keep
source confirmation time, evidence availability and actual durable worker ingest
time distinct. Do not backdate a paper decision to improve parity or economics.

Normal disconnect/resubscribe causes PAUSE, continuity verification, then RESUME
on the same admitted generation if mandatory inputs remain valid. Revision audit
alone does not require daily manual restart. Hold on a changed canonical prefix,
unresolved selected-context discrepancy, required gap, missing terminal outcome
or lost isolation; retain an explicit reason and affected session/class.

## Numerical And Comparison Contract

Reuse the already frozen profiles, parameters, costs, windows, no-overlap and
execution assumptions. Do not retune while changing source integration. Review
RI independently rather than silently routing it through the reaction-pair launcher.

Maintain a virtual baseline on the same V1 input as the candidates. If paper
fills are not execution-equivalent, report this explicitly. Separate source
differences, numerical state/signals, paper fills and actual live fills/costs.
Each arm has its own state/journal, with MR/BO attribution and no broker emission.

Before attachment require: source canary evidence, full selected-prefix checks,
read-only ACLs, restart/reconnect/duplicate/revision/no-lookahead regressions,
same-input frozen-profile numerical parity and separate approval of the first
generation. Starting adapter development does not require 20 sessions; starting
models or claiming clean sessions does require its own completed gates.
