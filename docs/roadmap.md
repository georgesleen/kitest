# Roadmap

Ordered by dependency and by risk retired, not by date. Each phase is
usable on its own, and each one is picked so that failing early is cheap.

## The thesis

Engineers do not simulate because simulating costs them a second design.
KiCad ships a simulator, and it is largely unused, because using it means
adding SPICE sources to the schematic and wiring them in: the drawing you
simulate stops being the drawing you fabricate.

kitest slots into a design that already exists. Nothing SPICE-specific
goes into the schematic. Stimulus, analyses and assertions come from the
test side and attach to nets the design already labels. What the user
adds is intent, not scaffolding.

Intent is the part a tool cannot infer. DRC checks manufacturability and
ERC checks wiring, both from generic rules. kitest checks what this
particular circuit is supposed to do, which only the designer knows.

## Done

- ngspice backend: operating point, transient, AC sweep, each returning
  its own result type so a wrong-domain read is a compile error.
- Typed stimulus per analysis, so a DC supply cannot reach an AC sweep.
- Measurement vocabulary: `settles_to`, `overshoot`, `gain_db_at`,
  `phase_deg_at`, `near`, and `dominant_tone` with frequency, amplitude
  and samples per cycle.
- Frequency measurement end to end: non-uniform resampling, Hann window,
  real FFT, sub-bin peak interpolation, window-loss correction.
- `kicad-cli` SPICE export, locked against a committed golden netlist.
- The `kicadxml` export read back as each example is drawn: every part,
  net, pin type, and model field, stated by hand rather than recorded, so a
  `kicad-cli` change cannot be re-recorded into a passing test.
- A Python surface mirroring the Rust one, and shared netlist fixtures
  so both languages exercise one artifact per circuit.
- A real oscillator measured: 2N3904 Colpitts at 10.15 MHz.
- A failed check diagnosed from the operating point: the probe net's DC
  bias, each BJT off, saturated or active, and a labelled net at 0 V on a
  collector or drain named as an undriven supply. `kitest --sketch PROBE`
  sketches the waveform an oscillation check ran on, in the terminal.
- Buttons, switches and jumpers as actuators: a test sets each one's
  position by reference, held or timed, with no model in the schematic.
- NTC thermistors as test inputs: a test sets each one's temperature by
  reference, from R25 and the B constant on the symbol.
- Fault injection: a test opens, shorts or bridges a part by reference.
- A test moves a pin to another node, to put a parasitic in series with it
  or to cut a loop. A move that changes nothing is an error.
- Boards joined at their connectors: directly, through contacts with R and
  L, through a cable of transmission lines, or through a SPICE subcircuit. A
  mate that shorts nets of one board is an error.
- Loop gain from the two nodes of a cut, at the closed loop's operating
  point and with the correct loading.
- An oscillation check on a design with a crystal says crystal
  oscillators are not supported yet, instead of a misleading "still
  starting": a Q of 10^4 to 10^6 outruns the longest transient.

```mermaid
graph TD
    A[Intent from the schematic] --> B[Measurement vocabulary]
    A --> C[Friction]
    B --> D[Reference design]
    C --> D
    E[Stepped simulation] --> F[Firmware in the loop]
    E --> G[Interactive probing]
    A --> H[GUI integration]
    D --> F
    A --> I[Beyond one board]
    E --> I
    F --> I
```

## Intent from the schematic

The core of the product. A user declares what a net should do, and gets
pass or fail, without writing simulator parameters.

- A probe symbol library. The user drops a probe on a net in the GUI and
  fills in fields: what to measure, the expected value, the tolerance.
  The symbol is `exclude_from_sim`, so it is annotation and not circuit.
- Read intent through `kicad-cli sch export netlist --format kicadxml`,
  which carries every component field and full net connectivity. No
  plugin and no API, so this works on KiCad today.
- A source-independent `Probe` model, and a `Design` seam behind which a
  KiCad project sits now and a live editor session sits later.
- The same model also fills from a plain test file keyed on net labels,
  so a user can adopt kitest without touching the schematic at all.
- A runner and a report. Pass or fail per probe, and on failure the
  measured value beside the expected one.

## Measurement vocabulary

Breadth, so that intent worth declaring can be expressed.

- A current-source stimulus. It unblocks four things at once: kicking a
  node to start a self-starting circuit, injecting noise where a circuit
  resonates rather than at its supply, probing a port's impedance, and
  measuring negative-resistance margin.
- Oscillation against resonance. Sweeping the kick separates them: a
  resonance scales with the kick, an oscillator ignores it.
- Time domain: ripple, rise and fall time, settling with overshoot.
- Frequency domain: bandwidth, phase margin, harmonic distortion.
- The static checks ERC cannot do, where the oracle is a datasheet
  rather than a rule. A crystal's load capacitors are the clearest case:
  wrong values pull the clock by hundreds of ppm, or stop it starting,
  and no connectivity rule can see it.

## Friction

The test should contain the design and the intent, and nothing else.

- Run parameters from intent: an expected frequency fixes the timebase,
  an expected settling time fixes the run length. The user should not be
  inventing a timestep.
- Diagnostics as a first-class surface. A failed assertion needs the
  spectrum, or the waveform, or the search the runner performed. An
  opaque failure is worse than no test.
- A scope that shows every run, without being asked twice; see Scope.
- An interactive mode: `kitest` in a KiCad project asks which net and
  what it should do, runs, and saves the result as a test. The analysis
  follows from the probes, never from a menu.
- An install check for `ngspice` and `kicad-cli`, so a missing tool is
  a clear first message rather than a spawn error.

## Corners

A board's corners are process, voltage and temperature, as on silicon. On
a board, process is the spread of the parts. kitest runs every check at
each supply corner, and a test sets each thermistor's local temperature.
The rest follows, in this order:

- Ambient temperature corners. A temperature on each analysis and a
  temperature list in `kitest.toml`, beside the supply corners. ngspice's
  `.temp` moves every semiconductor model and resistor coefficient, to the
  fidelity each model has.
- Passive tolerance corners. A test already moves passives to their limits
  by reference. Next, a tolerance on each resistor, capacitor and
  inductor, from a field or a project default. Worst-case runs first,
  where each part sits at the limit that pushes a check towards failure;
  Monte Carlo after, with a seed so a failure reproduces.
- Active-part spread, opt-in for each model. A model library entry gives
  datasheet minimum, typical and maximum cards for the parameters that
  matter, such as a TVS breakdown voltage or an amplifier offset. Vendor
  models rarely carry corners, so a part with one card stays typical and
  the report says so.
- A report that names the corner a check failed at, with the part values
  that corner used.

## Scope

An oscilloscope, spectrum analyser, and VNA in one window, with the one
thing none of them has: the test's expectation drawn on the plot. It is
the `kitest-scope` crate, standalone and egui underneath; kitest supplies
the measurements, so the numbers shown are the numbers asserted.

The data path is files. kitest writes each capture to the project's
`.kitest/captures/`, ignored by git, and the scope reads them. A capture
carries a stable identity (project, probe or net, analysis, corner) and
the run's metadata, so a re-run lands where the last one did.

Done:
- The capture file, a versioned JSON transient or AC sweep, written by
  `Transient::capture` and `Spectra::capture`.
- A window that opens a capture: a stack of panes over one linked x axis,
  each pane holding one or more traces of one unit on its own y axis.
  Right-clicking a pane moves a trace into a new or another pane.
- Scroll to zoom x, Ctrl+scroll to zoom y, middle or Ctrl+left drag to
  pan, right drag to zoom to a box; SI units; 1-2-5 grid lines; min/max
  decimation per pixel; a live readout of every trace at the pointer.
- Cursors A and B with delta x, 1/delta x, and delta y per trace.
- Measurements picked per pane, from `kitest-measure`, the crate kitest's
  checks use: min, max, peak to peak, mean, RMS, frequency, rise and fall
  time, and the -3 dB points, over the visible window or between the
  cursors.
- Bode magnitude and unwrapped phase on a log frequency axis.
- PNG and CSV export.
- One live window with a fixed `app_id`: later launches hand it their
  capture through a Unix socket. It reloads the current file in place,
  keeps layout, cursors and zoom, and fades the previous run behind the
  new one. Captures of one identity at different corners overlay as a
  family.
- Version-2 captures carry a stable name, corner, and checked regions.
  Time bands and spectrum frequency bands are shaded and coloured by
  their verdict; pane headers carry the full PASS or FAIL message.
- `kitest --show PROBE` writes `.kitest/captures/` and opens the live
  scope; `--sketch` keeps the terminal view. Rust and Python can
  explicitly attach a `Check` to a capture and save it.
- A Hann-windowed spectrum of the visible time window, in dBV, with the
  dominant tone, its harmonics, and the noise floor marked.
- `oscillates()` takes an optional `min_swing=` and `max_thd=`, each
  judged and drawn on its own: swing limits on the waveform, a
  distortion limit on the spectrum. A capture whose checks are all
  spectral opens on the spectrum.
- Bode transfer functions against a selected reference trace, gain and
  phase margin, and group delay.
- An optional trace, level, and edge trigger that aligns re-runs to time
  zero.
- A JSON-RPC command protocol on the live window's socket, behind every
  menu action, with `kitest-scope ctl` for the live window and
  `kitest-scope query` for a capture file without one. See the
  [scope guide](scope.md) for controls, measurements, capture APIs and JSON-RPC.

One window, live:
- Tabs and side-by-side splits beside the stacked panes, through
  `egui_tiles`.
- A capture-directory picker and the choice to refit instead of holding
  zoom on reload.

Instruments:
- Oscilloscope: overshoot against the test's target.
- Filters: `lowpass()` and `highpass()` checks driven from an input net,
  drawn on the Bode view.
- Control: an MCP server over the command protocol, so an agent calls the
  scope as tools.
- VNA: Smith and polar charts once a port or impedance probe exists.

See [scope-next.md](scope-next.md) for the pending instrument and control designs.

## Reference design

A board that exercises the tool and is worth building on its own.

- Filter for what goes on it: every feature must have a closed-form
  expected value, so the assertion is independent of the simulation.
- Colpitts oscillator first: `f = 1 / (2 pi sqrt(L C))`, measured on the
  bench with an AD3 and a VNA, with measured L and C fed back into the
  model. The gap between nominal and measured is the interesting result.
- Then I/Q modulation and demodulation, OFDM and 4-QAM, aiming at a
  Tiny Tapeout digital baseband with the analog front end on the board.

## Stepped simulation

The one architectural change that is certain. Both firmware co-simulation
and interactive probing need a simulation that can be advanced, read and
perturbed, rather than run to completion and parsed.

- A second backend providing a live simulation session beside the batch
  backend. Batch stays for analyses that do not need interaction.
- Prefer a subprocess boundary. The `ngspice -p` pipe approach explored in
  `notes/open-questions.md` is a candidate, not a settled synchronization
  contract: command throughput does not establish event-time accuracy.
- Prove headless operation, advancement to event boundaries, source
  discontinuities and reads at specified times. A solver `step` advances
  an adaptive point, not a requested duration; `alter` alone does not
  establish an exact source-edge timestamp.
- Define time tolerances and event ordering. Do not assume rollback is
  available or allow interpolation across a discontinuity to stand in
  for applying the event at its timestamp.

## Firmware in the loop

Run real compiled firmware against the circuit, language- and RTOS-agnostic.
Renode is the first execution backend; the integration boundary leaves room
for QEMU, dedicated simulators and HDL co-simulation. Functional emulation
is the default, with higher timing fidelity selected explicitly.

### Board packages, not a board catalogue

- kitest owns circuit coupling and synchronization. Execution backends own
  CPU and peripheral behaviour; board authors assemble and extend models.
  Adding a peripheral must not require changing kitest or adding a backend.
- The easy path is a board package, firmware image, pin-to-net connections
  and tests. No user-written adapter or knowledge of synchronization
  internals for a supported board and peripheral combination.
- Keep reusable board descriptions separate from test-specific connections,
  stimulus and assertions. Reference backend-native descriptions rather
  than duplicate their modelling languages. The configuration format is
  not chosen yet.
- A custom board using a supported chip should mostly need configuration.
  Missing peripherals require executable models, not just a register map
  or a chip name in a configuration file. Models may be supplied by users,
  vendors or the community.
- Document supported peripherals, modes, loading paths and fidelity.
  Surface unsupported behaviour and approximation warnings; never silently
  substitute a mock or a host build for binary execution.
- A native build of production code with an injected host HAL is an optional
  route for testing shared logic, not evidence that target drivers, the
  original binary or the board have been validated.

### Peripheral and electrical boundary

- Use Renode's existing bus dispatch and peripheral modelling facilities.
  MMIO reads and writes enter models implementing register semantics and
  side effects. Autonomous activity uses emulated clocks and scheduled
  events, including timers, DMA and PIO execution.
- Keep peripheral-specific logic in the execution backend. Timestamped pin
  activity must work regardless of whether it originates from the CPU,
  DMA, a timer or PIO. RP2040 PIO is an extension case, not a prerequisite
  for the first example.
- Couple GPIO outputs and ADC samples to circuit nets. Make drive state,
  high impedance, open drain, input thresholds, reference voltage and
  sampling time explicit as the electrical models expand. An ideal voltage
  source is a declared approximation, not a faithful I/O buffer.
- Internal interrupt requests, masking, priority and handler execution
  belong to peripheral, interrupt-controller and CPU models. External
  circuit events enter through pin changes, not direct calls to handlers.
  Threshold crossings and short pulses must not be lost between
  synchronization points.
- Model external memory through the backend's controller and memory-device
  models. Distinguish preloaded mapped memory from boot, protocol,
  erase/program and timing support. Command-level transactions do not
  validate memory-bus signal integrity. Give each run isolated writable
  memory state without modifying the supplied image.
- Buttons, switches and jumpers enter as actuations, the same positions
  a batch test sets, so a firmware test can press a button at a virtual
  time. A live session drives the actuator's control node.
- A behavioural clock source avoids solving the MCU oscillator circuit
  when its electrical behaviour is outside the test's scope.

### Fidelity and synchronization

- Support functional, event-timed and cycle-accurate execution through the
  same time-and-pin boundary. Functional is the default; each backend and
  board declares which fidelity it actually provides.
- Functional correctness does not imply accurate interrupt latency.
  Instruction stepping or a smaller Renode quantum does not establish
  cycle accuracy. Cycle-accurate models may need pipelines, XIP/cache
  latency, bus contention, DMA arbitration and clock-domain behaviour.
- Higher fidelity may use dedicated simulators or RTL/HDL models where
  available. Accurate proprietary-chip models are a prerequisite, not
  something configuration or longer runtime can supply.
- Express the bridge in virtual timestamps, bounded advancement, input
  events and sampling requests, not a fixed number of CPU instructions.
  Keep synchronization intervals configurable and model timed conversion
  completion separately from analog sampling.
- Do not force an analog solve for every internal CPU cycle. Synchronize
  relevant electrical events, samples and crossings with measured error
  bounds; dense external activity may still be expensive.

### Reference examples and acceptance

- RP2040 with external QSPI flash: real firmware reads an analog input and
  dims an LED with hardware PWM. Exercise a declared flash/boot path, ADC,
  PWM and LED current measurements. Do not replace PWM with bit-banging or
  claim full QSPI support from mapped-flash execution.
- Keep the LED dimmer as the easy feed-forward example. Add a closed-loop
  PWM-to-RC voltage controller whose ADC samples come from the live circuit
  solver, not precomputed values or a second implementation of the plant.
- Establish polling feedback first, then timer-initiated ADC sampling and
  interrupt-driven control using the actual firmware handlers. Verify the
  selected models support the peripheral interactions; DMA is a later
  variant, not a prerequisite.
- Check startup, setpoint changes, switched-load disturbance rejection and
  an unreachable target. Choose PWM frequency, RC values, sampling rate
  and controller gains together. Demonstrate convergence as synchronization
  tolerances tighten and compare relevant behaviour with a physical board.
- Event replay is useful boundary evidence, but is not acceptance of a
  live feedback bridge or a working kitest firmware backend.

### Model-authoring guidance

- Document using existing boards, assembling custom boards and adding
  missing peripherals through Renode. Keep functional omissions distinct
  from timing and electrical approximations.
- Provide an agent skill for model authors using reference manuals,
  datasheets, errata and existing models. Require traceable register
  semantics, timed behaviour, interconnects, reset behaviour and an explicit
  support statement.
- Validate models independently of the application being tested, with
  compiled firmware tests and hardware comparisons where accuracy matters.
  A register description can supply layout, not the complete behaviour;
  agent-generated models still require review.
- Extend to SBCs and Linux through suitable system-emulation backends.
  Distinguish application testing on generic virtual hardware from testing
  a particular board's kernel, drivers and peripherals. Booting Linux alone
  does not establish board I/O coverage or real-board scheduling latency.

## GUI integration

KiCad 10 has no IPC API for the schematic editor, and no announced date.
Everything above is designed so that when it arrives, adopting it is
small.

- A live `Design` implementation reading from a running editor.
- Probe creation from a selection: click a net, declare what it should
  do. The probe symbol representation is chosen so the API will be able
  to create it.
- A run trigger inside the editor, which is the one thing that cannot be
  built today.

## Beyond one board

Plants and other boards are the same mechanism: something joined to the
design at named connector pins, with each side's nets prefixed so full
net names stay unique. Vendor silicon is a different problem, solved at
the part rather than the connector. Ordered easiest first.

- Plants: reusable behavioural models attached at a connector, such as a
  BLDC motor (phase R and L, back-EMF from speed and rotor angle,
  mechanics as behavioural sources) on an ESC's motor connector, a
  battery, a load, a thermal mass. Plants too complex for SPICE run
  beside ngspice through stepped simulation.
- A thermal plant that sets a thermistor's temperature from the power a
  part dissipates, so a test can watch firmware derate a hot FET. A
  thermal time constant is seconds, so it runs in stepped simulation and
  not inside one transient.
- A workspace file for several boards, like a Cargo workspace, naming the
  boards and the mates of a bench, so the `kitest` command checks them
  without Python. Workspace conditions live there, never a second home for
  a board's own.
- Coupled and lossy cables without a hand-written subcircuit.
- Vendor silicon: never simulate the chip, verify the board's
  obligations to it. A contract file per part number, beside the model
  libraries, lists supply ranges and sequencing, strap pins and when
  they are sampled, reset timing, required external parts such as RSET,
  and crystal requirements, with IBIS for the I/O buffers. Whether a
  link comes up belongs to firmware in the loop, with the part as a
  register stub. The hard part is writing contracts, not checking them:
  a shared, human-reviewed contract library is the goal.
- An optional LLM tool that drafts a contract from a datasheet, outside
  the core so kitest never depends on a model provider. Every value
  carries its page and a verbatim quote, and a mechanical check confirms
  the quote is in the PDF. Contract pins are checked against the KiCad
  symbol's. A draft stays marked as one until a person reviews it, and a
  run on a draft says so. Local models are supported, since vendor
  datasheets are often under NDA. Accuracy is measured against
  hand-written contracts for parts with public datasheets.
- Behavioural models for parts whose vendor model is encrypted or will
  not run in ngspice, common for TI power parts. One agent extracts a
  cited spec, a second builds the model from the spec alone, and a check
  compares the model against the datasheet's typical-performance curves,
  which the builder never saw. The same clean-room split can turn an
  unencrypted but non-redistributable vendor model into one the registry
  can carry, where that model's licence permits reading it for this.
  Never decrypt a vendor model.
- A `dialect` field on model library entries (`pspice`, `ltspice`),
  translated with ngspice's include-only compatibility modes so kitest's
  own deck stays native ngspice.

## Far horizon

- A second backend behind the `Backend` trait, Xyce or a PSS-capable
  engine, for high-Q oscillators that a transient cannot reach.
- Symbolic small-signal analysis: a transfer function, or a pole, as a
  formula in part references, such as `1 / (2 pi R36 C84)`. It answers which
  part sets a pole, which one numeric sweep cannot. It is an analysis beside
  the backends and not a `Backend`, because it covers only the circuit
  linearized at an operating point.
  - First, the same question by numbers: move each passive by a small
    deviation, and report which poles and zeros move with it.
  - Then the formula. The exact one has too many terms to read, so drop the
    terms that are small at the design's values, and check the result
    against the ngspice sweep. Poles above fourth order have no general
    formula, so separate them by frequency first.
  - The hard part is the linear circuit of each chip model, whose
    behavioural sources need a derivative at the operating point.
- Parasitic extraction from layout, which is where a schematic-level
  load capacitance check stops being an estimate.
- A closed loop for automated iteration: propose a value, run, read,
  adjust. The headless surface is the substrate for it.
- A shared registry of contracts, model cards and plants, keyed by
  manufacturer and part number and versioned by datasheet and silicon
  revision. It starts as a reviewed git repository, as KiCad's libraries
  do, before any hosted service. Each entry records its source and review
  state, with vendor-published entries marked as such. Entries derived
  from NDA datasheets cannot be published, and vendor SPICE models often
  forbid redistribution, so each entry carries its licence.

## Standing obligations

- A CLA before accepting outside contributions, since the licence is
  LGPL-3.0-or-later and relicensing later needs every contributor.
- Generated type stubs. They are hand-maintained today and have already
  drifted once.
- Packaging: a real version, metadata, and an installable wheel.
