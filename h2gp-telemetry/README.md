# H2GP Telemetry Dashboard

[![Rust](https://img.shields.io/badge/rust-1.80%2B-orange.svg?logo=rust)](https://www.rust-lang.org)
[![CI](https://github.com/z3dn1k/kce-h2gp-telemetrie/actions/workflows/ci.yml/badge.svg)](https://github.com/z3dn1k/kce-h2gp-telemetrie/actions/workflows/ci.yml)
[![GUI](<https://img.shields.io/badge/GUI-egui%200.31-blue.svg>)](https://github.com/emilk/egui)
[![Tests](<https://img.shields.io/badge/tests-89%20passed-brightgreen.svg>)]()
[![Clippy](<https://img.shields.io/badge/clippy-zero%20warnings-brightgreen.svg>)]()
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-success.svg)]()
[![License](https://img.shields.io/badge/license-MIT-informational.svg)](LICENSE)

A high-performance, real-time telemetry acquisition, visualization, and diagnostic dashboard built in **Rust** using the immediate-mode **egui** framework. Developed for pit-lane endurance monitoring in the **Horizon Hydrogen Grand Prix (H2GP)** 1:10 scale hydrogen fuel cell RC car racing championship.

---

## Table of Contents

- [Overview](#overview)
- [Repository Structure](#repository-structure)
- [Key Features](#key-features)
- [Display Precision &amp; Rounding Standard (`RACE` vs `DETAIL`)](#display-precision--rounding-standard-race-vs-detail)
- [Architecture &amp; Concurrency](#architecture--concurrency)
- [Binary Communication Protocol](#binary-communication-protocol)
- [Crates &amp; Technical Justification](#crates--technical-justification)
- [Configuration (`config.toml`)](#configuration-configtoml)
- [Keyboard Shortcuts](#keyboard-shortcuts)
- [Getting Started](#getting-started)
- [Firmware Build &amp; Flash (PlatformIO)](#firmware-build--flash-platformio)
- [Testing &amp; Code Quality](#testing--code-quality)
- [License &amp; Author](#license--author)

---

## Overview

In the Horizon Hydrogen Grand Prix, vehicles are powered by a hybrid powertrain:

1. **Hydrogen Fuel Cell (PEMFC)** — delivers continuous baseline power from pressurized hydrogen gas.
2. **Battery / Capacitor Bank (BATT/CBANK)** — assists during high-draw acceleration bursts and absorbs regenerative energy.

Optimizing fuel consumption, managing capacitor state-of-charge, and preventing fuel cell membrane starvation requires instant, reliable trackside telemetry. This dashboard decodes raw binary sensor frames transmitted over ESP-NOW and USB (`H2GP v1` + CRC-16), displays live dual-channel power flows, detects physical anomalies, logs data to disk without blocking the UI thread, and provides bidirectional control commands with `CONTROL_ACK` delivery confirmation back from the vehicle's microcontroller.

---

## Repository Structure

```text
h2gp-telemetry/
├── src/                        # Rust desktop dashboard modules (main, ui, protocol, serial, ...)
├── firmware/
│   ├── mcu/MCU.ino             # Onboard car firmware (Seeed XIAO ESP32-C3 Rev3)
│   ├── receiver/receiver.ino   # Pit-lane USB <-> ESP-NOW receiver dongle firmware
│   ├── pio_src/                # PlatformIO C++ entry wrappers (mcu_entry.cpp, receiver_entry.cpp)
│   ├── platformio.ini          # Build profiles (bench, race, receiver, receiver_debug)
│   └── README.md               # Firmware build & upload reference
├── docs/                       # Technical documentation, implementation plans & archive/
├── data/data.csv               # Recorded sample dataset for offline Demo Mode
├── config.toml                 # Runtime thresholds, port defaults & display settings
└── Cargo.toml                  # Rust dependencies & build metadata
```

---

## Key Features

- **Asynchronous Multi-Threaded Pipeline**: Decoupled background worker threads (USB serial I/O, buffered CSV logging, and offline demo replay) communicate asynchronously with the 30 FPS egui UI loop via non-blocking `mpsc` channels, keeping the interface responsive even during serial timeouts or disk writes.
- **Dual-Channel Real-Time Oscilloscope**: Rolling history plots with customizable time windows (5s, 10s, 15s, 30s, 60s, 2m) across Bus Voltage, Current, Power, and Cumulative Energy.
- **Physical Comparison Dashboard**: Live comparison of the Battery/Capacitor bank vs. the Fuel Cell (Voltage, Current, Power, Die Temperature, Energy, Capacity, Shunt Voltage, and charging/discharging states).
- **Autonomous Anomaly Engine (`anomaly.rs`)**: Standalone rule engine detecting battery overcurrent, fuel cell voltage sag (starvation), cell overtemperature, and short-circuit flags.
- **Telemetry Freeze (Pause/Resume)**: Instantly pause the rolling chart with the `Space` key to inspect transient voltage sags and current spikes without missing background data logging.
- **Serial Port Auto-Detection**: Scans the host OS for available serial ports with dynamic dropdown selection and a live rescan (`↻`) button.
- **Connection Quality Metric (PPS)**: Real-time packets-per-second monitoring with dynamic color thresholds (Green: $\ge 10\text{ PPS}$, Orange: $1\text{--}9\text{ PPS}$, Red: $0\text{ PPS}$).
- **Instant PNG Screenshot Export**: Captures the entire dashboard UI state to timestamped PNG files (`screenshot_<timestamp>.png`) with transient toast notifications.
- **Live Stint Uptime Tracker**: Dynamic `[MM:SS]` timers tracking the duration of active live and demo sessions.
- **Bidirectional Uplink Control with `CONTROL_ACK`**: Transmit JSON commands to the car MCU for cooling fan mode (Auto, Manual, Off), PWM duty percentage (0–100%), and matrix display driver callsign, with real-time `Kind = 45` delivery & RTT confirmation in the UI.
- **Single-Point Non-Blocking Logging**: High-throughput buffered CSV streaming (`data.csv`) and anomaly logging (`anomalies.log`) decoupled from the rendering loop.
- **Offline Demo Mode**: Replay recorded historical telemetry with synthetic monotonic clocks at a steady 10 Hz for testing without physical hardware.

> **Engineering Bonus:** Enforces `#![forbid(unsafe_code)]` and builds cleanly with **zero compiler & Clippy warnings** (`cargo clippy -- -D warnings`) as well as zero warnings across all PlatformIO firmware targets.

---

## Display Precision & Rounding Standard (`RACE` vs `DETAIL`)

To eliminate jittering `xx.xxx` thousandth noise and keep the pit-crew dashboard instantly readable during a 4-hour endurance race, live numeric cards default to **`RACE` mode** (toggleable at any time with the **`M`** key or toolbar button).

| Quantity                           | `RACE` Mode (Default)                                                                                            | `DETAIL` Mode (`M` key)     | Notes                                           |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------ | ------------------------------- | ----------------------------------------------- |
| **Voltage (`V`)**          | **`0.01 V`** (2 decimals, e.g. `12.24 V`)                                                                | `0.001 V` (3 decimals)        | Monospace digits + threshold color              |
| **Current (`A`)**          | **`0.01 A`** (2 decimals, e.g. `2.41 A`)                                                                 | `0.001 A` (3 decimals)        | Green `< -0.2 A`, Amber/Red on overcurrent    |
| **Power (`W`)**            | **`0.01 W`** (2 decimals, e.g. `189.98 W`)                                                               | `0.001 W` (3 decimals)        | Derived on PC (`V × I`) if omitted by MCU    |
| **Temperature (`°C`)**    | **`0.1 °C`** (1 decimal, e.g. `28.5 °C`)                                                               | `0.1 °C` (1 decimal)         | Disconnected probe (`-127.0`) shown as `--` |
| **Energy (`J / kJ / MJ`)** | Auto-scaled: **`0 J`** (`<1 kJ`), **`7.12 kJ`** (`≥1 kJ`), **`1.25 MJ`** (`≥1 MJ`) | `0.01 J` (unscaled `J`)     | Prevents 8-digit overflow over 4h stints        |
| **Capacity (`mAh / Ah`)**  | Auto-scaled: **`150 mAh`** (`<1 Ah`), **`1.25 Ah`** (`≥1 Ah`)                                 | `0.0001 Ah` (unscaled `Ah`) | Clear mAh readout early in the stint            |
| **Card Refresh & Filter**    | **5 Hz** (`200 ms`) + light EMA (`α = 0.35`)                                                            | Live raw every frame            | Critical anomalies bypass smoothing immediately |

> **Raw Precision Guarantee:** Rounding, unit auto-scaling, and 5 Hz card cadence apply **exclusively to the live UI metric cards**. `data.csv` logging, the real-time oscilloscope plots, anomaly detection (`anomaly.rs`), and post-race reports (`report.rs`) always operate on **full raw sensor precision** with zero delay.

---

## Architecture & Concurrency

The wireless telemetry chain connects the onboard vehicle controller to the pit-lane desktop dashboard via an ESP-NOW bridge, while the Rust UI isolates serial/demo I/O from rendering via type-safe `std::sync::mpsc` channels:

```
┌───────────────────────────┐   ESP-NOW (ch 1)   ┌────────────────────────────────┐
│   Car MCU (mcu/MCU.ino)   │ ─────────────────▶ │ Pit Dongle (receiver.ino)      │
│  Seeed XIAO ESP32-C3 Rev3 │ ◀───────────────── │ Seeed XIAO ESP32-C3 (13 dBm)   │
│  2× INA228, Finder, Fan   │  12B Ctrl + ACK    │ Bridges ESP-NOW ◀─▶ H2GP v1 USB │
└───────────────────────────┘                    └───────────────┬────────────────┘
                                                                 │ USB CDC 115200 Bd
                                                                 ▼
┌────────────────────────────────┐               ┌────────────────────────────────┐
│      Serial Worker Thread      │               │       Demo Replay Thread       │
│          (serial.rs)           │               │           (demo.rs)            │
│  - Non-blocking USB streaming  │               │  - Reads recorded data.csv     │
│  - "H2GP" v1 + CRC-16 verify   │               │  - Synthetic monotonic clock   │
│  - Main / Compact / Aux / ACK  │               │  - 10 Hz steady sample rate    │
└───────────────┬────────────────┘               └───────────────┬────────────────┘
                │             mpsc::Sender<TelemetrySample>      │
                └────────────────────────┬───────────────────────┘
                                         │
                                         ▼ mpsc::Receiver<TelemetrySample>
                        ┌─────────────────────────────────┐
                        │      Immediate-Mode UI Loop     │
                        │       (main.rs & ui.rs)         │
                        │  - eframe / egui 30 FPS render  │
                        │  - Standalone Anomaly Engine    │
                        │  - Rolling DataManager buffer   │
                        │  - CONTROL_ACK delivery badge   │
                        └────────────────┬────────────────┘
                                         │ mpsc::Sender<String>
                                         ▼ (Outgoing JSON uplink: fan / sign)
                        ┌─────────────────────────────────┐
                        │   Pit Dongle -> Car MCU Uplink  │
                        │  - Up to 6× ESP-NOW retries     │
                        │  - Returns Kind 45 CONTROL_ACK  │
                        └─────────────────────────────────┘
```

- **Graceful Thread Shutdown**: Thread lifecycles are governed by `Arc<AtomicBool>`. Threads cleanly terminate upon disconnection or window closing (`impl Drop for TelemetryApp`).
- **Batch-Draining Circular Buffer**: `DataManager` accumulates data up to `max_history + batch_size` before executing amortized $O(1)$ batch slices (`history.drain(0..batch_size)`), avoiding costly single-element memory shifts.
- **Clock Monotonicity Guard**: Prevents "Z-fold" graphical spaghetti artifacts caused by MCU resets by detecting non-monotonic timestamps and resetting buffers.

---

## Binary Communication Protocol

To minimize serial bus latency and transmission overhead, raw text CSV streaming was replaced with a packed binary framing protocol.

### Frame Layout (`H2GP v1`, 10-byte header + CRC-16/CCITT-FALSE):

```
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|       'H'     |      '2'      |      'G'      |      'P'      |  Magic (0x48, 0x32, 0x47, 0x50)
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|  Version (1)  |     Kind      |       Payload Length (LE)     |  Kind (1=Main 88B, 2=Compact 12B, 42=Aux, 45=Control ACK)
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|    CRC-16/CCITT-FALSE (LE)    |                                  Payload Data...
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

*(Legacy frames with `byte[4] == Kind`, `byte[5] == 0`, and no CRC remain supported as a parser fallback.)*

### INA228 Dual-Channel Registers & Embedded AUX (`Kind = 1`, 88 bytes):

Bytes `16..44` (Battery) and `44..72` (Fuel Cell) carry two 28-byte raw register slices from **Texas Instruments INA228** power monitors, followed by a 16-byte embedded Rev3 auxiliary block at `72..88`:

- **Bus Voltage ($V$)**: 24-bit unsigned $\times 0.0001953125\text{ V}$
- **Current ($I$)**: 20-bit signed (LSB-aligned) with sign-extension $\times \frac{32.0}{524288.0}\text{ A}$
- **Shunt Voltage ($V_{shunt}$)**: 20-bit signed $\times 0.0003125\text{ mV}$
- **Die Temperature ($T$)**: 16-bit signed $\times \frac{1.0}{128.0}\,^\circ\text{C}$
- **Power ($P$)**: 24-bit unsigned $\times (3.2 \times I_{LSB})\text{ W}$ (auto-derived as $V \cdot I$ if omitted)
- **Energy ($E$)**: 40-bit unsigned $\times (16.0 \times P_{LSB})\text{ J}$
- **Charge ($Ah$)**: 40-bit signed $\times \frac{I_{LSB}}{3600.0}\text{ Ah}$
- **Embedded Rev3 AUX (`72..88`)**: 4× DS18B20 temperatures (`i16`, `raw / 16.0`), sensor valid mask & count, fan PWM duty & mode (`0=Auto, 1=Manual, 2=Off`), fan control temperature (`raw / 128.0`), and power-stage flags (`0x01=SHORT`, `0x02=PURGE`).

### Compact ESP32 Packet (`Kind = 2`, 12 bytes payload — Minimal Bandwidth Mode):

To minimize radio/USB traffic from the ESP32, the vehicle MCU can send just **12 bytes** of raw measurements (`22 bytes` total with frame header) instead of full 88-byte INA228 register dumps:

- Bytes `0..6` (`batt`) and `6..12` (`fc`), Little Endian: `V_mV` (`u16`), `I_mA` (`i16`), `T_d10` (`i16`, tenths of °C; `i16::MIN` = disconnected).
- **Computed on PC (`protocol::PcChannelIntegrator`)**: instantaneous power ($P = V \cdot I$), cumulative energy ($E$ in J), cumulative charge ($Ah$), SMA/EMA smoothing, power-mix ratio, and anomaly checks. Full `Kind = 1` frames with omitted power/energy registers also fall back to PC-side calculation automatically.

### AUX Packet (`Kind = 42`, 15 bytes standalone):

Contains standalone power board Rev3 auxiliary diagnostics when sent outside `Kind = 1`:

- Up to 4 external temperature sensors ($T = \text{raw} / 16.0\,^\circ\text{C}$; sentinel `i16::MIN` maps to $-127.0\,^\circ\text{C}$ for disconnected probes).
- Fuel cell conditioning bitmask flags (`0x01`: Short-circuiting / *Zkracování*, `0x02`: Hydrogen Purge / *Odvod*).
- Active fan PWM duty percentage and commanded fan mode (`Auto`, `Manual`, `Off`).

### Control ACK Packet (`Kind = 45`, 10 bytes):

Sent by `receiver.ino` back to the Rust UI after an uplink JSON command (`fan` or `sign`) is acknowledged by the car MCU or exhausts retries:

- `cmd_id` (`u16 LE`), `cmd_kind` (`u8`: `1=FAN, 2=SIGN`), `applied` (`u8`), `status` (`u8`: `0=OK, 1=Timeout`), `attempts` (`u8`), `roundtrip_us` (`u32 LE`).
- Rendered in the bottom Control Panel footer (`✓ FAN OK · 12.0 ms (1×)` or `✗ SIGN TIMEOUT (6×)`).

---

## Crates & Technical Justification

| Crate                                | Version  | Justification & Purpose                                                                                                             |
| ------------------------------------ | -------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| **`eframe` / `egui`**      | `0.31` | Pure Rust immediate-mode GUI. Guaranteed 30–60 FPS rendering with zero Garbage Collector pauses, crucial for high-speed telemetry. |
| **`egui_plot`**              | `0.31` | Native, GPU-accelerated 2D plotting tightly integrated with egui without webview overhead.                                          |
| **`serialport`**             | `4.5`  | Cross-platform USB virtual COM port driver supporting non-blocking timeouts and port auto-detection.                                |
| **`serde` & `serde_json`** | `1.0`  | Compile-time derived serialization for bidirectional uplink JSON commands and TOML configs.                                         |
| **`toml`**                   | `0.8`  | Human-readable configuration parsing and generation for non-recompiled runtime parameter tuning.                                    |
| **`thiserror`**              | `2.0`  | Ergonomic, zero-cost, type-safe custom error enum (`TelemetryError`) replacing generic panics.                                    |
| **`image`**                  | `0.25` | Lightweight pure-Rust RGBA pixel buffer decoding and PNG export without native C dependencies.                                      |

---

## Configuration (`config.toml`)

Parameters are loaded at startup from `config.toml`. If missing, a commented configuration file with safe defaults is automatically generated:

```toml
serial_baud_rate = 115200
default_port = "COM3"
buffer_capacity = 1200
sma_window = 10
anomaly_batt_overcurrent_a = 15.0
anomaly_fc_vsag_v = 9.0
anomaly_fc_min_v = 2.0
anomaly_batt_overtemp_c = 45.0
anomaly_queue_capacity = 10
ui_refresh_interval_ms = 33
default_chart_window_s = 30.0
default_driver_code = "SKL"
default_fan_duty = 70
demo_interval_ms = 100
compact_race_display = true
metric_update_interval_ms = 200
display_smoothing_alpha = 0.35
```

---

## Keyboard Shortcuts

|      Shortcut      | Action               | Description                                                      |
| :-----------------: | -------------------- | ---------------------------------------------------------------- |
|   **`1`**   | Voltage Tab          | Switches oscilloscope to Bus Voltage (V)                         |
|   **`2`**   | Current Tab          | Switches oscilloscope to Current Draw (A)                        |
|   **`3`**   | Power Tab            | Switches oscilloscope to Instantaneous Power (W)                 |
|   **`4`**   | Energy Tab           | Switches oscilloscope to Cumulative Energy (J)                   |
| **`Space`** | Pause / Resume       | Freezes rolling chart updates for detailed spike inspection      |
|   **`R`**   | Recenter Chart       | Restores live auto-following chart bounds                        |
|   **`M`**   | Precision Mode       | Toggles `RACE` (2 decimals, kJ/mAh) vs `DETAIL` (3 decimals) |
|   **`P`**   | Post-Race Report     | Opens/closes analytics summary and HTML/Markdown export modal    |
|   **`C`**   | Connect / Disconnect | Toggles live serial connection on the selected port              |
|   **`D`**   | Demo Mode            | Toggles offline replay simulation from `data.csv`              |

> **Smart Focus Isolation**: Shortcuts are gated by `!ctx.wants_keyboard_input()`. When editing text fields (such as entering driver code or custom port names), keystrokes are treated as regular text.

---

## Getting Started

### Prerequisites

- [Rust Toolchain](https://rustup.rs/) (version 1.80 or newer recommended)

### Build & Run

```bash
# Clone repository
git clone https://github.com/z3dn1k/kce-h2gp-telemetrie.git
cd kce-h2gp-telemetrie/h2gp-telemetry

# Run application
cargo run --release
# s release verzi muzou byt loading problemy takze kdyby to nefungovalo:
cargo run
```

1. **Offline Demo Simulation**: Press **`D`** on your keyboard (or click **DEMO (D)** in the toolbar). Live graphs, rolling stats, and telemetry feeds will instantly start playing back from `data.csv`.
2. **Live Vehicle Connection**: Connect your USB telemetry receiver, click **`↻`** to detect the port, select it from the dropdown, and press **`C`** (or click **CONNECT**).

---

## Firmware Build & Flash (PlatformIO)

Both onboard and pit-lane boards run on **Seeed Studio XIAO ESP32-C3** (`80 MHz`, `ARDUINO_USB_MODE=1`, `ARDUINO_USB_CDC_ON_BOOT=1`). Detailed setup is in [`firmware/README.md`](firmware/README.md).

| PlatformIO Environment                    | Target Board                           | Intended Use                                                                                                                           |
| ----------------------------------------- | -------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| **`xiao_esp32c3_bench`**          | Car MCU (`mcu/MCU.ino`)              | **Testing with MCU only** (direct USB cable to PC, `H2GP_MIRROR_USB=1`, simulates INA228 when sensors are not attached)        |
| **`xiao_esp32c3_race`**           | Car MCU (`mcu/MCU.ino`)              | **Racing and/or wireless testing with receiver** (real INA228 I²C sensors, ESP-NOW auto-unicast pairing, `H2GP_MIRROR_USB=0`) |
| **`xiao_esp32c3_receiver`**       | Pit Dongle (`receiver/receiver.ino`) | **Pit-lane USB receiver** (clean binary `H2GP v1` + CRC-16 stream for the Rust dashboard)                                      |
| **`xiao_esp32c3_receiver_debug`** | Pit Dongle (`receiver/receiver.ino`) | **Receiver diagnostics** on Serial Monitor (prints STA MAC, packet/drop counters, chip temp, and ACK RTT)                        |

```bash
cd firmware

# Build all firmware targets
pio run

# Upload MCU firmware for bench testing (MCU only via USB)
pio run -e xiao_esp32c3_bench --target upload

# Upload onboard MCU firmware (racing and/or testing with receiver)
pio run -e xiao_esp32c3_race --target upload

# Upload pit-lane receiver dongle (PC)
pio run -e xiao_esp32c3_receiver --target upload
```

> **Linux serial permissions (`/dev/ttyACM0`)**: Add your user to `uucp,lock` (Arch/CachyOS) or `dialout` (Ubuntu/Debian) and re-login/reboot.

---

## Testing & Code Quality

```bash
# Run unit tests (89 passed, 1 ignored)
cargo test

# Run formatting & strict Clippy linter
cargo fmt --check
cargo clippy -- -D warnings

# Build complete offline HTML documentation
cargo doc --no-deps --open
```

### Test Suite Summary:

- **`protocol::tests` (29 tests)**: Sign extension (20-bit and 40-bit), INA228 LSB conversions, PC-side power derivation, compact 12-byte ESP32 packet decoding, `PcChannelIntegrator`, CRC-16/CCITT-FALSE, embedded 16B Rev3 AUX, and binary `CONTROL_ACK` (`Kind = 45`) decoding.
- **`display::tests` (5 tests)**: Race vs Detail rounding, zero sanitization, `J -> kJ -> MJ` and `mAh -> Ah` auto-scaling, disconnected probe `--` rendering, threshold coloring, and 5 Hz cadence + critical spike bypass.
- **`datamanager::tests` (7 tests)**: Monotonicity reset guards, SMA rolling averages, min/max tracking, batch buffer draining, and summary exports.
- **`config::tests` (8 tests)**: TOML serialization round-trips, legacy partial TOML backward compatibility, default fallback handling, range validation, and disk persistence.
- **`anomaly::tests` (10 tests)**: Voltage sag detection, overcurrent triggers, thermal safety limits, condition flags, and concurrent channel/aux short detection.
- **`serial::tests` (8 tests)**: Port detection, max payload bounds, `H2GP v1` + CRC-16 frame parsing, legacy fallback headers, embedded AUX roundtrip, and `CONTROL_ACK` roundtrip.
- **`demo::tests` (3 tests: 2 active, 1 ignored)**: CSV line parsing and validation rejection.
- **`logger::tests` (3 tests)**: CSV header creation, anomaly formatted output, and immediate flush persistence.
- **`report::tests` (6 tests)**: HTML/Markdown generation, HTML escaping, energy delta/regen calculations, timestamp slug formatting, and offline CSV analysis.
- **`main::tests` (11 tests)**: Connection state transitions, uptime formatting, pause toggles, precision mode toggle, PPS reset, zoom controls, recenter, health badges, bounded alert queue rotation, report modal triggering, and `CONTROL_ACK` badge formatting.

---

## License & Author

Developed by **Jan Zedník** (`z3dn1k`) for secondary school graduation thesis (*maturitní práce*) & **H2GP Racing Team**.

Released under the **[MIT License](LICENSE)**.
