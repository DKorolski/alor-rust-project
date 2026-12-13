# Baseline-T and B5: reviewed source deltas

This directory records the reviewed source changes separately from the deployed
lineage. The publication branch does not modify Gateway or Runtime code and is
not a merge, port, release build, or deployment instruction. The public source
and the qualified baseline differ; do not apply these patches on `main`.

| Patch | Exact parent | Qualified result |
|---|---|---|
| [Baseline-T Gateway](baseline-t-gateway.patch) | `68d1cd19bffeaaceb686800554e8733161fbb097` | `7e86163ca34cdf4f678c59d991bace3e024c3a50` |
| [USDRUBF H4/W4 Runtime](b5-usdrubf-runtime.patch) | `7e86163ca34cdf4f678c59d991bace3e024c3a50` | `7de4c18d25191ac8523b711ca0301c2612d73529` |

The patches include only Gateway/Runtime source, focused tests, fixture
configurations, and B5 reference tools. They omit historical reports, broker
data, credential files, infrastructure details, and release archives.
The commit identities refer to the original reviewed lineage, not to commits
published on this branch. Reproduce in a separate worktree of that lineage,
using the exact parent and its dependency lock.

## Gateway contract

Baseline-T is off by default. When enabled with validated dated session ends,
it can publish the last observed real M10 bar through the existing downstream
path. It does not construct a candle or rewrite OHLCV. Terminal proof requires
an explicit positive bars ACK for the current subscription GUID and epoch;
the receive path accepts ACK after DATA, but DATA alone is not ACK. An explicit
negative ACK blocks that subscription. A fallback does not advance the
ordinary watermark. Terminal-specific uncertain writes are reconciled without
blind duplicates; shared Redis outages retain the ordinary retry contract.

On the Gateway parent, check the patch before applying it, then use an isolated
Redis and fixture broker path for `terminal_redis` and `ws_integration`
integration tests. Never run the fixtures against a live stream.

## Model and observation contract

B5 binds the frozen Previous-day07 H4/W4 Engine in two independent policies:
`weekday_only` and `weekend_context_no_trades`. The latter may use eligible
explicit weekend sessions as context but does not trade them. The 07:00 MSK
cutoff and actual terminal requirement apply. The 23:30 ban is for new BO
entries, not for eligible exits. Build the candidate with feature
`b5-release` so checkpoint JSON preserves exact floating-point values.
Run the `b5_` Runtime regressions on the exact candidate lineage. The optional
Python/Rust reference comparison requires the separately qualified frozen
bundle; the bundle and its market data are not included here.

Use independent consumer groups, credentials, checkpoints and journals. The
isolated research layout reads the original stream using bounded, inclusive
XRANGE batches, retaining source IDs and exact payloads. Loss or mismatch of
the retained anchor is a hold, not a resync by jumping forward. Checkpoint
persist precedes XACK. Track actual research append receipts independently of
the source Redis IDs; an unknown receipt does not prove timely availability.

Only the copier may reach the source network, and only with its read-only
role. Models get no broker credentials or command-stream write authority.
Keep both sets of model economics separate and compare the intersection of
eligible sessions. `paper_execution` remains null; a historical next-open
price is not a realizable fill. An operations change requires separate
authorization and qualification.
