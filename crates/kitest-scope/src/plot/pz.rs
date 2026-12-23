//! 2D complex s-plane pole-zero plot (`s / 2π`, in Hz).

use std::fmt::Write as _;

use eframe::egui::{self, Align2, Color32, Stroke};
use egui_plot::{
    AxisHints, HLine, Line, LineStyle, MarkerShape, Plot, PlotBounds,
    PlotPoint, PlotPoints, Points, Polygon, Text, VLine,
};
use kitest_scope::{ComplexPoint, Expectation, PoleZeroTrace, Region};
use serde_json::{Value as Json, json};

use super::{si, snap};

const POLE_COLOR: Color32 = Color32::from_rgb(239, 83, 80);
const ZERO_COLOR: Color32 = Color32::from_rgb(129, 199, 132);
const CLOSED_LOOP_COLOR: Color32 = Color32::from_rgb(79, 195, 247);

/// One pole or zero on show, with its trace's name.
#[derive(Clone, Copy)]
struct Root<'t> {
    trace: &'t str,
    kind: &'static str,
    color: Color32,
    at: ComplexPoint,
}

/// An interactive 2D complex s-plane view showing open-loop poles (`×`),
/// open-loop zeros (`○`), and closed-loop poles (`◆`) in Hz (`s / 2π`).
pub struct PzView {
    traces: Vec<PoleZeroTrace>,
    expectations: Vec<Expectation>,
    show_poles: bool,
    show_zeros: bool,
    show_closed_loop: bool,
    bounds: Option<PlotBounds>,
    needs_fit: bool,
}

impl PzView {
    pub fn new(
        traces: Vec<PoleZeroTrace>,
        expectations: Vec<Expectation>,
    ) -> Self {
        Self {
            traces,
            expectations,
            show_poles: true,
            show_zeros: true,
            show_closed_loop: true,
            bounds: None,
            needs_fit: true,
        }
    }

    /// Re-fits the complex plane viewport on the next frame.
    pub fn fit(&mut self, shown: &[bool]) {
        self.bounds = Some(compute_bounds(
            &self.traces,
            shown,
            self.show_poles,
            self.show_zeros,
            self.show_closed_loop,
        ));
        self.needs_fit = true;
    }

    /// Replaces the displayed pole-zero data while preserving visibility toggles.
    pub fn replace(&mut self, next: Self, shown: &[bool], refit: bool) {
        self.traces = next.traces;
        self.expectations = next.expectations;
        if refit {
            self.fit(shown);
        }
    }

    /// Appends another run's traces and expectations (for multi-corner overlays).
    pub fn append(&mut self, next: Self) {
        self.traces.extend(next.traces);
        self.expectations.extend(next.expectations);
    }

    /// Tags every trace name with a corner suffix.
    pub fn name_run(&mut self, suffix: &str) {
        if suffix.is_empty() {
            return;
        }
        for trace in &mut self.traces {
            trace.name = format!("{}{suffix}", trace.name);
        }
        for exp in &mut self.expectations {
            exp.trace = format!("{}{suffix}", exp.trace);
        }
    }

    /// One-line summary for the scope's status bar.
    pub fn status(&self) -> String {
        let poles: usize = self.traces.iter().map(|t| t.poles.len()).sum();
        let zeros: usize = self.traces.iter().map(|t| t.zeros.len()).sum();
        let cl: usize =
            self.traces.iter().map(|t| t.closed_loop_poles.len()).sum();
        format!(
            "pole-zero (s-plane): {poles} pole(s), {zeros} zero(s), {cl} closed-loop pole(s)"
        )
    }

    /// JSON state summary for `kitest-scope ctl state` and `query`.
    pub fn state(&self, shown: &[bool]) -> Json {
        let items: Vec<Json> = self
            .traces
            .iter()
            .enumerate()
            .filter(|(i, _)| shown.get(*i).copied().unwrap_or(true))
            .map(|(_, trace)| {
                json!({
                    "trace": trace.name,
                    "poles_hz": trace.poles.iter().map(point_json).collect::<Vec<_>>(),
                    "zeros_hz": trace.zeros.iter().map(point_json).collect::<Vec<_>>(),
                    "closed_loop_poles_hz": trace.closed_loop_poles.iter().map(point_json).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({
            "kind": "pole_zero",
            "traces": items,
            "expectations": self.expectations.iter().map(|e| json!({
                "trace": e.trace,
                "passed": e.passed,
                "message": e.message,
            })).collect::<Vec<_>>(),
        })
    }

    /// CSV export of all shown poles, zeros, and closed-loop poles.
    pub fn csv(&self, shown: &[bool]) -> String {
        let mut out =
            String::from("trace,kind,re_hz,im_hz,natural_hz,damping_ratio\n");
        for (idx, trace) in self.traces.iter().enumerate() {
            if !shown.get(idx).copied().unwrap_or(true) {
                continue;
            }
            for (kind, list) in [
                ("pole", &trace.poles),
                ("zero", &trace.zeros),
                ("closed_loop_pole", &trace.closed_loop_poles),
            ] {
                for p in list {
                    let (f0, zeta) = natural(*p);
                    let _ = writeln!(
                        out,
                        "{},{kind},{},{},{f0},{zeta}",
                        trace.name, p.re, p.im
                    );
                }
            }
        }
        out
    }

    /// The poles and zeros on show, by trace and then by kind.
    fn roots<'t>(
        &'t self,
        shown: &'t [bool],
    ) -> impl Iterator<Item = Root<'t>> {
        let visible = move |index: usize| shown.get(index).copied();
        self.traces
            .iter()
            .enumerate()
            .filter(move |(index, _)| visible(*index).unwrap_or(true))
            .flat_map(|(_, trace)| {
                [
                    ("OL pole (×)", POLE_COLOR, self.show_poles, &trace.poles),
                    ("OL zero (○)", ZERO_COLOR, self.show_zeros, &trace.zeros),
                    (
                        "CL pole",
                        CLOSED_LOOP_COLOR,
                        self.show_closed_loop,
                        &trace.closed_loop_poles,
                    ),
                ]
                .into_iter()
                .filter(|&(_, _, enabled, _)| enabled)
                .flat_map(move |(kind, color, _, points)| {
                    points.iter().map(move |&at| Root {
                        trace: &trace.name,
                        kind,
                        color,
                        at,
                    })
                })
            })
    }

    /// Renders the 2D complex s-plane view into `ui`.
    pub fn show(&mut self, ui: &mut egui::Ui, shown: &[bool]) {
        // 1. Expectation verdicts strip (PASS / FAIL).
        for exp in &self.expectations {
            let visible = self.traces.iter().enumerate().any(|(i, t)| {
                t.name == exp.trace && shown.get(i).copied().unwrap_or(true)
            });
            if !visible {
                continue;
            }
            let (badge, color) = if exp.passed {
                ("PASS", Color32::GREEN)
            } else {
                ("FAIL", Color32::RED)
            };
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(color, badge);
                ui.label(format!("{}: {}", exp.trace, exp.message));
            });
        }

        // 2. Controls strip: visibility toggles & fit button.
        let mut changed_vis = false;
        ui.horizontal(|ui| {
            changed_vis |= ui
                .checkbox(
                    &mut self.show_poles,
                    egui::RichText::new("Open-loop poles (×)")
                        .color(POLE_COLOR),
                )
                .changed();
            changed_vis |= ui
                .checkbox(
                    &mut self.show_zeros,
                    egui::RichText::new("Open-loop zeros (○)")
                        .color(ZERO_COLOR),
                )
                .changed();
            changed_vis |= ui
                .checkbox(
                    &mut self.show_closed_loop,
                    egui::RichText::new("Closed-loop poles (CL)")
                        .color(CLOSED_LOOP_COLOR),
                )
                .changed();
            if ui.button("Fit").clicked() {
                self.fit(shown);
            }
        });
        if changed_vis {
            self.fit(shown);
        }

        // Determine any required minimum damping ratio from attached expectations.
        let min_damping =
            self.expectations.iter().find_map(|exp| match exp.region {
                Region::Stability { min_damping } => min_damping,
                _ => None,
            });

        let plot_height = (ui.available_height() - 165.0).max(200.0);
        let bounds = self.bounds.unwrap_or_else(|| {
            compute_bounds(
                &self.traces,
                shown,
                self.show_poles,
                self.show_zeros,
                self.show_closed_loop,
            )
        });

        let x_axis = AxisHints::new_x().label("Real axis  σ / 2π").formatter(
            |mark, range| {
                let mag = range.start().abs().max(range.end().abs());
                si::format(mark.value, mark.step_size, mag, "Hz")
            },
        );
        let y_axis = AxisHints::new_y().label("Imag axis  jω / 2π").formatter(
            |mark, range| {
                let mag = range.start().abs().max(range.end().abs());
                si::format(mark.value, mark.step_size, mag, "Hz")
            },
        );

        let resp = Plot::new("kitest_pz_plane")
            .height(plot_height)
            .custom_x_axes(vec![x_axis])
            .custom_y_axes(vec![y_axis])
            .allow_boxed_zoom(true)
            .show_x(false)
            .show_y(false)
            .show(ui, |plot_ui| {
                if self.needs_fit {
                    plot_ui.set_plot_bounds(bounds);
                    self.needs_fit = false;
                }
                let cur = plot_ui.plot_bounds();
                let x_min = cur.min()[0];
                let x_max = cur.max()[0];
                let y_min = cur.min()[1];
                let y_max = cur.max()[1];
                let r_max = x_min
                    .abs()
                    .max(x_max.abs())
                    .max(y_min.abs())
                    .max(y_max.abs())
                    * 1.5;

                // Unstable Right-Half Plane shading (sigma > 0).
                if x_max > 0.0 {
                    plot_ui.polygon(
                        Polygon::new(
                            "",
                            PlotPoints::new(vec![
                                [0.0, y_min],
                                [x_max, y_min],
                                [x_max, y_max],
                                [0.0, y_max],
                            ]),
                        )
                        .stroke(Stroke::NONE)
                        .fill_color(
                            Color32::from_rgb(220, 65, 65).gamma_multiply(0.12),
                        ),
                    );
                }

                // Optional keep-out damping wedge (zeta < min_damping in LHP).
                if let Some(zeta) = min_damping
                    && zeta > 0.0
                    && zeta < 1.0
                {
                    let ang = zeta.acos();
                    let dx = -r_max * ang.cos();
                    let dy = r_max * ang.sin();
                    let wedge_fill =
                        Color32::from_rgb(230, 120, 40).gamma_multiply(0.10);
                    let wedge_col = Color32::from_rgb(230, 140, 50);
                    for sign in [1.0, -1.0] {
                        plot_ui.polygon(
                            Polygon::new(
                                "",
                                PlotPoints::new(vec![
                                    [0.0, 0.0],
                                    [dx, sign * dy],
                                    [0.0, sign * r_max],
                                ]),
                            )
                            .stroke(Stroke::new(1.0, wedge_col))
                            .style(LineStyle::dashed_dense())
                            .fill_color(wedge_fill),
                        );
                    }
                    let label_r =
                        (x_min.abs().min(y_max.abs()) * 0.65).max(1.0);
                    plot_ui.text(
                        Text::new(
                            "",
                            PlotPoint::new(
                                -label_r * ang.cos(),
                                label_r * ang.sin(),
                            ),
                            format!("min ζ = {zeta:.2}"),
                        )
                        .color(wedge_col)
                        .anchor(Align2::RIGHT_BOTTOM),
                    );
                }

                // Reference damping ray (zeta = 0.707 at ±45°), skipped when
                // min_damping already draws a boundary right on top of it.
                let show_ref_ray = min_damping.is_none_or(|z| {
                    (z - std::f64::consts::FRAC_1_SQRT_2).abs() > 0.05
                });
                if show_ref_ray {
                    let d45 = r_max * std::f64::consts::FRAC_1_SQRT_2;
                    let ray_col = Color32::from_gray(120).gamma_multiply(0.5);
                    for sign in [-1.0, 1.0] {
                        plot_ui.line(
                            Line::new(
                                "",
                                PlotPoints::new(vec![
                                    [0.0, 0.0],
                                    [-d45, sign * d45],
                                ]),
                            )
                            .color(ray_col)
                            .style(LineStyle::dashed_dense()),
                        );
                    }
                    let label_r =
                        (x_min.abs().min(y_max.abs()) * 0.65).max(1.0);
                    let p45 = label_r * std::f64::consts::FRAC_1_SQRT_2;
                    plot_ui.text(
                        Text::new("", PlotPoint::new(-p45, p45), "ζ = 0.707")
                            .color(ray_col)
                            .anchor(Align2::RIGHT_BOTTOM),
                    );
                }

                // Real & imaginary axes.
                plot_ui.hline(
                    HLine::new("", 0.0)
                        .color(Color32::from_gray(130).gamma_multiply(0.6)),
                );
                plot_ui.vline(
                    VLine::new("", 0.0)
                        .color(Color32::from_rgb(239, 83, 80))
                        .style(LineStyle::dashed_dense())
                        .width(1.5),
                );

                // Plot poles, zeros, and closed-loop poles for every shown trace.

                let x_span = (x_max - x_min).max(1.0);
                let y_span = (y_max - y_min).max(1.0);
                let mut placed: Vec<(f64, f64)> = Vec::new();
                let mut place_label =
                    |plot_ui: &mut egui_plot::PlotUi<'_>,
                     x: f64,
                     base_y: f64,
                     step_y: f64,
                     text: String,
                     col: Color32,
                     anchor: Align2| {
                        let mut y = base_y;
                        for _ in 0..6 {
                            let collides = placed.iter().any(|&(px, py)| {
                                (px - x).abs() < 0.10 * x_span
                                    && (py - y).abs() < 0.045 * y_span
                            });
                            if !collides {
                                break;
                            }
                            y += step_y;
                        }
                        placed.push((x, y));
                        plot_ui.text(
                            Text::new("", PlotPoint::new(x, y), text)
                                .color(col)
                                .anchor(anchor),
                        );
                    };

                for (idx, trace) in self.traces.iter().enumerate() {
                    if !shown.get(idx).copied().unwrap_or(true) {
                        continue;
                    }
                    if self.show_poles && !trace.poles.is_empty() {
                        let pts: Vec<[f64; 2]> =
                            trace.poles.iter().map(|p| [p.re, p.im]).collect();
                        plot_ui.points(
                            Points::new(format!("{} poles", trace.name), pts)
                                .shape(MarkerShape::Cross)
                                .radius(7.0)
                                .color(POLE_COLOR),
                        );
                        for p in &trace.poles {
                            place_label(
                                plot_ui,
                                p.re,
                                p.im + 0.035 * y_span,
                                0.055 * y_span,
                                format_root("p", *p),
                                POLE_COLOR,
                                Align2::CENTER_BOTTOM,
                            );
                        }
                    }
                    if self.show_zeros && !trace.zeros.is_empty() {
                        let pts: Vec<[f64; 2]> =
                            trace.zeros.iter().map(|z| [z.re, z.im]).collect();
                        plot_ui.points(
                            Points::new(format!("{} zeros", trace.name), pts)
                                .shape(MarkerShape::Circle)
                                .filled(false)
                                .radius(6.5)
                                .color(ZERO_COLOR),
                        );
                        for z in &trace.zeros {
                            place_label(
                                plot_ui,
                                z.re,
                                z.im - 0.035 * y_span,
                                -0.055 * y_span,
                                format_root("z", *z),
                                ZERO_COLOR,
                                Align2::CENTER_TOP,
                            );
                        }
                    }
                    if self.show_closed_loop
                        && !trace.closed_loop_poles.is_empty()
                    {
                        let pts: Vec<[f64; 2]> = trace
                            .closed_loop_poles
                            .iter()
                            .map(|p| [p.re, p.im])
                            .collect();
                        plot_ui.points(
                            Points::new(
                                format!("{} closed-loop", trace.name),
                                pts,
                            )
                            .shape(MarkerShape::Diamond)
                            .radius(6.5)
                            .color(CLOSED_LOOP_COLOR),
                        );
                        for p in &trace.closed_loop_poles {
                            place_label(
                                plot_ui,
                                p.re,
                                p.im + 0.04 * y_span,
                                0.055 * y_span,
                                format_root("CL", *p),
                                CLOSED_LOOP_COLOR,
                                Align2::CENTER_BOTTOM,
                            );
                        }
                    }
                }

                let (pointer, reach) = snap::pointer(plot_ui)?;
                let root = snap::nearest(
                    self.roots(shown),
                    |root| [root.at.re, root.at.im],
                    pointer,
                    reach,
                );
                let [re, im] =
                    root.map_or(pointer, |root| [root.at.re, root.at.im]);
                let marker = Color32::from_gray(140);
                plot_ui.vline(VLine::new("", re).color(marker));
                plot_ui.hline(HLine::new("", im).color(marker));
                if root.is_some() {
                    plot_ui.points(
                        Points::new("", [re, im])
                            .color(Color32::WHITE)
                            .radius(snap::MARKER),
                    );
                }
                Some((root, ComplexPoint { re, im }))
            });

        if let Some((root, at)) = resp.inner
            && let Some(pointer) = ui.ctx().pointer_latest_pos()
        {
            readout(ui, pointer, root, at);
        }

        if resp.response.double_clicked() {
            self.fit(shown);
        }

        // 3. Compact root readout table below the s-plane.
        ui.separator();
        egui::ScrollArea::vertical()
            .max_height(155.0)
            .show(ui, |ui| {
                egui::Grid::new("pz_roots_table")
                    .striped(true)
                    .spacing([14.0, 2.0])
                    .show(ui, |ui| {
                        ui.strong("Trace");
                        ui.strong("Kind");
                        ui.strong("σ / 2π");
                        ui.strong("jω / 2π");
                        ui.strong("f₀");
                        ui.strong("ζ");
                        ui.end_row();
                        for root in self.roots(shown) {
                            let (natural, damping) = natural(root.at);
                            ui.label(root.trace);
                            ui.colored_label(root.color, root.kind);
                            ui.label(fmt_hz(root.at.re));
                            ui.label(fmt_hz(root.at.im));
                            ui.label(fmt_hz(natural));
                            ui.label(format!("{damping:.3}"));
                            ui.end_row();
                        }
                    });
            });
    }
}

/// Shows `at`, and the pole or zero there if it is one, beside `pointer`.
fn readout(
    ui: &egui::Ui,
    pointer: egui::Pos2,
    root: Option<Root<'_>>,
    at: ComplexPoint,
) {
    egui::Area::new(egui::Id::new("pz_readout"))
        .order(egui::Order::Foreground)
        .interactable(false)
        .fixed_pos(pointer + egui::vec2(16.0, 16.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                if let Some(root) = root {
                    ui.colored_label(
                        root.color,
                        format!("{} {}", root.trace, root.kind),
                    );
                }
                egui::Grid::new("pz_readout_values").num_columns(2).show(
                    ui,
                    |ui| {
                        let (natural, damping) = natural(at);
                        for (name, value) in [
                            ("σ / 2π", fmt_hz(at.re)),
                            ("jω / 2π", fmt_hz(at.im)),
                            ("f₀", fmt_hz(natural)),
                            ("ζ", format!("{damping:.3}")),
                        ] {
                            ui.weak(name);
                            ui.label(value);
                            ui.end_row();
                        }
                    },
                );
            });
        });
}

/// The natural frequency of a root at `at`, in Hz, and its damping ratio.
fn natural(at: ComplexPoint) -> (f64, f64) {
    let root = kitest_measure::ComplexHz::new(at.re, at.im);
    (root.natural_hz(), root.damping_ratio())
}

fn fmt_hz(val: f64) -> String {
    let mag = val.abs().max(1.0);
    si::format(val, mag / 200.0, mag, "Hz")
}

fn format_root(tag: &str, p: ComplexPoint) -> String {
    if p.im.abs() < 1e-3 * p.re.abs().max(1.0) {
        format!("{tag}: {}", fmt_hz(p.re))
    } else {
        let sign = if p.im >= 0.0 { "+" } else { "-" };
        format!("{tag}: {} {sign} j{}", fmt_hz(p.re), fmt_hz(p.im.abs()))
    }
}

fn point_json(p: &ComplexPoint) -> Json {
    let (f0, zeta) = natural(*p);
    json!({
        "re": p.re,
        "im": p.im,
        "natural_hz": f0,
        "damping_ratio": zeta,
    })
}

fn compute_bounds(
    traces: &[PoleZeroTrace],
    shown: &[bool],
    show_poles: bool,
    show_zeros: bool,
    show_closed_loop: bool,
) -> PlotBounds {
    let mut x_min = 0.0_f64;
    let mut x_max = 0.0_f64;
    let mut y_abs = 0.0_f64;
    let mut any = false;

    for (idx, trace) in traces.iter().enumerate() {
        if !shown.get(idx).copied().unwrap_or(true) {
            continue;
        }
        let lists: [(bool, &[ComplexPoint]); 3] = [
            (show_poles, &trace.poles),
            (show_zeros, &trace.zeros),
            (show_closed_loop, &trace.closed_loop_poles),
        ];
        for (enabled, list) in lists {
            if !enabled {
                continue;
            }
            for p in list {
                x_min = x_min.min(p.re);
                x_max = x_max.max(p.re);
                y_abs = y_abs.max(p.im.abs());
                any = true;
            }
        }
    }
    if !any {
        return PlotBounds::from_min_max([-100.0, -50.0], [20.0, 50.0]);
    }
    let span = (x_max - x_min).max(y_abs).max(1.0);
    let pad_x = 0.18 * span;
    let y_lim = y_abs.max(0.45 * span) * 1.25;
    PlotBounds::from_min_max(
        [x_min - pad_x, -y_lim],
        [(x_max + pad_x).max(0.12 * span), y_lim],
    )
}
