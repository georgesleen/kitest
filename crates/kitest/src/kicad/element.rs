//! One placed part as a SPICE element line, with the model card it needs.

use std::borrow::Cow;
use std::collections::BTreeMap;

use super::actuator;
use super::bench::BOARD_SEPARATOR;
use super::fault::{self, Fault};
use super::netlist::{NetlistError, PartSettings, Transistor};
use super::pins::pin_roles;
use super::thermistor;
use super::value::{self, Unit};
use super::{Component, LibraryPart};
use crate::models::definitions;
use crate::{ModelEntry, ModelKind, ModelLibrary};

/// The field naming a part's device type, such as `NPN` or `R`.
const SIM_DEVICE: &str = "Sim.Device";
/// The field holding a part's model parameters.
const SIM_PARAMS: &str = "Sim.Params";
/// The field naming a part's own model file, and the one naming the model
/// or subcircuit inside it.
pub(crate) const SIM_LIBRARY: &str = "Sim.Library";
const SIM_NAME: &str = "Sim.Name";
/// The field mapping symbol pins to model pins.
const SIM_PINS: &str = "Sim.Pins";
/// Prefix of the model name written for a part simulated on defaults.
const DEFAULT_MODEL_PREFIX: &str = "kitest_default_";
/// Element letter for a subcircuit instance.
const SUBCIRCUIT_LETTER: char = 'X';
/// Low-ohm copper bridge resistance used to short KiCad net-tie pins without
/// creating SPICE ideal voltage-source loops if ties appear in parallel.
const NET_TIE_OHMS: f64 = 1e-4;

/// A part as SPICE: its element line and the model card that line names.
#[derive(Debug, PartialEq)]
pub(crate) struct Element<'a> {
    pub(crate) line: String,
    pub(crate) card: Option<Cow<'a, str>>,
    /// True if the card is a default one rather than a real part model.
    pub(crate) defaulted: bool,
    /// The part's terminals, if it is a transistor bound to a `.model`.
    pub(crate) transistor: Option<Transistor>,
}

/// How kitest simulates a part.
enum Binding<'c, 'a> {
    /// The model in the file its `Sim.Library` names.
    OwnModel {
        path: &'c str,
    },
    Passive(Passive),
    Library(&'a ModelEntry),
    /// A connector or mechanical part, left open.
    OpenBoundary,
    NetTie,
    Actuator,
    /// A thermistor, with the text of its B field.
    Thermistor {
        b: &'c str,
    },
    /// The default model for its `Sim.Device`, which it may lack.
    Default,
}

/// How `component` is simulated, given the model `libraries`.
fn binding<'c, 'a>(
    component: &'c Component,
    part: &'c LibraryPart,
    libraries: &'a [ModelLibrary],
    sim_device: Option<&str>,
) -> Binding<'c, 'a> {
    if let Some(path) = sim_field(component, part, SIM_LIBRARY) {
        return Binding::OwnModel { path };
    }
    if thermistor::is_thermistor(component)
        && let Some(b) = sim_field(component, part, thermistor::B_FIELD)
    {
        return Binding::Thermistor { b };
    }
    if let Some(passive) = Passive::of(component, sim_device) {
        return Binding::Passive(passive);
    }
    if let Some(entry) = libraries
        .iter()
        .find_map(|library| library.find(&component.value))
    {
        return Binding::Library(entry);
    }
    if sim_device.is_some() || part.fields.contains_key(SIM_DEVICE) {
        Binding::Default
    } else if is_open_boundary(component) {
        Binding::OpenBoundary
    } else if is_net_tie(component) {
        Binding::NetTie
    } else if actuator::is_actuator(component) {
        Binding::Actuator
    } else {
        Binding::Default
    }
}

/// `component` as a SPICE element, with nets named by `nodes` and set as
/// `settings` says, or `None` if nothing of it is simulated, such as an
/// unmodeled connector left open.
pub(crate) fn element<'a>(
    component: &Component,
    part: &LibraryPart,
    libraries: &'a [ModelLibrary],
    nodes: &BTreeMap<&str, Cow<'_, str>>,
    settings: &PartSettings,
) -> Result<Option<Element<'a>>, NetlistError> {
    let reference = &component.reference;
    let sim_device = component.fields.get(SIM_DEVICE).map(String::as_str);
    let binding = binding(component, part, libraries, sim_device);
    let actuation = settings.positions.get(reference);
    if actuation.is_some() && !matches!(binding, Binding::Actuator) {
        return Err(NetlistError::NotAnActuator {
            reference: reference.clone(),
        });
    }
    let temperature = settings.temperatures.get(reference).copied();
    if temperature.is_some() && !matches!(binding, Binding::Thermistor { .. }) {
        return Err(NetlistError::NotAThermistor {
            reference: reference.clone(),
        });
    }
    let deviation = settings.deviations.get(reference).copied();
    if let Some(deviation) = deviation {
        if !matches!(binding, Binding::Passive(_)) {
            return Err(NetlistError::NotAPassive {
                reference: reference.clone(),
            });
        }
        if !(deviation.is_finite() && deviation > -1.0) {
            return Err(NetlistError::BadDeviation {
                reference: reference.clone(),
                deviation,
            });
        }
    }
    let intact = || match binding {
        Binding::OwnModel { path } => {
            own_model(component, part, path, sim_device, nodes).map(Some)
        }
        Binding::Passive(passive) => passive
            .element(component, part, nodes, deviation.unwrap_or(0.0))
            .map(Some),
        Binding::Library(entry) => modelled(
            component,
            part,
            &entry.kind,
            Cow::Borrowed(&entry.card),
            sim_device,
            nodes,
        )
        .map(Some),
        Binding::OpenBoundary => Ok(None),
        Binding::NetTie => net_tie(component, part, nodes),
        Binding::Actuator => {
            actuator::element(component, part, nodes, actuation)
        }
        Binding::Thermistor { b } => {
            thermistor::element(component, part, nodes, b, temperature)
                .map(Some)
        }
        Binding::Default => {
            defaulted(component, part, sim_device, nodes).map(Some)
        }
    };
    let replaced = |joined| {
        if actuation.is_some() || temperature.is_some() || deviation.is_some() {
            return Err(NetlistError::FaultConflict {
                reference: reference.clone(),
            });
        }
        fault::replacement(component, part, nodes, joined)
    };
    match settings.faults.get(reference) {
        None => intact(),
        Some(Fault::Open) => replaced(false),
        Some(Fault::Short) => replaced(true),
        Some(Fault::Bridge(groups)) => {
            fault::bridged(component, part, nodes, groups, intact()?)
        }
    }
}

/// The non-blank field `name` of `component`, or else of its symbol.
fn sim_field<'c>(
    component: &'c Component,
    part: &'c LibraryPart,
    name: &str,
) -> Option<&'c str> {
    component
        .fields
        .get(name)
        .or_else(|| part.fields.get(name))
        .map(String::as_str)
        .filter(|text| !text.trim().is_empty())
}

/// Alphabetic prefix of `component`'s reference designator (e.g. `"NT"` for
/// `"NT1"`), without the name of its board.
pub(super) fn reference_prefix(component: &Component) -> &str {
    let reference = &component.reference;
    reference
        .rsplit_once(BOARD_SEPARATOR)
        .map_or(reference.as_str(), |(_, designator)| designator)
        .split(|character: char| !character.is_ascii_alphabetic())
        .next()
        .unwrap_or_default()
}

/// Whether an unmodeled part is a connector or mechanical symbol (`J`, `TP`,
/// `H`, `MH`, `FID`) that contributes no electrical element of its own, leaving
/// its attached nets open for external stimulus.
fn is_open_boundary(component: &Component) -> bool {
    matches!(
        reference_prefix(component).to_ascii_uppercase().as_str(),
        "J" | "TP" | "H" | "MH" | "FID"
    )
}

/// Whether an unmodeled part is a KiCad net tie (`NT*`, e.g. `NetTie_2`,
/// `NetTie_3`, `NetTie_4`) that copper-shorts all of its pins together on the
/// PCB while keeping the attached net names distinct.
fn is_net_tie(component: &Component) -> bool {
    reference_prefix(component).eq_ignore_ascii_case("NT")
}

/// Star-connect all pins of a KiCad net tie to its first pin via tiny
/// `NET_TIE_OHMS` resistors so both net names remain probeable in simulation.
fn net_tie<'a>(
    component: &Component,
    part: &LibraryPart,
    nodes: &BTreeMap<&str, Cow<'_, str>>,
) -> Result<Option<Element<'a>>, NetlistError> {
    let Some((first_pin, rest)) = part.pins.split_first() else {
        return Ok(None);
    };
    let anchor = node(component, &first_pin.number, nodes)?;
    let base = element_name('R', &component.reference);
    let mut lines = Vec::new();
    for (index, pin) in rest.iter().enumerate() {
        let other = node(component, &pin.number, nodes)?;
        if other == anchor {
            continue;
        }
        let name = if rest.len() == 1 {
            base.clone()
        } else {
            format!("{base}_{}", index + 2)
        };
        lines.push(format!("{name} {anchor} {other} {NET_TIE_OHMS:e}"));
    }
    if lines.is_empty() {
        return Ok(None);
    }
    Ok(Some(Element {
        line: lines.join("\n"),
        card: None,
        defaulted: false,
        transistor: None,
    }))
}

/// `component` bound to the model that the `Sim.Library` file at `path`
/// defines, as KiCad's own simulator would bind it.
fn own_model<'a>(
    component: &Component,
    part: &LibraryPart,
    path: &str,
    sim_device: Option<&str>,
    nodes: &BTreeMap<&str, Cow<'_, str>>,
) -> Result<Element<'a>, NetlistError> {
    let reference = &component.reference;
    let text = std::fs::read_to_string(path).map_err(|error| {
        NetlistError::ModelFile {
            reference: reference.clone(),
            path: path.to_owned(),
            reason: error.to_string(),
        }
    })?;
    let defined = definitions(&text);
    let listed = || {
        let names: Vec<&str> = defined.iter().map(ModelKind::name).collect();
        if names.is_empty() {
            "no .model or .subckt".to_owned()
        } else {
            names.join(", ")
        }
    };
    let kind = match sim_field(component, part, SIM_NAME) {
        Some(name) => defined
            .iter()
            .find(|kind| kind.name().eq_ignore_ascii_case(name))
            .ok_or_else(|| NetlistError::NotInModelFile {
                reference: reference.clone(),
                name: name.to_owned(),
                path: path.to_owned(),
                defined: listed(),
            })?,
        None => match defined.as_slice() {
            [only] => only,
            _ => {
                return Err(NetlistError::NoSimName {
                    reference: reference.clone(),
                    path: path.to_owned(),
                    defined: listed(),
                });
            }
        },
    };
    let card = Cow::Owned(format!(".include \"{path}\""));
    match kind {
        ModelKind::Subckt { ports, .. }
            if sim_field(component, part, SIM_PINS).is_none() =>
        {
            let ordered = in_pin_order(component, part, ports);
            modelled(&ordered, part, kind, card, sim_device, nodes)
        }
        _ => modelled(component, part, kind, card, sim_device, nodes),
    }
}

/// `component` with `Sim.Pins` mapping its pins, in pin-number order, to
/// `ports` in port order, which is KiCad's default when no `Sim.Pins` is set.
fn in_pin_order(
    component: &Component,
    part: &LibraryPart,
    ports: &[String],
) -> Component {
    let mut numbers: Vec<&str> =
        part.pins.iter().map(|pin| pin.number.as_str()).collect();
    numbers
        .sort_by_key(|number| (number.parse::<u64>().ok(), number.to_string()));
    let pairs: Vec<String> = numbers
        .iter()
        .zip(ports)
        .map(|(number, port)| format!("{number}={port}"))
        .collect();
    let mut ordered = component.clone();
    ordered.fields.insert(SIM_PINS.to_owned(), pairs.join(" "));
    ordered
}

/// A two-terminal part whose Value is its only parameter.
#[derive(Debug, Clone, Copy)]
enum Passive {
    Resistor,
    Capacitor,
    Inductor,
}

impl Passive {
    /// The passive `component` is, by `Sim.Device` or else reference prefix.
    fn of(component: &Component, sim_device: Option<&str>) -> Option<Self> {
        let letter = match sim_device {
            Some(device) => device,
            None => reference_prefix(component),
        };
        match letter.to_ascii_uppercase().as_str() {
            "R" => Some(Self::Resistor),
            "C" => Some(Self::Capacitor),
            "L" => Some(Self::Inductor),
            _ => None,
        }
    }

    fn letter(self) -> char {
        match self {
            Self::Resistor => 'R',
            Self::Capacitor => 'C',
            Self::Inductor => 'L',
        }
    }

    fn unit(self) -> Unit {
        match self {
            Self::Resistor => Unit::Ohm,
            Self::Capacitor => Unit::Farad,
            Self::Inductor => Unit::Henry,
        }
    }

    /// `component` as an element, its Value off by the fraction `deviation`.
    fn element<'a>(
        self,
        component: &Component,
        part: &LibraryPart,
        nodes: &BTreeMap<&str, Cow<'_, str>>,
        deviation: f64,
    ) -> Result<Element<'a>, NetlistError> {
        if component.fields.contains_key(SIM_PARAMS) {
            return Err(NetlistError::PassiveParams {
                reference: component.reference.clone(),
            });
        }
        let [first, second] = part.pins.as_slice() else {
            return Err(NetlistError::PassivePins {
                reference: component.reference.clone(),
                count: part.pins.len(),
            });
        };
        let unit = self.unit();
        let value = value::parse(&component.value, unit).ok_or_else(|| {
            NetlistError::BadValue {
                reference: component.reference.clone(),
                value: component.value.clone(),
                expected: unit.describe(),
            }
        })? * (1.0 + deviation);
        Ok(Element {
            line: format!(
                "{} {} {} {value:e}",
                element_name(self.letter(), &component.reference),
                node(component, &first.number, nodes)?,
                node(component, &second.number, nodes)?,
            ),
            card: None,
            defaulted: false,
            transistor: None,
        })
    }
}

/// A SPICE device that takes a `.model` card.
#[derive(Debug)]
struct Device {
    /// The type as a `.model` card spells it, such as `npn`.
    model_type: &'static str,
    /// The `Sim.Device` values this type satisfies.
    sim_devices: &'static [&'static str],
    letter: char,
    /// Pin roles in the element line's node order.
    roles: &'static [&'static str],
    /// A role that, when no pin plays it, is tied to another role's pin.
    fallback: Option<(&'static str, &'static str)>,
}

/// Every device kitest writes element lines for.
const DEVICES: &[Device] = &[
    Device {
        model_type: "npn",
        sim_devices: &["NPN"],
        letter: 'Q',
        roles: &["C", "B", "E"],
        fallback: None,
    },
    Device {
        model_type: "pnp",
        sim_devices: &["PNP"],
        letter: 'Q',
        roles: &["C", "B", "E"],
        fallback: None,
    },
    Device {
        model_type: "d",
        sim_devices: &["D"],
        letter: 'D',
        roles: &["A", "K"],
        fallback: None,
    },
    Device {
        model_type: "njf",
        sim_devices: &["NJFET"],
        letter: 'J',
        roles: &["D", "G", "S"],
        fallback: None,
    },
    Device {
        model_type: "pjf",
        sim_devices: &["PJFET"],
        letter: 'J',
        roles: &["D", "G", "S"],
        fallback: None,
    },
    Device {
        model_type: "nmos",
        sim_devices: &["NMOS"],
        letter: 'M',
        roles: &["D", "G", "S", "B"],
        fallback: Some(("B", "S")),
    },
    Device {
        model_type: "pmos",
        sim_devices: &["PMOS"],
        letter: 'M',
        roles: &["D", "G", "S", "B"],
        fallback: Some(("B", "S")),
    },
    Device {
        model_type: "vdmos",
        sim_devices: &["NMOS", "PMOS"],
        letter: 'M',
        roles: &["D", "G", "S"],
        fallback: None,
    },
];

impl Device {
    fn by_model_type(model_type: &str) -> Option<&'static Self> {
        DEVICES
            .iter()
            .find(|device| device.model_type.eq_ignore_ascii_case(model_type))
    }

    /// The device a `Sim.Device` value defaults to.
    fn by_sim_device(sim_device: &str) -> Option<&'static Self> {
        DEVICES.iter().find(|device| {
            device.sim_devices[0].eq_ignore_ascii_case(sim_device)
                && device.model_type != "vdmos"
        })
    }

    fn satisfies(&self, sim_device: &str) -> bool {
        self.sim_devices
            .iter()
            .any(|name| name.eq_ignore_ascii_case(sim_device))
    }

    /// The nodes of `component` in this device's role order.
    fn nodes<'n>(
        &self,
        component: &Component,
        part: &LibraryPart,
        nodes: &'n BTreeMap<&str, Cow<'_, str>>,
    ) -> Result<Vec<&'n str>, NetlistError> {
        let by_role = pin_roles(component, part, self.roles)?;
        self.roles
            .iter()
            .map(|role| {
                let stand_in = self
                    .fallback
                    .filter(|(missing, _)| missing == role)
                    .and_then(|(_, other)| by_role.get(other));
                let pin = by_role
                    .get(role)
                    .or(stand_in)
                    .ok_or_else(|| missing_role(component, role, self.roles))?;
                node(component, pin, nodes)
            })
            .collect()
    }

    /// `component` as a transistor on `nodes`, or `None` for a diode.
    fn transistor(
        &self,
        component: &Component,
        nodes: &[&str],
    ) -> Option<Transistor> {
        (self.letter != 'D').then(|| Transistor {
            reference: component.reference.clone(),
            model_type: self.model_type,
            nodes: nodes.iter().map(|&node| node.to_owned()).collect(),
        })
    }
}

/// `component` bound to a model of `kind`, whose definition is `card`.
fn modelled<'a>(
    component: &Component,
    part: &LibraryPart,
    kind: &ModelKind,
    card: Cow<'a, str>,
    sim_device: Option<&str>,
    nodes: &BTreeMap<&str, Cow<'_, str>>,
) -> Result<Element<'a>, NetlistError> {
    let (letter, ordered, model, transistor) = match kind {
        ModelKind::Model { name, device } => {
            let chosen = Device::by_model_type(device).ok_or_else(|| {
                NetlistError::UnsupportedDevice {
                    reference: component.reference.clone(),
                    device: device.clone(),
                }
            })?;
            if let Some(sim_device) = sim_device
                && Device::by_sim_device(sim_device).is_some()
                && !chosen.satisfies(sim_device)
            {
                return Err(NetlistError::ModelMismatch {
                    reference: component.reference.clone(),
                    sim_device: sim_device.to_owned(),
                    value: component.value.clone(),
                    model_type: device.clone(),
                });
            }
            let ordered = chosen.nodes(component, part, nodes)?;
            let transistor = chosen.transistor(component, &ordered);
            (chosen.letter, ordered, name, transistor)
        }
        ModelKind::Subckt { name, ports } => {
            let roles: Vec<&str> = ports.iter().map(String::as_str).collect();
            let by_role = pin_roles(component, part, &roles)?;
            let ordered = roles
                .iter()
                .map(|role| {
                    let pin = by_role
                        .get(role)
                        .ok_or_else(|| missing_role(component, role, &roles))?;
                    node(component, pin, nodes)
                })
                .collect::<Result<Vec<_>, _>>()?;
            (SUBCIRCUIT_LETTER, ordered, name, None)
        }
    };
    Ok(Element {
        line: format!(
            "{} {} {model}",
            element_name(letter, &component.reference),
            ordered.join(" "),
        ),
        card: Some(card),
        defaulted: false,
        transistor,
    })
}

/// `component` on the default model for its `Sim.Device`, if it has one.
fn defaulted<'a>(
    component: &Component,
    part: &LibraryPart,
    sim_device: Option<&str>,
    nodes: &BTreeMap<&str, Cow<'_, str>>,
) -> Result<Element<'a>, NetlistError> {
    let Some(sim_device) = sim_device else {
        return Err(NetlistError::NoModel {
            reference: component.reference.clone(),
            value: component.value.clone(),
        });
    };
    let device = Device::by_sim_device(sim_device).ok_or_else(|| {
        NetlistError::UnsupportedDevice {
            reference: component.reference.clone(),
            device: sim_device.to_owned(),
        }
    })?;
    let model = format!("{DEFAULT_MODEL_PREFIX}{}", component.reference);
    let parameters = component
        .fields
        .get(SIM_PARAMS)
        .map(|parameters| format!(" ({parameters})"))
        .unwrap_or_default();
    let ordered = device.nodes(component, part, nodes)?;
    Ok(Element {
        line: format!(
            "{} {} {model}",
            element_name(device.letter, &component.reference),
            ordered.join(" "),
        ),
        card: Some(Cow::Owned(format!(
            ".model {model} {}{parameters}",
            device.model_type
        ))),
        defaulted: true,
        transistor: device.transistor(component, &ordered),
    })
}

/// The element name for `reference`, prefixed with `letter` unless it starts so.
/// A reference with the name of a board always gets the letter.
pub(super) fn element_name(letter: char, reference: &str) -> String {
    if !reference.contains(BOARD_SEPARATOR)
        && reference
            .chars()
            .next()
            .is_some_and(|first| first.eq_ignore_ascii_case(&letter))
    {
        reference.to_owned()
    } else {
        format!("{letter}{reference}")
    }
}

/// The SPICE node on pin `pin` of `component`.
pub(super) fn node<'n>(
    component: &Component,
    pin: &str,
    nodes: &'n BTreeMap<&str, Cow<'_, str>>,
) -> Result<&'n str, NetlistError> {
    component
        .pins
        .get(pin)
        .and_then(|net| nodes.get(net.as_str()))
        .map(AsRef::as_ref)
        .ok_or_else(|| NetlistError::MissingPinNet {
            reference: component.reference.clone(),
            pin: pin.to_owned(),
        })
}

fn missing_role(
    component: &Component,
    role: &str,
    roles: &[&str],
) -> NetlistError {
    NetlistError::MissingRole {
        reference: component.reference.clone(),
        role: role.to_owned(),
        roles: roles.join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{LibraryId, LibraryPin, PinKind};
    use super::*;

    /// A placed part whose pins, by number, sit on nets named after them.
    fn component(
        reference: &str,
        value: &str,
        fields: &[(&str, &str)],
        pins: &[&str],
    ) -> Component {
        Component {
            reference: reference.into(),
            value: value.into(),
            library: LibraryId {
                library: "lib".into(),
                part: "part".into(),
            },
            fields: fields
                .iter()
                .map(|(name, text)| ((*name).to_owned(), (*text).to_owned()))
                .collect(),
            pins: pins
                .iter()
                .map(|pin| ((*pin).to_owned(), format!("n{pin}")))
                .collect(),
            sheet: "/".into(),
            excluded_from_sim: false,
            dnp: false,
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

    fn nodes(component: &Component) -> BTreeMap<&str, Cow<'_, str>> {
        component
            .pins
            .values()
            .map(|net| (net.as_str(), Cow::Borrowed(net.as_str())))
            .collect()
    }

    fn resolve<'a>(
        component: &Component,
        part: &LibraryPart,
        libraries: &'a [ModelLibrary],
    ) -> Result<Element<'a>, NetlistError> {
        element(
            component,
            part,
            libraries,
            &nodes(component),
            &PartSettings::default(),
        )
        .map(|item| item.expect("expected an element, not an open port"))
    }

    const TWO_PINS: &[(&str, &str)] = &[("1", ""), ("2", "")];
    const EBC: &[(&str, &str)] = &[("1", "E"), ("2", "B"), ("3", "C")];

    #[test]
    fn a_resistor_is_its_value_in_ohms() {
        let resistor = component("R1", "4k7", &[], &["1", "2"]);
        let element =
            resolve(&resistor, &part(TWO_PINS), &[]).expect("resolves");
        assert_eq!(element.line, "R1 n1 n2 4.7e3");
        assert_eq!(element.card, None);
    }

    #[test]
    fn a_capacitor_takes_its_unit() {
        let capacitor = component("C1", "470pF", &[], &["1", "2"]);
        let element =
            resolve(&capacitor, &part(TWO_PINS), &[]).expect("resolves");
        assert_eq!(element.line, "C1 n1 n2 4.7e-10");
    }

    #[test]
    fn a_passive_value_kitest_cannot_read_names_the_part() {
        let resistor = component("R3", "10k 1%", &[], &["1", "2"]);
        let error = resolve(&resistor, &part(TWO_PINS), &[]).unwrap_err();
        let message = error.to_string();
        assert!(matches!(error, NetlistError::BadValue { .. }));
        assert!(
            message.contains("R3") && message.contains("10k 1%"),
            "{message}"
        );
    }

    #[test]
    fn a_resistor_network_prefix_is_not_a_resistor() {
        let network = component("RN1", "4x10k", &[], &["1", "2"]);
        assert!(matches!(
            resolve(&network, &part(TWO_PINS), &[]),
            Err(NetlistError::NoModel { .. })
        ));
    }

    #[test]
    fn a_bjt_is_written_collector_base_emitter_with_its_card() {
        let libraries = [ModelLibrary::bundled()];
        let transistor = component("Q1", "2N3904", &[], &["1", "2", "3"]);
        let element =
            resolve(&transistor, &part(EBC), &libraries).expect("resolves");
        assert_eq!(element.line, "Q1 n3 n2 n1 2N3904");
        assert!(element.card.expect("card").starts_with(".model 2N3904 npn"));
        assert!(!element.defaulted);
    }

    #[test]
    fn a_reference_is_prefixed_with_the_element_letter() {
        let libraries = [ModelLibrary::bundled()];
        let transistor = component("T1", "2N3904", &[], &["1", "2", "3"]);
        let element =
            resolve(&transistor, &part(EBC), &libraries).expect("resolves");
        assert!(element.line.starts_with("QT1 "), "{}", element.line);
    }

    #[test]
    fn the_first_library_covering_a_value_wins() {
        let project = ModelLibrary::parse(
            "[[model]]\nvalues = [\"2N3904\"]\ncard = \".model mine npn (bf=50)\"\n",
        )
        .expect("parses");
        let libraries = [project, ModelLibrary::bundled()];
        let transistor = component("Q1", "2N3904", &[], &["1", "2", "3"]);
        let element =
            resolve(&transistor, &part(EBC), &libraries).expect("resolves");
        assert!(element.line.ends_with(" mine"), "{}", element.line);
    }

    #[test]
    fn a_model_contradicting_sim_device_is_rejected() {
        let libraries = [ModelLibrary::bundled()];
        let transistor = component(
            "Q1",
            "2N3904",
            &[("Sim.Device", "PNP")],
            &["1", "2", "3"],
        );
        assert!(matches!(
            resolve(&transistor, &part(EBC), &libraries),
            Err(NetlistError::ModelMismatch { .. })
        ));
    }

    #[test]
    fn a_part_with_only_sim_device_runs_on_defaults_and_says_so() {
        let transistor = component(
            "Q2",
            "BC547",
            &[("Sim.Device", "NPN"), ("Sim.Params", "bf=200")],
            &["1", "2", "3"],
        );
        let element = resolve(&transistor, &part(EBC), &[]).expect("resolves");
        assert_eq!(element.line, "Q2 n3 n2 n1 kitest_default_Q2");
        assert_eq!(
            element.card.as_deref(),
            Some(".model kitest_default_Q2 npn (bf=200)")
        );
        assert!(element.defaulted);
    }

    #[test]
    fn a_three_pin_mosfet_ties_bulk_to_source() {
        let mosfet = component(
            "Q3",
            "2N7002",
            &[("Sim.Device", "NMOS")],
            &["1", "2", "3"],
        );
        let pins = [("1", "G"), ("2", "S"), ("3", "D")];
        let element = resolve(&mosfet, &part(&pins), &[]).expect("resolves");
        assert_eq!(element.line, "MQ3 n3 n1 n2 n2 kitest_default_Q3");
    }

    #[test]
    fn a_subcircuit_is_wired_in_its_port_order() {
        let library = ModelLibrary::parse(
            "[[model]]\nvalues = [\"ESD2\"]\nports = [\"IO\", \"GND\"]\n\
             card = \".subckt ESD2 a b\\nD1 b a dz\\n.ends\"\n",
        )
        .expect("parses");
        let protection = component("U1", "ESD2", &[], &["1", "2"]);
        let pins = [("1", "GND"), ("2", "IO")];
        let element =
            resolve(&protection, &part(&pins), std::slice::from_ref(&library))
                .expect("resolves");
        assert_eq!(element.line, "XU1 n2 n1 ESD2");
    }

    #[test]
    fn a_part_with_no_model_says_how_to_fix_it() {
        let ic = component("U1", "MysteryIC", &[], &["1", "2"]);
        let error = resolve(&ic, &part(TWO_PINS), &[]).unwrap_err();
        let message = error.to_string();
        assert!(matches!(error, NetlistError::NoModel { .. }));
        assert!(
            message.contains("U1") && message.contains("exclude"),
            "{message}"
        );
    }

    /// A temporary SPICE file holding `text`, and its path.
    fn spice_file(text: &str) -> (tempfile::TempDir, String) {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("models.lib");
        std::fs::write(&path, text).expect("written");
        let path = path.display().to_string();
        (directory, path)
    }

    const MODELS: &str = "* vendor models\n\
        .model MYQ NPN(IS=1e-14 BF=200\n\
        + VAF=100)\n\
        .subckt OPAMP inp inn out vcc vee\n\
        R1 inp inn 1meg\n\
        .ends OPAMP\n";

    #[test]
    fn a_model_file_on_the_part_binds_its_named_model_ahead_of_the_library() {
        let (_directory, path) = spice_file(MODELS);
        let transistor = component(
            "Q1",
            "2N3904",
            &[("Sim.Library", &path), ("Sim.Name", "myq")],
            &["1", "2", "3"],
        );
        let libraries = [ModelLibrary::bundled()];
        let element =
            resolve(&transistor, &part(EBC), &libraries).expect("binds");
        assert_eq!(element.line, "Q1 n3 n2 n1 MYQ");
        assert_eq!(
            element.card.as_deref(),
            Some(&*format!(".include \"{path}\""))
        );
    }

    #[test]
    fn a_subcircuit_without_sim_pins_takes_pins_in_number_order() {
        let (_directory, path) = spice_file(MODELS);
        let amplifier = component(
            "U1",
            "TL072",
            &[("Sim.Library", &path), ("Sim.Name", "OPAMP")],
            &["1", "2", "3", "4", "5"],
        );
        let pins =
            [("1", "+"), ("2", "-"), ("3", "~"), ("4", "V+"), ("5", "V-")];
        let element = resolve(&amplifier, &part(&pins), &[]).expect("binds");
        assert_eq!(element.line, "XU1 n1 n2 n3 n4 n5 OPAMP");
    }

    #[test]
    fn a_model_file_problem_names_the_part_and_what_the_file_defines() {
        let (_directory, path) = spice_file(MODELS);
        let missing = component(
            "Q1",
            "2N3904",
            &[("Sim.Library", &path), ("Sim.Name", "Q2N2222")],
            &["1", "2", "3"],
        );
        let message = resolve(&missing, &part(EBC), &[])
            .expect_err("not defined")
            .to_string();
        assert!(message.contains("\"Q2N2222\""), "{message}");
        assert!(message.contains("MYQ, OPAMP"), "{message}");

        let unnamed = component(
            "Q1",
            "2N3904",
            &[("Sim.Library", &path)],
            &["1", "2", "3"],
        );
        assert!(matches!(
            resolve(&unnamed, &part(EBC), &[]),
            Err(NetlistError::NoSimName { .. })
        ));

        let unreadable = component(
            "Q1",
            "2N3904",
            &[("Sim.Library", "/nonexistent/q.lib")],
            &["1", "2", "3"],
        );
        assert!(matches!(
            resolve(&unreadable, &part(EBC), &[]),
            Err(NetlistError::ModelFile { .. })
        ));
    }

    #[test]
    fn a_device_kitest_does_not_write_is_rejected() {
        let switch =
            component("S1", "SW", &[("Sim.Device", "SW")], &["1", "2"]);
        assert!(matches!(
            resolve(&switch, &part(TWO_PINS), &[]),
            Err(NetlistError::UnsupportedDevice { .. })
        ));
    }

    #[test]
    fn a_role_no_pin_plays_is_rejected() {
        let transistor = component("Q1", "2N3904", &[], &["1", "2"]);
        let pins = [("1", "E"), ("2", "B")];
        assert!(matches!(
            resolve(&transistor, &part(&pins), &[ModelLibrary::bundled()]),
            Err(NetlistError::MissingRole { role, .. }) if role == "C"
        ));
    }

    #[test]
    fn unmodeled_connectors_and_mechanical_parts_are_skipped_as_open_ports() {
        for reference in ["J3", "TP1", "H1", "MH2", "FID1"] {
            let connector =
                component(reference, "Conn_01x02", &[], &["1", "2"]);
            let resolved = element(
                &connector,
                &part(TWO_PINS),
                &[],
                &nodes(&connector),
                &PartSettings::default(),
            )
            .expect("open boundary");
            assert!(resolved.is_none(), "{reference} should be skipped");
        }
        // A J-prefixed JFET with Sim.Device still simulates.
        let jfet = component(
            "J1",
            "JFET",
            &[("Sim.Device", "NJFET")],
            &["1", "2", "3"],
        );
        let pins = [("1", "D"), ("2", "G"), ("3", "S")];
        let resolved =
            resolve(&jfet, &part(&pins), &[]).expect("explicit JFET simulates");
        assert!(resolved.defaulted);
    }

    #[test]
    fn unmodeled_net_ties_short_all_pins_with_low_ohm_resistors() {
        let tie2 = component("NT1", "NetTie_2", &[], &["1", "2"]);
        let resolved2 = resolve(&tie2, &part(TWO_PINS), &[]).expect("tie2");
        assert_eq!(resolved2.line, "RNT1 n1 n2 1e-4");
        assert!(!resolved2.defaulted);
        assert!(resolved2.card.is_none());

        let tie3 = component("NT2", "NetTie_3", &[], &["1", "2", "3"]);
        let three_pins = [("1", "1"), ("2", "2"), ("3", "3")];
        let resolved3 = resolve(&tie3, &part(&three_pins), &[]).expect("tie3");
        assert_eq!(resolved3.line, "RNT2_2 n1 n2 1e-4\nRNT2_3 n1 n3 1e-4");
        assert!(!resolved3.defaulted);

        // A net tie whose pins already share the same net emits nothing.
        let mut same_net = component("NT3", "NetTie_2", &[], &["1", "2"]);
        let shared = same_net.pins["1"].clone();
        same_net.pins.insert("2".to_owned(), shared.clone());
        let same = element(
            &same_net,
            &part(TWO_PINS),
            &[],
            &BTreeMap::from([(shared.as_str(), Cow::Borrowed("gnd"))]),
            &PartSettings::default(),
        )
        .expect("same-net tie");
        assert!(same.is_none());

        // An explicit Sim.Device on an NT-prefixed part still overrides.
        let explicit =
            component("NT4", "NetTie_2", &[("Sim.Device", "R")], &["1", "2"]);
        assert!(matches!(
            resolve(&explicit, &part(TWO_PINS), &[]),
            Err(NetlistError::BadValue { .. })
        ));
    }
}
