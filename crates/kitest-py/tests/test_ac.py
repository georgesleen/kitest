import json
import math
from pathlib import Path

import kitest
import pytest
from netlists import load

RC_LOWPASS = load("rc.cir")


def test_run_ac_lowpass_cutoff():
    ng = kitest.Ngspice()
    sp = ng.run_ac(
        RC_LOWPASS,
        [kitest.AcSupply("vin")],
        kitest.Ac(kitest.Sweep.Dec, points=100, fstart=1.0, fstop=1e6),
    )
    resp = sp.node("vout")
    fc = 1.0 / (2.0 * math.pi * 1e3 * 1e-6)
    assert abs(resp.gain_db_at(fc) + 3.01) < 0.2
    assert abs(resp.phase_deg_at(fc) + 45.0) < 2.0


def test_phase_margin_check_reaches_the_capture(tmp_path: Path) -> None:
    # A gain of 1000 with poles at 159 Hz and 159 kHz.
    netlist = """loop
E1 a 0 vin 0 1000
R1 a b 1k
C1 b 0 1u
E2 c 0 b 0 1
R2 c loop 1k
C2 loop 0 1n
"""
    spectra = kitest.Ngspice().run_ac(
        netlist,
        [kitest.AcSupply("vin")],
        kitest.Ac(kitest.Sweep.Dec, points=50, fstart=1.0, fstop=1e8),
    )
    response = spectra.node("loop")
    assert abs(response.phase_margin() - 51.8) < 0.5
    assert abs(response.crossover() - 125e3) < 2e3
    check = response.has_phase_margin(45.0)
    assert check, str(check)
    assert not response.has_phase_margin(60.0)

    capture = spectra.capture("loop")
    capture.expect("loop", check)
    path = tmp_path / "loop.kitest.json"
    capture.save(str(path))
    region = json.loads(path.read_text())["expectations"][0]["region"]
    assert region["kind"] == "phase_margin"
    assert region["minimum"] == 45.0
    assert abs(region["crossover"] - response.crossover()) < 1e-6

    with pytest.raises(ValueError, match="0 dB"):
        spectra.node("vin").crossover()
