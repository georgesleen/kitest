# Loop gain

`run_loop_gain` measures the gain around a feedback loop, such as a voltage
regulator's. The result gives the crossover, the phase margin, and the poles
and zeros of the loop.

## Measuring a loop

1. Choose a pin that the whole loop goes through, such as the top of the
   feedback divider.
2. [Move that pin](connections.md) to a new node. This cuts the loop.
3. Call `run_loop_gain` with the two nodes. `output` is where the loop's
   signal arrives at the cut, and `input` is where it goes on.

```python
import kitest

design = kitest.export_design("buck.kicad_sch")
netlist = design.netlist(connections={"R34.1": "feedback"}).text()
spectra = kitest.Ngspice().run_loop_gain(
    netlist + "\nR_LOAD /5V /GND 10\n",
    [kitest.DcSupply("/GND", 0.0), kitest.DcSupply("/VIN", 16.8)],
    kitest.Ac(kitest.Sweep.Dec, points=40, fstart=10.0, fstop=1e6),
    output="/5V",
    input="feedback",
)
gain = spectra.node("loop_gain")
assert gain.has_phase_margin(55.0)
```

The result has one node, `loop_gain`. `spectra.capture(name)` saves it for a
Bode plot, and `gain.pole_zero()` fits its poles and zeros.

## What kitest measures

kitest joins the cut at DC, so the operating point is that of the closed
loop. It then sweeps twice, with a voltage in the cut and with a current into
it. The two together give the loop gain with the correct loading, so the cut
does not need a low impedance on one side and a high impedance on the other.

The sign is that of negative feedback: the loop gain is positive at DC, and
the loop is unstable where the gain is -1.

The loop's signal must go one way only through the cut. A regulator needs an
averaged model, because an AC sweep does not see a switching one.
