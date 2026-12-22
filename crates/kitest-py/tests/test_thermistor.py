"""A thermistor set by temperature in examples/kicad/thermistor."""

import math
from pathlib import Path

import kitest
import pytest

SCH = (
    Path(__file__).resolve().parents[3]
    / "examples"
    / "kicad"
    / "thermistor"
    / "thermistor.kicad_sch"
)
VCC = 3.3
R_PULL_UP = 10e3
R25 = 10e3
B = 3380.0


def temp_volts(celsius: float) -> float:
    """TEMP for TH1 at `celsius`, from the B equation."""
    kelvin = celsius + 273.15
    ntc = R25 * math.exp(B * (1 / kelvin - 1 / 298.15))
    return VCC * ntc / (ntc + R_PULL_UP)


@pytest.fixture(scope="module")
def design():
    return kitest.export_design(str(SCH))


def temp(design, temperatures=None) -> float:
    netlist = design.netlist(temperatures=temperatures).text()
    point = kitest.Ngspice().run_op(netlist, [kitest.DcSupply("VCC", VCC)])
    return point.node("/TEMP").volts()


def test_an_unset_thermistor_is_at_25_c(design):
    assert temp(design) == pytest.approx(VCC / 2, abs=1e-6)


@pytest.mark.parametrize("celsius", [-20.0, 85.0, 120.0])
def test_a_set_temperature_follows_the_b_equation(design, celsius):
    assert temp(design, {"TH1": celsius}) == pytest.approx(
        temp_volts(celsius), rel=1e-6
    )


def test_temperatures_for_a_part_that_is_not_a_thermistor_are_rejected(design):
    with pytest.raises(kitest.NetlistError, match="R1 is not a part whose temperature"):
        design.netlist(temperatures={"R1": 85.0})
