# Gateway V1 R2a/G1 Native Qualification

Date: 2026-11-27. Status: NATIVE ARTIFACT PASS; TARGET/DEPLOYMENT HOLD.
Sealed at 17:49:29 UTC / 20:49:29 MSK. This is a new qualification, not a
relabeling of R1/R2 results or permission to install, attach or admit a model.

## Exact Input

- Source commit: `35a40206c5f21442b9feeefb8ec5285ad977f762`.
- Source capsule: `b14c6e73433042957ad19e104d72dc4811f74de063aae8ed860fe557f7d71bd6`.
- 239 files, 6,045,614 bytes, exported from Git objects with per-file SHA-256.
- Cargo.lock unchanged from the previously pinned offline vendor input.
- Fresh owned target: no copied workspace artifacts, old test executables or
  zero-test invocations accepted as proof.

The input validator confirms exact Git bytes and only scoped differences from
reviewed R2. Its 24 protected strategy/runtime/CWS/WS/command-consumer files are
unchanged. A token-like-content scan found no JWT-shaped strings; this is not a
claim of a general security audit.

The installed accepted gateway/canary, live, old shadows and working RI remain
outside this qualification. No gateway runner is executed against a broker.

## Isolation

Native Linux/x86_64, pinned Rust 1.95.0 and offline vendored dependencies. The
new transient build job has a private network namespace and temporary directory,
read-only system, inaccessible home, no new privileges, one Cargo job, CPUQuota 100% (one CPU),
MemoryHigh 2560 MiB, MemoryMax 3072 MiB, no swap allowance, Nice 19 and low I/O
weight. Only its new owned root is writable outside its private temporary area.
The job has a finite two-hour lifetime; individual commands also have timeouts.
Compiler/test subprocesses receive an explicit environment without broker tokens.

Owned Redis checks use pinned local Linux/amd64 fixture images, with no pull,
no network, UID/GID 967, dropped capabilities, read-only filesystems and bounded
CPU/memory/tmpfs. The composed G1, reader and gateway checks spawn Redis only
on a fresh owned Unix socket, port 0 and persistence disabled. The full runtime
suite's older fixtures instead use loopback Redis inside their network-none
container, never a host port. Existing service Redis is not used.

The gateway test-support feature is allowed only in the test executable.
Deployable `alor_gateway_transport_runner`, `gateway_v1_shadow_reader` and
`gateway_v1_shadow_pair` were built without it; compiler artifact feature
lists are empty. Their ELF architecture, hashes and exact test executable
inventories are retained. Native host libc is glibc 2.39; the linker is GCC 13.3.

## Checks

All 13 command stages returned zero. The collector independently rechecked
nonzero executed-test counts and raw log hashes in 74 retained evidence files.
Counts below are separate invocations, not an additive unique-test total:

| Check | Required Evidence |
| --- | --- |
| Runtime library | PASS: actual 676-test Linux inventory; 649 passed / 0 failed / 27 ignored |
| Gateway library | PASS: fresh default-off 174-test inventory; 156 passed / 0 failed / 18 ignored |
| Gateway WS integration | PASS: 5 passed / 0 failed / 1 ignored against owned fakes |
| Owned G1 | PASS: 2 tests / 6 scenarios; real native publication -> Redis -> reader -> pair |
| Owned reader | PASS: 1 test; read-only ACL, native snapshot and socket-loss recovery |
| Owned gateway | PASS: 13 selected pin/publication/audit/outcome Redis regressions |
| Retained generation | PASS: 1 test covering 20 synthetic sessions per instrument, stable outbox and restore |
| Static/build | PASS: fmt, all-target clippy -D warnings and three default-off Linux/amd64 release binaries |
| Integrity | PASS: source hashes unchanged; exact native executable path/hash/inventory; protected process comparison |

G1 must retain D1's immutable bars, terminal facts and late-quote audit. A full D2
can become source TIMELY, but the pair must HOLD while D1 is a required anchor.
Only D4 resumes using complete D3/D2, with fresh inputs and flat clean EOD.
Legacy retained-prefix coverage and a gap inside D2 remain negative controls.
G2/R2a finalization regressions are included in the runtime library checks.

The first harness stopped after successful fresh compilation because it assumed
the 675-test Mac inventory. Exact name comparison established that Linux has all
675 Mac names plus the explicitly cfg(target_os="linux") process boot/start-tick
pin regression. No tests are removed. A separately hashed continuation preserves
the first log, verifies the original source/executable hashes and uses the full
676-test native inventory. The original source and initial harness are not edited.

The first full runtime invocation retained 644 passed / 5 failed / 27 ignored:
four older lifecycle tests require a loopback Redis fixture, and the SessionGap
reference test requires two committed CSV samples omitted from the code capsule.
This is not accepted as a passing suite. The unchanged native executable was
rerun in an owned network-none container with its own persistence-off Redis
and exact Git/R1-pinned CSVs mounted read-only. Generated reports use /tmp;
only known generated reports from the initial attempt were quarantined with
hashes, and all frozen source bytes were reverified. No additional tests were skipped,
host Redis used, model/reference data changed or failed logs overwritten.
The first failed full-suite raw log remains available with SHA-256
`23a7802a0e28079cec52a2df3eca034c932559184212698e8d0829d72bd019e1`.

The full fixture rerun passed 649 / 0 / 27 using the same freshly compiled
executable, with no test deletion. Its raw log SHA-256 is
`1b7dbaf053d6dc860546e5a3496432d39ea9490c7c2b04228a9baa1005c0f3f9`.
The legacy fixture is isolated in a network-none container: its loopback port
6379 is not the host's Redis and no host port is published. Both reference CSVs
are exact committed inputs with the already pinned R1 hashes.

## Retained Generation And Resources

The benchmark completed in 966.409 seconds. It uses synthetic snapshots, not
campaign-sized real-Redis polling and not observed soak days. Both instruments
retained 20 clean markers / 20 attempts, 2,663 accepted bars, 15,605 files and
unchanged summaries/outbox after restore. Duplicate output IDs were absent.

| Measurement | USDRUBF | IMOEXF |
| --- | --- | --- |
| Logical retained bytes | 40,495,089 | 37,773,372 |
| Mid-session restore after 9 clean markers | 24.095 s | 21.118 s |
| Final retained restore | 114.747 s | 96.559 s |
| Maximum fixture accept + tick | 530 ms | 977 ms |
| Model trades, weekday / weekend arms | 20 / 20 | 40 / 40 |
| Unique output IDs | 120 | 240 |

The sequential test process reported a 275,028 KiB peak RSS, not independent
simultaneous-worker peaks. Logical bytes exclude filesystem block/inode overhead;
tick timings include fixture snapshot construction. The full fixture/build job
reported a 1.8 GiB memory peak and zero swap peak in its owned systemd journal.

Functional restore PASS is not performance/admission GO. These measurements end
at restored state, not the first verified Ready poll and model tick. A roughly
115-second full restore can consume the 120-second terminal model budget and
exceed queue freshness once reading/verification are included. Do not relax
deadlines, fake Ready or count a diagnostic restart as clean. Campaign-sized
owned-Redis polling/load and process-start -> verified Ready -> first tick
remain required. Apply the reviewed <=180-second measurement target and
240-second alert/review threshold without overriding per-event admission gates.
Stagger future worker restarts; no restart loop or simultaneous load on live.

Protected container/process/service identities before and after were identical;
there were no changed continuous units or scheduled-oneshot exceptions. Available
host RAM was 5,907 -> 5,868 MiB, free disk 41.38 -> 40.25 GiB and used swap
8 -> 8 MiB. Owned Redis containers were removed; qualified artifacts and small
evidence were retained. This is a qualification resource comparison, not a full
audit of strategy positions or trading health.

## Release Identity

All three artifacts are native Linux/x86_64, freshly built from the exact input.
The qualification-only gateway feature is absent from each deployable artifact:

| Binary | SHA-256 |
| --- | --- |
| `alor_gateway_transport_runner` | `5b94974e20cc8d46397d26a839595b0e5a429ca808b63203af9426a4cb0d5384` |
| `gateway_v1_shadow_reader` | `2517b0acc78d876e6fc81a87986cf205939c2fd9938df876d81bc3f49412b73f` |
| `gateway_v1_shadow_pair` | `cf5e8319344919021f2d873c0a43be252c9d4b6a0038ca25e800bc67f765e892` |

The compressed native evidence archive SHA-256 is
`599369f87a0355a2e6477b4d86242d510ba0a5d1bcd19b9945e25b34f893250a`.
The review ZIP contains the fixed source, scoped diff, raw logs, controller/fixture
hashes, executable inventories and release manifest, not binaries/target/vendor,
real Redis data, broker credentials or journals of real trades. Heavy build and
retrospective artifacts do not belong in the engineering Git commit.

## Manifest And Review

The generated release manifest separates native artifact qualification from
target approval. It records source/tree/capsule and binary hashes, compiler and
libc, commands/counts, resource limits, fixture image IDs, restore measurements,
and protected process identities before/after. Scheduled oneshot differences
are retained and classified, never silently erased from raw comparisons.

Target config/calendar/policy/ACL/UID/AOF/lock/capacity are not yet qualified.
Their null manifest fields require an explicit reason; committed test/example
config hashes are not approval of a new source cohort. Keep:

```text
deployment_authorized=false
canary_started=false
worker_attached=false
model_admission=false
real_soak_sessions=0
live_execution=NOT_APPROVED
```

Next is external review of the combined G2/R2a and G1 opt-in interpretation,
followed by campaign-sized owned-Redis measurement and actual target preflight
before any separate installation decision. The new cohort requires an agreed
dated calendar, namespace/policy pins, ACL/UID, persistence, lock and capacity
forecast. First campaign target is 20 common clean sessions, at most 25 attempts
only if the dated row/index forecast fits; neither limit authorizes a reset,
trim, raised bounds or automatic promotion. Real clean soak sessions remain zero.

Source startup/restart remains 24/7, including
intraday history bootstrap. Model cutoff/admission and clean-session eligibility
are separate from source collection.

The tested pair is still legacy USD H4/W4 AA/BB and IMOEXF shared-context AA/BB.
This qualification does not implement or approve the independent
IMO_AA/IMO_AB/IMO_AB_OI V1 worker. The mixed MR-A / BO-B integration, target
calendar and OI policy keep their own identities, tests and approval gates.

Related engineering notes:
[local composed G1](gateway-v1-g1-owned-composition-2026-11-27.md),
[scope prototype](gateway-v1-g1-session-coverage-prototype-2026-11-27.md),
[G2/R2a finalization](gateway-v1-shadow-pair-r2a-finalization-2026-11-27.md),
[R2 review and DSVD scope](gateway-v1-shadow-r2-review-and-dsvd-scope-2026-11-27.md).
