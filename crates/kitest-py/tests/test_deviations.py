"""Part values off nominal, in the divider in examples/kicad/divider."""

from pathlib import Path

import kitest
import pytest

SCH = (
    Path(__file__).resolve().parents[3]
    / "examples"
    / "kicad"
    / "divider"
    / "divider.kicad_sch"
)
VCC = 5.0


@pytest.fixture(scope="module")
def design():
    return kitest.export_design(str(SCH))


def out(design, **settings) -> float:
    netlist = design.netlist(**settings).text()
    point = kitest.Ngspice().run_op(netlist, [kitest.DcSupply("+5V", VCC)])
    return point.node("/out").volts()


def test_a_deviation_moves_the_divider(design):
    high = out(design, deviations={"R2": 0.1})
    assert high == pytest.approx(VCC * 11 / 21, rel=1e-6)


def test_the_corners_bound_the_divider(design):
    corners = list(kitest.tolerance_corners({"R1": 0.01, "R2": 0.01}))
    assert len(corners) == 4
    outputs = [out(design, deviations=corner) for corner in corners]
    assert min(outputs) == pytest.approx(VCC * 0.99 / 2, rel=1e-6)
    assert max(outputs) == pytest.approx(VCC * 1.01 / 2, rel=1e-6)


def test_no_parts_have_one_nominal_corner():
    assert list(kitest.tolerance_corners({})) == [{}]


@pytest.mark.parametrize("tolerance", [0.0, -0.01, 1.0, 5.0, float("nan")])
def test_a_tolerance_that_is_not_a_fraction_is_rejected(tolerance):
    with pytest.raises(ValueError, match="R1 has a tolerance"):
        kitest.tolerance_corners({"R1": tolerance})


def test_a_deviation_on_an_absent_part_is_rejected(design):
    with pytest.raises(kitest.NetlistError, match="R9 is not a part whose"):
        design.netlist(deviations={"R9": 0.01})
