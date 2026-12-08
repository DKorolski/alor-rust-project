"""Qualification entry point; never opens a production lock or starts models."""
import argparse
import errno
import json
import os
from pathlib import Path
import sys

from shadow_observer_writer import WriterProofError, prove_writer


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--lock", required=True, type=Path)
    parser.add_argument("--pid", required=True, type=int)
    parser.add_argument("--uid", required=True, type=int)
    parser.add_argument("--expected", choices=["pass", "reject"], default="pass")
    parser.add_argument("--legacy-erofs-fixture", action="store_true")
    args = parser.parse_args()
    legacy_errno = None
    if args.legacy_erofs_fixture:
        # Only the owned synthetic fixture, never an active generation.
        if args.lock.parent.name != "readonly-fixture":
            raise RuntimeError("legacy open restricted to owned readonly-fixture")
        try:
            fd = os.open(args.lock, os.O_RDWR | os.O_NOFOLLOW)
        except OSError as error:
            legacy_errno = error.errno
        else:
            os.close(fd)
        if legacy_errno != errno.EROFS:
            raise RuntimeError("actual strict-sandbox EROFS not reproduced")

    def forbid(event, values):
        if event in ("fcntl.flock", "fcntl.lockf", "subprocess.Popen", "os.kill"):
            raise RuntimeError("forbidden side effect in observer")
        if event == "open" and str(values[0]) == str(args.lock):
            raise RuntimeError("observer must not open lock even read-only")

    sys.addaudithook(forbid)
    try:
        result = prove_writer(args.lock, args.pid, args.uid)
    except WriterProofError as error:
        if args.expected != "reject":
            raise
        result = dict(proven=False, rejection=error.code)
    else:
        if args.expected != "pass":
            raise RuntimeError("negative qualification unexpectedly passed")
    print(json.dumps(dict(status="QUALIFICATION_PASS", expected=args.expected,
                          legacy_errno=legacy_errno, proof=result)), flush=True)


if __name__ == "__main__":
    main()
