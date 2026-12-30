"""The driver and receiver in examples/kicad/two-boards, joined at J1.

Each board has 50 ohms, so the joined boards are a divider by two, and a 50 ohm
cable between them is matched at both ends.
"""

from pathlib import Path

import kitest
import pytest

BOARDS = Path(__file__).resolve().parents[3] / "examples" / "kicad" / "two-boards"
BOARD_OHMS = 50.0
VOLTS = 2.0
SIGNAL, IN = "driver:/SIGNAL", "receiver:/IN"
GROUND = "driver:GND"


@pytest.fixture(scope="module")
def designs() -> dict[str, kitest.Design]:
    return {name: kitest.export_design(str(BOARDS / f"{name}.kicad_sch")) for name in ("driver", "receiver")}


@pytest.fixture
def bench(designs: dict[str, kitest.Design]) -> kitest.Bench:
    return kitest.Bench(designs)


def received(netlist: str) -> float:
    supplies = [kitest.DcSupply(GROUND, 0.0), kitest.DcSupply(SIGNAL, VOLTS)]
    return kitest.Ngspice().run_op(netlist, supplies).node(IN).volts()


def edge(bench: kitest.Bench) -> kitest.Transient:
    """The response to a 100 ps edge at 1 ns."""
    pulse = kitest.Pulse.step(low=0.0, high=VOLTS).delay(1e-9).rise(1e-10).width(1e-6)
    sources = [kitest.TranSource.dc(GROUND, 0.0), kitest.TranSource.pulse(SIGNAL, pulse)]
    return kitest.Ngspice().run_tran(bench.netlist().text(), sources, kitest.Tran(step=2e-11, stop=2e-8))


def test_a_direct_mate_makes_one_node_of_each_contact(bench: kitest.Bench) -> None:
    bench.mate("driver:J1", "receiver:J1")
    assert received(bench.netlist().text()) == pytest.approx(VOLTS / 2)


def test_contacts_have_resistance_in_the_signal_and_in_the_ground(bench: kitest.Bench) -> None:
    contact_ohms = 5.0
    bench.mate("driver:J1", "receiver:J1", kitest.Contacts(ohms=contact_ohms))
    amps = VOLTS / (2 * BOARD_OHMS + 2 * contact_ohms)
    assert received(bench.netlist().text()) == pytest.approx(amps * (BOARD_OHMS + contact_ohms))


def test_a_matched_cable_delays_an_edge_and_does_not_reflect_it(bench: kitest.Bench) -> None:
    delay = 5e-9
    bench.mate("driver:J1", "receiver:J1", kitest.Cable(z0=BOARD_OHMS, delay=delay))
    tran = edge(bench)
    sent, arrived = (tran.node(net).rises_through(VOLTS / 4) for net in ("driver:/OUT", IN))
    assert arrived - sent == pytest.approx(delay, abs=5e-11)
    assert max(tran.node(IN).values()) == pytest.approx(VOLTS / 2, rel=1e-3)


def test_a_cable_with_another_impedance_reflects_the_edge(bench: kitest.Bench) -> None:
    z0 = 150.0
    bench.mate("driver:J1", "receiver:J1", kitest.Cable(z0=z0, delay=5e-9))
    # The first step at the driver, before the reflection comes back.
    out = edge(bench).node("driver:/OUT")
    first = next(volts for time, volts in zip(out.time(), out.values()) if time > 5e-9)
    assert first == pytest.approx(VOLTS * z0 / (z0 + BOARD_OHMS), rel=1e-3)


def test_a_subcircuit_can_couple_the_contacts(bench: kitest.Bench, tmp_path: Path) -> None:
    library = tmp_path / "leaky.lib"
    library.write_text(".subckt LEAKY a1 a2 b1 b2\nR1 a1 b1 1m\nR2 a2 b2 1m\nR3 b1 b2 50\n.ends\n")
    bench.mate("driver:J1", "receiver:J1", kitest.Subcircuit(str(library), "LEAKY"))
    assert received(bench.netlist().text()) == pytest.approx(VOLTS / 3, rel=1e-3)


def test_a_part_setting_names_the_board(bench: kitest.Bench) -> None:
    bench.mate("driver:J1", "receiver:J1")
    assert received(bench.netlist(faults={"receiver:R1": "open"}).text()) == pytest.approx(VOLTS, rel=1e-3)


def test_swapped_pins_reverse_the_signal_and_the_ground(bench: kitest.Bench) -> None:
    bench.mate("driver:J1", "receiver:J1", pins={"1": "2", "2": "1"})
    assert received(bench.netlist().text()) == pytest.approx(0.0, abs=1e-9)


def test_a_connector_without_parts_still_has_a_voltage(designs: dict[str, kitest.Design]) -> None:
    bench = kitest.Bench({"one": designs["driver"], "other": designs["driver"]})
    bench.mate("one:J1", "other:J1")
    point = kitest.Ngspice().run_op(
        bench.netlist(faults={"one:R1": "open", "other:R1": "open"}).text(), [kitest.DcSupply("one:GND", 0.0)]
    )
    assert point.node("other:/OUT").volts() == pytest.approx(0.0, abs=1e-6)


def test_a_missing_connector_is_named_with_the_ones_there(bench: kitest.Bench) -> None:
    with pytest.raises(kitest.BenchError, match="Connectors: driver:J1, receiver:J1"):
        bench.mate("driver:J2", "receiver:J1")
