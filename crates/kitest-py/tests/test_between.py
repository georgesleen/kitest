"""The voltage between two nodes, in each analysis and in a capture."""

import json
from pathlib import Path

import kitest
import pytest

# Half of the input is across R2.
FLOATING = """floating
R1 IN HIGH 1k
R2 HIGH LOW 2k
R3 LOW 0 1k
"""


def test_an_operating_point_gives_the_voltage_between_two_nodes() -> None:
    point = kitest.Ngspice().run_op(FLOATING, [kitest.DcSupply("IN", 4.0)])
    assert point.between("HIGH", "LOW").near(2.0, kitest.Tolerance.abs(1e-6))
    assert point.between("LOW", "HIGH").near(-2.0, kitest.Tolerance.abs(1e-6))
    with pytest.raises(KeyError, match="no node 'NOWHERE'|no node \"NOWHERE\""):
        point.between("HIGH", "NOWHERE")


def test_a_sweep_gives_the_response_between_two_nodes() -> None:
    spectra = kitest.Ngspice().run_ac(
        FLOATING,
        [kitest.AcSupply("IN")],
        kitest.Ac(kitest.Sweep.Dec, points=1, fstart=1.0, fstop=10.0),
    )
    assert spectra.between("HIGH", "LOW").gain_db_at(1.0) == pytest.approx(-6.02, abs=0.01)


def test_a_capture_draws_a_check_on_the_voltage_between_two_nodes(tmp_path: Path) -> None:
    transient = kitest.Ngspice().run_tran(
        FLOATING,
        [kitest.TranSource.pulse("IN", kitest.Pulse.step(low=0.0, high=4.0).delay(1e-3))],
        kitest.Tran(step=1e-5, stop=2e-3),
    )
    signal = transient.between("HIGH", "LOW")
    assert signal.values()[-1] == pytest.approx(2.0)

    capture = transient.capture("floating")
    capture.add_between("ACROSS", "HIGH", "LOW")
    capture.expect("ACROSS", signal.stays_below(2.1))
    with pytest.raises(ValueError, match="already has"):
        capture.add_between("across", "HIGH", "LOW")
    path = tmp_path / "floating.kitest.json"
    capture.save(str(path))
    saved = json.loads(path.read_text())
    values = {trace["name"]: trace["values"] for trace in saved["traces"]}
    assert values["across"] == pytest.approx(signal.values())
    assert saved["expectations"][0]["trace"] == "across"
