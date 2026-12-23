//! A view: a stack of panes sharing one x axis, a hover line, and cursors.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::ops::RangeInclusive;

use eframe::egui;
use serde::Serialize;

use super::measure::{Measurement, Value};
use super::pane::{Action, Pane, Shared};
use super::window::{Window, X_GRID_LINES};
use super::{Channel, Colors, Quantity, Unit};
use crate::control::Command;

/// A trace, level, and edge that align each run to time zero.
#[derive(Debug, Clone)]
struct Trigger {
    identity: String,
    level: f64,
    rising: bool,
}

/// What the panes of a view share: the x axis and its window, the hover
/// line, the cursors, and the markers measurements place.
pub(super) struct Link {
    pub quantity: Quantity,
    pub x: Window,
    pub hover: Option<f64>,
    pub a: Option<f64>,
    pub b: Option<f64>,
    pub markers: Vec<(usize, f64, String)>,
}

impl Link {
    /// The window measurements cover: between the cursors when both are
    /// placed, else the visible x range.
    pub fn over(&self) -> RangeInclusive<f64> {
        match (self.a, self.b) {
            (Some(a), Some(b)) if a != b => a.min(b)..=a.max(b),
            _ => self.x.range(),
        }
    }
}

/// A capture's channels, laid out in panes over one shared x axis.
pub struct View {
    kind: &'static str,
    link: Link,
    channels: Vec<Channel>,
    reference: Vec<Channel>,
    panes: Vec<Pane>,
    expectations: Vec<kitest_scope::Expectation>,
    source_expectations: Vec<kitest_scope::Expectation>,
    fixed_markers: Vec<(usize, f64, String)>,
    harmonic_markers: Vec<(usize, f64, String)>,
    show_harmonics: Option<bool>,
    show_margins: Option<bool>,
    horizontal_markers: Vec<(usize, f64, String)>,
    reference_trace: Option<usize>,
    reference_basis: Option<String>,
    trigger: Option<Trigger>,
}

/// A stability margin: its marker, and its value as text.
struct Margin {
    marker: (usize, f64, String),
    reading: String,
}

impl View {
    /// A view of `channels` over `x`, one pane per group of channel indices.
    ///
    /// Each group's channels share a quantity.
    pub(super) fn new(
        kind: &'static str,
        x: Quantity,
        channels: Vec<Channel>,
        groups: Vec<Vec<usize>>,
        expectations: &[kitest_scope::Expectation],
    ) -> Self {
        let shown = vec![
            true;
            channels
                .iter()
                .map(|channel| channel.trace + 1)
                .max()
                .unwrap_or(0)
        ];
        let panes = groups
            .into_iter()
            .filter(|group| !group.is_empty())
            .map(|group| Pane::new(group, &channels, &shown))
            .collect();
        Self {
            kind,
            link: Link {
                quantity: x,
                x: fit_x(&channels, &shown),
                hover: None,
                a: None,
                b: None,
                markers: Vec::new(),
            },
            channels,
            reference: Vec::new(),
            panes,
            expectations: expectations.to_vec(),
            source_expectations: expectations.to_vec(),
            fixed_markers: Vec::new(),
            harmonic_markers: Vec::new(),
            show_harmonics: (kind == "spectrum").then_some(false),
            show_margins: (kind == super::bode::KIND).then_some(false),
            horizontal_markers: Vec::new(),
            reference_trace: None,
            reference_basis: None,
            trigger: None,
        }
    }

    /// Names one run's channels without changing their source identity or grid.
    pub fn name_run(&mut self, run: usize, trace_offset: usize, suffix: &str) {
        for channel in &mut self.channels {
            channel.run = run;
            channel.trace += trace_offset;
            channel.name.push_str(suffix);
        }
        for expectation in &mut self.expectations {
            expectation.trace.push_str(suffix);
        }
        self.source_expectations.clone_from(&self.expectations);
    }

    /// Appends an independently sampled run to compatible panes.
    pub fn append(&mut self, mut run: Self) {
        assert_eq!(self.kind, run.kind);
        let offset = self.channels.len();
        self.channels.append(&mut run.channels);
        let shown =
            vec![
                true;
                self.channels.iter().map(|c| c.trace + 1).max().unwrap_or(0)
            ];
        for pane in run.panes {
            let indices = pane.channels.iter().map(|index| index + offset);
            if let Some(existing) = self
                .panes
                .iter_mut()
                .find(|existing| existing.quantity == pane.quantity)
            {
                existing.channels.extend(indices);
            } else {
                self.panes.push(Pane::new(
                    indices.collect(),
                    &self.channels,
                    &shown,
                ));
            }
        }
        self.expectations.append(&mut run.expectations);
        self.source_expectations.clone_from(&self.expectations);
        self.fit(&shown);
    }

    /// Replaces the channels with `next`, keeping layout, cursors, and zoom
    /// when both views have the same axes, and keeping this run as reference.
    pub fn replace(&mut self, mut next: Self, shown: &[bool], refit: bool) {
        if self.kind != next.kind || self.link.quantity != next.link.quantity {
            *self = next;
            return;
        }
        let selected = self
            .reference_trace
            .and_then(|trace| self.channels.iter().find(|c| c.trace == trace))
            .map(|c| c.name.clone());
        if let Some(name) = selected {
            let trace = next
                .channels
                .iter()
                .find(|c| c.name == name)
                .map(|c| c.trace);
            next.set_reference(trace, shown);
            if trace.is_none() {
                for channel in &mut self.channels {
                    channel.display(channel.source_y.clone());
                }
            }
        }
        let old_channels = std::mem::take(&mut self.channels);
        next.trigger = self.trigger.clone();
        next.show_harmonics = self.show_harmonics;
        next.show_margins = self.show_margins;
        next.apply_trigger(refit);
        next.link.a = self.link.a;
        next.link.b = self.link.b;
        next.link.hover = self.link.hover;
        if !refit {
            next.link.x = self.link.x;
        }

        let mut panes = Vec::new();
        for old in &self.panes {
            let indices: Vec<usize> = old
                .channels
                .iter()
                .filter_map(|&index| {
                    let channel = &old_channels[index];
                    next.channels.iter().position(|candidate| {
                        candidate.name == channel.name
                            && candidate.quantity == channel.quantity
                    })
                })
                .collect();
            if !indices.is_empty() {
                let mut pane = Pane::new(indices, &next.channels, shown);
                pane.preserve(old, refit);
                panes.push(pane);
            }
        }
        for index in 0..next.channels.len() {
            if panes.iter().any(|pane| pane.channels.contains(&index)) {
                continue;
            }
            let quantity = next.channels[index].quantity;
            if let Some(pane) =
                panes.iter_mut().find(|pane| pane.quantity == quantity)
            {
                pane.channels.push(index);
            } else {
                panes.push(Pane::new(vec![index], &next.channels, shown));
            }
        }
        next.panes = panes;
        if self.reference_basis == next.reference_basis {
            next.reference = old_channels;
        }
        *self = next;
    }

    /// A spectrum view of every transient channel over the visible time window,
    /// or `None` for another kind of view.
    pub fn spectrum(&self, _shown: &[bool]) -> Option<Self> {
        if self.kind != "transient" {
            return None;
        }
        let frequency = Quantity {
            name: "frequency",
            unit: Unit::Si("Hz"),
            log: true,
            threshold: None,
            measurements: &[],
        };
        let magnitude = Quantity {
            name: "spectrum",
            unit: Unit::Plain(" dBV"),
            log: false,
            threshold: None,
            measurements: super::measure::MAGNITUDE,
        };
        let over = self.link.x.range();
        let mut channels = Vec::new();
        let mut markers = Vec::new();
        let mut harmonic_markers = Vec::new();
        let mut horizontal_markers = Vec::new();
        for channel in &self.channels {
            let samples = channel
                .x
                .iter()
                .filter(|at| over.contains(at))
                .count()
                .next_power_of_two()
                .clamp(256, 65_536);
            let Some(spectrum) =
                channel.curve().spectrum(over.clone(), samples)
            else {
                continue;
            };
            let bin_width = spectrum.bin_width();
            let x: Vec<f64> = (1..spectrum.amplitudes().len())
                .map(|bin| (bin as f64 * bin_width).log10())
                .collect();
            let y: Vec<f64> = spectrum
                .amplitudes()
                .iter()
                .skip(1)
                .map(|amplitude| {
                    20.0 * amplitude.max(f64::MIN_POSITIVE).log10()
                })
                .collect();
            let noise =
                20.0 * spectrum.noise_floor().max(f64::MIN_POSITIVE).log10();
            horizontal_markers.push((
                channel.trace,
                noise,
                format!("noise floor {:.1} dBV", noise),
            ));
            if let Some(tone) = spectrum.dominant() {
                for harmonic in 1..=8 {
                    let hertz = tone.hertz * harmonic as f64;
                    if hertz <= 10f64.powf(*x.last()?) {
                        let label = if harmonic == 1 {
                            frequency.reading(hertz.log10(), 0.0)
                        } else {
                            format!("{harmonic}f")
                        };
                        let marker = (channel.trace, hertz.log10(), label);
                        if harmonic == 1 {
                            markers.push(marker);
                        } else {
                            harmonic_markers.push(marker);
                        }
                    }
                }
            }
            channels.push(Channel::new(
                &channel.name,
                channel.trace,
                magnitude,
                x,
                y,
            ));
        }
        if channels.is_empty() {
            return None;
        }
        let all = (0..channels.len()).collect();
        let mut view = Self::new(
            "spectrum",
            frequency,
            channels,
            vec![all],
            &self.expectations,
        );
        view.fixed_markers = markers;
        view.harmonic_markers = harmonic_markers;
        view.horizontal_markers = horizontal_markers;
        Some(view)
    }

    /// Whether this transient view can align runs to a trigger.
    pub fn can_trigger(&self) -> bool {
        self.kind == "transient"
    }

    /// Whether cursor A supplies a level for a trigger.
    pub fn can_set_trigger(&self) -> bool {
        self.can_trigger() && self.link.a.is_some()
    }

    /// Aligns the first `trace` crossing of cursor A's level to time zero.
    pub fn set_trigger(&mut self, trace: usize, rising: bool, shown: &[bool]) {
        let Some(at) = self.link.a else { return };
        let Some(level) = self
            .channels
            .iter()
            .find(|channel| channel.trace == trace)
            .and_then(|channel| channel.curve().at(at))
        else {
            return;
        };
        self.set_trigger_level(trace, level, rising, shown);
    }

    /// Aligns the first `trace` crossing of `level`, on the given edge, to
    /// time zero.
    pub fn set_trigger_level(
        &mut self,
        trace: usize,
        level: f64,
        rising: bool,
        shown: &[bool],
    ) {
        let Some(channel) =
            self.channels.iter().find(|channel| channel.trace == trace)
        else {
            return;
        };
        self.trigger = Some(Trigger {
            identity: channel.identity.clone(),
            level,
            rising,
        });
        self.apply_trigger(true);
        for pane in &mut self.panes {
            pane.fit_expectations(&self.channels, shown, &self.expectations);
        }
    }

    /// Clears the trigger and restores the capture's absolute time axis.
    pub fn clear_trigger(&mut self, shown: &[bool]) {
        self.trigger = None;
        self.expectations.clone_from(&self.source_expectations);
        for channel in &mut self.channels {
            channel.shift_x(0.0);
        }
        self.link.x = fit_x(&self.channels, shown);
        self.link.a = None;
    }

    /// The trigger as a short status line.
    pub fn trigger_line(&self) -> Option<String> {
        let trigger = self.trigger.as_ref()?;
        let channel = self
            .channels
            .iter()
            .find(|channel| channel.identity == trigger.identity)?;
        Some(format!(
            "trigger {} {} through {}",
            channel.name,
            if trigger.rising { "rising" } else { "falling" },
            channel
                .quantity
                .reading(trigger.level, trigger.level.abs().max(1e-12),)
        ))
    }

    /// Applies the trigger to the current channels.
    fn apply_trigger(&mut self, refit: bool) {
        let Some(trigger) = self.trigger.as_ref() else {
            return;
        };
        let mut offsets = BTreeMap::new();
        for channel in self
            .channels
            .iter()
            .filter(|channel| channel.identity == trigger.identity)
        {
            let Some((&first, &last)) =
                channel.source_x.first().zip(channel.source_x.last())
            else {
                continue;
            };
            let curve = kitest_measure::Curve::new(
                &channel.source_x,
                &channel.source_y,
            );
            if let Some(crossing) = curve
                .crossings(trigger.level, first..=last)
                .into_iter()
                .find(|crossing| crossing.rising == trigger.rising)
            {
                offsets.insert(channel.run, crossing.x);
            }
        }
        for channel in &mut self.channels {
            channel.shift_x(offsets.get(&channel.run).copied().unwrap_or(0.0));
        }
        self.expectations.clone_from(&self.source_expectations);
        for expectation in &mut self.expectations {
            let offset = self
                .channels
                .iter()
                .find(|channel| channel.name == expectation.trace)
                .and_then(|channel| offsets.get(&channel.run))
                .copied()
                .unwrap_or(0.0);
            match &mut expectation.region {
                kitest_scope::Region::Band { start, end, .. }
                | kitest_scope::Region::Swing { start, end, .. }
                | kitest_scope::Region::Ceiling { start, end, .. }
                | kitest_scope::Region::Floor { start, end, .. } => {
                    *start -= offset;
                    *end -= offset;
                }
                _ => {}
            }
        }
        if refit {
            let shown = vec![
                true;
                self.channels
                    .iter()
                    .map(|channel| channel.trace + 1)
                    .max()
                    .unwrap_or(0)
            ];
            self.link.x = fit_x(&self.channels, &shown);
        }
        self.link.a = Some(0.0);
    }

    /// Whether this view can divide its responses by a reference trace.
    pub fn can_reference(&self) -> bool {
        self.kind == "AC sweep"
    }

    /// The trace the responses are divided by, or `None` for absolute responses.
    pub fn reference_trace(&self) -> Option<usize> {
        self.reference_trace
    }

    /// Divides every magnitude and phase response by `trace`, or restores the
    /// absolute responses for `None`.
    pub fn set_reference(&mut self, trace: Option<usize>, shown: &[bool]) {
        if !self.can_reference() {
            return;
        }
        for quantity in ["magnitude", "phase"] {
            let reference = trace.and_then(|trace| {
                self.channels
                    .iter()
                    .find(|channel| {
                        channel.trace == trace
                            && channel.quantity.name == quantity
                    })
                    .map(|channel| {
                        (channel.source_x.clone(), channel.source_y.clone())
                    })
            });
            for channel in self
                .channels
                .iter_mut()
                .filter(|channel| channel.quantity.name == quantity)
            {
                let y = match &reference {
                    Some((x, y)) => {
                        let reference = kitest_measure::Curve::new(x, y);
                        channel
                            .source_x
                            .iter()
                            .zip(&channel.source_y)
                            .map(|(&at, value)| {
                                value - reference.at(at).unwrap_or(f64::NAN)
                            })
                            .collect()
                    }
                    None => channel.source_y.clone(),
                };
                channel.display(y);
            }
        }
        self.reference_trace = trace;
        for pane in &mut self.panes {
            pane.fit_expectations(&self.channels, shown, &self.expectations);
        }
    }

    /// A group-delay view of every phase response, or `None` for a non-Bode view.
    pub fn group_delay(&self, _shown: &[bool]) -> Option<Self> {
        if self.kind != "AC sweep" {
            return None;
        }
        let delay = Quantity {
            name: "group delay",
            unit: Unit::Si("s"),
            log: false,
            threshold: None,
            measurements: super::measure::GROUP_DELAY,
        };
        let mut channels = Vec::new();
        for phase in self
            .channels
            .iter()
            .filter(|channel| channel.quantity.name == "phase")
        {
            let frequency: Vec<f64> =
                phase.x.iter().map(|x| 10f64.powf(*x)).collect();
            let values = kitest_measure::group_delay(&frequency, &phase.y);
            channels.push(Channel::new(
                &phase.name,
                phase.trace,
                delay,
                phase.x.clone(),
                values,
            ));
        }
        if channels.is_empty() {
            return None;
        }
        let all = (0..channels.len()).collect();
        let mut view = Self::new(
            "group delay",
            self.link.quantity,
            channels,
            vec![all],
            &[],
        );
        view.reference_basis = self
            .reference_trace
            .and_then(|trace| {
                self.channels.iter().find(|channel| channel.trace == trace)
            })
            .map(|channel| channel.name.clone());
        Some(view)
    }

    /// The gain and phase margins of each shown response, except the one the
    /// others are divided by; none while margins are hidden.
    fn margins(&self, shown: &[bool]) -> Vec<Margin> {
        let mut margins = Vec::new();
        if self.show_margins != Some(true) {
            return margins;
        }
        for (trace, &shown) in shown.iter().enumerate() {
            if !shown || Some(trace) == self.reference_trace {
                continue;
            }
            let response = |quantity: &str| {
                self.channels.iter().find(|channel| {
                    channel.trace == trace && channel.quantity.name == quantity
                })
            };
            let (Some(magnitude), Some(phase)) =
                (response("magnitude"), response("phase"))
            else {
                continue;
            };
            let at = |x: f64| {
                self.link.quantity.reading(x, self.link.x.grid_spacing())
            };
            if let Some((x, margin)) =
                kitest_measure::gain_margin(magnitude.curve(), phase.curve())
            {
                margins.push(Margin {
                    marker: (trace, x, "GM".to_owned()),
                    reading: format!(
                        "{} gain margin {margin:.2} dB at {}",
                        magnitude.name,
                        at(x)
                    ),
                });
            }
            if let Some((x, margin)) =
                kitest_measure::phase_margin(magnitude.curve(), phase.curve())
            {
                margins.push(Margin {
                    marker: (trace, x, "PM".to_owned()),
                    reading: format!(
                        "{} phase margin {margin:.2} deg at {}",
                        magnitude.name,
                        at(x)
                    ),
                });
            }
        }
        margins
    }

    /// The readings of the shown responses' margins, one per line.
    fn annotations(&self, shown: &[bool]) -> Vec<String> {
        self.margins(shown)
            .into_iter()
            .map(|margin| margin.reading)
            .collect()
    }

    /// Draws the cursor line and the panes, and returns the commands their
    /// interactions ask for.
    ///
    /// `shown` holds one flag per trace, and `colors` a color for each shown
    /// one.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        shown: &[bool],
        colors: &Colors,
    ) -> Vec<Command> {
        let mut commands = Vec::new();
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            commands.push(Command::Cursors { a: None, b: None });
        }
        if let Some(line) = self.cursor_line() {
            ui.label(line);
        } else {
            ui.weak("Press A or B over a plot to place a cursor; right-click a plot for panes and measurements.");
        }
        for annotation in self.annotations(shown) {
            ui.weak(annotation);
        }
        self.link.markers = self.markers(shown);

        let quantities: Vec<Quantity> =
            self.panes.iter().map(|pane| pane.quantity).collect();
        let shared = Shared {
            channels: &self.channels,
            reference: &self.reference,
            shown,
            panes: &quantities,
            expectations: &self.expectations,
            horizontal_markers: &self.horizontal_markers,
            show_harmonics: self.show_harmonics,
            show_margins: self.show_margins,
            colors,
        };
        let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
        let strips: f32 = self
            .panes
            .iter()
            .map(|pane| {
                (pane.strip_rows(&self.link, &shared) as f32 + 1.0) * row
            })
            .sum();
        let gaps =
            ui.spacing().item_spacing.y * (self.panes.len() as f32 + 1.0);
        let height = ((ui.available_height() - strips - gaps)
            / self.panes.len().max(1) as f32)
            .max(60.0);

        let mut hover = None;
        let mut actions = Vec::new();
        for (index, pane) in self.panes.iter_mut().enumerate() {
            let (hovered, pane_actions) =
                pane.show(ui, index, height, &self.link, &shared);
            hover = hover.or(hovered);
            actions.extend(pane_actions);
        }
        self.link.hover = hover;
        commands.extend(actions.into_iter().map(|action| self.command(action)));
        commands
    }

    /// The command for one pane's action, in each axis's own unit.
    fn command(&self, action: Action) -> Command {
        let x = self.link.quantity;
        let real = |at: f64| x.value(at);
        match action {
            Action::Fit => Command::Fit,
            Action::Move { channel, to } => {
                let channel = &self.channels[channel];
                Command::Move {
                    trace: channel.name.clone(),
                    quantity: Some(channel.quantity.name.to_owned()),
                    to,
                }
            }
            Action::Measurements { pane, measurements } => {
                Command::Measurements { pane, measurements }
            }
            Action::Harmonics { shown } => Command::Harmonics { shown },
            Action::Margins { shown } => Command::Margins { shown },
            Action::Zoom { pane, x, y } => Command::Zoom {
                x: Some([real(x[0]), real(x[1])]),
                y: Some(y),
                pane,
            },
            Action::Cursors { a, b } => Command::Cursors {
                a: a.map(real),
                b: b.map(real),
            },
        }
    }

    /// Moves channel `channel` into pane `to`, or into a new pane for `None`,
    /// and drops any pane left empty.
    fn relocate(&mut self, channel: usize, to: Option<usize>, shown: &[bool]) {
        for pane in &mut self.panes {
            pane.channels.retain(|&other| other != channel);
        }
        match to.and_then(|to| self.panes.get_mut(to)) {
            Some(pane) => pane.channels.push(channel),
            None => {
                self.panes
                    .push(Pane::new(vec![channel], &self.channels, shown))
            }
        }
        self.panes.retain(|pane| !pane.channels.is_empty());
    }

    /// The markers of the shown channels: margins, harmonics, and -3 dB points.
    fn markers(&self, shown: &[bool]) -> Vec<(usize, f64, String)> {
        let over = self.link.over();
        let mut markers = self.fixed_markers.clone();
        markers.extend(
            self.margins(shown).into_iter().map(|margin| margin.marker),
        );
        if self.show_harmonics == Some(true) {
            markers.extend(self.harmonic_markers.iter().cloned());
        }
        for pane in self
            .panes
            .iter()
            .filter(|pane| pane.measurements.contains(&Measurement::HalfPower))
        {
            for channel in pane.shown_channels(&self.channels, shown) {
                if let Some(Value::Positions(points)) =
                    Measurement::HalfPower.of(channel.curve(), over.clone())
                {
                    markers.extend(points.into_iter().map(|x| {
                        let label = self
                            .link
                            .quantity
                            .reading(x, self.link.x.grid_spacing());
                        (channel.trace, x, label)
                    }));
                }
            }
        }
        markers
    }

    /// The cursors' positions and the span between them, if one is placed.
    fn cursor_line(&self) -> Option<String> {
        let x = self.link.quantity;
        let spacing = self.link.x.grid_spacing();
        let mut line = String::new();
        for (name, at) in [("A", self.link.a), ("B", self.link.b)] {
            if let Some(at) = at {
                let _ = write!(line, "{name} {}    ", x.reading(at, spacing));
            }
        }
        if let (Some(a), Some(b)) = (self.link.a, self.link.b) {
            if x.log {
                let ratio = x.value(b) / x.value(a);
                let _ = write!(
                    line,
                    "B / A {}",
                    Unit::Plain("").format(ratio, ratio.abs() / 1000.0, ratio)
                );
            } else {
                let span = b - a;
                let _ = write!(
                    line,
                    "B - A {}",
                    x.unit.format(span, span.abs() / 1000.0, span)
                );
                if span != 0.0 {
                    let rate = 1.0 / span.abs();
                    let _ = write!(
                        line,
                        ",  1/|B - A| {}",
                        Unit::Si("Hz").format(rate, rate / 1000.0, rate)
                    );
                }
            }
        }
        (!line.is_empty()).then(|| line.trim_end().to_owned())
    }

    /// A one-line summary of the capture and of the x grid spacing.
    pub fn status(&self) -> String {
        let x = self.link.quantity;
        let samples =
            self.channels.first().map_or(&[][..], |channel| &channel.x);
        let mut status = format!("{}, {} points", self.kind, samples.len());
        if let (Some(&first), Some(&last)) = (samples.first(), samples.last()) {
            let (first, last) = (x.value(first), x.value(last));
            let magnitude = first.abs().max(last.abs());
            let end = |value: f64| {
                if x.log {
                    x.unit.format(value, value, value)
                } else {
                    x.unit.format(value, (last - first) / 10.0, magnitude)
                }
            };
            let _ = write!(status, ", {} to {}", end(first), end(last));
        }
        if !x.log {
            let spacing = self.link.x.grid_spacing();
            let _ = write!(
                status,
                "; {}/div",
                x.unit.format(spacing, spacing, spacing)
            );
        }
        status
    }

    /// The shown channels as comma-separated values over the measurement
    /// window, one row per x sample.
    pub fn csv(&self, shown: &[bool]) -> String {
        let x = self.link.quantity;
        let columns: Vec<&Channel> = self
            .panes
            .iter()
            .flat_map(|pane| pane.shown_channels(&self.channels, shown))
            .collect();
        let mut csv = csv_field(&format!("{} ({})", x.name, x.unit.symbol()));
        for channel in &columns {
            csv.push(',');
            csv.push_str(&csv_field(&format!(
                "{} {} ({})",
                channel.name,
                channel.quantity.name,
                channel.quantity.unit.symbol()
            )));
        }
        csv.push('\n');
        let over = self.link.over();
        let mut samples: Vec<f64> = columns
            .iter()
            .flat_map(|channel| channel.x.iter().copied())
            .filter(|at| over.contains(at))
            .collect();
        samples.sort_by(f64::total_cmp);
        samples.dedup();
        for at in samples {
            let _ = write!(csv, "{}", x.value(at));
            for channel in &columns {
                csv.push(',');
                if let Some(value) = channel.curve().at(at) {
                    let _ = write!(csv, "{value}");
                }
            }
            csv.push('\n');
        }
        csv
    }
}

fn csv_field(field: &str) -> String {
    if field.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", field.replace('"', "\"\""))
    } else {
        field.to_owned()
    }
}

/// What a view shows, in real units, for a client of the command protocol.
#[derive(Debug, Serialize)]
pub struct State {
    /// The kind of view, such as `transient`, `AC sweep`, or `spectrum`.
    pub kind: &'static str,
    pub x: Axis,
    pub panes: Vec<PaneState>,
    /// The cursors on the x axis, in its unit.
    pub cursors: [Option<f64>; 2],
    pub trigger: Option<String>,
    /// The trace the responses are divided by, by name.
    pub reference: Option<String>,
    /// Margins and similar readings the view prints.
    pub annotations: Vec<String>,
    pub expectations: Vec<kitest_scope::Expectation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harmonics: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub margins: Option<bool>,
}

/// One axis: what it measures and the window it shows, in its unit.
#[derive(Debug, Serialize)]
pub struct Axis {
    pub quantity: &'static str,
    pub unit: &'static str,
    pub log: bool,
    pub range: [f64; 2],
}

/// One pane: its y axis, the channels in it, and what it measures.
#[derive(Debug, Serialize)]
pub struct PaneState {
    pub y: Axis,
    pub channels: Vec<String>,
    pub measurements: Vec<Measurement>,
}

/// One measurement's result, or `null` when the window does not define it.
#[derive(Debug, Serialize)]
pub struct Reading {
    pub value: ReadingValue,
    pub unit: &'static str,
}

/// A reading's number, or its places for a measurement that finds several.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ReadingValue {
    One(f64),
    Many(Vec<f64>),
}

impl View {
    /// What the view shows, in real units.
    ///
    /// `shown` holds one flag per trace.
    pub fn state(&self, shown: &[bool]) -> State {
        let x = self.link.quantity;
        let real = |at: Option<f64>| at.map(|at| x.value(at));
        State {
            kind: self.kind,
            x: Axis {
                quantity: x.name,
                unit: x.unit.symbol(),
                log: x.log,
                range: self.real_range(self.link.x.range()),
            },
            panes: self
                .panes
                .iter()
                .map(|pane| PaneState {
                    y: Axis {
                        quantity: pane.quantity.name,
                        unit: pane.quantity.unit.symbol(),
                        log: false,
                        range: [*pane.y.range().start(), *pane.y.range().end()],
                    },
                    channels: pane
                        .shown_channels(&self.channels, shown)
                        .map(|channel| channel.name.clone())
                        .collect(),
                    measurements: pane.measurements.clone(),
                })
                .collect(),
            cursors: [real(self.link.a), real(self.link.b)],
            trigger: self.trigger_line(),
            reference: self.reference_trace.and_then(|trace| {
                self.channels
                    .iter()
                    .find(|channel| channel.trace == trace)
                    .map(|channel| channel.name.clone())
            }),
            annotations: self.annotations(shown),
            expectations: self.expectations.clone(),
            harmonics: self.show_harmonics,
            margins: self.show_margins,
        }
    }

    /// Shows `range` on the x axis, in its unit.
    ///
    /// # Errors
    ///
    /// When an end lies off a log axis or the ends are equal.
    pub fn zoom_x(&mut self, range: [f64; 2]) -> Result<(), String> {
        let [a, b] = [self.plot(range[0])?, self.plot(range[1])?];
        if a == b {
            return Err("an x range needs two different ends".to_owned());
        }
        self.link.x.zoom_to(a, b);
        Ok(())
    }

    /// Shows `range` on pane `pane`'s y axis, in its unit.
    ///
    /// # Errors
    ///
    /// When the view has no such pane or the ends are equal.
    pub fn zoom_y(
        &mut self,
        pane: usize,
        range: [f64; 2],
    ) -> Result<(), String> {
        let count = self.panes.len();
        let pane = self.panes.get_mut(pane).ok_or_else(|| {
            format!("there is no pane {pane}; the view has {count}")
        })?;
        if range[0] == range[1] {
            return Err("a y range needs two different ends".to_owned());
        }
        pane.y.zoom_to(range[0], range[1]);
        Ok(())
    }

    /// Fits the x axis and every pane to the shown traces.
    pub fn fit(&mut self, shown: &[bool]) {
        self.link.x = fit_x(&self.channels, shown);
        for pane in &mut self.panes {
            pane.fit_expectations(&self.channels, shown, &self.expectations);
        }
    }

    /// Places cursors A and B in the x axis's unit, removing any that is `None`.
    ///
    /// # Errors
    ///
    /// When a position lies off a log axis.
    pub fn set_cursors(
        &mut self,
        a: Option<f64>,
        b: Option<f64>,
    ) -> Result<(), String> {
        let a = a.map(|a| self.plot(a)).transpose()?;
        let b = b.map(|b| self.plot(b)).transpose()?;
        (self.link.a, self.link.b) = (a, b);
        Ok(())
    }

    /// Each of `measurements` of the channel of `trace`, over `over` in the x
    /// axis's unit, or else between the cursors or across the visible window.
    ///
    /// `quantity` picks among channels of one trace, such as `phase`; the
    /// trace's first channel is measured without it.
    ///
    /// # Errors
    ///
    /// When no channel matches, or a measurement does not apply to its quantity.
    pub fn measure(
        &self,
        trace: &str,
        quantity: Option<&str>,
        measurements: &[Measurement],
        over: Option<[f64; 2]>,
    ) -> Result<BTreeMap<Measurement, Option<Reading>>, String> {
        let channel = self.channel(trace, quantity)?;
        let over = match over {
            Some([a, b]) => {
                let (a, b) = (self.plot(a)?, self.plot(b)?);
                a.min(b)..=a.max(b)
            }
            None => self.link.over(),
        };
        let x = self.link.quantity;
        let mut readings = BTreeMap::new();
        for &measurement in measurements {
            if !channel.quantity.measurements.contains(&measurement) {
                return Err(format!(
                    "{} cannot be measured for {}; it takes {}",
                    measurement.label(),
                    channel.quantity.name,
                    names(channel.quantity.measurements)
                ));
            }
            let reading =
                measurement.of(channel.curve(), over.clone()).map(|value| {
                    match value {
                        Value::Level(level) => Reading {
                            value: ReadingValue::One(level),
                            unit: channel.quantity.unit.symbol(),
                        },
                        Value::Duration(duration) => Reading {
                            value: ReadingValue::One(duration),
                            unit: x.unit.symbol(),
                        },
                        Value::Rate(rate) => Reading {
                            value: ReadingValue::One(rate),
                            unit: "Hz",
                        },
                        Value::Positions(positions) => Reading {
                            value: ReadingValue::Many(
                                positions
                                    .into_iter()
                                    .map(|at| x.value(at))
                                    .collect(),
                            ),
                            unit: x.unit.symbol(),
                        },
                    }
                });
            readings.insert(measurement, reading);
        }
        Ok(readings)
    }

    /// Shows or hides harmonic guides in the spectrum.
    ///
    /// # Errors
    ///
    /// When this is not a spectrum view.
    pub fn set_harmonics(&mut self, shown: bool) -> Result<(), String> {
        let setting = self.show_harmonics.as_mut().ok_or_else(|| {
            "harmonic guides require a spectrum view".to_owned()
        })?;
        *setting = shown;
        Ok(())
    }

    /// Shows or hides the shown responses' gain and phase margins.
    ///
    /// # Errors
    ///
    /// When this is not a Bode view.
    pub fn set_margins(&mut self, shown: bool) -> Result<(), String> {
        let setting = self
            .show_margins
            .as_mut()
            .ok_or_else(|| "margins require a Bode view".to_owned())?;
        *setting = shown;
        Ok(())
    }

    /// Sets what pane `pane` measures and shows in its strip.
    ///
    /// # Errors
    ///
    /// When the view has no such pane, or a measurement does not apply to it.
    pub fn set_measurements(
        &mut self,
        pane: usize,
        measurements: Vec<Measurement>,
    ) -> Result<(), String> {
        let count = self.panes.len();
        let pane = self.panes.get_mut(pane).ok_or_else(|| {
            format!("there is no pane {pane}; the view has {count}")
        })?;
        if let Some(other) = measurements.iter().find(|measurement| {
            !pane.quantity.measurements.contains(measurement)
        }) {
            return Err(format!(
                "a {} pane cannot measure {}; it takes {}",
                pane.quantity.name,
                other.label(),
                names(pane.quantity.measurements)
            ));
        }
        pane.measurements = measurements;
        Ok(())
    }

    /// Moves the channel of `trace` into pane `to`, or into a new pane for `None`.
    ///
    /// # Errors
    ///
    /// When no channel matches, the pane does not exist, or it holds another quantity.
    pub fn move_channel(
        &mut self,
        trace: &str,
        quantity: Option<&str>,
        to: Option<usize>,
        shown: &[bool],
    ) -> Result<(), String> {
        let channel = self.channel(trace, quantity)?;
        let index = self
            .channels
            .iter()
            .position(|other| std::ptr::eq(other, channel))
            .expect("the channel is the view's own");
        if let Some(to) = to {
            let pane = self.panes.get(to).ok_or_else(|| {
                format!(
                    "there is no pane {to}; the view has {}",
                    self.panes.len()
                )
            })?;
            if pane.quantity != channel.quantity {
                return Err(format!(
                    "pane {to} holds {}, not {}",
                    pane.quantity.name, channel.quantity.name
                ));
            }
        }
        self.relocate(index, to, shown);
        Ok(())
    }

    /// The channel of `trace`, the one of `quantity` when given.
    fn channel(
        &self,
        trace: &str,
        quantity: Option<&str>,
    ) -> Result<&Channel, String> {
        self.channels
            .iter()
            .find(|channel| {
                channel.name == trace
                    && quantity.is_none_or(|quantity| {
                        channel.quantity.name == quantity
                    })
            })
            .ok_or_else(|| {
                let mut known: Vec<String> = self
                    .channels
                    .iter()
                    .map(|channel| {
                        format!("{} ({})", channel.name, channel.quantity.name)
                    })
                    .collect();
                known.dedup();
                format!(
                    "no trace {trace} here; the view has {}",
                    known.join(", ")
                )
            })
    }

    /// `value`, in the x axis's unit, in plot coordinates.
    fn plot(&self, value: f64) -> Result<f64, String> {
        if !value.is_finite() {
            return Err(format!("{value} is not a finite position"));
        }
        if self.link.quantity.log {
            if value <= 0.0 {
                return Err(format!(
                    "{value} lies off the log {} axis",
                    self.link.quantity.name
                ));
            }
            Ok(value.log10())
        } else {
            Ok(value)
        }
    }

    /// `range`, in plot coordinates, in the x axis's unit.
    fn real_range(&self, range: RangeInclusive<f64>) -> [f64; 2] {
        let x = self.link.quantity;
        [x.value(*range.start()), x.value(*range.end())]
    }
}

/// The protocol names of `measurements`, comma separated.
fn names(measurements: &[Measurement]) -> String {
    measurements
        .iter()
        .map(|measurement| {
            serde_json::to_value(measurement)
                .ok()
                .and_then(|name| name.as_str().map(str::to_owned))
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The x window holding every shown channel, or every channel if none is shown.
fn fit_x(channels: &[Channel], shown: &[bool]) -> Window {
    let any_shown = channels
        .iter()
        .any(|channel| shown.get(channel.trace).copied().unwrap_or(false));
    let ends = channels
        .iter()
        .filter(|channel| {
            !any_shown || shown.get(channel.trace).copied().unwrap_or(false)
        })
        .flat_map(|channel| {
            channel
                .x
                .first()
                .into_iter()
                .chain(channel.x.last())
                .copied()
        });
    Window::fit_values(ends, 0.0, X_GRID_LINES)
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    use super::super::measure::WAVEFORM;
    use super::super::{Channel, Quantity, Unit};
    use super::{Action, View};
    use crate::control::Command;

    const TIME: Quantity = Quantity {
        name: "time",
        unit: Unit::Si("s"),
        log: false,
        threshold: None,
        measurements: &[],
    };
    const VOLTAGE: Quantity = Quantity {
        name: "voltage",
        unit: Unit::Si("V"),
        log: false,
        threshold: None,
        measurements: WAVEFORM,
    };

    fn view() -> View {
        let x = vec![0.0, 1.0, 2.0, 3.0];
        let channels = (0..3)
            .map(|trace| {
                Channel::new(
                    &format!("v{trace}"),
                    trace,
                    VOLTAGE,
                    x.clone(),
                    vec![trace as f64; 4],
                )
            })
            .collect();
        View::new("transient", TIME, channels, vec![vec![0, 1, 2]], &[])
    }

    #[test]
    fn moving_a_channel_to_a_new_pane_and_back_leaves_no_empty_pane() {
        let mut view = view();
        let shown = [true; 3];
        view.move_channel("v1", None, None, &shown).unwrap();
        assert_eq!(view.panes.len(), 2);
        assert_eq!(view.panes[0].channels, [0, 2]);
        assert_eq!(view.panes[1].channels, [1]);
        view.move_channel("v1", None, Some(0), &shown).unwrap();
        assert_eq!(view.panes.len(), 1);
        assert_eq!(view.panes[0].channels, [0, 2, 1]);
    }

    #[test]
    fn a_pane_action_becomes_a_command_in_real_units() {
        let view = view();
        assert_eq!(
            view.command(Action::Move {
                channel: 2,
                to: Some(0)
            }),
            Command::Move {
                trace: "v2".into(),
                quantity: Some("voltage".into()),
                to: Some(0),
            }
        );
        assert_eq!(
            view.command(Action::Zoom {
                pane: 0,
                x: [0.5, 1.5],
                y: [-1.0, 1.0]
            }),
            Command::Zoom {
                x: Some([0.5, 1.5]),
                y: Some([-1.0, 1.0]),
                pane: 0
            }
        );
    }

    #[test]
    fn measurements_cover_the_span_between_the_cursors() {
        let mut view = view();
        view.link.a = Some(2.5);
        view.link.b = Some(0.5);
        assert_eq!(view.link.over(), 0.5..=2.5);
        view.link.b = None;
        assert_eq!(view.link.over(), view.link.x.range());
    }

    #[test]
    fn csv_holds_the_shown_channels_inside_the_window() {
        let mut view = view();
        view.link.a = Some(0.5);
        view.link.b = Some(2.0);
        let csv = view.csv(&[true, false, true]);
        assert_eq!(
            csv,
            "time (s),v0 voltage (V),v2 voltage (V)\n1,0,2\n2,0,2\n"
        );
    }

    #[test]
    fn trigger_aligns_the_selected_crossing_to_zero() {
        let channel = Channel::new(
            "clk",
            0,
            VOLTAGE,
            vec![0.0, 1.0, 2.0, 3.0],
            vec![0.0, 1.0, 0.0, 1.0],
        );
        let mut view =
            View::new("transient", TIME, vec![channel], vec![vec![0]], &[]);
        view.link.a = Some(0.5);
        view.set_trigger(0, true, &[true]);
        assert_eq!(view.channels[0].x, [-0.5, 0.5, 1.5, 2.5]);
        assert_eq!(view.link.a, Some(0.0));
        assert!(view.trigger_line().unwrap().contains("clk rising"));
        view.clear_trigger(&[true]);
        assert_eq!(view.channels[0].x, [0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn regression_replacement_assigns_new_channels() {
        let mut old = view();
        old.channels.pop();
        old.panes[0].channels.pop();
        old.replace(view(), &[true; 3], false);
        assert_eq!(old.panes[0].channels, [0, 1, 2]);
    }

    #[test]
    fn regression_csv_quotes_headers_and_unions_grids() {
        let mut view = view();
        view.channels[0].name = "out [a,b]".into();
        view.channels[1].shift_x(-0.5);
        view.fit(&[true, true, false]);
        let csv = view.csv(&[true, true, false]);
        assert!(csv.starts_with(
            "time (s),\"out [a,b] voltage (V)\",v1 voltage (V)\n"
        ));
        assert!(csv.contains("0,0,\n"));
        assert!(csv.contains("0.5,0,1\n"));
        assert!(csv.contains("3.5,,1\n"));
        assert_eq!(super::csv_field("a\"b\nc\r"), "\"a\"\"b\nc\r\"");
    }

    #[test]
    fn regression_reference_reload_and_delay_metrics() {
        let traces = vec![
            kitest_scope::AcTrace {
                name: "in".into(),
                re: vec![2.0; 3],
                im: vec![0.0; 3],
            },
            kitest_scope::AcTrace {
                name: "out".into(),
                re: vec![4.0; 3],
                im: vec![0.0; 3],
            },
        ];
        let make =
            || super::super::bode::view(&[10.0, 100.0, 1000.0], &traces, &[]);
        let mut view = make();
        view.set_reference(Some(0), &[true; 2]);
        let reversed: Vec<_> = traces.iter().rev().cloned().collect();
        let next =
            super::super::bode::view(&[10.0, 100.0, 1000.0], &reversed, &[]);
        view.replace(next, &[true; 2], false);
        assert_eq!(view.reference_trace(), Some(1));
        let out = view
            .channels
            .iter()
            .find(|c| c.name == "out" && c.quantity.name == "magnitude")
            .unwrap();
        assert!((out.y[0] - 20.0 * 2f64.log10()).abs() < 1e-10);
        let old = view
            .reference
            .iter()
            .find(|c| c.name == "out" && c.quantity.name == "magnitude")
            .unwrap();
        assert_eq!(out.y, old.y);
        let delay = view.group_delay(&[true; 2]).unwrap();
        for metric in [
            super::Measurement::Frequency,
            super::Measurement::RiseTime,
            super::Measurement::FallTime,
        ] {
            assert!(delay.measure("out", None, &[metric], None).is_err());
        }
    }

    #[test]
    fn regression_trigger_uses_run_identity_and_restores_regions() {
        let make = |time: Vec<f64>, region| {
            View::new(
                "transient",
                TIME,
                vec![Channel::new(
                    "clk",
                    0,
                    VOLTAGE,
                    time,
                    vec![0.0, 1.0, 0.0],
                )],
                vec![vec![0]],
                &[kitest_scope::Expectation {
                    trace: "clk".into(),
                    passed: true,
                    message: String::new(),
                    region,
                }],
            )
        };
        let mut first = make(
            vec![0.0, 1.0, 2.0],
            kitest_scope::Region::Band {
                start: 0.0,
                end: 1.0,
                low: 0.0,
                high: 1.0,
            },
        );
        let mut second = make(
            vec![0.0, 2.0, 4.0],
            kitest_scope::Region::Swing {
                start: 0.0,
                end: 2.0,
                centre: 0.5,
                minimum: 1.0,
            },
        );
        first.name_run(0, 0, " [a]");
        second.name_run(1, 1, " [b]");
        first.append(second);
        first.set_trigger_level(1, 0.5, true, &[true; 2]);
        assert_eq!(first.channels[0].x, [-0.5, 0.5, 1.5]);
        assert_eq!(first.channels[1].x, [-1.0, 1.0, 3.0]);
        assert!(matches!(
            first.expectations[0].region,
            kitest_scope::Region::Band { start: -0.5, .. }
        ));
        assert!(matches!(
            first.expectations[1].region,
            kitest_scope::Region::Swing { start: -1.0, .. }
        ));
        let aligned = first.expectations.clone();
        first.apply_trigger(false);
        assert_eq!(first.expectations, aligned);
        assert_eq!(first.channels[1].x, [-1.0, 1.0, 3.0]);
        first.clear_trigger(&[true; 2]);
        assert_eq!(first.channels[1].x, [0.0, 2.0, 4.0]);
        assert_eq!(first.expectations, first.source_expectations);
    }

    #[test]
    fn regression_delay_rejects_waveform_metrics() {
        let traces = [kitest_scope::AcTrace {
            name: "out".into(),
            re: vec![1.0; 3],
            im: vec![0.0; 3],
        }];
        let view =
            super::super::bode::view(&[10.0, 100.0, 1000.0], &traces, &[]);
        let delay = view.group_delay(&[true]).unwrap();
        for metric in [
            super::Measurement::Frequency,
            super::Measurement::RiseTime,
            super::Measurement::FallTime,
        ] {
            assert!(delay.measure("out", None, &[metric], None).is_err());
            assert!(
                delay.channels[0]
                    .quantity
                    .measurements
                    .contains(&super::Measurement::Min)
            );
        }
    }

    #[test]
    fn spectrum_harmonics_are_opt_in_and_survive_navigation_and_rebuilds() {
        const SAMPLES: usize = 1024;
        const TONE_HERTZ: f64 = 8.0;
        let time: Vec<f64> = (0..=SAMPLES)
            .map(|sample| sample as f64 / SAMPLES as f64)
            .collect();
        let values = time
            .iter()
            .map(|at| (std::f64::consts::TAU * TONE_HERTZ * at).sin())
            .collect();
        let mut primary = View::new(
            "transient",
            TIME,
            vec![Channel::new("tone", 0, VOLTAGE, time, values)],
            vec![vec![0]],
            &[],
        );
        assert_eq!(primary.show_harmonics, None);
        assert!(primary.set_harmonics(true).is_err());
        assert!(
            serde_json::to_value(primary.state(&[true]))
                .unwrap()
                .get("harmonics")
                .is_none()
        );
        let mut spectrum = primary.spectrum(&[true]).unwrap();
        assert_eq!(spectrum.show_harmonics, Some(false));
        let fundamental = spectrum.markers(&[true]);
        assert_eq!(fundamental.len(), 1);
        assert_eq!(spectrum.harmonic_markers.len(), 7);
        let noise_floor = spectrum.horizontal_markers.clone();
        assert_eq!(
            spectrum.command(Action::Harmonics { shown: true }),
            Command::Harmonics { shown: true }
        );
        spectrum.set_harmonics(true).unwrap();
        assert_eq!(spectrum.state(&[true]).harmonics, Some(true));
        let markers = spectrum.markers(&[true]);
        assert_eq!(markers.len(), 8);
        assert_eq!(markers[0], fundamental[0]);
        for (harmonic, marker) in (2..=8).zip(&markers[1..]) {
            assert_eq!(marker.2, format!("{harmonic}f"));
        }
        spectrum.zoom_x([1.0, 100.0]).unwrap();
        spectrum.set_cursors(Some(10.0), Some(20.0)).unwrap();
        spectrum.fit(&[true]);
        assert_eq!(spectrum.show_harmonics, Some(true));
        for refit in [false, true] {
            spectrum.replace(
                primary.spectrum(&[true]).unwrap(),
                &[true],
                refit,
            );
            assert_eq!(spectrum.show_harmonics, Some(true));
            assert_eq!(spectrum.markers(&[true]), markers);
        }
        spectrum.set_harmonics(false).unwrap();
        assert_eq!(spectrum.markers(&[true]), fundamental);
        assert_eq!(spectrum.horizontal_markers, noise_floor);
        spectrum.replace(primary.spectrum(&[true]).unwrap(), &[true], false);
        assert_eq!(spectrum.show_harmonics, Some(false));
        assert_eq!(spectrum.markers(&[true]), fundamental);
    }

    #[test]
    fn regression_spectrum_keeps_valid_run_when_hidden_run_has_no_window() {
        let channels = vec![
            Channel::new("short", 0, VOLTAGE, vec![0.0, 1.0], vec![0.0, 1.0]),
            Channel::new(
                "long",
                1,
                VOLTAGE,
                vec![0.0, 1.0, 2.0, 3.0],
                vec![0.0, 1.0, 0.0, 1.0],
            ),
        ];
        let mut primary =
            View::new("transient", TIME, channels, vec![vec![0, 1]], &[]);
        primary.zoom_x([2.0, 3.0]).unwrap();
        let mut spectrum = primary
            .spectrum(&[false, true])
            .expect("shown run has valid samples");
        assert_eq!(spectrum.channels.len(), 1);
        assert_eq!(spectrum.channels[0].trace, 1);
        spectrum.set_cursors(Some(10.0), Some(20.0)).unwrap();
        spectrum.zoom_x([1.0, 100.0]).unwrap();
        let before = spectrum.state(&[false, true]);
        primary.zoom_x([0.0, 3.0]).unwrap();
        spectrum.replace(
            primary.spectrum(&[false, true]).unwrap(),
            &[false, true],
            false,
        );
        assert_eq!(spectrum.channels.len(), 2);
        assert_eq!(spectrum.state(&[false, true]).cursors, before.cursors);
        assert_eq!(spectrum.state(&[false, true]).x.range, before.x.range);
        assert!(
            spectrum.state(&[true, true]).panes[0]
                .channels
                .contains(&"short".to_owned())
        );
    }

    #[test]
    fn regression_delay_discards_fades_when_reference_basis_changes() {
        let traces = vec![
            kitest_scope::AcTrace {
                name: "in".into(),
                re: vec![1.0; 3],
                im: vec![0.0, 0.5, 1.0],
            },
            kitest_scope::AcTrace {
                name: "out".into(),
                re: vec![1.0; 3],
                im: vec![0.0, 1.0, 2.0],
            },
        ];
        let mut primary =
            super::super::bode::view(&[10.0, 100.0, 1000.0], &traces, &[]);
        primary.set_reference(Some(0), &[true; 2]);
        let mut delay = primary.group_delay(&[true; 2]).unwrap();
        delay.set_cursors(Some(20.0), Some(200.0)).unwrap();
        delay.zoom_x([10.0, 500.0]).unwrap();
        delay
            .set_measurements(0, vec![super::Measurement::Max])
            .unwrap();
        let before = delay.state(&[true; 2]);
        primary.set_reference(None, &[true; 2]);
        delay.replace(
            primary.group_delay(&[true; 2]).unwrap(),
            &[true; 2],
            false,
        );
        assert!(
            delay.reference.is_empty(),
            "reference-relative and absolute delays cannot overlay"
        );
        assert_eq!(delay.state(&[true; 2]).cursors, before.cursors);
        assert_eq!(delay.state(&[true; 2]).x.range, before.x.range);
        assert_eq!(
            delay.state(&[true; 2]).panes[0].measurements,
            before.panes[0].measurements
        );
        primary.set_reference(Some(0), &[true; 2]);
        delay.replace(
            primary.group_delay(&[true; 2]).unwrap(),
            &[true; 2],
            false,
        );
        assert!(delay.reference.is_empty());
        let next =
            super::super::bode::view(&[10.0, 100.0, 1000.0], &traces[1..], &[]);
        primary.replace(next, &[true], false);
        delay.replace(primary.group_delay(&[true]).unwrap(), &[true], false);
        assert!(
            delay.reference.is_empty(),
            "removed reference restores absolute basis"
        );
    }

    #[test]
    fn bode_margins_are_opt_in_and_follow_the_shown_traces() {
        // Two poles at 100 Hz and 10 kHz after a gain of 1000, and a copy.
        let frequency: Vec<f64> = (0..=120)
            .map(|i| 10f64.powf(1.0 + i as f64 / 20.0))
            .collect();
        let (mut re, mut im) = (Vec::new(), Vec::new());
        for f in &frequency {
            let (a, b) = (f / 100.0, f / 10_000.0);
            let (real, imaginary) = (1.0 - a * b, a + b);
            let scale = 1000.0 / (real * real + imaginary * imaginary);
            re.push(real * scale);
            im.push(-imaginary * scale);
        }
        let traces = ["loop", "copy"].map(|name| kitest_scope::AcTrace {
            name: name.into(),
            re: re.clone(),
            im: im.clone(),
        });
        let mut view = super::super::bode::view(&frequency, &traces, &[]);
        assert!(view.state(&[true, true]).annotations.is_empty());
        assert!(view.markers(&[true, true]).is_empty());

        view.set_margins(true).unwrap();
        assert_eq!(view.state(&[true, false]).margins, Some(true));
        let annotations = view.state(&[true, false]).annotations;
        assert_eq!(annotations.len(), 1, "{annotations:?}");
        assert!(
            annotations[0].starts_with("loop phase margin 18."),
            "{annotations:?}"
        );
        assert_eq!(view.markers(&[true, false]).len(), 1);
        assert_eq!(view.state(&[true, true]).annotations.len(), 2);
        assert!(view.state(&[false, false]).annotations.is_empty());

        let next = super::super::bode::view(&frequency, &traces, &[]);
        view.replace(next, &[true, false], false);
        assert_eq!(view.state(&[true, false]).annotations.len(), 1);
        let mut delay = view.group_delay(&[true, false]).unwrap();
        assert!(delay.set_margins(true).is_err());
    }

    #[test]
    fn the_pointer_and_its_cursor_snap_to_a_crossing() {
        let x = vec![0.0, 1.0];
        let channels = [[0.0, 3.0], [2.0, 0.0]].iter().enumerate();
        let channels = channels
            .map(|(trace, y)| {
                Channel::new("line", trace, VOLTAGE, x.clone(), y.to_vec())
            })
            .collect();
        let mut view =
            View::new("transient", TIME, channels, vec![vec![0, 1]], &[]);
        let context = egui::Context::default();
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events,
                ..Default::default()
            };
            let mut commands = Vec::new();
            let mut output = context.run_ui(input, |ui| {
                commands =
                    view.show(ui, &[true, true], &super::Colors::default());
            });
            output.textures_delta.clear();
            (view.link.hover, commands)
        };
        let mut snapped = Vec::new();
        for y in (100..500).step_by(8) {
            for x in (300..450).step_by(8) {
                let at = egui::pos2(x as f32, y as f32);
                frame(vec![egui::Event::PointerMoved(at)]);
                if frame(vec![]).0 == Some(0.4) {
                    snapped.push(at);
                }
            }
        }
        assert!(snapped.len() > 1, "{snapped:?}");
        frame(vec![egui::Event::PointerMoved(snapped[0])]);
        let (_, commands) = frame(vec![egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(
            commands,
            [Command::Cursors {
                a: Some(0.4),
                b: None,
            }]
        );
    }
}
