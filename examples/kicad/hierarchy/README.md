# hierarchy

A schematic with three sheets, for simulating part of a hierarchy.

## The design

- The top sheet holds `R1` and the blocks of the two sheets below it.
- The `Load` sheet holds `R2`.
- The `Unmodelled` sheet holds `U1`, a part with no SPICE model.

## The test

`export_design` reads the parts of the sheet that you name, so the default
scope of `hierarchy.kicad_sch` holds `R1` only. `include=["Load"]` adds `R2`,
and `include="all"` adds every sheet. With `U1` in the scope, kitest reports the
missing model.

## Files

- `hierarchy.kicad_pro`, `hierarchy.kicad_sch`, `load.kicad_sch`,
  `unmodelled.kicad_sch`

The tests are in `crates/kitest/tests/kicad.rs` and
`crates/kitest-py/tests/test_skeleton.py`.
