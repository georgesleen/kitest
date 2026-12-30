//! Boards joined at their connectors and simulated as one design.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::netlist::{Netlist, NetlistError, PartSettings};
use super::node::node_name;
use super::rail::is_ground;
use super::{Component, Design};
use crate::models::definitions;
use crate::part::{END_OF_PARTS, PartLabel};
use crate::{ModelKind, ModelLibrary};

/// What separates a board's name from a reference or a net on it.
pub(crate) const BOARD_SEPARATOR: char = ':';
/// Resistance to SPICE ground that gives a voltage to contacts that no
/// simulated part touches.
const ISOLATED_OHMS: f64 = 1e12;

/// Boards joined at their connectors.
///
/// A part or a net is written with the name of its board before it, such as
/// `card:R1` or `card:/OUT`. No net is SPICE ground: a test gives 0 V to the
/// ground net of one board.
#[derive(Debug, Clone, PartialEq)]
pub struct Bench {
    /// Every board as one design, with the board names in its names.
    design: Design,
    boards: Vec<String>,
    mates: Vec<Mate>,
}

/// What carries the signals between two mated connectors.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Through {
    /// Nothing: the mated pins are the same node.
    #[default]
    Direct,
    /// A resistance in ohms and an inductance in henries in each contact,
    /// ground contacts included.
    Contacts { ohms: f64, henries: f64 },
    /// A transmission line for each signal, with its return through the
    /// first contact that is ground on both boards. `z0` is in ohms and
    /// `delay` in seconds. `ohms` is the resistance of each conductor,
    /// ground included.
    Cable { z0: f64, delay: f64, ohms: f64 },
    /// The subcircuit `name` in the SPICE file `library`. Its ports are every
    /// contact on the first connector in pin order, then every contact on the
    /// second connector in the same order.
    Subcircuit { library: PathBuf, name: String },
}

/// How two connectors mate.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mating {
    pub through: Through,
    /// The pin of the second connector that each pin of the first one
    /// touches. `None` joins the pins that have the same number.
    pub pins: Option<BTreeMap<String, String>>,
    /// Accept a mate that joins different nets of one board.
    pub allow_shorts: bool,
}

/// Two connectors that are plugged together.
#[derive(Debug, Clone, PartialEq)]
struct Mate {
    first: String,
    second: String,
    through: Through,
    contacts: Vec<Contact>,
}

/// One pin of each connector, and the net that it is on.
#[derive(Debug, Clone, PartialEq)]
struct Contact {
    first: Terminal,
    second: Terminal,
}

#[derive(Debug, Clone, PartialEq)]
struct Terminal {
    number: String,
    net: String,
}

impl Contact {
    fn is_ground(&self) -> bool {
        is_ground(&self.first.net) && is_ground(&self.second.net)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BenchError {
    #[error("{0:?} is not a board name; use letters, digits, \"_\" and \"-\"")]
    BoardName(String),

    #[error("the bench already has a board named {0:?}")]
    DuplicateBoard(String),

    #[error(
        "{reference:?} is not a connector on the bench; write a board and a \
         reference, such as \"card:J1\". Connectors: {}",
        known.join(", ")
    )]
    NoConnector {
        reference: String,
        known: Vec<String>,
    },

    #[error("{0} is not placed on its board, so it cannot mate")]
    NotPlaced(String),

    #[error("{0} is already mated")]
    AlreadyMated(String),

    #[error(
        "{first} and {second} do not fit: {} on one of them only; give pins \
         to say which pins touch",
        pin_list(.unmatched)
    )]
    PinsDiffer {
        first: String,
        second: String,
        unmatched: Vec<String>,
    },

    #[error("{reference} has no pin {pin}")]
    NoSuchPin { reference: String, pin: String },

    #[error("{reference} pin {pin} touches more than one pin")]
    PinUsedTwice { reference: String, pin: String },

    #[error(
        "mating {first} and {second} shorts nets of one board:{}\nIf this is \
         intended, allow shorts for this mate",
        shorts.iter().map(|short| format!("\n  - {short}")).collect::<String>()
    )]
    Shorts {
        first: String,
        second: String,
        shorts: Vec<String>,
    },

    #[error(
        "a cable from {first} to {second} has no return: no contact is ground \
         on both boards"
    )]
    NoReturn { first: String, second: String },

    #[error("a mate has {name} = {value}; give {expected}")]
    BadValue {
        name: &'static str,
        value: f64,
        expected: &'static str,
    },

    #[error("could not read {}", path.display())]
    ReadLibrary {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{} has no .subckt {name:?}", path.display())]
    NoSubcircuit { path: PathBuf, name: String },

    #[error(
        "the subcircuit {name} has {ports} ports, but {contacts} contacts \
         need {}: one at each end of each contact",
        2 * contacts
    )]
    PortCount {
        name: String,
        ports: usize,
        contacts: usize,
    },
}

impl Default for Bench {
    fn default() -> Self {
        Self::new()
    }
}

impl Bench {
    /// A bench without boards.
    pub fn new() -> Self {
        Self {
            design: Design {
                components: Vec::new(),
                parts: BTreeMap::new(),
                nets: Vec::new(),
                rails: Vec::new(),
            },
            boards: Vec::new(),
            mates: Vec::new(),
        }
    }

    /// Put `board` on the bench under `name`.
    ///
    /// # Errors
    ///
    /// [`BenchError::BoardName`] or [`BenchError::DuplicateBoard`]. SPICE
    /// ignores case, so two names that differ only in case are the same.
    pub fn add(&mut self, name: &str, board: Design) -> Result<(), BenchError> {
        let valid = |character: char| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
        };
        if name.is_empty() || !name.chars().all(valid) {
            return Err(BenchError::BoardName(name.to_owned()));
        }
        if self
            .boards
            .iter()
            .any(|used| used.eq_ignore_ascii_case(name))
        {
            return Err(BenchError::DuplicateBoard(name.to_owned()));
        }
        self.boards.push(name.to_owned());

        let on_board = |text: &str| format!("{name}{BOARD_SEPARATOR}{text}");
        let mut renamed = BTreeMap::new();
        for (id, part) in board.parts {
            let mut unique = id.clone();
            if self.design.parts.get(&id).is_some_and(|used| *used != part) {
                unique.part = on_board(&id.part);
                renamed.insert(id, unique.clone());
            }
            self.design.parts.insert(unique, part);
        }
        for mut component in board.components {
            component.reference = on_board(&component.reference);
            for net in component.pins.values_mut() {
                *net = on_board(net);
            }
            if let Some(library) = renamed.get(&component.library) {
                component.library = library.clone();
            }
            self.design.components.push(component);
        }
        for mut net in board.nets {
            net.name = on_board(&net.name);
            for node in &mut net.nodes {
                node.reference = on_board(&node.reference);
            }
            self.design.nets.push(net);
        }
        self.design
            .rails
            .extend(board.rails.iter().map(|rail| on_board(rail)));
        Ok(())
    }

    /// Plug connector `first` into connector `second`, each written as
    /// `card:J1`.
    ///
    /// Every numbered pin must be on both connectors, unless `mating` gives
    /// the pins. A shell or a mounting pad, such as `MP`, does not mate.
    pub fn mate(
        &mut self,
        first: &str,
        second: &str,
        mating: Mating,
    ) -> Result<(), BenchError> {
        let contacts = {
            let one = self.connector(first)?;
            let other = self.connector(second)?;
            match &mating.pins {
                Some(pins) => given_contacts(one, other, pins)?,
                None => numbered_contacts(one, other)?,
            }
        };
        if !mating.allow_shorts {
            let shorts = shorts(&contacts);
            if !shorts.is_empty() {
                return Err(BenchError::Shorts {
                    first: first.to_owned(),
                    second: second.to_owned(),
                    shorts,
                });
            }
        }
        let mate = Mate {
            first: first.to_owned(),
            second: second.to_owned(),
            through: mating.through,
            contacts,
        };
        mate.validate()?;
        self.mates.push(mate);
        Ok(())
    }

    /// The bench as a SPICE netlist body, with models bound as
    /// [`Design::netlist_with`] binds them. `settings` names a part with its
    /// board, such as `card:R1`.
    pub fn netlist_with(
        &self,
        libraries: &[ModelLibrary],
        settings: &PartSettings,
    ) -> Result<Netlist, NetlistError> {
        let mut netlist = self.design.netlist_with(libraries, settings)?;
        let mut lines = self.mate_lines();
        lines.extend(self.isolated_lines(&netlist.text));
        if !lines.is_empty() {
            lines.push(END_OF_PARTS.to_owned());
        }
        for line in lines {
            netlist.text.push('\n');
            netlist.text.push_str(&line);
        }
        Ok(netlist)
    }

    /// The placed and free connector written as `reference`.
    fn connector(&self, reference: &str) -> Result<&Component, BenchError> {
        let component = self.design.component(reference).ok_or_else(|| {
            BenchError::NoConnector {
                reference: reference.to_owned(),
                known: self
                    .design
                    .components
                    .iter()
                    .filter(|component| {
                        super::element::reference_prefix(component) == "J"
                    })
                    .map(|component| component.reference.clone())
                    .collect(),
            }
        })?;
        if component.dnp {
            return Err(BenchError::NotPlaced(reference.to_owned()));
        }
        if self
            .mates
            .iter()
            .any(|mate| mate.first == reference || mate.second == reference)
        {
            return Err(BenchError::AlreadyMated(reference.to_owned()));
        }
        Ok(component)
    }

    /// The elements of every mate, each under a label.
    fn mate_lines(&self) -> Vec<String> {
        let mut same_node = Groups::default();
        let mut lines = Vec::new();
        for mate in &self.mates {
            lines.push(mate.label().comment());
            mate.elements(&mut same_node, &mut lines);
        }
        lines
    }

    /// A resistor to SPICE ground for each group of mated nets that no
    /// element in `text` touches.
    fn isolated_lines(&self, text: &str) -> Vec<String> {
        let touched: BTreeSet<&str> = text
            .lines()
            .filter(|line| !line.starts_with('*'))
            .flat_map(str::split_whitespace)
            .collect();
        let mut groups = Groups::default();
        let nets = || {
            self.mates
                .iter()
                .flat_map(|mate| &mate.contacts)
                .flat_map(|contact| [&contact.first.net, &contact.second.net])
        };
        for contact in self.mates.iter().flat_map(|mate| &mate.contacts) {
            groups.join(&contact.first.net, &contact.second.net);
        }
        let mut anchored: BTreeSet<String> = nets()
            .filter(|net| touched.contains(node_name(net).as_ref()))
            .map(|net| groups.root(net))
            .collect();
        let mut lines = Vec::new();
        for net in nets() {
            if anchored.insert(groups.root(net)) {
                let node = node_name(net);
                lines.push(format!(
                    "Risolated_{node} {node} 0 {ISOLATED_OHMS:e}"
                ));
            }
        }
        lines
    }
}

impl Mate {
    fn label(&self) -> PartLabel {
        PartLabel {
            reference: format!("{} to {}", self.first, self.second),
            value: match &self.through {
                Through::Direct => "direct".to_owned(),
                Through::Contacts { .. } => "contacts".to_owned(),
                Through::Cable { .. } => "cable".to_owned(),
                Through::Subcircuit { name, .. } => name.clone(),
            },
            sheet: super::scope::TOP_SHEET.to_owned(),
        }
    }

    /// Check the values of the connection against its contacts.
    fn validate(&self) -> Result<(), BenchError> {
        let not_negative = |name, value: f64| {
            if value.is_finite() && value >= 0.0 {
                return Ok(());
            }
            Err(BenchError::BadValue {
                name,
                value,
                expected: "zero or a positive number",
            })
        };
        let positive = |name, value: f64| {
            if value.is_finite() && value > 0.0 {
                return Ok(());
            }
            Err(BenchError::BadValue {
                name,
                value,
                expected: "a positive number",
            })
        };
        match &self.through {
            Through::Direct => Ok(()),
            Through::Contacts { ohms, henries } => {
                not_negative("ohms", *ohms)?;
                not_negative("henries", *henries)
            }
            Through::Cable { z0, delay, ohms } => {
                positive("z0", *z0)?;
                positive("delay", *delay)?;
                not_negative("ohms", *ohms)?;
                if self.contacts.iter().any(Contact::is_ground) {
                    Ok(())
                } else {
                    Err(BenchError::NoReturn {
                        first: self.first.clone(),
                        second: self.second.clone(),
                    })
                }
            }
            Through::Subcircuit { library, name } => {
                let text =
                    std::fs::read_to_string(library).map_err(|source| {
                        BenchError::ReadLibrary {
                            path: library.clone(),
                            source,
                        }
                    })?;
                let ports = definitions(&text)
                    .into_iter()
                    .find_map(|kind| match kind {
                        ModelKind::Subckt { name: found, ports }
                            if found.eq_ignore_ascii_case(name) =>
                        {
                            Some(ports.len())
                        }
                        _ => None,
                    })
                    .ok_or_else(|| BenchError::NoSubcircuit {
                        path: library.clone(),
                        name: name.clone(),
                    })?;
                if ports == 2 * self.contacts.len() {
                    Ok(())
                } else {
                    Err(BenchError::PortCount {
                        name: name.clone(),
                        ports,
                        contacts: self.contacts.len(),
                    })
                }
            }
        }
    }

    /// Append the elements that join the contacts to `lines`. `same_node`
    /// holds the nets that ideal joins of the bench already make one node.
    fn elements(&self, same_node: &mut Groups, lines: &mut Vec<String>) {
        match &self.through {
            Through::Direct => {
                for contact in &self.contacts {
                    self.series(contact, 0.0, 0.0, same_node, lines);
                }
            }
            Through::Contacts { ohms, henries } => {
                for contact in &self.contacts {
                    self.series(contact, *ohms, *henries, same_node, lines);
                }
            }
            Through::Cable { z0, delay, ohms } => {
                let (grounds, signals): (Vec<_>, Vec<_>) =
                    self.contacts.iter().partition(|c| c.is_ground());
                let near = node_name(&grounds[0].first.net);
                let far = node_name(&grounds[0].second.net);
                for contact in &grounds {
                    self.series(contact, *ohms, 0.0, same_node, lines);
                }
                for contact in signals {
                    let id = self.id(contact);
                    let (from, to) = contact.nodes();
                    let end = if *ohms > 0.0 {
                        let end = format!("{id}~end");
                        lines.push(format!("R{id} {end} {to} {ohms:e}"));
                        end
                    } else {
                        to
                    };
                    lines.push(format!(
                        "T{id} {from} {near} {end} {far} Z0={z0:e} TD={delay:e}"
                    ));
                }
            }
            Through::Subcircuit { library, name } => {
                let (first, second): (Vec<_>, Vec<_>) =
                    self.contacts.iter().map(Contact::nodes).unzip();
                lines.push(format!(".include \"{}\"", library.display()));
                lines.push(format!(
                    "X{} {} {} {name}",
                    self.first,
                    first.join(" "),
                    second.join(" ")
                ));
            }
        }
    }

    /// Append a resistance and an inductance in series between the nets of
    /// `contact`, or an ideal join if both are zero.
    fn series(
        &self,
        contact: &Contact,
        ohms: f64,
        henries: f64,
        same_node: &mut Groups,
        lines: &mut Vec<String>,
    ) {
        let id = self.id(contact);
        let (from, to) = contact.nodes();
        match (ohms > 0.0, henries > 0.0) {
            // A second ideal join of one node is a loop of voltage sources.
            (false, false) => {
                if same_node.join(&contact.first.net, &contact.second.net) {
                    lines.push(format!("V{id} {from} {to} 0"));
                }
            }
            (true, false) => lines.push(format!("R{id} {from} {to} {ohms:e}")),
            (false, true) => {
                lines.push(format!("L{id} {from} {to} {henries:e}"));
            }
            (true, true) => {
                let middle = format!("{id}~middle");
                lines.push(format!("R{id} {from} {middle} {ohms:e}"));
                lines.push(format!("L{id} {middle} {to} {henries:e}"));
            }
        }
    }

    /// A name for `contact` that no other contact on the bench has.
    fn id(&self, contact: &Contact) -> String {
        node_name(&format!("{}.{}", self.first, contact.first.number))
            .into_owned()
    }
}

impl Contact {
    fn nodes(&self) -> (String, String) {
        (
            node_name(&self.first.net).into_owned(),
            node_name(&self.second.net).into_owned(),
        )
    }
}

/// A contact for each pin number that both connectors have.
fn numbered_contacts(
    first: &Component,
    second: &Component,
) -> Result<Vec<Contact>, BenchError> {
    let numbered = |component: &Component| -> BTreeSet<String> {
        component
            .pins
            .keys()
            .filter(|pin| pin.contains(|c: char| c.is_ascii_digit()))
            .cloned()
            .collect()
    };
    let (ours, theirs) = (numbered(first), numbered(second));
    let mut unmatched: Vec<String> =
        ours.symmetric_difference(&theirs).cloned().collect();
    if !unmatched.is_empty() || ours.is_empty() {
        unmatched.sort_by_key(|pin| pin_order(pin));
        return Err(BenchError::PinsDiffer {
            first: first.reference.clone(),
            second: second.reference.clone(),
            unmatched,
        });
    }
    let same = ours.into_iter().map(|pin| (pin.clone(), pin)).collect();
    given_contacts(first, second, &same)
}

/// A contact for each pair in `pins`, in the pin order of `first`.
fn given_contacts(
    first: &Component,
    second: &Component,
    pins: &BTreeMap<String, String>,
) -> Result<Vec<Contact>, BenchError> {
    let terminal = |component: &Component, number: &String| {
        component
            .pins
            .get(number)
            .map(|net| Terminal {
                number: number.clone(),
                net: net.clone(),
            })
            .ok_or_else(|| BenchError::NoSuchPin {
                reference: component.reference.clone(),
                pin: number.clone(),
            })
    };
    let mut used = BTreeSet::new();
    let mut contacts = Vec::new();
    for (ours, theirs) in pins {
        if !used.insert(theirs) {
            return Err(BenchError::PinUsedTwice {
                reference: second.reference.clone(),
                pin: theirs.clone(),
            });
        }
        contacts.push(Contact {
            first: terminal(first, ours)?,
            second: terminal(second, theirs)?,
        });
    }
    contacts.sort_by_key(|contact| pin_order(&contact.first.number));
    Ok(contacts)
}

/// A sort key that puts pin 2 before pin 10, and `A2` before `B1`.
fn pin_order(pin: &str) -> (String, u32, String) {
    let digits = pin.find(|c: char| c.is_ascii_digit()).unwrap_or(pin.len());
    let (row, number) = pin.split_at(digits);
    (
        row.to_owned(),
        number.parse().unwrap_or(u32::MAX),
        pin.to_owned(),
    )
}

/// Each net that joins more than one net of the other board, as a sentence.
fn shorts(contacts: &[Contact]) -> Vec<String> {
    type Side = fn(&Contact) -> &Terminal;
    let sides: [(Side, Side); 2] = [
        (|contact| &contact.first, |contact| &contact.second),
        (|contact| &contact.second, |contact| &contact.first),
    ];
    let mut found = Vec::new();
    for (one, other) in sides {
        let mut joined: BTreeMap<&str, BTreeMap<&str, &str>> = BTreeMap::new();
        for contact in contacts {
            joined
                .entry(&one(contact).net)
                .or_default()
                .entry(&other(contact).net)
                .or_insert(&other(contact).number);
        }
        for (net, others) in joined {
            if others.len() > 1 {
                let list: Vec<String> = others
                    .iter()
                    .map(|(other, pin)| format!("{other} (pin {pin})"))
                    .collect();
                found.push(format!("{net} joins {}", list.join(", ")));
            }
        }
    }
    found
}

/// `pins` for an error message.
fn pin_list(pins: &[String]) -> String {
    match pins {
        [] => "no numbered pin is".to_owned(),
        [pin] => format!("pin {pin} is"),
        _ => format!("pins {} are", pins.join(", ")),
    }
}

/// Names in disjoint groups.
#[derive(Default)]
struct Groups {
    parents: BTreeMap<String, String>,
}

impl Groups {
    /// The name that stands for the group of `name`.
    fn root(&self, name: &str) -> String {
        let mut root = name;
        while let Some(parent) = self.parents.get(root) {
            root = parent;
        }
        root.to_owned()
    }

    /// Join the groups of two names. False if they are one group already.
    fn join(&mut self, first: &str, second: &str) -> bool {
        let (first, second) = (self.root(first), self.root(second));
        let apart = first != second;
        if apart {
            self.parents.insert(first, second);
        }
        apart
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kicad::{
        LibraryId, LibraryPart, LibraryPin, Net, Node, PinKind,
    };

    /// A part with one net for each pin, from pin 1.
    fn part(reference: &str, value: &str, nets: &[&str]) -> Component {
        Component {
            reference: reference.into(),
            value: value.into(),
            library: LibraryId {
                library: "Device".into(),
                part: format!("{}{}", &reference[..1], nets.len()),
            },
            fields: BTreeMap::new(),
            pins: (1..)
                .zip(nets)
                .map(|(n, net)| (n.to_string(), (*net).into()))
                .collect(),
            sheet: "/".into(),
            excluded_from_sim: false,
            dnp: false,
        }
    }

    fn board(components: Vec<Component>) -> Design {
        let mut nets: BTreeMap<String, Vec<Node>> = BTreeMap::new();
        let mut parts = BTreeMap::new();
        for component in &components {
            for (pin, net) in &component.pins {
                nets.entry(net.clone()).or_default().push(Node {
                    reference: component.reference.clone(),
                    pin: pin.clone(),
                    kind: PinKind::Passive,
                });
            }
            let pins = component
                .pins
                .keys()
                .map(|pin| LibraryPin {
                    number: pin.clone(),
                    name: String::new(),
                    kind: PinKind::Passive,
                })
                .collect();
            parts.insert(
                component.library.clone(),
                LibraryPart {
                    fields: BTreeMap::new(),
                    pins,
                },
            );
        }
        Design {
            components,
            parts,
            nets: nets
                .into_iter()
                .map(|(name, nodes)| Net { name, nodes })
                .collect(),
            rails: Vec::new(),
        }
    }

    fn bench(first: Vec<Component>, second: Vec<Component>) -> Bench {
        let mut bench = Bench::new();
        bench.add("a", board(first)).unwrap();
        bench.add("b", board(second)).unwrap();
        bench
    }

    /// A source board and a load board, with pin 1 the signal and 2 ground.
    fn pair() -> Bench {
        bench(
            vec![
                part("R1", "1k", &["/IN", "/OUT"]),
                part("J1", "OUT", &["/OUT", "GND"]),
            ],
            vec![
                part("R1", "1k", &["/IN", "GND"]),
                part("J2", "IN", &["/IN", "GND"]),
            ],
        )
    }

    fn mate_text(bench: &Bench) -> Vec<String> {
        let text = bench
            .netlist_with(&[], &PartSettings::default())
            .unwrap()
            .text;
        let (_, mates) = text.split_once("* part: a:J1 to b:J2").unwrap();
        mates.lines().skip(1).map(str::to_owned).collect()
    }

    fn through(through: Through) -> Mating {
        Mating {
            through,
            ..Mating::default()
        }
    }

    #[test]
    fn each_part_and_net_has_the_name_of_its_board() {
        let text = pair()
            .netlist_with(&[], &PartSettings::default())
            .unwrap()
            .text;
        assert!(text.contains("\nRa:R1 a:/IN a:/OUT "), "{text}");
        assert!(text.contains("\nRb:R1 b:/IN b:GND "), "{text}");
    }

    #[test]
    fn a_direct_mate_joins_each_pair_of_nets_once() {
        let mut bench = bench(
            vec![
                part("R1", "1k", &["/OUT", "GND"]),
                part("J1", "", &["/OUT", "GND", "GND"]),
            ],
            vec![
                part("R1", "1k", &["/IN", "GND"]),
                part("J2", "", &["/IN", "GND", "GND"]),
            ],
        );
        bench.mate("a:J1", "b:J2", Mating::default()).unwrap();
        assert_eq!(
            mate_text(&bench),
            [
                "Va:J1.1 a:/OUT b:/IN 0",
                "Va:J1.2 a:GND b:GND 0",
                END_OF_PARTS
            ]
        );
    }

    #[test]
    fn contacts_are_in_series_with_every_pin() {
        let mut bench = pair();
        let contacts = Through::Contacts {
            ohms: 0.02,
            henries: 1e-9,
        };
        bench.mate("a:J1", "b:J2", through(contacts)).unwrap();
        assert_eq!(
            mate_text(&bench),
            [
                "Ra:J1.1 a:/OUT a:J1.1~middle 2e-2",
                "La:J1.1 a:J1.1~middle b:/IN 1e-9",
                "Ra:J1.2 a:GND a:J1.2~middle 2e-2",
                "La:J1.2 a:J1.2~middle b:GND 1e-9",
                END_OF_PARTS,
            ]
        );
    }

    #[test]
    fn a_cable_returns_through_the_ground_contact() {
        let mut bench = pair();
        let cable = Through::Cable {
            z0: 50.0,
            delay: 1e-9,
            ohms: 0.0,
        };
        bench.mate("a:J1", "b:J2", through(cable)).unwrap();
        assert_eq!(
            mate_text(&bench),
            [
                "Va:J1.2 a:GND b:GND 0",
                "Ta:J1.1 a:/OUT a:GND b:/IN b:GND Z0=5e1 TD=1e-9",
                END_OF_PARTS,
            ]
        );
    }

    #[test]
    fn contacts_without_a_part_get_a_path_to_ground() {
        let mut bench = bench(
            vec![part("J1", "", &["/X", "GND"])],
            vec![part("J2", "", &["/X", "GND"])],
        );
        bench.mate("a:J1", "b:J2", Mating::default()).unwrap();
        let isolated: Vec<String> = mate_text(&bench)
            .into_iter()
            .filter(|line| line.starts_with("Risolated"))
            .collect();
        assert_eq!(
            isolated,
            ["Risolated_a:/X a:/X 0 1e12", "Risolated_a:GND a:GND 0 1e12"]
        );
    }

    #[test]
    fn a_mirrored_mate_that_shorts_signals_is_rejected() {
        let connector =
            |reference| part(reference, "", &["/A", "GND", "/B", "GND"]);
        let mirrored = [("1", "2"), ("2", "1"), ("3", "4"), ("4", "3")];
        let mating = Mating {
            pins: Some(
                mirrored
                    .iter()
                    .map(|(ours, theirs)| ((*ours).into(), (*theirs).into()))
                    .collect(),
            ),
            ..Mating::default()
        };
        let mut bench = bench(vec![connector("J1")], vec![connector("J2")]);
        let message = bench
            .mate("a:J1", "b:J2", mating.clone())
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("b:GND joins a:/A (pin 1), a:/B (pin 3)"),
            "{message}"
        );
        let allowed = Mating {
            allow_shorts: true,
            ..mating
        };
        bench.mate("a:J1", "b:J2", allowed).unwrap();
    }

    #[test]
    fn connectors_with_different_pins_do_not_fit() {
        let mut bench = bench(
            vec![part("J1", "", &["/A", "/B", "/C"])],
            vec![part("J2", "", &["/A", "/B"])],
        );
        let error = bench.mate("a:J1", "b:J2", Mating::default()).unwrap_err();
        assert!(error.to_string().contains("pin 3 is on one"), "{error}");
    }

    #[test]
    fn a_mounting_pad_does_not_have_to_match() {
        let mut socket = part("J1", "", &["/A", "GND"]);
        socket.pins.insert("MP".into(), "GND".into());
        let mut bench =
            bench(vec![socket], vec![part("J2", "", &["/A", "GND"])]);
        bench.mate("a:J1", "b:J2", Mating::default()).unwrap();
    }

    #[test]
    fn a_connector_that_is_not_there_free_or_placed_is_rejected() {
        let mut bench = pair();
        let error = bench.mate("a:J9", "b:J2", Mating::default()).unwrap_err();
        assert!(error.to_string().ends_with("a:J1, b:J2"), "{error}");
        bench.mate("a:J1", "b:J2", Mating::default()).unwrap();
        assert!(matches!(
            bench.mate("a:J1", "b:J2", Mating::default()),
            Err(BenchError::AlreadyMated(_))
        ));

        let mut absent = part("J1", "", &["/A"]);
        absent.dnp = true;
        let mut bench =
            super::tests::bench(vec![absent], vec![part("J2", "", &["/A"])]);
        assert!(matches!(
            bench.mate("a:J1", "b:J2", Mating::default()),
            Err(BenchError::NotPlaced(_))
        ));
    }

    #[test]
    fn a_cable_needs_a_ground_contact_and_real_values() {
        let cable = |z0| {
            through(Through::Cable {
                z0,
                delay: 1e-9,
                ohms: 0.0,
            })
        };
        let mut floating = bench(
            vec![part("J1", "", &["/A", "/B"])],
            vec![part("J2", "", &["/A", "/B"])],
        );
        assert!(matches!(
            floating.mate("a:J1", "b:J2", cable(50.0)),
            Err(BenchError::NoReturn { .. })
        ));
        assert!(matches!(
            pair().mate("a:J1", "b:J2", cable(0.0)),
            Err(BenchError::BadValue { name: "z0", .. })
        ));
    }

    #[test]
    fn a_subcircuit_has_a_port_at_each_end_of_each_contact() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("cable.lib");
        std::fs::write(
            &library,
            ".subckt GOOD a1 a2 b1 b2\n.ends\n.subckt SHORT a1 b1\n.ends\n",
        )
        .unwrap();
        let named = |name: &str| {
            through(Through::Subcircuit {
                library: library.clone(),
                name: name.into(),
            })
        };
        let mut bench = pair();
        assert!(matches!(
            bench.mate("a:J1", "b:J2", named("SHORT")),
            Err(BenchError::PortCount {
                ports: 2,
                contacts: 2,
                ..
            })
        ));
        assert!(matches!(
            bench.mate("a:J1", "b:J2", named("NONE")),
            Err(BenchError::NoSubcircuit { .. })
        ));
        bench.mate("a:J1", "b:J2", named("GOOD")).unwrap();
        assert_eq!(mate_text(&bench)[1], "Xa:J1 a:/OUT a:GND b:/IN b:GND GOOD");
    }

    #[test]
    fn a_board_name_is_simple_and_unique() {
        let mut bench = pair();
        for name in ["", "a b", "a:b", "a/b"] {
            assert!(
                matches!(
                    bench.add(name, board(Vec::new())),
                    Err(BenchError::BoardName(_))
                ),
                "{name:?}"
            );
        }
        assert!(matches!(
            bench.add("A", board(Vec::new())),
            Err(BenchError::DuplicateBoard(_))
        ));
    }

    #[test]
    fn pins_sort_by_number() {
        let mut pins = ["10", "B1", "2", "A12", "A2"];
        pins.sort_by_key(|pin| pin_order(pin));
        assert_eq!(pins, ["2", "10", "A2", "A12", "B1"]);
    }
}
