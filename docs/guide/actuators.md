# Buttons, switches and jumpers

A test sets the position of a button, a switch or a jumper by its
reference, in the same way that it sets a supply voltage. The schematic
holds no test-specific part or model for this.

## Which parts are actuators

kitest treats a part as an actuator if both of these are true:

- Its reference starts with `SW` or `JP`.
- It has no `Sim.Library`, no `Sim.Device`, and no model library entry for
  its Value.

A part with its own model is simulated on that model, and a test cannot
set its position.

kitest puts a switch between each pair of the actuator's terminals. A
terminal is a node and the pins on it, so stacked pins, such as the four
pins of a tactile button, make two terminals. A joined pair is 1 mΩ. A pair
that is apart is 1 GΩ, so a node on an open actuator does not float.

## Positions

A position names the pins that are joined:

| Text | Meaning |
| --- | --- |
| `open` | No pins are joined. |
| `closed` | All pins are joined. |
| `1-2` | Pins 1 and 2 are joined. |
| `1-2 3-4` | Pins 1 and 2 are joined, and pins 3 and 4 are joined. |

The default position comes from the name of the part's symbol:

| Symbol name | Default position |
| --- | --- |
| Contains `_Bridged` with no pin digits, as in `SolderJumper_2_Bridged` | `closed` |
| Contains `_Bridged` and pin digits, as in `SolderJumper_3_Bridged12` | `1-2` |
| Any other name, as in `SW_Push` or `SolderJumper_2_Open` | `open` |

The `kitest` command simulates each actuator in its default position.

## Setting positions in Python

`Design.netlist` takes `positions`, a dictionary from reference to a
position. A string holds the actuator at one position. An `Actuation`
changes the position over time:

```python
import kitest

design = kitest.export_design("examples/kicad/actuators/actuators.kicad_sch")

# SW1 pressed and JP1 moved to pins 2-3 for the whole analysis.
netlist = design.netlist(positions={"SW1": "closed", "JP1": "2-3"})

# SW1 pressed at 1 ms and released at 5 ms.
press = kitest.Actuation.press(1e-3).then(5e-3, "open")
netlist = design.netlist(positions={"SW1": press})
```

`Actuation("1-2")` holds a position, and `Actuation.press(at)` is open at
time zero and closed from `at` seconds. Each `then(at, position)` adds a
change, after the change before it.

An operating point and an AC sweep use the position at time zero. A
transient analysis follows each change. A change completes in 1 ns.

## Setting positions in Rust

```rust
use kitest::{Actuation, PartSettings, Position, Positions};

let settings = PartSettings {
    positions: Positions::from([
        ("SW1".to_owned(), Actuation::press(1e-3).then(5e-3, Position::Open)),
        ("JP1".to_owned(), Actuation::fixed("2-3".parse()?)),
    ]),
    ..PartSettings::default()
};
let netlist = design.netlist_with(&libraries, &settings)?;
```

## Errors

kitest rejects these positions and names the part:

- A reference that is not a simulated actuator, such as a resistor, a part
  with a model, or a part that is excluded from simulation or not placed.
- A pin that the part does not have.
- A change at or before time zero, or at or before the change before it.

A position that kitest cannot read raises `ValueError` in Python:

```text
>>> kitest.Actuation("1-")
ValueError: "1-" is not a position: each group joins two or more pins; write open, closed, or the pins to join, such as "1-2" or "1-2 3-4"
```

## Example

`examples/kicad/actuators` holds a debounced button and a three-pin select
jumper. `crates/kitest-py/tests/test_actuators.py` presses the button,
moves the jumper, and checks the debounce capacitor recharge after a timed
press.
