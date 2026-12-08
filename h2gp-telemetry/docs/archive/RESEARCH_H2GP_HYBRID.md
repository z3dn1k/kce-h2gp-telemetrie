# Rešerše: Kategorie H2GP Hybrid & analýza stávající telemetrie

> **Účel dokumentu:** Technická a pravidlová rešerše kategorie **H2GP PRO Hybrid** (Horizon Hydrogen Grand Prix) a rozdílová analýza oproti stávající telemetrii v [`../h2gp-telemetry/`](../h2gp-telemetry/) jako podklad pro vývoj nové varianty v této složce (`h2gp-telemetrie-hybrid/`).
>
> **Cílová konfigurace:** Obecný hybridní systém H2GP (**H-Cell 2.0 / H-30** + **2S LiPo / LiHV / LiFe / 6čl. NiMH** + **volitelný superkapacitor**, měření přes **INA228 + ESP32/MCU**).

---

## 1. Přehled kategorií H2GP (sezóny 2024–2026)

Soutěž **Horizon Hydrogen Grand Prix (H2GP PRO)** je rozdělena do čtyř hlavních technických tříd, které se zásadně liší zdrojem energie, povolenými úpravami a nároky na energetický management:

| Parametr | H2 Stock | H2 Modified | **H2 Hybrid** | H2 Prototype |
| :--- | :--- | :--- | :--- | :--- |
| **Filozofie třídy** | Sériová spolehlivost a základy | Částečné úpravy podvozku a layoutu | **Optimalizace hybridního toku energie, efektivita a rekuperace** | 100% vodíkový pohon bez trakční baterie |
| **Palivový článek** | Standardní H-Cell 2.0 (bez úprav) | H-Cell 2.0 (s omezením zásahů) | **H-Cell 2.0 nebo H-30 (30 W PEM)** dle specifikace ročníku | H-30 (30 W PEM) s externí regulací tlaku |
| **Trakční baterie** | Sériová (např. 6čl. 7,2 V NiMH 3600 mAh / povolené packy) | Povolené baterie dle limitu Wh | **Povinně přítomna ve voze po celou dobu závodu** (*2025–2026 update*), **přísně snížený limit Wh** | **Zakázána** pro pohon (0 Wh; pouze kondenzátorové buffery; nízké napětí jen pro trénink / specifické aux) |
| **Superkapacitory** | Interní / zakázány zásahy | Omezené | **Klíčový prvek** – pokrývají špičky a zachytávají rekuperaci; přísné pravidlo vybití před startem | Povoleny jako buffer pro výkonové špičky |
| **Přiděl vodíku (Hydrostiks)** | Základní alokace | Standardní / mírně upravená | **Vyšší počet Hydrostiků než Stock** (kompenzace menší kapacity baterie) | Nejvyšší alokace (např. 18 / 26 / 32 ks pro 2h / 4h / 6h) |
| **Podvozek a pohon** | Fixní kit (`H2GP-S0`, RC540) | Upravený podvozek | **H2GP PRO Modified Chassis**, programovatelné ESC/motor (např. **Hobbywing XR10 Justock + 25.5T**) | Plná konstrukční volnost |
| **Telemetrie** | Povolena (dle pravidel ročníku) | Povolena | **Explicitně povolena** (aktivní stabilizace / gyroskopy zakázány) | Explicitně povolena |

---

## 2. Klíčová pravidla H2GP Hybrid (2024–2026 Rulebook)

> **Důležitá poznámka k přejímce (Scrutineering):** Přesné číselné tabulky (konkrétní strop Wh pro daný regionální závod, počet Hydrostiků, maximální hmotnost) aktualizuje **Horizon Educational** každoročně v oficiálním PDF *H2GP PRO Rulebook* a v mobilní aplikaci **H2GP App (Battery Calculator)**. Níže uvedená pravidla vycházejí z oficiálních dokumentů sezón 2024–2026; konkrétní limity pro daný závod musí být v aplikaci **plně konfigurovatelné v `config.toml`** bez nutnosti rekompilace.

### 2.1 Baterie a energetický limit (Wh)

1. **Povinná přítomnost baterie (2025–2026):** V kategorii **H2 Hybrid** musí být trakční baterie fyzicky přítomna a zapojena ve vozidle **po celou dobu závodu** (na rozdíl od *Prototype*, kde jsou baterie i držáky zakázány).
2. **Výpočet povolené energie (Wh):**
   $$\text{Wh} = V_{\text{nom}} \times C_{\text{Ah}} = \frac{V_{\text{nom}} \times C_{\text{mAh}}}{1000}$$
   - Při technické přejímce se uplatňuje extrémně přísná tolerance (typicky **0,1 %** nad stanovený limit třídy).
   - Oproti třídě *Stock* má *Hybrid* **snížený limit Wh**, aby týmy nemohly závod „odjet na baterku“, ale musely aktivně optimalizovat energetický mix a rekuperaci.
   - Hodnocení efektivity u vytrvalostních závodů v kategorii Hybrid často sleduje nejen počet kol, ale i spotřebovanou energii z baterie (Wh / mAh na kolo).
3. **Povolené chemie a přejímkové limity napětí článků:**

   | Chemie | Nominální napětí / článek | Max. povolené nabití / článek (Přejímka) | Typický 2S pack (Nom / Max) | Doporučené LVC (ochrana podbití) |
   | :--- | :---: | :---: | :---: | :---: |
   | **LiPo / Li-Ion** | $3{,}70\text{ V}$ | **$4{,}20\text{ V}$** | $7{,}40\text{ V} \;/\; 8{,}40\text{ V}$ | $6{,}60\text{ V}$ (warn) / $6{,}40\text{ V}$ (crit) |
   | **LiHV** | $3{,}80\text{ V}$ | **$4{,}35\text{ V}$** | $7{,}60\text{ V} \;/\; 8{,}70\text{ V}$ | $6{,}80\text{ V}$ (warn) / $6{,}50\text{ V}$ (crit) |
   | **LiFe (LiFePO4)** | $3{,}30\text{ V}$ | **$3{,}60\text{ V}$** | $6{,}60\text{ V} \;/\; 7{,}20\text{ V}$ | $5{,}60\text{ V}$ (warn) / $5{,}20\text{ V}$ (crit) |
   | **NiMH** (6 čl.) | $1{,}20\text{ V}$ | **$1{,}43\text{ V}$** | $7{,}20\text{ V} \;/\; 8{,}58\text{ V}$ (6S) | $6{,}00\text{ V}$ (warn) / $5{,}40\text{ V}$ (crit) |

   - **Překročení max. napětí na článek** (např. $> 4{,}20\text{ V}$ u LiPo) znamená neprojití přejímkou nebo diskvalifikaci.
   - **Externí dobíjení baterií během závodu je přísně zakázáno.** Jediné legální dobíjení baterie za závodu probíhá uvnitř vozidla z palivového článku a rekuperačním brzděním.
   - **Bezpečnostní konstrukce:** Všechny baterie musí mít **hardcase** (pevný ochranný obal; u Li-Ion pevný držák/pouzdro) a původní nepoškozený štítek výrobce s uvedeným typem a kapacitou.
   - **Teplotní bezpečnost LiPo:** Standardní bezpečnostní limit H2GP pro LiPo články je **$45\,^\circ\text{C}$** (varování od $40\,^\circ\text{C}$).

### 2.2 Superkapacitory (Superkondenzátory)

Pravidla pro superkapacitory (rozšířená v revizích 2025–2026 i o náhradní kondenzátory):
1. **Povinné vybití před startem:** Všechny kondenzátory na vozidle musí být před začátkem závodu **zcela vybité ($V \approx 0\text{ V}$)** a fyzicky ověřené u *Technical Desku* při výdeji závodní energie.
2. **Náhradní kondenzátory (Spare Capacitors):** Jsou povoleny, ale musí být odevzdány na *Technical Desk* při výdeji energie a v případě potřeby je vydává *Technical Director* ve vybitém stavu.
3. **Nabíjení před startem:** Kondenzátory se smí před startem nabít **výhradně z vlastního palivového článku** vozidla v povoleném časovém okně (typicky **5 minut před startem**). Jakékoliv externí přednabití vede k penalizaci / diskvalifikaci.
4. **Fyzika uložené energie:** Na rozdíl od baterie s plochou vybíjecí křivkou se energie v superkapacitoru řídí kvadratickým vztahem:
   $$E_{\text{cap}} = \frac{1}{2} C V_{\text{cap}}^2 \quad [\text{J}], \qquad \text{SoC}_{\text{cap}} = \frac{V_{\text{cap}}^2 - V_{\min}^2}{V_{\max}^2 - V_{\min}^2} \times 100\,\%$$
   Proto telemetrie pro superkapacitor musí počítat jak okamžité napětí, tak energetickou rezervu v Joulech / procentech.

### 2.3 Vodíkový palivový článek a Hydrostiky

1. **Schválené články (PEMFC):**
   - **Horizon H-Cell 2.0 (FCJJ-21):** $30\text{ W}$ jmenovitý trvalý výkon (až $150\text{ W}$ špičkově v hybridním zapojení s baterií do ~18 A), nominální napětí sběrnice ~**$8\text{ V}$** (navrženo pro 2S LiPo / 6čl. NiMH), integrovaná řídicí deska s ochranami a řízením proplachu (purge) a zkratování (short-circuit conditioning), provozní tlak $H_2$: $0{,}45\text{--}0{,}55\text{ bar}$.
   - **Horizon H-30 (FCS-B30):** 14článkový vzduchem chlazený PEM stack, jmenovitý výkon **$30\text{ W}$**, pracovní bod **$8{,}4\text{ V}$ při $3{,}6\text{ A}$**, napětí naprázdno (OCV) ~**$13{,}3\text{--}14{,}0\text{ V}$**, účinnost ~40 %, max. trvalá teplota stacku **$55\,^\circ\text{C}$** (kritické odstavení při **$65\,^\circ\text{C}$** dle provozního manuálu H2GP PRO), pomocné napětí ventilátoru $5\text{ V}$, purge/supply ventil $6\text{ V}$, vyžaduje externí regulaci tlaku ($0{,}45\text{--}0{,}55\text{ bar}$).
   - **Upozornění na pravidla:** Fyzické modifikace jádra H-Cell 2.0 bez konzultace s *Technical Directorem* jsou zakázány / ruší homologaci a záruku.
2. **Hydrostik / Hydrostik PRO:**
   - Metalhydridové zásobníky vodíku (nízký tlak ~30 bar, pevná vazba v kovové slitině), objem ~10 litrů $H_2$, využitelná elektrická energie cca **$11\text{ Wh}$ ($\approx 39{,}6\text{ kJ}$)** na jednu kartuši při účinnosti článku ~40 %.
   - Během závodu je **zakázáno Hydrostiky externě doplňovat** nebo upravovat samotné tlakové tělo (povoleny jsou pouze držáky a hadičky).
   - Všechny kartuše procházejí značením na přejímce; výměna probíhá výhradně v boxové uličce (*Pit Box*).

### 2.4 Pohon (ESC, motor, servo) – standard H2GP PRO Hybrid (`H2GP-H1`)

Typický homologovaný pohon v balíčku **H2GP PRO Hybrid Competition Pack**:
- **ESC:** **Hobbywing Xerun XR10 Justock G3 / G3S**
  - Vstupní napětí: **výhradně 2S LiPo (6,0–8,4 V) nebo 4–6S NiMH** *(zásadní rozdíl oproti 3S / 12–14 V sběrnici!)*
  - Proud: $60\text{ A}$ trvale / $380\text{ A}$ špičkově (0-timing blinky režim)
  - Integrovaný spínaný BEC: přepínatelný $6{,}0\text{ V}$ nebo $7{,}4\text{ V}$ ($4\text{ A}$ trvale)
  - Vlastní tepelná ochrana ESC a motoru (lze číst post-run přes LCD Program Box / OTA, ale **ne živě za jízdy** — proto je výhodné měřit teplotu ESC a motoru externími sondami v AUX paketu telemetrie!)
- **Motor:** **25.5T** senzorový střídavý motor (Justock combo)
- **Servo:** Vysokotočivé digitální servo (např. Miuzei 20 kg)
- **RC souprava:** FlySky GT3B apod. (bez elektronického gyroskopu!)

### 2.5 Pravidla pro telemetrii a palubní elektroniku

1. **Telemetrie je výslovně povolena:** Zaznamenávání dat a bezdrátový přenos metrik do boxů je v H2GP PRO / Hybrid legální a podporovaný.
2. **Zákaz aktivních jízdních asistentů:** Elektronické gyroskopy, stabilizace řízení a autonomní zásahy do řízení/plynu jsou **přísně zakázány**.
3. **Obousměrný uplink z boxů (Fan PWM / LED Sign):**
   - Řízení chladicího ventilátoru a zobrazování 3písmenného kódu pilota na LED matici nezasahuje do řízení ani pohonu vozu, přesto je nutné na přejímce jasně deklarovat, že uplink **neumožňuje zásah do ESC/řízení ani obcházení limitů energie**.
4. **Napájení telemetrie (KRITICKÉ PRO PŘEJÍMKU):**
   - Telemetrický modul (ESP32, INA228, rádiový vysílač) **nesmí používat utajenou externí baterii** mimo energetický limit týmu.
   - Nejčistší řešení pro přejímku: napájet telemetrii přímo z hlavní sběrnice / BECu vozu (jejich spotřeba $\approx 0{,}5\text{--}1{,}2\text{ W}$ je pak přirozeně součástí celkového měření a energetické bilance). Případná samostatná napájecí baterie pro telemetrii/přijímač musí být předem schválena *Technical Directorem* a započítána dle pravidel ročníku.
5. **Délka závodů a pit-stopy:**
   - **Qualifiers:** 2 hodiny | **State / National:** 4 hodiny | **World Finals:** 6 hodin.
   - Veškerý servis, výměny Hydrostiků, výměny baterií i střídání jezdců (včetně hlídání minimální/maximální délky stintu jezdce dle propozic) probíhá výhradně v boxu.

---

## 3. Audit stávající telemetrie (`h2gp-telemetry`) vs. potřeby H2GP Hybrid

Provedeným auditem celého zdrojového kódu v [`../h2gp-telemetry/src/`](../h2gp-telemetry/src/) bylo zjištěno, že stávající aplikace je po softwarové stránce výborně navržená (čistý Rust bez `unsafe`, 79 unit testů, 0 Clippy varování, oddělené I/O a UI vlákno, binární protokol s `Kind = 1` 88 B, `Kind = 2` 12 B a `Kind = 42` AUX, `RACE`/`DETAIL` zobrazování, Zoom/Recenter, třístupňové anomálie, HTML/MD reporting).

**Zároveň ale obsahuje 9 zásadních nekompatibilit a mezer vůči kategorii H2GP Hybrid:**

| # | Oblast | Současný stav v `h2gp-telemetry` | Problém v kategorii H2GP Hybrid | Požadovaná změna pro `h2gp-telemetrie-hybrid` |
| :-: | :--- | :--- | :--- | :--- |
| **1** | **Napěťové prahy a provozní režim** | `config.toml` a `data.csv` počítají se sběrnicí ~12–14 V (`batt_v ≈ 12,24 V`, `fc_v ≈ 13,16 V`, `fc_warn_vsag = 10,5 V`, `fc_vsag = 9,0 V`). | Na 2S Hybrid autě (**6,0–8,4 V**) s H-Cell 2.0 / H-30 (jmenovitý pracovní bod **8,4 V @ 3,6 A**) by stávající práh `< 9,0 V` hlásil **KRITICKÉ HLADOVĚNÍ VODÍKU 100 % času**! | Zavést **profily chemie a článků** (`2S LiPo`, `2S LiHV`, `2S LiFe`, `6S NiMH`, `H-Cell 2.0`, `H-30`) s korektními napěťovými prahy pro Hybrid. |
| **2** | **Chybějící hlídání napětí baterie (LVC & Overvoltage)** | `anomaly.rs` hlídá u baterie jen proud (`I`) a teplotu (`T`). Napětí baterie (`batt.v`) nemá **žádné anomální pravidlo**! | V Hybridu může podbití 2S LiPo pod $6{,}4\text{ V}$ vypnout ESC (LVC) uprostřed trati nebo zničit článek; naopak tvrdá rekuperace může přebít LiPo nad $8{,}45\text{ V}$! | Přidat pravidla `BattLowVoltage` (warn), `BattCriticalLvc` (crit) a `BattOvervoltage` (crit při regen špičce / přejímkovém překročení max. V). |
| **3** | **Chybějící Wh rozpočet, SoC a predikce dojezdu (TTE)** | Energie se zobrazuje jen v `J / kJ / MJ` bez vazby na povolený limit Wh a bez stavu nabití (SoC %). | V Hybridu je **Wh rozpočet baterie** klíčový strategický limit pro 2h / 4h / 6h závod. Tým musí v reálném čase vidět: *zbývající Wh*, *SoC %*, *průměrný odběr W* a *odhad doby do vybití vs. zbývající čas závodu*. | Vytvořit modul `energy.rs` (Wh rozpočet, SoC z kombinace napětí + Coulomb/Wh counting, predikce TTE a tempo spotřeby „PACE OK / TOO FAST“). |
| **4** | **Pouze 2 elektrické kanály (chybí 3. kanál pro Superkapacitor)** | `TelemetrySample` má pevně jen `batt` a `fc`. Sloupec se jmenuje `BATT / CBANK` (sloučené). | Hybridní vozy mohou mít **Baterii + Superkapacitor + Palivový článek** jako 3 samostatné měřené větve (nebo jen 2 větve u jednodušší topologie). | Zachovat zpětnou kompatibilitu pro 2kanálové pakety (`Kind = 1, 2`) a přidat volitelný **3. kanál `scap`** (`Kind = 3` kompaktní 18 B, `Kind = 4` plný 3× INA228), výpočet $E = \frac{1}{2}CV^2$ a přejímkovou kontrolu $V_{\text{cap}} \approx 0\text{ V}$. |
| **5** | **Chybějící tepelné alarmy palivového článku, ESC a motoru** | `anomaly.rs` kontroluje jen `batt.t` ($40 / 45\,^\circ\text{C}$). `fc.t` ani 4 externí sondy z `Rev3AuxData` se vůbec nevyhodnocují! | H-30 má max. trvalou teplotu **$55\,^\circ\text{C}$** a povinné odstavení při **$65\,^\circ\text{C}$**. U Hybridu se navíc silně zahřívá ESC (XR10 Justock) a motor (25.5T). | Rozšířit `anomaly.rs` o `FcWarm` ($50\,^\circ\text{C}$), `FcOvertemp` ($55\text{--}60\,^\circ\text{C}$), `FcEmergencyTemp` ($65\,^\circ\text{C}$) a volitelné limity pro externí sondy (ESC / Motor / Stack / Batt). |
| **6** | **Report analyzuje jen posledních ~2 minuty (`buffer_capacity = 1200`)** | `SessionReport::from_telemetry(self.data_manager.history(), ...)` počítá report jen z kruhového bufferu grafu (1200 vzorků = 120 s při 10 Hz!). | Při 4h nebo 6h Hybrid závodě (144 000 až 216 000 vzorků při 10 Hz) by pozávodní report zahodil 99 % závodu! | Zavést **`RaceSessionAccumulator`** (O(1) paměť, inkrementální akumulace přes celý 4–6h závod) oddělený od plovoucího bufferu grafů. |
| **7** | **Chybějící závodní režim: Hydrostik tracker, Pit-stopy, Stinty** | Existuje pouze stopka připojení `LIVE [MM:SS]` a statický 3písmenný kód jezdce. | V 4h/6h Hybrid závodě tým potřebuje odpočet závodu, počítadlo spotřebovaných **Hydrostiků** (s odhadem zbývající kapacity aktivní kartuše ze spotřeby ~11 Wh), log **výměn baterií / Hydrostiků** a stopky **stintu jezdce**. | Přidat modul `race.rs` (odpočet závodu, Hydrostik manager, pit-stop události, stint timer a přejímkový režim *Pre-Race Tech Check*). |
| **8** | **Jediný nekonečný `data.csv` & chybějící CRC validace** | `serial.rs` vždy připisuje do stejného `data.csv` bez sloupců AUX/SCAP/stint a hlavička rámce má pole `crc / seq` (bajty `8..10`), ale kód ho nekontroluje. | V ostrém 6h závodě s bezdrátovým přenosem (ESP-NOW / LoRa / RF) může poškozený bajt způsobit falešnou anomálii (falešný spike 50 A) a míchání tréninků se závodem v jednom CSV znehodnocuje data. | Přidat volitelnou kontrolu **CRC-16/CCITT** v hlavičce rámce, automatické session soubory `logs/hybrid_YYYYMMDD_HHMMSS.csv` a záznam pit-stop událostí. |
| **9** | **Proudový limit a Demo dataset** | `anomaly_batt_overcurrent_a = 15.0 A`, `data.csv` simuluje 12 V systém. | U Hybridu s XR10 Justock 25.5T na 2S mohou krátkodobé akcelerační špičky přesáhnout 15 A (záleží na převodu a přítomnosti superkapacitoru), proto je potřeba rozlišit **krátkodobou špičku** (debounce) a **trvalý nadproud / zaseklé servo**. | Přidat konfigurovatelný **časový debounce** anomálií (např. `300 ms`) proti falešným poplachům a vytvořit nový fyzikální dataset `data/hybrid_demo.csv` pro 2S Hybrid + H-30/H-Cell 2.0 + superkapacitor. |

---

## 4. Elektrotechnické parametry pro kalibraci Hybrid telemetrie

### 4.1 Typické provozní rozsahy (2S Hybrid + 30 W PEMFC)

| Veličina | Kanál `BATT` (2S LiPo) | Kanál `FC` (H-Cell 2.0 / H-30) | Kanál `SCAP` (volitelný 3. kanál) |
| :--- | :--- | :--- | :--- |
| **Napětí (běžný provoz)** | $6{,}8\text{--}8{,}4\text{ V}$ | H-Cell 2.0 výstup: $7{,}0\text{--}8{,}6\text{ V}$<br>H-30 stack: $8{,}4\text{--}13{,}8\text{ V}$ | $0{,}0\text{ V}$ (přejímka) $\to$ $5{,}0\text{--}8{,}4\text{ V}$ (provoz na 2S sběrnici, nebo až $16{,}0\text{ V}$ za DC-DC) |
| **Proud (trvalý / špička)** | $1\text{--}8\text{ A}$ / špička $15\text{--}25\text{ A}$<br>Rekuperace: $-0{,}5\text{ až }-6{,}0\text{ A}$ | $1{,}0\text{--}3{,}6\text{ A}$ (max ~4,0 A pro 30 W stack) | Rychlé pulzy $\pm 5\text{ až }\pm 30\text{ A}$ |
| **Výkon** | $10\text{--}60\text{ W}$ (špičky až $150\text{ W}$ kombinovaně) | $10\text{--}30\text{ W}$ (trvalý základ) | Krátkodobé špičky až $100\text{+}\text{ W}$ |
| **Teplota (warn / crit)** | $40\,^\circ\text{C} \;/\; 45\,^\circ\text{C}$ | $50\,^\circ\text{C} \;/\; 55\,^\circ\text{C}$ (nouzově $65\,^\circ\text{C}$) | $50\,^\circ\text{C} \;/\; 65\,^\circ\text{C}$ |
| **Cílový energetický podíl** | Min. vybití (do limitu Wh) | **$> 70\text{--}80\,\%$ celkové energie** (hlavní zdroj pro 4–6h vytrvalost) | Čistý nulový průměr (buffer pro akceleraci + rekuperaci) |

### 4.2 Využití INA228 v Hybrid konfiguraci

Senzor **Texas Instruments INA228** (20bitový $\Delta\Sigma$ ADC, vstupní napětí do $85\text{ V}$, I2C sběrnice) je pro H2GP Hybrid ideální i ve 3kanálovém zapojení:
- I2C adresy (piny `A0`, `A1`): lze snadno zapojit až 16 čipů na jednu I2C sběrnici ESP32:
  - `0x40` → Kanál `BATT` (trakční 2S baterie)
  - `0x41` → Kanál `FC` (výstup palivového článku H-Cell 2.0 / H-30)
  - `0x44` → Kanál `SCAP` (volitelná větev superkapacitorové banky)
- **Pozor na rozsah `CURRENT_LSB` a `SHUNT`:**
  - Ve stávajícím `protocol.rs` je `INA_CURRENT_LSB_A = 32.0 / 524288.0` (max. měřitelný proud $\pm 32\text{ A}$).
  - Pro 2S Hybrid s XR10 Justock (špičky 20–35 A) doporučujeme **konfigurovatelné škálování `ina_max_current_a` pro každý kanál zvlášť** v `config.toml` (např. `FC`: $10\text{ A}$ pro extrémní rozlišení, `BATT`: $40\text{ A}$, `SCAP`: $50\text{ A}$), místo natvrdo zapsané jedné konstanty $32\text{ A}$!

---

## 5. Zdroje a reference

1. **Horizon Educational — H2GP PRO Hybrid Competition Pack (`H2GP-H1`)**: Oficiální specifikace kitu (Modified Chassis, Hobbywing XR10 Justock 25.5T combo, FlySky GT3B, Miuzei 20KG servo, LCD Program Box, integrace superkapacitorů a rekuperace).
2. **Horizon Educational — 2024–2025 & 2025–2026 H2GP Official Rulebooks** (Stock, Modified, Hybrid, Prototype): Pravidla pro povinnou přítomnost baterie v Hybrid třídě, výpočet Wh ($\text{Wh} = V_{\text{nom}} \times \text{Ah}$, tolerance 0,1 %), přejímkové limity napětí podle chemie (LiPo 4,20 V / LiHV 4,35 V / LiFe 3,60 V / NiMH 1,43 V), hardcase požadavek, vybití superkapacitorů a náhradních kondenzátorů na Technical Desku, 5min okno nabíjení z $H_2$, povolení telemetrie, zákaz gyroskopů.
3. **Horizon Fuel Cell Technologies — H-Cell 2.0 (FCJJ-21) & H-30 (FCS-B30) Datasheets**: Elektrické a tepelné parametry ($30\text{ W}$ PEM, $8{,}4\text{ V} / 3{,}6\text{ A}$, 14 článků, $0{,}45\text{--}0{,}55\text{ bar}$, max. $55\,^\circ\text{C}$ / alarm $65\,^\circ\text{C}$), Hydrostik PRO (~30 bar, ~10 L $H_2$, ~11 Wh).
4. **Hobbywing — Xerun XR10 Justock G3/G3S Manual**: Specifikace 2S LiPo / 4–6S NiMH, 60 A/380 A, BEC 6,0/7,4 V @ 4 A, 0-timing, tepelné ochrany.
5. **Stávající repozitář [`../h2gp-telemetry/`](../h2gp-telemetry/)**: [`README.md`](../h2gp-telemetry/README.md), [`docs/TECHNICAL.md`](../h2gp-telemetry/docs/TECHNICAL.md), [`config.toml`](../h2gp-telemetry/config.toml), [`src/protocol.rs`](../h2gp-telemetry/src/protocol.rs), [`src/anomaly.rs`](../h2gp-telemetry/src/anomaly.rs), [`src/report.rs`](../h2gp-telemetry/src/report.rs), [`src/ui.rs`](../h2gp-telemetry/src/ui.rs).
