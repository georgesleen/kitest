"""The gain around an amplifier with a pole at 1 kHz and resistive feedback."""

import kitest
import pytest

# The gain is 1000, and the feedback divides by 10.
OPEN_LOOP = """loop
E1 stage 0 ref sense 1000
R1 stage pole 1k
C1 pole 0 159.155n
E2 out 0 pole 0 1
R2 cut sense 9k
R3 sense 0 1k
"""


def test_a_cut_loop_has_its_margin_and_keeps_its_operating_point() -> None:
    spectra = kitest.Ngspice().run_loop_gain(
        OPEN_LOOP,
        [kitest.DcSupply("ref", 0.5)],
        kitest.Ac(kitest.Sweep.Dec, points=20, fstart=1.0, fstop=1e6),
        output="out",
        input="cut",
    )
    assert spectra.nodes() == ["loop_gain"]
    gain = spectra.node("loop_gain")
    assert gain.gain_db_at(1.0) == pytest.approx(40.0, abs=0.01)
    assert gain.crossover() == pytest.approx(100e3, rel=0.01)
    check = gain.has_phase_margin(90.0)
    assert check, str(check)
    capture = spectra.capture("loop")
    capture.expect("loop_gain", check)
