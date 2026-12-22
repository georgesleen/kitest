# Thermistors

A test sets the temperature of an NTC thermistor by its reference, in the
same way that it sets a button's position. The thermistor reports a local
temperature, such as a hot FET on a cool board, so it is a test input and
not an ambient temperature.

## Which parts are thermistors

kitest treats a part as a thermistor if both of these are true:

- Its reference starts with `TH`.
- It has a `B` field: its B constant in kelvin, such as `3380` or `3380K`.

Its Value is its resistance at 25 °C, such as `10k`. A part with a
`Sim.Library` is simulated on that model instead. A thermistor can also set
`Sim.Device` to `R`, so that KiCad's own simulator sees a fixed resistor;
kitest uses the B equation.

At a temperature T, the resistance is

R(T) = R25 · exp(B · (1/T − 1/T25))

with T and T25 = 298.15 K in kelvin. A thermistor that a test does not set
is at 25 °C.

## Setting temperatures in Python

`Design.netlist` takes `temperatures`, a dictionary from reference to
degrees Celsius:

```python
import kitest

design = kitest.export_design("examples/kicad/thermistor/thermistor.kicad_sch")
netlist = design.netlist(temperatures={"TH1": 85.0})
```

## Setting temperatures in Rust

```rust
use kitest::{PartSettings, Temperatures};

let settings = PartSettings {
    temperatures: Temperatures::from([("TH1".to_owned(), 85.0)]),
    ..PartSettings::default()
};
let netlist = design.netlist_with(&libraries, &settings)?;
```

`PartSettings` also holds actuator positions and faults; see
[Buttons, switches and jumpers](actuators.md) and [Faults](faults.md).

## Errors

kitest rejects these and names the part:

- A temperature for a part that is not a simulated thermistor.
- A thermistor whose Value is not a resistance, whose `B` field is not a
  positive number, or whose symbol does not have two pins.
- A temperature at or below absolute zero.

## Example

`examples/kicad/thermistor` holds a 10 kΩ pull-up over a 10 kΩ NTC with
B = 3380 K. `crates/kitest-py/tests/test_thermistor.py` checks the divider
against the B equation from −20 °C to 120 °C.
