# Accepted Shadow Engineering Sources

This publication collects reviewed Gateway V1, read-only numerical shadow and
OI input engineering sources in a separate branch. It is not a deployment,
model admission, live promotion, native artifact replacement or change to the
default branch. Existing deployment manifests remain authoritative for running
services; a repository checkout must not silently replace their pinned binaries.

## Source Lines

| Component | Reference and contract |
| --- | --- |
| Gateway V1 | R1a `8352caf`, G1 `35a40206`: opt-in terminal confirmation, durable publication, current-session coverage and natural recovery. The shared gateway and its command path are retained; source-only operation is achieved by isolated readers and absent command producers, not by removing execution support. |
| USDRUBF pair | R2a `061893e`, combined G1 lineage: read-only H4/W4 previous-day pair, weekday-only and eligible weekend context without weekend trading. Explicit immutable admission, selected-field revision checks and durable restart continuity. |
| IMOEXF components | `461db2c`: independent IMO_AA / IMO_AB / IMO_AB_OI states, frozen numerical kernels, separate MR/BO contexts, durable seals, session counters and analytical flags. Legacy AA/BB is not a substitute for the mixed-context candidate. |
| OI reader | `ee1ac7b`: bounded optional transport audit metadata, preserved raw bytes and hashes, immutable Snapshot/restart, strict model/calendar binding. |
| OI producer | Separate feature-gated TLS patch: pinned additional CA for the fixed ISS client only, bounded failure diagnostics and dated collect-only launcher. No global trust change or TLS bypass. |

Historical design and qualification notes remain dated records. Their earlier
"not deployed" or pending-review wording must not be read as a current service
inventory. Actual target pins, approval files, operational journals, broker
records, retrospective economics and host credentials are intentionally not
distributed with this engineering branch.

The read-side note for `ee1ac7b` describes that original scoped commit. The
publication also includes the independently developed TLS producer patch; this
does not retroactively change the source or ELF hashes of either qualified
artifact. Rebuilding this combined branch produces a new artifact identity and
requires its own release procedure before any service update.

## Entry Points

- `alor_gateway_transport_runner`: full gateway with explicitly enabled V1 policy.
- `gateway_v1_shadow_reader`: read-only, accepted-prefix adapter.
- `gateway_v1_shadow_pair`: durable USDRUBF pair worker.
- `gateway_v1_imo_components`: sealed multi-session component campaign worker.
- `oi_shadow_capture`, feature `shadow-oi-http`: plan, clock, non-PIT probe and
  scheduled PIT collect. A successful probe cannot create prospective credit.
- `scripts/oi_shadow_job.py`: exact immutable dated manifests, capture window,
  clock and durability checks. Each manifest retains its bounded date count;
  non-overlapping schedules can provide a campaign reserve date.

Examples under `configs/examples/gateway-v1*` are engineering templates, not
target-approved production configurations. Keep command producers isolated from
research readers, and keep price-model admission independent of OI availability.
Absent or unqualified OI follows the frozen missing-input policy; it must not
delay price-only arms or receive OI-qualified clean credit.

## Verification Boundary

Review and native qualification records for the reference source lines remain
valid for those exact artifacts. Publication does not reopen G1/G2/G3, run a new
campaign-sized load test or authorize a new native deployment. Combined-source
checks are recorded separately from historical native test counts.

Standard source checks from the workspace directory. Python scripts require
Python 3.11+ (`tomllib`); select that interpreter explicitly on older macOS hosts:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo check --workspace --all-targets --locked
python3 -B -m unittest discover -s scripts -p 'test_*.py'
```

For focused regression, use the `shadow_oi`, `gateway_v1_shadow`, gateway V1,
candidate recovery and confirmed-publication test modules. Full runtime Redis
tests require an owned isolated test environment: some legacy unit tests use
localhost Redis directly, so never point a general test run at a shared or
production Redis. Ignored qualification tests need their separately documented
owned setup and must not be represented as executed by a default test command.

Read next: [Gateway target contract](gateway-v1-r2a-g1-target-work-plan-2026-11-28.md),
[USDRUBF pair](usdrubf-v1-h4w4-r2a-admission-plan-2026-11-28.md),
[IMO campaign](gateway-v1-imo-campaign-r1-2026-11-28.md),
[OI reader continuity](oi-reader-audit-compatibility-2026-12-01.md),
[OI TLS producer](oi-shadow-tls-hardening-2026-11-24.md).
