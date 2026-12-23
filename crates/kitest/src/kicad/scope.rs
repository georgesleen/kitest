//! Limiting a design to the sheets a test simulates.

use std::collections::BTreeSet;

use super::{Design, KicadError};

/// The sheet path of the sheet that was exported.
pub(crate) const TOP_SHEET: &str = "/";

/// Which sheets of a schematic hierarchy a design simulates.
///
/// The exported sheet is always in scope. A sheet left out is cut at its
/// sheet block: the nets that reach its pins stay as plain nodes, as the
/// hierarchical labels of a sheet tested on its own do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Scope {
    /// The exported sheet's own parts only.
    #[default]
    TopSheet,
    /// The exported sheet and every sheet below it.
    Hierarchy,
    /// The exported sheet and the named sheets, each with the sheets below
    /// it. A name is a path of sheet names from the exported sheet, such as
    /// `MCU` or `MCU/IO`.
    Including(Vec<String>),
}

impl Scope {
    /// The sheet paths, as KiCad writes them, whose parts this scope keeps
    /// besides the top sheet's; `None` keeps every sheet.
    fn roots(&self) -> Option<Vec<String>> {
        match self {
            Self::TopSheet => Some(Vec::new()),
            Self::Hierarchy => None,
            Self::Including(names) => {
                Some(names.iter().map(|name| sheet_path(name)).collect())
            }
        }
    }
}

/// The KiCad sheet path for a sheet named by its path of sheet names.
fn sheet_path(name: &str) -> String {
    format!("/{}/", name.trim_matches('/'))
}

/// A sheet path as a person writes it: sheet names joined by `/`.
fn display(path: &str) -> &str {
    path.trim_matches('/')
}

impl Design {
    /// The design limited to the sheets `scope` keeps.
    ///
    /// # Errors
    ///
    /// [`KicadError::UnknownSheet`] if `scope` names a sheet that holds no
    /// part of the design.
    pub fn scoped(mut self, scope: &Scope) -> Result<Self, KicadError> {
        let Some(roots) = scope.roots() else {
            return Ok(self);
        };
        let sheets: BTreeSet<&str> = self
            .components
            .iter()
            .map(|component| component.sheet.as_str())
            .collect();
        let unknown: Vec<&String> = roots
            .iter()
            .filter(|root| {
                !sheets.iter().any(|sheet| sheet.starts_with(root.as_str()))
            })
            .collect();
        if let Some(root) = unknown.first() {
            let known: BTreeSet<String> = sheets
                .iter()
                .filter(|sheet| **sheet != TOP_SHEET)
                .map(|sheet| display(sheet).to_owned())
                .collect();
            return Err(KicadError::UnknownSheet {
                sheet: display(root).to_owned(),
                known: known.into_iter().collect(),
            });
        }
        let keeps = |sheet: &str| {
            sheet == TOP_SHEET
                || roots.iter().any(|root| sheet.starts_with(root.as_str()))
        };
        self.components.retain(|component| keeps(&component.sheet));
        let kept: BTreeSet<String> = self
            .components
            .iter()
            .map(|component| component.reference.clone())
            .collect();
        for net in &mut self.nets {
            net.nodes.retain(|node| kept.contains(&node.reference));
        }
        self.nets.retain(|net| !net.nodes.is_empty());
        let nets: BTreeSet<&str> =
            self.nets.iter().map(|net| net.name.as_str()).collect();
        self.rails.retain(|rail| nets.contains(rail.as_str()));
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::kicad::{Component, LibraryId, Net, Node, PinKind};

    fn part(reference: &str, sheet: &str, nets: &[&str]) -> Component {
        Component {
            reference: reference.into(),
            value: "1k".into(),
            library: LibraryId {
                library: "Device".into(),
                part: "R".into(),
            },
            fields: BTreeMap::new(),
            pins: nets
                .iter()
                .enumerate()
                .map(|(pin, net)| ((pin + 1).to_string(), (*net).to_owned()))
                .collect(),
            sheet: sheet.into(),
            excluded_from_sim: false,
            dnp: false,
        }
    }

    /// R1 on the top sheet, R2 on `/A/`, R3 on `/A/B/`, R4 on `/C/`, all
    /// joined at `/X`; R4 alone holds the rail `/C/VCC`.
    fn design() -> Design {
        let components = vec![
            part("R1", "/", &["/X", "GND"]),
            part("R2", "/A/", &["/X", "GND"]),
            part("R3", "/A/B/", &["/X", "GND"]),
            part("R4", "/C/", &["/X", "/C/VCC"]),
        ];
        let mut nets: BTreeMap<String, Vec<Node>> = BTreeMap::new();
        for component in &components {
            for (pin, net) in &component.pins {
                nets.entry(net.clone()).or_default().push(Node {
                    reference: component.reference.clone(),
                    pin: pin.clone(),
                    kind: PinKind::Passive,
                });
            }
        }
        Design {
            components,
            parts: BTreeMap::new(),
            nets: nets
                .into_iter()
                .map(|(name, nodes)| Net { name, nodes })
                .collect(),
            rails: vec!["/C/VCC".into(), "GND".into()],
        }
    }

    fn references(design: &Design) -> Vec<&str> {
        design
            .components
            .iter()
            .map(|component| component.reference.as_str())
            .collect()
    }

    #[test]
    fn the_top_sheet_scope_keeps_only_the_exported_sheets_parts() {
        let scoped = design().scoped(&Scope::TopSheet).unwrap();
        assert_eq!(references(&scoped), ["R1"]);
        let x = scoped.net("/X").unwrap();
        assert_eq!(x.nodes.len(), 1);
        assert!(scoped.net("/C/VCC").is_none());
        assert_eq!(scoped.rails, ["GND"]);
    }

    #[test]
    fn the_hierarchy_scope_keeps_everything() {
        assert_eq!(design().scoped(&Scope::Hierarchy).unwrap(), design());
    }

    #[test]
    fn an_included_sheet_brings_the_sheets_below_it() {
        let scoped = design()
            .scoped(&Scope::Including(vec!["A".into()]))
            .unwrap();
        assert_eq!(references(&scoped), ["R1", "R2", "R3"]);
        let nested = design()
            .scoped(&Scope::Including(vec!["/A/B/".into()]))
            .unwrap();
        assert_eq!(references(&nested), ["R1", "R3"]);
    }

    #[test]
    fn an_unknown_sheet_is_named_with_the_sheets_that_exist() {
        let error = design()
            .scoped(&Scope::Including(vec!["D".into()]))
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains("\"D\""), "{message}");
        assert!(message.contains("A, A/B, C"), "{message}");
    }
}
