//! What the scope shows, without a window: the open capture, its views, and
//! which traces are shown, changed only through [`Command`]s.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use kitest_scope::{Capture, ComplexPoint, Data, FileError, PoleZeroTrace};
use serde_json::{Value as Json, json};

use crate::control::{Command, Edge, Error, Format, ViewName};
use crate::plot;

/// The active instrument shown in the central panel: either time/frequency
/// curves or a 2D complex s-plane pole-zero plot.
pub enum Instrument {
    Curves(Box<plot::View>),
    PoleZero(plot::PzView),
}

impl Instrument {
    pub fn fit(&mut self, shown: &[bool]) {
        match self {
            Self::Curves(view) => view.fit(shown),
            Self::PoleZero(pz) => pz.fit(shown),
        }
    }

    pub fn status(&self) -> String {
        match self {
            Self::Curves(view) => view.status(),
            Self::PoleZero(pz) => pz.status(),
        }
    }

    pub fn state(&self, shown: &[bool]) -> Json {
        match self {
            Self::Curves(view) => json!(view.state(shown)),
            Self::PoleZero(pz) => pz.state(shown),
        }
    }

    pub fn csv(&self, shown: &[bool]) -> String {
        match self {
            Self::Curves(view) => view.csv(shown),
            Self::PoleZero(pz) => pz.csv(shown),
        }
    }

    pub fn show(
        &mut self,
        ui: &mut eframe::egui::Ui,
        shown: &[bool],
        colors: &plot::Colors,
    ) -> Vec<Command> {
        match self {
            Self::Curves(view) => view.show(ui, shown, colors),
            Self::PoleZero(pz) => {
                pz.show(ui, shown);
                Vec::new()
            }
        }
    }

    pub fn as_curves(&self) -> Option<&plot::View> {
        match self {
            Self::Curves(view) => Some(view),
            Self::PoleZero(_) => None,
        }
    }

    pub fn as_curves_mut(&mut self) -> Option<&mut plot::View> {
        match self {
            Self::Curves(view) => Some(view),
            Self::PoleZero(_) => None,
        }
    }
}

/// The open capture and how it is shown.
pub struct Model {
    path: PathBuf,
    capture_name: String,
    family: Vec<Capture>,
    names: Vec<String>,
    shown: Vec<bool>,
    colors: plot::Colors,
    view: Instrument,
    derived: Option<(ViewName, Instrument)>,
    modified: Option<SystemTime>,
}

impl Model {
    /// The capture at `path`, shown in the instrument its expectations suit.
    ///
    /// # Errors
    ///
    /// When the capture cannot be read.
    pub fn load(path: &Path) -> Result<Self, FileError> {
        let capture = Capture::load(path)?;
        Ok(Self::from_capture(path, capture))
    }

    /// Builds a model from an already-loaded `capture` at `path`.
    pub fn from_capture(path: &Path, capture: Capture) -> Self {
        let (names, mut view) = family_view(std::slice::from_ref(&capture));
        let shown = initial_shown(std::slice::from_ref(&capture), &names);
        view.fit(&shown);
        let mut colors = plot::Colors::default();
        colors.update(&shown);
        let mut model = Self {
            path: path.to_path_buf(),
            capture_name: capture.name.clone(),
            shown,
            colors,
            names,
            view,
            derived: None,
            modified: modified(path),
            family: vec![capture],
        };
        if initial_spectrum(&model.family[0]) {
            let _ = model.set_view(ViewName::Spectrum);
        }
        model
    }

    /// The open capture's file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The open capture's file name.
    pub fn file(&self) -> String {
        self.path.file_name().map_or_else(
            || self.path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    /// Short tab title for the open capture.
    pub fn tab_title(&self) -> String {
        if !self.capture_name.is_empty() {
            self.capture_name.clone()
        } else {
            self.file()
        }
    }

    /// The traces, by name, in capture order.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Which traces are shown, one flag per trace.
    pub fn shown(&self) -> &[bool] {
        &self.shown
    }

    /// The shown traces' colors.
    pub fn colors(&self) -> &plot::Colors {
        &self.colors
    }

    /// Draws the view on show and returns the commands its interactions ask
    /// for.
    pub fn show(&mut self, ui: &mut eframe::egui::Ui) -> Vec<Command> {
        let view = match &mut self.derived {
            Some((_, view)) => view,
            None => &mut self.view,
        };
        view.show(ui, &self.shown, &self.colors)
    }

    /// The shown traces, each with its index.
    pub fn shown_names(&self) -> impl Iterator<Item = (usize, &String)> {
        self.names
            .iter()
            .enumerate()
            .filter(|&(index, _)| self.shown[index])
    }

    /// The instrument on show.
    pub fn view_name(&self) -> ViewName {
        self.derived
            .as_ref()
            .map_or(ViewName::Primary, |(name, _)| *name)
    }

    /// The capture's own primary instrument.
    #[cfg(test)]
    pub fn primary(&self) -> &Instrument {
        &self.view
    }

    /// The capture's own curves view, if primary is curves (waveform or Bode).
    pub fn primary_curves(&self) -> Option<&plot::View> {
        self.view.as_curves()
    }

    /// The view on show, with the flags of the traces it shows.
    pub fn active_mut(&mut self) -> (&mut Instrument, &[bool]) {
        match &mut self.derived {
            Some((_, view)) => (view, &self.shown),
            None => (&mut self.view, &self.shown),
        }
    }

    /// The view on show.
    pub fn active(&self) -> &Instrument {
        self.derived.as_ref().map_or(&self.view, |(_, view)| view)
    }

    /// Whether the open capture's file changed since it was read.
    pub fn changed_on_disk(&self) -> bool {
        modified(&self.path) > self.modified
    }

    /// Whether `capture` belongs to the same named capture family and data kind.
    pub fn same_family(&self, capture: &Capture) -> bool {
        capture.name == self.capture_name
            && std::mem::discriminant(&capture.data)
                == std::mem::discriminant(&self.family[0].data)
    }

    /// The instruments the capture can be shown in.
    pub fn views(&self) -> Vec<ViewName> {
        let mut views = vec![ViewName::Primary];
        if let Some(curves) = self.view.as_curves() {
            if curves.can_trigger() {
                views.push(ViewName::Spectrum);
            }
            if curves.can_reference() {
                views.push(ViewName::GroupDelay);
                views.push(ViewName::PoleZero);
            }
        }
        views
    }

    /// Carries out `command` and returns its result.
    ///
    /// Most commands return the new state. `measure` returns its readings,
    /// and `save` the file it wrote.
    ///
    /// # Errors
    ///
    /// When the command does not fit the capture, or it fails. A PNG needs
    /// a window, so a model alone refuses one.
    pub fn apply(&mut self, command: Command) -> Result<Json, Error> {
        match command {
            Command::Open { path } => self.open(&path)?,
            Command::State => {}
            Command::View { name } => self.set_view(name)?,
            Command::Show { trace, shown } => {
                let index = self.trace(&trace)?;
                self.shown[index] = shown;
                self.colors.update(&self.shown);
                if matches!(self.view_name(), ViewName::PoleZero) {
                    self.rederive();
                }
            }
            Command::Zoom { x, y, pane } => {
                let (inst, _) = self.active_mut();
                let view = inst.as_curves_mut().ok_or_else(|| {
                    Error::failed("zoom command applies to curve views")
                })?;
                if let Some(x) = x {
                    view.zoom_x(x).map_err(Error::invalid)?;
                }
                if let Some(y) = y {
                    view.zoom_y(pane, y).map_err(Error::invalid)?;
                }
            }
            Command::Fit => {
                let (view, shown) = self.active_mut();
                let shown = shown.to_vec();
                view.fit(&shown);
            }
            Command::Cursors { a, b } => {
                let (inst, _) = self.active_mut();
                let view = inst.as_curves_mut().ok_or_else(|| {
                    Error::failed("cursors apply to curve views")
                })?;
                view.set_cursors(a, b).map_err(Error::invalid)?;
            }
            Command::Measure {
                trace,
                quantity,
                measurements,
                over,
            } => {
                let view = self.active().as_curves().ok_or_else(|| {
                    Error::failed("measurements apply to curve views")
                })?;
                let readings = view
                    .measure(&trace, quantity.as_deref(), &measurements, over)
                    .map_err(Error::invalid)?;
                return Ok(json!(readings));
            }
            Command::Measurements { pane, measurements } => {
                let (inst, _) = self.active_mut();
                let view = inst.as_curves_mut().ok_or_else(|| {
                    Error::failed("measurements apply to curve views")
                })?;
                view.set_measurements(pane, measurements)
                    .map_err(Error::invalid)?;
            }
            Command::Harmonics { shown } => {
                let (inst, _) = self.active_mut();
                let view = inst.as_curves_mut().ok_or_else(|| {
                    Error::failed("harmonics apply to spectrum views")
                })?;
                view.set_harmonics(shown).map_err(Error::invalid)?;
            }
            Command::Margins { shown } => {
                let (inst, _) = self.active_mut();
                let view = inst.as_curves_mut().ok_or_else(|| {
                    Error::failed("margins apply to Bode views")
                })?;
                view.set_margins(shown).map_err(Error::invalid)?;
            }
            Command::Move {
                trace,
                quantity,
                to,
            } => {
                let (inst, shown) = self.active_mut();
                let shown = shown.to_vec();
                let view = inst.as_curves_mut().ok_or_else(|| {
                    Error::failed("move applies to curve views")
                })?;
                view.move_channel(&trace, quantity.as_deref(), to, &shown)
                    .map_err(Error::invalid)?;
            }
            Command::Reference { trace } => {
                let trace =
                    trace.map(|trace| self.trace(&trace)).transpose()?;
                let Some(curves) = self.view.as_curves_mut() else {
                    return Err(Error::failed(
                        "only a Bode view has a reference trace",
                    ));
                };
                if !curves.can_reference() {
                    return Err(Error::failed(
                        "only a Bode view has a reference trace",
                    ));
                }
                curves.set_reference(trace, &self.shown);
                self.rederive();
            }
            Command::Trigger { trace, edge, level } => {
                let trace =
                    trace.map(|trace| self.trace(&trace)).transpose()?;
                let Some(curves) = self.view.as_curves_mut() else {
                    return Err(Error::failed(
                        "only a transient view has a trigger",
                    ));
                };
                if !curves.can_trigger() {
                    return Err(Error::failed(
                        "only a transient view has a trigger",
                    ));
                }
                let rising = edge == Edge::Rising;
                match (trace, level) {
                    (None, _) => curves.clear_trigger(&self.shown),
                    (Some(trace), Some(level)) => {
                        curves.set_trigger_level(
                            trace,
                            level,
                            rising,
                            &self.shown,
                        );
                    }
                    (Some(trace), None) => {
                        if !curves.can_set_trigger() {
                            return Err(Error::invalid(
                                "give a level, or place cursor A at the trigger level",
                            ));
                        }
                        curves.set_trigger(trace, rising, &self.shown);
                    }
                }
                self.rederive();
            }
            Command::Save { format, path } => {
                return match format {
                    Format::Csv => {
                        std::fs::write(&path, self.active().csv(&self.shown))
                            .map_err(|error| {
                            Error::failed(format!(
                                "{}: {error}",
                                path.display()
                            ))
                        })?;
                        Ok(json!({ "path": path }))
                    }
                    Format::Png => {
                        Err(Error::failed("a PNG needs the scope window"))
                    }
                };
            }
        }
        Ok(self.state())
    }

    /// What the scope shows, as the `state` method reports it.
    pub fn state(&self) -> Json {
        json!({
            "path": self.path,
            "capture": self.capture_name,
            "view": self.view_name(),
            "views": self.views(),
            "traces": self
                .names
                .iter()
                .zip(&self.shown)
                .map(|(name, shown)| json!({ "name": name, "shown": shown }))
                .collect::<Vec<_>>(),
            "plot": self.active().state(&self.shown),
        })
    }

    /// Opens the capture at `path`, keeping layout, cursors, and zoom when it
    /// shares the open capture's name, and overlaying it as another corner.
    ///
    /// # Errors
    ///
    /// When the capture cannot be read.
    pub fn open(&mut self, path: &Path) -> Result<(), Error> {
        let capture = Capture::load(path).map_err(|error| {
            Error::failed(format!("{}: {error}", path.display()))
        })?;
        self.open_capture(path, capture);
        Ok(())
    }

    /// Opens an already-loaded `capture` at `path` into this model.
    pub fn open_capture(&mut self, path: &Path, capture: Capture) {
        let same = self.same_family(&capture);
        if same {
            match self
                .family
                .iter()
                .position(|old| old.corner == capture.corner)
            {
                Some(index) => self.family[index] = capture,
                None => self.family.push(capture),
            }
        } else {
            self.family = vec![capture];
        }
        let (names, mut view) = family_view(&self.family);
        let shown: Vec<bool> = if same {
            let defaults = initial_shown(&self.family, &names);
            names
                .iter()
                .zip(defaults)
                .map(|(name, default)| {
                    self.names
                        .iter()
                        .position(|old| old == name)
                        .and_then(|index| self.shown.get(index).copied())
                        .unwrap_or(default)
                })
                .collect()
        } else {
            initial_shown(&self.family, &names)
        };
        let name = self.view_name();
        if same {
            match (&mut self.view, view) {
                (Instrument::Curves(old), Instrument::Curves(next)) => {
                    old.replace(*next, &shown, false);
                }
                (Instrument::PoleZero(old), Instrument::PoleZero(next)) => {
                    old.replace(next, &shown, false);
                }
                (_, mut next) => {
                    next.fit(&shown);
                    self.view = next;
                }
            }
        } else {
            view.fit(&shown);
            self.view = view;
        }
        self.modified = modified(path);
        self.path = path.to_path_buf();
        self.capture_name = self.family[0].name.clone();
        self.colors.rename(&self.names, &names);
        self.colors.update(&shown);
        self.shown = shown;
        self.names = names;
        if !same {
            self.derived = None;
        }
        let name = if same {
            name
        } else if initial_spectrum(&self.family[0]) {
            ViewName::Spectrum
        } else {
            ViewName::Primary
        };
        if same && self.derived.is_some() {
            self.rederive();
        } else {
            let _ = self.set_view(name);
        }
    }

    /// Shows the instrument `name`.
    ///
    /// # Errors
    ///
    /// When the capture cannot be shown in it.
    pub fn set_view(&mut self, name: ViewName) -> Result<(), Error> {
        let derived = match name {
            ViewName::Primary => None,
            ViewName::Spectrum => {
                let curves = self.view.as_curves().ok_or_else(|| {
                    Error::failed("a spectrum needs a transient capture with a shown trace")
                })?;
                Some(Instrument::Curves(Box::new(
                    curves.spectrum(&self.shown).ok_or_else(|| {
                        Error::failed("a spectrum needs a transient capture with a shown trace")
                    })?,
                )))
            }
            ViewName::GroupDelay => {
                let curves = self.view.as_curves().ok_or_else(|| {
                    Error::failed(
                        "a group delay needs an AC sweep with a shown trace",
                    )
                })?;
                Some(Instrument::Curves(Box::new(
                    curves.group_delay(&self.shown).ok_or_else(|| {
                        Error::failed("a group delay needs an AC sweep with a shown trace")
                    })?,
                )))
            }
            ViewName::PoleZero => {
                let mut pz = derive_pole_zero(&self.family, &self.shown)
                    .ok_or_else(|| {
                        Error::failed(
                            "a pole-zero view needs an AC sweep with at least 4 points",
                        )
                    })?;
                pz.fit(&self.shown);
                Some(Instrument::PoleZero(pz))
            }
        };
        self.derived = derived.map(|view| (name, view));
        Ok(())
    }

    /// Rebuilds the derived view after the primary one or the shown traces changed.
    fn rederive(&mut self) {
        let Some((name, old)) = &mut self.derived else {
            return;
        };
        let next = match name {
            ViewName::Spectrum => self
                .view
                .as_curves()
                .and_then(|v| v.spectrum(&self.shown))
                .map(|v| Instrument::Curves(Box::new(v))),
            ViewName::GroupDelay => self
                .view
                .as_curves()
                .and_then(|v| v.group_delay(&self.shown))
                .map(|v| Instrument::Curves(Box::new(v))),
            ViewName::PoleZero => derive_pole_zero(&self.family, &self.shown)
                .map(Instrument::PoleZero),
            ViewName::Primary => None,
        };
        match (old, next) {
            (Instrument::Curves(old_v), Some(Instrument::Curves(next_v))) => {
                old_v.replace(*next_v, &self.shown, false);
            }
            (
                Instrument::PoleZero(old_pz),
                Some(Instrument::PoleZero(next_pz)),
            ) => {
                old_pz.replace(next_pz, &self.shown, true);
            }
            _ => {
                self.derived = None;
            }
        }
    }

    /// The index of the trace named `name`.
    fn trace(&self, name: &str) -> Result<usize, Error> {
        self.names
            .iter()
            .position(|known| known == name)
            .ok_or_else(|| {
                Error::invalid(format!(
                    "no trace {name}; the capture has {}",
                    self.names.join(", ")
                ))
            })
    }
}

/// Fits poles, zeros, and closed-loop poles for currently shown traces of an AC
/// capture family (skipping hidden traces to keep toggles snappy).
fn derive_pole_zero(
    family: &[Capture],
    shown: &[bool],
) -> Option<plot::PzView> {
    let mut traces = Vec::new();
    let mut idx = 0usize;
    for capture in family {
        let Data::Ac {
            frequency,
            traces: ac_traces,
        } = &capture.data
        else {
            return None;
        };
        let suffix = capture
            .corner
            .as_deref()
            .map_or_else(String::new, |corner| format!(" [{corner}]"));
        for ac in ac_traces {
            let visible = shown.get(idx).copied().unwrap_or(true);
            idx += 1;
            let fitted = visible
                .then(|| {
                    kitest_measure::pole_zero(frequency, &ac.re, &ac.im, None)
                })
                .flatten();
            let (poles, zeros, closed_loop_poles) = match fitted {
                Some(pz) => (
                    pz.poles
                        .into_iter()
                        .map(|p| ComplexPoint { re: p.re, im: p.im })
                        .collect(),
                    pz.zeros
                        .into_iter()
                        .map(|z| ComplexPoint { re: z.re, im: z.im })
                        .collect(),
                    pz.closed_loop_poles
                        .into_iter()
                        .map(|p| ComplexPoint { re: p.re, im: p.im })
                        .collect(),
                ),
                None => (Vec::new(), Vec::new(), Vec::new()),
            };
            traces.push(PoleZeroTrace {
                name: format!("{}{suffix}", ac.name),
                poles,
                zeros,
                closed_loop_poles,
            });
        }
    }
    (!traces.is_empty()).then(|| plot::PzView::new(traces, Vec::new()))
}

/// The capture's trace names and plot view.
fn capture_view(capture: &Capture) -> (Vec<String>, Instrument) {
    match &capture.data {
        Data::Transient { time, traces } => (
            traces.iter().map(|trace| trace.name.clone()).collect(),
            Instrument::Curves(Box::new(plot::time::view(
                time,
                traces,
                &capture.expectations,
            ))),
        ),
        Data::Ac { frequency, traces } => (
            traces.iter().map(|trace| trace.name.clone()).collect(),
            Instrument::Curves(Box::new(plot::bode::view(
                frequency,
                traces,
                &capture.expectations,
            ))),
        ),
        Data::PoleZero { traces } => (
            traces.iter().map(|trace| trace.name.clone()).collect(),
            Instrument::PoleZero(plot::PzView::new(
                traces.clone(),
                capture.expectations.clone(),
            )),
        ),
    }
}

/// Builds each run independently, preserving its sampling grid.
fn family_view(captures: &[Capture]) -> (Vec<String>, Instrument) {
    let mut names = Vec::new();
    let mut combined: Option<Instrument> = None;
    for (run, capture) in captures.iter().enumerate() {
        let (run_names, mut view) = capture_view(capture);
        let suffix = capture
            .corner
            .as_deref()
            .map_or_else(String::new, |corner| format!(" [{corner}]"));
        match &mut view {
            Instrument::Curves(curves) => {
                curves.name_run(run, names.len(), &suffix);
            }
            Instrument::PoleZero(pz) => {
                pz.name_run(&suffix);
            }
        }
        names.extend(
            run_names.into_iter().map(|name| format!("{name}{suffix}")),
        );
        match (&mut combined, view) {
            (Some(Instrument::Curves(c)), Instrument::Curves(v)) => {
                c.append(*v);
            }
            (Some(Instrument::PoleZero(c)), Instrument::PoleZero(v)) => {
                c.append(v);
            }
            (slot, v) => {
                *slot = Some(v);
            }
        }
    }
    (
        names,
        combined.expect("a scope family always has a capture"),
    )
}

/// Whether a capture opens on its spectrum: when every expectation lies on a
/// frequency axis.
fn initial_spectrum(capture: &Capture) -> bool {
    !capture.expectations.is_empty()
        && capture
            .expectations
            .iter()
            .all(|expectation| expectation.region.is_spectral())
}

/// Which traces start visible when a capture opens: traces with expectations
/// attached, plus those the capture asks to show, or its time-varying
/// stimulus inputs if it asks for none; otherwise, in a large
/// KiCad capture, the named schematic nets (`/...`); otherwise all traces.
fn initial_shown(family: &[Capture], names: &[String]) -> Vec<bool> {
    let featured: Vec<String> = family
        .iter()
        .flat_map(|capture| {
            let suffix = capture
                .corner
                .as_deref()
                .map_or_else(String::new, |corner| format!(" [{corner}]"));
            let context = if capture.shown.is_empty() {
                &capture.inputs
            } else {
                &capture.shown
            };
            capture
                .expectations
                .iter()
                .map(|expectation| &expectation.trace)
                .chain(context)
                .map(move |trace| format!("{trace}{suffix}"))
        })
        .collect();
    if !featured.is_empty() {
        let shown: Vec<bool> = names
            .iter()
            .map(|name| featured.iter().any(|target| target == name))
            .collect();
        if shown.iter().any(|&flag| flag) {
            return shown;
        }
    }
    const LARGE_CAPTURE: usize = 8;
    if names.len() > LARGE_CAPTURE
        && names.iter().any(|name| name.starts_with('/'))
    {
        // In AC captures, hide identically-zero DC rails (e.g. /gnd, /vin)
        // when non-zero named AC signals exist.
        let nonzero: Vec<bool> = family
            .iter()
            .flat_map(|capture| match &capture.data {
                Data::Ac { traces, .. } => traces
                    .iter()
                    .map(|t| {
                        t.re.iter()
                            .zip(&t.im)
                            .any(|(&r, &i)| r.hypot(i) > 1e-15)
                    })
                    .collect::<Vec<_>>(),
                Data::Transient { traces, .. } => vec![true; traces.len()],
                Data::PoleZero { traces } => vec![true; traces.len()],
            })
            .collect();
        let shown: Vec<bool> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                name.starts_with('/') && nonzero.get(i).copied().unwrap_or(true)
            })
            .collect();
        if shown.iter().any(|&flag| flag) {
            return shown;
        }
        return names.iter().map(|name| name.starts_with('/')).collect();
    }
    vec![true; names.len()]
}

/// `path`'s last modification time, if it can be read.
fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
}

#[cfg(test)]
mod tests {
    use kitest_scope::{Capture, Data, Expectation, Region, Trace};

    use super::Model;
    use crate::control::{Command, Edge, ViewName};
    use crate::plot::Measurement;

    /// A 1 kHz sine and its inverse, saved as a capture in `directory`.
    fn capture(
        directory: &std::path::Path,
        expectations: Vec<Expectation>,
    ) -> std::path::PathBuf {
        let time: Vec<f64> = (0..5000).map(|i| f64::from(i) * 1e-6).collect();
        let sine: Vec<f64> = time
            .iter()
            .map(|t| (std::f64::consts::TAU * 1e3 * t).sin())
            .collect();
        let mut capture = Capture::new(
            "osc",
            Data::Transient {
                time,
                traces: vec![
                    Trace {
                        name: "out".into(),
                        values: sine.clone(),
                    },
                    Trace {
                        name: "inv".into(),
                        values: sine.iter().map(|v| -v).collect(),
                    },
                ],
            },
        );
        capture.expectations = expectations;
        let path = directory.join(capture.file_name());
        capture.save(&path).unwrap();
        path
    }

    #[test]
    fn measure_reads_the_named_trace_over_the_given_window_in_real_units() {
        let directory = tempfile::tempdir().unwrap();
        let mut model =
            Model::load(&capture(directory.path(), Vec::new())).unwrap();
        let readings = model
            .apply(Command::Measure {
                trace: "out".into(),
                quantity: None,
                measurements: vec![
                    Measurement::PeakToPeak,
                    Measurement::Frequency,
                ],
                over: Some([0.0, 4.999e-3]),
            })
            .unwrap();
        let peak = readings["peak_to_peak"]["value"].as_f64().unwrap();
        let frequency = readings["frequency"]["value"].as_f64().unwrap();
        assert!((peak - 2.0).abs() < 1e-3, "{readings}");
        assert!((frequency - 1e3).abs() < 1.0, "{readings}");
        assert_eq!(readings["frequency"]["unit"], "Hz");
    }

    #[test]
    fn commands_that_do_not_fit_say_why() {
        let directory = tempfile::tempdir().unwrap();
        let mut model =
            Model::load(&capture(directory.path(), Vec::new())).unwrap();
        let mut message = |command| model.apply(command).unwrap_err().message;
        assert!(
            message(Command::Show {
                trace: "nope".into(),
                shown: false
            })
            .contains("out, inv")
        );
        assert!(
            message(Command::View {
                name: ViewName::GroupDelay
            })
            .contains("AC sweep")
        );
        assert!(message(Command::Reference { trace: None }).contains("Bode"));
        assert!(
            message(Command::Trigger {
                trace: Some("out".into()),
                edge: Edge::Rising,
                level: None
            })
            .contains("cursor A")
        );
        assert!(
            message(Command::Measurements {
                pane: 0,
                measurements: vec![Measurement::HalfPower]
            })
            .contains("cannot measure")
        );
    }

    #[test]
    fn state_follows_zoom_cursors_and_hidden_traces() {
        let directory = tempfile::tempdir().unwrap();
        let mut model =
            Model::load(&capture(directory.path(), Vec::new())).unwrap();
        model
            .apply(Command::Zoom {
                x: Some([2e-4, 6e-4]),
                y: None,
                pane: 0,
            })
            .unwrap();
        model
            .apply(Command::Cursors {
                a: Some(3e-4),
                b: None,
            })
            .unwrap();
        let state = model
            .apply(Command::Show {
                trace: "inv".into(),
                shown: false,
            })
            .unwrap();
        let range = state["plot"]["x"]["range"].as_array().unwrap();
        assert!((range[0].as_f64().unwrap() - 2e-4).abs() < 1e-12, "{state}");
        assert_eq!(state["plot"]["cursors"][0], 3e-4);
        assert_eq!(
            state["plot"]["panes"][0]["channels"],
            serde_json::json!(["out"])
        );
        assert_eq!(state["traces"][1]["shown"], false);
    }

    #[test]
    fn a_capture_of_spectral_checks_opens_on_its_spectrum_and_can_go_back() {
        let directory = tempfile::tempdir().unwrap();
        let frequency = Expectation {
            trace: "out".into(),
            passed: true,
            message: "in band".into(),
            region: Region::Frequency {
                low: 900.0,
                high: 1100.0,
            },
        };
        let mut model =
            Model::load(&capture(directory.path(), vec![frequency])).unwrap();
        assert_eq!(model.view_name(), ViewName::Spectrum);
        let state = model
            .apply(Command::View {
                name: ViewName::Primary,
            })
            .unwrap();
        assert_eq!(state["view"], "primary");
        assert_eq!(state["plot"]["x"]["quantity"], "time");
    }

    #[test]
    fn a_capture_opens_with_its_checked_traces_and_those_it_asks_for() {
        let trace = |name: &str| Trace {
            name: name.into(),
            values: vec![0.0, 1.0],
        };
        let mut capture = Capture::new(
            "trip",
            Data::Transient {
                time: vec![0.0, 1.0],
                traces: ["/in", "/isns", "/other", "/fault"].map(trace).into(),
            },
        );
        capture.inputs = vec!["/in".into()];
        capture.expectations = vec![Expectation {
            trace: "/fault".into(),
            passed: true,
            message: String::new(),
            region: Region::Floor {
                start: 0.0,
                end: 1.0,
                limit: 0.0,
            },
        }];
        let shown = |capture: &Capture| {
            let path = std::path::Path::new("trip");
            Model::from_capture(path, capture.clone()).shown().to_vec()
        };
        assert_eq!(shown(&capture), [true, false, false, true]);
        capture.shown = vec!["/isns".into()];
        assert_eq!(shown(&capture), [false, true, false, true]);
    }

    #[test]
    fn regression_family_preserves_each_grid_and_trigger() {
        let directory = tempfile::tempdir().unwrap();
        let save = |corner: &str, time: Vec<f64>| {
            let mut capture = Capture::new(
                "family",
                Data::Transient {
                    traces: vec![Trace {
                        name: "out".into(),
                        values: vec![0.0, 1.0, 0.0, 1.0][..time.len()].to_vec(),
                    }],
                    time,
                },
            );
            capture.corner = Some(corner.into());
            capture.expectations = vec![Expectation {
                trace: "out".into(),
                passed: true,
                message: "band".into(),
                region: Region::Band {
                    start: 0.0,
                    end: 1.0,
                    low: 0.0,
                    high: 1.0,
                },
            }];
            let path = directory.path().join(capture.file_name());
            capture.save(&path).unwrap();
            path
        };
        let a = save("a", vec![0.0, 1.0, 2.0, 3.0]);
        let b = save("b", vec![0.0, 2.0, 4.0]);
        let mut model = Model::load(&a).unwrap();
        model.open(&b).unwrap();
        let readings = model
            .apply(Command::Measure {
                trace: "out [b]".into(),
                quantity: None,
                measurements: vec![Measurement::Max],
                over: Some([0.0, 4.0]),
            })
            .unwrap();
        assert_eq!(readings["max"]["value"], 1.0);
        model
            .apply(Command::Trigger {
                trace: Some("out [a]".into()),
                edge: Edge::Rising,
                level: Some(0.5),
            })
            .unwrap();
        let expectations = model.state()["plot"]["expectations"].clone();
        assert_eq!(expectations[0]["region"]["start"], -0.5);
        assert_eq!(expectations[1]["region"]["start"], -1.0);
        let csv = model.primary().csv(model.shown());
        assert!(csv.contains("0.5,1,0.75\n"), "{csv}");
        model
            .apply(Command::Trigger {
                trace: None,
                edge: Edge::Rising,
                level: None,
            })
            .unwrap();
        assert_eq!(
            model.state()["plot"]["expectations"][1]["region"]["start"],
            0.0
        );
    }

    #[test]
    fn harmonics_commands_toggle_spectrum_and_preserve_rebuild_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = capture(directory.path(), Vec::new());
        let mut model = Model::load(&path).unwrap();
        assert!(model.apply(Command::Harmonics { shown: true }).is_err());
        assert!(model.state()["plot"].get("harmonics").is_none());
        model.set_view(ViewName::Spectrum).unwrap();
        assert_eq!(model.state()["plot"]["harmonics"], false);
        let expectations = model.state()["plot"]["expectations"].clone();
        let state = model.apply(Command::Harmonics { shown: true }).unwrap();
        assert_eq!(state["plot"]["harmonics"], true);
        assert_eq!(state["plot"]["expectations"], expectations);
        model.apply(Command::Fit).unwrap();
        assert_eq!(model.state()["plot"]["harmonics"], true);
        model.open(&path).unwrap();
        assert_eq!(model.state()["plot"]["harmonics"], true);
        let state = model.apply(Command::Harmonics { shown: false }).unwrap();
        assert_eq!(state["plot"]["harmonics"], false);
        model.set_view(ViewName::Primary).unwrap();
        assert!(model.state()["plot"].get("harmonics").is_none());
        assert!(model.apply(Command::Harmonics { shown: false }).is_err());
    }

    #[test]
    fn regression_derived_hide_and_reload_preserve_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = capture(directory.path(), Vec::new());
        let mut model = Model::load(&path).unwrap();
        model.set_view(ViewName::Spectrum).unwrap();
        model
            .apply(Command::Move {
                trace: "inv".into(),
                quantity: None,
                to: None,
            })
            .unwrap();
        model
            .apply(Command::Zoom {
                x: Some([500.0, 2000.0]),
                y: Some([-80.0, 10.0]),
                pane: 0,
            })
            .unwrap();
        model
            .apply(Command::Cursors {
                a: Some(1000.0),
                b: Some(1500.0),
            })
            .unwrap();
        model
            .apply(Command::Measurements {
                pane: 0,
                measurements: vec![Measurement::Max],
            })
            .unwrap();
        let before = model.state()["plot"].clone();
        model
            .apply(Command::Show {
                trace: "inv".into(),
                shown: false,
            })
            .unwrap();
        assert_eq!(model.state()["plot"]["cursors"], before["cursors"]);
        model.open(&path).unwrap();
        model
            .apply(Command::Show {
                trace: "inv".into(),
                shown: true,
            })
            .unwrap();
        let after = model.state()["plot"].clone();
        assert_eq!(after["x"], before["x"]);
        assert_eq!(after["panes"], before["panes"]);
        assert_eq!(after["cursors"], before["cursors"]);
    }

    #[test]
    fn regression_ac_family_preserves_independent_grids() {
        let make = |corner: &str, frequency: Vec<f64>| {
            let mut capture = Capture::new(
                "ac-family",
                Data::Ac {
                    traces: vec![kitest_scope::AcTrace {
                        name: "out".into(),
                        re: vec![2.0; frequency.len()],
                        im: vec![0.0; frequency.len()],
                    }],
                    frequency,
                },
            );
            capture.corner = Some(corner.into());
            capture
        };
        let captures = [
            make("a", vec![10.0, 100.0, 1000.0]),
            make("b", vec![1.0, 10.0, 100.0, 1000.0, 10000.0]),
        ];
        let (names, view) = super::family_view(&captures);
        assert_eq!(names, ["out [a]", "out [b]"]);
        let csv = view.csv(&[true; 2]);
        assert_eq!(csv.lines().count(), 6);
        let first: Vec<_> = csv.lines().nth(1).unwrap().split(',').collect();
        assert_eq!(first[0], "1");
        assert_eq!(first[1], "");
        assert_eq!(first[3], "");
        let delay = view.as_curves().unwrap().group_delay(&[true; 2]).unwrap();
        assert!(
            delay
                .measure(
                    "out [b]",
                    None,
                    &[Measurement::Min],
                    Some([1.0, 10000.0])
                )
                .is_ok()
        );
    }

    #[test]
    fn regression_spectrum_command_ignores_unavailable_hidden_corner() {
        let directory = tempfile::tempdir().unwrap();
        let save = |corner: &str, time: Vec<f64>, values: Vec<f64>| {
            let mut capture = Capture::new(
                "family",
                Data::Transient {
                    time,
                    traces: vec![Trace {
                        name: "out".into(),
                        values,
                    }],
                },
            );
            capture.corner = Some(corner.into());
            let path = directory.path().join(capture.file_name());
            capture.save(&path).unwrap();
            path
        };
        let long =
            save("long", vec![0.0, 1.0, 2.0, 3.0], vec![0.0, 1.0, 0.0, 1.0]);
        let short = save("short", vec![0.0, 1.0], vec![0.0, 1.0]);
        let mut model = Model::load(&long).unwrap();
        model.open(&short).unwrap();
        model
            .apply(Command::Show {
                trace: "out [short]".into(),
                shown: false,
            })
            .unwrap();
        model
            .apply(Command::Zoom {
                x: Some([2.0, 3.0]),
                y: None,
                pane: 0,
            })
            .unwrap();
        model
            .apply(Command::View {
                name: ViewName::Spectrum,
            })
            .unwrap();
        assert_eq!(
            model.state()["plot"]["panes"][0]["channels"],
            serde_json::json!(["out [long]"])
        );
        model
            .apply(Command::Cursors {
                a: Some(10.0),
                b: Some(20.0),
            })
            .unwrap();
        let before = model.state()["plot"]["cursors"].clone();
        model
            .apply(Command::Trigger {
                trace: Some("out [long]".into()),
                edge: Edge::Rising,
                level: Some(0.5),
            })
            .unwrap();
        assert_eq!(model.state()["plot"]["cursors"], before);
        model
            .apply(Command::Show {
                trace: "out [short]".into(),
                shown: true,
            })
            .unwrap();
        assert_eq!(
            model.state()["plot"]["panes"][0]["channels"],
            serde_json::json!(["out [long]", "out [short]"])
        );
    }

    #[test]
    fn ac_capture_derives_pole_zero_view_and_exports_csv() {
        let directory = tempfile::tempdir().unwrap();
        // 1st-order RC low-pass with pole at -1 kHz.
        let freqs: Vec<f64> = (0..80)
            .map(|i| 10.0 * 10_000f64.powf(f64::from(i) / 79.0))
            .collect();
        let mut re = Vec::with_capacity(freqs.len());
        let mut im = Vec::with_capacity(freqs.len());
        for &f in &freqs {
            let x = f / 1000.0;
            let denom = 1.0 + x * x;
            re.push(1.0 / denom);
            im.push(-x / denom);
        }
        let capture = Capture::new(
            "rc_bode",
            Data::Ac {
                frequency: freqs,
                traces: vec![kitest_scope::AcTrace {
                    name: "/out".into(),
                    re,
                    im,
                }],
            },
        );
        let path = directory.path().join("rc_bode.json");
        capture.save(&path).unwrap();

        let mut model = Model::load(&path).unwrap();
        assert!(model.views().contains(&ViewName::PoleZero));
        let state = model
            .apply(Command::View {
                name: ViewName::PoleZero,
            })
            .unwrap();
        assert_eq!(state["view"], "pole_zero");
        assert_eq!(state["plot"]["kind"], "pole_zero");
        let poles = state["plot"]["traces"][0]["poles_hz"].as_array().unwrap();
        assert_eq!(poles.len(), 1);
        let p_re = poles[0]["re"].as_f64().unwrap();
        assert!((p_re + 1000.0).abs() < 5.0, "pole re={p_re}");

        let csv_path = directory.path().join("pz.csv");
        model
            .apply(Command::Save {
                format: crate::control::Format::Csv,
                path: csv_path.clone(),
            })
            .unwrap();
        let csv = std::fs::read_to_string(&csv_path).unwrap();
        assert!(
            csv.contains("trace,kind,re_hz,im_hz,natural_hz,damping_ratio")
        );
        assert!(csv.contains("/out,pole,"));
    }

    #[test]
    fn standalone_pole_zero_capture_loads_directly() {
        let directory = tempfile::tempdir().unwrap();
        let mut capture = Capture::new(
            "buck_pz",
            Data::PoleZero {
                traces: vec![kitest_scope::PoleZeroTrace {
                    name: "/loop_gain".into(),
                    poles: vec![kitest_scope::ComplexPoint {
                        re: -796.0,
                        im: 0.0,
                    }],
                    zeros: vec![kitest_scope::ComplexPoint {
                        re: -946.0,
                        im: 0.0,
                    }],
                    closed_loop_poles: vec![kitest_scope::ComplexPoint {
                        re: -49_500.0,
                        im: 0.0,
                    }],
                }],
            },
        );
        capture.expectations.push(Expectation {
            trace: "/loop_gain".into(),
            passed: true,
            message: "stable".into(),
            region: Region::Stability {
                min_damping: Some(0.7),
            },
        });
        let path = directory.path().join("buck_pz.json");
        capture.save(&path).unwrap();

        let model = Model::load(&path).unwrap();
        assert_eq!(model.tab_title(), "buck_pz");
        assert_eq!(model.view_name(), ViewName::Primary);
        assert_eq!(model.state()["plot"]["kind"], "pole_zero");
    }
}
