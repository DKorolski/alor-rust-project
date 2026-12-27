# Gateway V2: Preliminary Qualification Requirements

This note records engineering requirements, not a release decision. The
deployed gateway remains the control. Selection of a V2 starting branch,
changes to production, and model promotion are out of scope.

## Market Data

- Compare the production baseline, Baseline-T, and Gateway V1 on
  equivalent inputs. When comparing Baseline-T with the control, use
  terminal-disabled and terminal-enabled configurations to separate
  baseline behavior from the terminal patch.
- Keep one canonical input per instrument and label. Audit subsequent
  broker revisions without silently rewriting accepted inputs or
  invoking the model again. Distinguish a missing producer observation
  from confirmed absence of trading.
- Measure source receipt, confirmed storage, and consumer delivery
  separately. A canonical ID that encodes a bar label is not an append
  timestamp. Record timing as unknown when evidence does not establish
  which side of a deadline the append occurred on.

### Confirmed Terminal Requirement

V2 must publish a genuine terminal candle within its publication
deadline even when earlier bars in the same session are missing or
late. Earlier-bar completeness must not gate or delay that publication.
Keep the terminal candle's own calendar, source validation, and
deduplication requirements. Do not synthesize missing candles.

Assess session completeness and model eligibility separately. Record
earlier gaps even when the terminal publication succeeds. A timely
terminal does not resolve a gap or earn clean-session credit by itself.
Qualify terminal timeliness, uniqueness, reconnect, and restart
independently of complete-session qualification.

## Execution and Recovery

- A delayed market-data feed must not block account events or prevent
  eligible risk-reducing actions. Qualify order, trade, position, and
  stop updates as well as action-scoped acknowledgments.
- Treat market-data readiness, reconciled account state, and permission
  for an individual action as distinct. Cancellation of an unfilled
  entry remainder is not equivalent to removal of protective orders.
- After an ambiguous command result, reconcile the original order, unique
  fills, remaining quantity, and protective state before issuing a
  conflicting action. Do not retry blindly or assume non-execution.

## Qualification Boundary

Continue prospective market-data observation independently from isolated
execution qualification. Compare identical scenarios and distinguish
startup readiness from loss of readiness in a running system. Include
partial fills, protective exits, delayed publication, and recovery after
restart. Runtime replay and recovery of pending exits are separate
issues from terminal publication.

No live rollout follows from this note. Selection of the implementation
baseline and approval to deploy are separate decisions after qualification.
