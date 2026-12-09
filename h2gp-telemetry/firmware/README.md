# H2GP Rev3 Firmware (Seeed Studio XIAO ESP32-C3)

Firmware pro bezdrátový telemetrický řetězec na desce **PRUMKAGP • MCU • REV.3**:

```text
mcu/MCU.ino (XIAO ESP32-C3 v autě)
   ├── ESP-NOW (kanál 1, 88 B main / 12 B compact) ──▶ receiver/receiver.ino (XIAO ESP32-C3 u PC)
   └── USB CDC 115200 Bd (H2GP v1 + CRC-16)       ◀── JSON uplink ("fan" / "sign") + CONTROL_ACK (Kind 45)
```

## Struktura složky

- [`mcu/MCU.ino`](mcu/MCU.ino) – Firmware pro desku v autě (2× INA228 I²C, Finder 36.11 `esp_timer` spínání, Q1/Q2 řízení, DS18B20 1-Wire, 25 kHz PWM ventilátoru přes Q5, ESP-NOW vysílání + USB mirror).
- [`receiver/receiver.ino`](receiver/receiver.ino) – Pit-lane přijímač (ESP-NOW ↔ USB `H2GP v1` + CRC-16 bridge, fronta uplink příkazů s opakováním a zpětným potvrzením `Kind = 45`).
- [`pio_src/`](pio_src/) – Vstupní C++ wrappery pro PlatformIO (`mcu_entry.cpp`, `receiver_entry.cpp`), které oddělují kompilaci obou sketchů.
- [`platformio.ini`](platformio.ini) – Konfigurace build profilů PlatformIO (`seeed_xiao_esp32c3`, `80 MHz`, `ARDUINO_USB_MODE=1`, `ARDUINO_USB_CDC_ON_BOOT=1`).

## Build a nahrávání (PlatformIO)

Spouštěj ze složky `h2gp-telemetry/firmware/` (nebo s `-d h2gp-telemetry/firmware`):

| Prostředí | Cíl | Použití |
|---|---|---|
| `xiao_esp32c3_bench` | Auto (`mcu/MCU.ino`) | **Testování jen s MCU** (přímý USB kabel do PC, `H2GP_MIRROR_USB=1`, simuluje INA228 pokud čipy chybí) |
| `xiao_esp32c3_race` | Auto (`mcu/MCU.ino`) | **Závodění a/nebo testování s receiverem** (reálné INA228 `0x41`/`0x40`, ESP-NOW auto-unicast, `H2GP_MIRROR_USB=0`) |
| `xiao_esp32c3_receiver` | Dongle (`receiver/receiver.ino`) | Ostrý pit-lane přijímač (čistý binární USB proud pro Rust dashboard) |
| `xiao_esp32c3_receiver_debug` | Dongle (`receiver/receiver.ino`) | Diagnostika na Serial Monitoru (tiskne MAC, statistiky RF a RTT) |

```bash
# Kompilace všech profilů
pio run

# Nahrání pro testování jen s MCU přes USB
pio run -e xiao_esp32c3_bench --target upload

# Nahrání do auta (závodění / testování s receiverem)
pio run -e xiao_esp32c3_race --target upload

# Nahrání do PC donglu
pio run -e xiao_esp32c3_receiver --target upload

# Nahrání ladicího přijímače + Serial Monitor (115200 Bd)
pio run -e xiao_esp32c3_receiver_debug --target upload monitor
```

## Oprávnění sériového portu na Linuxu (`/dev/ttyACM0`)

Pokud `esptool` hlásí `Permission denied: '/dev/ttyACM0'`:
- **Arch / CachyOS**: `sudo usermod -aG uucp,lock $USER`
- **Ubuntu / Debian**: `sudo usermod -aG dialout $USER`

Po přidání do skupiny se odhlas a přihlas (nebo restartuj PC).
