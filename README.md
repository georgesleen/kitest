# kitest

[![CI](https://github.com/georgesleen/kitest/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/georgesleen/kitest/actions/workflows/ci.yml)

kitest is a simulation-based test framework for KiCad designs. You place probe
symbols in the schematic, and each probe states what a net must do. kitest
exports the schematic with `kicad-cli`, simulates it in ngspice, and reports
which probes pass. The engine is in Rust, and a thin PyO3 binding exposes it
to Python test benches.

## Quick start

The nix dev shell supplies Rust, KiCad, ngspice, and Python.

```sh
nix develop
make test
cargo run -p kitest -- examples/kicad/colpitts
```

## Documentation

- The docs site: <https://georgesleen.com/kitest/>
- [Buttons, switches and jumpers](docs/guide/actuators.md): set their
  positions from a test, held or timed.
- [Thermistors](docs/guide/thermistors.md): set their temperatures from a
  test.
- [Faults](docs/guide/faults.md): open, short or bridge a part from a
  test.
- [Part tolerances](docs/guide/tolerances.md): move passives to their
  limits from a test.
- [Moving a pin](docs/guide/connections.md): put a parasitic in series, or cut
  a loop, from a test.
- [Loop gain](docs/guide/loop-gain.md): measure a feedback loop's phase margin.
- How a ticket goes from claim to merge: [docs/workflow.md](docs/workflow.md)
- [Probe Expect fields](docs/expect.md): DC and oscillation checks, tolerances,
  swing and harmonic-distortion limits, and simulation limits.
- [Scope reference](docs/scope.md): Rust/Python captures, JSON v2, waveform,
  spectrum and Bode views, controls, measurements, exports, and live commands.
- [Pending scope designs](docs/scope-next.md): proposals, not implemented APIs.

`kitest --show PROBE [PROJECT]` runs checks and opens the probe's waveform in
`kitest-scope`; `kitest --sketch PROBE [PROJECT]` prints it in the terminal.
Open a saved capture directly with `kitest-scope FILE`.
