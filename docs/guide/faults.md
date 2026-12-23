# Faults

A test injects a fault into a part by its reference, to check how the
circuit behaves when that part fails. A part with no fault is intact.

## Fault kinds

| Fault | Written as | What kitest simulates |
| --- | --- | --- |
| Open | `open` | The part is gone. Its pins are apart through 1 GΩ, so a node that only this part held does not float. |
| Short | `short` | The part is gone. All its pins are joined through 1 mΩ. |
| Bridge | pin groups, such as `6-7` or `1-2 3-4` | The part stays. The pins of each group are also joined through 1 mΩ, as a solder bridge joins them. |

Stacked pins on one node count as one pin, so a bridge between them does
nothing. Case does not matter in `open` and `short`.

A fault applies to any simulated part: a modelled part, a passive, a button
or jumper, or a thermistor. An open or shorted part has no model, so a test
cannot also set its position, temperature or value. A bridged part keeps them.

## Injecting faults in Python

`Design.netlist` takes `faults`, a dictionary from reference to fault:

```python
import kitest

design = kitest.export_design("examples/kicad/thermistor/thermistor.kicad_sch")
netlist = design.netlist(faults={"TH1": "open", "R1": "1-2"})
```

## Injecting faults in Rust

```rust
use kitest::{Fault, Faults, PartSettings};

let settings = PartSettings {
    faults: Faults::from([
        ("TH1".to_owned(), Fault::Open),
        ("U3".to_owned(), "6-7".parse()?),
    ]),
    ..PartSettings::default()
};
let netlist = design.netlist_with(&libraries, &settings)?;
```

## Errors

kitest rejects these and names the part:

- A fault on a reference that is not a simulated part.
- A bridge to a pin that the part does not have.
- An open or shorted part that also has a position, a temperature or a
  deviation.

In Python, a fault that is not `open`, `short` or pin groups raises
`ValueError`.

## Example

`crates/kitest-py/tests/test_faults.py` opens, shorts and bridges the parts
of the divider in `examples/kicad/thermistor`.
