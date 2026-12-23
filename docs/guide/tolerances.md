# Part tolerances

A test moves a resistor, capacitor or inductor from its Value, to check that
the circuit still works with real parts. A part that the test does not name
is at its Value.

## Setting deviations in Python

`Design.netlist` takes `deviations`, a dictionary from reference to a
fraction of the Value. `0.01` is 1 % above, and `-0.01` is 1 % below:

```python
import kitest

design = kitest.export_design("examples/kicad/divider/divider.kicad_sch")
netlist = design.netlist(deviations={"R1": 0.01, "R2": -0.01})
```

## Checking every corner

`kitest.tolerance_corners` takes the tolerance of each part, and gives every
combination of those parts at their limits:

```python
supplies = [kitest.DcSupply("+5V", 5.0)]
for corner in kitest.tolerance_corners({"R1": 0.01, "R2": 0.01}):
    netlist = design.netlist(deviations=corner).text()
    out = kitest.Ngspice().run_op(netlist, supplies).node("/out")
    assert out.near(2.5, kitest.Tolerance.percent(1.0)), corner
```

There are 2^n corners for n parts, so name only the parts that set the value
under test. The corners hold the worst case of a value that moves in one
direction with each part, such as a divider or a threshold. The worst case
of a resonance can lie between them.

A model keeps its typical values at every corner. Allow for the spread of a
chip's own threshold in the limit that the test checks, or in the voltage
that it applies.

## Setting deviations in Rust

```rust
use kitest::{Deviations, PartSettings};

let settings = PartSettings {
    deviations: Deviations::from([("R1".to_owned(), 0.01)]),
    ..PartSettings::default()
};
let netlist = design.netlist_with(&libraries, &settings)?;
```

## Errors

kitest rejects these and names the part:

- A deviation on a reference that is not a simulated resistor, capacitor or
  inductor, or that has its own model file.
- A deviation of -1 or below, which leaves no value.
- An open or shorted part that also has a deviation.

## Example

`crates/kitest-py/tests/test_deviations.py` checks the corners of the divider
in `examples/kicad/divider`.
