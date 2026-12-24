//! Writing a design out as a SPICE netlist body with models bound.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use super::actuator::Positions;
use super::connection::{self, Connections, Pin};
use super::element::{Element, element};
use super::fault::Faults;
use super::node::{node_name, node_names};
use super::thermistor::Temperatures;
use super::{Component, Design};
use crate::ModelLibrary;
use crate::part::END_OF_PARTS;

/// First line of every netlist, which ngspice reads as the title.
const TITLE: &str = "* kitest netlist";

/// A design written as a SPICE netlist body.
#[derive(Debug, Clone, PartialEq)]
pub struct Netlist {
    /// A title line, a label comment and the element lines of each simulated
    /// part, then model cards.
    pub text: String,
    /// Parts simulated on a default model because no library covers them.
    pub defaulted: Vec<String>,
    /// Every transistor bound to a `.model`, for diagnosing its bias.
    pub transistors: Vec<Transistor>,
}

/// A transistor as simulated: its model type and its terminals' nodes.
#[derive(Debug, Clone, PartialEq)]
pub struct Transistor {
    pub reference: String,
    /// The `.model` type, such as `npn`, `pmos`, or `njf`.
    pub model_type: &'static str,
    /// SPICE nodes in role order: C B E for a BJT, D G S for a FET.
    pub nodes: Vec<String>,
}

/// What a test sets on individual parts, by reference.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PartSettings {
    /// Actuator positions; an actuator left out keeps its default.
    pub positions: Positions,
    /// Thermistor temperatures in °C; a thermistor left out is at 25 °C.
    pub temperatures: Temperatures,
    /// Faults; a part left out is intact.
    pub faults: Faults,
    /// Deviations of passive values; a part left out is at its Value.
    pub deviations: Deviations,
    /// Pins moved to another node; a pin left out is on its net.
    pub connections: Connections,
}

/// How far each resistor, capacitor or inductor is from its Value, by
/// reference, as a fraction: `0.01` is 1 % above.
pub type Deviations = BTreeMap<String, f64>;

impl Design {
    /// The design as a SPICE netlist body, with models bound, every
    /// actuator in its default position and every thermistor at 25 °C.
    ///
    /// `libraries` are searched in order for each part's Value, so a
    /// project library listed before the bundled one takes precedence.
    pub fn netlist(
        &self,
        libraries: &[ModelLibrary],
    ) -> Result<Netlist, NetlistError> {
        self.netlist_with(libraries, &PartSettings::default())
    }

    /// The design as a SPICE netlist body, as [`Design::netlist`] writes it,
    /// with the parts that `settings` names set as it says.
    pub fn netlist_with(
        &self,
        libraries: &[ModelLibrary],
        settings: &PartSettings,
    ) -> Result<Netlist, NetlistError> {
        let mut nodes = node_names(&self.nets)?;
        for node in settings.connections.values() {
            nodes.entry(node).or_insert_with(|| node_name(node));
        }
        let mut lines = vec![TITLE.to_owned()];
        let mut cards: Vec<Cow<'_, str>> = Vec::new();
        let mut defaulted = Vec::new();
        let mut transistors = Vec::new();
        let mut errors = Vec::new();

        let simulated: Vec<&Component> = self
            .components
            .iter()
            .filter(|component| !component.excluded_from_sim && !component.dnp)
            .collect();
        let simulated_references: Vec<&str> = simulated
            .iter()
            .map(|component| component.reference.as_str())
            .collect();
        for component in simulated {
            let resolved = self
                .part(component)
                .ok_or_else(|| NetlistError::MissingPart {
                    reference: component.reference.clone(),
                })
                .and_then(|part| {
                    connected(component, settings, |placed| {
                        element(placed, part, libraries, &nodes, settings)
                    })
                });
            let Some(element) = (match resolved {
                Ok(element) => element,
                Err(error) => {
                    errors.push(error);
                    continue;
                }
            }) else {
                continue;
            };
            lines.push(component.label().comment());
            lines.push(element.line);
            if element.defaulted {
                defaulted.push(component.reference.clone());
            }
            if let Some(transistor) = element.transistor {
                transistors.push(transistor);
            }
            if let Some(card) = element.card
                && !cards.contains(&card)
            {
                cards.push(card);
            }
        }
        let absent = |reference: &&String| {
            !simulated_references.contains(&reference.as_str())
        };
        errors.extend(settings.positions.keys().filter(absent).map(
            |reference| NetlistError::NotAnActuator {
                reference: reference.clone(),
            },
        ));
        errors.extend(settings.temperatures.keys().filter(absent).map(
            |reference| NetlistError::NotAThermistor {
                reference: reference.clone(),
            },
        ));
        errors.extend(settings.faults.keys().filter(absent).map(|reference| {
            NetlistError::NotSimulated {
                reference: reference.clone(),
            }
        }));
        let unsimulated: BTreeSet<&String> = settings
            .connections
            .keys()
            .map(|pin| &pin.reference)
            .filter(absent)
            .collect();
        errors.extend(unsimulated.into_iter().map(|reference| {
            NetlistError::NotSimulated {
                reference: reference.clone(),
            }
        }));
        errors.extend(settings.deviations.keys().filter(absent).map(
            |reference| NetlistError::NotAPassive {
                reference: reference.clone(),
            },
        ));
        if !errors.is_empty() {
            return Err(NetlistError::Parts(errors));
        }

        lines.push(END_OF_PARTS.to_owned());
        lines.extend(cards.into_iter().map(Cow::into_owned));
        Ok(Netlist {
            text: lines.join("\n"),
            defaulted,
            transistors,
        })
    }
}

/// The element that `element` gives for `component` with its pins moved as
/// `settings` says, where every move changes that element.
fn connected<'a>(
    component: &Component,
    settings: &PartSettings,
    element: impl Fn(&Component) -> Result<Option<Element<'a>>, NetlistError>,
) -> Result<Option<Element<'a>>, NetlistError> {
    let moves = connection::moves(component, &settings.connections);
    let result = element(&*connection::moved(component, &moves)?)?;
    for (index, (pin, node)) in moves.iter().enumerate() {
        let mut others = moves.clone();
        others.remove(index);
        if element(&*connection::moved(component, &others)?)? == result {
            return Err(NetlistError::IdleMove {
                pin: (*pin).clone(),
                node: (*node).clone(),
            });
        }
    }
    Ok(result)
}

#[derive(Debug, thiserror::Error)]
pub enum NetlistError {
    #[error(
        "nets {first:?} and {second:?} would both be SPICE node {node:?}; \
         rename one of them in the schematic"
    )]
    NodeClash {
        first: String,
        second: String,
        node: String,
    },

    #[error(
        "{reference} has Sim.Pins {text:?}, which is not a list of \
         pin=role pairs naming each pin once, such as \"1=E 2=B 3=C\""
    )]
    SimPins { reference: String, text: String },

    #[error(
        "{reference} Sim.Pins names pin {pin}, which its symbol does not have"
    )]
    UnknownPin { reference: String, pin: String },

    #[error(
        "{reference} Sim.Pins gives a pin the role {role:?}, but its model's \
         pins are {roles}"
    )]
    UnknownRole {
        reference: String,
        role: String,
        roles: String,
    },

    #[error("{reference} has more than one pin playing {role}")]
    DuplicateRole { reference: String, role: String },

    #[error(
        "{reference} pin {pin} is named {name:?}, but its library's Sim.Pins \
         makes it {role:?}; set Sim.Pins on {reference} to say which is right"
    )]
    PinConflict {
        reference: String,
        pin: String,
        name: String,
        role: String,
    },

    #[error(
        "{reference}'s Sim.Library {path} cannot be read: {reason}; a relative \
         path is taken from the project directory, and ${{KIPRJMOD}} and \
         environment variables are expanded"
    )]
    ModelFile {
        reference: String,
        path: String,
        reason: String,
    },

    #[error(
        "{reference}'s Sim.Name {name:?} is not defined in {path}, which \
         defines {defined}"
    )]
    NotInModelFile {
        reference: String,
        name: String,
        path: String,
        defined: String,
    },

    #[error(
        "{reference} sets Sim.Library {path} but no Sim.Name, and the file \
         defines {defined}; set Sim.Name to the one to use"
    )]
    NoSimName {
        reference: String,
        path: String,
        defined: String,
    },

    #[error(
        "{reference} sets Sim.Params, which kitest does not read on a \
         resistor, capacitor, or inductor; give the value in its Value field"
    )]
    PassiveParams { reference: String },

    #[error(
        "{reference} is a resistor, capacitor, or inductor by its reference, \
         but its symbol has {count} pins rather than 2; set its Sim.Device, \
         or exclude it from simulation"
    )]
    PassivePins { reference: String, count: usize },

    #[error("{reference} has value {value:?}, which is not a {expected}")]
    BadValue {
        reference: String,
        value: String,
        expected: &'static str,
    },

    #[error(
        "{reference} has no simulation model: it has no Sim.Library or \
         Sim.Device, and no model library covers its value {value:?}; assign \
         it a model file in KiCad's Simulation Model dialog, add the model to \
         a [models] library in kitest.toml, or exclude {reference} from \
         simulation"
    )]
    NoModel { reference: String, value: String },

    #[error(
        "{reference} is a {sim_device} by its Sim.Device, but the model \
         covering {value:?} is a {model_type}"
    )]
    ModelMismatch {
        reference: String,
        sim_device: String,
        value: String,
        model_type: String,
    },

    #[error(
        "{reference} is a {device} device, which kitest cannot simulate yet; \
         exclude {reference} from simulation"
    )]
    UnsupportedDevice { reference: String, device: String },

    #[error(
        "{reference} has no pin playing {role} of its model's pins {roles}; \
         set Sim.Pins on {reference}, such as \"1=E 2=B 3=C\""
    )]
    MissingRole {
        reference: String,
        role: String,
        roles: String,
    },

    #[error("the KiCad netlist export has no net on {reference} pin {pin}")]
    MissingPinNet { reference: String, pin: String },

    #[error(
        "the KiCad netlist export has no library definition for {reference}"
    )]
    MissingPart { reference: String },

    #[error(
        "{reference} is not a part whose position a test sets: positions \
         apply to a simulated SW or JP part with no model"
    )]
    NotAnActuator { reference: String },

    #[error(
        "{reference} is not a part whose temperature a test sets: \
         temperatures apply to a simulated TH part with a B field and no \
         Sim.Library"
    )]
    NotAThermistor { reference: String },

    #[error(
        "{reference} is not a part whose value a test deviates: deviations \
         apply to a simulated resistor, capacitor or inductor with no \
         Sim.Library"
    )]
    NotAPassive { reference: String },

    #[error(
        "{reference} has a deviation of {deviation}; give a fraction above \
         -1, such as 0.01 for 1 % above its Value"
    )]
    BadDeviation { reference: String, deviation: f64 },

    #[error(
        "{reference} is not a simulated part: it is not in the schematic, or \
         it is excluded from simulation or not placed"
    )]
    NotSimulated { reference: String },

    #[error("{pin} is moved to a node with no name")]
    UnnamedNode { pin: Pin },

    #[error(
        "moving {pin} to {node} changes nothing: the pin is already there, or \
         the simulated part does not use it"
    )]
    IdleMove { pin: Pin, node: String },

    #[error(
        "{reference} is open or shorted, so it has no position, \
         temperature or value to set"
    )]
    FaultConflict { reference: String },

    #[error("{reference} cannot be simulated as a thermistor: {reason}")]
    Thermistor { reference: String, reason: String },

    #[error("{reference} has no pin {pin}; its pins are {pins}")]
    NoSuchPin {
        reference: String,
        pin: String,
        pins: String,
    },

    #[error(
        "{reference} changes position at {at} s; each change must come after \
         time zero and after the change before it"
    )]
    ActuationTime { reference: String, at: f64 },

    #[error("{}", parts_message(.0))]
    Parts(Vec<NetlistError>),
}

/// One line per part that cannot be simulated, under a heading.
fn parts_message(errors: &[NetlistError]) -> String {
    let noun = if errors.len() == 1 { "part" } else { "parts" };
    let mut message = format!("cannot simulate {} {noun}:", errors.len());
    for error in errors {
        message.push_str("\n  - ");
        message.push_str(&error.to_string());
    }
    message
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::{
        Component, LibraryId, LibraryPart, LibraryPin, Net, PinKind,
    };
    use super::*;
    use crate::{Actuation, Fault, Faults, Position, Temperatures};

    const EBC: &[(&str, &str)] = &[("1", "E"), ("2", "B"), ("3", "C")];
    const TWO_PINS: &[(&str, &str)] = &[("1", ""), ("2", "")];

    /// A placed part drawn from library part `library`, pins on `nets` in order.
    fn component(
        reference: &str,
        value: &str,
        library: &str,
        nets: &[&str],
    ) -> Component {
        Component {
            reference: reference.into(),
            value: value.into(),
            library: id(library),
            fields: BTreeMap::new(),
            pins: nets
                .iter()
                .enumerate()
                .map(|(index, net)| {
                    ((index + 1).to_string(), (*net).to_owned())
                })
                .collect(),
            sheet: "/".into(),
            excluded_from_sim: false,
            dnp: false,
        }
    }

    fn id(part: &str) -> LibraryId {
        LibraryId {
            library: "lib".into(),
            part: part.into(),
        }
    }

    fn part(pins: &[(&str, &str)]) -> LibraryPart {
        LibraryPart {
            fields: BTreeMap::new(),
            pins: pins
                .iter()
                .map(|(number, name)| LibraryPin {
                    number: (*number).to_owned(),
                    name: (*name).to_owned(),
                    kind: PinKind::Passive,
                })
                .collect(),
        }
    }

    /// A 10k NTC symbol with B 3380 K, set up as a resistor for KiCad.
    fn ntc() -> LibraryPart {
        let mut ntc = part(TWO_PINS);
        ntc.fields = BTreeMap::from([
            ("Sim.Device".to_owned(), "R".to_owned()),
            ("B".to_owned(), "3380".to_owned()),
        ]);
        ntc
    }

    fn settings(positions: Positions) -> PartSettings {
        PartSettings {
            positions,
            ..PartSettings::default()
        }
    }

    /// A design of `components`, with every net their pins name.
    fn design(components: Vec<Component>) -> Design {
        let mut names: Vec<String> = components
            .iter()
            .flat_map(|component| component.pins.values().cloned())
            .collect();
        names.sort();
        names.dedup();
        Design {
            components,
            parts: BTreeMap::from([
                (id("R"), part(TWO_PINS)),
                (id("Q"), part(EBC)),
                (id("J"), part(TWO_PINS)),
                (id("SW_Push"), part(TWO_PINS)),
                (id("NTC"), ntc()),
            ]),
            nets: names
                .into_iter()
                .map(|name| Net {
                    name,
                    nodes: Vec::new(),
                })
                .collect(),
            rails: Vec::new(),
        }
    }

    fn element_lines(netlist: &Netlist) -> Vec<&str> {
        netlist
            .text
            .lines()
            .skip(1)
            .filter(|line| !line.starts_with(['.', '+', '*']))
            .collect()
    }

    #[test]
    fn the_first_line_is_a_title_not_a_part() {
        let design = design(vec![component("R1", "1k", "R", &["a", "0"])]);
        let netlist = design.netlist(&[]).expect("builds");
        assert_eq!(netlist.text.lines().next(), Some(TITLE));
        assert_eq!(element_lines(&netlist), ["R1 a 0 1e3"]);
    }

    #[test]
    fn each_part_is_labelled_before_its_elements() {
        let design = design(vec![component("R1", "1k", "R", &["a", "0"])]);
        let netlist = design.netlist(&[]).expect("builds");
        let lines: Vec<&str> = netlist.text.lines().skip(1).collect();
        assert_eq!(lines, ["* part: R1 | / | 1k", "R1 a 0 1e3", END_OF_PARTS]);
    }

    #[test]
    fn parts_excluded_from_simulation_or_not_placed_are_left_out() {
        let mut excluded = component("R2", "2k", "R", &["a", "0"]);
        excluded.excluded_from_sim = true;
        let mut unplaced = component("R3", "3k", "R", &["a", "0"]);
        unplaced.dnp = true;
        let design = design(vec![
            component("R1", "1k", "R", &["a", "0"]),
            excluded,
            unplaced,
        ]);
        let netlist = design.netlist(&[]).expect("builds");
        assert_eq!(element_lines(&netlist), ["R1 a 0 1e3"]);
    }

    #[test]
    fn a_card_shared_by_several_parts_is_written_once() {
        let design = design(vec![
            component("Q1", "2N3904", "Q", &["e1", "b1", "c1"]),
            component("Q2", "2N3904", "Q", &["e2", "b2", "c2"]),
        ]);
        let netlist =
            design.netlist(&[ModelLibrary::bundled()]).expect("builds");
        let cards = netlist
            .text
            .lines()
            .filter(|line| line.starts_with(".model"))
            .count();
        assert_eq!(cards, 1);
        assert!(netlist.defaulted.is_empty());
    }

    #[test]
    fn parts_on_default_models_are_listed() {
        let mut defaulted = component("Q7", "BC547", "Q", &["e", "b", "c"]);
        defaulted.fields.insert("Sim.Device".into(), "NPN".into());
        let design = design(vec![defaulted]);
        let netlist = design.netlist(&[]).expect("builds");
        assert_eq!(netlist.defaulted, ["Q7"]);
    }

    #[test]
    fn reports_every_part_that_cannot_be_simulated_at_once() {
        let design = design(vec![
            component("U1", "MysteryIC", "U", &["a", "0"]),
            component("R1", "1k", "R", &["a", "0"]),
            component("U2", "MysteryIC", "U", &["b", "0"]),
        ]);
        let Err(NetlistError::Parts(errors)) = design.netlist(&[]) else {
            panic!("errors not collected");
        };
        assert_eq!(errors.len(), 2);
        let message = NetlistError::Parts(errors).to_string();
        assert!(message.starts_with("cannot simulate 2 parts:"), "{message}");
        assert!(
            message.contains("U1") && message.contains("U2"),
            "{message}"
        );
    }

    #[test]
    fn positions_set_a_switch_and_leave_others_at_default() {
        let design = design(vec![
            component("SW1", "SW_Push", "SW_Push", &["a", "0"]),
            component("SW2", "SW_Push", "SW_Push", &["b", "0"]),
        ]);
        let positions = Positions::from([(
            "SW1".to_owned(),
            Actuation::fixed(Position::Closed),
        )]);
        let netlist = design
            .netlist_with(&[], &settings(positions))
            .expect("builds");
        assert_eq!(
            element_lines(&netlist),
            ["RSW1_1_2 a 0 1e-3", "RSW2_1_2 b 0 1e9"]
        );
    }

    #[test]
    fn positions_for_a_part_that_is_not_a_simulated_switch_are_rejected() {
        let mut unplaced = component("SW2", "SW_Push", "SW_Push", &["b", "0"]);
        unplaced.dnp = true;
        let design =
            design(vec![component("R1", "1k", "R", &["a", "0"]), unplaced]);
        let closed = || Actuation::fixed(Position::Closed);
        let positions = Positions::from([
            ("R1".to_owned(), closed()),
            ("SW2".to_owned(), closed()),
            ("SW9".to_owned(), closed()),
        ]);
        let Err(NetlistError::Parts(errors)) =
            design.netlist_with(&[], &settings(positions))
        else {
            panic!("positions accepted");
        };
        let rejected: Vec<&str> = errors
            .iter()
            .map(|error| match error {
                NetlistError::NotAnActuator { reference } => reference.as_str(),
                other => panic!("unexpected {other}"),
            })
            .collect();
        assert_eq!(rejected, ["R1", "SW2", "SW9"]);
    }

    #[test]
    fn a_b_field_makes_a_th_part_a_thermistor_at_its_set_temperature() {
        let design = design(vec![
            component("TH1", "10k", "NTC", &["a", "0"]),
            component("TH2", "10k", "NTC", &["b", "0"]),
        ]);
        let settings = PartSettings {
            temperatures: Temperatures::from([("TH1".to_owned(), 85.0)]),
            ..PartSettings::default()
        };
        let netlist = design.netlist_with(&[], &settings).expect("builds");
        let lines = element_lines(&netlist);
        assert_eq!(lines[1], "RTH2 b 0 1e4");
        let ohms: f64 = lines[0].rsplit(' ').next().unwrap().parse().unwrap();
        assert!((1400.0..1500.0).contains(&ohms), "{ohms}");
    }

    #[test]
    fn temperatures_for_a_part_that_is_not_a_thermistor_are_rejected() {
        let design = design(vec![component("R1", "1k", "R", &["a", "0"])]);
        let settings = PartSettings {
            temperatures: Temperatures::from([
                ("R1".to_owned(), 85.0),
                ("TH9".to_owned(), 85.0),
            ]),
            ..PartSettings::default()
        };
        let Err(NetlistError::Parts(errors)) =
            design.netlist_with(&[], &settings)
        else {
            panic!("temperatures accepted");
        };
        assert!(
            errors.iter().all(|error| matches!(
                error,
                NetlistError::NotAThermistor { .. }
            )),
            "{errors:?}"
        );
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn a_fault_replaces_or_bridges_a_part() {
        let design = design(vec![
            component("R1", "1k", "R", &["a", "b"]),
            component("R2", "2k", "R", &["b", "0"]),
        ]);
        let settings = PartSettings {
            faults: Faults::from([
                ("R1".to_owned(), Fault::Open),
                ("R2".to_owned(), "1-2".parse().unwrap()),
            ]),
            ..PartSettings::default()
        };
        let netlist = design.netlist_with(&[], &settings).expect("builds");
        assert_eq!(
            element_lines(&netlist),
            [
                "RR1_fault_1_2 a b 1e9",
                "R2 b 0 2e3",
                "RR2_fault_1_2 b 0 1e-3"
            ]
        );
    }

    #[test]
    fn a_fault_on_a_missing_part_or_with_a_setting_is_rejected() {
        let design = design(vec![
            component("TH1", "10k", "NTC", &["a", "0"]),
            component("SW1", "SW_Push", "SW_Push", &["a", "b"]),
        ]);
        let settings = PartSettings {
            positions: Positions::from([(
                "SW1".to_owned(),
                Actuation::fixed(Position::Closed),
            )]),
            temperatures: Temperatures::from([("TH1".to_owned(), 85.0)]),
            faults: Faults::from([
                ("TH1".to_owned(), Fault::Short),
                ("SW1".to_owned(), Fault::Open),
                ("U9".to_owned(), Fault::Open),
            ]),
            ..PartSettings::default()
        };
        let Err(NetlistError::Parts(errors)) =
            design.netlist_with(&[], &settings)
        else {
            panic!("faults accepted");
        };
        let found: Vec<String> = errors
            .iter()
            .map(|error| match error {
                NetlistError::FaultConflict { reference }
                | NetlistError::NotSimulated { reference } => reference.clone(),
                other => panic!("unexpected {other}"),
            })
            .collect();
        assert_eq!(found, ["TH1", "SW1", "U9"]);
    }

    fn deviating(deviations: &[(&str, f64)]) -> PartSettings {
        PartSettings {
            deviations: deviations
                .iter()
                .map(|(reference, deviation)| {
                    ((*reference).to_owned(), *deviation)
                })
                .collect(),
            ..PartSettings::default()
        }
    }

    #[test]
    fn a_deviation_scales_only_the_passive_it_names() {
        let design = design(vec![
            component("R1", "10k", "R", &["a", "b"]),
            component("R2", "10k", "R", &["b", "0"]),
            component("C1", "100n", "R", &["b", "0"]),
        ]);
        let settings = deviating(&[("R1", 0.01), ("C1", -0.2)]);
        let netlist = design.netlist_with(&[], &settings).expect("builds");
        let values: Vec<f64> = element_lines(&netlist)
            .iter()
            .map(|line| line.rsplit(' ').next().unwrap().parse().unwrap())
            .collect();
        for (value, expected) in values.iter().zip([10.1e3, 10e3, 80e-9]) {
            assert!((value / expected - 1.0).abs() < 1e-12, "{values:?}");
        }
    }

    #[test]
    fn a_deviation_on_a_part_with_no_value_is_rejected() {
        let design = design(vec![
            component("SW1", "button", "SW_Push", &["a", "0"]),
            component("R1", "10k", "R", &["a", "0"]),
        ]);
        let settings = deviating(&[("SW1", 0.01), ("R9", 0.01)]);
        let Err(NetlistError::Parts(errors)) =
            design.netlist_with(&[], &settings)
        else {
            panic!("expected part errors");
        };
        assert!(
            errors
                .iter()
                .all(|error| matches!(error, NetlistError::NotAPassive { .. }))
        );
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn a_deviation_that_leaves_no_value_is_rejected() {
        let design = design(vec![component("R1", "10k", "R", &["a", "0"])]);
        for deviation in [-1.0, -1.5, f64::NAN, f64::INFINITY] {
            let settings = deviating(&[("R1", deviation)]);
            let error = design.netlist_with(&[], &settings).unwrap_err();
            assert!(error.to_string().contains("deviation"), "{error}");
        }
    }

    #[test]
    fn an_open_part_with_a_deviation_is_rejected() {
        let design = design(vec![component("R1", "10k", "R", &["a", "0"])]);
        let settings = PartSettings {
            faults: Faults::from([("R1".to_owned(), Fault::Open)]),
            ..deviating(&[("R1", 0.01)])
        };
        let error = design.netlist_with(&[], &settings).unwrap_err();
        assert!(error.to_string().contains("open or shorted"), "{error}");
    }

    fn connecting(moves: &[(&str, &str)]) -> PartSettings {
        PartSettings {
            connections: moves
                .iter()
                .map(|(pin, node)| (pin.parse().unwrap(), (*node).to_owned()))
                .collect(),
            ..PartSettings::default()
        }
    }

    #[test]
    fn a_connection_moves_only_the_pin_it_names() {
        let design = design(vec![
            component("R1", "1k", "R", &["Net-(A)", "out"]),
            component("R2", "2k", "R", &["Net-(A)", "0"]),
        ]);
        let settings = connecting(&[("R1.1", "cut (new)"), ("R2.2", "out")]);
        let netlist = design.netlist_with(&[], &settings).expect("builds");
        assert_eq!(
            element_lines(&netlist),
            ["R1 cut__new_ out 1e3", "R2 Net-_A_ out 2e3"]
        );
    }

    #[test]
    fn a_connection_moves_a_transistors_reported_terminal() {
        let design =
            design(vec![component("Q1", "2N3904", "Q", &["e", "b", "c"])]);
        let netlist = design
            .netlist_with(
                &[ModelLibrary::bundled()],
                &connecting(&[("Q1.3", "supply")]),
            )
            .expect("builds");
        assert_eq!(netlist.transistors[0].nodes, ["supply", "b", "e"]);
    }

    #[test]
    fn a_connection_that_cannot_change_the_circuit_is_rejected() {
        let mut stacked = component("Q1", "2N3904", "Q", &["e", "b", "c"]);
        stacked.pins.insert("4".into(), "c".into());
        let mut unplaced = component("R3", "3k", "R", &["a", "0"]);
        unplaced.dnp = true;
        let design = design(vec![
            component("R1", "1k", "R", &["a", "0"]),
            stacked,
            unplaced,
        ]);
        for (pin, node, reason) in [
            ("R1.1", "a", "changes nothing"),
            ("Q1.4", "b", "changes nothing"),
            ("R1.1", " ", "no name"),
            ("R1.3", "b", "R1 has no pin 3; its pins are 1, 2"),
            ("R3.1", "b", "R3 is not a simulated part"),
            ("R9.1", "b", "R9 is not a simulated part"),
        ] {
            let error = design
                .netlist_with(
                    &[ModelLibrary::bundled()],
                    &connecting(&[(pin, node)]),
                )
                .unwrap_err()
                .to_string();
            assert!(error.contains(reason), "{pin} to {node:?}: {error}");
        }
    }
}
