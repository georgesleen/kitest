"""Unit tests for keep-out fail boxes and native 2D pole-zero extraction."""

from __future__ import annotations

import json
from pathlib import Path

import kitest


RC_NETLIST = """* 1 kHz RC low-pass (fc = 1 / (2*pi*1k*159.15n) = 1000 Hz)
R1 in out 1k
C1 out 0 159.155n
"""

RLC_NETLIST = """* Underdamped 10 kHz RLC resonator (L=100uH, C=2.533uF -> f0=10kHz, R=2.5Ohm -> zeta~0.2)
R1 in n1 2.5
L1 n1 out 100u
C1 out 0 2.533u
"""


def test_keepout_fail_boxes_on_transient_capture(tmp_path: Path) -> None:
    ng = kitest.Ngspice()
    pulse = kitest.Pulse.step(low=0.0, high=5.0).delay(50e-6).rise(1e-6).width(500e-6).period(2e-3)
    tr = ng.run_tran(
        RLC_NETLIST,
        [kitest.TranSource.pulse("in", pulse)],
        kitest.Tran(step=2e-6, stop=400e-6),
    )
    sig = tr.node("out")

    # Underdamped step overshoots past 5.0 V (up to ~7.6 V) and stays above -0.1 V.
    fail_over = sig.overshoot_within(5.0, kitest.Tolerance.abs(0.5))
    assert not fail_over
    assert "exceeding" in str(fail_over)

    pass_over = sig.stays_below(9.0)
    assert pass_over

    pass_floor = sig.stays_above(-0.1)
    assert pass_floor

    fail_floor = sig.undershoot_within(5.0, kitest.Tolerance.abs(0.5), start=0.0, end=20e-6)
    assert not fail_floor

    cap = tr.capture("rlc_step")
    cap.expect("out", fail_over)
    cap.expect("out", pass_floor)
    out_file = tmp_path / "rlc_step.kitest.json"
    cap.save(str(out_file))

    saved = json.loads(out_file.read_text())
    regions = [e["region"] for e in saved["expectations"]]
    assert regions[0]["kind"] == "ceiling"
    assert abs(regions[0]["limit"] - 5.5) < 1e-9
    assert saved["expectations"][0]["passed"] is False
    assert regions[1]["kind"] == "floor"
    assert abs(regions[1]["limit"] - (-0.1)) < 1e-9
    assert saved["expectations"][1]["passed"] is True


def test_pole_zero_extraction_and_capture_on_rc_and_rlc(
    tmp_path: Path,
) -> None:
    ng = kitest.Ngspice()
    # 1. First-order RC low-pass -> single real pole at -1000 Hz.
    sp_rc = ng.run_ac(
        RC_NETLIST,
        [kitest.AcSupply("in").magnitude(1.0)],
        kitest.Ac(kitest.Sweep.Dec, points=30, fstart=10.0, fstop=1e5),
    )
    pz_rc = sp_rc.node("out").pole_zero()
    assert pz_rc.fit_error() < 0.01
    assert len(pz_rc.poles()) == 1
    assert abs(pz_rc.poles()[0].real + 1000.0) < 10.0
    assert abs(pz_rc.poles()[0].imag) < 1.0
    assert pz_rc.zeros() == []
    stable = pz_rc.is_stable(min_damping=0.7)
    assert stable

    cap = pz_rc.capture("rc_pz")
    cap.expect("out", stable)
    out_file = tmp_path / "rc_pz.kitest.json"
    cap.save(str(out_file))

    saved = json.loads(out_file.read_text())
    assert saved["kind"] == "pole_zero"
    assert saved["traces"][0]["name"] == "out"
    assert saved["expectations"][0]["region"]["kind"] == "stability"
    assert saved["expectations"][0]["passed"] is True

    # 2. Underdamped RLC -> complex conjugate pole pair at ~10 kHz, zeta ~ 0.2.
    sp_rlc = ng.run_ac(
        RLC_NETLIST,
        [kitest.AcSupply("in").magnitude(1.0)],
        kitest.Ac(kitest.Sweep.Dec, points=40, fstart=100.0, fstop=1e6),
    )
    pz_rlc = sp_rlc.node("out").pole_zero()
    assert pz_rlc.fit_error() < 0.02
    assert len(pz_rlc.poles()) == 2
    assert any(abs(p.imag) > 5000.0 for p in pz_rlc.poles())
