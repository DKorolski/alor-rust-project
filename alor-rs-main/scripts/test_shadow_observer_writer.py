import ast
import os
from pathlib import Path
import tempfile
import subprocess
import sys
import unittest
from unittest.mock import patch

import shadow_observer_writer as proof


class ProcfsWriterProof(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.proc = self.root / "proc"
        (self.proc / "sys/kernel/random").mkdir(parents=True)
        (self.proc / "sys/kernel/random/boot_id").write_text("boot-test\n")
        self.lock = self.root / "WRITER.lock"
        self.lock.touch(mode=0o600)
        self.exe = self.root / "native"
        self.exe.touch()
        self.pid = 123
        self.process(self.pid)
        info = self.lock.stat()
        self.identity = f"{os.major(info.st_dev):x}:{os.minor(info.st_dev):x}:{info.st_ino}"
        self.row = f"1: FLOCK ADVISORY WRITE {self.pid} {self.identity} 0 EOF"
        (self.proc / "locks").write_text(self.row + "\n")
        self.fd(self.pid, 3)

    def process(self, pid, ticks=456):
        folder = self.proc / str(pid)
        (folder / "fd").mkdir(parents=True)
        (folder / "fdinfo").mkdir()
        (folder / "exe").symlink_to(self.exe)
        self.process_stat(pid, ticks)

    def process_stat(self, pid, ticks):
        (self.proc / str(pid) / "stat").write_text(
            f"{pid} (native ) unusual name) S " + "0 " * 18 + str(ticks) + " 0\n")

    def fd(self, pid, number):
        folder = self.proc / str(pid)
        (folder / "fd" / str(number)).symlink_to(self.lock)
        (folder / "fdinfo" / str(number)).write_text(
            f"pos:\t0\nflags:\t0100002\nino:\t{self.lock.stat().st_ino}\nlock:\t{self.row}\n")

    def check(self):
        return proof.prove_writer(self.lock, self.pid, os.getuid(), proc_root=self.proc)

    def test_expected_writer_has_pid_fd_and_readonly_proof(self):
        before = self.lock.stat()
        result = self.check()
        self.assertTrue(result["proven"])
        self.assertEqual((result["pid"], result["start_time_ticks"], result["fds"]), (123, 456, [3]))
        self.assertFalse(result["lock_opened"] or result["lock_acquired"])
        self.assertEqual((self.lock.stat().st_ino, self.lock.stat().st_mtime_ns),
                         (before.st_ino, before.st_mtime_ns))

    def test_absent_lock_owner_is_not_proven(self):
        (self.proc / "locks").write_text("")
        with self.assertRaisesRegex(proof.WriterProofError, "expected_kernel_writer"):
            self.check()

    def test_fd_alone_without_fdinfo_lock_is_not_proof(self):
        (self.proc / str(self.pid) / "fdinfo/3").write_text(f"ino:\t{self.lock.stat().st_ino}\n")
        with self.assertRaisesRegex(proof.WriterProofError, "expected_fd_lock"):
            self.check()

    def test_wrong_kernel_pid_inode_mode_and_waiter_are_rejected(self):
        for row in [self.row.replace("WRITE 123", "WRITE 321"),
                    self.row.replace(self.identity, "1:1:987"),
                    self.row.replace("WRITE", "READ"),
                    self.row.replace("FLOCK", "POSIX"),
                    self.row.replace("1:", "1: ->", 1), self.row + "\n" + self.row]:
            with self.subTest(row=row):
                (self.proc / "locks").write_text(row + "\n")
                with self.assertRaises(proof.WriterProofError):
                    self.check()

    def test_wrong_fd_inode_is_rejected(self):
        entry = self.proc / str(self.pid) / "fd/3"
        entry.unlink()
        entry.symlink_to(self.exe)
        with self.assertRaisesRegex(proof.WriterProofError, "single_writer_fds"):
            self.check()

    def test_wrong_fdinfo_inode_or_pid_is_rejected(self):
        info = self.proc / str(self.pid) / "fdinfo/3"
        original = info.read_text()
        for text in [original.replace(f"ino:\t{self.lock.stat().st_ino}", "ino:\t987"),
                     original.replace("WRITE 123", "WRITE 321")]:
            with self.subTest(text=text):
                info.write_text(text)
                with self.assertRaises(proof.WriterProofError):
                    self.check()

    def test_additional_holder_is_rejected_even_without_second_kernel_lock(self):
        self.process(124)
        self.fd(124, 9)
        with self.assertRaisesRegex(proof.WriterProofError, "single_writer_fds"):
            self.check()

    def test_duplicate_fd_of_same_process_is_reported(self):
        self.fd(123, 4)
        self.assertEqual(self.check()["fds"], [3, 4])

    def test_missing_expected_process_is_rejected(self):
        with self.assertRaises(proof.WriterProofError):
            proof.prove_writer(self.lock, 999, os.getuid(), proc_root=self.proc)

    def test_process_start_time_change_is_rejected(self):
        original = proof._snapshot
        calls = 0

        def changed(*args):
            nonlocal calls
            calls += 1
            if calls == 2:
                self.process_stat(self.pid, 457)
            return original(*args)

        with patch.object(proof, "_snapshot", side_effect=changed):
            with self.assertRaisesRegex(proof.WriterProofError, "writer_changed_during_check"):
                self.check()

    def test_process_exit_or_exec_during_check_is_rejected(self):
        original = proof._process
        count = 0

        def exited(*args):
            nonlocal count
            count += 1
            if count == 2:
                raise FileNotFoundError("process exited")
            return original(*args)

        with patch.object(proof, "_process", side_effect=exited):
            with self.assertRaises(proof.WriterProofError):
                self.check()
        count = 0

        def execed(*args):
            nonlocal count
            count += 1
            value = original(*args)
            return value if count == 1 else (value[0], (999, 999, 999))

        with patch.object(proof, "_process", side_effect=execed):
            with self.assertRaisesRegex(proof.WriterProofError, "writer_identity_changed"):
                self.check()

    def test_lock_path_replacement_during_check_is_rejected(self):
        original = proof._lock_file
        calls = 0

        def replaced(*args):
            nonlocal calls
            calls += 1
            if calls == 2:
                self.lock.rename(self.root / "old.lock")
                self.lock.touch(mode=0o600)
            return original(*args)

        with patch.object(proof, "_lock_file", side_effect=replaced):
            with self.assertRaisesRegex(proof.WriterProofError, "writer_identity_changed"):
                self.check()

    def test_procfs_missing_denied_or_malformed_is_fail_closed(self):
        with self.assertRaises(proof.WriterProofError):
            proof.prove_writer(self.lock, self.pid, os.getuid(), proc_root=self.root / "missing")
        with patch.object(Path, "read_text", side_effect=PermissionError("procfs denied")):
            with self.assertRaisesRegex(proof.WriterProofError, "PermissionError"):
                self.check()
        (self.proc / "locks").write_text("malformed")
        with self.assertRaises(proof.WriterProofError):
            self.check()

    def test_boot_change_is_rejected(self):
        original = proof._snapshot

        def rebooted(*args):
            result = original(*args)
            (self.proc / "sys/kernel/random/boot_id").write_text("new-boot")
            return result

        with patch.object(proof, "_snapshot", side_effect=rebooted):
            with self.assertRaisesRegex(proof.WriterProofError, "writer_changed"):
                self.check()

    def test_invalid_identity_symlink_and_unsafe_permissions_are_rejected(self):
        for pid, uid in [(0, os.getuid()), (True, os.getuid()), (123, -1)]:
            with self.assertRaises(proof.WriterProofError):
                proof.prove_writer(self.lock, pid, uid, proc_root=self.proc)
        link = self.root / "link.lock"
        link.symlink_to(self.lock)
        with self.assertRaisesRegex(proof.WriterProofError, "unsafe_lock_path"):
            proof.prove_writer(link, self.pid, os.getuid(), proc_root=self.proc)
        self.lock.chmod(0o666)
        with self.assertRaisesRegex(proof.WriterProofError, "unsafe_lock_owner"):
            self.check()

    def test_readonly_module_has_no_open_lock_flock_or_mutation_api(self):
        source = Path(proof.__file__).read_text()
        tree = ast.parse(source)
        forbidden = {"open", "flock", "lockf", "write_text", "write_bytes", "mkdir", "chmod",
                     "unlink", "rename", "kill", "pidfd_send_signal", "Popen", "run"}
        for node in ast.walk(tree):
            if isinstance(node, ast.Call):
                name = node.func.attr if isinstance(node.func, ast.Attribute) else getattr(node.func, "id", "")
                self.assertNotIn(name, forbidden)


@unittest.skipUnless(sys.platform == "linux", "real Linux procfs required")
class NativeWriterProof(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.lock = self.root / "WRITER.lock"
        self.lock.touch(mode=0o600)
        code = ("import fcntl,sys; f=open(sys.argv[1],'r+'); "
                "fcntl.flock(f,fcntl.LOCK_EX); print('ready',flush=True); sys.stdin.readline()")
        self.writer = subprocess.Popen([sys.executable, "-B", "-c", code, str(self.lock)],
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.addCleanup(self.finish)
        self.assertEqual(self.writer.stdout.readline().strip(), "ready")

    def finish(self):
        if self.writer.poll() is None:
            self.writer.communicate("exit\n", timeout=10)
        self.writer.stdout.close()

    def test_native_held_lock_fdinfo_and_no_lock_open(self):
        seen = []

        def audit(event, args):
            if seen is not None and event == "open" and str(args[0]) == str(self.lock):
                seen.append(args)

        sys.addaudithook(audit)
        result = proof.prove_writer(self.lock, self.writer.pid, os.getuid())
        self.assertTrue(result["proven"])
        self.assertEqual(result["pid"], self.writer.pid)
        self.assertEqual(seen, [])

    def test_native_wrong_pid_and_new_inode_are_rejected(self):
        with self.assertRaises(proof.WriterProofError):
            proof.prove_writer(self.lock, os.getpid(), os.getuid())
        self.lock.rename(self.root / "held.lock")
        self.lock.touch(mode=0o600)
        with self.assertRaises(proof.WriterProofError):
            proof.prove_writer(self.lock, self.writer.pid, os.getuid())

    def test_native_absent_writer_after_release_is_rejected(self):
        self.finish()
        with self.assertRaises(proof.WriterProofError):
            proof.prove_writer(self.lock, self.writer.pid, os.getuid())

    def test_native_writer_exit_between_samples_is_rejected(self):
        original = proof._snapshot
        calls = 0

        def exited(*args):
            nonlocal calls
            calls += 1
            if calls == 2:
                self.finish()
            return original(*args)

        with patch.object(proof, "_snapshot", side_effect=exited):
            with self.assertRaises(proof.WriterProofError):
                proof.prove_writer(self.lock, self.writer.pid, os.getuid())


if __name__ == "__main__":
    unittest.main()
