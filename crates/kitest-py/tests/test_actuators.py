"""Buttons and jumpers set by reference in examples/kicad/actuators."""

import math
from pathlib import Path

import kitest
import pytest

SCH = (
    Path(__file__).resolve().parents[3]
    / "examples"
    / "kicad"
    / "actuators"
    / "actuators.kicad_sch"
)
VCC = 3.3
SUPPLY_VOLTS = {"VCC": VCC, "/VA": 1.0, "/VB": 2.0}
# R1 (10k) charges C1 (100n) once SW1 opens.
TAU = 1e-3


@pytest.fixture(scope="module")
def design():
    return kitest.export_design(str(SCH))


def op(design, positions=None):
    netlist = design.netlist(positions=positions).text()
    supplies = [kitest.DcSupply(n, v) for n, v in SUPPLY_VOLTS.items()]
    return kitest.Ngspice().run_op(netlist, supplies)


def test_parts_start_in_their_symbol_position(design):
    point = op(design)
    assert point.node("/BTN").near(VCC, kitest.Tolerance.abs(1e-3))
    assert point.node("/SEL").near(1.0, kitest.Tolerance.abs(1e-3))


def test_a_pressed_button_pulls_its_net_low(design):
    point = op(design, {"SW1": "closed"})
    assert point.node("/BTN").near(0.0, kitest.Tolerance.abs(1e-3))


def test_a_jumper_moved_to_its_other_pair_selects_the_other_input(design):
    point = op(design, {"JP1": "2-3"})
    assert point.node("/SEL").near(2.0, kitest.Tolerance.abs(1e-3))


def test_a_timed_press_discharges_then_recharges_the_debounce_cap(design):
    press = kitest.Actuation.press(1e-3).then(5e-3, "open")
    netlist = design.netlist(positions={"SW1": press}).text()
    sources = [kitest.TranSource.dc(n, v) for n, v in SUPPLY_VOLTS.items()]
    btn = kitest.Ngspice().run_tran(
        netlist, sources, kitest.Tran(step=1e-5, stop=1e-2)
    ).node("/BTN")
    assert btn.stays_above(VCC - 1e-3, end=0.99e-3)
    assert btn.stays_below(1e-3, start=1.1e-3, end=4.99e-3)
    one_tau = 5e-3 + TAU
    time, values = btn.time(), btn.values()
    after = next(i for i, t in enumerate(time) if t >= one_tau)
    assert values[after] == pytest.approx(VCC * (1 - math.exp(-1)), rel=0.02)


def test_positions_for_a_part_that_is_not_an_actuator_are_rejected(design):
    with pytest.raises(kitest.NetlistError, match="R1 is not a part"):
        design.netlist(positions={"R1": "closed"})


def test_a_malformed_position_is_a_value_error():
    with pytest.raises(ValueError, match="each group joins two or more pins"):
        kitest.Actuation("1-")
