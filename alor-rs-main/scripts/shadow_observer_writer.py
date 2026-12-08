"""Sample an existing Linux writer without opening its lock or acquiring locks."""
import os
from pathlib import Path
import stat
import time


class WriterProofError(RuntimeError):
    def __init__(self, code):
        self.code = code
        super().__init__(code)


def _require(condition, code):
    if not condition:
        raise WriterProofError(code)


def _file_id(info):
    return (os.major(info.st_dev), os.minor(info.st_dev), info.st_ino)


def _lock_file(path, uid):
    info = path.lstat()
    _require(stat.S_ISREG(info.st_mode) and path.resolve(strict=True) == path,
             "unsafe_lock_path")
    _require(info.st_uid == uid and not info.st_mode & 0o022, "unsafe_lock_owner_or_mode")
    return (_file_id(info), info.st_uid, info.st_mode)


def _process(proc, pid, uid):
    directory = proc / str(pid)
    _require(directory.stat().st_uid == uid, "process_uid_differs")
    text = (directory / "stat").read_text()
    prefix, end = text.find("("), text.rfind(")")
    _require(prefix > 0 and end > prefix and text[:prefix].strip() == str(pid),
             "invalid_process_stat")
    fields = text[end + 1:].split()
    _require(len(fields) >= 20 and fields[0] not in ("Z", "X", "x"), "process_not_live")
    _require(fields[19].isdecimal(), "invalid_process_start_time")
    return (int(fields[19]), _file_id((directory / "exe").stat()))


def _parse_lock(line):
    fields = line.split()
    waiting = len(fields) > 1 and fields[1] == "->"
    if waiting:
        fields.pop(1)
    _require(len(fields) == 8 and fields[0].endswith(":"), "invalid_kernel_lock")
    device = fields[5].split(":")
    _require(len(device) == 3, "invalid_kernel_lock_device")
    return dict(kind=fields[1], advisory=fields[2], mode=fields[3], pid=int(fields[4]),
                identity=(int(device[0], 16), int(device[1], 16), int(device[2])),
                start=fields[6], end=fields[7], waiting=waiting)


def _expected_lock(row, identity, pid):
    return (row["identity"] == identity and row["pid"] == pid
            and row["kind"] == "FLOCK" and row["advisory"] == "ADVISORY"
            and row["mode"] == "WRITE" and row["start"] == "0" and row["end"] == "EOF"
            and not row["waiting"])


def _kernel_lock(proc, identity, pid):
    rows = [_parse_lock(line) for line in (proc / "locks").read_text().splitlines() if line.strip()]
    matching = [row for row in rows if row["identity"] == identity]
    _require(len(matching) == 1 and _expected_lock(matching[0], identity, pid),
             "expected_kernel_writer_not_proven")
    return matching[0]


def _holders(proc, identity, uid, expected_pid):
    holders = {}
    for process in sorted(proc.iterdir()):
        if not process.name.isdecimal():
            continue
        try:
            if process.stat().st_uid != uid:
                continue
            entries = list((process / "fd").iterdir())
        except FileNotFoundError:
            _require(int(process.name) != expected_pid, "expected_process_disappeared")
            continue
        for entry in entries:
            try:
                info = entry.stat()
            except FileNotFoundError:
                continue
            if _file_id(info) == identity:
                holders.setdefault(int(process.name), []).append(int(entry.name))
    return {pid: sorted(fds) for pid, fds in holders.items()}


def _fd_proofs(proc, pid, fds, identity):
    results = []
    for number in fds:
        entry = proc / str(pid) / "fd" / str(number)
        _require(_file_id(entry.stat()) == identity, "writer_fd_inode_changed")
        lines = (proc / str(pid) / "fdinfo" / str(number)).read_text().splitlines()
        inode = [line.split(":", 1)[1].strip() for line in lines if line.startswith("ino:")]
        _require(inode == [str(identity[2])], "fdinfo_inode_differs")
        locks = [_parse_lock(line.split(":", 1)[1].strip()) for line in lines
                 if line.startswith("lock:")]
        _require(len(locks) == 1 and _expected_lock(locks[0], identity, pid),
                 "expected_fd_lock_not_proven")
        _require(_file_id(entry.stat()) == identity, "writer_fd_inode_changed")
        results.append(number)
    return results


def _snapshot(path, proc, pid, uid):
    lock = _lock_file(path, uid)
    process = _process(proc, pid, uid)
    kernel = _kernel_lock(proc, lock[0], pid)
    holders = _holders(proc, lock[0], uid, pid)
    _require(set(holders) == {pid} and bool(holders[pid]), "single_writer_fds_not_proven")
    fds = _fd_proofs(proc, pid, holders[pid], lock[0])
    _require(_process(proc, pid, uid) == process and _lock_file(path, uid) == lock,
             "writer_identity_changed")
    _require(_kernel_lock(proc, lock[0], pid) == kernel, "kernel_lock_changed")
    return dict(lock=lock, process=process, kernel=kernel, fds=fds)


def prove_writer(lock_path, expected_pid, expected_uid, *, proc_root=Path("/proc")):
    """Return sampled proof or fail closed; this is not an atomic freeze/lease."""
    _require(type(expected_pid) is int and expected_pid > 0
             and type(expected_uid) is int and expected_uid >= 0, "invalid_expected_identity")
    path, proc = Path(lock_path), Path(proc_root)
    _require(path.is_absolute() and proc.is_absolute(), "absolute_paths_required")
    started = time.monotonic_ns()
    try:
        boot = (proc / "sys/kernel/random/boot_id").read_text().strip()
        _require(bool(boot), "boot_identity_missing")
        first = _snapshot(path, proc, expected_pid, expected_uid)
        second = _snapshot(path, proc, expected_pid, expected_uid)
        _require(first == second and (proc / "sys/kernel/random/boot_id").read_text().strip() == boot,
                 "writer_changed_during_check")
    except (OSError, ValueError) as error:
        raise WriterProofError("procfs_or_lock_unavailable:" + type(error).__name__) from error
    major, minor, inode = first["lock"][0]
    return dict(schema="shadow_writer_procfs_proof_v1", proven=True,
                method="procfs_device_inode_pid_fd_double_sample", pid=expected_pid,
                uid=expected_uid, boot_id=boot, start_time_ticks=first["process"][0],
                device_major=major, device_minor=minor, inode=inode, fds=first["fds"],
                elapsed_ns=time.monotonic_ns() - started,
                lock_opened=False, lock_acquired=False, process_frozen=False)
