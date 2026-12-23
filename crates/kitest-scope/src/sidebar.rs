//! The sidebar's list of traces.

use eframe::egui;

use crate::control::Command;
use crate::plot;

/// The traces that match a filter, by index, in the order of their names.
#[derive(Debug, PartialEq)]
struct Listing {
    shown: Vec<usize>,
    hidden: Vec<usize>,
    /// Hidden nodes that no schematic net names.
    internal: Vec<usize>,
}

impl Listing {
    fn new(names: &[String], shown: &[bool], filter: &str) -> Self {
        let filter = filter.trim().to_lowercase();
        let mut listing = Self {
            shown: Vec::new(),
            hidden: Vec::new(),
            internal: Vec::new(),
        };
        for (index, (name, &shown)) in names.iter().zip(shown).enumerate() {
            if !name.to_lowercase().contains(&filter) {
                continue;
            }
            let group = if shown {
                &mut listing.shown
            } else if plot::is_internal_trace(name) {
                &mut listing.internal
            } else {
                &mut listing.hidden
            };
            group.push(index);
        }
        listing
    }
}

/// Lists the traces that match `filter`, the shown ones first. Returns the
/// commands for the traces the user shows or hides.
pub fn show(
    ui: &mut egui::Ui,
    names: &[String],
    shown: &[bool],
    colors: &plot::Colors,
    filter: &mut String,
) -> Vec<Command> {
    let mut commands = Vec::new();
    ui.heading("Traces");
    ui.add(
        egui::TextEdit::singleline(filter)
            .hint_text("Filter")
            .desired_width(f32::INFINITY),
    );
    let listing = Listing::new(names, shown, filter);
    let mut rows = |ui: &mut egui::Ui, indices: &[usize]| {
        for &index in indices {
            let name = &names[index];
            let mut checked = shown[index];
            let mut label = egui::RichText::new(name);
            if let Some(color) = colors.get(index) {
                label = label.color(color);
            }
            if ui.checkbox(&mut checked, label).changed() {
                commands.push(Command::Show {
                    trace: name.clone(),
                    shown: checked,
                });
            }
        }
    };
    egui::ScrollArea::vertical().show(ui, |ui| {
        rows(ui, &listing.shown);
        if !listing.shown.is_empty() && !listing.hidden.is_empty() {
            ui.separator();
        }
        rows(ui, &listing.hidden);
        if !listing.internal.is_empty() {
            ui.add_space(6.0);
            let title = format!("Internal ({})", listing.internal.len());
            egui::CollapsingHeader::new(title)
                .id_salt("internal")
                .show(ui, |ui| rows(ui, &listing.internal));
        }
    });
    commands
}

#[cfg(test)]
mod tests {
    use super::Listing;

    const NAMES: [&str; 5] =
        ["/+5v", "/isns_a", "/isns_b", "net-_u14-bsta_", "xq9.g_int"];

    fn listing(shown: [bool; 5], filter: &str) -> Listing {
        Listing::new(&NAMES.map(str::to_owned), &shown, filter)
    }

    #[test]
    fn shown_traces_come_before_hidden_and_internal_ones() {
        let expected = Listing {
            shown: vec![2, 4],
            hidden: vec![0, 1],
            internal: vec![3],
        };
        assert_eq!(listing([false, false, true, false, true], ""), expected);
    }

    #[test]
    fn a_filter_ignores_case_and_surrounding_space() {
        let expected = Listing {
            shown: vec![2],
            hidden: vec![1],
            internal: vec![],
        };
        assert_eq!(
            listing([true, false, true, false, false], " ISNS "),
            expected
        );
    }
}
