//! A part's pins as terminals, and the groups of pins that join them.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use super::element::node;
use super::netlist::NetlistError;
use super::{Component, LibraryPart};

/// Resistance between two joined terminals, in ohms.
pub(super) const ON_OHMS: f64 = 1e-3;
/// Resistance between two terminals that are apart, in ohms.
pub(super) const OFF_OHMS: f64 = 1e9;

/// Groups of a part's pins, where the pins of each group are joined.
///
/// There is at least one group, each group has two or more pins, and no
/// pin is in two groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinGroups(Vec<Vec<String>>);

impl PinGroups {
    /// Reads groups such as `1-2 3-4` or `1-2, 3-4-5`, or gives why `text`
    /// is not one.
    pub(super) fn parse(text: &str) -> Result<Self, &'static str> {
        let groups: Vec<Vec<String>> = text
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|group| !group.is_empty())
            .map(|group| group.split('-').map(str::to_owned).collect())
            .collect();
        if groups.is_empty() {
            return Err("it names no pins");
        }
        if groups
            .iter()
            .any(|group| group.len() < 2 || group.iter().any(String::is_empty))
        {
            return Err("each group joins two or more pins");
        }
        let mut pins: Vec<&String> = groups.iter().flatten().collect();
        pins.sort_unstable();
        if pins.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("it names a pin more than once");
        }
        Ok(Self(groups))
    }

    /// The groups, each a list of pin numbers.
    pub fn groups(&self) -> &[Vec<String>] {
        &self.0
    }

    /// Every pin number the groups name.
    pub(super) fn pins(&self) -> impl Iterator<Item = &str> {
        self.0.iter().flatten().map(String::as_str)
    }

    /// True if one group has a pin on each terminal of `pair`.
    pub(super) fn joins(
        &self,
        pair: &Pair<'_>,
        terminals: &Terminals<'_>,
    ) -> bool {
        self.0.iter().any(|group| {
            let on = |terminal: &Terminal<'_>| {
                group
                    .iter()
                    .any(|pin| terminals.node(pin) == Some(terminal.node))
            };
            on(&pair.first) && on(&pair.second)
        })
    }
}

impl fmt::Display for PinGroups {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let groups: Vec<String> =
            self.0.iter().map(|group| group.join("-")).collect();
        f.write_str(&groups.join(" "))
    }
}

/// One node of a part, named by the first of its pins on that node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Terminal<'n> {
    pub(super) pin: &'n str,
    pub(super) node: &'n str,
}

/// Two terminals of one part, in pin order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Pair<'n> {
    pub(super) first: Terminal<'n>,
    pub(super) second: Terminal<'n>,
}

impl Pair<'_> {
    /// `stem` with the pins of both terminals, as an element name.
    pub(super) fn name(&self, stem: &str) -> String {
        format!("{stem}_{}_{}", self.first.pin, self.second.pin)
    }

    /// A resistor named for `stem` between the two terminals, joined or
    /// apart.
    pub(super) fn resistor(&self, stem: &str, joined: bool) -> String {
        let ohms = if joined { ON_OHMS } else { OFF_OHMS };
        format!(
            "R{} {} {} {ohms:e}",
            self.name(stem),
            self.first.node,
            self.second.node
        )
    }
}

/// The node of each pin of one placed part.
pub(super) struct Terminals<'n> {
    reference: &'n str,
    node_of: BTreeMap<&'n str, &'n str>,
}

impl<'n> Terminals<'n> {
    /// The pins of `part` placed as `component`, on the nodes `nodes` names.
    pub(super) fn of(
        component: &'n Component,
        part: &'n LibraryPart,
        nodes: &'n BTreeMap<&str, Cow<'_, str>>,
    ) -> Result<Self, NetlistError> {
        let node_of = part
            .pins
            .iter()
            .map(|pin| {
                Ok((pin.number.as_str(), node(component, &pin.number, nodes)?))
            })
            .collect::<Result<_, NetlistError>>()?;
        Ok(Self {
            reference: &component.reference,
            node_of,
        })
    }

    /// The node on pin `pin`, if the part has that pin.
    pub(super) fn node(&self, pin: &str) -> Option<&'n str> {
        self.node_of.get(pin).copied()
    }

    /// Reject the first of `pins` that the part lacks.
    pub(super) fn check<'p>(
        &self,
        mut pins: impl Iterator<Item = &'p str>,
    ) -> Result<(), NetlistError> {
        match pins.find(|pin| !self.node_of.contains_key(pin)) {
            Some(pin) => Err(NetlistError::NoSuchPin {
                reference: self.reference.to_owned(),
                pin: pin.to_owned(),
                pins: self
                    .node_of
                    .keys()
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", "),
            }),
            None => Ok(()),
        }
    }

    /// Each pair of distinct terminals, once, in pin order.
    pub(super) fn pairs(&self) -> Vec<Pair<'n>> {
        let mut terminals: Vec<Terminal<'n>> = Vec::new();
        for (&pin, &node) in &self.node_of {
            if terminals.iter().all(|seen| seen.node != node) {
                terminals.push(Terminal { pin, node });
            }
        }
        let mut pairs = Vec::new();
        for (index, &first) in terminals.iter().enumerate() {
            for &second in &terminals[index + 1..] {
                pairs.push(Pair { first, second });
            }
        }
        pairs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_groups_read_and_print_groups() {
        let groups = PinGroups::parse("1-2, 3-4-5").unwrap();
        assert_eq!(groups.groups().len(), 2);
        assert_eq!(groups.to_string(), "1-2 3-4-5");
    }

    #[test]
    fn pin_groups_reject_lone_repeated_and_missing_pins() {
        for text in ["", " ", "1", "1-2 2-3", "1--2", "-2"] {
            assert!(PinGroups::parse(text).is_err(), "{text:?} parsed");
        }
    }
}
