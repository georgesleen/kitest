"""Pytest plugin providing shared kitest simulation and capture fixtures."""

from __future__ import annotations

from collections.abc import Callable, Iterator
from pathlib import Path

import pytest

import kitest


def pytest_addoption(parser: pytest.Parser) -> None:
    group = parser.getgroup("kitest")
    group.addoption(
        "--captures",
        action="store_true",
        default=False,
        help="Save kitest-scope .kitest.json captures even when tests pass.",
    )
    group.addoption(
        "--captures-dir",
        action="store",
        default=None,
        help="Directory for saved captures (default: <rootdir>/captures).",
    )


@pytest.hookimpl(tryfirst=True, hookwrapper=True)
def pytest_runtest_makereport(item: pytest.Item, call: pytest.CallInfo[None]):
    outcome = yield
    rep = outcome.get_result()
    setattr(item, f"rep_{rep.when}", rep)


@pytest.fixture(scope="session")
def ng() -> kitest.Ngspice:
    """Shared ngspice simulator backend."""
    return kitest.Ngspice()


@pytest.fixture(scope="session")
def ltspice() -> kitest.Ltspice:
    """Shared LTspice simulator backend (for vendor/encrypted models)."""
    return kitest.Ltspice()


@pytest.fixture
def save_capture(
    request: pytest.FixtureRequest,
) -> Iterator[Callable[[kitest.Capture, str], None]]:
    """Register a capture to be written on test failure or when --captures is set."""
    pending: list[tuple[kitest.Capture, str]] = []

    def _register(cap: kitest.Capture, name: str) -> None:
        pending.append((cap, name))

    yield _register

    rep_call = getattr(request.node, "rep_call", None)
    failed = rep_call is not None and rep_call.failed
    always_save = bool(request.config.getoption("--captures"))
    if not (failed or always_save) or not pending:
        return

    raw_dir = request.config.getoption("--captures-dir")
    captures_dir = (
        Path(raw_dir) if raw_dir is not None else Path(request.config.rootpath) / "captures"
    )
    captures_dir.mkdir(parents=True, exist_ok=True)
    for cap, name in pending:
        out = captures_dir / f"{name}.kitest.json"
        cap.save(str(out))
        if failed:
            print(f"\nSaved failure capture: {out}")
