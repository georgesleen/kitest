//! Buttons, switches and jumpers, whose position a test sets.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use super::element::{Element, node, reference_prefix};
use super::netlist::NetlistError;
use super::{Component, LibraryPart};

/// Reference prefixes of the parts kitest sets as actuators.
const PREFIXES: &[&str] = &["SW", "JP"];
/// Resistance between two joined pins, in ohms.
const ON_OHMS: f64 = 1e-3;
/// Resistance between two pins that are apart, in ohms.
const OFF_OHMS: f64 = 1e9;
/// Time a timed change takes to complete, in seconds.
const EDGE_SECONDS: f64 = 1e-9;
/// Control voltage of a timed switch while joined; it is 0 V while apart.
const CONTROL_VOLTS: f64 = 1.0;
/// Name of the switch model that timed changes use.
const SWITCH_MODEL: &str = "kitest_actuator";
/// Prefix of the control node that drives one timed switch.
const CONTROL_PREFIX: &str = "kt_actuator_";
/// Marker of a symbol bridged by default, as in `SolderJumper_3_Bridged12`.
const BRIDGED_MARKER: &str = "_Bridged";

/// Which pins of an actuator are joined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Position {
    /// No pins are joined.
    Open,
    /// All pins are joined.
    Closed,
    /// The pins of each group are joined; the groups stay apart.
    Joined(Vec<Vec<String>>),
}

/// A text that does not name a [`Position`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{text:?} is not a position: {reason}; write open, closed, or the pins \
     to join, such as \"1-2\" or \"1-2 3-4\""
)]
pub struct PositionError {
    text: String,
    reason: &'static str,
}

impl FromStr for Position {
    type Err = PositionError;

    /// Reads `open`, `closed`, or groups such as `1-2 3-4`, in any case.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let error = |reason| PositionError {
            text: text.to_owned(),
            reason,
        };
        let trimmed = text.trim();
        if trimmed.eq_ignore_ascii_case("open") {
            return Ok(Self::Open);
        }
        if trimmed.eq_ignore_ascii_case("closed") {
            return Ok(Self::Closed);
        }
        let groups: Vec<Vec<String>> = trimmed
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|group| !group.is_empty())
            .map(|group| group.split('-').map(str::to_owned).collect())
            .collect();
        if groups.is_empty() {
            return Err(error("it names no pins"));
        }
        if groups
            .iter()
            .any(|group| group.len() < 2 || group.iter().any(String::is_empty))
        {
            return Err(error("each group joins two or more pins"));
        }
        let mut pins: Vec<&String> = groups.iter().flatten().collect();
        pins.sort_unstable();
        if pins.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(error("it names a pin more than once"));
        }
        Ok(Self::Joined(groups))
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open => f.write_str("open"),
            Self::Closed => f.write_str("closed"),
            Self::Joined(groups) => {
                let groups: Vec<String> =
                    groups.iter().map(|group| group.join("-")).collect();
                f.write_str(&groups.join(" "))
            }
        }
    }
}

impl Position {
    /// The position of a symbol named `part` before a test sets it.
    ///
    /// A name with `_Bridged` is closed, and with `_Bridged12` joins pins 1
    /// and 2. Any other name is open.
    pub fn default_for(part: &str) -> Self {
        let Some((_, after)) = part.split_once(BRIDGED_MARKER) else {
            return Self::Open;
        };
        let pins: String =
            after.chars().take_while(char::is_ascii_digit).collect();
        if pins.len() < 2 {
            Self::Closed
        } else {
            Self::Joined(vec![pins.chars().map(String::from).collect()])
        }
    }

    /// The pin numbers this position names.
    fn pins(&self) -> impl Iterator<Item = &str> {
        let groups: &[Vec<String>] = match self {
            Self::Joined(groups) => groups,
            Self::Open | Self::Closed => &[],
        };
        groups.iter().flatten().map(String::as_str)
    }

    /// True if this position joins `first` and `second`, where `node_of`
    /// gives the node of each pin, so stacked pins count as one.
    fn joins(
        &self,
        first: &str,
        second: &str,
        node_of: &BTreeMap<&str, &str>,
    ) -> bool {
        match self {
            Self::Open => false,
            Self::Closed => true,
            Self::Joined(groups) => groups.iter().any(|group| {
                let on = |target: &str| {
                    group.iter().any(|pin| {
                        node_of.get(pin.as_str()).copied() == Some(target)
                    })
                };
                on(first) && on(second)
            }),
        }
    }
}

/// An actuator's position from time zero, and the times it changes.
#[derive(Debug, Clone, PartialEq)]
pub struct Actuation {
    initial: Position,
    changes: Vec<(f64, Position)>,
}

impl Actuation {
    /// An actuator held at `position` for the whole analysis.
    pub fn fixed(position: Position) -> Self {
        Self {
            initial: position,
            changes: Vec::new(),
        }
    }

    /// A button released at time zero and pressed at `at`, in seconds.
    pub fn press(at: f64) -> Self {
        Self::fixed(Position::Open).then(at, Position::Closed)
    }

    /// This actuation, then a change to `position` at `at`, in seconds.
    ///
    /// Each change must come after the one before it.
    #[must_use]
    pub fn then(mut self, at: f64, position: Position) -> Self {
        self.changes.push((at, position));
        self
    }

    /// Every position in time order, starting with the one at time zero.
    fn positions(&self) -> impl Iterator<Item = &Position> {
        std::iter::once(&self.initial)
            .chain(self.changes.iter().map(|(_, position)| position))
    }
}

impl From<Position> for Actuation {
    fn from(position: Position) -> Self {
        Self::fixed(position)
    }
}

/// The actuation a test gives each part, by reference.
pub type Positions = BTreeMap<String, Actuation>;

/// True if an unmodeled `component` is a button, switch or jumper.
pub(crate) fn is_actuator(component: &Component) -> bool {
    let prefix = reference_prefix(component);
    PREFIXES
        .iter()
        .any(|actuator| prefix.eq_ignore_ascii_case(actuator))
}

/// `component` as one switch between each pair of its pin nodes, set by
/// `actuation`, or by its symbol's default position without one.
///
/// Returns `None` if all its pins are on one node.
pub(crate) fn element<'a>(
    component: &Component,
    part: &LibraryPart,
    nodes: &BTreeMap<&str, Cow<'_, str>>,
    actuation: Option<&Actuation>,
) -> Result<Option<Element<'a>>, NetlistError> {
    let actuation = actuation.cloned().unwrap_or_else(|| {
        Actuation::fixed(Position::default_for(&component.library.part))
    });
    let node_of: BTreeMap<&str, &str> = part
        .pins
        .iter()
        .map(|pin| {
            Ok((pin.number.as_str(), node(component, &pin.number, nodes)?))
        })
        .collect::<Result<_, NetlistError>>()?;
    check(component, &actuation, &node_of)?;

    let mut lines = Vec::new();
    let mut timed = false;
    for [(first_pin, first), (second_pin, second)] in terminal_pairs(&node_of) {
        let states: Vec<bool> = actuation
            .positions()
            .map(|position| position.joins(first, second, &node_of))
            .collect();
        let name = format!("{}_{first_pin}_{second_pin}", component.reference);
        if states.iter().all(|&state| state == states[0]) {
            let ohms = if states[0] { ON_OHMS } else { OFF_OHMS };
            lines.push(format!("R{name} {first} {second} {ohms:e}"));
        } else {
            timed = true;
            let control = format!("{CONTROL_PREFIX}{name}");
            lines.push(format!(
                "S{name} {first} {second} {control} 0 {SWITCH_MODEL}"
            ));
            lines.push(format!(
                "V{control} {control} 0 PWL({})",
                pwl(&actuation, &states)
            ));
        }
    }
    if lines.is_empty() {
        return Ok(None);
    }
    Ok(Some(Element {
        line: lines.join("\n"),
        card: timed.then(|| {
            Cow::Owned(format!(
                ".model {SWITCH_MODEL} sw(ron={ON_OHMS:e} roff={OFF_OHMS:e} \
                 vt={} vh=0)",
                CONTROL_VOLTS / 2.0
            ))
        }),
        defaulted: false,
        transistor: None,
    }))
}

/// Reject an actuation that names a pin `component` lacks, or whose changes
/// are not in time order.
fn check(
    component: &Component,
    actuation: &Actuation,
    node_of: &BTreeMap<&str, &str>,
) -> Result<(), NetlistError> {
    let reference = || component.reference.clone();
    if let Some(pin) = actuation
        .positions()
        .flat_map(Position::pins)
        .find(|pin| !node_of.contains_key(pin))
    {
        return Err(NetlistError::ActuatorPin {
            reference: reference(),
            pin: pin.to_owned(),
            pins: node_of.keys().copied().collect::<Vec<_>>().join(", "),
        });
    }
    let mut earliest = 0.0;
    for &(at, _) in &actuation.changes {
        if !at.is_finite() || at <= earliest {
            return Err(NetlistError::ActuationTime {
                reference: reference(),
                at,
            });
        }
        earliest = at + EDGE_SECONDS;
    }
    Ok(())
}

/// Each pair of an actuator's terminals, once, as `(pin, node)` in pin
/// order, where a terminal is a node and the first pin on it.
fn terminal_pairs<'n>(
    node_of: &BTreeMap<&'n str, &'n str>,
) -> Vec<[(&'n str, &'n str); 2]> {
    let mut terminals: Vec<(&str, &str)> = Vec::new();
    for (&pin, &node) in node_of {
        if terminals.iter().all(|&(_, seen)| seen != node) {
            terminals.push((pin, node));
        }
    }
    let mut pairs = Vec::new();
    for (index, &first) in terminals.iter().enumerate() {
        for &second in &terminals[index + 1..] {
            pairs.push([first, second]);
        }
    }
    pairs
}

/// PWL points for the control node of a switch, given its state in each
/// position of `actuation`.
fn pwl(actuation: &Actuation, states: &[bool]) -> String {
    let volts = |joined: bool| if joined { CONTROL_VOLTS } else { 0.0 };
    let mut previous = states[0];
    let mut points = vec![format!("0 {}", volts(previous))];
    for (&(at, _), &joined) in actuation.changes.iter().zip(&states[1..]) {
        if joined != previous {
            points.push(format!("{at:e} {}", volts(previous)));
            points.push(format!("{:e} {}", at + EDGE_SECONDS, volts(joined)));
            previous = joined;
        }
    }
    points.join(" ")
}

#[cfg(test)]
mod tests {
    use super::super::{LibraryId, LibraryPin, PinKind};
    use super::*;

    /// A placed actuator of symbol `symbol` with `pins` as `(number, net)`.
    fn actuator(
        symbol: &str,
        pins: &[(&str, &str)],
    ) -> (Component, LibraryPart) {
        let component = Component {
            reference: "SW1".into(),
            value: symbol.into(),
            library: LibraryId {
                library: "lib".into(),
                part: symbol.into(),
            },
            fields: BTreeMap::new(),
            pins: pins
                .iter()
                .map(|(pin, net)| ((*pin).to_owned(), (*net).to_owned()))
                .collect(),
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

    /// The element text of `symbol` on `pins`, set by `actuation`.
    fn lines(
        symbol: &str,
        pins: &[(&str, &str)],
        actuation: Option<&Actuation>,
    ) -> Result<String, NetlistError> {
        let (component, part) = actuator(symbol, pins);
        let nodes = pins
            .iter()
            .map(|(_, net)| (*net, Cow::Borrowed(*net)))
            .collect();
        element(&component, &part, &nodes, actuation)
            .map(|item| item.map(|element| element.line).unwrap_or_default())
    }

    const TWO: &[(&str, &str)] = &[("1", "a"), ("2", "b")];
    const THREE: &[(&str, &str)] = &[("1", "a"), ("2", "c"), ("3", "b")];

    #[test]
    fn a_position_reads_open_closed_and_pin_groups() {
        assert_eq!("Open".parse(), Ok(Position::Open));
        assert_eq!(" closed ".parse(), Ok(Position::Closed));
        let groups: Position = "1-2, 3-4-5".parse().unwrap();
        assert_eq!(groups.to_string(), "1-2 3-4-5");
    }

    #[test]
    fn a_position_rejects_lone_repeated_and_missing_pins() {
        for text in ["", "1", "1-2 2-3", "1--2", "-2"] {
            assert!(text.parse::<Position>().is_err(), "{text:?} parsed");
        }
    }

    #[test]
    fn a_symbol_name_gives_the_default_position() {
        assert_eq!(Position::default_for("SW_Push"), Position::Open);
        assert_eq!(
            Position::default_for("SolderJumper_2_Open"),
            Position::Open
        );
        assert_eq!(
            Position::default_for("SolderJumper_2_Bridged"),
            Position::Closed
        );
        assert_eq!(
            Position::default_for("SolderJumper_3_Bridged12"),
            "1-2".parse().unwrap()
        );
        assert_eq!(
            Position::default_for("Jumper_3_Bridged123"),
            "1-2-3".parse().unwrap()
        );
    }

    #[test]
    fn an_unset_button_is_open() {
        assert_eq!(lines("SW_Push", TWO, None).unwrap(), "RSW1_1_2 a b 1e9");
    }

    #[test]
    fn a_closed_button_joins_its_pins() {
        let closed = Actuation::fixed(Position::Closed);
        assert_eq!(
            lines("SW_Push", TWO, Some(&closed)).unwrap(),
            "RSW1_1_2 a b 1e-3"
        );
    }

    #[test]
    fn stacked_pins_are_one_terminal() {
        let pins = [("1", "a"), ("2", "a"), ("3", "b"), ("4", "b")];
        assert_eq!(lines("SW_Push", &pins, None).unwrap(), "RSW1_1_3 a b 1e9");
    }

    #[test]
    fn a_part_on_one_node_has_no_element() {
        let (component, part) = actuator("SW_Push", &[("1", "a"), ("2", "a")]);
        let nodes = [("a", Cow::Borrowed("a"))].into_iter().collect();
        assert_eq!(element(&component, &part, &nodes, None).unwrap(), None);
    }

    #[test]
    fn a_three_pin_jumper_joins_only_the_named_pair() {
        let text = lines("SolderJumper_3_Bridged12", THREE, None).unwrap();
        assert_eq!(
            text,
            "RSW1_1_2 a c 1e-3\nRSW1_1_3 a b 1e9\nRSW1_2_3 c b 1e9"
        );
        let other = Actuation::fixed("2-3".parse().unwrap());
        let text =
            lines("SolderJumper_3_Bridged12", THREE, Some(&other)).unwrap();
        assert_eq!(
            text,
            "RSW1_1_2 a c 1e9\nRSW1_1_3 a b 1e9\nRSW1_2_3 c b 1e-3"
        );
    }

    #[test]
    fn a_press_switches_on_a_control_schedule() {
        let (component, part) = actuator("SW_Push", TWO);
        let nodes = TWO
            .iter()
            .map(|(_, net)| (*net, Cow::Borrowed(*net)))
            .collect();
        let press = Actuation::press(0.5).then(2.0, Position::Open);
        let element = element(&component, &part, &nodes, Some(&press))
            .unwrap()
            .unwrap();
        assert_eq!(
            element.line,
            "SSW1_1_2 a b kt_actuator_SW1_1_2 0 kitest_actuator\n\
             Vkt_actuator_SW1_1_2 kt_actuator_SW1_1_2 0 \
             PWL(0 0 5e-1 0 5.00000001e-1 1 2e0 1 2.000000001e0 0)"
        );
        assert!(
            element
                .card
                .unwrap()
                .starts_with(".model kitest_actuator sw(")
        );
    }

    #[test]
    fn a_change_that_keeps_a_pair_keeps_its_resistor_fixed() {
        let changes = Actuation::fixed("1-2".parse().unwrap())
            .then(1e-3, Position::Closed);
        let text =
            lines("SolderJumper_3_Bridged12", THREE, Some(&changes)).unwrap();
        assert!(text.starts_with("RSW1_1_2 a c 1e-3\nSSW1_1_3"), "{text}");
    }

    #[test]
    fn a_pin_the_part_lacks_is_rejected() {
        let bad = Actuation::fixed("1-3".parse().unwrap());
        assert!(matches!(
            lines("SW_Push", TWO, Some(&bad)),
            Err(NetlistError::ActuatorPin { pin, .. }) if pin == "3"
        ));
    }

    #[test]
    fn changes_out_of_time_order_are_rejected() {
        for at in [0.0, -1.0, f64::NAN] {
            let bad = Actuation::press(at);
            assert!(matches!(
                lines("SW_Push", TWO, Some(&bad)),
                Err(NetlistError::ActuationTime { .. })
            ));
        }
        let late = Actuation::press(2e-3).then(1e-3, Position::Open);
        assert!(lines("SW_Push", TWO, Some(&late)).is_err());
    }
}
