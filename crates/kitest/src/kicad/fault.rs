//! Part faults that a test injects: an open part, a shorted part, or a
//! bridge between pins.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use super::element::Element;
use super::netlist::NetlistError;
use super::terminals::{PinGroups, Terminals};
use super::{Component, LibraryPart};

/// Suffix of the reference in the names of the elements a fault adds.
const STEM_SUFFIX: &str = "_fault";

/// A fault on one part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The part is gone, and its pins are apart.
    Open,
    /// The part is gone, and its pins are joined.
    Short,
    /// The part stays, and the pins of each group are also joined.
    Bridge(PinGroups),
}

/// A text that does not name a [`Fault`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{text:?} is not a fault: {reason}; write open, short, or the pins to \
     bridge, such as \"1-2\" or \"1-2 3-4\""
)]
pub struct FaultError {
    text: String,
    reason: &'static str,
}

impl FromStr for Fault {
    type Err = FaultError;

    /// Reads `open`, `short`, or groups such as `1-2 3-4`, in any case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let trimmed = text.trim();
        if trimmed.eq_ignore_ascii_case("open") {
            return Ok(Self::Open);
        }
        if trimmed.eq_ignore_ascii_case("short") {
            return Ok(Self::Short);
        }
        PinGroups::parse(trimmed)
            .map(Self::Bridge)
            .map_err(|reason| FaultError {
                text: text.to_owned(),
                reason,
            })
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open => f.write_str("open"),
            Self::Short => f.write_str("short"),
            Self::Bridge(groups) => groups.fmt(f),
        }
    }
}

/// The fault a test gives each part, by reference.
pub type Faults = BTreeMap<String, Fault>;

/// `component` replaced by its pins, joined if `joined` and apart if not.
///
/// Returns `None` if all its pins are on one node.
pub(crate) fn replacement<'a>(
    component: &Component,
    part: &LibraryPart,
    nodes: &BTreeMap<&str, Cow<'_, str>>,
    joined: bool,
) -> Result<Option<Element<'a>>, NetlistError> {
    let terminals = Terminals::of(component, part, nodes)?;
    let lines: Vec<String> = terminals
        .pairs()
        .iter()
        .map(|pair| pair.resistor(&stem(component), joined))
        .collect();
    Ok(resistors(lines))
}

/// `intact`, the element of `component` if it has one, with the pins of
/// each of `groups` also joined.
pub(crate) fn bridged<'a>(
    component: &Component,
    part: &LibraryPart,
    nodes: &BTreeMap<&str, Cow<'_, str>>,
    groups: &PinGroups,
    intact: Option<Element<'a>>,
) -> Result<Option<Element<'a>>, NetlistError> {
    let terminals = Terminals::of(component, part, nodes)?;
    terminals.check(groups.pins())?;
    let bridges = terminals
        .pairs()
        .into_iter()
        .filter(|pair| groups.joins(pair, &terminals))
        .map(|pair| pair.resistor(&stem(component), true));
    let Some(element) = intact else {
        let lines: Vec<String> = bridges.collect();
        return Ok(resistors(lines));
    };
    let line = std::iter::once(element.line.clone())
        .chain(bridges)
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Some(Element { line, ..element }))
}

/// The element of `lines`, a fault's resistors, or `None` if there are none.
fn resistors<'a>(lines: Vec<String>) -> Option<Element<'a>> {
    (!lines.is_empty()).then(|| Element {
        line: lines.join("\n"),
        card: None,
        defaulted: false,
        transistor: None,
    })
}

/// The stem of the names of the elements a fault adds to `component`.
fn stem(component: &Component) -> String {
    format!("{}{STEM_SUFFIX}", component.reference)
}

#[cfg(test)]
mod tests {
    use super::super::{LibraryId, LibraryPin, PinKind};
    use super::*;

    /// U1 with `pins` as `(number, net)`.
    fn part(pins: &[(&str, &str)]) -> (Component, LibraryPart) {
        let component = Component {
            reference: "U1".into(),
            value: "chip".into(),
            library: LibraryId {
                library: "lib".into(),
                part: "chip".into(),
            },
            fields: BTreeMap::new(),
            pins: pins
                .iter()
                .map(|(pin, net)| ((*pin).to_owned(), (*net).to_owned()))
                .collect(),
            sheet: "/".into(),
            excluded_from_sim: false,
            dnp: false,
        };
        let part = LibraryPart {
            fields: BTreeMap::new(),
            pins: pins
                .iter()
                .map(|(number, _)| LibraryPin {
                    number: (*number).to_owned(),
                    name: String::new(),
                    kind: PinKind::Passive,
                })
                .collect(),
        };
        (component, part)
    }

    const PINS: &[(&str, &str)] = &[("1", "a"), ("2", "b"), ("3", "c")];

    /// The element text of U1 on `PINS` with `fault`, intact as `XU1 a b c chip`.
    fn lines(fault: &str) -> Result<String, NetlistError> {
        let (component, part) = part(PINS);
        let nodes = PINS
            .iter()
            .map(|(_, net)| (*net, Cow::Borrowed(*net)))
            .collect();
        let intact = Element {
            line: "XU1 a b c chip".to_owned(),
            card: Some(Cow::Borrowed(".subckt chip")),
            defaulted: false,
            transistor: None,
        };
        let result = match fault.parse().unwrap() {
            Fault::Open => replacement(&component, &part, &nodes, false),
            Fault::Short => replacement(&component, &part, &nodes, true),
            Fault::Bridge(groups) => {
                bridged(&component, &part, &nodes, &groups, Some(intact))
            }
        };
        result.map(|item| item.map(|element| element.line).unwrap_or_default())
    }

    #[test]
    fn a_fault_reads_open_short_and_pin_groups() {
        assert_eq!(" Open ".parse(), Ok(Fault::Open));
        assert_eq!("SHORT".parse(), Ok(Fault::Short));
        assert_eq!("6-7".parse::<Fault>().unwrap().to_string(), "6-7");
        assert!("closed".parse::<Fault>().is_err());
    }

    #[test]
    fn an_open_part_leaves_its_pins_apart() {
        assert_eq!(
            lines("open").unwrap(),
            "RU1_fault_1_2 a b 1e9\nRU1_fault_1_3 a c 1e9\nRU1_fault_2_3 b c 1e9"
        );
    }

    #[test]
    fn a_shorted_part_joins_all_its_pins() {
        assert_eq!(
            lines("short").unwrap(),
            "RU1_fault_1_2 a b 1e-3\nRU1_fault_1_3 a c 1e-3\nRU1_fault_2_3 b c 1e-3"
        );
    }

    #[test]
    fn a_bridge_keeps_the_part_and_joins_only_the_named_pins() {
        assert_eq!(
            lines("2-3").unwrap(),
            "XU1 a b c chip\nRU1_fault_2_3 b c 1e-3"
        );
    }

    #[test]
    fn a_bridge_to_a_pin_the_part_lacks_is_rejected() {
        assert!(matches!(
            lines("2-9"),
            Err(NetlistError::NoSuchPin { pin, .. }) if pin == "9"
        ));
    }
}
