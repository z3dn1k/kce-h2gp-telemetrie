//! # USB Serial Port Communication & Frame Stream Synchronization
//!
//! Handles low-level I/O over the USB Virtual COM port, frame synchronization
//! searching for ASCII `"H2GP"` magic bytes (`0x48`, `0x32`, `0x47`, `0x50`),
//! binary packet unpacking, and bidirectional command uplink to the car's MCU.

use crate::error::TelemetryError;
use crate::logger;
use crate::protocol::{
    decode_compact_channels, decode_control_ack, decode_embedded_rev3_aux, decode_ina_channel,
    decode_rev3_aux, usb_crc16, PcChannelIntegrator, TelemetrySample,
    TELEMETRY_COMPACT_PACKET_SIZE, TELEMETRY_CONTROL_ACK_SIZE, TELEMETRY_KIND_AUX,
    TELEMETRY_KIND_COMPACT, TELEMETRY_KIND_CONTROL_ACK, TELEMETRY_PACKET_SIZE,
};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

const USB_FRAME_MAGIC: [u8; 4] = [0x48, 0x32, 0x47, 0x50]; // "H2GP" in ASCII
const USB_FRAME_VERSION: u8 = 1;
const USB_HEADER_SIZE: usize = 10;
const USB_KIND_MAIN_TELEMETRY: u8 = 1;

/// Maximum acceptable telemetry payload size in bytes.
/// Frames claiming a larger payload are treated as false sync matches and discarded.
const MAX_PAYLOAD_SIZE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UsbFrameHeader {
    kind: u8,
    payload_len: usize,
    expected_crc: Option<u16>,
}

/// Parses a 10-byte `H2GP` USB frame header.
/// Supports v1 frames (`version = 1`, `kind = byte[5]`, CRC-16 in `byte[8..10]`)
/// as well as legacy frames (`kind` in `byte[4]`, `byte[5] == 0`, no CRC).
fn parse_usb_frame_header(header: &[u8]) -> Option<UsbFrameHeader> {
    if header.len() < USB_HEADER_SIZE || header[0..4] != USB_FRAME_MAGIC {
        return None;
    }

    let payload_len = u16::from_le_bytes([header[6], header[7]]) as usize;
    if payload_len == 0 || payload_len > MAX_PAYLOAD_SIZE {
        return None;
    }

    let b4 = header[4];
    let b5 = header[5];
    let crc = u16::from_le_bytes([header[8], header[9]]);

    if b4 == USB_FRAME_VERSION && b5 != 0 {
        return Some(UsbFrameHeader {
            kind: b5,
            payload_len,
            expected_crc: Some(crc),
        });
    }

    if b5 == 0
        && matches!(
            b4,
            USB_KIND_MAIN_TELEMETRY | TELEMETRY_KIND_COMPACT | TELEMETRY_KIND_AUX
        )
    {
        return Some(UsbFrameHeader {
            kind: b4,
            payload_len,
            expected_crc: None,
        });
    }

    None
}

/// Scans the operating system for currently connected serial communication ports.
///
/// Returns a list of system port names (e.g. `["/dev/ttyUSB0", "/dev/ttyACM0"]` on Linux,
/// or `["COM3", "COM4"]` on Windows). If no ports are found or scanning fails, returns an empty vector.
pub fn detect_available_ports() -> Vec<String> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.port_name)
        .collect()
}

/// Spawns a background thread to manage USB serial I/O.
///
/// Continuously reads from the specified serial port while `is_running` is true,
/// re-aligns stream frames on sync sequence boundaries, decodes telemetry samples,
/// and dispatches them to the UI thread via `tx`. Concurrently polls `cmd_rx` to
/// transmit uplink JSON commands back to the microcontroller.
pub fn start_serial_thread(
    port_name: String,
    baud_rate: u32,
    tx: Sender<TelemetrySample>,
    cmd_rx: Receiver<String>,
    is_running: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if let Err(e) = run_serial_loop(&port_name, baud_rate, &tx, &cmd_rx, &is_running) {
            eprintln!("[serial] {}", e);
        }
        println!("[serial] Thread terminated cleanly.");
    })
}

/// Inner serial loop extracted as a function returning Result.
///
/// This pattern keeps the thread spawn boilerplate minimal while allowing
/// the core logic to use the `?` operator for clean, readable error propagation.
fn run_serial_loop(
    port_name: &str,
    baud_rate: u32,
    tx: &Sender<TelemetrySample>,
    cmd_rx: &Receiver<String>,
    is_running: &AtomicBool,
) -> Result<(), TelemetryError> {
    println!(
        "Serial thread started on port: {} at {} baud",
        port_name, baud_rate
    );

    let mut port = serialport::new(port_name, baud_rate)
        .timeout(Duration::from_millis(20))
        .open()
        .map_err(|e| TelemetryError::SerialOpen {
            port: port_name.to_string(),
            baud: baud_rate,
            source: e,
        })?;

    let mut clone_port = port.try_clone().map_err(|e| TelemetryError::SerialClone {
        port: port_name.to_string(),
        source: e,
    })?;

    let mut buffer: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 1024];
    let serial_start_time = std::time::Instant::now();
    let mut integrator = PcChannelIntegrator::default();

    while is_running.load(Ordering::Relaxed) {
        // Check for outgoing commands from the UI
        while let Ok(command_str) = cmd_rx.try_recv() {
            let formatted = format!("{}\n", command_str);
            if let Err(e) = clone_port.write_all(formatted.as_bytes()) {
                eprintln!("[serial] Failed to send command '{}': {}", command_str, e);
            } else {
                println!("[serial] TX → MCU: {}", command_str);
            }
        }

        // Read incoming data from the serial port
        match port.read(&mut chunk) {
            Ok(n) if n > 0 => {
                buffer.extend_from_slice(&chunk[..n]);

                while buffer.len() >= USB_HEADER_SIZE {
                    if let Some(pos) = buffer.windows(4).position(|w| w == USB_FRAME_MAGIC) {
                        if pos > 0 {
                            buffer.drain(0..pos);
                        }
                    } else {
                        let keep = buffer.len().min(3);
                        let discard_to = buffer.len() - keep;
                        buffer.drain(0..discard_to);
                        break;
                    }

                    if buffer.len() < USB_HEADER_SIZE {
                        break;
                    }

                    let Some(header) = parse_usb_frame_header(&buffer[..USB_HEADER_SIZE]) else {
                        buffer.drain(0..4); // discard invalid header / false magic match and resync
                        continue;
                    };

                    let frame_length = USB_HEADER_SIZE + header.payload_len;
                    if buffer.len() < frame_length {
                        break;
                    }

                    let payload = &buffer[USB_HEADER_SIZE..frame_length];
                    if let Some(expected_crc) = header.expected_crc {
                        if usb_crc16(payload) != expected_crc {
                            buffer.drain(0..4); // corrupted payload, discard magic and resync
                            continue;
                        }
                    }

                    if header.kind == USB_KIND_MAIN_TELEMETRY
                        && payload.len() == TELEMETRY_PACKET_SIZE
                    {
                        let batt_data = decode_ina_channel(&payload[16..44]);
                        let fc_data = decode_ina_channel(&payload[44..72]);
                        let has_embedded_aux = payload[72..88].iter().any(|&b| b != 0);
                        let rev3_aux = if has_embedded_aux {
                            decode_embedded_rev3_aux(&payload[72..88])
                        } else {
                            Default::default()
                        };

                        let mut sample = TelemetrySample {
                            timestamp_ms: serial_start_time.elapsed().as_millis() as u32,
                            batt: batt_data,
                            fc: fc_data,
                            rev3_aux,
                            has_channel_data: true,
                            has_rev3_aux: has_embedded_aux,
                            control_ack: None,
                        };

                        integrator.integrate(&mut sample, false);
                        logger::append_to_csv(&sample, "data.csv");
                        tx.send(sample)
                            .map_err(|_| TelemetryError::ChannelDisconnected)?;
                    } else if header.kind == TELEMETRY_KIND_COMPACT
                        && payload.len() >= TELEMETRY_COMPACT_PACKET_SIZE
                    {
                        if let Some((batt_data, fc_data)) = decode_compact_channels(payload) {
                            let mut sample = TelemetrySample {
                                timestamp_ms: serial_start_time.elapsed().as_millis() as u32,
                                batt: batt_data,
                                fc: fc_data,
                                rev3_aux: Default::default(),
                                has_channel_data: true,
                                has_rev3_aux: false,
                                control_ack: None,
                            };

                            integrator.integrate(&mut sample, true);
                            logger::append_to_csv(&sample, "data.csv");
                            tx.send(sample)
                                .map_err(|_| TelemetryError::ChannelDisconnected)?;
                        }
                    } else if header.kind == TELEMETRY_KIND_AUX {
                        let aux_data = decode_rev3_aux(payload);
                        let sample = TelemetrySample {
                            timestamp_ms: serial_start_time.elapsed().as_millis() as u32,
                            batt: Default::default(),
                            fc: Default::default(),
                            rev3_aux: aux_data,
                            has_channel_data: false,
                            has_rev3_aux: true,
                            control_ack: None,
                        };

                        tx.send(sample)
                            .map_err(|_| TelemetryError::ChannelDisconnected)?;
                    } else if header.kind == TELEMETRY_KIND_CONTROL_ACK
                        && payload.len() >= TELEMETRY_CONTROL_ACK_SIZE
                    {
                        if let Some(ack) = decode_control_ack(payload) {
                            let sample = TelemetrySample {
                                timestamp_ms: serial_start_time.elapsed().as_millis() as u32,
                                control_ack: Some(ack),
                                ..Default::default()
                            };

                            tx.send(sample)
                                .map_err(|_| TelemetryError::ChannelDisconnected)?;
                        }
                    }

                    buffer.drain(0..frame_length);
                }
            }
            Ok(_) => {}
            Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => {
                let fatal = matches!(
                    e.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::PermissionDenied
                        | std::io::ErrorKind::ConnectionReset
                );
                if fatal {
                    eprintln!("[serial] Fatal error (device disconnected?): {}", e);
                    break;
                }
                eprintln!("[serial] Read error: {}", e);
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_available_ports_does_not_panic() {
        let ports = detect_available_ports();
        // Just verify it returns a valid vector without crashing
        let _ = ports.len();
    }

    #[test]
    fn test_max_payload_constant() {
        assert_eq!(MAX_PAYLOAD_SIZE, 256);
    }

    #[test]
    fn test_usb_frame_magic_bytes() {
        assert_eq!(&USB_FRAME_MAGIC, b"H2GP");
    }

    #[test]
    fn parse_usb_frame_header_v1_valid() {
        let mut hdr = [0u8; USB_HEADER_SIZE];
        hdr[0..4].copy_from_slice(&USB_FRAME_MAGIC);
        hdr[4] = USB_FRAME_VERSION;
        hdr[5] = USB_KIND_MAIN_TELEMETRY;
        hdr[6..8].copy_from_slice(&88u16.to_le_bytes());
        hdr[8..10].copy_from_slice(&0xABCDu16.to_le_bytes());

        let parsed = parse_usb_frame_header(&hdr).expect("Valid v1 header");
        assert_eq!(parsed.kind, USB_KIND_MAIN_TELEMETRY);
        assert_eq!(parsed.payload_len, 88);
        assert_eq!(parsed.expected_crc, Some(0xABCD));
    }

    #[test]
    fn parse_usb_frame_header_legacy_fallback() {
        let mut hdr = [0u8; USB_HEADER_SIZE];
        hdr[0..4].copy_from_slice(&USB_FRAME_MAGIC);
        hdr[4] = USB_KIND_MAIN_TELEMETRY;
        hdr[5] = 0;
        hdr[6..8].copy_from_slice(&88u16.to_le_bytes());

        let parsed = parse_usb_frame_header(&hdr).expect("Legacy header fallback");
        assert_eq!(parsed.kind, USB_KIND_MAIN_TELEMETRY);
        assert_eq!(parsed.payload_len, 88);
        assert_eq!(parsed.expected_crc, None);
    }

    #[test]
    fn parse_usb_frame_header_rejects_oversized_and_bad_magic() {
        let mut bad_magic = [0u8; USB_HEADER_SIZE];
        bad_magic[0..4].copy_from_slice(b"BAD!");
        bad_magic[4] = USB_FRAME_VERSION;
        bad_magic[5] = USB_KIND_MAIN_TELEMETRY;
        bad_magic[6..8].copy_from_slice(&88u16.to_le_bytes());
        assert!(parse_usb_frame_header(&bad_magic).is_none());

        let mut oversized = [0u8; USB_HEADER_SIZE];
        oversized[0..4].copy_from_slice(&USB_FRAME_MAGIC);
        oversized[4] = USB_FRAME_VERSION;
        oversized[5] = USB_KIND_MAIN_TELEMETRY;
        oversized[6..8].copy_from_slice(&((MAX_PAYLOAD_SIZE + 1) as u16).to_le_bytes());
        assert!(parse_usb_frame_header(&oversized).is_none());
    }

    #[test]
    fn roundtrip_v1_frame_crc_and_embedded_aux() {
        let mut payload = [0u8; TELEMETRY_PACKET_SIZE];
        // BATT: 12.0 V, 3.5 A
        payload[16 + 4..16 + 8].copy_from_slice(&61440u32.to_le_bytes());
        payload[16 + 10..16 + 14].copy_from_slice(&57344i32.to_le_bytes());
        // Embedded AUX at 72..88: T0 = 28.0 C (448), fan 70%, Manual, flags = 0x01 (SHORT)
        payload[72..74].copy_from_slice(&448i16.to_le_bytes());
        payload[74..76].copy_from_slice(&i16::MIN.to_le_bytes());
        payload[76..78].copy_from_slice(&i16::MIN.to_le_bytes());
        payload[78..80].copy_from_slice(&i16::MIN.to_le_bytes());
        payload[80] = 0x01; // validMask
        payload[81] = 1; // sensorCount
        payload[82] = 70; // fanDuty
        payload[83] = 1; // fanMode = Manual
        payload[84..86].copy_from_slice(&(30 * 128i16).to_le_bytes());
        payload[86..88].copy_from_slice(&0x0001u16.to_le_bytes());

        let crc = usb_crc16(&payload);
        let mut hdr = [0u8; USB_HEADER_SIZE];
        hdr[0..4].copy_from_slice(&USB_FRAME_MAGIC);
        hdr[4] = USB_FRAME_VERSION;
        hdr[5] = USB_KIND_MAIN_TELEMETRY;
        hdr[6..8].copy_from_slice(&(TELEMETRY_PACKET_SIZE as u16).to_le_bytes());
        hdr[8..10].copy_from_slice(&crc.to_le_bytes());

        let parsed = parse_usb_frame_header(&hdr).expect("Valid v1 header");
        assert_eq!(parsed.expected_crc, Some(crc));
        assert_eq!(usb_crc16(&payload), crc);

        let batt = decode_ina_channel(&payload[16..44]);
        assert!((batt.v - 12.0).abs() < 1e-6);
        assert!((batt.i - 3.5).abs() < 1e-5);

        let aux = decode_embedded_rev3_aux(&payload[72..88]);
        assert!(aux.valid);
        assert_eq!(aux.fan_duty_percent, 70);
        assert_eq!(aux.fan_mode, 1);
        assert!((aux.temperature_c[0] - 28.0).abs() < 1e-6);
        assert_eq!(aux.flags, 0x0001);
    }

    #[test]
    fn roundtrip_v1_control_ack_frame() {
        let mut payload = [0u8; TELEMETRY_CONTROL_ACK_SIZE];
        payload[0..2].copy_from_slice(&7u16.to_le_bytes());
        payload[2] = 2; // SIGN
        payload[3] = 1; // applied
        payload[4] = 0; // OK
        payload[5] = 1; // 1 attempt
        payload[6..10].copy_from_slice(&4_250u32.to_le_bytes());

        let crc = usb_crc16(&payload);
        let mut hdr = [0u8; USB_HEADER_SIZE];
        hdr[0..4].copy_from_slice(&USB_FRAME_MAGIC);
        hdr[4] = USB_FRAME_VERSION;
        hdr[5] = TELEMETRY_KIND_CONTROL_ACK;
        hdr[6..8].copy_from_slice(&(TELEMETRY_CONTROL_ACK_SIZE as u16).to_le_bytes());
        hdr[8..10].copy_from_slice(&crc.to_le_bytes());

        let parsed = parse_usb_frame_header(&hdr).expect("Valid v1 CONTROL_ACK header");
        assert_eq!(parsed.kind, TELEMETRY_KIND_CONTROL_ACK);
        assert_eq!(parsed.payload_len, TELEMETRY_CONTROL_ACK_SIZE);
        assert_eq!(parsed.expected_crc, Some(crc));
        assert_eq!(usb_crc16(&payload), crc);

        let ack = decode_control_ack(&payload).expect("Valid decoded ACK");
        assert_eq!(ack.cmd_id, 7);
        assert_eq!(ack.kind_label(), "SIGN");
        assert!(ack.applied);
        assert_eq!(ack.attempts, 1);
        assert!((ack.roundtrip_ms() - 4.25).abs() < 1e-9);
    }
}
