//! # Race-Grade Display Formatting, Threshold Coloring & Cadence Smoothing
//!
//! Provides uniform numeric rounding (`RACE` vs `DETAIL` modes), unit auto-scaling,
//! anomaly-threshold color cues, and configurable cadence/EMA smoothing for the live
//! UI cards without altering raw telemetry, charts, anomaly detection, or CSV logs.

use crate::config::AppConfig;
use crate::protocol::{ChannelData, TelemetrySample};
use eframe::egui;
use std::time::{Duration, Instant};

/// Precision and unit-scaling preset for live telemetry numeric readouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayPrecisionMode {
    /// Clean race-track readability: fixed 2 decimals for V/A/W, 1 decimal for °C,
    /// auto-scaled energy (`J -> kJ -> MJ`) and capacity (`mAh -> Ah`), 5 Hz cadence + EMA.
    Race,
    /// Pit-lane diagnostic detail: raw 3 decimals for V/A/W, unscaled `J`/`Ah`, live updates.
    Detail,
}

impl DisplayPrecisionMode {
    /// Returns the short uppercase badge label shown in the toolbar.
    pub fn label(self) -> &'static str {
        match self {
            DisplayPrecisionMode::Race => "RACE",
            DisplayPrecisionMode::Detail => "DETAIL",
        }
    }

    /// Returns the opposite display precision mode.
    pub fn toggle(self) -> Self {
        match self {
            DisplayPrecisionMode::Race => DisplayPrecisionMode::Detail,
            DisplayPrecisionMode::Detail => DisplayPrecisionMode::Race,
        }
    }
}

/// Prevents `-0.00` or non-finite values from appearing on screen.
#[inline]
fn sanitize_zero(value: f64, eps: f64) -> f64 {
    if !value.is_finite() || value.abs() < eps {
        0.0
    } else {
        value
    }
}

/// Formats bus voltage in Volts (`0.01` in Race, `0.001` in Detail).
pub fn format_voltage(v: f64, mode: DisplayPrecisionMode) -> String {
    match mode {
        DisplayPrecisionMode::Race => format!("{:.2}", sanitize_zero(v, 0.005)),
        DisplayPrecisionMode::Detail => format!("{:.3}", sanitize_zero(v, 0.0005)),
    }
}

/// Formats channel current in Amperes (`0.01` in Race, `0.001` in Detail).
pub fn format_current(i: f64, mode: DisplayPrecisionMode) -> String {
    match mode {
        DisplayPrecisionMode::Race => format!("{:.2}", sanitize_zero(i, 0.005)),
        DisplayPrecisionMode::Detail => format!("{:.3}", sanitize_zero(i, 0.0005)),
    }
}

/// Formats instantaneous power in Watts (`0.01` in Race, `0.001` in Detail).
pub fn format_power(p: f64, mode: DisplayPrecisionMode) -> String {
    match mode {
        DisplayPrecisionMode::Race => format!("{:.2}", sanitize_zero(p, 0.005)),
        DisplayPrecisionMode::Detail => format!("{:.3}", sanitize_zero(p, 0.0005)),
    }
}

/// Formats temperature in °C (`0.1` precision) and hides the `-127.0` disconnected probe sentinel.
pub fn format_temp(t: f64) -> String {
    if !t.is_finite() || t <= -126.0 {
        "--".to_string()
    } else {
        format!("{:.1}", sanitize_zero(t, 0.05))
    }
}

/// Formats cumulative energy with automatic `J -> kJ -> MJ` scaling in Race mode.
pub fn format_energy(joules: f64, mode: DisplayPrecisionMode) -> (String, &'static str) {
    if !joules.is_finite() {
        return ("0".to_string(), "J");
    }
    match mode {
        DisplayPrecisionMode::Detail => (format!("{:.2}", sanitize_zero(joules, 0.005)), "J"),
        DisplayPrecisionMode::Race => {
            let abs = joules.abs();
            if abs >= 1_000_000.0 {
                (format!("{:.2}", joules / 1_000_000.0), "MJ")
            } else if abs >= 1_000.0 {
                (format!("{:.2}", joules / 1_000.0), "kJ")
            } else {
                (format!("{:.0}", sanitize_zero(joules, 0.5)), "J")
            }
        }
    }
}

/// Formats cumulative charge with automatic `mAh <-> Ah` scaling in Race mode.
pub fn format_capacity(ah: f64, mode: DisplayPrecisionMode) -> (String, &'static str) {
    if !ah.is_finite() {
        return ("0".to_string(), "mAh");
    }
    match mode {
        DisplayPrecisionMode::Detail => (format!("{:.4}", sanitize_zero(ah, 0.00005)), "Ah"),
        DisplayPrecisionMode::Race => {
            if ah.abs() < 1.0 {
                (format!("{:.0}", sanitize_zero(ah * 1000.0, 0.5)), "mAh")
            } else {
                (format!("{:.2}", sanitize_zero(ah, 0.005)), "Ah")
            }
        }
    }
}

/// Formats compact `min .. max` range strings matching the active precision mode.
pub fn format_min_max(min: f64, max: f64, mode: DisplayPrecisionMode) -> String {
    match mode {
        DisplayPrecisionMode::Race => {
            format!(
                "{:.2} .. {:.2}",
                sanitize_zero(min, 0.005),
                sanitize_zero(max, 0.005)
            )
        }
        DisplayPrecisionMode::Detail => {
            format!(
                "{:.3} .. {:.3}",
                sanitize_zero(min, 0.0005),
                sanitize_zero(max, 0.0005)
            )
        }
    }
}

/// Selects the readout color for battery current based on configured safety thresholds and regen.
pub fn batt_current_color(i: f64, cfg: &AppConfig) -> egui::Color32 {
    if i > cfg.anomaly_batt_overcurrent_a {
        egui::Color32::from_rgb(255, 75, 75)
    } else if i > cfg.anomaly_batt_warn_current_a {
        egui::Color32::from_rgb(255, 205, 50)
    } else if i < -0.2 {
        egui::Color32::from_rgb(80, 220, 130)
    } else {
        egui::Color32::WHITE
    }
}

/// Selects the readout color for fuel cell voltage based on starvation/sag thresholds.
pub fn fc_voltage_color(v: f64, cfg: &AppConfig) -> egui::Color32 {
    if v < cfg.anomaly_fc_vsag_v && v > cfg.anomaly_fc_min_v {
        egui::Color32::from_rgb(255, 75, 75)
    } else if v < cfg.anomaly_fc_warn_vsag_v && v >= cfg.anomaly_fc_vsag_v {
        egui::Color32::from_rgb(255, 205, 50)
    } else {
        egui::Color32::WHITE
    }
}

/// Selects the readout color for battery temperature based on thermal thresholds.
pub fn batt_temp_color(t: f64, cfg: &AppConfig) -> egui::Color32 {
    if t > cfg.anomaly_batt_overtemp_c {
        egui::Color32::from_rgb(255, 75, 75)
    } else if t > cfg.anomaly_batt_warn_temp_c {
        egui::Color32::from_rgb(255, 205, 50)
    } else {
        egui::Color32::WHITE
    }
}

/// Applies exponential moving average smoothing to instantaneous channel metrics while
/// forwarding cumulative energy (`e`) and charge (`ah`) directly without lag.
fn smooth_channel(prev: Option<ChannelData>, raw: ChannelData, alpha: f64) -> ChannelData {
    let Some(p) = prev else {
        return raw;
    };
    let lerp = |old: f64, new: f64| old + alpha * (new - old);
    ChannelData {
        v: lerp(p.v, raw.v),
        sv_mv: lerp(p.sv_mv, raw.sv_mv),
        i: lerp(p.i, raw.i),
        p: lerp(p.p, raw.p),
        e: raw.e,
        ah: raw.ah,
        t: lerp(p.t, raw.t),
    }
}

/// Holds smoothed, cadence-throttled telemetry samples for steady race-time numeric cards.
#[derive(Debug, Default, Clone)]
pub struct MetricDisplayState {
    ema_batt: Option<ChannelData>,
    ema_fc: Option<ChannelData>,
    last_timestamp_ms: Option<u32>,
    shown_sample: Option<TelemetrySample>,
    last_publish: Option<Instant>,
    revision: u64,
}

impl MetricDisplayState {
    /// Creates an empty display state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears smoothed state and published snapshot (e.g. on disconnect or stream switch).
    pub fn reset(&mut self) {
        self.ema_batt = None;
        self.ema_fc = None;
        self.last_timestamp_ms = None;
        self.shown_sample = None;
        self.last_publish = None;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Ingests a raw channel telemetry sample, updates the EMA filter, and publishes a new
    /// display snapshot when the cadence interval elapses or immediately on critical anomalies.
    pub fn push_sample(
        &mut self,
        raw: &TelemetrySample,
        is_critical: bool,
        cfg: &AppConfig,
        now: Instant,
    ) {
        if !raw.has_channel_data {
            return;
        }

        if let Some(prev_ts) = self.last_timestamp_ms {
            if raw.timestamp_ms < prev_ts {
                self.ema_batt = None;
                self.ema_fc = None;
                self.shown_sample = None;
                self.last_publish = None;
            }
        }
        self.last_timestamp_ms = Some(raw.timestamp_ms);

        let alpha = cfg.display_smoothing_alpha.clamp(0.05, 1.0);
        let smoothed_batt = smooth_channel(self.ema_batt, raw.batt, alpha);
        let smoothed_fc = smooth_channel(self.ema_fc, raw.fc, alpha);
        self.ema_batt = Some(smoothed_batt);
        self.ema_fc = Some(smoothed_fc);

        let interval_elapsed = match self.last_publish {
            None => true,
            Some(prev) => {
                cfg.metric_update_interval_ms == 0
                    || now.duration_since(prev)
                        >= Duration::from_millis(cfg.metric_update_interval_ms)
            }
        };

        if self.shown_sample.is_none() || is_critical || interval_elapsed {
            let published = if is_critical {
                // Critical spikes bypass smoothing and cadence throttle so peaks are visible immediately.
                raw.clone()
            } else {
                TelemetrySample {
                    timestamp_ms: raw.timestamp_ms,
                    batt: smoothed_batt,
                    fc: smoothed_fc,
                    rev3_aux: raw.rev3_aux,
                    has_channel_data: raw.has_channel_data,
                    has_rev3_aux: raw.has_rev3_aux,
                    control_ack: None,
                }
            };
            self.shown_sample = Some(published);
            self.last_publish = Some(now);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Immediately publishes `raw` to the display snapshot (used when toggling display mode).
    pub fn force_publish_raw(&mut self, raw: &TelemetrySample, now: Instant) {
        if !raw.has_channel_data {
            return;
        }
        self.ema_batt = Some(raw.batt);
        self.ema_fc = Some(raw.fc);
        self.last_timestamp_ms = Some(raw.timestamp_ms);
        self.shown_sample = Some(raw.clone());
        self.last_publish = Some(now);
        self.revision = self.revision.wrapping_add(1);
    }

    /// Returns the sample that should be rendered in the metric cards for `mode`.
    pub fn active_sample<'a>(
        &'a self,
        latest_raw: Option<&'a TelemetrySample>,
        mode: DisplayPrecisionMode,
    ) -> Option<&'a TelemetrySample> {
        match mode {
            DisplayPrecisionMode::Detail => latest_raw,
            DisplayPrecisionMode::Race => self.shown_sample.as_ref().or(latest_raw),
        }
    }

    /// Monotonically incremented counter whenever the published display snapshot changes.
    #[allow(dead_code)]
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_sample(ts_ms: u32, batt_v: f64, batt_i: f64, fc_v: f64, fc_i: f64) -> TelemetrySample {
        TelemetrySample {
            timestamp_ms: ts_ms,
            batt: ChannelData {
                v: batt_v,
                sv_mv: 0.0,
                i: batt_i,
                p: batt_v * batt_i,
                e: 100.0,
                ah: 0.15,
                t: 25.0,
            },
            fc: ChannelData {
                v: fc_v,
                sv_mv: 0.0,
                i: fc_i,
                p: fc_v * fc_i,
                e: 80.0,
                ah: 0.10,
                t: 35.0,
            },
            rev3_aux: Default::default(),
            has_channel_data: true,
            has_rev3_aux: false,
            control_ack: None,
        }
    }

    #[test]
    fn race_and_detail_rounding_and_zero_sanitization() {
        assert_eq!(format_voltage(12.2429, DisplayPrecisionMode::Race), "12.24");
        assert_eq!(
            format_voltage(12.2429, DisplayPrecisionMode::Detail),
            "12.243"
        );
        assert_eq!(format_current(-0.001, DisplayPrecisionMode::Race), "0.00");
        assert_eq!(format_current(-1.2546, DisplayPrecisionMode::Race), "-1.25");
        assert_eq!(format_power(189.984, DisplayPrecisionMode::Race), "189.98");
        assert_eq!(
            format_power(189.984, DisplayPrecisionMode::Detail),
            "189.984"
        );
    }

    #[test]
    fn energy_and_capacity_auto_scaling() {
        assert_eq!(
            format_energy(0.0, DisplayPrecisionMode::Race),
            ("0".into(), "J")
        );
        assert_eq!(
            format_energy(425.4, DisplayPrecisionMode::Race),
            ("425".into(), "J")
        );
        assert_eq!(
            format_energy(1000.0, DisplayPrecisionMode::Race),
            ("1.00".into(), "kJ")
        );
        assert_eq!(
            format_energy(7117.88, DisplayPrecisionMode::Race),
            ("7.12".into(), "kJ")
        );
        assert_eq!(
            format_energy(1_245_000.0, DisplayPrecisionMode::Race),
            ("1.25".into(), "MJ")
        );
        assert_eq!(
            format_energy(7117.88, DisplayPrecisionMode::Detail),
            ("7117.88".into(), "J")
        );

        assert_eq!(
            format_capacity(0.1501, DisplayPrecisionMode::Race),
            ("150".into(), "mAh")
        );
        assert_eq!(
            format_capacity(-0.05, DisplayPrecisionMode::Race),
            ("-50".into(), "mAh")
        );
        assert_eq!(
            format_capacity(1.254, DisplayPrecisionMode::Race),
            ("1.25".into(), "Ah")
        );
        assert_eq!(
            format_capacity(0.1501, DisplayPrecisionMode::Detail),
            ("0.1501".into(), "Ah")
        );
    }

    #[test]
    fn temp_sentinel_renders_dashes() {
        assert_eq!(format_temp(-127.0), "--");
        assert_eq!(format_temp(f64::NAN), "--");
        assert_eq!(format_temp(28.54), "28.5");
    }

    #[test]
    fn threshold_coloring_matches_config() {
        let cfg = AppConfig::default();
        assert_eq!(
            batt_current_color(16.0, &cfg),
            egui::Color32::from_rgb(255, 75, 75)
        );
        assert_eq!(
            batt_current_color(13.0, &cfg),
            egui::Color32::from_rgb(255, 205, 50)
        );
        assert_eq!(
            batt_current_color(-1.2, &cfg),
            egui::Color32::from_rgb(80, 220, 130)
        );
        assert_eq!(batt_current_color(2.5, &cfg), egui::Color32::WHITE);

        assert_eq!(
            fc_voltage_color(8.5, &cfg),
            egui::Color32::from_rgb(255, 75, 75)
        );
        assert_eq!(
            fc_voltage_color(10.0, &cfg),
            egui::Color32::from_rgb(255, 205, 50)
        );
        assert_eq!(fc_voltage_color(1.0, &cfg), egui::Color32::WHITE);

        assert_eq!(
            batt_temp_color(46.0, &cfg),
            egui::Color32::from_rgb(255, 75, 75)
        );
        assert_eq!(
            batt_temp_color(41.0, &cfg),
            egui::Color32::from_rgb(255, 205, 50)
        );
        assert_eq!(batt_temp_color(30.0, &cfg), egui::Color32::WHITE);
    }

    #[test]
    fn display_state_throttles_cadence_and_bypasses_critical_spikes() {
        let cfg = AppConfig::default();
        let mut state = MetricDisplayState::new();
        let t0 = Instant::now();

        let s1 = make_sample(100, 12.0, 2.0, 13.0, 2.0);
        state.push_sample(&s1, false, &cfg, t0);
        let rev1 = state.revision();
        assert_eq!(
            state
                .active_sample(Some(&s1), DisplayPrecisionMode::Race)
                .unwrap()
                .batt
                .i,
            2.0
        );

        // Before 200 ms interval: normal sample should not republish
        let s2 = make_sample(150, 12.0, 4.0, 13.0, 2.0);
        state.push_sample(&s2, false, &cfg, t0 + Duration::from_millis(50));
        assert_eq!(state.revision(), rev1);

        // Critical spike before interval: must publish raw immediately
        let s_crit = make_sample(200, 11.2, 18.5, 13.0, 2.0);
        state.push_sample(&s_crit, true, &cfg, t0 + Duration::from_millis(100));
        assert!(state.revision() > rev1);
        assert_eq!(
            state
                .active_sample(Some(&s_crit), DisplayPrecisionMode::Race)
                .unwrap()
                .batt
                .i,
            18.5
        );

        // After 200 ms interval: next normal sample updates smoothed output
        let rev_crit = state.revision();
        let s3 = make_sample(400, 12.1, 3.0, 13.0, 2.0);
        state.push_sample(&s3, false, &cfg, t0 + Duration::from_millis(350));
        assert!(state.revision() > rev_crit);

        // Backward timestamp jump resets cleanly
        let s_reset = make_sample(50, 12.5, 1.0, 13.2, 1.5);
        state.push_sample(&s_reset, false, &cfg, t0 + Duration::from_millis(400));
        assert_eq!(
            state
                .active_sample(Some(&s_reset), DisplayPrecisionMode::Race)
                .unwrap()
                .batt
                .i,
            1.0
        );
    }
}
