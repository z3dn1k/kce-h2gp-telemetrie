//! # Immediate-Mode User Interface & Visualization (`egui`)
//!
//! Renders the live telemetry dashboard at ~30 FPS:
//! - **Top Toolbar**: Port selection, connection management, demo mode trigger, summary export.
//! - **Central Panel**: Dual-column live metrics comparing Battery/Capacitor Bank vs. Hydrogen Fuel Cell.
//! - **Real-time Chart**: Rolling history plots for Voltage, Current, Power, and Energy with selectable time windows.
//! - **Side Panel**: Bounded live anomaly log for rapid pit-crew situational awareness.
//! - **Bottom Panels**: Running averages, power-mix indicator, cooling fan controls, and raw packet diagnostics.

use crate::config::AppConfig;
use crate::display::{self, DisplayPrecisionMode};
use crate::protocol::ChannelData;
use crate::serial;
use crate::TelemetryApp;
use eframe::egui;
use serde_json::json;

/// Selectable measurement channels displayed on the real-time history plot.
#[derive(PartialEq, Clone, Copy)]
pub enum ChartTab {
    /// Bus voltage curves for both channels in Volts (V).
    Voltage,
    /// Current draw curves for both channels in Amperes (A).
    Current,
    /// Instantaneous power curves in Watts (W).
    Power,
    /// Cumulative electrical energy curves in Joules (J).
    Energy,
}

/// Commanded operational mode for the vehicle cooling fan subsystem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FanMode {
    /// Onboard microcontroller automatically regulates fan duty based on temperature probes.
    Auto,
    /// Driver/pit-crew manually commands fixed PWM duty percentage (0–100%).
    Manual,
    /// Cooling fan is explicitly disabled.
    Off,
}

impl FanMode {
    /// Returns the lowercase protocol string sent to the MCU in JSON commands.
    pub fn as_str(self) -> &'static str {
        match self {
            FanMode::Auto => "auto",
            FanMode::Manual => "manual",
            FanMode::Off => "off",
        }
    }
}

impl std::fmt::Display for FanMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FanMode::Auto => write!(f, "AUTO"),
            FanMode::Manual => write!(f, "MANUAL"),
            FanMode::Off => write!(f, "OFF"),
        }
    }
}

struct MetricCellSpec<'a> {
    title: &'a str,
    val_str: String,
    unit: &'a str,
    sub_text: String,
    sub_text_2: String,
    title_color: egui::Color32,
    value_color: egui::Color32,
    val_size: f32,
    unit_size: f32,
}

/// Renders a single metric block inside a fixed, clipped rectangle so digits never push neighbors.
fn render_metric_cell(ui: &mut egui::Ui, rect: egui::Rect, spec: &MetricCellSpec<'_>) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        ui.vertical(|ui| {
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(spec.title)
                        .color(spec.title_color)
                        .size(10.0)
                        .strong(),
                )
                .truncate(),
            );

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&spec.val_str)
                            .color(spec.value_color)
                            .monospace()
                            .strong()
                            .size(spec.val_size),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(spec.unit)
                            .color(egui::Color32::from_gray(120))
                            .monospace()
                            .size(spec.unit_size),
                    )
                    .truncate(),
                );
            });

            if !spec.sub_text.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&spec.sub_text)
                            .color(egui::Color32::from_gray(100))
                            .monospace()
                            .size(10.0),
                    )
                    .truncate(),
                );
            }
            if !spec.sub_text_2.is_empty() {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&spec.sub_text_2)
                            .color(egui::Color32::from_gray(85))
                            .monospace()
                            .size(10.0),
                    )
                    .truncate(),
                );
            }
        });
    });
}

/// Renders one channel column (`BATT / CBANK` or `FUEL CELL`) inside a fixed `col_rect`
/// with pixel-aligned 2x3 metric cells so the center divider can never shift.
#[allow(clippy::too_many_arguments)]
fn render_channel_column(
    ui: &mut egui::Ui,
    col_rect: egui::Rect,
    title: &str,
    accent_color: egui::Color32,
    state_label: &str,
    state_color: egui::Color32,
    ch: ChannelData,
    v_mm: (f64, f64),
    i_mm: (f64, f64),
    p_mm: (f64, f64),
    mode: DisplayPrecisionMode,
    cfg: &AppConfig,
    is_batt: bool,
    cell_width: f32,
    col_gap: f32,
    header_h: f32,
    row1_h: f32,
    row2_h: f32,
    row_gap: f32,
    primary_val_size: f32,
    secondary_val_size: f32,
    unit_size_primary: f32,
    unit_size_secondary: f32,
) {
    let header_rect =
        egui::Rect::from_min_size(col_rect.min, egui::vec2(col_rect.width(), header_h));
    ui.scope_builder(egui::UiBuilder::new().max_rect(header_rect), |ui| {
        ui.set_clip_rect(header_rect.intersect(ui.clip_rect()));
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("●").color(accent_color));
            ui.label(
                egui::RichText::new(title)
                    .color(egui::Color32::WHITE)
                    .size(15.0)
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("● {}", state_label))
                            .color(state_color)
                            .size(11.0)
                            .strong(),
                    )
                    .truncate(),
                );
            });
        });
    });

    let v_color = if is_batt {
        egui::Color32::WHITE
    } else {
        display::fc_voltage_color(ch.v, cfg)
    };
    let i_color = if is_batt {
        display::batt_current_color(ch.i, cfg)
    } else {
        egui::Color32::WHITE
    };
    let t_color = if is_batt {
        display::batt_temp_color(ch.t, cfg)
    } else {
        egui::Color32::WHITE
    };

    let (e_str, e_unit) = display::format_energy(ch.e, mode);
    let (ah_str, ah_unit) = display::format_capacity(ch.ah, mode);

    let row1_cells = [
        MetricCellSpec {
            title: "NAPĚTÍ",
            val_str: display::format_voltage(ch.v, mode),
            unit: "V",
            sub_text: display::format_min_max(v_mm.0, v_mm.1, mode),
            sub_text_2: format!("SHUNT {:.0} mV", ch.sv_mv),
            title_color: accent_color,
            value_color: v_color,
            val_size: primary_val_size,
            unit_size: unit_size_primary,
        },
        MetricCellSpec {
            title: "PROUD",
            val_str: display::format_current(ch.i, mode),
            unit: "A",
            sub_text: display::format_min_max(i_mm.0, i_mm.1, mode),
            sub_text_2: String::new(),
            title_color: accent_color,
            value_color: i_color,
            val_size: primary_val_size,
            unit_size: unit_size_primary,
        },
        MetricCellSpec {
            title: "VÝKON",
            val_str: display::format_power(ch.p, mode),
            unit: "W",
            sub_text: display::format_min_max(p_mm.0, p_mm.1, mode),
            sub_text_2: String::new(),
            title_color: accent_color,
            value_color: egui::Color32::WHITE,
            val_size: primary_val_size,
            unit_size: unit_size_primary,
        },
    ];

    let row2_cells = [
        MetricCellSpec {
            title: "TEPLOTA",
            val_str: display::format_temp(ch.t),
            unit: "°C",
            sub_text: "INA228 DIE".to_string(),
            sub_text_2: String::new(),
            title_color: accent_color,
            value_color: t_color,
            val_size: secondary_val_size,
            unit_size: unit_size_secondary,
        },
        MetricCellSpec {
            title: "ENERGIE",
            val_str: e_str,
            unit: e_unit,
            sub_text: String::new(),
            sub_text_2: String::new(),
            title_color: accent_color,
            value_color: egui::Color32::WHITE,
            val_size: secondary_val_size,
            unit_size: unit_size_secondary,
        },
        MetricCellSpec {
            title: "KAPACITA",
            val_str: ah_str,
            unit: ah_unit,
            sub_text: String::new(),
            sub_text_2: String::new(),
            title_color: accent_color,
            value_color: egui::Color32::WHITE,
            val_size: secondary_val_size,
            unit_size: unit_size_secondary,
        },
    ];

    let row1_y = col_rect.min.y + header_h + 6.0;
    let row2_y = row1_y + row1_h + row_gap;

    for (idx, spec) in row1_cells.iter().enumerate() {
        let x = col_rect.min.x + (idx as f32) * (cell_width + col_gap);
        let cell_rect =
            egui::Rect::from_min_size(egui::pos2(x, row1_y), egui::vec2(cell_width, row1_h));
        render_metric_cell(ui, cell_rect, spec);
    }

    for (idx, spec) in row2_cells.iter().enumerate() {
        let x = col_rect.min.x + (idx as f32) * (cell_width + col_gap);
        let cell_rect =
            egui::Rect::from_min_size(egui::pos2(x, row2_y), egui::vec2(cell_width, row2_h));
        render_metric_cell(ui, cell_rect, spec);
    }
}

// Helper for the small footer stats in a fixed-width slot so footer items never jitter
fn render_mini_stat(ui: &mut egui::Ui, title: &str, val_str: String) {
    ui.allocate_ui_with_layout(
        egui::vec2(105.0, 32.0),
        egui::Layout::top_down(egui::Align::LEFT),
        |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(title)
                        .color(egui::Color32::from_gray(95))
                        .size(9.0),
                )
                .truncate(),
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(val_str)
                        .color(egui::Color32::LIGHT_GRAY)
                        .monospace()
                        .size(14.0)
                        .strong(),
                )
                .truncate(),
            );
        },
    );
}

/// Checks whether the user has manually zoomed or panned the history chart.
fn is_chart_zoomed(ctx: &egui::Context, recenter_flag: bool) -> bool {
    if recenter_flag {
        return false;
    }
    egui_plot::PlotMemory::load(ctx, egui::Id::new("history_plot"))
        .map(|m| !m.auto_bounds.x)
        .unwrap_or(false)
}

/// Primary dashboard layout and rendering function called every frame by `TelemetryApp::update`.
pub fn render_dashboard(app: &mut TelemetryApp, ctx: &egui::Context) {
    // 1. Top Toolbar (Minimalist)
    egui::TopBottomPanel::top("toolbar").frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(15, 15, 15)).inner_margin(8.0)).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("H2Gp KCE").color(egui::Color32::WHITE).size(14.0).strong());
            ui.add_space(15.0);

            ui.label(egui::RichText::new("PORT:").color(egui::Color32::from_gray(100)).size(10.0));
            if !app.available_ports.is_empty() {
                egui::ComboBox::from_id_salt("port_combo")
                    .selected_text(&app.port_name)
                    .show_ui(ui, |ui| {
                        for port in &app.available_ports {
                            ui.selectable_value(&mut app.port_name, port.clone(), port);
                        }
                    });
            } else {
                ui.add(egui::TextEdit::singleline(&mut app.port_name).desired_width(70.0));
            }

            if ui.small_button("↻").on_hover_text("Znovu vyhledat dostupné sériové porty (Rescan)").clicked() {
                app.available_ports = serial::detect_available_ports();
                if !app.available_ports.is_empty() && !app.available_ports.contains(&app.port_name) {
                    app.port_name = app.available_ports[0].clone();
                }
            }

            ui.add_space(5.0);

            if !app.connection_state.is_connected() {
                if ui.button("CONNECT (C)").on_hover_text("Připojit k sériovému portu [Klávesa C]").clicked() {
                    app.start_live();
                }

                if ui.button("DEMO (D)").on_hover_text("Spustit demo simulaci z data.csv [Klávesa D]").clicked() {
                    app.start_demo();
                }
            } else if ui.button("DISCONNECT (C)").on_hover_text("Odpojit aktivní spojení [Klávesa C]").clicked() {
                app.disconnect();
            }

            if app.is_paused {
                if ui.button(egui::RichText::new("▶ RESUME (Space)").color(egui::Color32::from_rgb(255, 215, 0)))
                    .on_hover_text("Obnovit aktualizaci grafu [Mezerník]")
                    .clicked()
                {
                    app.toggle_pause();
                }
            } else if ui.button("PAUSE (Space)").on_hover_text("Pozastavit aktualizaci grafu [Mezerník]").clicked() {
                app.toggle_pause();
            }

            if ui.button("SCREENSHOT").on_hover_text("Uložit snímek obrazovky do PNG").clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }

            if ui.button("REPORT (P)").on_hover_text("Zobrazit pozávodní analytický report a možnosti exportu [P]").clicked() {
                app.open_report_modal();
            }

            let mode_color = match app.precision_mode {
                DisplayPrecisionMode::Race => egui::Color32::from_rgb(0, 220, 180),
                DisplayPrecisionMode::Detail => egui::Color32::from_rgb(255, 205, 50),
            };
            if ui
                .button(
                    egui::RichText::new(format!("{} (M)", app.precision_mode.label()))
                        .color(mode_color)
                        .strong(),
                )
                .on_hover_text("Přepnout přesnost zobrazení: RACE (0.01) / DETAIL (0.001) [Klávesa M]")
                .clicked()
            {
                app.toggle_precision_mode();
            }

            ui.add_space(15.0);
            let (status_text, status_color) = app.connection_state.status_text();
            ui.label(egui::RichText::new(status_text).color(status_color).size(12.0).strong());

            if app.connection_state.is_connected() {
                ui.add_space(10.0);
                let (pps_col, pps_txt) = if app.pps >= 10.0 {
                    (egui::Color32::from_rgb(0, 220, 100), format!("{:.0} PPS", app.pps))
                } else if app.pps > 0.0 {
                    (egui::Color32::from_rgb(255, 180, 50), format!("{:.0} PPS", app.pps))
                } else {
                    (egui::Color32::from_rgb(220, 60, 60), "0 PPS".to_string())
                };
                ui.label(egui::RichText::new(pps_txt).color(pps_col).size(11.0).monospace().strong());
            }

            if let Some((msg, _)) = &app.screenshot_toast {
                ui.add_space(10.0);
                ui.label(egui::RichText::new(msg).color(egui::Color32::from_rgb(0, 255, 180)).strong().size(11.0));
            }

            if let Some((msg, _)) = &app.report_toast {
                ui.add_space(10.0);
                ui.label(egui::RichText::new(msg).color(egui::Color32::from_rgb(0, 210, 255)).strong().size(11.0));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new("[1-4 Grafy | Space Pauza | R Recenter | M Přesnost | P Report | C Spojení | D Demo]").color(egui::Color32::from_gray(80)).size(10.0));
            });
        });
    });

    // 2. Diagnostics & Raw Data Footer (Absolute Bottom)
    if app.show_diagnostics {
        egui::TopBottomPanel::bottom("diagnostics").frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(5, 5, 5)).inner_margin(6.0)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(sample) = &app.latest_sample {
                    let rx_str = format!(
                        r#"RX {{"BATT":{{"V":{:>5.2},"I":{:>6.2},"P":{:>6.2},"E":{:>6.1},"ah":{:>6.4},"t":{:>4.1},"sv_mv":{:>5.0}}}, "FC":{{"V":{:>5.2},"I":{:>6.2},"P":{:>6.2},"E":{:>6.1},"ah":{:>6.4},"t":{:>4.1},"sv_mv":{:>5.0}}}}}"#,
                        sample.batt.v, sample.batt.i, sample.batt.p, sample.batt.e, sample.batt.ah, sample.batt.t, sample.batt.sv_mv,
                        sample.fc.v, sample.fc.i, sample.fc.p, sample.fc.e, sample.fc.ah, sample.fc.t, sample.fc.sv_mv
                    );
                    ui.label(egui::RichText::new(rx_str).color(egui::Color32::WHITE).size(12.0).monospace());
                }

                if let Some(aux) = &app.latest_aux {
                    let aux_str = format!("AUX REV3 {} | T[{:>5.1}/{:>5.1}/{:>5.1}/{:>5.1}] | MAX {:>5.1}C | F:{:>3}% | FLG:{:>3}",
                        aux.sensor_count, aux.temperature_c[0], aux.temperature_c[1], aux.temperature_c[2], aux.temperature_c[3],
                        aux.max_temperature_c, aux.fan_duty_percent, aux.flags
                    );
                    ui.label(egui::RichText::new(aux_str).color(egui::Color32::WHITE).size(12.0).monospace());
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(format!("PKT: {:>6}", app.packet_count)).color(egui::Color32::WHITE).size(12.0).monospace());
                });
            });
        });
    }

    // 3. Control Panel Footer
    egui::TopBottomPanel::bottom("controls")
        .frame(
            egui::Frame::NONE
                .fill(egui::Color32::from_rgb(12, 12, 12))
                .inner_margin(8.0),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("FAN")
                        .color(egui::Color32::from_gray(100))
                        .size(10.0),
                );
                egui::ComboBox::from_id_salt("fan_cb")
                    .selected_text(app.fan_mode.to_string())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.fan_mode, FanMode::Auto, "AUTO");
                        ui.selectable_value(&mut app.fan_mode, FanMode::Manual, "MANUAL");
                        ui.selectable_value(&mut app.fan_mode, FanMode::Off, "OFF");
                    });

                ui.add(egui::Slider::new(&mut app.fan_duty, 0..=100).suffix("%"));
                if ui.button("SEND").clicked() {
                    if let Some(tx) = &app.cmd_tx {
                        let cmd = match app.fan_mode {
                            FanMode::Manual => json!({
                                "cmd": "fan",
                                "mode": "manual",
                                "duty": app.fan_duty
                            })
                            .to_string(),
                            mode => json!({
                                "cmd": "fan",
                                "mode": mode.as_str()
                            })
                            .to_string(),
                        };
                        let _ = tx.send(cmd);
                    }
                }

                ui.add_space(20.0);
                ui.label(
                    egui::RichText::new("SIGN")
                        .color(egui::Color32::from_gray(100))
                        .size(10.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut app.driver_code)
                        .char_limit(3)
                        .desired_width(40.0),
                );
                if ui.button("SEND").clicked() {
                    if let Some(tx) = &app.cmd_tx {
                        let _ = tx.send(
                            json!({
                                "cmd": "sign",
                                "driver": app.driver_code.to_uppercase()
                            })
                            .to_string(),
                        );
                    }
                }

                if let Some((msg, ok, _)) = &app.control_ack_status {
                    ui.add_space(14.0);
                    let color = if *ok {
                        egui::Color32::from_rgb(0, 220, 120)
                    } else {
                        egui::Color32::from_rgb(255, 95, 70)
                    };
                    ui.label(
                        egui::RichText::new(msg)
                            .color(color)
                            .size(11.0)
                            .monospace()
                            .strong(),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.toggle_value(&mut app.show_diagnostics, "DIAGNOSTICS");
                });
            });
        });

    // 4. Mini Stats Row (Bottom)
    egui::TopBottomPanel::bottom("stats_row")
        .frame(
            egui::Frame::NONE
                .fill(egui::Color32::from_rgb(18, 18, 18))
                .inner_margin(12.0),
        )
        .show(ctx, |ui| {
            if let Some(sample) = &app.latest_sample {
                ui.horizontal(|ui| {
                    let batt_v_avg = app
                        .data_manager
                        .compute_batt_voltage_avg(app.config.sma_window);
                    let batt_i_avg = app
                        .data_manager
                        .compute_batt_current_avg(app.config.sma_window);
                    let fc_v_avg = app
                        .data_manager
                        .compute_fc_voltage_avg(app.config.sma_window);
                    let fc_i_avg = app
                        .data_manager
                        .compute_fc_current_avg(app.config.sma_window);

                    let (fc_e_str, fc_e_unit) =
                        display::format_energy(sample.fc.e, app.precision_mode);
                    let (batt_e_str, batt_e_unit) =
                        display::format_energy(sample.batt.e, app.precision_mode);

                    render_mini_stat(
                        ui,
                        "FC AVG V",
                        format!(
                            "{} V",
                            display::format_voltage(fc_v_avg, app.precision_mode)
                        ),
                    );
                    ui.add_space(16.0);
                    render_mini_stat(
                        ui,
                        "FC AVG I",
                        format!(
                            "{} A",
                            display::format_current(fc_i_avg, app.precision_mode)
                        ),
                    );
                    ui.add_space(16.0);
                    render_mini_stat(
                        ui,
                        "BATT AVG V",
                        format!(
                            "{} V",
                            display::format_voltage(batt_v_avg, app.precision_mode)
                        ),
                    );
                    ui.add_space(16.0);
                    render_mini_stat(
                        ui,
                        "BATT AVG I",
                        format!(
                            "{} A",
                            display::format_current(batt_i_avg, app.precision_mode)
                        ),
                    );
                    ui.add_space(16.0);
                    render_mini_stat(ui, "FC TOTAL E", format!("{} {}", fc_e_str, fc_e_unit));
                    ui.add_space(16.0);
                    render_mini_stat(
                        ui,
                        "BATT TOTAL E",
                        format!("{} {}", batt_e_str, batt_e_unit),
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let pos_fc = sample.fc.p.max(0.0);
                        let pos_batt = sample.batt.p.max(0.0);
                        let pos_total = pos_fc + pos_batt;
                        let fc_ratio = if pos_total > 0.001 {
                            (pos_fc / pos_total).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };

                        let progress = egui::ProgressBar::new(fc_ratio as f32)
                            .text(
                                egui::RichText::new(format!(
                                    "FC {:>3.0}% | BATT {:+.1} W",
                                    fc_ratio * 100.0,
                                    sample.batt.p
                                ))
                                .monospace(),
                            )
                            .fill(egui::Color32::from_rgb(50, 100, 150))
                            .desired_width(210.0);
                        ui.add(progress);
                        ui.label(
                            egui::RichText::new("POWER MIX")
                                .color(egui::Color32::from_gray(90))
                                .size(10.0),
                        );
                    });
                });
            } else {
                ui.label(
                    egui::RichText::new("Awaiting data...").color(egui::Color32::from_gray(100)),
                );
            }
        });

    // Live Anomaly Side Panel
    egui::SidePanel::right("anomaly_panel")
        .frame(
            egui::Frame::NONE
                .fill(egui::Color32::from_rgb(15, 15, 15))
                .inner_margin(12.0),
        )
        .resizable(true)
        .default_width(240.0)
        .min_width(180.0)
        .max_width(480.0)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new("STAV SYSTÉMU")
                    .color(egui::Color32::from_gray(140))
                    .size(10.0)
                    .strong(),
            );
            ui.add_space(4.0);

            // Overarching real-time vehicle health badge
            let (status_title, status_desc, text_color, bg_color) = app.health_status.badge_info();
            egui::Frame::NONE
                .fill(bg_color)
                .stroke(egui::Stroke::new(1.0_f32, text_color))
                .corner_radius(4.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(status_title)
                                .color(text_color)
                                .strong()
                                .size(12.0),
                        );
                        ui.label(
                            egui::RichText::new(status_desc)
                                .color(egui::Color32::from_gray(180))
                                .size(10.0),
                        );
                    });
                });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(8.0);

            ui.label(
                egui::RichText::new("HISTORIE ANOMÁLIÍ")
                    .color(egui::Color32::from_gray(140))
                    .size(10.0)
                    .strong(),
            );
            ui.add_space(6.0);

            if app.recent_anomalies.is_empty() {
                ui.label(
                    egui::RichText::new("Žádné zaznamenané anomálie.")
                        .color(egui::Color32::from_gray(100))
                        .size(11.0),
                );
            } else {
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for anom in &app.recent_anomalies {
                            let color = match anom.severity {
                                crate::anomaly::AnomalySeverity::Critical => {
                                    egui::Color32::from_rgb(255, 75, 75)
                                }
                                crate::anomaly::AnomalySeverity::Warning => {
                                    egui::Color32::from_rgb(255, 205, 50)
                                }
                            };
                            ui.label(
                                egui::RichText::new(&anom.ui_text)
                                    .color(color)
                                    .monospace()
                                    .size(11.0),
                            );
                            ui.add_space(4.0);
                        }
                    });
            }
        });

    // 5. Central Data Dashboard
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(egui::Color32::from_rgb(10, 10, 10)).inner_margin(12.0)).show(ctx, |ui| {
        if let Some(display_sample) = app
            .display_state
            .active_sample(app.latest_sample.as_ref(), app.precision_mode)
        {
            let batt_ch = display_sample.batt;
            let fc_ch = display_sample.fc;
            let aux_flags = app.latest_aux.map(|a| a.flags);
            let mode = app.precision_mode;

            let batt_v_mm = app.data_manager.batt_v_min_max();
            let batt_i_mm = app.data_manager.batt_i_min_max();
            let batt_p_mm = app.data_manager.batt_p_min_max();
            let fc_v_mm = app.data_manager.fc_v_min_max();
            let fc_i_mm = app.data_manager.fc_i_min_max();
            let fc_p_mm = app.data_manager.fc_p_min_max();

            let bg_frame = egui::Frame::NONE
                .fill(egui::Color32::from_rgb(15, 15, 15))
                .corner_radius(4.0)
                .inner_margin(12.0);

            bg_frame.show(ui, |ui| {
                let total_width = ui.available_width().max(320.0);
                let divider_width = 16.0_f32;
                let half_width = ((total_width - divider_width) * 0.5).floor().max(150.0);
                let col_gap = 8.0_f32;
                let cell_width = ((half_width - 2.0 * col_gap) / 3.0).max(48.0);

                let primary_val_size = (cell_width / 4.8).clamp(18.0, 34.0);
                let secondary_val_size = (cell_width / 5.5).clamp(16.0, 26.0);
                let unit_size_primary = (primary_val_size * 0.42).clamp(10.0, 14.0);
                let unit_size_secondary = (secondary_val_size * 0.48).clamp(10.0, 13.0);

                let header_h = 24.0_f32;
                let row1_h = primary_val_size + 46.0;
                let row2_h = secondary_val_size + 32.0;
                let row_gap = 8.0_f32;
                let card_height = header_h + 6.0 + row1_h + row_gap + row2_h;

                let (card_rect, _) =
                    ui.allocate_exact_size(egui::vec2(total_width, card_height), egui::Sense::hover());

                let left_rect = egui::Rect::from_min_size(
                    card_rect.min,
                    egui::vec2(half_width, card_height),
                );
                let divider_rect = egui::Rect::from_min_size(
                    egui::pos2(left_rect.max.x, card_rect.min.y),
                    egui::vec2(divider_width, card_height),
                );
                let right_rect = egui::Rect::from_min_size(
                    egui::pos2(divider_rect.max.x, card_rect.min.y),
                    egui::vec2(half_width, card_height),
                );

                let batt_color = egui::Color32::from_rgb(60, 180, 220);
                let fc_color = egui::Color32::from_rgb(220, 60, 60);

                // Fixed dual-colored middle bar painted at exact geometric center
                let div_cx = divider_rect.center().x;
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(div_cx - 3.0, divider_rect.min.y),
                        egui::vec2(2.0, divider_rect.height()),
                    ),
                    0.0,
                    batt_color,
                );
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(div_cx + 1.0, divider_rect.min.y),
                        egui::vec2(2.0, divider_rect.height()),
                    ),
                    0.0,
                    fc_color,
                );

                let (batt_state, batt_state_color) = if batt_ch.i > 0.5 {
                    ("VYBÍJENÍ", egui::Color32::from_rgb(220, 180, 50))
                } else if batt_ch.i < -0.2 {
                    ("NABÍJENÍ", egui::Color32::from_rgb(80, 200, 120))
                } else {
                    ("IDLE", egui::Color32::from_gray(100))
                };

                render_channel_column(
                    ui,
                    left_rect,
                    "BATT / CBANK",
                    batt_color,
                    batt_state,
                    batt_state_color,
                    batt_ch,
                    batt_v_mm,
                    batt_i_mm,
                    batt_p_mm,
                    mode,
                    &app.config,
                    true,
                    cell_width,
                    col_gap,
                    header_h,
                    row1_h,
                    row2_h,
                    row_gap,
                    primary_val_size,
                    secondary_val_size,
                    unit_size_primary,
                    unit_size_secondary,
                );

                let mut fc_state = "IDLE";
                let mut fc_state_color = egui::Color32::from_gray(100);
                if let Some(flags) = aux_flags {
                    if (flags & 0x01) != 0 {
                        fc_state = "SHORT (ZKRACOVÁNÍ)";
                        fc_state_color = fc_color;
                    } else if (flags & 0x02) != 0 {
                        fc_state = "PURGE (ODVOD)";
                        fc_state_color = egui::Color32::from_rgb(80, 180, 220);
                    }
                }

                render_channel_column(
                    ui,
                    right_rect,
                    "FUEL CELL",
                    fc_color,
                    fc_state,
                    fc_state_color,
                    fc_ch,
                    fc_v_mm,
                    fc_i_mm,
                    fc_p_mm,
                    mode,
                    &app.config,
                    false,
                    cell_width,
                    col_gap,
                    header_h,
                    row1_h,
                    row2_h,
                    row_gap,
                    primary_val_size,
                    secondary_val_size,
                    unit_size_primary,
                    unit_size_secondary,
                );
            });

            ui.add_space(12.0);

            // AUX Temperatures Row
            if let Some(aux) = &app.latest_aux {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("TEMP ČIDLO 1").color(egui::Color32::from_rgb(100, 180, 160)).size(10.0).strong());
                    ui.label(egui::RichText::new(format!("{} °C", display::format_temp(aux.temperature_c[0]))).color(egui::Color32::LIGHT_GRAY).monospace().size(12.0));
                    ui.add_space(24.0);
                    ui.label(egui::RichText::new("TEMP ČIDLO 2").color(egui::Color32::from_rgb(100, 180, 160)).size(10.0).strong());
                    ui.label(egui::RichText::new(format!("{} °C", display::format_temp(aux.temperature_c[1]))).color(egui::Color32::LIGHT_GRAY).monospace().size(12.0));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format!("{} °C", display::format_temp(aux.max_temperature_c))).color(egui::Color32::LIGHT_GRAY).monospace().size(12.0));
                        ui.label(egui::RichText::new("MAX TEPLOTA").color(egui::Color32::from_gray(90)).size(10.0));
                    });
                });
                ui.add_space(5.0);
                ui.separator();
            }

            ui.add_space(10.0);

            let is_zoomed = is_chart_zoomed(ctx, app.recenter_chart);

            // Chart Navigation, Window & Zoom Toolbar
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("GRAPHS").color(egui::Color32::from_gray(120)).size(14.0).strong());
                ui.add_space(15.0);
                if ui.selectable_value(&mut app.chart_tab, ChartTab::Voltage, "[1] NAPĚTÍ (V)").clicked() {
                    app.recenter_chart();
                }
                if ui.selectable_value(&mut app.chart_tab, ChartTab::Current, "[2] PROUD (A)").clicked() {
                    app.recenter_chart();
                }
                if ui.selectable_value(&mut app.chart_tab, ChartTab::Power, "[3] VÝKON (W)").clicked() {
                    app.recenter_chart();
                }
                if ui.selectable_value(&mut app.chart_tab, ChartTab::Energy, "[4] ENERGIE (J)").clicked() {
                    app.recenter_chart();
                }

                if app.is_paused {
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new("⏸ POZASTAVENO [Mezerník]")
                            .color(egui::Color32::from_rgb(255, 200, 50))
                            .size(11.0)
                            .strong(),
                    );
                }

                ui.add_space(20.0);
                ui.label(egui::RichText::new("WINDOW:").color(egui::Color32::from_gray(120)).size(10.0).strong());
                if ui.selectable_value(&mut app.chart_window, 5.0, "5s").clicked() { app.recenter_chart(); }
                if ui.selectable_value(&mut app.chart_window, 10.0, "10s").clicked() { app.recenter_chart(); }
                if ui.selectable_value(&mut app.chart_window, 15.0, "15s").clicked() { app.recenter_chart(); }
                if ui.selectable_value(&mut app.chart_window, 30.0, "30s").clicked() { app.recenter_chart(); }
                if ui.selectable_value(&mut app.chart_window, 60.0, "60s").clicked() { app.recenter_chart(); }
                if ui.selectable_value(&mut app.chart_window, 120.0, "2m").clicked() { app.recenter_chart(); }

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(10.0);

                if is_zoomed {
                    ui.label(egui::RichText::new("ZOOM").color(egui::Color32::from_rgb(255, 200, 50)).size(11.0).strong());
                } else {
                    ui.label(egui::RichText::new("● LIVE").color(egui::Color32::from_rgb(0, 220, 100)).size(11.0).strong());
                }

                if ui.button(egui::RichText::new("ZOOM IN (+)").size(11.0))
                    .on_hover_text("Přiblížit graf k pozici kurzoru nebo středu (nebo použijte kolečko myši)")
                    .clicked()
                {
                    app.zoom_chart(1.4);
                }

                if ui.button(egui::RichText::new("ZOOM OUT (-)").size(11.0))
                    .on_hover_text("Oddálit graf od pozice kurzoru nebo středu (nebo použijte kolečko myši)")
                    .clicked()
                {
                    app.zoom_chart(0.71);
                }

                let recenter_btn = egui::Button::new(
                    egui::RichText::new("RECENTER")
                        .color(if is_zoomed { egui::Color32::from_rgb(80, 220, 255) } else { egui::Color32::WHITE })
                        .size(11.0)
                        .strong()
                );
                if ui.add(recenter_btn)
                    .on_hover_text("Vrátit se zpět na živý generovaný graf (Klávesa: R nebo dvojklik na graf)")
                    .clicked()
                {
                    app.recenter_chart();
                }
            });
            ui.add_space(5.0);

            // Extract data (reusing single is_zoomed check; light stride decimation only above 2000 points)
            let history = app.data_manager.history();
            let times = app.data_manager.time_labels();

            let start_idx = if is_zoomed {
                0
            } else {
                let latest_time = times.last().copied().unwrap_or(0.0);
                let time_threshold = latest_time - app.chart_window;
                times.partition_point(|&t| t < time_threshold)
            };

            let point_count = times.len().saturating_sub(start_idx);
            let stride = (point_count / 2000).max(1);
            let cap = point_count.div_ceil(stride);
            let mut batt_points = Vec::with_capacity(cap);
            let mut fc_points = Vec::with_capacity(cap);

            for i in (start_idx..times.len()).step_by(stride) {
                let t = times[i];
                let s = &history[i];

                let (b_val, f_val) = match app.chart_tab {
                    ChartTab::Voltage => (s.batt.v, s.fc.v),
                    ChartTab::Current => (s.batt.i, s.fc.i),
                    ChartTab::Power   => (s.batt.p, s.fc.p),
                    ChartTab::Energy  => (s.batt.e, s.fc.e),
                };
                batt_points.push([t, b_val]);
                fc_points.push([t, f_val]);
            }

            let y_axis_label = match app.chart_tab {
                ChartTab::Voltage => "NAPETI (V)",
                ChartTab::Current => "PROUD (A)",
                ChartTab::Power   => "VYKON (W)",
                ChartTab::Energy  => "ENERGIE (J)",
            };

            let mut plot = egui_plot::Plot::new("history_plot")
                .height(ui.available_height())
                .show_background(false)
                .show_axes([false, true])
                .legend(egui_plot::Legend::default())
                .allow_zoom(true)
                .allow_drag(true)
                .allow_scroll(true)
                .allow_boxed_zoom(true)
                .allow_double_click_reset(true)
                .coordinates_formatter(
                    egui_plot::Corner::LeftBottom,
                    egui_plot::CoordinatesFormatter::new(move |pt, _| {
                        format!("t = {:.1} s  |  {:.2}", pt.x, pt.y)
                    }),
                );

            if app.recenter_chart {
                plot = plot.reset();
                app.recenter_chart = false;
            }

            plot.show(ui, |plot_ui| {
                if let Some(factor) = app.pending_zoom_factor.take() {
                    if let Some(hover) = plot_ui.pointer_coordinate() {
                        plot_ui.zoom_bounds(egui::Vec2::splat(factor), hover);
                    } else {
                        let bounds = plot_ui.plot_bounds();
                        let center = egui_plot::PlotPoint::new(
                            (bounds.min()[0] + bounds.max()[0]) * 0.5,
                            (bounds.min()[1] + bounds.max()[1]) * 0.5,
                        );
                        plot_ui.zoom_bounds(egui::Vec2::splat(factor), center);
                    }
                }

                plot_ui.line(
                    egui_plot::Line::new(egui_plot::PlotPoints::new(batt_points))
                        .name(format!("BATT {}", y_axis_label))
                        .width(2.0_f32)
                        .color(egui::Color32::from_rgb(60, 180, 220))
                );
                plot_ui.line(
                    egui_plot::Line::new(egui_plot::PlotPoints::new(fc_points))
                        .name(format!("FC {}", y_axis_label))
                        .width(2.0_f32)
                        .color(egui::Color32::from_rgb(220, 60, 60))
                );
            });
        } else {
            ui.centered_and_justified(|ui| {
                ui.heading("Waiting for telemetry stream... Click CONNECT for COM port or DEMO MODE for testing.");
            });
        }
    });

    render_report_modal(app, ctx);
}

/// Renders an interactive modal window displaying comprehensive post-race analytics and export options.
fn render_report_modal(app: &mut TelemetryApp, ctx: &egui::Context) {
    if !app.show_report_modal {
        return;
    }

    let mut is_open = app.show_report_modal;
    let mut close_requested = false;
    let mut export_action: Option<(&'static str, String)> = None;

    egui::Window::new("ZÁVĚREČNÁ ANALÝZA JÍZDY (POST-RACE REPORT)")
        .open(&mut is_open)
        .collapsible(false)
        .resizable(true)
        .default_width(740.0)
        .default_height(580.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            if let Some(report) = &app.active_report {
                // Header info
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("H2GP RC Speciál")
                            .color(egui::Color32::from_rgb(0, 210, 255))
                            .strong()
                            .size(13.0),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!("Pilot: {}", app.driver_code))
                            .color(egui::Color32::WHITE)
                            .strong(),
                    );
                    ui.separator();
                    let m = (report.duration_s as u32) / 60;
                    let s = report.duration_s % 60.0;
                    ui.label(
                        egui::RichText::new(format!("Doba stintu: {:02}:{:04.1}", m, s))
                            .color(egui::Color32::from_gray(200)),
                    );
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!(
                            "{} vzorků ({:.1} PPS)",
                            report.total_samples, report.avg_pps
                        ))
                        .color(egui::Color32::from_gray(180)),
                    );
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                // 4 Metric Scorecards in 2 Columns
                ui.columns(2, |cols| {
                    // Column 1
                    cols[0].group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            egui::RichText::new("HYBRIDNÍ ENERGETICKÁ BILANCE")
                                .color(egui::Color32::from_rgb(0, 230, 118))
                                .size(11.0)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{:.1} %", report.fc_energy_ratio_pct))
                                    .color(egui::Color32::from_rgb(0, 230, 118))
                                    .size(22.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new("podíl palivového článku")
                                    .color(egui::Color32::from_gray(160))
                                    .size(11.0),
                            );
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "• Energie FC: {:.1} J | Baterie: {:.1} J",
                                report.fc_energy_j, report.batt_energy_j
                            ))
                            .color(egui::Color32::from_gray(180))
                            .size(11.0),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "• Celková spotřeba: {:.1} J (prům. {:.1} W)",
                                report.total_energy_j, report.avg_total_power_w
                            ))
                            .color(egui::Color32::from_gray(180))
                            .size(11.0),
                        );
                    });

                    cols[0].add_space(8.0);

                    cols[0].group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            egui::RichText::new("SKLIZEŇ REKUPERACE BRZDĚNÍM")
                                .color(egui::Color32::from_rgb(0, 210, 255))
                                .size(11.0)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("+{:.1} J", report.regen_energy_j))
                                    .color(egui::Color32::from_rgb(0, 210, 255))
                                    .size(22.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(format!("(+{:.4} Ah)", report.regen_ah))
                                    .color(egui::Color32::from_gray(160))
                                    .size(11.0),
                            );
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "• Špičkový brzdný proud: {:.2} A",
                                report.peak_regen_current_a
                            ))
                            .color(egui::Color32::from_gray(180))
                            .size(11.0),
                        );
                        ui.label(
                            egui::RichText::new("• Úspora energie generátorem před zatáčkami")
                                .color(egui::Color32::from_gray(140))
                                .size(10.0),
                        );
                    });

                    // Column 2
                    cols[1].group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            egui::RichText::new("PROUDOVÉ A VÝKONOVÉ EXTRÉMY")
                                .color(egui::Color32::from_rgb(255, 215, 0))
                                .size(11.0)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        let p_max = report.peak_batt_power_w.max(report.peak_fc_power_w);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{:.1} W", p_max))
                                    .color(egui::Color32::WHITE)
                                    .size(22.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new("špičkový příkon (P_max)")
                                    .color(egui::Color32::from_gray(160))
                                    .size(11.0),
                            );
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "• Max. proud: Batt {:.2} A | FC {:.2} A",
                                report.peak_batt_current_a, report.peak_fc_current_a
                            ))
                            .color(egui::Color32::from_gray(180))
                            .size(11.0),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "• Min. napětí FC pod zátěží: {:.2} V",
                                report.min_fc_voltage_v
                            ))
                            .color(egui::Color32::from_gray(180))
                            .size(11.0),
                        );
                    });

                    cols[1].add_space(8.0);

                    cols[1].group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            egui::RichText::new("TEPLOTNÍ A BEZPEČNOSTNÍ STAV")
                                .color(egui::Color32::from_rgb(255, 140, 0))
                                .size(11.0)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        let max_t = report.max_batt_temp_c.max(report.max_fc_temp_c);
                        let t_col = if max_t > 45.0 {
                            egui::Color32::from_rgb(255, 23, 68)
                        } else if max_t > 40.0 {
                            egui::Color32::from_rgb(255, 234, 0)
                        } else {
                            egui::Color32::from_rgb(0, 230, 118)
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{:.1} °C", max_t))
                                    .color(t_col)
                                    .size(22.0)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new("max. teplota článků")
                                    .color(egui::Color32::from_gray(160))
                                    .size(11.0),
                            );
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "• Teploty: Batt Max {:.1} °C | FC Max {:.1} °C",
                                report.max_batt_temp_c, report.max_fc_temp_c
                            ))
                            .color(egui::Color32::from_gray(180))
                            .size(11.0),
                        );
                        let incident_txt = if report.critical_count > 0 {
                            format!(
                                "{} kritických | {} varování",
                                report.critical_count, report.warning_count
                            )
                        } else if report.warning_count > 0 {
                            format!("{} varování", report.warning_count)
                        } else {
                            "0 anomálií — čistá jízda".to_string()
                        };
                        ui.label(
                            egui::RichText::new(format!("• Incidenty: {}", incident_txt))
                                .color(egui::Color32::from_gray(180))
                                .size(11.0),
                        );
                    });
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                // Incident List (Scrollable)
                ui.label(
                    egui::RichText::new(format!(
                        "PŘEHLED BEZPEČNOSTNÍCH INCIDENTŮ ({})",
                        report.incidents.len()
                    ))
                    .color(egui::Color32::from_gray(140))
                    .size(11.0)
                    .strong(),
                );
                ui.add_space(4.0);

                egui::ScrollArea::vertical()
                    .max_height(130.0)
                    .show(ui, |ui| {
                        if report.incidents.is_empty() {
                            ui.label(
                                egui::RichText::new(
                                    "Během stintu nebyly detekovány žádné anomálie.",
                                )
                                .color(egui::Color32::from_rgb(0, 230, 118))
                                .size(12.0),
                            );
                        } else {
                            for inc in &report.incidents {
                                let time_s = f64::from(inc.timestamp_ms) / 1000.0;
                                let m = (time_s as u32) / 60;
                                let s = time_s % 60.0;
                                let (color, tag) = match inc.severity {
                                    crate::anomaly::AnomalySeverity::Critical => {
                                        (egui::Color32::from_rgb(255, 60, 60), "[CRIT]")
                                    }
                                    crate::anomaly::AnomalySeverity::Warning => {
                                        (egui::Color32::from_rgb(255, 220, 0), "[WARN]")
                                    }
                                };

                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("[{:02}:{:04.1}]", m, s))
                                            .color(egui::Color32::from_gray(120))
                                            .monospace()
                                            .size(11.0),
                                    );
                                    ui.label(
                                        egui::RichText::new(tag).color(color).strong().size(11.0),
                                    );
                                    ui.label(
                                        egui::RichText::new(&inc.description)
                                            .color(color)
                                            .size(11.0),
                                    );
                                });
                            }
                        }
                    });

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(8.0);

                // Action Buttons at the bottom
                ui.horizontal(|ui| {
                    if ui
                        .button("ULOŽIT HTML")
                        .on_hover_text("Uložit grafický HTML dashboard do složky reports/")
                        .clicked()
                    {
                        let slug = crate::report::generate_timestamp_slug();
                        let (html_path, _) = crate::report::report_file_paths(&slug);
                        if let Err(e) = report.export_html(&app.driver_code, &html_path) {
                            export_action = Some(("error", format!("Chyba exportu: {}", e)));
                        } else {
                            export_action = Some((
                                "success",
                                format!("Report uložen do {}", html_path.display()),
                            ));
                        }
                    }

                    if ui
                        .button("ULOŽIT MARKDOWN")
                        .on_hover_text("Uložit přehledný Markdown report do složky reports/")
                        .clicked()
                    {
                        let slug = crate::report::generate_timestamp_slug();
                        let (_, md_path) = crate::report::report_file_paths(&slug);
                        if let Err(e) = report.export_markdown(&app.driver_code, &md_path) {
                            export_action = Some(("error", format!("Chyba exportu: {}", e)));
                        } else {
                            export_action = Some((
                                "success",
                                format!("Markdown uložen do {}", md_path.display()),
                            ));
                        }
                    }

                    if ui
                        .button("KOPÍROVAT")
                        .on_hover_text("Zkopírovat textový souhrn do schránky")
                        .clicked()
                    {
                        let clip = report.to_clipboard_text(&app.driver_code);
                        ctx.copy_text(clip);
                        export_action =
                            Some(("success", "Souhrn zkopírován do schránky".to_string()));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("ZAVŘÍT (Esc)").clicked() {
                            close_requested = true;
                        }
                    });
                });
            } else {
                ui.label("Žádná data pro report nejsou k dispozici.");
            }
        });

    if close_requested {
        is_open = false;
    }

    if let Some((kind, msg)) = export_action {
        if kind == "success" {
            println!("[report] {}", msg);
            app.report_toast = Some((
                msg,
                std::time::Instant::now() + std::time::Duration::from_secs(4),
            ));
        } else {
            eprintln!("[report] {}", msg);
            app.report_toast = Some((
                format!("Chyba: {}", msg),
                std::time::Instant::now() + std::time::Duration::from_secs(4),
            ));
        }
    }

    app.show_report_modal = is_open;
}
