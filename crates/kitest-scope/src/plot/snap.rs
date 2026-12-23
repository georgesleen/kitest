//! Snapping the pointer to where lines cross, and to marked points.

use egui_plot::PlotUi;
use kitest_measure::Curve;

/// The farthest the pointer snaps, in points.
const REACH: f64 = 10.0;

/// The radius, in points, of the mark on what the pointer snaps to.
pub const MARKER: f32 = 4.0;

/// The pointer's position in the hovered plot and how far it snaps along each
/// axis, in plot coordinates.
pub fn pointer(plot_ui: &PlotUi<'_>) -> Option<([f64; 2], [f64; 2])> {
    let at = plot_ui
        .pointer_coordinate()
        .filter(|_| plot_ui.response().hovered())?;
    let reach = plot_ui
        .transform()
        .dvalue_dpos()
        .map(|per_point| per_point.abs() * REACH);
    Some(([at.x, at.y], reach))
}

/// The one of `items` nearest `pointer` and within `reach` of it, by the
/// position that `position` gives each.
pub fn nearest<T>(
    items: impl Iterator<Item = T>,
    position: impl Fn(&T) -> [f64; 2],
    pointer: [f64; 2],
    reach: [f64; 2],
) -> Option<T> {
    items
        .map(|item| {
            let at = position(&item);
            let distance = ((at[0] - pointer[0]) / reach[0])
                .hypot((at[1] - pointer[1]) / reach[1]);
            (distance, item)
        })
        .filter(|(distance, _)| *distance <= 1.0)
        .min_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, item)| item)
}

/// The crossing nearest `pointer` between two of `curves`, or between one of
/// them and a horizontal line at one of `levels`.
///
/// Positions are x and y in plot coordinates. `reach` is how far a crossing
/// can be from `pointer` along each axis, and also the scale on which
/// distances are compared.
pub fn crossing(
    curves: &[Curve<'_>],
    levels: &[f64],
    pointer: [f64; 2],
    reach: [f64; 2],
) -> Option<[f64; 2]> {
    let [x, y] = pointer;
    let over = x - reach[0]..=x + reach[0];
    let near: Vec<&Curve<'_>> = curves
        .iter()
        .filter(|curve| {
            let bounds = curve.min(over.clone()).zip(curve.max(over.clone()));
            bounds.is_some_and(|(low, high)| {
                low <= y + reach[1] && high >= y - reach[1]
            })
        })
        .collect();
    let pairs = near.iter().enumerate().flat_map(|(index, curve)| {
        near[index + 1..]
            .iter()
            .flat_map(|other| curve.intersections(other, over.clone()))
    });
    let on_levels = near.iter().flat_map(|curve| {
        levels.iter().flat_map(|&level| {
            curve
                .crossings(level, over.clone())
                .into_iter()
                .map(move |crossing| (crossing.x, level))
        })
    });
    let points = pairs.chain(on_levels).map(|(x, y)| [x, y]);
    nearest(points, |&point| point, pointer, reach)
}

#[cfg(test)]
mod tests {
    use kitest_measure::Curve;

    use super::{crossing, nearest};

    const X: [f64; 2] = [0.0, 10.0];
    const RISING: [f64; 2] = [0.0, 10.0];
    const FALLING: [f64; 2] = [10.0, 0.0];

    #[test]
    fn the_pointer_snaps_to_a_crossing_in_reach_only() {
        let curves = [Curve::new(&X, &RISING), Curve::new(&X, &FALLING)];
        let snapped = |pointer| crossing(&curves, &[], pointer, [1.0, 1.0]);
        assert_eq!(snapped([5.4, 4.7]), Some([5.0, 5.0]));
        assert_eq!(snapped([7.0, 5.0]), None);
        assert_eq!(snapped([5.0, 7.0]), None);
    }

    #[test]
    fn the_nearest_of_a_curve_and_a_level_wins() {
        let curves = [Curve::new(&X, &RISING), Curve::new(&X, &FALLING)];
        let snapped = crossing(&curves, &[6.0], [5.9, 5.9], [2.0, 2.0]);
        assert_eq!(snapped, Some([6.0, 6.0]));
    }

    #[test]
    fn a_single_curve_away_from_a_level_does_not_snap() {
        let curves = [Curve::new(&X, &RISING)];
        assert_eq!(crossing(&curves, &[], [5.0, 5.0], [1.0, 1.0]), None);
    }

    #[test]
    fn the_nearest_item_in_reach_is_found_on_axes_of_different_scales() {
        let items = [("far", [0.0, 0.0]), ("near", [1.0, 1000.0])];
        let found = |pointer| {
            nearest(items.into_iter(), |item| item.1, pointer, [1.0, 1000.0])
                .map(|item| item.0)
        };
        assert_eq!(found([0.9, 800.0]), Some("near"));
        assert_eq!(found([5.0, 1000.0]), None);
    }
}
