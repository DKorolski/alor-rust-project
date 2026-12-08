# Shadow Postflight: read-only writer proof

## Scope

Correct only the auxiliary joint rollout observer. No Rust, numerical kernels,
Gateway V1, model plan, deadline, OI, generation, WAL or execution changes.
This is not a new admission gate or a general monitoring refactor.

The original observer calls `guardrails.writer_held()`: an `O_RDWR` open followed
by a nonblocking exclusive `flock`. Under the installed `ProtectSystem=strict`
sandbox that open fails with EROFS. Even changing it to O_RDONLY is insufficient:
an observer should never attempt to acquire the writer lock.

## Read-Only Proof

`scripts/shadow_observer_writer.py:prove_writer` performs two snapshots of:

- The existing regular, non-symlink lock path: owner, mode, device and inode.
- Expected PID, UID, process start ticks, executable device/inode and boot ID.
- `/proc/locks`: one whole-file advisory WRITE FLOCK owned by that PID.
- `/proc/<pid>/fd` and `fdinfo`: the same inode and the expected kernel lock.
- Other same-UID holders: any additional PID makes the proof inconclusive.

The snapshots must agree. Disappearance, PID reuse/exec, replaced lock inode,
missing/malformed/unavailable procfs, absent lock, foreign owner or ambiguous
FD proof fail closed as `WriterProofError`. There is no fallback to opening or
acquiring the lock, repairing state, resetting or restarting a worker.
The observer also rechecks the service MainPID after its capture.

This is sampled evidence, not an atomic process freeze or a future lease.
It does not prove that a process cannot change after the check completes.

## Exact Observer Delta

`deploy/observer-procfs/observer.patch` applies to the original observer SHA256
`b0fa402640f2327ce5d4cbd939acdc67e0938aea6eb45bc75c08273bb9e06ca8`.
It reconstructs candidate observer SHA256
`36b220c076307650cce664e7ed7f9ffb3628489e82cb71f756456f7019715f76`.
Apply the exact zero-context delta with `git apply --unidiff-zero` only to a
versioned artifact copy, never in-place to the original installed controller.

The patch replaces only the writer proof and adds a separately named corrected
evidence destination plus a phase-aware one-time capture. The old watch/morning
defaults still expect pre-Freeze counters. The corrected 08 December mode
expects the current Active session while retaining the same historical EOD
and closed-session counters. It does not silently reinterpret a failed report,
change a numerical quality flag or grant clean credit.

This remains a dated rollout postflight, not a daily health daemon. The corrected
Active-mode expectations apply to 08 December before its EOD. Do not rearm the
expired overnight timers or use those dated expectations after the next EOD.

The accepted guardrails, eod_guard and protected dependencies remain byte-exact.
The new proof is imported separately; mutable controller/lock-parent code is
neither changed nor called by the observer.

## Qualification

Local:

```sh
python3 -B -m unittest -v test_shadow_observer_writer
```

Sixteen portable regressions run locally; four real-procfs cases require Linux.
`deploy/observer-procfs/test_observer.py` adds seven integration cases against the
reconstructed candidate and unchanged pinned rollout dependencies. They cover
both kinds of campaign, phase handling, historical seals/counters, service PID
change, fail-closed procfs and separate append-only evidence/alerts.

Native qualification must use an isolated directory and transient oneshots with
the deployed sandbox: User/Group=root, ProtectSystem=strict, PrivateNetwork=yes,
PrivateTmp=yes, NoNewPrivileges=yes, ProtectProc=default, ProcSubset=all,
MemoryMax=256M, CPUQuota=10%, TasksMax=32, Nice=19, TimeoutStartSec=180.
ReadWritePaths contains only the new qualification evidence directory. Never add
the model state or original control directory to it.

Synthetic fixture locks are created and held only by qualification children.
The sandbox fixture probe reproduces EROFS for the old O_RDWR approach, then
proves that the new reader works without opening the lock. Separate cases reject
wrong PID/inode, absent writer and unavailable procfs. Audit hooks reject lock
open, flock, process control and subprocess creation inside the proof probe.

The candidate can also perform read-only postflight against real active workers.
Keep original failed reports and all original control hashes. Write a new dated
report elsewhere; compare protected process inventory before/after. Do not
launch a second native writer or replay an active generation for qualification.

## Observer-Only Update Proposal

After separate owner approval, publish a versioned auxiliary observer package
with the exact tested helper, observer and unchanged pinned dependencies. Keep
the original controller manifest, approvals, failed units/reports and expired
timers untouched. A new read-only oneshot writes exclusively to new evidence.
No numerical worker, gateway or collector restart is required. No extra write
access, reset, downgrade, merge/push, G1/G2/G3 or live promotion is part of this fix.

Actual target paths, source/release manifests, dated qualification results and
operational reports are private evidence and are not public engineering docs.
