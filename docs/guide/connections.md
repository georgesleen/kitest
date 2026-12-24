# Moving a pin

A test moves a pin of a part from its net to another node. Use this to put a
parasitic in series with a pin, to cut a feedback loop, or to tie a pin to
ground. A pin that the test does not name stays on its net.

## Moving pins in Python

`Design.netlist` takes `connections`, a dictionary from pin to node. A pin is
the reference and the pin number, with a dot between them. The node is a net
of the design or a new name:

```python
import kitest

design = kitest.export_design("examples/kicad/divider/divider.kicad_sch")
netlist = design.netlist(connections={"R1.1": "feed"}).text()
netlist += "\nL_TRACE +5V feed 10n\n"
```

Move each pin that is behind the same parasitic to the same new node. A new
node has only the pins that the test moves to it, so join it to the circuit.

## Moving pins in Rust

```rust
use kitest::{Connections, PartSettings};

let settings = PartSettings {
    connections: Connections::from([("R1.1".parse()?, "feed".to_owned())]),
    ..PartSettings::default()
};
let netlist = design.netlist_with(&libraries, &settings)?;
```

## Errors

kitest rejects these and names the part or the pin:

- A pin of a part that is not simulated.
- A pin that the part does not have.
- A move that changes nothing: the pin is already on that node, or the
  part's model does not use that pin. Where a part has more than one pin on a
  net, move the pin that its `Sim.Pins` names.

In Python, a text that is not a pin raises `ValueError`.

## Example

`crates/kitest-py/tests/test_connections.py` puts a resistor in series with
the divider in `examples/kicad/divider`.
