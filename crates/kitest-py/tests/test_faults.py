"""Faults injected into the divider in examples/kicad/thermistor."""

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


@pytest.fixture(scope="module")
def design():
    return kitest.export_design(str(SCH))


def temp(design, **settings) -> float:
    netlist = design.netlist(**settings).text()
    point = kitest.Ngspice().run_op(netlist, [kitest.DcSupply("VCC", VCC)])
    return point.node("/TEMP").volts()


def test_an_open_thermistor_pulls_the_divider_to_the_rail(design):
    assert temp(design, faults={"TH1": "open"}) == pytest.approx(VCC, abs=1e-3)


def test_a_shorted_thermistor_pulls_the_divider_to_ground(design):
    assert temp(design, faults={"TH1": "short"}) == pytest.approx(0, abs=1e-3)


def test_a_bridge_across_the_pull_up_ties_the_divider_to_the_rail(design):
    assert temp(design, faults={"R1": "1-2"}) == pytest.approx(VCC, abs=1e-3)


def test_a_bridged_thermistor_keeps_its_temperature_setting(design):
    bridged = temp(design, faults={"TH1": "1-2"}, temperatures={"TH1": 85.0})
    assert bridged == pytest.approx(0, abs=1e-3)


def test_an_open_part_with_a_temperature_is_rejected(design):
    with pytest.raises(kitest.NetlistError, match="TH1 is open or shorted"):
        design.netlist(faults={"TH1": "open"}, temperatures={"TH1": 85.0})


def test_a_fault_that_is_not_one_raises_value_error(design):
    with pytest.raises(ValueError, match="is not a fault"):
        design.netlist(faults={"TH1": "cracked"})
