"""A half-bridge that rounding stops, run again with a higher current tolerance."""

import kitest
import pytest
from netlists import load

HALF_BRIDGE = load("half_bridge.cir")


def test_a_run_that_needs_a_higher_current_tolerance_warns() -> None:
    with pytest.warns(UserWarning, match="a current tolerance of"):
        transient = kitest.Ngspice().run_tran(
            HALF_BRIDGE + "\n.options method=gear reltol=1e-6\n",
            [kitest.TranSource.dc("vin", 16.0)],
            kitest.Tran(step=0.5e-9, stop=300e-9),
        )
    assert transient.node("sw").time()[-1] == pytest.approx(300e-9)
