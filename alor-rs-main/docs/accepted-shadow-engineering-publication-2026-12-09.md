# Accepted Shadow Engineering Update

This source-only publication extends the
[December 2 engineering branch](accepted-shadow-engineering-publication-2026-12-02.md).
It preserves that branch's independently qualified OI producer/reader composition
and adds the accepted numerical-shadow and read-only observer changes below.
It does not merge into the default branch, deploy binaries, change a running
service or authorize model promotion.

## Accepted Source References

| Original source | Engineering contract |
| --- | --- |
| `d4a7ab7` | [Timely ordinary recovery](gateway-v1-timely-intraday-recovery-admission-2026-12-02.md): explicit opt-in, actual HistoryGap provenance and receipt clocks, unchanged coverage/integrity/deadline/terminal checks. |
| `e139703` | [Canonical IMO dependencies](shadow-canonical-context-dependencies-2026-12-07.md): actual consumed source IDs and exact H/L/closing-C fields; absent audit-only optional slots are not dependencies. |
| `9587bd1` | [Independent USD admission](usdrubf-independent-branch-admission-2026-12-07.md): branch-local admission, state and counters, one reader/WAL/worker, common credit only on intersecting eligible dates. |
| `cad0a4f` | [Read-only observer proof](shadow-postflight-procfs-observer-fix-2026-12-08.md): procfs PID/FD/device/inode evidence without opening the writer lock for writing or acquiring it. |
| `5f74bb51` | [As-observed revision admission](shadow-as-observed-revision-admission-2026-12-09.md), including the focused pending-exit/recovery regression and branch-local trace correction from `9aa9974` and `5f74bb51`. |

These are original qualification references, not the commit identities of this
publication's cherry-picks. Their accepted native release identities remain
unchanged. A build of this combined publication has a new artifact identity and
must not silently replace any qualified executable.

## Preserved Boundaries

- Gateway V1, live micro, legacy shadows, RI, OI collectors, frozen kernels,
  trading parameters and deadlines are not changed by this update.
- Historical strict Freeze/Finalize records, WAL, generations, original controls
  and counters retain their existing semantics. New policy is prospective and
  explicitly pinned; it cannot re-credit historical rejected sessions.
- Operational clean economics and selected-context revision analytics are
  separate. The as-of revision-free cohort does not rewrite sealed results.
- Production account settings, credentials, approvals, host-specific controller
  packages, runtime journals, broker exports and retrospective economics remain
  outside the publication. Deployment authority stays with exact target pins
  and separately approved procedures, not this branch.

## Source Checks

Use the toolchain and Python requirements in the December 2 publication. From
the Rust workspace directory, focused portable checks include:

```sh
cargo fmt --all -- --check
cargo test -p strategy-runtime --lib --locked gateway_v1_shadow
python3 -B -m unittest discover -s scripts -p 'test_shadow_observer_writer.py'
```

Ignored evidence/Redis/campaign tests require their documented owned fixtures;
the commands above do not rerun native G1/G2/G3 qualification. Linux procfs and
systemd sandbox checks are not exercised on macOS. The integration tests under
`deploy/observer-procfs` additionally require the separately pinned auxiliary
controller package; they are not standalone portable repository unit tests.
Do not install that package or run general Redis tests against a production
environment just to validate this publication.
