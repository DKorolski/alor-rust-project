import copy
import json
from pathlib import Path
import tempfile
import time
import types
import unittest
from unittest.mock import patch

import observer
from shadow_observer_writer import WriterProofError


class ObserverIntegration(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        for folder in ["release/evidence", "config", "state/generation", "controls/evidence", "new-evidence"]:
            (self.root / folder).mkdir(parents=True)
        self.model = dict(unit="owned.service", controller="controller.service", release=str(self.root / "release"),
                          config=str(self.root / "config"), state=str(self.root / "state"),
                          new_elf_sha256="exact-elf", generation="same-generation", status_event="status",
                          kind="usd", proposal=str(self.root / "proposal.json"), eod_guard="pinned-imo-guard.py")
        self.put("release/evidence/RESULT.json", dict(new_elf_sha256="exact-elf", generation="same-generation",
                 prefix_integrity=True, actual_verified_ready=True, old_wal_prefix_unchanged=True))
        self.put("release/evidence/stopped-frontier.json", {})
        self.put("config/RELEASE_PINS.json", dict(immutable_files={}, original_claim_sha256="claim", uid=0,
                 creation_identity={"generation": "same-generation"}))
        self.put("state/GENERATION_CLAIM.json", {"generation": "same-generation"})
        self.put("config/EOD_CERTIFICATE.json", dict(finalizes_sha256="unchanged", summary_sha256="unchanged"))
        self.put("proposal.json", dict(immutable_clean_history=[], clean_history=[]))
        self.status = dict(event="status", at_utc=int(time.time()), status=dict(source=dict(state={"state":"ready"}),
            model=dict(session_attempts=3, clean_sessions=2, price_common_clean_sessions=2,
                       oi_common_clean_sessions=2, arm_clean_sessions=[2,2,2], active_session="2026-12-08",
                       next_session="2026-12-08", quality={"quality":"active"})))
        self.process = dict(MainPID="123", ActiveState="active")
        self.cert = dict(finalizes_sha256="unchanged", summary_sha256="unchanged")
        self.writer = dict(proven=True, pid=123, lock_opened=False, lock_acquired=False)
        for name, value in [("sha", lambda _: "exact-elf"), ("verify_file", None), ("inventory", {}),
                            ("unit", self.process), ("prove_writer", self.writer), ("run", None)]:
            if name == "sha":
                started = patch.object(observer, name, side_effect=value).start()
            else:
                started = patch.object(observer, name, return_value=value).start()
            setattr(self, "mock_" + name, started)
        self.addCleanup(patch.stopall)
        self.mock_run.side_effect = lambda *a: json.dumps(self.status)
        patch.object(observer.eod_guard, "certificate", return_value=self.cert).start()
        fake = types.SimpleNamespace(certificate=lambda *a: self.cert)
        patch.object(observer.importlib.util, "spec_from_file_location", return_value=types.SimpleNamespace(
            loader=types.SimpleNamespace(exec_module=lambda _: None))).start()
        patch.object(observer.importlib.util, "module_from_spec", return_value=fake).start()

    def put(self, name, value):
        (self.root / name).write_text(json.dumps(value))

    def test_corrected_active_phase_checks_both_kinds_without_mutation(self):
        for kind in ["usd", "imo"]:
            self.model["kind"] = kind
            previous = copy.deepcopy(self.status)
            result = observer.capture(self.model, active_session="2026-12-08")
            self.assertTrue(result["success"])
            self.assertEqual(result["writer_proof"], self.writer)
            self.assertEqual(result["observation_phase"], "active_session")
            self.assertEqual(previous, self.status)
        self.mock_prove_writer.assert_called_with(self.root / "state/WRITER.lock", 123, 0)

    def test_original_pre_freeze_mode_is_unchanged(self):
        self.status["status"]["model"]["active_session"] = None
        self.status["status"]["model"]["quality"] = None
        for kind in ["usd", "imo"]:
            self.model["kind"] = kind
            self.assertEqual(observer.capture(self.model)["observation_phase"], "pre_freeze")
            with self.assertRaises(RuntimeError):
                observer.capture(self.model, active_session="2026-12-08")

    def test_current_mode_does_not_accept_changed_counters_or_incomplete(self):
        for kind in ["usd", "imo"]:
            self.model["kind"] = kind
            for change in [dict(session_attempts=4), dict(active_session="2026-12-09"),
                           dict(quality={"quality":"incomplete"})]:
                original = self.status["status"]["model"]
                self.status["status"]["model"] = dict(original, **change)
                with self.assertRaises(RuntimeError):
                    observer.capture(self.model, active_session="2026-12-08")
                self.status["status"]["model"] = original

    def test_service_pid_replacement_during_capture_is_rejected(self):
        self.mock_unit.side_effect = [self.process, self.process, dict(self.process, MainPID="124")]
        with self.assertRaisesRegex(RuntimeError, "process changed"):
            observer.capture(self.model, active_session="2026-12-08")

    def test_procfs_rejection_is_not_converted_to_success(self):
        self.mock_prove_writer.side_effect = WriterProofError("procfs_unavailable")
        with self.assertRaises(WriterProofError):
            observer.capture(self.model, active_session="2026-12-08")

    def test_selected_counters_and_old_seals_still_guarded(self):
        for kind in ["usd", "imo"]:
            self.model["kind"] = kind
            self.cert["finalizes_sha256"] = self.cert["summary_sha256"] = "changed"
            with self.assertRaisesRegex(RuntimeError, "finalized outcomes"):
                observer.capture(self.model, active_session="2026-12-08")

    def test_reports_and_alerts_are_new_evidence_only(self):
        controls = self.root / "controls"
        old = controls / "evidence/morning-0620.json"
        old.write_bytes(b"original failed report\n")
        self.put("controls/ROLLOUT_MANIFEST.json", dict(files={}, joint_models={"usd":self.model},
                 authorized_peers={}, usd_peer=dict(unit="owned.service")))
        self.put("controls/OWNER_GO.json", {})
        self.put("controls/evidence/armed-protected.json", {})
        destination = self.root / "new-evidence"
        with patch.object(observer.protected, "compare", return_value={"protected_inventory_pass":True}), \
             patch.object(observer.protected, "snapshot", return_value={}), \
             patch.object(observer.subprocess, "run"):
            self.assertTrue(observer.collect(controls, "corrected-new", destination, "2026-12-08"))
            self.mock_prove_writer.side_effect = WriterProofError("procfs_denied")
            self.assertFalse(observer.collect(controls, "corrected-reject", destination, "2026-12-08"))
        self.assertEqual(old.read_bytes(), b"original failed report\n")
        self.assertEqual({p.name for p in (controls / "evidence").iterdir()},
                         {"morning-0620.json", "armed-protected.json"})
        self.assertTrue((destination / "ALERT-corrected-reject-usd.json").exists())
        with self.assertRaises(FileExistsError):
            observer.write(destination / "corrected-new.json", b"overwrite forbidden")


if __name__ == "__main__":
    unittest.main()
