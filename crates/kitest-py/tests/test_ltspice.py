"""Tests for the kitest.Ltspice simulation backend."""

from __future__ import annotations

import math
import shutil

import kitest
import pytest
from netlists import load

RC_LOWPASS = load("rc.cir")
DIVIDER = load("divider.cir")

requires_ltspice = pytest.mark.skipif(
    shutil.which("ltspice") is None,
    reason="ltspice binary not on PATH",
)


def test_ltspice_missing_binary_raises_simulation_error() -> None:
    lt = kitest.Ltspice("definitely-not-an-ltspice-binary")
    with pytest.raises(kitest.SimulationError):
        lt.run_op(RC_LOWPASS, [kitest.DcSupply("vin", 5.0)])


@requires_ltspice
def test_ltspice_supply_current_matches_ngspice_sign() -> None:
    op = kitest.Ltspice().run_op(DIVIDER, [kitest.DcSupply("vin", 5.0)])
    # 5 V across the divider's 20 kohm.
    assert op.supply("vin").near(0.25e-3, kitest.Tolerance.percent(1.0))


@requires_ltspice
def test_ltspice_run_op() -> None:
    op = kitest.Ltspice().run_op(RC_LOWPASS, [kitest.DcSupply("vin", 5.0)])
    assert op.node("vout").near(5.0, kitest.Tolerance.abs(1e-3))


@requires_ltspice
def test_ltspice_run_tran() -> None:
    tr = kitest.Ltspice().run_tran(
        RC_LOWPASS,
        [kitest.TranSource.pulse("vin", kitest.Pulse.step(low=0.0, high=5.0))],
        kitest.Tran(step=50e-6, stop=10e-3),
    )
    assert tr.node("vout").settles_to(
        5.0, kitest.Tolerance.abs(0.05), window=1e-3
    )


@requires_ltspice
def test_ltspice_run_ac() -> None:
    sp = kitest.Ltspice().run_ac(
        RC_LOWPASS,
        [kitest.AcSupply("vin")],
        kitest.Ac(kitest.Sweep.Dec, points=20, fstart=10.0, fstop=10e3),
    )
    resp = sp.node("vout")
    fc = 1.0 / (2.0 * math.pi * 1e3 * 1e-6)
    assert abs(resp.gain_db_at(fc) + 3.01) < 0.2
    assert abs(resp.phase_deg_at(fc) + 45.0) < 2.0
