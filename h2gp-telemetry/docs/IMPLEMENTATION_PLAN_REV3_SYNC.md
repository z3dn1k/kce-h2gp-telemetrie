# Implementační plán: Sloučení HW bezpečnostní vrstvy Rev3 s vlastním protokolem H2GP

Tento dokument popisuje konkrétní technický plán úprav v projektu `h2gp-telemetry` tak, aby palubní firmware `firmware/MCU.ino` bezpečně odpovídal reálnému hardwaru **H2GP MCU Rev3 (`Seeed XIAO ESP32-C3`)** z původního repozitáře `KCE-H2GP`, přičemž komunikační vrstva zůstane postavená výhradně na **našem vlastním binárním protokolu `H2GP`** a stávajícím JSON uplinku bez cizích hlaviček (`../common/*`). Zároveň plán řeší skryté bitové a jednotkové chyby odhalené v `src/protocol.rs` a `src/serial.rs`.

---

## 1. Cíl a kontext

Porovnáním našeho projektu `h2gp-telemetry` s podklady z původního repozitáře `KCE-H2GP` (`mcu_rev3.ino`, `switching_only.ino`, `receiver.ino`, `h2gp_usb_protocol.h`, `h2gp_telemetry_protocol.h`, `h2gp_control_protocol.h`, `data_io.cpp`, `build_firmware.ps1`, `H2Gp.pdf` a `OPEN_QUESTIONS.md`) byly zjištěny tyto klíčové skutečnosti:

1. **Milisekundové spínání a bezpečnost HW:** Náš aktuální `firmware/MCU.ino` (63 řádků) je pouze testovací mock bez spínání MOSFETů `Q1/Q2` a izolačního relé `K1`, bez INA228, DS18B20 a s blokujícím `Serial.readStringUntil('\n')` (1 000 ms timeout) a nesprávným pinem `D3` z ESP8266.
2. **Skryté nesoulady v Rust dekodéru:**
   - `V_shunt` (`sv_mv`) v `src/protocol.rs:160` je chybně násobeno `1000.0`, ačkoli konstanta `INA_SHUNT_MV_LSB = 0.0003125` už vyjadřuje milivolty (`312,5 nV = 0,0003125 mV`, ověřeno v `data_io.cpp:30, 204`).
   - `shunt_raw` a `current_raw` v `src/protocol.rs:132-137` provádějí posun `>> 4` podruhé, zatímco `mcu_rev3.ino` a `h2gp_telemetry_protocol.h` posílají již posunutý 20bitový výsledek v `int32_t`.
   - `src/serial.rs:128-130` čte `kind` z `buffer[4]` a neověřuje `CRC-16` (`buffer[8..10]`), zatímco USB hlavička v `h2gp_usb_protocol.h:33-43` má na `byte[4]` verzi (`1`), na `byte[5]` typ (`kind`) a na `byte[8..10]` CRC-16/CCITT-FALSE.
   - `src/serial.rs:143-159` nečte 16B vnořený AUX blok na bajtech `72..88` z 88B rámce.
   - `src/anomaly.rs:163` vyhodnocuje bit `0x01` v `rev3_aux.flags` jako kritický alarm `FC SHORT`, kdežto `mcu_rev3.ino:1574-1576` tam ukládal příznak čerstvé externí teploty.

---

## 2. Hardwarový & bezpečnostní checklist (před prvním zapnutím)

Než se firmware nahraje na reálnou desku ve vozidle, je nutné dodržet a ověřit následující body vycházející z `build_firmware.ps1`, `H2Gp.pdf` a `OPEN_QUESTIONS.md`:

- **Cílová deska a takt:** Kompilovat vždy s FQBN **`esp32:esp32:XIAO_ESP32C3:CPUFreq=80`** (`setCpuFrequencyMhz(80)` a nativní USB-C CDC). Pin `GPIO 21` je na ESP32-C3 výchozí `U0TXD` — při zapnutém USB CDC nekoliduje s 1-Wire sběrnicí DS18B20, ale nesmí se přepnout na UART0.
- **Kontrola 5V větve naprázdno (`Q-003`):** Na desce rev3 došlo v minulosti k průrazu 5V regulátoru (`10 V` na 5V větvi; rozpor AMS1117-5.0 / LDI1117 / LM7805). Před zasunutím XIAO ESP32-C3 a připojením CBANK/FC změřit multimetrem napětí `+5V` a `+3V3` naprázdno.
- **Okamžitý bezpečný stav pinů v `setup()` (`Q-004`):** Zatímco `GATE_Q1` (`GPIO 3`) a `GATE_Q2` (`GPIO 4`) mají na schématu `H2Gp.pdf` potvrzené `10 kΩ` pull-down rezistory (`R5`, `R6`) a `220 Ω` sériové rezistory (`R3`, `R4`), u gate `Q3` (izolační relé na `GPIO 5`) není `10 kΩ` pull-down za `R16` potvrzen. První instrukce v `setup()` proto musí nastavit `OUTPUT` a zavolat `forceSafePowerOutputs()` ještě před `Serial.begin()` a jakýmkoliv `delay()`.
- **Ověření polarity relé a Q5:** `H2Gp.pdf` odpovídá starší revizi 0.1 (bez relé `K1` a bez tranzistoru `Q5` pro ventilátor). Před ostrým nasazením s palivovým článkem ověřit na stole bez FC, že `RELAY_CONNECT = LOW` (`RELAY_DISCONNECT = HIGH`) skutečně spíná/rozepíná relé ve správném smyslu a `FAN_PWM_INVERTED_BY_Q5 = true` odpovídá osazenému stupni `Q5`.
- **Potvrzená kalibrace bočníků a I²C adresy:** `R1` (FC) = `0,005 Ω` na adrese **`0x40`** (`A1=GND, A0=GND`), `R2` (BATT/CBANK) = `0,005 Ω` na adrese **`0x41`** (`A1=GND, A0=+3V3`), `MAX_CURRENT_A = 32.0`, I²C pull-upy `4,7 kΩ` (`R7`, `R8`).

---

## 3. Přesný seznam změn po souborech

### 3.1 `src/protocol.rs`

| Změna | Kde | Proč |
|---|---|---|
| Opravit výpočet `sv_mv` (odstranit `* 1000.0`) | `decode_ina_channel()` (ř. 160) | `INA_SHUNT_MV_LSB = 0.0003125` už je v mV; násobení `1000.0` způsobovalo chybu `1000×`. |
| Sjednotit dekódování `shunt_raw` a `current_raw` bez druhého `>> 4` | `decode_ina_channel()` (ř. 132–137) | Zabrání dělení 16 při příjmu hodnot z firmware, který již 20b registry zarovnal. |
| Přidat `pub fn usb_crc16(data: &[u8]) -> u16` | Nová veřejná funkce | CRC-16/CCITT-FALSE (`init = 0xFFFF`, `poly = 0x1021`) pro validaci integrity USB rámce bez `unsafe`. |
| Přidat `pub fn decode_embedded_rev3_aux(input: &[u8]) -> Rev3AuxData` | Nová veřejná funkce | Dekóduje 16B AUX blok z konce 88B hlavního paketu (`payload[72..88]`): 4× `i16 LE` teploty (`/ 16.0`, `i16::MIN` → `-127.0`), `valid_mask`, `sensor_count`, `fan_duty_percent`, `fan_mode`, `fan_control_temperature_c` (`i16 LE / 128.0`) a `flags` (`u16 LE`). |
| Zachovat `decode_rev3_aux()` (`Kind = 42`) a `decode_compact_channels()` (`Kind = 2`) | Stávající funkce (ř. 185, 274) | Plná zpětná kompatibilita s naším kompaktním 12B ESP32 rámcem i samostatným AUX paketem. |
| Aktualizovat a rozšířit `protocol::tests` | Testovací modul (ř. 320+) | Upravit `decode_channel_derives_power_when_power_register_omitted` (bez umělého `<< 4`) a doplnit unit testy pro `sv_mv`, záporný proud `I`, `usb_crc16` (`"123456789"` → `0x29B1`) a `decode_embedded_rev3_aux`. |

### 3.2 `src/serial.rs`

| Změna | Kde | Proč |
|---|---|---|
| Extrahovat čistou funkci `parse_usb_frame_header()` | Nová pomocná funkce před `run_serial_loop()` | Čte `version = buffer[4]`, `kind = buffer[5]`, `payload_len = u16 LE buffer[6..8]`, `expected_crc = u16 LE buffer[8..10]`. Pro `version == 1` vyžaduje shodu `usb_crc16(payload) == expected_crc`; při `buffer[5] == 0` a `buffer[4]` ∈ `{1, 2, 42}` zachová legacy fallback bez CRC. |
| Zpracovat vnořený 16B AUX blok v 88B paketu | `run_serial_loop()` větev `kind == 1 && payload.len() == 88` (ř. 143–159) | Dekóduje `batt` (`16..44`), `fc` (`44..72`) a rovněž `rev3_aux = decode_embedded_rev3_aux(&payload[72..88])` (`has_rev3_aux = true`), takže dashboard obdrží teploty, PWM i příznaky v jednom paketu. |
| Zachovat větve `Kind = 2` (12 B + `PcChannelIntegrator`) a `Kind = 42` | `run_serial_loop()` (ř. 160–191) | Náš vlastní kompaktní přenos pro bezdrát/úsporný kanál zůstane plně funkční. |
| Doplnit testy v `serial::tests` | Testovací modul (ř. 220+) | Ověření parsování hlavičky (`version=1, kind=1/2/42`), zamítnutí poškozeného `CRC-16`, zamítnutí `payload_len > MAX_PAYLOAD_SIZE` a legacy fallbacku. |

### 3.3 `firmware/MCU.ino`

Rozšíření stávajícího `firmware/MCU.ino` bez externích závislostí na `../common/*`:

1. **Piny a časování 1:1 z Rev3 (`XIAO ESP32-C3` @ `80 MHz`):**
   - Piny: `GATE_Q1 = 3`, `GATE_Q2 = 4`, `RELAY_PIN = 5`, `SDA_PIN = 6`, `SCL_PIN = 7`, `TEMP_ONEWIRE_PIN = 21`, `FAN_PWM_PIN = 10`.
   - Časování: `START_DELAY_MS = 10000`, `PULSE_INTERVAL_MS = 5000`, `Q1_PULSE_MS = 50`, `Q2_PULSE_MS = 100`, `RELAY_PRE_MS = 30`, `RELAY_POST_MS = 30`, `static_assert` nad `RELAY_OPERATE_MS (10) + RELAY_NC_BOUNCE_MS (6)`, `RELAY_CONNECT = LOW`, `RELAY_DISCONNECT = HIGH`.
   - Okamžité volání `setCpuFrequencyMhz(80)` a `forceSafePowerOutputs()` na začátku `setup()`.
2. **Hardwarové časovače a ochranné okno:**
   - 6× `esp_timer` v `IRAM_ATTR` (`q1_off_cb`, `q2_off_cb`, `relay_on_cb`, `mosfet_on_cb`, `periodic_cb`, `start_cb`) + příznak `switchingTimerFault`.
   - Příznaky `volatile bool q1ShortActive` a `volatile bool q2PurgeActive` nastavované přímo v příslušných callbackách.
   - Ochranné okno `optionalPeripheralWorkAllowed()` (`300 ms` před a `250 ms` po pulzu), aby bit-banged `noInterrupts()` z DS18B20 nezasahovalo do milisekundového spínání.
3. **Senzory INA228, DS18B20 a stolní HIL fallback:**
   - Přímé I²C čtení obou INA228 (`0x41` BATT, `0x40` FC, `SHUNT_OHMS = 0.005`, `MAX_CURRENT_A = 32.0`, `Wire.setTimeOut(20)`) bez nutnosti cizích knihoven.
   - Bit-banged 1-Wire pro až 4× DS18B20 s CRC-8 a kontrolou rozsahu `-55..125 °C` (`INT16_MIN` při odpojení).
   - Přepínač `#define H2GP_BENCH_SIM_IF_NO_INA 1` (pro stolní HIL test a obhajobu bez fyzických INA228 generuje dynamický průběh vč. rekuperace; pro ostré auto `0`).
4. **Chlazení (25 kHz LEDC PWM + Q5 inverze + tepelný failsafe):**
   - `driver/ledc.h` (`LEDC_LOW_SPEED_MODE`, `25 kHz`, 8 bit na `GPIO 10`), `FAN_PWM_INVERTED_BY_Q5 = true`.
   - Tepelná křivka `30–60 °C`, minimum `25 %`, failsafe `70 %` při výpadku čidel a tepelný override nad režimy `Off`/`Manual`.
5. **Vlastní protokol `H2GP` (USB `Serial`) + neblokující JSON uplink:**
   - Žádné textové `Serial.print` zprávy v produkčním režimu (čistý binární proud).
   - Odesílání `10B H2GP` hlavičky (`version = 1`, `kind = 1`, `length = 88`, `CRC-16`) + `88 B` payloadu (volitelný přepínač `#define H2GP_USE_COMPACT_MODE 0` pro `Kind = 2`, 12 B).
   - Správné mapování `auxFlags`: **`0x01` = `q1ShortActive`**, **`0x02` = `q2PurgeActive`**, vyšší bity `0x04+` pro interní diagnostiku (`fanFailsafe`, `switchingTimerFault`, `freshExternalTemp`).
   - Neblokující čtení příkazů po bajtech do pevného `char rxBuf[160]` (náhrada za blokující `Serial.readStringUntil('\n')` i `ArduinoJson`) s podporou obou JSON příkazů: `{"cmd":"fan",...}` a `{"cmd":"sign","driver":"..."}`.

---

## 4. Bajtový layout výsledného protokolu `H2GP`

### 4.1 10bajtová USB hlavička (`H2GP`)

| Offset | Velikost | Pole | Hodnota / popis |
|---:|---:|---|---|
| `0..4` | 4 B | `Magic` | `0x48, 0x32, 0x47, 0x50` (`"H2GP"`) |
| `4` | 1 B | `Version` | `1` (legacy fallback `0` při starším formátu) |
| `5` | 1 B | `Kind` | `1` = hlavní 88B rámec, `2` = kompaktní 12B ESP32, `42` = samostatný AUX |
| `6..8` | 2 B | `Length` | Délka payloadu v bajtech (`u16 LE`, max. `256`) |
| `8..10` | 2 B | `CRC-16` | CRC-16/CCITT-FALSE (`init 0xFFFF`, `poly 0x1021`, `u16 LE`) nad payloadem |

### 4.2 88bajtový payload (`Kind = 1`)

| Offset v payloadu | Velikost | Obsah | Poznámka |
|---:|---:|---|---|
| `0..16` | 16 B | Hlavička telemetrie | `magic`, `ver`, `kind`, `len`, `status`, `sequence (u32)`, `uptime_ms (u32)` |
| `16..44` | 28 B | Kanál `BATT / CBANK` | `V_shunt (0..4)`, `V_bus (4..8)`, `T_die (8..10)`, `I (10..14)`, `P (14..18)`, `E (18..23)`, `Q (23..28)` |
| `44..72` | 28 B | Kanál `FC` | Stejné rozložení 28 B pro palivový článek |
| `72..88` | 16 B | Vnořený blok `AUX Rev3` | `4× T_raw16 (72..80)`, `validMask (80)`, `sensorCount (81)`, `fanDuty (82)`, `fanMode (83)`, `fanCtrlTemp_raw128 (84..86)`, `auxFlags (86..88)` |

### 4.3 Kompaktní payload (`Kind = 2`, 12 B)

| Offset | Velikost | Pole | Formát |
|---:|---:|---|---|
| `0..6` | 6 B | `BATT / CBANK` | `V_mV (u16 LE)`, `I_mA (i16 LE)`, `T_d10 (i16 LE; INT16_MIN = odpojeno)` |
| `6..12` | 6 B | `FC` | `V_mV (u16 LE)`, `I_mA (i16 LE)`, `T_d10 (i16 LE; INT16_MIN = odpojeno)` |

---

## 5. Plán ověření (Verification Gate)

Po provedení změn musí projít všechny následující kontroly bez chyb:

1. **Jednotkové testy Rust:** `cargo test` v `h2gp-telemetry` — všechny stávající i nově přidané testy musí projít (`0 failed`).
2. **Statická analýza:** `cargo clippy -- -D warnings` — 0 varování a 0 chyb při aktivním `#![forbid(unsafe_code)]`.
3. **Bajtová konzistence:** Ověřit na testovacím rámci sestaveném podle layoutu v `MCU.ino`, že jej `parse_usb_frame_header()`, `decode_ina_channel()` a `decode_embedded_rev3_aux()` dekódují na přesné fyzikální jednotky (`V`, `mV`, `A`, `°C`, `flags`).
4. **Kompilace firmware (je-li dostupný nástroj):** `arduino-cli compile --fqbn esp32:esp32:XIAO_ESP32C3:CPUFreq=80 firmware/MCU.ino`.

---

## 6. Otevřené body k potvrzení před spuštěním implementace

1. **Přepnutí `decode_ina_channel()` bez dvojího `>> 4`:** Potvrdit, že si přejete sjednotit `src/protocol.rs` na přímé 20bitové hodnoty (čímž bude Rust dashboard kompatibilní jak s novým `MCU.ino`, tak s ostrým bezdrátovým `receiverem` týmu).
2. **Stolní režim `H2GP_BENCH_SIM_IF_NO_INA`:** Potvrdit výchozí hodnotu `1` v `MCU.ino` pro bezpečný HIL test bez připojených čipů INA228.
3. **OLED displej SSD1306 (`0x3C`):** Rozhodnout, zda do `MCU.ino` rovnou přenést i lehký I²C driver pro SSD1306 (zobrazování čísla vozu a 3znakového kódu pilota z příkazu `sign`), nebo zatím pouze bezpečně uložit kód pilota v paměti.
