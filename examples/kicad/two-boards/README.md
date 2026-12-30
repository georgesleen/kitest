# two-boards

Two KiCad projects that plug together at `J1`, for [joining boards](../../../docs/guide/bench.md).

- `driver`: `SIGNAL` goes through 50 ohms to `OUT` on `J1`.
- `receiver`: `IN` on `J1` has 50 ohms to ground.

Joined directly they are a divider by two. A 50 ohm cable between them is matched at both ends.
