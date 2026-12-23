"""Part values at their tolerance limits."""

from __future__ import annotations

import itertools
from collections.abc import Iterator, Mapping


def tolerance_corners(
    tolerances: Mapping[str, float],
) -> Iterator[dict[str, float]]:
    """Every combination of parts at their tolerance limits.

    Args:
        tolerances: The tolerance of each part by reference, as a fraction:
            `0.01` is 1 %.

    Returns:
        2**n settings for `Design.netlist(deviations=...)` from n parts.

    Raises:
        ValueError: A tolerance is not between 0 and 1.
    """
    for reference, tolerance in tolerances.items():
        if not 0 < tolerance < 1:
            raise ValueError(
                f"{reference} has a tolerance of {tolerance}; give a fraction "
                "between 0 and 1, such as 0.01 for 1 %"
            )
    limits = [(-tolerance, tolerance) for tolerance in tolerances.values()]
    return (
        dict(zip(tolerances, corner)) for corner in itertools.product(*limits)
    )
