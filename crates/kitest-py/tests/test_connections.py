"""Pins moved to other nodes in the divider in examples/kicad/divider."""

from pathlib import Path

import kitest
import pytest

SCH = Path(__file__).resolve().parents[3] / "examples" / "kicad" / "divider" / "divider.kicad_sch"
VIN = 5.0
# The divider's pin on +5V.
INPUT_PIN = "R1.1"


@pytest.fixture(scope="module")
def design() -> kitest.Design:
    return kitest.export_design(str(SCH))


def out(netlist: str) -> float:
    point = kitest.Ngspice().run_op(netlist, [kitest.DcSupply("+5V", VIN)])
    return point.node("/out").volts()


def test_a_part_goes_in_series_with_a_moved_pin(design: kitest.Design) -> None:
    netlist = design.netlist(connections={INPUT_PIN: "feed"}).text()
    # A third 10k in the divider.
    assert out(netlist + "\nR_SERIES +5V feed 10k\n") == pytest.approx(VIN / 3)


def test_a_pin_moves_to_a_net_of_the_design(design: kitest.Design) -> None:
    assert out(design.netlist(connections={INPUT_PIN: "GND"}).text()) == pytest.approx(0.0)


def test_a_move_that_changes_nothing_is_rejected(design: kitest.Design) -> None:
    with pytest.raises(kitest.NetlistError, match="changes nothing"):
        design.netlist(connections={INPUT_PIN: "+5V"})


def test_a_part_that_is_not_simulated_is_rejected(design: kitest.Design) -> None:
    with pytest.raises(kitest.NetlistError, match="R99 is not a simulated part"):
        design.netlist(connections={"R99.1": "feed"})


def test_a_text_that_is_not_a_pin_raises_value_error(design: kitest.Design) -> None:
    with pytest.raises(ValueError, match="is not a pin"):
        design.netlist(connections={"R1": "feed"})
