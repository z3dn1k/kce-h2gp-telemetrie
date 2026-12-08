// H2GP Rev3 Vehicle MCU Firmware (Seeed Studio XIAO ESP32-C3 @ 80 MHz)
// Wireless: ESP-NOW downlink (88B) & uplink (12B control + ACK) <-> receiver.ino
// USB: Custom H2GP v1 binary USB frames + non-blocking JSON uplink

#include <Arduino.h>
#include <Wire.h>
#include <WiFi.h>
#include <esp_now.h>
#include <esp_wifi.h>
#include <esp_idf_version.h>
#include <esp_timer.h>
#include <driver/ledc.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

// ==========================================
// 0. REŽIM PŘEKLADU A TESTU
// ==========================================
// 1 = stolní HIL / obhajoba bez připojených čipů INA228 simuluje dynamická data,
// 0 = ostré závodní nasazení (pouze reálné hodnoty z I2C INA228).
#ifndef H2GP_BENCH_SIM_IF_NO_INA
#define H2GP_BENCH_SIM_IF_NO_INA 1
#endif

// 0 = plný 88B rámec Kind 1 (vč. vnořených 16B AUX dat),
// 1 = úsporný 12B kompaktní rámec Kind 2 (výkon/energie počítány na PC).
#ifndef H2GP_USE_COMPACT_MODE
#define H2GP_USE_COMPACT_MODE 0
#endif

// 1 = odesílat telemetrii i bezdrátově přes ESP-NOW do receiveru, 0 = jen USB
#ifndef H2GP_ENABLE_ESPNOW
#define H2GP_ENABLE_ESPNOW 1
#endif

// 1 = zrcadlit H2GP rámec i přes USB Serial (pokud je připojený kabel)
#ifndef H2GP_MIRROR_USB
#define H2GP_MIRROR_USB 1
#endif

#ifndef H2GP_ESPNOW_CHANNEL
#define H2GP_ESPNOW_CHANNEL 1
#endif

#ifndef H2GP_WIFI_TX_POWER
#define H2GP_WIFI_TX_POWER WIFI_POWER_13dBm
#endif

// ==========================================
// 1. DEFINICE PINŮ (Seeed XIAO ESP32-C3)
// ==========================================
#define GATE_Q1 3           // MOSFET 1: ZKRAT palivového článku (Short)
#define GATE_Q2 4           // MOSFET 2: PURGE ventil
#define RELAY_PIN 5         // MOSFET Q3: Izolační relé K1
#define SDA_PIN 6           // I2C SDA (INA228)
#define SCL_PIN 7           // I2C SCL (INA228)
#define TEMP_ONEWIRE_PIN 21 // DS18B20 1-Wire (vyžaduje nativní USB CDC!)
#define FAN_PWM_PIN 10      // 25 kHz PWM ventilátoru (invertováno přes Q5)

// ==========================================
// 2. NASTAVENÍ ČASOVÁNÍ (v milisekundách)
// ==========================================
constexpr uint32_t START_DELAY_MS = 10000;   // Stabilizace napájení před prvním sepnutím
constexpr uint32_t PULSE_INTERVAL_MS = 5000; // Prodleva mezi cykly (5 s)
constexpr uint32_t Q1_PULSE_MS = 50;         // Doba sepnutí zkratu (Q1)
constexpr uint32_t Q2_PULSE_MS = 100;        // Doba sepnutí purge (Q2)

// Finder 36.11: operate 10 ms, release 5 ms, bounce NO/NC 1/6 ms.
constexpr uint32_t RELAY_OPERATE_MS = 10;
constexpr uint32_t RELAY_NC_BOUNCE_MS = 6;
constexpr uint32_t RELAY_PRE_MS = 30;
constexpr uint32_t RELAY_POST_MS = 30;
static_assert(
    RELAY_PRE_MS >= RELAY_OPERATE_MS + RELAY_NC_BOUNCE_MS,
    "Relay pre-delay must cover Finder 36.11 operate time and NC contact bounce"
);

// Polarita reléového stupně (Q3 MOSFET budící cívku K1)
#define RELAY_CONNECT LOW
#define RELAY_DISCONNECT HIGH

// Ochranné okno kolem spínacích pulzů (chrání časování před noInterrupts z 1-Wire)
constexpr uint32_t OPTIONAL_GUARD_BEFORE_PULSE_MS = 300;
constexpr uint32_t OPTIONAL_GUARD_AFTER_PULSE_MS = 250;

// ==========================================
// 3. KALIBRACE INA228 A I2C ADRESY
// ==========================================
constexpr float SHUNT_OHMS = 0.005f;
constexpr float MAX_CURRENT_A = 32.0f;
constexpr uint8_t INA1_ADDR = 0x41; // BATT / CBANK (U2: A1=GND, A0=+3V3)
constexpr uint8_t INA2_ADDR = 0x40; // FC           (U1: A1=GND, A0=GND)

// SHUNT_CAL = trunc(13107.2e6 * (32.0 / 524288.0) * 0.005) = 4000
constexpr uint16_t INA228_SHUNT_CAL = 4000;
constexpr uint8_t INA_REG_SHUNT_CAL = 0x02;
constexpr uint8_t INA_REG_VSHUNT = 0x04;
constexpr uint8_t INA_REG_VBUS = 0x05;
constexpr uint8_t INA_REG_DIETEMP = 0x06;
constexpr uint8_t INA_REG_CURRENT = 0x07;
constexpr uint8_t INA_REG_POWER = 0x08;
constexpr uint8_t INA_REG_ENERGY = 0x09;
constexpr uint8_t INA_REG_CHARGE = 0x0A;

// ==========================================
// 4. TEPLOTNÍ ČIDLA, VENTILÁTOR A PROTOKOL H2GP
// ==========================================
constexpr uint32_t TELEMETRY_INTERVAL_MS = 100; // 10 Hz
constexpr uint8_t MAX_TEMP_SENSORS = 4;
constexpr uint32_t TEMP_DISCOVERY_INTERVAL_MS = 15000;
constexpr uint32_t TEMP_CONVERSION_INTERVAL_MS = 2000;
constexpr uint32_t TEMP_CONVERSION_TIME_MS = 750;
constexpr uint32_t TEMP_FRESH_TIMEOUT_MS = 5000;
constexpr int16_t MISSING_TEMP_RAW = INT16_MIN;
constexpr int16_t MIN_VALID_TEMP_RAW16 = -55 * 16;
constexpr int16_t MAX_VALID_TEMP_RAW16 = 125 * 16;
constexpr int16_t MIN_VALID_TEMP_RAW128 = -55 * 128;
constexpr int16_t MAX_VALID_TEMP_RAW128 = 125 * 128;

constexpr uint32_t FAN_PWM_FREQUENCY_HZ = 25000;
constexpr ledc_timer_bit_t FAN_PWM_RESOLUTION = LEDC_TIMER_8_BIT;
constexpr ledc_timer_t FAN_PWM_TIMER = LEDC_TIMER_0;
constexpr ledc_channel_t FAN_PWM_CHANNEL = LEDC_CHANNEL_0;
constexpr uint32_t FAN_PWM_MAX_DUTY = 255;
constexpr bool FAN_PWM_INVERTED_BY_Q5 = true;
constexpr uint8_t FAN_STARTUP_DUTY_PERCENT = 100;
constexpr uint8_t FAN_FAILSAFE_DUTY_PERCENT = 70;
constexpr uint8_t FAN_MINIMUM_RUNNING_DUTY_PERCENT = 25;
constexpr int16_t FAN_OFF_BELOW_TEMP_RAW128 = 30 * 128;
constexpr int16_t FAN_FULL_AT_TEMP_RAW128 = 60 * 128;

constexpr uint8_t USB_FRAME_VERSION = 1;
constexpr uint8_t USB_KIND_MAIN_TELEMETRY = 1;
constexpr uint8_t USB_KIND_COMPACT = 2;
constexpr uint8_t USB_KIND_AUX = 42;
constexpr size_t TELEMETRY_MAIN_PAYLOAD_SIZE = 88;
constexpr size_t TELEMETRY_COMPACT_PAYLOAD_SIZE = 12;

constexpr uint8_t FAN_MODE_AUTO = 0;
constexpr uint8_t FAN_MODE_MANUAL = 1;
constexpr uint8_t FAN_MODE_OFF = 2;

// Příznaky v auxFlags (sladěno s anomaly.rs v Rust dashboardu)
constexpr uint16_t AUX_FLAG_Q1_SHORT = 0x0001;
constexpr uint16_t AUX_FLAG_Q2_PURGE = 0x0002;
constexpr uint16_t AUX_FLAG_FAN_FAILSAFE = 0x0004;
constexpr uint16_t AUX_FLAG_EXT_TEMP_FRESH = 0x0008;
constexpr uint16_t AUX_FLAG_FAN_MANUAL = 0x0010;
constexpr uint16_t AUX_FLAG_FAN_OFF = 0x0020;
constexpr uint16_t AUX_FLAG_TIMER_FAULT = 0x0040;

// Binární ESP-NOW řídicí paket (12 B, identický pro MCU.ino i receiver.ino)
constexpr uint8_t CTRL_MAGIC_0 = 0x48; // 'H'
constexpr uint8_t CTRL_MAGIC_1 = 0x32; // '2'
constexpr uint8_t CTRL_VER = 1;
constexpr uint8_t CTRL_KIND_FAN = 1;
constexpr uint8_t CTRL_KIND_SIGN = 2;
constexpr uint8_t CTRL_KIND_ACK = 3;
constexpr uint8_t CTRL_KIND_HELLO = 4;
constexpr size_t CTRL_PACKET_SIZE = 12;
constexpr uint8_t CTRL_QUEUE_CAP = 6;
constexpr uint8_t ESPNOW_UNICAST_FAIL_FALLBACK = 12;
constexpr uint32_t ESPNOW_TX_BUSY_TIMEOUT_MS = 60;
constexpr uint8_t kEspNowBroadcastMac[6] = {0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF};

// ==========================================
// 5. GLOBÁLNÍ STAV A ČASOVAČE
// ==========================================
struct InaRawChannel {
    int32_t shuntVoltageRaw = 0;
    uint32_t busVoltageRaw = 0;
    int16_t dieTemperatureRaw = 0;
    int32_t currentRaw = 0;
    uint32_t powerRaw = 0;
    uint64_t energyRaw = 0;
    int64_t chargeRaw = 0;
};

esp_timer_handle_t timer_q1_off = nullptr;
esp_timer_handle_t timer_q2_off = nullptr;
esp_timer_handle_t timer_periodic = nullptr;
esp_timer_handle_t timer_start = nullptr;
esp_timer_handle_t timer_mosfet_on = nullptr;
esp_timer_handle_t timer_relay_on = nullptr;

volatile bool is_q1_turn = true;
volatile bool q1ShortActive = false;
volatile bool q2PurgeActive = false;
volatile bool switchingTimerFault = false;
uint32_t switchingTimersStartedMs = 0;

bool battInaPresent = false;
bool fcInaPresent = false;
bool battSampleValid = false;
bool fcSampleValid = false;
InaRawChannel battSample;
InaRawChannel fcSample;

uint8_t tempRoms[MAX_TEMP_SENSORS][8] = {};
int16_t tempValuesRaw16[MAX_TEMP_SENSORS] = {};
bool tempValueValid[MAX_TEMP_SENSORS] = {};
uint8_t tempSensorCount = 0;
uint8_t validTempSensorCount = 0;
int16_t maxExternalTempRaw16 = MISSING_TEMP_RAW;
uint32_t lastTempDiscoveryMs = 0;
uint32_t lastValidTempReadMs = 0;
uint32_t tempConversionStartedMs = 0;
uint32_t lastTempConversionRequestMs = 0;
bool tempConversionRunning = false;

uint8_t oneWireLastDiscrepancy = 0;
bool oneWireLastDeviceFlag = false;
uint8_t oneWireRomNo[8] = {};

bool fanPwmReady = false;
uint8_t fanControlMode = FAN_MODE_AUTO;
uint8_t manualFanDutyPercent = FAN_FAILSAFE_DUTY_PERCENT;
uint8_t fanDutyPercent = FAN_STARTUP_DUTY_PERCENT;
uint8_t appliedFanDutyPercent = 0xFF;
int16_t fanControlTempRaw128 = MISSING_TEMP_RAW;
bool fanFailsafe = true;

char windowDriver[4] = "SKL";
uint32_t telemetrySequence = 0;
uint32_t nextTelemetryMs = 0;

constexpr size_t RX_LINE_CAP = 160;
char rxLineBuf[RX_LINE_CAP] = {};
size_t rxLineLen = 0;

struct PendingCtrlCmd {
    uint8_t srcMac[6] = {};
    uint16_t cmdId = 0;
    uint8_t kind = 0;
    uint8_t fanMode = FAN_MODE_AUTO;
    uint8_t fanDuty = FAN_FAILSAFE_DUTY_PERCENT;
    char driver[3] = {'S', 'K', 'L'};
};

bool espNowReady = false;
bool hasReceiverPeer = false;
uint8_t receiverPeerMac[6] = {};
volatile bool espNowTxBusy = false;
volatile uint32_t espNowTxStartedMs = 0;
volatile uint8_t espNowConsecFail = 0;
portMUX_TYPE ctrlMux = portMUX_INITIALIZER_UNLOCKED;
PendingCtrlCmd ctrlQueue[CTRL_QUEUE_CAP];
volatile uint8_t ctrlHead = 0;
volatile uint8_t ctrlTail = 0;
volatile uint8_t ctrlCount = 0;

// ==========================================
// 6. HARDWAROVÉ ČASOVAČE SPÍNÁNÍ (IRAM_ATTR)
// ==========================================
void IRAM_ATTR forceSafePowerOutputs() {
    digitalWrite(GATE_Q1, LOW);
    digitalWrite(GATE_Q2, LOW);
    digitalWrite(RELAY_PIN, RELAY_CONNECT);
    q1ShortActive = false;
    q2PurgeActive = false;
}

bool IRAM_ATTR startOneShotChecked(const esp_timer_handle_t timer, const uint64_t timeoutUs) {
    if (timer == nullptr || esp_timer_start_once(timer, timeoutUs) != ESP_OK) {
        switchingTimerFault = true;
        forceSafePowerOutputs();
        return false;
    }
    return true;
}

void IRAM_ATTR relay_on_cb(void* arg) {
    (void)arg;
    digitalWrite(RELAY_PIN, RELAY_CONNECT);
}

void IRAM_ATTR q1_off_cb(void* arg) {
    (void)arg;
    digitalWrite(GATE_Q1, LOW);
    q1ShortActive = false;
    startOneShotChecked(timer_relay_on, RELAY_POST_MS * 1000ULL);
}

void IRAM_ATTR q2_off_cb(void* arg) {
    (void)arg;
    digitalWrite(GATE_Q2, LOW);
    q2PurgeActive = false;
}

void IRAM_ATTR mosfet_on_cb(void* arg) {
    (void)arg;
    if (switchingTimerFault) {
        forceSafePowerOutputs();
        return;
    }
    q1ShortActive = true;
    digitalWrite(GATE_Q1, HIGH);
    if (!startOneShotChecked(timer_q1_off, Q1_PULSE_MS * 1000ULL)) {
        return;
    }
    is_q1_turn = false;
}

void IRAM_ATTR periodic_cb(void* arg) {
    (void)arg;
    if (switchingTimerFault) {
        forceSafePowerOutputs();
        return;
    }

    if (is_q1_turn) {
        digitalWrite(RELAY_PIN, RELAY_DISCONNECT);
        startOneShotChecked(timer_mosfet_on, RELAY_PRE_MS * 1000ULL);
    } else {
        q2PurgeActive = true;
        digitalWrite(GATE_Q2, HIGH);
        if (!startOneShotChecked(timer_q2_off, Q2_PULSE_MS * 1000ULL)) {
            return;
        }
        is_q1_turn = true;
    }
}

void IRAM_ATTR start_cb(void* arg) {
    (void)arg;
    periodic_cb(nullptr);
    if (!switchingTimerFault &&
        (timer_periodic == nullptr ||
         esp_timer_start_periodic(timer_periodic, PULSE_INTERVAL_MS * 1000ULL) != ESP_OK)) {
        switchingTimerFault = true;
        forceSafePowerOutputs();
    }
}

bool setupTimers() {
    esp_timer_create_args_t q1_args = {};
    q1_args.callback = &q1_off_cb;
    q1_args.name = "q1_off";
    if (esp_timer_create(&q1_args, &timer_q1_off) != ESP_OK) return false;

    esp_timer_create_args_t q2_args = {};
    q2_args.callback = &q2_off_cb;
    q2_args.name = "q2_off";
    if (esp_timer_create(&q2_args, &timer_q2_off) != ESP_OK) return false;

    esp_timer_create_args_t periodic_args = {};
    periodic_args.callback = &periodic_cb;
    periodic_args.name = "periodic";
    if (esp_timer_create(&periodic_args, &timer_periodic) != ESP_OK) return false;

    esp_timer_create_args_t start_args = {};
    start_args.callback = &start_cb;
    start_args.name = "start";
    if (esp_timer_create(&start_args, &timer_start) != ESP_OK) return false;

    esp_timer_create_args_t mosfet_on_args = {};
    mosfet_on_args.callback = &mosfet_on_cb;
    mosfet_on_args.name = "mosfet_on";
    if (esp_timer_create(&mosfet_on_args, &timer_mosfet_on) != ESP_OK) return false;

    esp_timer_create_args_t relay_on_args = {};
    relay_on_args.callback = &relay_on_cb;
    relay_on_args.name = "relay_on";
    if (esp_timer_create(&relay_on_args, &timer_relay_on) != ESP_OK) return false;

    return startOneShotChecked(timer_start, START_DELAY_MS * 1000ULL);
}

bool optionalPeripheralWorkAllowed(const uint32_t nowMs) {
    if (switchingTimersStartedMs == 0) {
        return false;
    }
    const uint32_t firstPulseMs = switchingTimersStartedMs + START_DELAY_MS;
    if (static_cast<int32_t>(firstPulseMs - nowMs) > 0) {
        return (firstPulseMs - nowMs) > OPTIONAL_GUARD_BEFORE_PULSE_MS;
    }
    const uint32_t phaseMs = (nowMs - firstPulseMs) % PULSE_INTERVAL_MS;
    return phaseMs > OPTIONAL_GUARD_AFTER_PULSE_MS &&
           phaseMs < (PULSE_INTERVAL_MS - OPTIONAL_GUARD_BEFORE_PULSE_MS);
}

// ==========================================
// 7. POMOCNÉ FUNKCE PRO BITY A PROTOKOL H2GP
// ==========================================
inline uint16_t getU16Le(const uint8_t* in) {
    return static_cast<uint16_t>(in[0]) | (static_cast<uint16_t>(in[1]) << 8);
}

inline void putU16Le(uint8_t* out, const uint16_t value) {
    out[0] = static_cast<uint8_t>(value & 0xFFU);
    out[1] = static_cast<uint8_t>((value >> 8) & 0xFFU);
}

inline void putU32Le(uint8_t* out, const uint32_t value) {
    out[0] = static_cast<uint8_t>(value & 0xFFUL);
    out[1] = static_cast<uint8_t>((value >> 8) & 0xFFUL);
    out[2] = static_cast<uint8_t>((value >> 16) & 0xFFUL);
    out[3] = static_cast<uint8_t>((value >> 24) & 0xFFUL);
}

inline void putU40Le(uint8_t* out, const uint64_t value) {
    for (size_t i = 0; i < 5; ++i) {
        out[i] = static_cast<uint8_t>((value >> (8U * i)) & 0xFFULL);
    }
}

uint16_t usbCrc16(const uint8_t* data, const size_t length) {
    uint16_t crc = 0xFFFFU;
    for (size_t i = 0; i < length; ++i) {
        crc ^= static_cast<uint16_t>(data[i]) << 8;
        for (uint8_t bit = 0; bit < 8; ++bit) {
            crc = (crc & 0x8000U) != 0
                ? static_cast<uint16_t>((crc << 1U) ^ 0x1021U)
                : static_cast<uint16_t>(crc << 1U);
        }
    }
    return crc;
}

bool writeUsbFrame(const uint8_t kind, const uint8_t* payload, const size_t payloadLen) {
    if (payload == nullptr || payloadLen == 0) {
        return false;
    }
    uint8_t header[10] = {};
    header[0] = 0x48; // 'H'
    header[1] = 0x32; // '2'
    header[2] = 0x47; // 'G'
    header[3] = 0x50; // 'P'
    header[4] = USB_FRAME_VERSION;
    header[5] = kind;
    putU16Le(header + 6, static_cast<uint16_t>(payloadLen));
    putU16Le(header + 8, usbCrc16(payload, payloadLen));

    if (Serial.availableForWrite() < static_cast<int>(sizeof(header) + payloadLen)) {
        return false;
    }

    return Serial.write(header, sizeof(header)) == sizeof(header) &&
           Serial.write(payload, payloadLen) == payloadLen;
}

// ==========================================
// 8. ČTENÍ INA228 PO I2C + HIL SIMULACE
// ==========================================
int32_t signExtend20(const uint32_t value) {
    constexpr uint32_t kMask = (1UL << 20) - 1UL;
    constexpr uint32_t kSign = 1UL << 19;
    const uint32_t masked = value & kMask;
    return (masked & kSign) != 0
        ? static_cast<int32_t>(masked | ~kMask)
        : static_cast<int32_t>(masked);
}

int64_t signExtend40(const uint64_t value) {
    constexpr uint64_t kMask = (1ULL << 40) - 1ULL;
    constexpr uint64_t kSign = 1ULL << 39;
    const uint64_t masked = value & kMask;
    return (masked & kSign) != 0
        ? static_cast<int64_t>(masked | ~kMask)
        : static_cast<int64_t>(masked);
}

bool initIna228(const uint8_t address) {
    Wire.beginTransmission(address);
    if (Wire.endTransmission() != 0) {
        return false;
    }
    Wire.beginTransmission(address);
    Wire.write(INA_REG_SHUNT_CAL);
    Wire.write(static_cast<uint8_t>(INA228_SHUNT_CAL >> 8));
    Wire.write(static_cast<uint8_t>(INA228_SHUNT_CAL & 0xFF));
    return Wire.endTransmission() == 0;
}

bool readInaRegisterBytes(
    const uint8_t address,
    const uint8_t reg,
    uint8_t* output,
    const uint8_t length
) {
    Wire.beginTransmission(address);
    Wire.write(reg);
    if (Wire.endTransmission() != 0) {
        return false;
    }
    if (Wire.requestFrom(address, length) != length) {
        while (Wire.available() > 0) {
            (void)Wire.read();
        }
        return false;
    }
    for (uint8_t i = 0; i < length; ++i) {
        output[i] = static_cast<uint8_t>(Wire.read());
    }
    return true;
}

uint32_t readBigEndian24(const uint8_t* b) {
    return (static_cast<uint32_t>(b[0]) << 16) |
           (static_cast<uint32_t>(b[1]) << 8) |
           static_cast<uint32_t>(b[2]);
}

uint64_t readBigEndian40(const uint8_t* b) {
    uint64_t v = 0;
    for (uint8_t i = 0; i < 5; ++i) {
        v = (v << 8) | b[i];
    }
    return v;
}

bool readInaRawChannel(const uint8_t address, InaRawChannel& sample) {
    uint8_t bytes[5] = {};
    InaRawChannel cand;

    if (!readInaRegisterBytes(address, INA_REG_VSHUNT, bytes, 3)) return false;
    cand.shuntVoltageRaw = signExtend20(readBigEndian24(bytes) >> 4);

    if (!readInaRegisterBytes(address, INA_REG_VBUS, bytes, 3)) return false;
    cand.busVoltageRaw = readBigEndian24(bytes) >> 4;

    if (!readInaRegisterBytes(address, INA_REG_DIETEMP, bytes, 2)) return false;
    cand.dieTemperatureRaw = static_cast<int16_t>((static_cast<uint16_t>(bytes[0]) << 8) | bytes[1]);

    if (!readInaRegisterBytes(address, INA_REG_CURRENT, bytes, 3)) return false;
    cand.currentRaw = signExtend20(readBigEndian24(bytes) >> 4);

    if (!readInaRegisterBytes(address, INA_REG_POWER, bytes, 3)) return false;
    cand.powerRaw = readBigEndian24(bytes);

    if (!readInaRegisterBytes(address, INA_REG_ENERGY, bytes, 5)) return false;
    cand.energyRaw = readBigEndian40(bytes);

    if (!readInaRegisterBytes(address, INA_REG_CHARGE, bytes, 5)) return false;
    cand.chargeRaw = signExtend40(readBigEndian40(bytes));

    sample = cand;
    return true;
}

#if H2GP_BENCH_SIM_IF_NO_INA
void fillSimulatedChannel(
    InaRawChannel& ch,
    const float vBusV,
    const float currentA,
    const float tempC,
    double& accEnergyJ,
    double& accChargeAs,
    const float dtS
) {
    constexpr float kCurrentLsb = MAX_CURRENT_A / 524288.0f;
    constexpr float kBusVoltLsb = 0.0001953125f;
    constexpr float kShuntMvLsb = 0.0003125f;
    constexpr float kPowerLsb = 3.2f * kCurrentLsb;
    constexpr float kEnergyLsb = 16.0f * kPowerLsb;

    const float vShuntMv = currentA * SHUNT_OHMS * 1000.0f;
    const float powerW = vBusV * currentA;
    if (powerW > 0.0f) {
        accEnergyJ += static_cast<double>(powerW * dtS);
    }
    accChargeAs += static_cast<double>(currentA * dtS);

    ch.shuntVoltageRaw = static_cast<int32_t>(lroundf(vShuntMv / kShuntMvLsb));
    ch.busVoltageRaw = static_cast<uint32_t>(lroundf(vBusV / kBusVoltLsb));
    ch.dieTemperatureRaw = static_cast<int16_t>(lroundf(tempC * 128.0f));
    ch.currentRaw = static_cast<int32_t>(lroundf(currentA / kCurrentLsb));
    ch.powerRaw = static_cast<uint32_t>(lroundf(fabsf(powerW) / kPowerLsb));
    ch.energyRaw = static_cast<uint64_t>(llround(accEnergyJ / static_cast<double>(kEnergyLsb)));
    ch.chargeRaw = static_cast<int64_t>(llround(accChargeAs / static_cast<double>(kCurrentLsb)));
}
#endif

void sampleInaChannels(const uint32_t nowMs) {
    if (battInaPresent) {
        battSampleValid = readInaRawChannel(INA1_ADDR, battSample);
    }
    if (fcInaPresent) {
        fcSampleValid = readInaRawChannel(INA2_ADDR, fcSample);
    }

#if H2GP_BENCH_SIM_IF_NO_INA
    if (!battInaPresent || !fcInaPresent) {
        static double simBattE = 0.0, simBattAs = 0.0;
        static double simFcE = 0.0, simFcAs = 0.0;
        const float t = static_cast<float>(nowMs) / 1000.0f;
        const float dt = static_cast<float>(TELEMETRY_INTERVAL_MS) / 1000.0f;

        if (!battInaPresent) {
            // Simulace akcelerace a krátké rekuperace (záporný proud)
            const float phase = fmodf(t, 12.0f);
            const float battI = (phase > 8.5f && phase < 10.2f)
                ? -2.2f
                : (3.2f + 2.8f * sinf(t * 0.9f));
            const float battV = 12.15f - 0.04f * battI;
            const float battT = 29.0f + 1.5f * sinf(t * 0.12f);
            fillSimulatedChannel(battSample, battV, battI, battT, simBattE, simBattAs, dt);
            battSampleValid = true;
        }
        if (!fcInaPresent) {
            const float fcI = 2.1f + 0.5f * sinf(t * 0.45f);
            const float fcV = q1ShortActive ? 1.5f : (11.2f - 0.35f * fcI);
            const float fcT = 34.0f + 1.8f * sinf(t * 0.1f);
            fillSimulatedChannel(fcSample, fcV, fcI, fcT, simFcE, simFcAs, dt);
            fcSampleValid = true;
        }
    }
#else
    (void)nowMs;
#endif
}

// ==========================================
// 9. BIT-BANGED 1-WIRE DS18B20 (GPIO 21)
// ==========================================
bool isPlausibleDsTemp(const int16_t v) {
    return v >= MIN_VALID_TEMP_RAW16 && v <= MAX_VALID_TEMP_RAW16;
}

bool isPlausibleInaTemp(const int16_t v) {
    return v >= MIN_VALID_TEMP_RAW128 && v <= MAX_VALID_TEMP_RAW128;
}

void oneWireDriveLow() {
    pinMode(TEMP_ONEWIRE_PIN, OUTPUT);
    digitalWrite(TEMP_ONEWIRE_PIN, LOW);
}

void oneWireRelease() {
    pinMode(TEMP_ONEWIRE_PIN, INPUT_PULLUP);
}

bool oneWireReset() {
    oneWireRelease();
    delayMicroseconds(5);
    oneWireDriveLow();
    delayMicroseconds(480);
    oneWireRelease();
    delayMicroseconds(70);
    const bool present = (digitalRead(TEMP_ONEWIRE_PIN) == LOW);
    delayMicroseconds(410);
    return present;
}

void oneWireWriteBit(const uint8_t bitVal) {
    noInterrupts();
    if (bitVal != 0) {
        oneWireDriveLow();
        delayMicroseconds(6);
        oneWireRelease();
        interrupts();
        delayMicroseconds(64);
    } else {
        oneWireDriveLow();
        delayMicroseconds(60);
        oneWireRelease();
        interrupts();
        delayMicroseconds(10);
    }
}

uint8_t oneWireReadBit() {
    noInterrupts();
    oneWireDriveLow();
    delayMicroseconds(6);
    oneWireRelease();
    delayMicroseconds(9);
    const uint8_t bitVal = (digitalRead(TEMP_ONEWIRE_PIN) == HIGH) ? 1 : 0;
    interrupts();
    delayMicroseconds(55);
    return bitVal;
}

void oneWireWriteByte(const uint8_t val) {
    for (uint8_t m = 0x01; m != 0; m <<= 1) {
        oneWireWriteBit((val & m) != 0);
    }
}

uint8_t oneWireReadByte() {
    uint8_t val = 0;
    for (uint8_t m = 0x01; m != 0; m <<= 1) {
        if (oneWireReadBit() != 0) val |= m;
    }
    return val;
}

uint8_t oneWireCrc8(const uint8_t* data, uint8_t len) {
    uint8_t crc = 0;
    while (len-- > 0) {
        uint8_t inByte = *data++;
        for (uint8_t i = 0; i < 8; ++i) {
            const uint8_t mix = (crc ^ inByte) & 0x01;
            crc >>= 1;
            if (mix != 0) crc ^= 0x8C;
            inByte >>= 1;
        }
    }
    return crc;
}

void oneWireResetSearch() {
    oneWireLastDiscrepancy = 0;
    oneWireLastDeviceFlag = false;
    memset(oneWireRomNo, 0, sizeof(oneWireRomNo));
}

bool oneWireSearch(uint8_t rom[8]) {
    if (oneWireLastDeviceFlag || !oneWireReset()) {
        oneWireResetSearch();
        return false;
    }
    oneWireWriteByte(0xF0);
    uint8_t idBitNum = 1, lastZero = 0, byteIdx = 0, byteMask = 1;
    do {
        const uint8_t idBit = oneWireReadBit();
        const uint8_t cmpBit = oneWireReadBit();
        if (idBit == 1 && cmpBit == 1) break;
        uint8_t dir = idBit;
        if (idBit == cmpBit) {
            dir = (idBitNum < oneWireLastDiscrepancy)
                ? (((oneWireRomNo[byteIdx] & byteMask) != 0) ? 1 : 0)
                : (idBitNum == oneWireLastDiscrepancy ? 1 : 0);
            if (dir == 0) lastZero = idBitNum;
        }
        if (dir != 0) oneWireRomNo[byteIdx] |= byteMask;
        else oneWireRomNo[byteIdx] &= static_cast<uint8_t>(~byteMask);
        oneWireWriteBit(dir);
        ++idBitNum;
        byteMask <<= 1;
        if (byteMask == 0) { ++byteIdx; byteMask = 1; }
    } while (byteIdx < 8);

    if (idBitNum < 65) {
        oneWireResetSearch();
        return false;
    }
    oneWireLastDiscrepancy = lastZero;
    oneWireLastDeviceFlag = (oneWireLastDiscrepancy == 0);
    memcpy(rom, oneWireRomNo, 8);
    return oneWireRomNo[0] != 0;
}

void scanTemperatureSensors() {
    tempSensorCount = 0;
    validTempSensorCount = 0;
    maxExternalTempRaw16 = MISSING_TEMP_RAW;
    for (uint8_t i = 0; i < MAX_TEMP_SENSORS; ++i) {
        tempValuesRaw16[i] = MISSING_TEMP_RAW;
        tempValueValid[i] = false;
    }
    uint8_t rom[8] = {};
    oneWireResetSearch();
    while (tempSensorCount < MAX_TEMP_SENSORS && oneWireSearch(rom)) {
        if (rom[0] == 0x28 && oneWireCrc8(rom, 7) == rom[7]) {
            memcpy(tempRoms[tempSensorCount], rom, sizeof(rom));
            ++tempSensorCount;
        }
    }
    lastTempDiscoveryMs = millis();
}

bool readDs18b20Raw(const uint8_t rom[8], int16_t& tempRaw16) {
    uint8_t sp[9] = {};
    if (!oneWireReset()) return false;
    oneWireWriteByte(0x55);
    for (uint8_t i = 0; i < 8; ++i) oneWireWriteByte(rom[i]);
    oneWireWriteByte(0xBE);
    for (uint8_t i = 0; i < sizeof(sp); ++i) sp[i] = oneWireReadByte();
    if (oneWireCrc8(sp, 8) != sp[8]) return false;
    tempRaw16 = static_cast<int16_t>((static_cast<uint16_t>(sp[1]) << 8) | sp[0]);
    return isPlausibleDsTemp(tempRaw16);
}

void updateTemperatureSensors(const uint32_t nowMs) {
    if (tempSensorCount == 0 && (nowMs - lastTempDiscoveryMs >= TEMP_DISCOVERY_INTERVAL_MS)) {
        scanTemperatureSensors();
    }
    if (tempConversionRunning) {
        if (nowMs - tempConversionStartedMs >= TEMP_CONVERSION_TIME_MS) {
            tempConversionRunning = false;
            validTempSensorCount = 0;
            maxExternalTempRaw16 = MISSING_TEMP_RAW;
            for (uint8_t i = 0; i < tempSensorCount; ++i) {
                int16_t tRaw = MISSING_TEMP_RAW;
                const bool ok = readDs18b20Raw(tempRoms[i], tRaw);
                tempValueValid[i] = ok;
                tempValuesRaw16[i] = ok ? tRaw : MISSING_TEMP_RAW;
                if (ok) {
                    ++validTempSensorCount;
                    if (!isPlausibleDsTemp(maxExternalTempRaw16) || tRaw > maxExternalTempRaw16) {
                        maxExternalTempRaw16 = tRaw;
                    }
                }
            }
            if (validTempSensorCount > 0) {
                lastValidTempReadMs = nowMs;
            }
        }
        return;
    }
    if (tempSensorCount > 0 && (nowMs - lastTempConversionRequestMs >= TEMP_CONVERSION_INTERVAL_MS)) {
        if (oneWireReset()) {
            oneWireWriteByte(0xCC);
            oneWireWriteByte(0x44);
            oneWireRelease();
            tempConversionStartedMs = nowMs;
            lastTempConversionRequestMs = nowMs;
            tempConversionRunning = true;
        }
    }
}

// ==========================================
// 10. VENTILÁTOR (25 kHz LEDC + Q5 INVERZE + FAILSAFE)
// ==========================================
uint8_t clampDuty(const uint8_t value) {
    return value > 100 ? 100 : value;
}

bool setupFanPwm() {
    ledc_timer_config_t timerCfg = {};
    timerCfg.speed_mode = LEDC_LOW_SPEED_MODE;
    timerCfg.duty_resolution = FAN_PWM_RESOLUTION;
    timerCfg.timer_num = FAN_PWM_TIMER;
    timerCfg.freq_hz = FAN_PWM_FREQUENCY_HZ;
    timerCfg.clk_cfg = LEDC_AUTO_CLK;
    if (ledc_timer_config(&timerCfg) != ESP_OK) {
        return false;
    }

    ledc_channel_config_t chCfg = {};
    chCfg.gpio_num = FAN_PWM_PIN;
    chCfg.speed_mode = LEDC_LOW_SPEED_MODE;
    chCfg.channel = FAN_PWM_CHANNEL;
    chCfg.timer_sel = FAN_PWM_TIMER;
    chCfg.duty = 0;
    chCfg.hpoint = 0;
    return ledc_channel_config(&chCfg) == ESP_OK;
}

void setFanDutyPercent(const uint8_t requestedDuty) {
    const uint8_t clamped = clampDuty(requestedDuty);
    fanDutyPercent = clamped;
    if (appliedFanDutyPercent == clamped) {
        return;
    }

    const uint8_t gateDuty = FAN_PWM_INVERTED_BY_Q5
        ? static_cast<uint8_t>(100U - clamped)
        : clamped;

    if (!fanPwmReady) {
        digitalWrite(FAN_PWM_PIN, gateDuty >= 50 ? HIGH : LOW);
        appliedFanDutyPercent = clamped;
        return;
    }

    const uint32_t rawDuty = (static_cast<uint32_t>(gateDuty) * FAN_PWM_MAX_DUTY) / 100U;
    ledc_set_duty(LEDC_LOW_SPEED_MODE, FAN_PWM_CHANNEL, rawDuty);
    ledc_update_duty(LEDC_LOW_SPEED_MODE, FAN_PWM_CHANNEL);
    appliedFanDutyPercent = clamped;
}

uint8_t fanDutyForTempRaw128(const int16_t tRaw128) {
    if (!isPlausibleInaTemp(tRaw128) || tRaw128 <= FAN_OFF_BELOW_TEMP_RAW128) {
        return 0;
    }
    if (tRaw128 >= FAN_FULL_AT_TEMP_RAW128) {
        return 100;
    }
    const int32_t tSpan = FAN_FULL_AT_TEMP_RAW128 - FAN_OFF_BELOW_TEMP_RAW128;
    const int32_t dSpan = 100 - FAN_MINIMUM_RUNNING_DUTY_PERCENT;
    const int32_t scaled =
        (static_cast<int32_t>(tRaw128 - FAN_OFF_BELOW_TEMP_RAW128) * dSpan + tSpan / 2) / tSpan;
    return static_cast<uint8_t>(FAN_MINIMUM_RUNNING_DUTY_PERCENT + scaled);
}

void updateFanControl(const uint32_t nowMs) {
    const bool freshExt = validTempSensorCount > 0 &&
                          (nowMs - lastValidTempReadMs <= TEMP_FRESH_TIMEOUT_MS) &&
                          isPlausibleDsTemp(maxExternalTempRaw16);

    int16_t maxT128 = freshExt ? static_cast<int16_t>(maxExternalTempRaw16 * 8) : MISSING_TEMP_RAW;
    if (battSampleValid && isPlausibleInaTemp(battSample.dieTemperatureRaw)) {
        if (!isPlausibleInaTemp(maxT128) || battSample.dieTemperatureRaw > maxT128) {
            maxT128 = battSample.dieTemperatureRaw;
        }
    }
    if (fcSampleValid && isPlausibleInaTemp(fcSample.dieTemperatureRaw)) {
        if (!isPlausibleInaTemp(maxT128) || fcSample.dieTemperatureRaw > maxT128) {
            maxT128 = fcSample.dieTemperatureRaw;
        }
    }

    const bool hasTemp = isPlausibleInaTemp(maxT128);
    fanControlTempRaw128 = maxT128;
    const uint8_t thermalDuty = hasTemp ? fanDutyForTempRaw128(maxT128) : FAN_FAILSAFE_DUTY_PERCENT;

    if (fanControlMode == FAN_MODE_OFF) {
        fanFailsafe = !hasTemp || thermalDuty > 0;
        setFanDutyPercent(thermalDuty);
        return;
    }
    if (fanControlMode == FAN_MODE_MANUAL) {
        fanFailsafe = !hasTemp || thermalDuty > manualFanDutyPercent;
        setFanDutyPercent(thermalDuty > manualFanDutyPercent ? thermalDuty : manualFanDutyPercent);
        return;
    }

    const uint8_t autoDuty = freshExt
        ? thermalDuty
        : (thermalDuty > FAN_FAILSAFE_DUTY_PERCENT ? thermalDuty : FAN_FAILSAFE_DUTY_PERCENT);
    fanFailsafe = !freshExt;
    setFanDutyPercent(autoDuty);
}

// ==========================================
// 11. ODESÍLÁNÍ TELEMETRIE (H2GP PROTOKOL)
// ==========================================
uint16_t buildAuxFlags(const uint32_t nowMs) {
    const bool freshExt = validTempSensorCount > 0 &&
                          (nowMs - lastValidTempReadMs <= TEMP_FRESH_TIMEOUT_MS);
    uint16_t flags = 0;
    if (q1ShortActive) flags |= AUX_FLAG_Q1_SHORT;
    if (q2PurgeActive) flags |= AUX_FLAG_Q2_PURGE;
    if (fanFailsafe) flags |= AUX_FLAG_FAN_FAILSAFE;
    if (freshExt) flags |= AUX_FLAG_EXT_TEMP_FRESH;
    if (fanControlMode == FAN_MODE_MANUAL) flags |= AUX_FLAG_FAN_MANUAL;
    if (fanControlMode == FAN_MODE_OFF) flags |= AUX_FLAG_FAN_OFF;
    if (switchingTimerFault) flags |= AUX_FLAG_TIMER_FAULT;
    return flags;
}

void encodeInaBlock(const InaRawChannel& ch, uint8_t* out) {
    putU32Le(out + 0, static_cast<uint32_t>(ch.shuntVoltageRaw));
    putU32Le(out + 4, ch.busVoltageRaw);
    putU16Le(out + 8, static_cast<uint16_t>(ch.dieTemperatureRaw));
    putU32Le(out + 10, static_cast<uint32_t>(ch.currentRaw));
    putU32Le(out + 14, ch.powerRaw);
    putU40Le(out + 18, ch.energyRaw);
    putU40Le(out + 23, static_cast<uint64_t>(ch.chargeRaw));
}

#if H2GP_ENABLE_ESPNOW
void sendEspNowTelemetry(const uint8_t* data, const size_t len, const uint32_t nowMs);
#endif

void transmitTelemetry(const uint32_t nowMs) {
    const uint16_t auxFlags = buildAuxFlags(nowMs);
    const bool freshExt = (auxFlags & AUX_FLAG_EXT_TEMP_FRESH) != 0;

#if H2GP_USE_COMPACT_MODE
    uint8_t compact[TELEMETRY_COMPACT_PAYLOAD_SIZE] = {};
    constexpr float kBusVoltLsb = 0.0001953125f;
    constexpr float kCurrentLsb = MAX_CURRENT_A / 524288.0f;

    const auto packHalf = [&](const InaRawChannel& ch, uint8_t* dst) {
        const float vMv = static_cast<float>(ch.busVoltageRaw) * kBusVoltLsb * 1000.0f;
        const float iMa = static_cast<float>(ch.currentRaw) * kCurrentLsb * 1000.0f;
        const float tD10 = (static_cast<float>(ch.dieTemperatureRaw) / 128.0f) * 10.0f;
        const int32_t vClamped = constrain(static_cast<int32_t>(lroundf(vMv)), 0, 65535);
        const int32_t iClamped = constrain(static_cast<int32_t>(lroundf(iMa)), -32768, 32767);
        const int32_t tClamped = constrain(static_cast<int32_t>(lroundf(tD10)), -32767, 32767);
        putU16Le(dst + 0, static_cast<uint16_t>(vClamped));
        putU16Le(dst + 2, static_cast<uint16_t>(static_cast<int16_t>(iClamped)));
        putU16Le(dst + 4, static_cast<uint16_t>(static_cast<int16_t>(tClamped)));
    };
    packHalf(battSample, compact + 0);
    packHalf(fcSample, compact + 6);

#if H2GP_ENABLE_ESPNOW
    if (espNowReady) {
        uint8_t radioCompact[3 + TELEMETRY_COMPACT_PAYLOAD_SIZE] = {
            CTRL_MAGIC_0, CTRL_MAGIC_1, USB_KIND_COMPACT
        };
        memcpy(radioCompact + 3, compact, sizeof(compact));
        sendEspNowTelemetry(radioCompact, sizeof(radioCompact), nowMs);
    }
#endif

#if H2GP_MIRROR_USB
    if (Serial) {
        writeUsbFrame(USB_KIND_COMPACT, compact, sizeof(compact));
    }
#endif

    uint8_t aux[15] = {};
    aux[0] = tempSensorCount;
    for (uint8_t i = 0; i < MAX_TEMP_SENSORS; ++i) {
        const int16_t t = tempValueValid[i] ? tempValuesRaw16[i] : MISSING_TEMP_RAW;
        putU16Le(aux + 1 + i * 2, static_cast<uint16_t>(t));
    }
    putU16Le(aux + 9, static_cast<uint16_t>(maxExternalTempRaw16));
    aux[11] = fanDutyPercent;
    putU16Le(aux + 12, auxFlags);
    aux[14] = fanControlMode;

#if H2GP_ENABLE_ESPNOW
    if (espNowReady) {
        uint8_t radioAux[3 + sizeof(aux)] = {
            CTRL_MAGIC_0, CTRL_MAGIC_1, USB_KIND_AUX
        };
        memcpy(radioAux + 3, aux, sizeof(aux));
        sendEspNowTelemetry(radioAux, sizeof(radioAux), nowMs);
    }
#endif

#if H2GP_MIRROR_USB
    if (Serial) {
        writeUsbFrame(USB_KIND_AUX, aux, sizeof(aux));
    }
#endif
#else
    uint8_t payload[TELEMETRY_MAIN_PAYLOAD_SIZE] = {};
    uint16_t status = 0;
    if (battSampleValid) status |= 1U << 0;
    if (fcSampleValid) status |= 1U << 1;
    if (freshExt) status |= 1U << 2;

    putU16Le(payload + 0, 0x3248); // "H2"
    payload[2] = 1;                // Version
    payload[3] = 41;               // Main kind
    putU16Le(payload + 4, TELEMETRY_MAIN_PAYLOAD_SIZE);
    putU16Le(payload + 6, status);
    putU32Le(payload + 8, telemetrySequence++);
    putU32Le(payload + 12, nowMs);

    encodeInaBlock(battSample, payload + 16);
    encodeInaBlock(fcSample, payload + 44);

    uint8_t validMask = 0;
    for (uint8_t i = 0; i < MAX_TEMP_SENSORS; ++i) {
        const int16_t t = tempValueValid[i] ? tempValuesRaw16[i] : MISSING_TEMP_RAW;
        putU16Le(payload + 72 + i * 2, static_cast<uint16_t>(t));
        if (tempValueValid[i]) validMask |= static_cast<uint8_t>(1U << i);
    }
    payload[80] = validMask;
    payload[81] = tempSensorCount;
    payload[82] = fanDutyPercent;
    payload[83] = fanControlMode;
    putU16Le(payload + 84, static_cast<uint16_t>(fanControlTempRaw128));
    putU16Le(payload + 86, auxFlags);

#if H2GP_ENABLE_ESPNOW
    if (espNowReady) {
        sendEspNowTelemetry(payload, sizeof(payload), nowMs);
    }
#endif

#if H2GP_MIRROR_USB
    if (Serial) {
        writeUsbFrame(USB_KIND_MAIN_TELEMETRY, payload, sizeof(payload));
    }
#endif
#endif
}

// ==========================================
// 12. NEBLOKUJÍCÍ PŘÍJEM JSON PŘÍKAZŮ (UPLINK)
// ==========================================
const char* skipWs(const char* p) {
    while (p != nullptr && (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n')) ++p;
    return p;
}

bool jsonGetString(const char* json, const char* key, char* out, const size_t outSize) {
    if (json == nullptr || key == nullptr || out == nullptr || outSize == 0) return false;
    const char* cur = strstr(json, key);
    if (cur == nullptr || (cur = strchr(cur + strlen(key), ':')) == nullptr) return false;
    cur = skipWs(cur + 1);
    if (cur == nullptr || *cur != '"') return false;
    ++cur;
    size_t idx = 0;
    while (*cur != '\0' && *cur != '"' && idx + 1 < outSize) {
        out[idx++] = *cur++;
    }
    out[idx] = '\0';
    return *cur == '"' && idx > 0;
}

bool jsonGetInt(const char* json, const char* key, int& val) {
    const char* cur = (json == nullptr) ? nullptr : strstr(json, key);
    if (cur == nullptr || (cur = strchr(cur + strlen(key), ':')) == nullptr) return false;
    cur = skipWs(cur + 1);
    char* end = nullptr;
    const long parsed = strtol(cur, &end, 10);
    if (end == cur) return false;
    val = static_cast<int>(parsed);
    return true;
}

void sanitizeDriverCode(const char* src) {
    for (uint8_t i = 0; i < 3; ++i) {
        char c = src[i];
        if (c == '\0') {
            for (uint8_t j = i; j < 3; ++j) windowDriver[j] = '-';
            break;
        }
        if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
        const bool ok = (c == '-') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9');
        windowDriver[i] = ok ? c : '-';
    }
    windowDriver[3] = '\0';
}

void handleJsonCommand(const char* line, const uint32_t nowMs) {
    char cmd[16] = {};
    if (!jsonGetString(line, "\"cmd\"", cmd, sizeof(cmd))) {
        return;
    }

    if (strcmp(cmd, "fan") == 0) {
        char mode[16] = {};
        if (!jsonGetString(line, "\"mode\"", mode, sizeof(mode))) {
            return;
        }
        if (strcmp(mode, "manual") == 0) {
            int duty = static_cast<int>(manualFanDutyPercent);
            if (jsonGetInt(line, "\"duty\"", duty)) {
                manualFanDutyPercent = static_cast<uint8_t>(constrain(duty, 0, 100));
            }
            fanControlMode = FAN_MODE_MANUAL;
            updateFanControl(nowMs);
        } else if (strcmp(mode, "off") == 0) {
            fanControlMode = FAN_MODE_OFF;
            updateFanControl(nowMs);
        } else if (strcmp(mode, "auto") == 0) {
            fanControlMode = FAN_MODE_AUTO;
            updateFanControl(nowMs);
        }
        return;
    }

    if (strcmp(cmd, "sign") == 0) {
        char driver[8] = {};
        if (jsonGetString(line, "\"driver\"", driver, sizeof(driver))) {
            sanitizeDriverCode(driver);
        }
    }
}

void pollSerialCommands(const uint32_t nowMs) {
    while (Serial.available() > 0) {
        const char ch = static_cast<char>(Serial.read());
        if (ch == '\r') continue;
        if (ch == '\n') {
            rxLineBuf[rxLineLen] = '\0';
            if (rxLineLen > 0) {
                handleJsonCommand(rxLineBuf, nowMs);
            }
            rxLineLen = 0;
            continue;
        }
        if (rxLineLen + 1 < sizeof(rxLineBuf)) {
            rxLineBuf[rxLineLen++] = ch;
        } else {
            rxLineLen = 0; // Přetečení řádku bezpečně zahodíme
        }
    }
}

// ==========================================
// 13. ESP-NOW BEZDRÁTOVÁ KOMUNIKACE
// ==========================================
bool queueCtrlCmd(const PendingCtrlCmd& cmd) {
    bool queued = false;
    portENTER_CRITICAL(&ctrlMux);
    if (ctrlCount < CTRL_QUEUE_CAP) {
        ctrlQueue[ctrlTail] = cmd;
        ctrlTail = static_cast<uint8_t>((ctrlTail + 1U) % CTRL_QUEUE_CAP);
        ctrlCount = static_cast<uint8_t>(ctrlCount + 1U);
        queued = true;
    }
    portEXIT_CRITICAL(&ctrlMux);
    return queued;
}

bool popCtrlCmd(PendingCtrlCmd& cmd) {
    bool ok = false;
    portENTER_CRITICAL(&ctrlMux);
    if (ctrlCount > 0) {
        cmd = ctrlQueue[ctrlHead];
        ctrlHead = static_cast<uint8_t>((ctrlHead + 1U) % CTRL_QUEUE_CAP);
        ctrlCount = static_cast<uint8_t>(ctrlCount - 1U);
        ok = true;
    }
    portEXIT_CRITICAL(&ctrlMux);
    return ok;
}

#if ESP_IDF_VERSION >= ESP_IDF_VERSION_VAL(5, 5, 0)
void onEspNowSent(const esp_now_send_info_t* info, esp_now_send_status_t status) {
    (void)info;
    espNowTxBusy = false;
    if (status == ESP_NOW_SEND_SUCCESS) {
        espNowConsecFail = 0;
    } else if (espNowConsecFail < 255) {
        espNowConsecFail = static_cast<uint8_t>(espNowConsecFail + 1U);
    }
}
#else
void onEspNowSent(const uint8_t* mac, esp_now_send_status_t status) {
    (void)mac;
    espNowTxBusy = false;
    if (status == ESP_NOW_SEND_SUCCESS) {
        espNowConsecFail = 0;
    } else if (espNowConsecFail < 255) {
        espNowConsecFail = static_cast<uint8_t>(espNowConsecFail + 1U);
    }
}
#endif

#if ESP_IDF_VERSION >= ESP_IDF_VERSION_VAL(5, 0, 0)
void onEspNowRecv(const esp_now_recv_info_t* info, const uint8_t* data, int len) {
    if (info == nullptr || info->src_addr == nullptr || data == nullptr) return;
    const uint8_t* srcMac = info->src_addr;
#else
void onEspNowRecv(const uint8_t* srcMac, const uint8_t* data, int len) {
    if (srcMac == nullptr || data == nullptr) return;
#endif
    if (len != static_cast<int>(CTRL_PACKET_SIZE)) return;
    if (data[0] != CTRL_MAGIC_0 || data[1] != CTRL_MAGIC_1 || data[2] != CTRL_VER) return;
    if (usbCrc16(data, 10) != getU16Le(data + 10)) return;

    const uint8_t kind = data[3];
    if (kind != CTRL_KIND_FAN && kind != CTRL_KIND_SIGN && kind != CTRL_KIND_HELLO) return;

    PendingCtrlCmd cmd;
    memcpy(cmd.srcMac, srcMac, sizeof(cmd.srcMac));
    cmd.cmdId = getU16Le(data + 4);
    cmd.kind = kind;
    if (kind == CTRL_KIND_FAN) {
        cmd.fanMode = data[6];
        cmd.fanDuty = data[7];
    } else if (kind == CTRL_KIND_SIGN) {
        cmd.driver[0] = static_cast<char>(data[6]);
        cmd.driver[1] = static_cast<char>(data[7]);
        cmd.driver[2] = static_cast<char>(data[8]);
    }
    queueCtrlCmd(cmd);
}

bool setupEspNow() {
#if !H2GP_ENABLE_ESPNOW
    return false;
#else
    WiFi.mode(WIFI_STA);
    WiFi.disconnect();
    WiFi.setSleep(false);
    WiFi.setTxPower(H2GP_WIFI_TX_POWER);
    if (esp_wifi_set_ps(WIFI_PS_NONE) != ESP_OK) return false;
    if (esp_now_init() != ESP_OK) return false;

    esp_now_register_send_cb(onEspNowSent);
    esp_now_register_recv_cb(onEspNowRecv);

    esp_wifi_set_promiscuous(true);
    esp_wifi_set_channel(H2GP_ESPNOW_CHANNEL, WIFI_SECOND_CHAN_NONE);
    esp_wifi_set_promiscuous(false);

    esp_now_peer_info_t bcast = {};
    memcpy(bcast.peer_addr, kEspNowBroadcastMac, 6);
    bcast.channel = H2GP_ESPNOW_CHANNEL;
    bcast.encrypt = false;
    bcast.ifidx = WIFI_IF_STA;
    const esp_err_t err = esp_now_add_peer(&bcast);
    return err == ESP_OK || err == ESP_ERR_ESPNOW_EXIST;
#endif
}

#if H2GP_ENABLE_ESPNOW
void learnReceiverPeer(const uint8_t* srcMac) {
    if (!espNowReady || srcMac == nullptr) return;
    if (hasReceiverPeer && memcmp(receiverPeerMac, srcMac, 6) == 0) {
        espNowConsecFail = 0;
        return;
    }

    if (hasReceiverPeer) {
        esp_now_del_peer(receiverPeerMac);
    }

    esp_now_peer_info_t peer = {};
    memcpy(peer.peer_addr, srcMac, 6);
    peer.channel = H2GP_ESPNOW_CHANNEL;
    peer.encrypt = false;
    peer.ifidx = WIFI_IF_STA;
    const esp_err_t addRes = esp_now_add_peer(&peer);
    if (addRes == ESP_OK || addRes == ESP_ERR_ESPNOW_EXIST) {
        memcpy(receiverPeerMac, srcMac, 6);
        hasReceiverPeer = true;
        espNowConsecFail = 0;
    }
}

void sendEspNowTelemetry(const uint8_t* data, const size_t len, const uint32_t nowMs) {
    if (!espNowReady || data == nullptr || len == 0) return;

    if (espNowTxBusy) {
        if (nowMs - espNowTxStartedMs < ESPNOW_TX_BUSY_TIMEOUT_MS) {
            return;
        }
        espNowTxBusy = false;
    }

    if (hasReceiverPeer && espNowConsecFail >= ESPNOW_UNICAST_FAIL_FALLBACK) {
        hasReceiverPeer = false;
        espNowConsecFail = 0;
    }

    const uint8_t* dst = hasReceiverPeer ? receiverPeerMac : kEspNowBroadcastMac;
    espNowTxBusy = true;
    espNowTxStartedMs = nowMs;
    if (esp_now_send(dst, data, len) != ESP_OK) {
        espNowTxBusy = false;
    }
}
#endif

void sendEspNowAck(const uint8_t* dstMac, const uint16_t cmdId, const uint8_t status) {
    if (!espNowReady || dstMac == nullptr) return;

    esp_now_peer_info_t peer = {};
    memcpy(peer.peer_addr, dstMac, 6);
    peer.channel = H2GP_ESPNOW_CHANNEL;
    peer.encrypt = false;
    peer.ifidx = WIFI_IF_STA;
    const esp_err_t addRes = esp_now_add_peer(&peer);
    if (addRes != ESP_OK && addRes != ESP_ERR_ESPNOW_EXIST) return;

    uint8_t ack[CTRL_PACKET_SIZE] = {};
    ack[0] = CTRL_MAGIC_0;
    ack[1] = CTRL_MAGIC_1;
    ack[2] = CTRL_VER;
    ack[3] = CTRL_KIND_ACK;
    putU16Le(ack + 4, cmdId);
    ack[6] = fanControlMode;
    ack[7] = fanDutyPercent;
    ack[8] = status;
    ack[9] = 0;
    putU16Le(ack + 10, usbCrc16(ack, 10));
    esp_now_send(dstMac, ack, sizeof(ack));
}

void processEspNowCommands(const uint32_t nowMs) {
    PendingCtrlCmd cmd;
    while (popCtrlCmd(cmd)) {
#if H2GP_ENABLE_ESPNOW
        learnReceiverPeer(cmd.srcMac);
#endif
        if (cmd.kind == CTRL_KIND_HELLO) {
            continue;
        }

        uint8_t status = 0; // 0 = applied, 1 = rejected
        if (cmd.kind == CTRL_KIND_FAN) {
            if (cmd.fanMode == FAN_MODE_MANUAL) {
                manualFanDutyPercent = clampDuty(cmd.fanDuty);
                fanControlMode = FAN_MODE_MANUAL;
                updateFanControl(nowMs);
            } else if (cmd.fanMode == FAN_MODE_OFF) {
                fanControlMode = FAN_MODE_OFF;
                updateFanControl(nowMs);
            } else if (cmd.fanMode == FAN_MODE_AUTO) {
                fanControlMode = FAN_MODE_AUTO;
                updateFanControl(nowMs);
            } else {
                status = 1;
            }
        } else if (cmd.kind == CTRL_KIND_SIGN) {
            char tmp[4] = {cmd.driver[0], cmd.driver[1], cmd.driver[2], '\0'};
            sanitizeDriverCode(tmp);
        } else {
            status = 1;
        }
        sendEspNowAck(cmd.srcMac, cmd.cmdId, status);
    }
}

// ==========================================
// 14. SETUP A HLAVNÍ SMYČKA
// ==========================================
void setup() {
    // Kritická bezpečnostní sekvence před čímkoliv jiným (Q-004):
    // Ihned nastavit bezpečný stav výkonových pinů při 80 MHz.
    setCpuFrequencyMhz(80);
    pinMode(GATE_Q1, OUTPUT);
    pinMode(GATE_Q2, OUTPUT);
    pinMode(RELAY_PIN, OUTPUT);
    pinMode(FAN_PWM_PIN, OUTPUT);
    forceSafePowerOutputs();
    digitalWrite(FAN_PWM_PIN, LOW);

    Serial.begin(115200);
    Wire.begin(SDA_PIN, SCL_PIN);
    Wire.setClock(400000);
    Wire.setTimeOut(5);

    battInaPresent = initIna228(INA1_ADDR);
    fcInaPresent = initIna228(INA2_ADDR);

    espNowReady = setupEspNow();

    if (setupTimers()) {
        switchingTimersStartedMs = millis();
    } else {
        switchingTimerFault = true;
        forceSafePowerOutputs();
    }

    oneWireRelease();
    lastTempDiscoveryMs = millis() - TEMP_DISCOVERY_INTERVAL_MS;
    fanPwmReady = setupFanPwm();
    setFanDutyPercent(FAN_STARTUP_DUTY_PERCENT);

    nextTelemetryMs = millis();
}

void loop() {
    const uint32_t nowMs = millis();
    pollSerialCommands(nowMs);
    processEspNowCommands(nowMs);

    if (static_cast<int32_t>(nowMs - nextTelemetryMs) >= 0) {
        do {
            nextTelemetryMs += TELEMETRY_INTERVAL_MS;
        } while (static_cast<int32_t>(nowMs - nextTelemetryMs) >= 0);

        sampleInaChannels(nowMs);
        updateFanControl(nowMs);
        transmitTelemetry(nowMs);
    }

    if (optionalPeripheralWorkAllowed(nowMs)) {
        updateTemperatureSensors(nowMs);
    }
}
