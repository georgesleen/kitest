//! The colors of the shown traces.

use eframe::egui::Color32;

/// The trace colors, in the order they are given out.
const PALETTE: [Color32; 8] = [
    Color32::from_rgb(86, 180, 233),
    Color32::from_rgb(230, 159, 0),
    Color32::from_rgb(0, 158, 115),
    Color32::from_rgb(204, 121, 167),
    Color32::from_rgb(240, 228, 66),
    Color32::from_rgb(213, 94, 0),
    Color32::from_rgb(0, 114, 178),
    Color32::from_rgb(160, 160, 160),
];

/// Each shown trace's color, which it keeps until it is hidden.
///
/// Two shown traces share a color only when more are shown than the palette
/// holds.
#[derive(Debug, Default)]
pub struct Colors {
    /// Each trace's place in the palette, or `None` for a hidden trace.
    places: Vec<Option<usize>>,
}

impl Colors {
    /// Gives each newly shown trace a color and takes back each hidden one's.
    ///
    /// `shown` holds one flag per trace.
    pub fn update(&mut self, shown: &[bool]) {
        self.places.resize(shown.len(), None);
        for (place, &shown) in self.places.iter_mut().zip(shown) {
            if !shown {
                *place = None;
            }
        }
        for (trace, &shown) in shown.iter().enumerate() {
            if shown && self.places[trace].is_none() {
                self.places[trace] = Some(self.least_used());
            }
        }
    }

    /// Reorders the colors from the traces named `from` to those named `to`.
    pub fn rename(&mut self, from: &[String], to: &[String]) {
        self.places = to
            .iter()
            .map(|name| {
                let old = from.iter().position(|old| old == name)?;
                self.places.get(old).copied().flatten()
            })
            .collect();
    }

    /// The color of `trace`, or `None` if it is hidden.
    pub fn get(&self, trace: usize) -> Option<Color32> {
        self.places
            .get(trace)
            .copied()
            .flatten()
            .map(|place| PALETTE[place])
    }

    /// The first of the palette's places that the fewest traces hold.
    fn least_used(&self) -> usize {
        let holders = |place: &usize| {
            self.places
                .iter()
                .flatten()
                .filter(|&held| held == place)
                .count()
        };
        (0..PALETTE.len()).min_by_key(holders).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::{Colors, PALETTE};

    #[test]
    fn hidden_traces_take_no_color() {
        let mut shown = [false; 20];
        for trace in [1, 9, 17] {
            shown[trace] = true;
        }
        let mut colors = Colors::default();
        colors.update(&shown);
        assert_eq!(colors.get(0), None);
        for (place, trace) in [1, 9, 17].into_iter().enumerate() {
            assert_eq!(colors.get(trace), Some(PALETTE[place]));
        }
    }

    #[test]
    fn a_trace_keeps_its_color_while_others_come_and_go() {
        let mut colors = Colors::default();
        colors.update(&[true, true, false]);
        colors.update(&[false, true, false]);
        assert_eq!(colors.get(1), Some(PALETTE[1]));
        colors.update(&[false, true, true]);
        assert_eq!(colors.get(1), Some(PALETTE[1]));
        assert_eq!(colors.get(2), Some(PALETTE[0]));
    }

    #[test]
    fn colors_repeat_evenly_past_the_palette() {
        let count = PALETTE.len() + 1;
        let mut colors = Colors::default();
        colors.update(&vec![true; count]);
        assert_eq!(colors.get(count - 1), Some(PALETTE[0]));
    }

    #[test]
    fn colors_follow_names_to_new_places() {
        let names = |names: &[&str]| -> Vec<String> {
            names.iter().map(|&name| name.to_owned()).collect()
        };
        let mut colors = Colors::default();
        colors.update(&[true, true]);
        colors.rename(&names(&["a", "b"]), &names(&["b", "new", "a"]));
        assert_eq!(colors.get(0), Some(PALETTE[1]));
        assert_eq!(colors.get(1), None);
        assert_eq!(colors.get(2), Some(PALETTE[0]));
    }
}
