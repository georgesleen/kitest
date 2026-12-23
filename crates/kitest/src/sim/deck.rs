//! Reading a netlist back to explain a simulator failure in its own terms.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::kicad::is_spice_ground;
use crate::part::{END_OF_PARTS, PartLabel};

/// The key every ground node shares.
const GROUND: &str = "0";
/// Suffix ngspice gives the current through an element.
const BRANCH_SUFFIX: &str = "#branch";
/// Most parts named for one node.
const LISTED_PARTS: usize = 6;

/// Where in a circuit the simulator failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// A node of the netlist and the parts or elements on it.
    Node { name: String, on: Vec<String> },
    /// An element or node inside the model of a part or element.
    Inside { owner: String, item: String },
    /// A name the netlist does not explain.
    Unknown(String),
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Node { name, on } => {
                write!(f, "node {name}")?;
                let (listed, rest) = on.split_at(on.len().min(LISTED_PARTS));
                if !listed.is_empty() {
                    write!(f, ", on {}", listed.join(", "))?;
                }
                if !rest.is_empty() {
                    write!(f, " and {} more", rest.len())?;
                }
                Ok(())
            }
            Self::Inside { owner, item } if item.is_empty() => {
                write!(f, "{owner}")
            }
            Self::Inside { owner, item } => {
                write!(f, "{owner}, at {item} in its model")
            }
            Self::Unknown(name) => write!(f, "{name}"),
        }
    }
}

/// One element line of a netlist, outside every subcircuit definition.
struct Element {
    /// The element name in lowercase.
    name: String,
    /// The tokens after the name, as written.
    tokens: Vec<String>,
    /// How messages name the element.
    owner: String,
}

impl Element {
    /// The element's nodes, as written, in order.
    fn nodes(&self) -> &[String] {
        let count = match self.name.chars().next() {
            Some('x') => self
                .tokens
                .iter()
                .position(|token| {
                    token.contains('=') || token.eq_ignore_ascii_case("params:")
                })
                .unwrap_or(self.tokens.len())
                .saturating_sub(1),
            Some('q' | 'j' | 'm') => 3,
            Some('e' | 'g' | 's' | 't') => 4,
            _ => 2,
        };
        &self.tokens[..count.min(self.tokens.len())]
    }

    /// The nodes the element can join at DC. An element that might join two
    /// nodes counts as joining them.
    fn conducts(&self) -> Vec<&String> {
        let nodes = self.nodes();
        match self.name.chars().next() {
            Some('c' | 'i' | 'g' | 'f') => Vec::new(),
            Some('m') => nodes
                .iter()
                .enumerate()
                .filter(|(terminal, _)| *terminal != 1)
                .map(|(_, node)| node)
                .collect(),
            Some('e' | 's') => nodes.iter().take(2).collect(),
            _ => nodes.iter().collect(),
        }
    }
}

/// A netlist's elements and their connections.
pub(super) struct Deck {
    elements: Vec<Element>,
}

impl Deck {
    pub(super) fn read(netlist: &str) -> Self {
        let mut elements: Vec<Element> = Vec::new();
        let mut label: Option<PartLabel> = None;
        let mut depth = 0usize;
        for line in joined_lines(netlist).iter().skip(1) {
            let lower = line.to_lowercase();
            if lower.starts_with(".subckt") {
                depth += 1;
            } else if lower.starts_with(".ends") {
                depth = depth.saturating_sub(1);
            } else if line == END_OF_PARTS {
                label = None;
            } else if let Some(read) = PartLabel::parse(line) {
                label = Some(read);
            } else if depth == 0
                && line.starts_with(|first: char| first.is_ascii_alphabetic())
            {
                let mut tokens = line.split_whitespace().map(str::to_owned);
                let Some(name) = tokens.next() else { continue };
                elements.push(Element {
                    owner: label
                        .as_ref()
                        .map_or_else(|| name.clone(), PartLabel::to_string),
                    name: name.to_lowercase(),
                    tokens: tokens.collect(),
                });
            }
        }
        Self { elements }
    }

    /// Where the thing ngspice calls `name` is.
    pub(super) fn locate(&self, name: &str) -> Location {
        if let Some(node) = self.node(name) {
            return node;
        }
        let path = name.strip_suffix(BRANCH_SUFFIX).unwrap_or(name);
        // ngspice writes an element inside X1 as `r.x1.r2`, and a node
        // inside it as `x1.out`.
        let inner = match path.split_once('.') {
            Some((letter, rest)) if letter.len() == 1 => rest,
            _ => path,
        };
        let (instance, item) = inner.split_once('.').unwrap_or((inner, ""));
        self.elements
            .iter()
            .find(|element| element.name.eq_ignore_ascii_case(instance))
            .map_or_else(
                || Location::Unknown(name.to_owned()),
                |element| Location::Inside {
                    owner: element.owner.clone(),
                    item: item.to_owned(),
                },
            )
    }

    /// Each part or element whose model holds one of `names`, once.
    pub(super) fn owners(&self, names: &[String]) -> Vec<Location> {
        let mut owners = Vec::new();
        for name in names {
            if let Location::Inside { owner, .. } = self.locate(name) {
                let whole = Location::Inside {
                    owner,
                    item: String::new(),
                };
                if !owners.contains(&whole) {
                    owners.push(whole);
                }
            }
        }
        owners
    }

    /// Whether no element could give the node `name` a DC path to ground.
    pub(super) fn floats(&self, name: &str) -> bool {
        if self.node(name).is_none() {
            return false;
        }
        let mut reached = BTreeSet::from([key(name)]);
        loop {
            let before = reached.len();
            for element in &self.elements {
                let joined: Vec<String> = element
                    .conducts()
                    .into_iter()
                    .map(|node| key(node))
                    .collect();
                if joined.iter().any(|node| reached.contains(node)) {
                    reached.extend(joined);
                }
            }
            if reached.contains(GROUND) {
                return false;
            }
            if reached.len() == before {
                return true;
            }
        }
    }

    /// The netlist node `name`, with each part on it once.
    fn node(&self, name: &str) -> Option<Location> {
        let wanted = key(name);
        let mut spelling = None;
        let mut on: BTreeMap<&str, usize> = BTreeMap::new();
        for (order, element) in self.elements.iter().enumerate() {
            for node in element.nodes() {
                if key(node) == wanted {
                    spelling.get_or_insert(node);
                    on.entry(&element.owner).or_insert(order);
                }
            }
        }
        let mut on: Vec<(&str, usize)> = on.into_iter().collect();
        on.sort_by_key(|(_, order)| *order);
        Some(Location::Node {
            name: spelling?.clone(),
            on: on.into_iter().map(|(owner, _)| owner.to_owned()).collect(),
        })
    }
}

/// The form in which ngspice compares node names.
fn key(node: &str) -> String {
    if is_spice_ground(node) {
        GROUND.to_owned()
    } else {
        node.to_lowercase()
    }
}

/// The lines of `netlist` with each `+` continuation joined to its line.
fn joined_lines(netlist: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in netlist.lines() {
        match (line.trim_start().strip_prefix('+'), lines.last_mut()) {
            (Some(rest), Some(last)) => {
                last.push(' ');
                last.push_str(rest);
            }
            _ => lines.push(line.trim().to_owned()),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETLIST: &str = "\
* title
* part: R1 | / | 10k
R1 VIN /Mid 10k
* part: U3 | /Buck/ | TPS54160
XU3 /Mid /CAN.H GND buck params: gain=2
* part: C1 | / | 1u
C1 /CAN.H /Hang
+ 1u
* part: Q2 | / | AO3400A
MQ2 /Mid /Gate 0 fet
* end of parts
.subckt buck in out gnd
R9 in out 1k
.ends
Vkt1 VIN 0 5";

    fn located(name: &str) -> String {
        Deck::read(NETLIST).locate(name).to_string()
    }

    #[test]
    fn a_node_names_the_parts_on_it() {
        assert_eq!(
            located("/mid"),
            "node /Mid, on R1 (10k), U3 (TPS54160, sheet Buck), Q2 (AO3400A)"
        );
    }

    #[test]
    fn a_node_name_may_hold_a_dot() {
        assert_eq!(
            located("/can.h"),
            "node /CAN.H, on U3 (TPS54160, sheet Buck), C1 (1u)"
        );
    }

    #[test]
    fn a_long_list_of_parts_is_cut_short() {
        let resistors: Vec<String> =
            (1..=9).map(|n| format!("R{n} hub 0 1k")).collect();
        let deck = Deck::read(&format!("* title\n{}", resistors.join("\n")));
        assert_eq!(
            deck.locate("hub").to_string(),
            "node hub, on R1, R2, R3, R4, R5, R6 and 3 more"
        );
    }

    #[test]
    fn a_model_element_or_node_names_its_part() {
        let inside = "U3 (TPS54160, sheet Buck), at b_uvlo in its model";
        assert_eq!(located("b.xu3.b_uvlo#branch"), inside);
        assert_eq!(located("xu3.b_uvlo"), inside);
        assert_eq!(
            located("d.xu3.xinner.d1"),
            "U3 (TPS54160, sheet Buck), at xinner.d1 in its model"
        );
    }

    #[test]
    fn an_element_outside_a_model_names_itself() {
        assert_eq!(located("mq2"), "Q2 (AO3400A)");
        assert_eq!(located("vkt1#branch"), "Vkt1");
        assert_eq!(located("nonsense"), "nonsense");
    }

    #[test]
    fn parts_own_the_names_inside_their_models() {
        let names =
            ["/mid", "xu3.x", "b.xu3.b_y#branch", "xu3.z"].map(str::to_owned);
        let owners = Deck::read(NETLIST).owners(&names);
        let texts: Vec<String> =
            owners.iter().map(Location::to_string).collect();
        assert_eq!(texts, ["U3 (TPS54160, sheet Buck)"]);
    }

    #[test]
    fn only_a_node_nothing_could_ground_floats() {
        let deck = Deck::read(NETLIST);
        assert!(deck.floats("/hang"));
        assert!(deck.floats("/gate"));
        assert!(!deck.floats("/mid"));
        assert!(!deck.floats("/can.h"));
        assert!(!deck.floats("xu3.b_uvlo"));
    }
}
