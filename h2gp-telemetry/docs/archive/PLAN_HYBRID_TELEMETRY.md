# Plán implementace a customizace: H2GP Telemetrie – Kategorie Hybrid

> **Umístění projektu:** `/Documents/personal-projects/kce-h2gp-telemetrie/h2gp-telemetrie-hybrid/` *(vedle stávající složky `h2gp-telemetry/`, do které se vůbec nezasahuje)*
> **Výchozí základ:** Architektura [`../h2gp-telemetry/`](../h2gp-telemetry/) (Rust 1.80+, `eframe`/`egui` 0.31, `egui_plot`, `serialport`, `serde`/`toml`, `thiserror`, `image`, `#![forbid(unsafe_code)]`)
> **Doprovodný dokument:** Viz [RESEARCH_H2GP_HYBRID.md](./RESEARCH_H2GP_HYBRID.md) pro kompletní rešerši pravidel a audit rozdílů.

---

## 1. Cíl a architektonická vize

Vytvořit samostatnou, čistou a plně otestovanou Rust aplikaci **`h2gp-telemetry-hybrid`**, která převezme osvědčené jádro z `h2gp-telemetry` (nízkolatenční vícevláknový model, `RACE`/`DETAIL` zobrazování, interaktivní osciloskop, nulové `unsafe`, zero-warning Clippy) a **od základů ji přizpůsobí požadavkům kategorie H2GP PRO Hybrid**:

1. **Multi-chemie a napěťové profily** pro 2S hybridní systémy (`LiPo 2S`, `LiHV 2S`, `LiFe 2S`, `NiMH 6S`) + volbu palivového článku (`H-Cell 2.0` vs `H-30`).
2. **Podpora 2kanálové i 3kanálové topologie** (`BATT + FC` nebo `BATT + FC + SCAP` superkapacitor) se 100% zpětnou kompatibilitou vůči stávajícímu binárnímu protokolu (`Kind = 1, 2, 42`) a novými pakety `Kind = 3, 4` + volitelnou CRC-16 validací.
3. **Živý energetický management (EMS / Race Strategy)** pro 2h / 4h / 6h vytrvalostní závody: Wh rozpočet baterie, SoC %, odhad času do vybití (TTE), tempo spotřeby, počítadlo Hydrostiků s odhadem zbývajícího $H_2$ a sledování rekuperace.
4. **Komplexní bezpečnostní a přejímkový engine**: hlídání podbití baterie (LVC), přepětí při rekuperaci, teploty FC stacku ($55/65\,^\circ\text{C}$), teploty ESC/motoru z AUX sond, debounce krátkých špiček a režim **Pre-Race Scrutineering Check** (ověření $V_{\text{batt}} \le V_{\max,\text{rulebook}}$ a $V_{\text{scap}} \approx 0\text{ V}$).
5. **Celozávodní akumulátor statistik (`RaceSessionAccumulator`)**: přesný pozávodní report (HTML / Markdown / CSV) napříč celými **4 až 6 hodinami** bez ztráty dat při přetékání 2minutového kruhového bufferu grafu.

---

## 2. Cílová struktura adresáře `h2gp-telemetrie-hybrid/`

```text
kce-h2gp-telemetrie/
├── h2gp-telemetry/                  # Původní aplikace (NEDOTČENO)
└── h2gp-telemetrie-hybrid/          # NOVÝ samostatný Cargo crate pro kategorii Hybrid
    ├── Cargo.toml                   # package name = "h2gp-telemetry-hybrid", forbid(unsafe_code)
    ├── config.toml                  # Výchozí konfigurace s Hybrid presety a Wh limity
    ├── README.md                    # Dokumentace Hybrid edice
    ├── RESEARCH_H2GP_HYBRID.md      # Tento research (již vytvořeno)
    ├── PLAN_HYBRID_TELEMETRY.md     # Tento implementační plán (již vytvořeno)
    ├── data/
    │   └── hybrid_demo.csv          # Realistický 2S Hybrid + H-30 + Supercap demo dataset
    ├── firmware/
    │   └── hybrid_esp32_ina228.ino  # Referenční firmware pro ESP32 + 2×/3× INA228 + NTC/DS18B20
    ├── logs/                        # Automatické per-session CSV a anomaly logy (.gitignored)
    ├── reports/                     # Exportované HTML/Markdown pozávodní reporty (.gitignored)
    └── src/
        ├── main.rs                  # Stav aplikace, životní cyklus, klávesové zkratky
        ├── config.rs                # AppConfig + Hybrid presety (chemie, FC typ, race tier, INA rozsahy)
        ├── protocol.rs              # Binární dekodér (Kind 1, 2, 3, 4, 42) + CRC-16/CCITT + PcChannelIntegrator
        ├── serial.rs                # USB/Radio sériové vlákno, sync na "H2GP", CRC check, JSON uplink
        ├── energy.rs                # NOVÝ: Wh rozpočet, SoC (batt + supercap ½CV²), TTE, pacing, H2 odhad
        ├── race.rs                  # NOVÝ: Odpočet závodu (2h/4h/6h), Hydrostik & Battery swap log, stinty, Scrutineering check
        ├── anomaly.rs               # Rozšířený 3stupňový detektor (LVC, OverV, FC temp, AUX temp, Pace, Debounce)
        ├── datamanager.rs           # Plovoucí buffer grafu (2/3 kanály + teploty) + O(1) RaceSessionAccumulator
        ├── display.rs               # RACE vs DETAIL formátování (V/A/W/Wh/J/mAh/°C/%) + EMA + barvy limitů
        ├── ui.rs                    # Hybrid pit-wall UI (Strategy Strip, 2/3 sloupce, 5 záložek grafu, Pit panel, Scrutineering)
        ├── report.rs                # Celozávodní Hybrid Post-Race Report (Wh/kolo, Hydrostiky, Regen, Tepelný profil)
        ├── logger.rs                # Per-session timestamped CSV (`logs/hybrid_*.csv`) + event/anomaly log
        ├── demo.rs                  # Přehrávač Hybrid demo CSV (včetně volitelného 3. kanálu SCAP a AUX)
        └── error.rs                 # Typové chyby `TelemetryError` (thiserror)
```

---

## 3. Rozšíření binárního komunikačního protokolu (v2)

Protokol zůstává **100 % zpětně kompatibilní** se stávající deskou a firmwarem z `h2gp-telemetry`, přičemž rozšiřuje hlavičku o volitelnou kontrolu integrity a přidává 3kanálové rámce pro vozidla s měřeným superkapacitorem.

### 3.1 Hlavička rámce (10 bajtů – beze změny velikosti)

| Offset | Typ | Pole | Význam v Hybrid v2 |
| :--- | :--- | :--- | :--- |
| `0..4` | `[u8; 4]` | `MAGIC` | `"H2GP"` (`0x48, 0x32, 0x47, 0x50`) |
| `4` | `u8` | `kind` | `1` = 2ch INA228 (88 B), `2` = 2ch Compact (12 B), **`3` = 3ch Hybrid Compact (18 B)**, **`4` = 3ch Hybrid INA228 (116 B)**, `42` = Rev3 AUX |
| `5` | `u8` | `flags` | Bit `0` (`0x01`): CRC-16 aktivní v bajtech `8..10`; Bit `1` (`0x02`): H-Cell / H-30 režim; ostatní rezervováno |
| `6..8` | `u16` LE | `payload_len` | Délka payloadu (max `256 B`) |
| `8..10` | `u16` LE | `crc16_or_seq` | Pokud `flags & 0x01 != 0`: **CRC-16/CCITT-FALSE** přes hlavičku `4..8` + payload; jinak sekvenční číslo (zpětná kompatibilita) |

### 3.2 Nové typy paketů pro 3kanálový Hybrid (`BATT` + `FC` + `SCAP`)

- **`Kind = 3` — Compact 3-Channel Hybrid (`18 B` payload, `28 B` celkem):**
  - `0..6`: `BATT` (`v_mv: u16`, `i_ma: i16`, `t_d10: i16`)
  - `6..12`: `FC` (`v_mv: u16`, `i_ma: i16`, `t_d10: i16`)
  - `12..18`: `SCAP` (`v_mv: u16`, `i_ma: i16`, `t_d10: i16`)
  - Ideální pro bezdrátový přenos z ESP32 (ESP-NOW / LoRa / UART radio bridge) při 10–30 Hz s minimální zátěží pásma.
- **`Kind = 4` — Full 3-Channel INA228 (`116 B` payload):**
  - `0..16`: rezervováno / MCU metadata (timestamp_ms `u32`, status flags)
  - `16..44`: 28 B registrů INA228 `BATT`
  - `44..72`: 28 B registrů INA228 `FC`
  - `72..100`: 28 B registrů INA228 `SCAP`
  - `100..116`: rezervováno / doplňková diagnostika
- **Konfigurovatelné `INA_CURRENT_LSB` per kanál:** Každý kanál v `config.toml` má vlastní `max_current_a` (výchozí např. `batt = 40.0 A`, `fc = 10.0 A`, `scap = 50.0 A` nebo `32.0 A` pro legacy kompatibilitu).
- **AUX paket (`Kind = 42`):** Mapování 4 externích teplotních sond je konfigurovatelné v `config.toml` (výchozí popisky: `Sonda 1 = FC STACK`, `Sonda 2 = BATT PACK`, `Sonda 3 = ESC`, `Sonda 4 = MOTOR`).

---

## 4. Konfigurační profily a výchozí prahy (`config.toml`)

Aplikace zavede sekce v `config.toml`, aby tým před závodem nemusel přepisovat 20 hodnot ručně, ale vybral preset a doplnil pouze konkrétní parametry z přejímky:

```toml
[vehicle]
profile = "hybrid_2s_lipo_hcell20" # hybrid_2s_lipo_hcell20 | hybrid_2s_lihv_h30 | hybrid_2s_life_h30 | hybrid_6s_nimh_hcell20 | custom
topology = "two_channel"           # two_channel (BATT+FC) | three_channel (BATT+FC+SCAP)
fuel_cell_type = "h_cell_20"       # h_cell_20 | h_30

[battery]
chemistry = "lipo"                 # lipo | lihv | life | nimh
series_cells = 2                   # 2 pro LiPo/LiHV/LiFe, 6 pro NiMH
nominal_capacity_mah = 3600.0      # Pro výpočet Wh = V_nom * Ah
race_wh_budget_limit = 27.0        # Přejímkový limit Wh dle ročníku (upravit dle aktuálního rulebooku!)
max_cell_voltage_v = 4.20          # Přejímkový strop (LiPo 4.20, LiHV 4.35, LiFe 3.60, NiMH 1.43)
warn_lvc_per_cell_v = 3.35         # 6.70 V u 2S LiPo
crit_lvc_per_cell_v = 3.20         # 6.40 V u 2S LiPo
overvoltage_margin_v = 0.08        # Alarm při regen špičce > max_pack_v + margin

[supercap]
enabled = false                    # true pokud je připojen 3. kanál SCAP nebo napětí SCAP
capacitance_f = 16.6               # Ekvivalentní kapacita banky ve Faradech (např. 6×100F v sérii = 16.67 F)
max_voltage_v = 9.0                # Jmenovité max. napětí banky (s rezervou)
min_usable_voltage_v = 4.5         # Dolní využitelné napětí
scrutineering_zero_v = 0.15        # Max. napětí pro status "VYBITO OK" na přejímce

[fuel_cell]
warn_vsag_v = 7.4                  # Kalibrováno pro 2S / H-Cell 2.0 (u H-30 ~8.2 V)
crit_vsag_v = 6.8                  # Hladovění / docházející Hydrostik (u H-30 ~7.5 V)
min_connected_v = 1.5              # Rozlišení odpojeného článku
warn_temp_c = 50.0                 # H-30 varování
crit_temp_c = 55.0                 # H-30 max. trvalá teplota
emergency_temp_c = 65.0            # H2GP PRO povinné odstavení!

[race]
duration_minutes = 240             # 120 (Qualifiers) | 240 (4h State/National) | 360 (6h World Finals)
hydrostik_allocation = 20          # Počet přidělených Hydrostiků dle propozic
hydrostik_usable_wh = 11.0         # Odhad využitelné elektrické energie na 1 Hydrostik PRO
target_fc_share_pct = 75.0         # Cílový podíl FC v hybridní bilanci
driver_stint_target_min = 30       # Doporučená délka stintu jezdce

[anomalies]
batt_warn_current_a = 15.0
batt_crit_current_a = 22.0         # Přizpůsobeno 2S proudům (vyšší proud při nižším napětí pro stejný výkon!)
batt_warn_temp_c = 40.0
batt_crit_temp_c = 45.0            # H2GP LiPo bezpečnostní limit
esc_warn_temp_c = 65.0
esc_crit_temp_c = 80.0
motor_warn_temp_c = 60.0
motor_crit_temp_c = 75.0
debounce_ms = 300                  # Potlačení jednosnímkových špiček při rozjezdu
```

> **Fyzikální poznámka k proudovým limitům:** Při přechodu z 12 V (3S/Prototype) na **7,4 V (2S Hybrid)** vyžaduje stejný výkon $100\text{ W}$ zhruba **$1{,}6\times$ vyšší proud** ($13{,}5\text{ A}$ místo $8{,}3\text{ A}$). Proto bylo nutné navýšit `batt_warn_current_a` / `batt_crit_current_a` a přidat krátký časový debounce proti falešným poplachům při každém rozjezdu ze zatáčky.

---

## 5. Návrh nových funkcí pro pit-wall strategii Hybrid

### 5.1 Energetický engine (`src/energy.rs`)
- **Wh rozpočet baterie:**
  - Sleduje čistou spotřebovanou energii z baterie v **Wh** ($E_{\text{net,Wh}} = \frac{E_{\text{out}} - E_{\text{regen}}}{3600}$) proti `race_wh_budget_limit`.
  - Počítá **zbývající Wh**, **odhadované SoC (%)** (hybridní model: Coulomb/Wh counting od nabitého packu korigovaný napětím při nízké zátěži).
- **Tempo spotřeby (Battery Pace Advisor):**
  - Srovnává aktuální klouzavou rychlost vybíjení baterie ($\text{Wh/h}$) s maximální udržitelnou rychlostí pro zbývající čas závodu ($\frac{\text{Wh}_{\text{rem}}}{t_{\text{rem}}}$).
  - Indikace: **Zelená (`PACE OK`)**, **Žlutá (`PACE +15 % — ZVOLNIT / VÍCE REKUPERACE`)**, **Červená (`DOJDE BATERIE PŘED CÍLEM`)**.
- **Superkapacitorový energetický model (pokud povolen):**
  - Výpočet okamžité energie $E_{\text{cap}} = \frac{1}{2} C V^2$ (v Joulech i Wh), procenta nabití a detekce proudové výměny mezi SCAP a BATT/ESC.
- **Odhad stavu aktivního Hydrostiku:**
  - Integrace dodané energie z palivového článku od posledního kliknutí na `NOVÝ HYDROSTIK` proti `hydrostik_usable_wh` (~11 Wh).
  - Automatické upozornění při $> 85\,\%$ vyčerpání kartuše nebo při opakovaných poklesech napětí `FC V-DROP` $\rightarrow$ *„PŘIPRAV PIT-STOP: VÝMĚNA HYDROSTIKU“*.

### 5.2 Závodní manažer a přejímka (`src/race.rs`)
- **Race Clock:** Start / Pauza / Reset závodního odpočtu (2h / 4h / 6h) oddělený od spojení sériového portu (při restartu MCU nebo krátkém výpadku rádia závodní hodiny běží dál!).
- **Pit-Stop Log (tlačítka 1 klikem v UI):**
  - `HYDROSTIK SWAP` (inkrementuje čítač použitých kartuší `n / N`, resetuje odhad aktuální kartuše, uloží událost s časem do logu i reportu).
  - `BATT SWAP` (zaznamená výměnu baterie, pokud tým používá více menších packů v rámci celkového Wh limitu).
  - `DRIVER SWAP` (změní kód pilota, odešle `{"cmd":"sign",...}` do MCU, resetuje stopky aktuálního stintu).
  - `LAP +1` (volitelné ruční nebo klávesové přičtení kola pro živý výpočet **Wh / kolo**).
- **Pre-Race Scrutineering Panel (Klávesa `S`):**
  - Jednoduchý checklist ze živých senzorů před startem:
    - [ ] Baterie detekována a napětí v limitu chemie ($\le N_{\text{cell}} \times V_{\max,\text{cell}}$)
    - [ ] Celkové Wh packu v limitu `race_wh_budget_limit` (+0,1 % kontrola)
    - [ ] Superkapacitor vybitý ($V_{\text{scap}} \le 0{,}15\text{ V}$) — připraven na Technical Desk!
    - [ ] Teplota baterie $< 35\,^\circ\text{C}$, FC stack $< 40\,^\circ\text{C}$
    - [ ] Telemetrie běží ($\ge 10\text{ PPS}$), žádné aktivní chyby

### 5.3 Celozávodní akumulátor (`RaceSessionAccumulator` v `datamanager.rs`)
- Řeší klíčovou slabinu stávající verze (kde `SessionReport` viděl jen posledních 1200 vzorků).
- Při každém příchozím vzorku aktualizuje v čase **$O(1)$** a **konstantní paměti**:
  - Celkovou dodanou a rekuperovanou energii (`J` i `Wh`) a náboj (`Ah`) všech kanálů (vč. zachování přes případné restarty MCU!).
  - Min/Max extrémy napětí, proudu, výkonu a všech teplot (Batt, FC, SCAP, AUX 1–4).
  - Čas strávený v jednotlivých režimech (akcelerace, cruising, rekuperace, FC starvation, purge, short).
  - Kompletní chronologický seznam incidentů a pit-stop událostí celého 4–6h závodu.

### 5.4 Úpravy uživatelského rozhraní (`src/ui.rs`)
Zachováme vysokokontrastní tmavý motorsport design a rychlost 30 FPS z `h2gp-telemetry`, doplněný o:
1. **Horní lišta (Toolbar):** Přidá přepínač profilu / indikátor chemie (`2S LiPo | H-Cell 2.0`), tlačítko `SCRUTINEERING (S)` a tlačítko `PIT STOP`.
2. **Nový úzký pruh `RACE STRATEGY BAR` pod lištou:**
   - Odpočet závodu `RACE 03:42:15` | `BATT BUDGET: 18.4 / 27.0 Wh (68 %)` | `PACE: OK (TTE 4h 12m)` | `HYDROSTIK #4/20 (~62 %)` | `STINT [18:40]`.
3. **Hlavní karty metrik:**
   - Ve 2kanálovém režimu: `BATT (2S LiPo)` (s napětím na článek, např. `3.82 V/čl.` a Wh!) vs `FUEL CELL (H-Cell 2.0 / H-30)`.
   - Ve 3kanálovém režimu: dynamicky **3 rovnoměrné sloupce** `BATT` | `SUPERCAP` (s $E$ v Joulech a SoC %) | `FUEL CELL`.
4. **Řádek AUX teplot:** Barevně kódované štítky dle konfigurace (`FC STACK`, `BATT PACK`, `ESC`, `MOTOR`) s vizuálním upozorněním při překročení limitu.
5. **Grafy:** Přidána 5. záložka **`[5] TEPLOTY (°C)`** (křivky Batt, FC, ESC, Motor) a zobrazení energie v **Wh** i **J** na záložce `[4]`.

---

## 6. Fázovaný implementační plán

Každá fáze je navržena jako samostatně testovatelný krok se striktní verifikační bránou (`cargo test`, `cargo clippy -- -D warnings`, `cargo fmt --check`).

### Fáze 0 — Inicializace projektu a přenesení čistého základu
- Vytvořit `Cargo.toml` pro `h2gp-telemetry-hybrid` (`edition = "2021"`, `unsafe_code = "forbid"`, stejné prověřené závislosti jako `h2gp-telemetry`).
- Přenést a vyčistit základní moduly (`error.rs`, `serial.rs`, `logger.rs`, `display.rs`) do `h2gp-telemetrie-hybrid/src/`.
- Upravit `.gitignore` v kořeni repozitáře (přidat `h2gp-telemetrie-hybrid/target/`, `**/logs/`).
- **Ověření:** `cargo check` a `cargo clippy -- -D warnings` v `h2gp-telemetrie-hybrid/`.

### Fáze 1 — Hybridní konfigurace a chemické/článkové profily (`config.rs`)
- Implementovat `BatteryChemistry`, `FuelCellType`, `HybridTopology`, `VehicleProfile` a strukturovaný `AppConfig` s presety pro 2S LiPo/LiHV/LiFe, 6S NiMH, H-Cell 2.0 a H-30.
- Validace a bezpečné ořezání limitů (`validate()`), automatické vygenerování komentovaného `config.toml`.
- **Unit testy:** Výpočet přejímkového max. napětí, Wh limitu, round-trip TOML serializace, fallback při částečném/poškozeném TOML.

### Fáze 2 — Binární protokol v2 a dekodér 2/3 kanálů (`protocol.rs`, `serial.rs`)
- Rozšířit `TelemetrySample` o `scap: Option<ChannelData>` a per-channel `InaScalingConfig`.
- Implementovat dekódování `Kind = 3` (18 B kompaktní 3ch) a `Kind = 4` (116 B plný 3× INA228) při zachování 100 % podpory `Kind = 1, 2, 42`.
- Implementovat `crc16_ccitt()` a validaci při `flags & 0x01 != 0`, rozšířit `PcChannelIntegrator` o 3. kanál `scap` a odolnost vůči restartu MCU.
- **Unit testy:** Sign-extension, 2ch/3ch dekódování, CRC-16 valid/corrupt rámce, podtečení bufferu, integrátor přes restart.

### Fáze 3 — Energetický a strategický engine (`energy.rs`, `race.rs`)
- Implementovat Wh rozpočet baterie, výpočet SoC baterie i superkapacitoru ($E = \frac{1}{2} C V^2$), klouzavý výpočet tempa (Pace Advisor) a TTE.
- Implementovat `RaceState` (odpočet 2h/4h/6h, Hydrostik manager s odhadem zbývajícího $H_2$, log pit-stopů, stint timer, přejímkový `ScrutineeringReport`).
- **Unit testy:** Scénáře vybíjení a rekuperace, výpočet $\frac{1}{2}CV^2$, přejímka PASS/FAIL (přepětí LiPo 4,22 V/čl., nevybitý superkapacitor 0,8 V), Hydrostik swap a TTE.

### Fáze 4 — Rozšířený detektor anomálií a celozávodní akumulátor (`anomaly.rs`, `datamanager.rs`)
- Doplnit anomálie: `BattLowVoltage`, `BattCriticalLvc`, `BattOvervoltage`, `FcWarm`, `FcOvertemp`, `FcEmergencyTemp`, `AuxSensorOvertemp` (ESC/Motor), `ScapOvervoltage`, `BatteryPaceCritical`.
- Implementovat stavový **debounce filtr** (`AnomalyDebouncer`), aby jednorázová 100ms špička při rozjezdu nespouštěla falešný alarm, zatímco zkrat a přehřátí reagují okamžitě.
- Implementovat `RaceSessionAccumulator` v `datamanager.rs` (O(1) paměť pro 4–6h závod) a rozšířit grafový buffer o 3. kanál `scap` + AUX teploty.
- **Unit testy:** Všechny nové anomálie, kaskádová priorita `Critical > Warning`, debounce logika, přesnost akumulátoru při přetečení kruhového bufferu grafu.

### Fáze 5 — Hybridní Pit-Wall UI a pozávodní reporting (`display.rs`, `ui.rs`, `report.rs`, `main.rs`)
- Přidat `RACE STRATEGY BAR` (odpočet, Wh budget progress bar, Pace badge, Hydrostik stav, Stint timer).
- Dynamické 2sloupcové / 3sloupcové karty metrik (vč. napětí na článek u baterie a $E$/SoC u superkapacitoru).
- Přidat záložku grafu `[5] TEPLOTY (°C)`, modální okno **Pre-Race Scrutineering (`S`)** a **Pit-Stop ovládání**.
- Upravit `SessionReport` v `report.rs` tak, aby četl z `RaceSessionAccumulator` (celý 4–6h závod), počítal **Wh/kolo**, spotřebu Hydrostiků, Wh bilanci proti limitu, rekuperaci a tabulku pit-stopů v HTML i Markdown exportu.
- **Unit testy:** Formátování Wh/J/SoC, stavy UI, generování HTML/MD reportu z celozávodního akumulátoru.

### Fáze 6 — Per-session logování, Hybrid Demo dataset a referenční ESP32 firmware (`logger.rs`, `demo.rs`, `data/`, `firmware/`)
- Upravit `logger.rs` na session soubory `logs/hybrid_YYYYMMDD_HHMMSS.csv` (vč. sloupců `scap_*`, `aux_t1..t4`, `hydrostik_idx`, `race_s`) + samostatný `events.log`.
- Vygenerovat fyzikálně konzistentní **`data/hybrid_demo.csv`** (2S LiPo $8{,}35 \to 6{,}60\text{ V}$, H-Cell/H-30 $8{,}4\text{--}11{,}5\text{ V}$, superkapacitorové pulzy + rekuperace, a realistické Hybrid anomálie: regen špička, LVC varování, FC starvation před výměnou Hydrostiku, zahřátí FC/ESC).
- Vytvořit referenční **`firmware/hybrid_esp32_ina228.ino`** ukazující čtení 2×/3× INA228 po I2C, odesílání kompaktního rámce `Kind = 3` s CRC-16 a příjem JSON příkazů ventilátoru/signu.
- **Ověření:** Offline běh Demo režimu, ověření všech anomálií na demo datasetu, export HTML/MD reportu.

### Fáze 7 — Dokumentace, CI integrace a finální verifikace
- Sepsat `h2gp-telemetrie-hybrid/README.md` (architektura, návod pro pit-crew, tabulka přejímkových limitů, klávesové zkratky).
- Volitelně přidat druhý job do `../.github/workflows/ci.yml` pro `working-directory: h2gp-telemetrie-hybrid` (bez zásahu do existujícího jobu pro `h2gp-telemetry`).
- **Finální kontrola:** `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test` (cíl: 100+ unit testů, 0 selhání), `cargo doc --no-deps`, `cargo build --release`.

---

## 7. Rizika a doporučení před spuštěním implementace

| Riziko | Dopad | Opatření v návrhu |
| :--- | :--- | :--- |
| **Sezónní změna Wh limitu / počtu Hydrostiků v rulebooku** | Špatně nastavený budget v závodě | Všechny limity v `config.toml` + rychlá editace před startem v Scrutineering panelu; žádné natvrdo zakódované soutěžní stropy. |
| **Šum / ztráta paketů na bezdrátové lince v hale** | Falešné špičky v grafech a falešné kritické alarmy | Volitelná kontrola **CRC-16/CCITT** v hlavičce + časový **debounce** anomálií + zachování PPS kvality spojení. |
| **Restart ESP32 uprostřed 4h závodu** | Vynulování `timestamp_ms` a integrátoru energie | `RaceSessionAccumulator` přičítá delty k předchozímu celkovému součtu (resetuje se jen plovoucí okno grafu, ne celozávodní energie ani hodiny závodu!). |
| **Přejímková nekompatibilita napájení telemetrie** | Penalizace na technické přejímce | Dokumentovat zapojení napájení ESP32/INA228 z hlavní 2S sběrnice / BECu (žádná neschválená extra baterie) a čistě pasivní charakter telemetrie (žádné gyro / řízení). |

---

## 8. Otevřené body k potvrzení před zahájením kódu (Fáze 0)

Až budete chtít přejít z fáze plánu do samotné implementace, stačí upřesnit (nebo ponechat výchozí hodnoty z tohoto plánu):
1. **Výchozí preset v `config.toml`:** Ponechat jako default `hybrid_2s_lipo_hcell20` (2kanál) s přepínatelným 3. kanálem pro superkapacitor, nebo nastavit jako výchozí rovnou 3kanálový `hybrid_2s_lipo_scap_3ch`?
2. **Aktuální soutěžní limit Wh a počet Hydrostiků:** Pokud už máte oficiální PDF *H2GP Rulebook* pro vaši nadcházející sezónu a regionální závod (2h / 4h / 6h), můžeme přesná čísla vložit přímo jako výchozí hodnoty presetů.
3. **Bezdrátový přenos v autě:** Plánujete nadále USB přijímač (ESP-NOW / LoRa bridge na virtuální COM port s naším binárním protokolem `"H2GP"`), nebo i přímou podporu UDP/TCP přes Wi-Fi?
