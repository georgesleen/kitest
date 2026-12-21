//! `kitest-scope`: open a scope file in the one live window, or drive and
//! query the scope with JSON-RPC commands.

mod control;
mod live;
mod model;
mod plot;
mod save;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender};

use eframe::egui;
use serde_json::Value as Json;

use control::{Command, Format, ViewName};
use model::Model;
use save::{Choice, Dialog};

const USAGE: &str = "usage: kitest-scope FILE [FILE ...]\n\
                     \x20      kitest-scope ctl METHOD [PARAMS]\n\
                     \x20      kitest-scope query FILE METHOD [PARAMS]\n\
                     FILE(s) open as tabs in the one live window, which a later launch reuses.\n\
                     ctl sends one JSON-RPC command to that window and prints its result.\n\
                     query applies one command to FILE without a window.\n\
                     PARAMS is a JSON object, such as '{\"trace\":\"/OUT\",\"measurements\":[\"rms\"]}'.\n\
                     Methods: ";

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let strings: Vec<&str> =
        args.iter().filter_map(|arg| arg.to_str()).collect();
    match strings.as_slice() {
        ["-h" | "--help"] => {
            println!("{USAGE}{}", control::METHODS.join(", "));
            ExitCode::SUCCESS
        }
        ["ctl", method, params @ ..] if params.len() <= 1 => {
            ctl(method, params.first().copied())
        }
        ["query", file, method, params @ ..] if params.len() <= 1 => {
            query(&PathBuf::from(file), method, params.first().copied())
        }
        _ if !args.is_empty() => {
            let paths: Vec<PathBuf> = args.iter().map(PathBuf::from).collect();
            window(paths)
        }
        _ => {
            eprintln!("{USAGE}{}", control::METHODS.join(", "));
            ExitCode::from(2)
        }
    }
}

/// Sends one command to the live window and prints its result.
fn ctl(method: &str, params: Option<&str>) -> ExitCode {
    let params = match params.map(serde_json::from_str::<Json>).transpose() {
        Ok(params) => params,
        Err(error) => {
            eprintln!("error: PARAMS is not JSON: {error}");
            return ExitCode::from(2);
        }
    };
    let socket = match live::socket_path() {
        Ok(socket) => socket,
        Err(error) => {
            eprintln!("error: scope socket: {error}");
            return ExitCode::from(1);
        }
    };
    match control::call(&socket, method, params) {
        Ok(result) => print_json(&result),
        Err(control::ClientError::NoWindow) => {
            eprintln!(
                "error: no scope window is running; start one with kitest-scope FILE"
            );
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}

/// Applies one command to `file` without a window and prints its result.
fn query(
    file: &std::path::Path,
    method: &str,
    params: Option<&str>,
) -> ExitCode {
    let mut model = match Model::load(file) {
        Ok(model) => model,
        Err(error) => {
            eprintln!("error: {}: {error}", file.display());
            return ExitCode::from(2);
        }
    };
    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": match params.map(serde_json::from_str::<Json>).transpose() {
            Ok(params) => params,
            Err(error) => {
                eprintln!("error: PARAMS is not JSON: {error}");
                return ExitCode::from(2);
            }
        },
    });
    match control::parse(&request.to_string())
        .command
        .and_then(|command| model.apply(command))
    {
        Ok(result) => print_json(&result),
        Err(error) => {
            eprintln!("error: {} (code {})", error.message, error.code);
            ExitCode::from(1)
        }
    }
}

/// Prints `json` indented, and succeeds.
fn print_json(json: &Json) -> ExitCode {
    match serde_json::to_string_pretty(json) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}

/// Opens `paths` as tabs in the live window, starting it when none runs.
fn window(paths: Vec<PathBuf>) -> ExitCode {
    let (requests, context, socket) = match live::connect_or_listen(&paths) {
        Ok(live::Instance::Forwarded) => return ExitCode::SUCCESS,
        Ok(live::Instance::Owner {
            requests,
            context,
            socket,
        }) => (requests, context, socket),
        Err(error) => {
            eprintln!("error: {}: {error}", paths[0].display());
            return ExitCode::from(1);
        }
    };
    let mut tabs = Vec::with_capacity(paths.len());
    for path in &paths {
        match Model::load(path) {
            Ok(model) => tabs.push(model),
            Err(error) => {
                eprintln!("error: {}: {error}", path.display());
                return ExitCode::from(2);
            }
        }
    }
    let app = Scope {
        title: String::new(),
        tabs,
        active_tab: 0,
        dialog: None,
        screenshot: None,
        message: None,
        requests,
        _socket: socket,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_app_id("kitest-scope"),
        ..Default::default()
    };
    match eframe::run_native(
        "kitest scope",
        options,
        Box::new(move |creation| {
            let _ = context.set(creation.egui_ctx.clone());
            Ok(Box::new(app))
        }),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}

/// A PNG on its way: the file it goes to, and the request waiting on it.
struct Screenshot {
    path: PathBuf,
    waiting: Option<(Json, Sender<String>)>,
}

/// The window: its open capture tabs, and the state of saves and requests.
struct Scope {
    title: String,
    tabs: Vec<Model>,
    active_tab: usize,
    dialog: Option<Dialog>,
    screenshot: Option<Screenshot>,
    message: Option<String>,
    requests: Receiver<live::Envelope>,
    _socket: live::Socket,
}

impl Scope {
    fn model(&self) -> &Model {
        &self.tabs[self.active_tab]
    }

    fn model_mut(&mut self) -> &mut Model {
        &mut self.tabs[self.active_tab]
    }

    /// Opens `path` into a matching existing tab (same path or same capture
    /// family) or appends a new tab and activates it, reading `path` once.
    fn open_in_tabs(
        &mut self,
        path: &std::path::Path,
    ) -> Result<Json, control::Error> {
        let capture = kitest_scope::Capture::load(path).map_err(|error| {
            control::Error::failed(format!("{}: {error}", path.display()))
        })?;
        let abs =
            std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(idx) = self.tabs.iter().position(|tab| {
            std::path::absolute(tab.path())
                .map(|p| p == abs)
                .unwrap_or_else(|_| tab.path() == path)
        }) {
            self.active_tab = idx;
            self.tabs[idx].open_capture(path, capture);
            return Ok(self.tabs[idx].state());
        }
        if let Some(idx) =
            self.tabs.iter().position(|tab| tab.same_family(&capture))
        {
            self.active_tab = idx;
            self.tabs[idx].open_capture(path, capture);
            return Ok(self.tabs[idx].state());
        }
        let model = Model::from_capture(path, capture);
        let state = model.state();
        self.tabs.push(model);
        self.active_tab = self.tabs.len() - 1;
        Ok(state)
    }

    /// Carries out a command from a menu, reporting a refusal in the status bar.
    fn run(&mut self, ctx: &egui::Context, command: Command) {
        if let Err(error) = self.execute(ctx, command, None) {
            self.message = Some(error.message);
        }
    }

    /// Carries out `command`, which `waiting` asked for over the socket.
    ///
    /// A PNG replies once the screenshot arrives.
    fn execute(
        &mut self,
        ctx: &egui::Context,
        command: Command,
        waiting: Option<(Json, Sender<String>)>,
    ) -> Result<(), control::Error> {
        match command {
            Command::Save {
                format: Format::Png,
                path,
            } => {
                if self.screenshot.is_some() {
                    return Err(control::Error::failed(
                        "a PNG is already being saved",
                    ));
                }
                self.screenshot = Some(Screenshot { path, waiting });
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::UserData::default(),
                ));
                Ok(())
            }
            Command::Open { path } => {
                let result = self.open_in_tabs(&path)?;
                if let Some((id, reply)) = waiting {
                    let _ = reply.send(control::reply(id, Ok(result)));
                }
                Ok(())
            }
            command => {
                let result = self.model_mut().apply(command)?;
                if let Some((id, reply)) = waiting {
                    let _ = reply.send(control::reply(id, Ok(result)));
                }
                Ok(())
            }
        }
    }

    /// Answers every request that arrived over the socket.
    fn receive_requests(&mut self, ctx: &egui::Context) {
        let envelopes: Vec<live::Envelope> = self.requests.try_iter().collect();
        for envelope in envelopes {
            let id = envelope.call.id;
            let outcome = envelope.call.command.and_then(|command| {
                self.execute(
                    ctx,
                    command,
                    id.clone().map(|id| (id, envelope.reply.clone())),
                )
            });
            if let Err(error) = outcome
                && let Some(id) = id
            {
                let _ = envelope.reply.send(control::reply(id, Err(error)));
            }
        }
    }

    /// Writes a screenshot that arrived this frame, and answers its request.
    fn receive_screenshot(&mut self, ctx: &egui::Context) {
        let image = ctx.input(|input| {
            input.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let Some(image) = image else { return };
        let Some(screenshot) = self.screenshot.take() else {
            return;
        };
        let path = screenshot.path;
        let outcome = save::write_png(&path, &image)
            .map(|()| serde_json::json!({ "path": path }))
            .map_err(|error| {
                control::Error::failed(format!("{}: {error}", path.display()))
            });
        self.message = Some(match &outcome {
            Ok(_) => format!("saved {}", path.display()),
            Err(error) => error.message.clone(),
        });
        if let Some((id, reply)) = screenshot.waiting {
            let _ = reply.send(control::reply(id, outcome));
        }
    }
}

impl eframe::App for Scope {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.receive_requests(&ctx);
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        for tab in &mut self.tabs {
            if tab.changed_on_disk() {
                let path = tab.path().to_path_buf();
                if let Err(error) = tab.apply(Command::Open { path }) {
                    self.message = Some(error.message);
                }
            }
        }
        self.receive_screenshot(&ctx);
        if self.title != self.model().file() {
            self.title = self.model().file();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                "kitest scope: {}",
                self.title
            )));
        }
        if ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::COMMAND, egui::Key::S)
        }) {
            self.dialog = Some(Dialog::new(self.model().path(), Format::Png));
        }
        if self.tabs.len() > 1 {
            if ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::COMMAND, egui::Key::W)
            }) {
                self.tabs.remove(self.active_tab);
                if self.active_tab >= self.tabs.len() {
                    self.active_tab = self.tabs.len() - 1;
                }
            } else if ctx.input_mut(|input| {
                input.consume_key(
                    egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                    egui::Key::Tab,
                )
            }) {
                self.active_tab =
                    (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
            } else if ctx.input_mut(|input| {
                input.consume_key(egui::Modifiers::CTRL, egui::Key::Tab)
            }) {
                self.active_tab = (self.active_tab + 1) % self.tabs.len();
            }
        }
        let mut commands = Vec::new();
        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    for (format, label) in
                        [(Format::Png, "Save PNG…"), (Format::Csv, "Save CSV…")]
                    {
                        if ui.button(label).clicked() {
                            self.dialog =
                                Some(Dialog::new(self.model().path(), format));
                            ui.close();
                        }
                    }
                });
                ui.menu_button("View", |ui| {
                    let views = self.model().views();
                    for (name, label) in [
                        (ViewName::Primary, "Primary"),
                        (ViewName::Spectrum, "Spectrum"),
                        (ViewName::GroupDelay, "Group delay"),
                        (ViewName::PoleZero, "Pole-Zero (s-plane)"),
                    ] {
                        let selected = self.model().view_name() == name;
                        if ui
                            .add_enabled(
                                views.contains(&name),
                                egui::Button::selectable(selected, label),
                            )
                            .clicked()
                        {
                            commands.push(Command::View { name });
                            ui.close();
                        }
                    }
                });
                if let Some(primary) = self.model().primary_curves() {
                    if primary.can_reference() {
                        ui.menu_button("Reference", |ui| {
                            let current = primary.reference_trace();
                            if ui
                                .selectable_label(
                                    current.is_none(),
                                    "Absolute response",
                                )
                                .clicked()
                            {
                                commands
                                    .push(Command::Reference { trace: None });
                                ui.close();
                            }
                            let mut internal = Vec::new();
                            for (index, name) in
                                self.model().names().iter().enumerate()
                            {
                                if plot::is_internal_trace(name) {
                                    internal.push((index, name));
                                    continue;
                                }
                                if ui
                                    .selectable_label(
                                        current == Some(index),
                                        name,
                                    )
                                    .clicked()
                                {
                                    commands.push(Command::Reference {
                                        trace: Some(name.clone()),
                                    });
                                    ui.close();
                                }
                            }
                            if !internal.is_empty() {
                                ui.menu_button(
                                    format!("Internal ({})", internal.len()),
                                    |ui| {
                                        for (index, name) in internal {
                                            if ui
                                                .selectable_label(
                                                    current == Some(index),
                                                    name,
                                                )
                                                .clicked()
                                            {
                                                commands.push(
                                                    Command::Reference {
                                                        trace: Some(
                                                            name.clone(),
                                                        ),
                                                    },
                                                );
                                                ui.close();
                                            }
                                        }
                                    },
                                );
                            }
                        });
                    }
                    if primary.can_trigger() {
                        ui.menu_button("Trigger", |ui| {
                            if ui.button("Clear").clicked() {
                                commands.push(Command::Trigger {
                                    trace: None,
                                    edge: control::Edge::Rising,
                                    level: None,
                                });
                                ui.close();
                            }
                            let ready = primary.can_set_trigger();
                            if !ready {
                                ui.weak(
                                    "Place cursor A at the trigger level first",
                                );
                            }
                            let mut internal = Vec::new();
                            for name in self.model().names() {
                                if plot::is_internal_trace(name) {
                                    internal.push(name);
                                    continue;
                                }
                                ui.menu_button(name, |ui| {
                                    for (edge, label) in [
                                        (control::Edge::Rising, "Rising edge"),
                                        (
                                            control::Edge::Falling,
                                            "Falling edge",
                                        ),
                                    ] {
                                        if ui
                                            .add_enabled(
                                                ready,
                                                egui::Button::new(label),
                                            )
                                            .clicked()
                                        {
                                            commands.push(Command::Trigger {
                                                trace: Some(name.clone()),
                                                edge,
                                                level: None,
                                            });
                                            ui.close();
                                        }
                                    }
                                });
                            }
                            if !internal.is_empty() {
                                ui.menu_button(
                                    format!("Internal ({})", internal.len()),
                                    |ui| {
                                        for name in internal {
                                            ui.menu_button(name, |ui| {
                                                for (edge, label) in [
                                                    (
                                                        control::Edge::Rising,
                                                        "Rising edge",
                                                    ),
                                                    (
                                                        control::Edge::Falling,
                                                        "Falling edge",
                                                    ),
                                                ] {
                                                    if ui
                                                        .add_enabled(
                                                            ready,
                                                            egui::Button::new(
                                                                label,
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        commands.push(
                                                            Command::Trigger {
                                                                trace: Some(
                                                                    name.clone(
                                                                    ),
                                                                ),
                                                                edge,
                                                                level: None,
                                                            },
                                                        );
                                                        ui.close();
                                                    }
                                                }
                                            });
                                        }
                                    },
                                );
                            }
                        });
                    }
                }
            });
        });
        if self.tabs.len() > 1 {
            let mut close_idx = None;
            egui::Panel::top("tabs").show(ui, |ui| {
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (idx, tab) in self.tabs.iter().enumerate() {
                            let selected = idx == self.active_tab;
                            let resp =
                                ui.selectable_label(selected, tab.tab_title());
                            if resp.clicked() {
                                self.active_tab = idx;
                            }
                            if resp.middle_clicked() {
                                close_idx = Some(idx);
                            }
                            if ui
                                .add(
                                    egui::Button::new("×").frame(false).small(),
                                )
                                .on_hover_text("Close tab (Ctrl+W)")
                                .clicked()
                            {
                                close_idx = Some(idx);
                            }
                            ui.separator();
                        }
                    });
                });
            });
            if let Some(idx) = close_idx
                && self.tabs.len() > 1
            {
                self.tabs.remove(idx);
                if self.active_tab >= self.tabs.len() {
                    self.active_tab = self.tabs.len() - 1;
                } else if idx < self.active_tab {
                    self.active_tab -= 1;
                }
            }
        }
        egui::Panel::left("traces").show(ui, |ui| {
            ui.heading("Traces");
            egui::ScrollArea::vertical().show(ui, |ui| {
                let mut internal = Vec::new();
                for (index, (name, &shown)) in self
                    .model()
                    .names()
                    .iter()
                    .zip(self.model().shown())
                    .enumerate()
                {
                    if plot::is_internal_trace(name) {
                        internal.push((index, name.clone(), shown));
                        continue;
                    }
                    let mut checked = shown;
                    if ui
                        .checkbox(
                            &mut checked,
                            egui::RichText::new(name).color(plot::color(index)),
                        )
                        .changed()
                    {
                        commands.push(Command::Show {
                            trace: name.clone(),
                            shown: checked,
                        });
                    }
                }
                if !internal.is_empty() {
                    ui.add_space(6.0);
                    egui::CollapsingHeader::new(format!(
                        "Internal ({})",
                        internal.len()
                    ))
                    .default_open(false)
                    .show(ui, |ui| {
                        for (index, name, shown) in internal {
                            let mut checked = shown;
                            if ui
                                .checkbox(
                                    &mut checked,
                                    egui::RichText::new(&name)
                                        .color(plot::color(index)),
                                )
                                .changed()
                            {
                                commands.push(Command::Show {
                                    trace: name,
                                    shown: checked,
                                });
                            }
                        }
                    });
                }
            });
        });
        for command in commands {
            self.run(&ctx, command);
        }
        egui::Panel::bottom("status").show(ui, |ui| {
            let mut status = format!(
                "{}: {}",
                self.model().file(),
                self.model().active().status()
            );
            if let Some(trigger) = self
                .model()
                .primary_curves()
                .and_then(plot::View::trigger_line)
            {
                status = format!("{status}; {trigger}");
            }
            if let Some(message) = &self.message {
                status = format!("{status}; {message}");
            }
            ui.label(status);
        });
        let commands = egui::CentralPanel::default()
            .show(ui, |ui| {
                let (view, shown) = self.model_mut().active_mut();
                view.show(ui, shown)
            })
            .inner;
        for command in commands {
            self.run(&ctx, command);
        }
        if let Some(dialog) = &mut self.dialog
            && let Some(choice) = dialog.show(&ctx)
        {
            self.dialog = None;
            if let Choice::Save { path, format } = choice {
                self.run(&ctx, Command::Save { format, path });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use kitest_scope::{Capture, Data, Trace};

    use super::*;

    fn save_tran(
        dir: &std::path::Path,
        file: &str,
        name: &str,
        corner: Option<&str>,
    ) -> PathBuf {
        let mut cap = Capture::new(
            name,
            Data::Transient {
                time: vec![0.0, 1.0],
                traces: vec![Trace {
                    name: "/out".into(),
                    values: vec![0.0, 1.0],
                }],
            },
        );
        cap.corner = corner.map(String::from);
        let path = dir.join(file);
        cap.save(&path).unwrap();
        path
    }

    #[test]
    fn opening_distinct_captures_adds_tabs_and_reopening_focuses_existing() {
        let dir = tempfile::tempdir().unwrap();
        let sock_dir = tempfile::tempdir().unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(
            sock_dir.path(),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();

        let p1 = save_tran(dir.path(), "a.json", "cap_a", None);
        let p2 = save_tran(dir.path(), "b.json", "cap_b", None);
        let p1_c2 =
            save_tran(dir.path(), "a_c2.json", "cap_a", Some("VIN=20V"));

        let (_tx, rx) = std::sync::mpsc::channel();
        // Acquire a temporary socket just to construct Scope cleanly.
        let sock = sock_dir.path().join("test.sock");
        let live::Instance::Owner { socket, .. } =
            live::connect_or_listen_for_test(&sock).unwrap()
        else {
            panic!("expected owner");
        };

        let mut scope = Scope {
            title: String::new(),
            tabs: vec![Model::load(&p1).unwrap()],
            active_tab: 0,
            dialog: None,
            screenshot: None,
            message: None,
            requests: rx,
            _socket: socket,
        };

        // Opening a distinct capture creates a second tab and switches to it.
        scope.open_in_tabs(&p2).unwrap();
        assert_eq!(scope.tabs.len(), 2);
        assert_eq!(scope.active_tab, 1);

        // Re-opening the first file switches back without duplicating tabs.
        scope.open_in_tabs(&p1).unwrap();
        assert_eq!(scope.tabs.len(), 2);
        assert_eq!(scope.active_tab, 0);

        // Opening another corner of cap_a overlays onto cap_a's tab.
        scope.open_in_tabs(&p1_c2).unwrap();
        assert_eq!(scope.tabs.len(), 2);
        assert_eq!(scope.active_tab, 0);
    }
}
