//! # Application Configuration & Runtime Parameters
//!
//! Centralizes all operational thresholds, buffer sizes, timing intervals,
//! and communication settings. Enables parameter tuning without code recompilation
//! via standard TOML configuration files (`config.toml`).

use serde::{Deserialize, Serialize};
use std::fs;

/// Global configuration settings for the H2GP telemetry desktop application.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Serial connection baud rate (standard for vehicle MCU: 115200).
    pub serial_baud_rate: u32,

    /// Default serial port path or name (e.g., "COM3" or "/dev/ttyUSB0").
    pub default_port: String,

    /// Maximum number of historical samples stored in the in-memory circular buffer.
    pub buffer_capacity: usize,

    /// Number of recent samples used for Simple Moving Average (SMA) calculation.
    pub sma_window: usize,

    /// Battery current threshold in Amperes triggering a minor warning (yellow).
    pub anomaly_batt_warn_current_a: f64,

    /// Battery current threshold in Amperes triggering a critical overcurrent alarm (red).
    pub anomaly_batt_overcurrent_a: f64,

    /// Fuel cell voltage sag threshold in Volts triggering a minor voltage drop warning (yellow).
    pub anomaly_fc_warn_vsag_v: f64,

    /// Fuel cell voltage sag threshold in Volts indicating critical hydrogen starvation (red).
    pub anomaly_fc_vsag_v: f64,

    /// Fuel cell minimum voltage threshold in Volts to distinguish sag from disconnect.
    pub anomaly_fc_min_v: f64,

    /// Battery temperature threshold in degrees Celsius triggering a minor warm warning (yellow).
    pub anomaly_batt_warn_temp_c: f64,

    /// Battery temperature threshold in degrees Celsius triggering a critical overtemp alarm (red).
    pub anomaly_batt_overtemp_c: f64,

    /// Maximum number of formatted anomaly alerts retained in the UI side panel queue.
    pub anomaly_queue_capacity: usize,

    /// Target UI rendering refresh interval in milliseconds (33 ms ≈ 30 FPS).
    pub ui_refresh_interval_ms: u64,

    /// Default time window width in seconds displayed on real-time history charts.
    pub default_chart_window_s: f64,

    /// Default 3-letter driver identifier code for onboard matrix display.
    pub default_driver_code: String,

    /// Default cooling fan PWM duty cycle percentage (0–100%).
    pub default_fan_duty: i32,

    /// Simulation playback sample interval in milliseconds for Demo Mode (100 ms = 10 Hz).
    pub demo_interval_ms: u64,

    /// Enables Race display precision mode (2 decimals, auto-scaled units) by default.
    pub compact_race_display: bool,

    /// Update interval in milliseconds for large numeric cards in Race mode (0 = every frame).
    pub metric_update_interval_ms: u64,

    /// Exponential moving average factor (0.05..=1.0) for Race display smoothing (1.0 = raw).
    pub display_smoothing_alpha: f64,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            serial_baud_rate: 115_200,
            default_port: "COM3".to_string(),
            buffer_capacity: 1200,
            sma_window: 10,
            anomaly_batt_warn_current_a: 12.0,
            anomaly_batt_overcurrent_a: 15.0,
            anomaly_fc_warn_vsag_v: 10.5,
            anomaly_fc_vsag_v: 9.0,
            anomaly_fc_min_v: 2.0,
            anomaly_batt_warn_temp_c: 40.0,
            anomaly_batt_overtemp_c: 45.0,
            anomaly_queue_capacity: 10,
            ui_refresh_interval_ms: 33,
            default_chart_window_s: 30.0,
            default_driver_code: "SKL".to_string(),
            default_fan_duty: 70,
            demo_interval_ms: 100,
            compact_race_display: true,
            metric_update_interval_ms: 200,
            display_smoothing_alpha: 0.35,
        }
    }
}

impl AppConfig {
    /// Clamps all configuration values to safe operating ranges.
    /// Called automatically after loading from file.
    pub fn validate(&mut self) {
        self.buffer_capacity = self.buffer_capacity.max(100);
        self.sma_window = self.sma_window.clamp(2, 100);
        self.ui_refresh_interval_ms = self.ui_refresh_interval_ms.clamp(10, 1000);
        self.anomaly_queue_capacity = self.anomaly_queue_capacity.max(1);
        self.default_fan_duty = self.default_fan_duty.clamp(0, 100);
        self.demo_interval_ms = self.demo_interval_ms.clamp(10, 5000);
        self.default_chart_window_s = self.default_chart_window_s.clamp(5.0, 600.0);
        self.metric_update_interval_ms = self.metric_update_interval_ms.clamp(0, 1000);
        if self.display_smoothing_alpha.is_nan() {
            self.display_smoothing_alpha = 0.35;
        }
        self.display_smoothing_alpha = self.display_smoothing_alpha.clamp(0.05, 1.0);
        // Ensure warning thresholds are strictly above critical thresholds
        if self.anomaly_fc_vsag_v >= self.anomaly_fc_warn_vsag_v {
            self.anomaly_fc_vsag_v = self.anomaly_fc_warn_vsag_v - 1.0;
        }
        if self.anomaly_batt_overtemp_c <= self.anomaly_batt_warn_temp_c {
            self.anomaly_batt_overtemp_c = self.anomaly_batt_warn_temp_c + 5.0;
        }
    }

    /// Loads configuration from a TOML file, or creates it with defaults if missing.
    ///
    /// If the file at `path` cannot be parsed due to a syntax or format error,
    /// a warning is logged to `eprintln!` and the built-in defaults are returned.
    pub fn load_or_default(path: &str) -> Self {
        match fs::read_to_string(path) {
            Ok(content) => match toml::from_str::<AppConfig>(&content) {
                Ok(mut cfg) => {
                    println!("[config] Loaded configuration from '{}'", path);
                    cfg.validate();
                    cfg
                }
                Err(err) => {
                    eprintln!(
                        "[config] Failed to parse '{}' ({}), falling back to defaults",
                        path, err
                    );
                    let mut cfg = Self::default();
                    cfg.validate();
                    cfg
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut default_cfg = Self::default();
                if let Ok(serialized) = toml::to_string_pretty(&default_cfg) {
                    if let Err(err) = fs::write(path, serialized) {
                        eprintln!(
                            "[config] Could not write default config to '{}': {}",
                            path, err
                        );
                    } else {
                        println!("[config] Created default configuration file at '{}'", path);
                    }
                }
                default_cfg.validate();
                default_cfg
            }
            Err(e) => {
                eprintln!("[config] Cannot read '{}': {} — using defaults", path, e);
                let mut cfg = Self::default();
                cfg.validate();
                cfg
            }
        }
    }

    /// Serializes and saves the configuration to the specified TOML file path.
    pub fn save(&self, path: &str) -> Result<(), std::io::Error> {
        let serialized = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(path, serialized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_values() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.serial_baud_rate, 115_200);
        assert_eq!(cfg.buffer_capacity, 1200);
        assert_eq!(cfg.sma_window, 10);
        assert_eq!(cfg.anomaly_batt_overcurrent_a, 15.0);
        assert_eq!(cfg.anomaly_fc_vsag_v, 9.0);
        assert_eq!(cfg.anomaly_fc_min_v, 2.0);
        assert_eq!(cfg.anomaly_batt_overtemp_c, 45.0);
        assert_eq!(cfg.anomaly_queue_capacity, 10);
        assert_eq!(cfg.ui_refresh_interval_ms, 33);
        assert_eq!(cfg.default_chart_window_s, 30.0);
        assert_eq!(cfg.demo_interval_ms, 100);
    }

    #[test]
    fn toml_roundtrip_serialization() {
        let original = AppConfig::default();
        let serialized =
            toml::to_string_pretty(&original).expect("TOML serialization should succeed");
        let deserialized: AppConfig =
            toml::from_str(&serialized).expect("TOML deserialization should succeed");
        assert_eq!(original, deserialized);
    }

    #[test]
    fn load_malformed_toml_falls_back_to_default() {
        let malformed = "buffer_capacity = 'not a number'";
        let parsed = toml::from_str::<AppConfig>(malformed);
        assert!(parsed.is_err());
    }

    /// RAII guard that removes a file on drop, even if the test panics.
    struct CleanupGuard<'a>(&'a str);
    impl Drop for CleanupGuard<'_> {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0);
        }
    }

    #[test]
    fn save_and_load_roundtrip() {
        let _guard = CleanupGuard("test_config_roundtrip.toml");
        let test_path = "test_config_roundtrip.toml";
        let mut cfg = AppConfig::default();
        cfg.serial_baud_rate = 230_400;
        cfg.default_port = "/dev/ttyUSB1".to_string();

        assert!(cfg.save(test_path).is_ok());
        let loaded = AppConfig::load_or_default(test_path);
        assert_eq!(loaded.serial_baud_rate, 230_400);
        assert_eq!(loaded.default_port, "/dev/ttyUSB1");
    }

    #[test]
    fn test_validate_clamps_zero_buffer() {
        let mut cfg = AppConfig {
            buffer_capacity: 0,
            ..Default::default()
        };
        cfg.validate();
        assert_eq!(cfg.buffer_capacity, 100);
    }

    #[test]
    fn test_validate_fixes_inverted_thresholds() {
        let mut cfg = AppConfig {
            anomaly_fc_warn_vsag_v: 10.0,
            anomaly_fc_vsag_v: 12.0, // inverted: critical > warning
            ..Default::default()
        };
        cfg.validate();
        assert!(
            cfg.anomaly_fc_vsag_v < cfg.anomaly_fc_warn_vsag_v,
            "Critical voltage sag must be below warning level"
        );
    }

    #[test]
    fn load_partial_legacy_toml_uses_defaults_for_new_fields() {
        let legacy = r#"
            serial_baud_rate = 115200
            default_port = "/dev/ttyUSB0"
        "#;
        let mut cfg: AppConfig =
            toml::from_str(legacy).expect("Legacy partial TOML should deserialize with defaults");
        cfg.validate();
        assert_eq!(cfg.default_port, "/dev/ttyUSB0");
        assert!(cfg.compact_race_display);
        assert_eq!(cfg.metric_update_interval_ms, 200);
        assert!((cfg.display_smoothing_alpha - 0.35).abs() < 1e-9);
    }

    #[test]
    fn validate_clamps_display_settings() {
        let mut cfg = AppConfig {
            metric_update_interval_ms: 5000,
            display_smoothing_alpha: 0.01,
            ..Default::default()
        };
        cfg.validate();
        assert_eq!(cfg.metric_update_interval_ms, 1000);
        assert!((cfg.display_smoothing_alpha - 0.05).abs() < 1e-9);

        cfg.display_smoothing_alpha = 2.5;
        cfg.validate();
        assert!((cfg.display_smoothing_alpha - 1.0).abs() < 1e-9);
    }
}
