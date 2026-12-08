//! # H2GP Telemetry Dashboard — Main Application Entry Point
//!
//! Provides the primary desktop application lifecycle, asynchronous data reception
//! via `std::sync::mpsc`, anomaly detection logic, and the immediate-mode rendering loop
//! using `eframe` / `egui`.

mod anomaly;
mod config;
mod datamanager;
mod demo;
mod display;
mod error;
mod logger;
mod protocol;
mod report;
mod serial;
mod ui;

use config::AppConfig;
use display::{DisplayPrecisionMode, MetricDisplayState};
use eframe::egui;
use protocol::TelemetrySample;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;
use ui::{ChartTab, FanMode};

/// Current connection status of the telemetry feed.
#[derive(Debug, Clone, PartialEq)]
pub enum ConnectionState {
    /// No live data feed or simulation is running.
    Disconnected,
    /// Actively receiving live telemetry over the serial port.
    Live { since: Instant },
    /// Replaying recorded telemetry in Demo Mode.
    DemoMode { since: Instant },
    /// An error occurred on the communications channel.
    Error(String),
}

impl ConnectionState {
    /// Returns true if either live telemetry or demo simulation is active.
    pub fn is_connected(&self) -> bool {
        matches!(
            self,
            ConnectionState::Live { .. } | ConnectionState::DemoMode { .. }
        )
    }

    /// Returns a human-readable badge label and theme color for the UI toolbar.
    pub fn status_text(&self) -> (String, egui::Color32) {
        match self {
            ConnectionState::Disconnected => (
                "● DISCONNECTED".to_string(),
                egui::Color32::from_rgb(200, 60, 60),
            ),
            ConnectionState::Live { since } => {
                let elapsed = since.elapsed().as_secs();
                let m = elapsed / 60;
                let s = elapsed % 60;
                (
                    format!("● LIVE [{:02}:{:02}]", m, s),
                    egui::Color32::from_rgb(0, 220, 100),
                )
            }
            ConnectionState::DemoMode { since } => {
                let elapsed = since.elapsed().as_secs();
                let m = elapsed / 60;
                let s = elapsed % 60;
                (
                    format!("● DEMO [{:02}:{:02}]", m, s),
                    egui::Color32::from_rgb(80, 170, 255),
                )
            }
            ConnectionState::Error(err) => (
                format!("● ERROR: {}", err),
                egui::Color32::from_rgb(255, 120, 40),
            ),
        }
    }
}

/// Overall live operational health status of the vehicle telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemHealthStatus {
    /// All parameters are within safe nominal thresholds (Green).
    Nominal,
    /// One or more parameters have breached minor warning thresholds (Yellow).
    Warning,
    /// One or more parameters have breached critical high-risk safety thresholds (Red).
    Critical,
}

impl SystemHealthStatus {
    /// Formatted status badge title, subtitle, and color palette for UI rendering.
    pub fn badge_info(&self) -> (&'static str, &'static str, egui::Color32, egui::Color32) {
        match self {
            SystemHealthStatus::Nominal => (
                "● BEZ ANOMÁLIÍ",
                "Všechny systémy nominální",
                egui::Color32::from_rgb(0, 220, 100), // Bright green
                egui::Color32::from_rgb(12, 38, 20),  // Dark green frame fill
            ),
            SystemHealthStatus::Warning => (
                "VAROVÁNÍ (MINOR)",
                "Zvýšené zatížení / teplota",
                egui::Color32::from_rgb(255, 205, 40), // Bright amber/yellow
                egui::Color32::from_rgb(45, 36, 8),    // Dark amber frame fill
            ),
            SystemHealthStatus::Critical => (
                "KRITICKÉ RIZIKO",
                "Nadproud / Pokles / Zkrat",
                egui::Color32::from_rgb(255, 75, 75), // Bright red
                egui::Color32::from_rgb(50, 14, 14),  // Dark red frame fill
            ),
        }
    }
}

/// A stored anomaly record in the UI history FIFO queue.
#[derive(Debug, Clone, PartialEq)]
pub struct AnomalyRecord {
    pub timestamp_ms: u32,
    pub severity: anomaly::AnomalySeverity,
    pub ui_text: String,
}

/// The primary state container for the H2GP telemetry dashboard.
///
/// Holds the active communication channels, recent incoming telemetry samples,
/// the circular buffer manager (`DataManager`), UI configuration parameters,
/// and a bounded FIFO queue of recent anomaly alerts.
pub struct TelemetryApp {
    /// Active application configuration loaded from `config.toml` or defaults.
    pub config: AppConfig,
    /// Channel receiver for incoming telemetry samples from the serial or demo worker threads.
    pub rx: Receiver<TelemetrySample>,
    /// Cloning sender handle passed to newly spawned worker threads (serial or demo).
    pub telemetry_tx: Sender<TelemetrySample>,
    /// Optional uplink command sender for transmitting JSON commands to the car MCU.
    pub cmd_tx: Option<Sender<String>>,
    /// Shared cancellation flag allowing graceful shutdown of running background threads.
    pub shutdown_signal: Option<Arc<AtomicBool>>,
    /// The most recent main channel telemetry sample received from the car.
    pub latest_sample: Option<TelemetrySample>,
    /// The most recent auxiliary telemetry sample (external temps, flags, fan duty).
    pub latest_aux: Option<protocol::Rev3AuxData>,
    /// In-memory historical buffer manager with min/max tracking and moving averages.
    pub data_manager: datamanager::DataManager,
    /// Currently configured serial port name (e.g., "COM3" or "/dev/ttyUSB0").
    pub port_name: String,
    /// Current connection status of the telemetry feed.
    pub connection_state: ConnectionState,

    /// Handle to the currently running worker thread (serial or demo) for graceful join on disconnect.
    pub worker_handle: Option<std::thread::JoinHandle<()>>,

    /// Selected fan operational mode (`Auto`, `Manual`, or `Off`).
    pub fan_mode: FanMode,
    /// Manual fan duty cycle percentage (0–100%).
    pub fan_duty: i32,
    /// Three-letter driver identifier code sent to the onboard matrix display.
    pub driver_code: String,

    /// Active telemetry parameter tab rendered in the history chart.
    pub chart_tab: ChartTab,
    /// Time window width in seconds displayed on the horizontal axis of the chart.
    pub chart_window: f64,

    /// Total count of valid telemetry packets decoded during the session.
    pub packet_count: u32,
    /// Toggle flag controlling visibility of the bottom diagnostics & raw packet panel.
    pub show_diagnostics: bool,

    /// List of auto-detected serial ports currently present on the system.
    pub available_ports: Vec<String>,
    /// Pauses additions to the historical data manager buffer for visual inspection.
    pub is_paused: bool,
    /// Measured incoming packet rate in packets per second (Hz).
    pub pps: f64,
    /// Packet counter used to calculate `pps` over 1-second rolling windows.
    pub pps_counter: u32,
    /// Timestamp of the last PPS calculation.
    pub last_pps_update: Instant,
    /// Optional transient toast notification showing the status of screenshots (message, display_until).
    pub screenshot_toast: Option<(String, Instant)>,

    /// Bounded FIFO queue of formatted anomaly alert records for the UI.
    pub recent_anomalies: VecDeque<AnomalyRecord>,

    /// Current live overall health status evaluated from the latest incoming telemetry sample.
    pub health_status: SystemHealthStatus,

    /// Flag requesting the history chart to reset its viewport and restore auto-following of live incoming samples.
    pub recenter_chart: bool,
    /// Pending zoom factor to apply to the chart bounds (zoom in > 1.0, zoom out < 1.0).
    pub pending_zoom_factor: Option<f32>,

    /// Flag indicating whether the interactive post-race analytics report modal dialog is open.
    pub show_report_modal: bool,
    /// Cached post-race session report displayed inside the modal dialog.
    pub active_report: Option<report::SessionReport>,
    /// Optional transient toast notification for report exports (message, display_until).
    pub report_toast: Option<(String, Instant)>,

    /// Active numeric rounding / unit-scaling preset (`Race` vs `Detail`).
    pub precision_mode: DisplayPrecisionMode,
    /// Smoothed and cadence-throttled display state for steady race numeric readouts.
    pub display_state: MetricDisplayState,
    /// Optional transient status badge for the latest uplink command ACK/timeout (`(message, ok, display_until)`).
    pub control_ack_status: Option<(String, bool, Instant)>,
}

impl Default for TelemetryApp {
    fn default() -> Self {
        let config = AppConfig::load_or_default("config.toml");
        let (telemetry_tx, rx) = mpsc::channel();
        let buffer_cap = config.buffer_capacity;
        let sma_window = config.sma_window;
        let default_port = config.default_port.clone();
        let fan_duty = config.default_fan_duty;
        let driver_code = config.default_driver_code.clone();
        let chart_window = config.default_chart_window_s;
        let anom_cap = config.anomaly_queue_capacity;
        let precision_mode = if config.compact_race_display {
            DisplayPrecisionMode::Race
        } else {
            DisplayPrecisionMode::Detail
        };
        let available_ports = serial::detect_available_ports();

        // If configured port is not found or empty, choose the first detected port if any
        let port_name = if !available_ports.is_empty()
            && (!available_ports.contains(&default_port) || default_port.is_empty())
        {
            available_ports[0].clone()
        } else {
            default_port
        };

        Self {
            config,
            rx,
            telemetry_tx,
            cmd_tx: None,
            shutdown_signal: None,
            latest_sample: None,
            latest_aux: None,
            data_manager: datamanager::DataManager::new(buffer_cap, sma_window),
            port_name,
            connection_state: ConnectionState::Disconnected,
            worker_handle: None,
            fan_mode: FanMode::Auto,
            fan_duty,
            driver_code,
            chart_tab: ChartTab::Voltage,
            chart_window,
            packet_count: 0,
            show_diagnostics: false,
            available_ports,
            is_paused: false,
            pps: 0.0,
            pps_counter: 0,
            last_pps_update: Instant::now(),
            screenshot_toast: None,
            recent_anomalies: VecDeque::with_capacity(anom_cap),
            health_status: SystemHealthStatus::Nominal,
            recenter_chart: false,
            pending_zoom_factor: None,
            show_report_modal: false,
            active_report: None,
            report_toast: None,
            precision_mode,
            display_state: MetricDisplayState::new(),
            control_ack_status: None,
        }
    }
}

impl TelemetryApp {
    /// Signals the currently running worker thread (serial or demo) to terminate cleanly.
    pub fn stop_worker(&mut self) {
        if let Some(signal) = self.shutdown_signal.take() {
            signal.store(false, Ordering::Relaxed);
        }
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
    }

    /// Starts live serial telemetry acquisition using the currently selected `port_name`.
    pub fn start_live(&mut self) {
        self.stop_worker();
        self.display_state.reset();
        let running = Arc::new(AtomicBool::new(true));
        self.shutdown_signal = Some(running.clone());
        self.connection_state = ConnectionState::Live {
            since: Instant::now(),
        };
        let (cmd_tx, cmd_rx) = mpsc::channel();
        self.cmd_tx = Some(cmd_tx);
        self.worker_handle = Some(serial::start_serial_thread(
            self.port_name.clone(),
            self.config.serial_baud_rate,
            self.telemetry_tx.clone(),
            cmd_rx,
            running,
        ));
    }

    /// Starts replaying recorded historical telemetry from `data.csv`.
    pub fn start_demo(&mut self) {
        self.stop_worker();
        self.display_state.reset();
        let running = Arc::new(AtomicBool::new(true));
        self.shutdown_signal = Some(running.clone());
        self.connection_state = ConnectionState::DemoMode {
            since: Instant::now(),
        };
        self.worker_handle = Some(demo::start_demo_thread(
            "data/data.csv",
            self.telemetry_tx.clone(),
            running,
            self.config.demo_interval_ms,
        ));
    }

    /// Disconnects any active communication threads and resets PPS and health status.
    pub fn disconnect(&mut self) {
        self.stop_worker();
        self.display_state.reset();
        self.connection_state = ConnectionState::Disconnected;
        self.pps = 0.0;
        self.pps_counter = 0;
        self.health_status = SystemHealthStatus::Nominal;
        self.control_ack_status = None;
    }

    /// Formats and stores a transient status badge for a binary `CONTROL_ACK` (`Kind = 45`) frame.
    pub fn apply_control_ack(&mut self, ack: protocol::ControlAckData) {
        let msg = if ack.applied {
            format!(
                "✓ {} OK · {:.1} ms ({}×)",
                ack.kind_label(),
                ack.roundtrip_ms(),
                ack.attempts
            )
        } else {
            format!("✗ {} TIMEOUT ({}×)", ack.kind_label(), ack.attempts)
        };
        self.control_ack_status = Some((
            msg,
            ack.applied,
            Instant::now() + std::time::Duration::from_secs(6),
        ));
    }

    /// Toggles the pause state of graph data streaming.
    pub fn toggle_pause(&mut self) {
        self.is_paused = !self.is_paused;
    }

    /// Toggles between `Race` (rounded/auto-scaled) and `Detail` (raw thousandths) display modes.
    pub fn toggle_precision_mode(&mut self) {
        self.precision_mode = self.precision_mode.toggle();
        if let Some(sample) = &self.latest_sample {
            self.display_state.force_publish_raw(sample, Instant::now());
        }
    }

    /// Resets the history chart viewport to auto-bounds, restoring live rolling stream tracking.
    pub fn recenter_chart(&mut self) {
        self.recenter_chart = true;
    }

    /// Requests a zoom modification on the history chart bounds.
    pub fn zoom_chart(&mut self, factor: f32) {
        self.pending_zoom_factor = Some(factor);
    }

    /// Computes a post-race analytics report from recorded telemetry and opens the in-app modal dialog.
    pub fn open_report_modal(&mut self) {
        let duration_s = match self.connection_state {
            ConnectionState::Live { since } | ConnectionState::DemoMode { since } => {
                since.elapsed().as_secs_f64()
            }
            ConnectionState::Disconnected | ConnectionState::Error(_) => {
                if let (Some(first), Some(last)) = (
                    self.data_manager.history().first(),
                    self.data_manager.history().last(),
                ) {
                    if last.timestamp_ms > first.timestamp_ms {
                        f64::from(last.timestamp_ms - first.timestamp_ms) / 1000.0
                    } else {
                        0.0
                    }
                } else {
                    0.0
                }
            }
        };

        let anomalies_slice = self.recent_anomalies.make_contiguous();
        let report = report::SessionReport::from_telemetry(
            self.data_manager.history(),
            anomalies_slice,
            duration_s,
            self.pps,
        );
        self.active_report = Some(report);
        self.show_report_modal = true;
    }

    /// Logs an anomaly event both to the persistent file and to the UI FIFO alert queue.
    fn record_anomaly(&mut self, anom: &anomaly::Anomaly) {
        logger::log_anomaly(
            anom.timestamp_ms,
            &format!("[{}] {}", anom.severity.tag_prefix(), anom.value_str),
            anom.cause,
            "anomalies.log",
        );

        let log_str = anom.format_ui();
        if self.recent_anomalies.len() >= self.config.anomaly_queue_capacity {
            self.recent_anomalies.pop_front();
        }
        self.recent_anomalies.push_back(AnomalyRecord {
            timestamp_ms: anom.timestamp_ms,
            severity: anom.severity,
            ui_text: log_str,
        });
    }
}

impl Drop for TelemetryApp {
    fn drop(&mut self) {
        self.stop_worker();
    }
}

impl eframe::App for TelemetryApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Handle keyboard shortcuts when focus is not inside an active text input widget
        if !ctx.wants_keyboard_input() {
            ctx.input(|i| {
                if i.key_pressed(egui::Key::Num1) {
                    self.chart_tab = ChartTab::Voltage;
                    self.recenter_chart();
                } else if i.key_pressed(egui::Key::Num2) {
                    self.chart_tab = ChartTab::Current;
                    self.recenter_chart();
                } else if i.key_pressed(egui::Key::Num3) {
                    self.chart_tab = ChartTab::Power;
                    self.recenter_chart();
                } else if i.key_pressed(egui::Key::Num4) {
                    self.chart_tab = ChartTab::Energy;
                    self.recenter_chart();
                } else if i.key_pressed(egui::Key::Space) {
                    self.toggle_pause();
                } else if i.key_pressed(egui::Key::R) {
                    self.recenter_chart();
                } else if i.key_pressed(egui::Key::M) {
                    self.toggle_precision_mode();
                } else if i.key_pressed(egui::Key::C) {
                    if self.connection_state.is_connected() {
                        self.disconnect();
                    } else {
                        self.start_live();
                    }
                } else if i.key_pressed(egui::Key::D) {
                    if matches!(self.connection_state, ConnectionState::DemoMode { .. }) {
                        self.disconnect();
                    } else {
                        self.start_demo();
                    }
                } else if i.key_pressed(egui::Key::P) {
                    if self.show_report_modal {
                        self.show_report_modal = false;
                    } else {
                        self.open_report_modal();
                    }
                } else if i.key_pressed(egui::Key::Escape) && self.show_report_modal {
                    self.show_report_modal = false;
                }
            });
        }

        // Process incoming screenshot events from egui without cloning the full raw event queue
        let screenshot_img = ctx.input(|i| {
            i.raw.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(Arc::clone(image)),
                _ => None,
            })
        });
        if let Some(image) = screenshot_img {
            let width = image.size[0] as u32;
            let height = image.size[1] as u32;
            let mut raw_bytes = Vec::with_capacity((width * height * 4) as usize);
            for pixel in &image.pixels {
                raw_bytes.extend_from_slice(&pixel.to_array());
            }
            if let Some(rgba_img) = image::RgbaImage::from_raw(width, height, raw_bytes) {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let filename = format!("screenshot_{}.png", ts);
                match rgba_img.save(&filename) {
                    Ok(()) => {
                        println!("[screenshot] Successfully saved to {}", filename);
                        self.screenshot_toast = Some((
                            format!("Snímek uložen: {}", filename),
                            Instant::now() + std::time::Duration::from_secs(4),
                        ));
                    }
                    Err(e) => {
                        eprintln!("[screenshot] Failed to save {}: {}", filename, e);
                        self.screenshot_toast = Some((
                            format!("Chyba ukládání: {}", e),
                            Instant::now() + std::time::Duration::from_secs(4),
                        ));
                    }
                }
            }
        }

        while let Ok(sample) = self.rx.try_recv() {
            if let Some(ack) = sample.control_ack {
                self.apply_control_ack(ack);
                if !sample.has_channel_data && !sample.has_rev3_aux {
                    continue;
                }
            }

            self.packet_count += 1;
            self.pps_counter += 1;

            // Evaluate configured anomaly rules via the standalone anomaly engine
            let detected = anomaly::detect_anomalies(&sample, &self.config);
            let mut highest_severity = None;
            for anom in &detected {
                match anom.severity {
                    anomaly::AnomalySeverity::Critical => {
                        highest_severity = Some(SystemHealthStatus::Critical);
                    }
                    anomaly::AnomalySeverity::Warning => {
                        if highest_severity.is_none() {
                            highest_severity = Some(SystemHealthStatus::Warning);
                        }
                    }
                }
                self.record_anomaly(anom);
            }
            self.health_status = highest_severity.unwrap_or(SystemHealthStatus::Nominal);
            let is_critical = matches!(highest_severity, Some(SystemHealthStatus::Critical));

            if sample.has_rev3_aux {
                self.latest_aux = Some(sample.rev3_aux);
            }

            if sample.has_channel_data {
                if !self.is_paused {
                    self.data_manager.add_data(sample.clone());
                }

                if self.connection_state == ConnectionState::Disconnected {
                    self.connection_state = ConnectionState::Live {
                        since: Instant::now(),
                    };
                }

                self.display_state
                    .push_sample(&sample, is_critical, &self.config, Instant::now());
                self.latest_sample = Some(sample);
            }
        }

        // Update rolling packets-per-second (PPS) metric every 1.0 second
        let elapsed_s = self.last_pps_update.elapsed().as_secs_f64();
        if elapsed_s >= 1.0 {
            if self.connection_state.is_connected() {
                self.pps = self.pps_counter as f64 / elapsed_s;
            } else {
                self.pps = 0.0;
            }
            self.pps_counter = 0;
            self.last_pps_update = Instant::now();
        }

        // Clear expired screenshot toast notification
        if let Some((_, expire_time)) = &self.screenshot_toast {
            if Instant::now() > *expire_time {
                self.screenshot_toast = None;
            }
        }

        // Clear expired report toast notification
        if let Some((_, expire_time)) = &self.report_toast {
            if Instant::now() > *expire_time {
                self.report_toast = None;
            }
        }

        // Clear expired control ACK status badge
        if let Some((_, _, expire_time)) = &self.control_ack_status {
            if Instant::now() > *expire_time {
                self.control_ack_status = None;
            }
        }

        ui::render_dashboard(self, ctx);
        ctx.request_repaint_after(std::time::Duration::from_millis(
            self.config.ui_refresh_interval_ms,
        ));
    }
}

fn main() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 720.0]),
        ..Default::default()
    };

    eframe::run_native(
        "H2Gp Telemetry Dashboard",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.window_fill = egui::Color32::from_rgb(10, 10, 10);
            visuals.panel_fill = egui::Color32::from_rgb(10, 10, 10);
            visuals.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(18, 18, 18);
            cc.egui_ctx.set_visuals(visuals);

            Ok(Box::<TelemetryApp>::default())
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_state_is_connected_checks() {
        assert!(!ConnectionState::Disconnected.is_connected());
        assert!(!ConnectionState::Error("failed".into()).is_connected());
        assert!(ConnectionState::Live {
            since: Instant::now()
        }
        .is_connected());
        assert!(ConnectionState::DemoMode {
            since: Instant::now()
        }
        .is_connected());
    }

    #[test]
    fn connection_state_status_text_formatting() {
        let (text, _) = ConnectionState::Disconnected.status_text();
        assert!(text.contains("DISCONNECTED"));

        let (live_text, _) = (ConnectionState::Live {
            since: Instant::now(),
        })
        .status_text();
        assert!(live_text.contains("LIVE"));

        let (demo_text, _) = (ConnectionState::DemoMode {
            since: Instant::now(),
        })
        .status_text();
        assert!(demo_text.contains("DEMO"));

        let (err_text, _) = (ConnectionState::Error("Port busy".into())).status_text();
        assert!(err_text.contains("Port busy"));
    }

    #[test]
    fn telemetry_app_toggle_pause() {
        let mut app = TelemetryApp::default();
        assert!(!app.is_paused);
        app.toggle_pause();
        assert!(app.is_paused);
        app.toggle_pause();
        assert!(!app.is_paused);
    }

    #[test]
    fn telemetry_app_disconnect_resets_pps_and_state() {
        let mut app = TelemetryApp::default();
        app.connection_state = ConnectionState::Live {
            since: Instant::now(),
        };
        app.pps = 25.0;
        app.pps_counter = 10;

        app.disconnect();

        assert_eq!(app.connection_state, ConnectionState::Disconnected);
        assert_eq!(app.pps, 0.0);
        assert_eq!(app.pps_counter, 0);
    }

    #[test]
    fn anomaly_queue_bounded_capacity() {
        struct CleanupGuard(&'static str);
        impl Drop for CleanupGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0);
            }
        }
        let _guard = CleanupGuard("anomalies.log");

        let mut app = TelemetryApp::default();
        let cap = app.config.anomaly_queue_capacity;

        for i in 0..(cap + 5) {
            let anom = anomaly::Anomaly {
                timestamp_ms: i as u32 * 100,
                kind: anomaly::AnomalyKind::BattOvercurrent,
                severity: anomaly::AnomalySeverity::Critical,
                value_str: format!("{} A", i),
                cause: "overcurrent",
            };
            app.record_anomaly(&anom);
        }

        assert_eq!(app.recent_anomalies.len(), cap);
        // The last element should be the latest anomaly
        let last = app.recent_anomalies.back().unwrap();
        assert!(last.ui_text.contains("BATT OVERCURRENT"));
        assert_eq!(last.severity, anomaly::AnomalySeverity::Critical);
    }

    #[test]
    fn telemetry_app_recenter_chart() {
        let mut app = TelemetryApp::default();
        assert!(!app.recenter_chart);
        app.recenter_chart();
        assert!(app.recenter_chart);
    }

    #[test]
    fn telemetry_app_zoom_chart() {
        let mut app = TelemetryApp::default();
        assert!(app.pending_zoom_factor.is_none());
        app.zoom_chart(1.5);
        assert_eq!(app.pending_zoom_factor, Some(1.5));
    }

    #[test]
    fn system_health_status_badges() {
        let (title, _, text_col, _) = SystemHealthStatus::Nominal.badge_info();
        assert!(title.contains("BEZ ANOMÁLIÍ"));
        assert_eq!(text_col, egui::Color32::from_rgb(0, 220, 100));

        let (title, _, text_col, _) = SystemHealthStatus::Warning.badge_info();
        assert!(title.contains("VAROVÁNÍ"));
        assert_eq!(text_col, egui::Color32::from_rgb(255, 205, 40));

        let (title, _, text_col, _) = SystemHealthStatus::Critical.badge_info();
        assert!(title.contains("KRITICKÉ"));
        assert_eq!(text_col, egui::Color32::from_rgb(255, 75, 75));
    }

    #[test]
    fn telemetry_app_open_report_modal() {
        let mut app = TelemetryApp::default();
        assert!(!app.show_report_modal);
        assert!(app.active_report.is_none());

        app.open_report_modal();

        assert!(app.show_report_modal);
        assert!(app.active_report.is_some());
        let rep = app.active_report.as_ref().unwrap();
        assert_eq!(rep.total_samples, 0);
    }

    #[test]
    fn telemetry_app_toggle_precision_mode() {
        let mut app = TelemetryApp::default();
        assert_eq!(app.precision_mode, DisplayPrecisionMode::Race);
        app.toggle_precision_mode();
        assert_eq!(app.precision_mode, DisplayPrecisionMode::Detail);
        app.toggle_precision_mode();
        assert_eq!(app.precision_mode, DisplayPrecisionMode::Race);
    }

    #[test]
    fn control_ack_status_formats_ok_and_timeout() {
        let mut app = TelemetryApp::default();
        assert!(app.control_ack_status.is_none());

        app.apply_control_ack(protocol::ControlAckData {
            cmd_id: 1,
            cmd_kind: 1,
            applied: true,
            status: 0,
            attempts: 1,
            roundtrip_us: 12_000,
        });
        let (msg, ok, _) = app.control_ack_status.as_ref().expect("OK badge set");
        assert!(ok);
        assert!(msg.contains("FAN OK"));
        assert!(msg.contains("12.0 ms"));
        assert!(msg.contains("1×"));

        app.apply_control_ack(protocol::ControlAckData {
            cmd_id: 2,
            cmd_kind: 2,
            applied: false,
            status: 1,
            attempts: 6,
            roundtrip_us: 210_000,
        });
        let (msg, ok, _) = app.control_ack_status.as_ref().expect("Timeout badge set");
        assert!(!ok);
        assert!(msg.contains("SIGN TIMEOUT"));
        assert!(msg.contains("6×"));
    }
}
