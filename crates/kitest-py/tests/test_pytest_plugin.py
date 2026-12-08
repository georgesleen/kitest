"""Tests for the kitest.pytest_plugin fixtures and capture saving."""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

RC_TEST = """\
import kitest

NETLIST = '''
* RC lowpass
R1 in out 1k
C1 out 0 1u
'''

def test_pass(ng, save_capture):
    tr = ng.run_tran(
        NETLIST,
        [kitest.TranSource.pulse("in", kitest.Pulse.step(low=0.0, high=5.0))],
        kitest.Tran(step=100e-6, stop=10e-3),
    )
    check = tr.node("out").settles_to(5.0, kitest.Tolerance.abs(0.1), window=1e-3)
    cap = tr.capture("rc_pass")
    cap.expect("out", check)
    save_capture(cap, "rc_pass")
    assert check

def test_fail(ng, save_capture):
    tr = ng.run_tran(
        NETLIST,
        [kitest.TranSource.pulse("in", kitest.Pulse.step(low=0.0, high=5.0))],
        kitest.Tran(step=100e-6, stop=10e-3),
    )
    check = tr.node("out").settles_to(1.0, kitest.Tolerance.abs(0.1), window=1e-3)
    cap = tr.capture("rc_fail")
    cap.expect("out", check)
    save_capture(cap, "rc_fail")
    assert check
"""


def _run_pytest(test_file: Path, captures_dir: Path, *extra: str) -> subprocess.CompletedProcess[str]:
    env = dict(os.environ)
    return subprocess.run(
        [
            sys.executable,
            "-m",
            "pytest",
            "-p",
            "kitest.pytest_plugin",
            f"--captures-dir={captures_dir}",
            str(test_file),
            *extra,
        ],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )


def test_plugin_saves_only_on_failure_by_default(tmp_path: Path) -> None:
    test_file = tmp_path / "test_sample.py"
    test_file.write_text(RC_TEST)
    captures = tmp_path / "captures"

    result = _run_pytest(test_file, captures, "-k", "test_pass")
    assert result.returncode == 0, result.stdout + result.stderr
    assert not captures.exists()

    result = _run_pytest(test_file, captures, "-k", "test_fail")
    assert result.returncode != 0
    assert (captures / "rc_fail.kitest.json").is_file()


def test_plugin_saves_on_pass_with_flag(tmp_path: Path) -> None:
    test_file = tmp_path / "test_sample.py"
    test_file.write_text(RC_TEST)
    captures = tmp_path / "captures"

    result = _run_pytest(test_file, captures, "-k", "test_pass", "--captures")
    assert result.returncode == 0, result.stdout + result.stderr
    assert (captures / "rc_pass.kitest.json").is_file()
