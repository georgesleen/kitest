# Joining boards

A bench holds two or more boards that are plugged together, and simulates them
as one design. Each board stays a KiCad project of its own.

```python
import kitest

bench = kitest.Bench({
    "driver": kitest.export_design("examples/kicad/two-boards/driver.kicad_sch"),
    "receiver": kitest.export_design("examples/kicad/two-boards/receiver.kicad_sch"),
})
bench.mate("driver:J1", "receiver:J1")

point = kitest.Ngspice().run_op(
    bench.netlist().text(),
    [kitest.DcSupply("driver:GND", 0.0), kitest.DcSupply("driver:/SIGNAL", 2.0)],
)
assert point.node("receiver:/IN").near(1.0, kitest.Tolerance.abs(0.01))
```

## Names

A part or a net has the name of its board before it: `driver:R1`,
`receiver:/IN`. The arguments of `Bench.netlist` are those of `Design.netlist`,
so a test sets a fault with `faults={"receiver:R1": "open"}`.

No net of a bench is SPICE ground, not even one named `GND`. Give 0 V to the
ground net of one board. The other boards get their ground through the mated
contacts, as they do on a desk.

## What is between the connectors

By default the mated pins are the same node. The third argument of `mate` puts
something between them:

| Argument | Between the connectors |
| --- | --- |
| none | Nothing. |
| `kitest.Contacts(ohms=0.02, henries=2e-9)` | A resistance and an inductance in each contact, ground included. |
| `kitest.Cable(z0=110, delay=0.5e-9, ohms=0.05)` | A transmission line for each signal, and a resistance in each conductor. |
| `kitest.Subcircuit("ribbon.lib", "RIBBON")` | Your own SPICE model of the whole connection. |

Use `Contacts` for supply and ground currents. Use `Cable` when an edge is
shorter than about six times the delay of the cable. Its lines do not couple to
each other, and their loss does not change with frequency.

Use `Subcircuit` for crosstalk, a shared ground return, or a measured cable. The
ports are every contact on the first connector in pin order, then every contact
on the second connector in the same order.

In a transient, make the time step smaller than the delay of the cable.

## Which pins touch

Pins with the same number touch, and every numbered pin must be on both
connectors. A shell or a mounting pad, such as `MP`, does not mate. For a
mirrored or a custom cable, give the pin of the second connector for each pin of
the first one. Pins that are left out stay open:

```python
rows_swapped = {str(n): str(n + 1 if n % 2 else n - 1) for n in range(1, 21)}
bench.mate("card:J6", "adapter:J1", pins=rows_swapped)
```

## Errors

kitest rejects these with a `BenchError`:

- A connector that is not on the bench, is not placed, or is mated already.
- Connectors with different pin numbers, when the test does not give `pins`.
- A mate that joins different nets of one board, such as two signals that land
  on the ground pins of a mirrored header. If a board joins them on purpose,
  give `allow_shorts=True`.
- A cable without a contact that is ground on both boards.
- A subcircuit that does not have two ports for each contact.

## Benches in Rust

```rust
use kitest::{Bench, Mating, PartSettings, Through};

let mut bench = Bench::new();
bench.add("driver", driver)?;
bench.add("receiver", receiver)?;
bench.mate("driver:J1", "receiver:J1", Mating {
    through: Through::Contacts { ohms: 0.02, henries: 0.0 },
    ..Mating::default()
})?;
let netlist = bench.netlist_with(&libraries, &PartSettings::default())?;
```

## Example

`crates/kitest-py/tests/test_bench.py` joins the two boards in
`examples/kicad/two-boards`.
