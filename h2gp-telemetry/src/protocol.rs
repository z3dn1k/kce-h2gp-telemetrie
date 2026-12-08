//! # Binary Telemetry Protocol & INA228 Sensor Decoder
//!
//! Provides parsing and conversion routines for raw binary telemetry packets transmitted
//! by the vehicle's onboard microcontroller over USB serial.
//!
//! ## INA228 Decoding Details
//! Each electrical power channel (Battery and Fuel Cell) transmits a 28-byte raw register block.
//! Quantities are converted into physical units using calibrated LSB scaling factors:
//! - Bus Voltage ($V_{bus}$): $LSB = 0.0001953125\text{ V}$
//! - Shunt Voltage ($V_{shunt}$): $LSB = 0.0003125\text{ mV}$
//! - Current ($I$): $LSB = \frac{32}{524288}\text{ A}$ (20-bit signed integer)
//! - Die Temperature ($T_{die}$): $LSB = \frac{1}{128}\text{ }^\circ\text{C}$
//! - Power ($P$): $LSB = 3.2 \times I_{LSB}\text{ W}$
//! - Energy ($E$): $LSB = 16.0 \times P_{LSB}\text{ J}$ (40-bit unsigned integer)
//! - Charge ($Q$ / $\text{Ah}$): Derived from 40-bit signed charge register converted to Ampere-hours.

/// Sync magic for the legacy "H2" frame format (little-endian 0x3248).
/// Retained for protocol documentation; the active parser uses `USB_FRAME_MAGIC` in serial.rs.
#[allow(dead_code)]
pub const TELEMETRY_MAGIC: u16 = 0x3248;

/// Expected payload size in bytes for the main telemetry channel packet.
pub const TELEMETRY_PACKET_SIZE: usize = 88;

/// Protocol packet kind identifier for minimal compact ESP32 telemetry frames.
pub const TELEMETRY_KIND_COMPACT: u8 = 2;

/// Compact payload size in bytes (12 B): batt (V_mV, I_mA, T_d10) + fc (V_mV, I_mA, T_d10).
pub const TELEMETRY_COMPACT_PACKET_SIZE: usize = 12;

/// Protocol packet kind identifier for auxiliary sensor messages.
pub const TELEMETRY_KIND_AUX: u8 = 42;

/// Protocol packet kind identifier for binary uplink control ACK frames (`Kind = 45`).
pub const TELEMETRY_KIND_CONTROL_ACK: u8 = 45;

/// Expected payload size in bytes for binary `CONTROL_ACK` (`Kind = 45`) frames.
pub const TELEMETRY_CONTROL_ACK_SIZE: usize = 10;

/// Expected aux payload size per protocol spec. Kept as a reference constant;
/// the decoder uses a minimum-length check instead.
#[allow(dead_code)]
pub const TELEMETRY_AUX_PACKET_SIZE: usize = 22;

/// Decoded electrical measurements from a single INA228 power monitor channel.
#[derive(Default, Debug, Clone, Copy)]
pub struct ChannelData {
    /// Bus voltage in Volts (V).
    pub v: f64,
    /// Shunt resistor differential voltage in millivolts (mV).
    pub sv_mv: f64,
    /// Current flow in Amperes (A). Positive indicates discharge; negative indicates charging.
    pub i: f64,
    /// Instantaneous electrical power in Watts (W).
    pub p: f64,
    /// Accumulated electrical energy in Joules (J).
    pub e: f64,
    /// Accumulated electric charge in Ampere-hours (Ah).
    pub ah: f64,
    /// Internal INA228 die temperature in degrees Celsius (°C).
    pub t: f64,
}

/// Decoded auxiliary sensor and control state from the vehicle power distribution board.
#[derive(Default, Debug, Clone, Copy)]
pub struct Rev3AuxData {
    /// Indicates whether the auxiliary packet was successfully parsed and valid.
    pub valid: bool,
    /// Number of active external temperature probes connected to the MCU.
    pub sensor_count: u8,
    /// Temperature readings from up to 4 external temperature sensors in degrees Celsius (°C).
    pub temperature_c: [f64; 4],
    /// Maximum temperature recorded across all active external probes in degrees Celsius (°C).
    pub max_temperature_c: f64,
    /// Current cooling fan duty cycle percentage (0–100%).
    pub fan_duty_percent: u8,
    /// Target control temperature currently used by the onboard fan controller.
    pub fan_control_temperature_c: f64,
    /// Status bitflags: Bit 0 indicates commanded FC shorting; Bit 1 indicates hydrogen purge active.
    pub flags: u16,
    /// Onboard fan operational mode identifier (0 = Auto, 1 = Manual, 2 = Off).
    pub fan_mode: u8,
}

/// Delivery confirmation for an uplink control command (`fan` or `sign`)
/// returned by the pit-lane ESP-NOW receiver dongle (`Kind = 45`).
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlAckData {
    /// Command sequence ID assigned by the receiver dongle.
    pub cmd_id: u16,
    /// Command kind (`1` = fan, `2` = sign).
    pub cmd_kind: u8,
    /// `true` if the onboard MCU acknowledged and applied the command.
    pub applied: bool,
    /// Delivery status code (`0` = OK, `1` = timeout, `2` = radio tx error).
    pub status: u8,
    /// Number of ESP-NOW transmission attempts performed (`1..=6`).
    pub attempts: u8,
    /// End-to-end round-trip latency in microseconds.
    pub roundtrip_us: u32,
}

impl ControlAckData {
    /// Human-readable command type label for UI badges.
    pub fn kind_label(self) -> &'static str {
        match self.cmd_kind {
            1 => "FAN",
            2 => "SIGN",
            _ => "CMD",
        }
    }

    /// End-to-end round-trip latency in milliseconds.
    pub fn roundtrip_ms(self) -> f64 {
        self.roundtrip_us as f64 / 1000.0
    }
}

/// Decodes a 10-byte `CONTROL_ACK` (`Kind = 45`) binary payload from the receiver dongle.
pub fn decode_control_ack(data: &[u8]) -> Option<ControlAckData> {
    if data.len() < TELEMETRY_CONTROL_ACK_SIZE {
        return None;
    }
    Some(ControlAckData {
        cmd_id: u16::from_le_bytes([data[0], data[1]]),
        cmd_kind: data[2],
        applied: data[3] != 0,
        status: data[4],
        attempts: data[5],
        roundtrip_us: u32::from_le_bytes([data[6], data[7], data[8], data[9]]),
    })
}

/// A unified telemetry sample containing synchronized electrical and status measurements.
#[derive(Default, Debug, Clone)]
pub struct TelemetrySample {
    /// Timestamp in milliseconds elapsed since telemetry stream inception.
    pub timestamp_ms: u32,
    /// Decoded measurements for the battery / capacitor bank channel.
    pub batt: ChannelData,
    /// Decoded measurements for the hydrogen fuel cell channel.
    pub fc: ChannelData,
    /// Decoded auxiliary sensor and vehicle status state.
    pub rev3_aux: Rev3AuxData,
    /// Flag indicating whether this sample contains valid main power channel data.
    pub has_channel_data: bool,
    /// Flag indicating whether this sample contains valid auxiliary sensor data.
    pub has_rev3_aux: bool,
    /// Optional binary `CONTROL_ACK` (`Kind = 45`) delivery report from the receiver dongle.
    pub control_ack: Option<ControlAckData>,
}

// Scaling constants matching firmware / C++ specs
const INA_CURRENT_LSB_A: f64 = 32.0 / 524288.0;
const INA_SHUNT_MV_LSB: f64 = 0.0003125;
const INA_BUS_VOLT_LSB: f64 = 0.0001953125;
const INA_TEMP_LSB_C: f64 = 1.0 / 128.0;
const INA_POWER_LSB_W: f64 = 3.2 * INA_CURRENT_LSB_A;
const INA_ENERGY_LSB_J: f64 = 16.0 * INA_POWER_LSB_W;

#[inline(always)]
fn get_u40_le(input: &[u8]) -> u64 {
    let mut buf = [0u8; 8];
    if input.len() >= 5 {
        buf[..5].copy_from_slice(&input[0..5]);
    }
    u64::from_le_bytes(buf)
}

#[inline(always)]
fn sign_extend_20(value: u32) -> i32 {
    ((value << 12) as i32) >> 12
}

#[inline(always)]
fn sign_extend_40(value: u64) -> i64 {
    ((value << 24) as i64) >> 24
}

/// Decodes a 28-byte binary payload into floating point telemetry data.
/// Uses safe slice extraction to guarantee panic-free execution even if
/// the serial buffer provides malformed or truncated data.
pub fn decode_ina_channel(input: &[u8]) -> ChannelData {
    if input.len() < 28 {
        return ChannelData::default();
    }

    // Safe slice conversions replacing all .unwrap() calls.
    // Shunt and current are encoded as 20-bit signed values (already aligned to bit 0).
    let shunt_raw = sign_extend_20(u32::from_le_bytes(input[0..4].try_into().unwrap_or([0; 4])));
    let bus_voltage_raw = u32::from_le_bytes(input[4..8].try_into().unwrap_or([0; 4]));
    let die_temp_raw = i16::from_le_bytes(input[8..10].try_into().unwrap_or([0; 2]));
    let current_raw = sign_extend_20(u32::from_le_bytes(
        input[10..14].try_into().unwrap_or([0; 4]),
    ));
    let power_raw = u32::from_le_bytes(input[14..18].try_into().unwrap_or([0; 4]));
    let energy_raw = get_u40_le(&input[18..23]);
    let charge_raw = sign_extend_40(get_u40_le(&input[23..28]));

    let v = (bus_voltage_raw as f64) * INA_BUS_VOLT_LSB;
    let i = (current_raw as f64) * INA_CURRENT_LSB_A;
    // Derive instantaneous power on PC when the MCU omits the power register, and preserve
    // negative power sign during regenerative braking.
    let p = if power_raw == 0 && bus_voltage_raw != 0 && current_raw != 0 {
        v * i
    } else {
        let p_mag = (power_raw as f64) * INA_POWER_LSB_W;
        if current_raw < 0 {
            -p_mag
        } else {
            p_mag
        }
    };
    let t = (die_temp_raw as f64) * INA_TEMP_LSB_C;
    let e = (energy_raw as f64) * INA_ENERGY_LSB_J;
    let c = (charge_raw as f64) * INA_CURRENT_LSB_A;
    let ah = c / 3600.0;
    let shunt_mv = (shunt_raw as f64) * INA_SHUNT_MV_LSB;

    ChannelData {
        v,
        sv_mv: shunt_mv,
        i,
        p,
        e,
        ah,
        t,
    }
}

/// Decodes a minimal 12-byte compact ESP32 telemetry payload (`kind = 2`).
///
/// Layout (Little Endian):
/// - `0..2`: `batt_v_mv` (`u16`, millivolts)
/// - `2..4`: `batt_i_ma` (`i16`, milliamperes)
/// - `4..6`: `batt_t_d10` (`i16`, tenths of °C; `i16::MIN` = `-127.0` disconnected)
/// - `6..8`: `fc_v_mv` (`u16`, millivolts)
/// - `8..10`: `fc_i_ma` (`i16`, milliamperes)
/// - `10..12`: `fc_t_d10` (`i16`, tenths of °C; `i16::MIN` = `-127.0` disconnected)
///
/// Instantaneous power `P = V * I` is computed on the PC; cumulative energy (`e`) and
/// charge (`ah`) are integrated by [`PcChannelIntegrator`].
pub fn decode_compact_channels(input: &[u8]) -> Option<(ChannelData, ChannelData)> {
    if input.len() < TELEMETRY_COMPACT_PACKET_SIZE {
        return None;
    }

    let decode_half = |slice: &[u8]| -> ChannelData {
        let v_mv = u16::from_le_bytes(slice[0..2].try_into().unwrap_or([0; 2]));
        let i_ma = i16::from_le_bytes(slice[2..4].try_into().unwrap_or([0; 2]));
        let t_d10 = i16::from_le_bytes(slice[4..6].try_into().unwrap_or([0; 2]));

        let v = f64::from(v_mv) / 1000.0;
        let i = f64::from(i_ma) / 1000.0;
        let t = if t_d10 == i16::MIN {
            -127.0
        } else {
            f64::from(t_d10) / 10.0
        };
        let p = v * i;

        ChannelData {
            v,
            sv_mv: 0.0,
            i,
            p,
            e: 0.0,
            ah: 0.0,
            t,
        }
    };

    Some((decode_half(&input[0..6]), decode_half(&input[6..12])))
}

/// Integrates cumulative Energy (J) and Charge (Ah) on the PC when using compact packets
/// or MCU firmware that omits the 40-bit INA228 energy/charge registers.
#[derive(Debug, Default, Clone)]
pub struct PcChannelIntegrator {
    last_timestamp_ms: Option<u32>,
    batt_e_j: f64,
    batt_ah: f64,
    fc_e_j: f64,
    fc_ah: f64,
}

impl PcChannelIntegrator {
    /// Resets accumulated energy and charge counters to zero.
    pub fn reset(&mut self) {
        self.last_timestamp_ms = None;
        self.batt_e_j = 0.0;
        self.batt_ah = 0.0;
        self.fc_e_j = 0.0;
        self.fc_ah = 0.0;
    }

    /// Updates `sample.batt.e/ah` and `sample.fc.e/ah` in O(1) time when `force_integrate`
    /// is true (compact frames) or when the MCU left both registers at zero.
    pub fn integrate(&mut self, sample: &mut TelemetrySample, force_integrate: bool) {
        if !sample.has_channel_data {
            return;
        }

        let dt_s = match self.last_timestamp_ms {
            Some(prev) if sample.timestamp_ms < prev => {
                self.reset();
                0.0
            }
            Some(prev) => (f64::from(sample.timestamp_ms - prev) / 1000.0).clamp(0.0, 2.0),
            None => 0.0,
        };
        self.last_timestamp_ms = Some(sample.timestamp_ms);

        if force_integrate || (sample.batt.e == 0.0 && sample.batt.ah == 0.0) {
            self.batt_e_j = (self.batt_e_j + sample.batt.p * dt_s).max(0.0);
            self.batt_ah += (sample.batt.i * dt_s) / 3600.0;
            sample.batt.e = self.batt_e_j;
            sample.batt.ah = self.batt_ah;
        }

        if force_integrate || (sample.fc.e == 0.0 && sample.fc.ah == 0.0) {
            self.fc_e_j = (self.fc_e_j + sample.fc.p * dt_s).max(0.0);
            self.fc_ah += (sample.fc.i * dt_s) / 3600.0;
            sample.fc.e = self.fc_e_j;
            sample.fc.ah = self.fc_ah;
        }
    }
}

/// Computes CRC-16/CCITT-FALSE (`init = 0xFFFF`, `poly = 0x1021`) over the payload bytes.
pub fn usb_crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if (crc & 0x8000) != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Decodes the 16-byte embedded Rev3 auxiliary block at the end of an 88-byte main packet (`payload[72..88]`).
///
/// Layout (Little Endian):
/// - `0..8`: `4 x i16` external temperatures (`raw / 16.0`, `i16::MIN` = `-127.0`)
/// - `8`: `valid_mask` (`u8`)
/// - `9`: `sensor_count` (`u8`)
/// - `10`: `fan_duty_percent` (`u8`)
/// - `11`: `fan_mode` (`u8`: `0 = Auto`, `1 = Manual`, `2 = Off`)
/// - `12..14`: `fan_control_temperature_raw128` (`i16`, `raw / 128.0`, `i16::MIN` = `-127.0`)
/// - `14..16`: `aux_flags` (`u16`)
pub fn decode_embedded_rev3_aux(input: &[u8]) -> Rev3AuxData {
    if input.len() < 16 {
        return Rev3AuxData::default();
    }

    let temperature_c = std::array::from_fn(|i| {
        let offset = i * 2;
        let raw = i16::from_le_bytes(input[offset..offset + 2].try_into().unwrap_or([0; 2]));
        if raw == i16::MIN {
            -127.0
        } else {
            f64::from(raw) / 16.0
        }
    });

    let valid_mask = input[8];
    let sensor_count = input[9];
    let fan_duty_percent = input[10];
    let fan_mode = input[11];

    let max_temperature_c = temperature_c
        .iter()
        .enumerate()
        .filter(|(idx, &temp)| {
            let masked = valid_mask == 0 || (valid_mask & (1u8 << idx)) != 0;
            masked && temp > -126.0
        })
        .map(|(_, &temp)| temp)
        .fold(None, |acc: Option<f64>, t| {
            Some(acc.map_or(t, |m| m.max(t)))
        })
        .unwrap_or(-127.0);

    let fan_ctrl_raw = i16::from_le_bytes(input[12..14].try_into().unwrap_or([0; 2]));
    let fan_control_temperature_c = if fan_ctrl_raw == i16::MIN {
        -127.0
    } else {
        f64::from(fan_ctrl_raw) / 128.0
    };

    let flags = u16::from_le_bytes(input[14..16].try_into().unwrap_or([0; 2]));

    Rev3AuxData {
        valid: true,
        sensor_count,
        temperature_c,
        max_temperature_c,
        fan_duty_percent,
        fan_control_temperature_c,
        flags,
        fan_mode,
    }
}

/// Decodes auxiliary sensor data from a variable-length payload.
/// Parses environmental temperature probes and state flags safely.
pub fn decode_rev3_aux(input: &[u8]) -> Rev3AuxData {
    if input.len() < 14 {
        return Rev3AuxData::default();
    }

    let sensor_count = input[0];

    let temperature_c = std::array::from_fn(|i| {
        let offset = 1 + i * 2;
        if offset + 2 <= input.len() {
            let raw = i16::from_le_bytes(input[offset..offset + 2].try_into().unwrap_or([0; 2]));
            if raw == i16::MIN {
                -127.0
            } else {
                (raw as f64) / 16.0
            }
        } else {
            -127.0
        }
    });

    let max_temp_raw = i16::from_le_bytes(input[9..11].try_into().unwrap_or([0; 2]));
    let max_temperature_c = if max_temp_raw == i16::MIN {
        -127.0
    } else {
        (max_temp_raw as f64) / 16.0
    };

    let fan_duty_percent = input[11];
    let flags = u16::from_le_bytes(input[12..14].try_into().unwrap_or([0; 2]));
    let fan_mode = if input.len() > 14 { input[14] } else { 0 };

    Rev3AuxData {
        valid: true,
        sensor_count,
        temperature_c,
        max_temperature_c,
        fan_duty_percent,
        // Not currently transmitted in the Rev3 aux packet.
        // Reserved for future MCU firmware that includes the NTC sensor reading.
        fan_control_temperature_c: 0.0,
        flags,
        fan_mode,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── sign_extend_20 ──────────────────────────────────────────────

    #[test]
    fn sign_extend_20_preserves_positive() {
        // 0x7FFFF = 524287, the maximum positive 20-bit value
        assert_eq!(sign_extend_20(0x7FFFF), 524287);
    }

    #[test]
    fn sign_extend_20_extends_negative() {
        // 0xFFFFF is -1 in 20-bit two's complement
        assert_eq!(sign_extend_20(0xFFFFF), -1);
    }

    #[test]
    fn sign_extend_20_minimum_negative() {
        // 0x80000 is the most negative 20-bit value (-524288)
        assert_eq!(sign_extend_20(0x80000), -524288);
    }

    #[test]
    fn sign_extend_20_zero() {
        assert_eq!(sign_extend_20(0), 0);
    }

    // ── sign_extend_40 ──────────────────────────────────────────────

    #[test]
    fn sign_extend_40_preserves_positive() {
        assert_eq!(sign_extend_40(0x7F_FFFF_FFFF), 0x7F_FFFF_FFFF);
    }

    #[test]
    fn sign_extend_40_extends_negative() {
        // 40-bit all-ones = -1
        assert_eq!(sign_extend_40(0xFF_FFFF_FFFF), -1);
    }

    #[test]
    fn sign_extend_40_zero() {
        assert_eq!(sign_extend_40(0), 0);
    }

    // ── get_u40_le ──────────────────────────────────────────────────

    #[test]
    fn get_u40_le_reads_five_bytes() {
        let bytes = [0x01, 0x02, 0x03, 0x04, 0x05];
        let result = get_u40_le(&bytes);
        let expected = u64::from_le_bytes([0x01, 0x02, 0x03, 0x04, 0x05, 0, 0, 0]);
        assert_eq!(result, expected);
    }

    #[test]
    fn get_u40_le_short_input_returns_zero() {
        let bytes = [0xFF, 0xFF];
        let result = get_u40_le(&bytes);
        assert_eq!(result, 0);
    }

    // ── decode_ina_channel ──────────────────────────────────────────

    #[test]
    fn decode_channel_returns_default_on_short_input() {
        let result = decode_ina_channel(&[0u8; 10]);
        assert_eq!(result.v, 0.0);
        assert_eq!(result.i, 0.0);
        assert_eq!(result.p, 0.0);
        assert_eq!(result.t, 0.0);
    }

    #[test]
    fn decode_channel_returns_default_on_empty_input() {
        let result = decode_ina_channel(&[]);
        assert_eq!(result.v, 0.0);
    }

    #[test]
    fn decode_channel_zeroed_input_produces_zeroed_output() {
        let result = decode_ina_channel(&[0u8; 28]);
        assert_eq!(result.v, 0.0);
        assert_eq!(result.i, 0.0);
        assert_eq!(result.p, 0.0);
        assert_eq!(result.e, 0.0);
        assert_eq!(result.ah, 0.0);
        assert_eq!(result.t, 0.0);
        assert_eq!(result.sv_mv, 0.0);
    }

    #[test]
    fn decode_channel_known_bus_voltage() {
        // Place a known value in the bus voltage field (bytes 4..8).
        // bus_voltage_raw = 1 => v = 1 * INA_BUS_VOLT_LSB = 0.0001953125 V
        let mut input = [0u8; 28];
        input[4] = 1; // u32 LE = 1
        let result = decode_ina_channel(&input);
        assert!((result.v - INA_BUS_VOLT_LSB).abs() < 1e-12);
    }

    #[test]
    fn decode_channel_known_temperature() {
        // Place a known value in the die temp field (bytes 8..10).
        // die_temp_raw = 128 (i16 LE) => t = 128 / 128 = 1.0 °C
        let mut input = [0u8; 28];
        input[8] = 128; // i16 LE: 128
        input[9] = 0;
        let result = decode_ina_channel(&input);
        assert!((result.t - 1.0).abs() < 1e-12);
    }

    // ── decode_rev3_aux ─────────────────────────────────────────────

    #[test]
    fn decode_aux_returns_default_on_short_input() {
        let result = decode_rev3_aux(&[0u8; 5]);
        assert!(!result.valid);
        assert_eq!(result.sensor_count, 0);
    }

    #[test]
    fn decode_aux_parses_sensor_count() {
        let mut input = [0u8; 15];
        input[0] = 4; // sensor_count = 4
        let result = decode_rev3_aux(&input);
        assert!(result.valid);
        assert_eq!(result.sensor_count, 4);
    }

    #[test]
    fn decode_aux_parses_fan_duty() {
        let mut input = [0u8; 15];
        input[11] = 75; // fan_duty_percent = 75%
        let result = decode_rev3_aux(&input);
        assert_eq!(result.fan_duty_percent, 75);
    }

    #[test]
    fn decode_aux_parses_flags() {
        let mut input = [0u8; 15];
        input[12] = 0x03; // flags = 3 (bit 0 = SHORT, bit 1 = PURGE)
        input[13] = 0x00;
        let result = decode_rev3_aux(&input);
        assert_eq!(result.flags, 3);
    }

    #[test]
    fn decode_aux_parses_fan_mode_when_present() {
        let mut input = [0u8; 15];
        input[14] = 2; // fan_mode = 2
        let result = decode_rev3_aux(&input);
        assert_eq!(result.fan_mode, 2);
    }

    #[test]
    fn decode_aux_fan_mode_defaults_when_payload_short() {
        // Exactly 14 bytes — fan_mode field is absent
        let input = [0u8; 14];
        let result = decode_rev3_aux(&input);
        assert_eq!(result.fan_mode, 0);
    }

    #[test]
    fn decode_aux_sentinel_temperature() {
        // i16::MIN (0x8000 LE = [0x00, 0x80]) should map to -127.0
        let mut input = [0u8; 15];
        input[1] = 0x00;
        input[2] = 0x80; // sensor 0 = i16::MIN
        let result = decode_rev3_aux(&input);
        assert_eq!(result.temperature_c[0], -127.0);
    }

    #[test]
    fn decode_aux_positive_temperature() {
        // 25.0 °C * 16 = 400 = 0x0190 LE = [0x90, 0x01]
        let mut input = [0u8; 15];
        input[1] = 0x90;
        input[2] = 0x01;
        let result = decode_rev3_aux(&input);
        assert!((result.temperature_c[0] - 25.0).abs() < 1e-6);
    }

    // ── PC-side derivation & compact ESP32 frames ───────────────────

    #[test]
    fn decode_channel_derives_power_when_power_register_omitted() {
        let mut input = [0u8; 28];
        // 12.0 V => raw = 61440 (0x0000F000)
        input[4..8].copy_from_slice(&61440u32.to_le_bytes());
        // 2.0 A => raw = 32768 (0x00008000)
        input[10..14].copy_from_slice(&32768i32.to_le_bytes());
        // power_raw bytes 14..18 remain 0
        let ch = decode_ina_channel(&input);
        assert!((ch.v - 12.0).abs() < 1e-6);
        assert!((ch.i - 2.0).abs() < 1e-6);
        assert!((ch.p - 24.0).abs() < 1e-5);
    }

    #[test]
    fn decode_channel_known_shunt_mv_and_negative_current() {
        let mut input = [0u8; 28];
        // shunt_raw = 3200 => 3200 * 0.0003125 mV = 1.0 mV
        input[0..4].copy_from_slice(&3200i32.to_le_bytes());
        // 10.0 V => raw = 51200
        input[4..8].copy_from_slice(&51200u32.to_le_bytes());
        // -1.0 A => raw = -16384 (20-bit two's complement or sign-extended i32)
        input[10..14].copy_from_slice(&(-16384i32).to_le_bytes());
        let ch = decode_ina_channel(&input);
        assert!((ch.sv_mv - 1.0).abs() < 1e-9);
        assert!((ch.i - (-1.0)).abs() < 1e-6);
        assert!((ch.p - (-10.0)).abs() < 1e-5);
    }

    #[test]
    fn usb_crc16_matches_ccitt_false_standard_vector() {
        assert_eq!(usb_crc16(b"123456789"), 0x29B1);
    }

    #[test]
    fn decode_embedded_rev3_aux_parses_temps_fan_ctrl_and_flags() {
        let short = decode_embedded_rev3_aux(&[0u8; 15]);
        assert!(!short.valid);

        let mut aux = [0u8; 16];
        // T0 = 25.0 C (400), T1 = 32.5 C (520), T2 = disconnected, T3 = disconnected
        aux[0..2].copy_from_slice(&400i16.to_le_bytes());
        aux[2..4].copy_from_slice(&520i16.to_le_bytes());
        aux[4..6].copy_from_slice(&i16::MIN.to_le_bytes());
        aux[6..8].copy_from_slice(&i16::MIN.to_le_bytes());
        aux[8] = 0b0011; // valid_mask
        aux[9] = 2; // sensor_count
        aux[10] = 65; // fan_duty_percent
        aux[11] = 1; // fan_mode = Manual
        aux[12..14].copy_from_slice(&(35 * 128i16).to_le_bytes()); // 35.0 C
        aux[14..16].copy_from_slice(&0x0003u16.to_le_bytes()); // SHORT + PURGE

        let parsed = decode_embedded_rev3_aux(&aux);
        assert!(parsed.valid);
        assert_eq!(parsed.sensor_count, 2);
        assert!((parsed.temperature_c[0] - 25.0).abs() < 1e-6);
        assert!((parsed.temperature_c[1] - 32.5).abs() < 1e-6);
        assert_eq!(parsed.temperature_c[2], -127.0);
        assert!((parsed.max_temperature_c - 32.5).abs() < 1e-6);
        assert_eq!(parsed.fan_duty_percent, 65);
        assert_eq!(parsed.fan_mode, 1);
        assert!((parsed.fan_control_temperature_c - 35.0).abs() < 1e-6);
        assert_eq!(parsed.flags, 0x0003);
    }

    #[test]
    fn decode_compact_channels_valid_and_regen() {
        assert!(decode_compact_channels(&[0u8; 11]).is_none());

        let mut payload = [0u8; 12];
        // batt: 12.240 V, -1.500 A (regen), 28.5 C
        payload[0..2].copy_from_slice(&12240u16.to_le_bytes());
        payload[2..4].copy_from_slice(&(-1500i16).to_le_bytes());
        payload[4..6].copy_from_slice(&285i16.to_le_bytes());
        // fc: 13.160 V, 2.100 A, disconnected temp sentinel
        payload[6..8].copy_from_slice(&13160u16.to_le_bytes());
        payload[8..10].copy_from_slice(&2100i16.to_le_bytes());
        payload[10..12].copy_from_slice(&i16::MIN.to_le_bytes());

        let (batt, fc) = decode_compact_channels(&payload).expect("Valid 12B compact frame");
        assert!((batt.v - 12.24).abs() < 1e-9);
        assert!((batt.i - (-1.5)).abs() < 1e-9);
        assert!((batt.p - (-18.36)).abs() < 1e-6);
        assert!((batt.t - 28.5).abs() < 1e-9);

        assert!((fc.v - 13.16).abs() < 1e-9);
        assert!((fc.i - 2.1).abs() < 1e-9);
        assert!((fc.p - 27.636).abs() < 1e-6);
        assert_eq!(fc.t, -127.0);
    }

    #[test]
    fn pc_channel_integrator_accumulates_and_resets() {
        let mut integrator = PcChannelIntegrator::default();
        let mut s1 = TelemetrySample {
            timestamp_ms: 1000,
            has_channel_data: true,
            batt: ChannelData {
                v: 12.0,
                i: 3.6,
                p: 43.2,
                ..Default::default()
            },
            fc: ChannelData {
                v: 10.0,
                i: 1.8,
                p: 18.0,
                ..Default::default()
            },
            ..Default::default()
        };
        integrator.integrate(&mut s1, true);
        assert_eq!(s1.batt.e, 0.0);

        let mut s2 = s1.clone();
        s2.timestamp_ms = 2000; // +1.0 s
        integrator.integrate(&mut s2, true);
        assert!((s2.batt.e - 43.2).abs() < 1e-9);
        assert!((s2.batt.ah - 0.001).abs() < 1e-9);
        assert!((s2.fc.e - 18.0).abs() < 1e-9);

        // Backward time jump resets accumulators
        let mut s_reboot = s1;
        s_reboot.timestamp_ms = 100;
        integrator.integrate(&mut s_reboot, true);
        assert_eq!(s_reboot.batt.e, 0.0);
        assert_eq!(s_reboot.batt.ah, 0.0);
    }

    #[test]
    fn decode_control_ack_valid_and_short_input() {
        assert!(decode_control_ack(&[0u8; 9]).is_none());

        let mut payload = [0u8; TELEMETRY_CONTROL_ACK_SIZE];
        payload[0..2].copy_from_slice(&42u16.to_le_bytes());
        payload[2] = 1; // fan
        payload[3] = 1; // applied
        payload[4] = 0; // OK
        payload[5] = 2; // 2 attempts
        payload[6..10].copy_from_slice(&12_500u32.to_le_bytes()); // 12.5 ms

        let ack = decode_control_ack(&payload).expect("Valid 10B ACK frame");
        assert_eq!(ack.cmd_id, 42);
        assert_eq!(ack.cmd_kind, 1);
        assert!(ack.applied);
        assert_eq!(ack.status, 0);
        assert_eq!(ack.attempts, 2);
        assert_eq!(ack.roundtrip_us, 12_500);
        assert_eq!(ack.kind_label(), "FAN");
        assert!((ack.roundtrip_ms() - 12.5).abs() < 1e-9);

        let mut timeout_payload = [0u8; TELEMETRY_CONTROL_ACK_SIZE];
        timeout_payload[0..2].copy_from_slice(&43u16.to_le_bytes());
        timeout_payload[2] = 2; // sign
        timeout_payload[3] = 0; // not applied
        timeout_payload[4] = 1; // timeout
        timeout_payload[5] = 6;
        timeout_payload[6..10].copy_from_slice(&210_000u32.to_le_bytes());

        let timeout_ack = decode_control_ack(&timeout_payload).expect("Valid timeout ACK");
        assert!(!timeout_ack.applied);
        assert_eq!(timeout_ack.kind_label(), "SIGN");
        assert_eq!(timeout_ack.status, 1);
    }
}
