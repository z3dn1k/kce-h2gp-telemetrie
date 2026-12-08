// H2GP Rev3 Pit-Lane Receiver Dongle (Seeed Studio XIAO ESP32-C3 @ 80 MHz)
// Layout: MCU.ino (ESP32-C3) --ESP-NOW--> receiver.ino (Seeed XIAO ESP32-C3) --USB H2GP v1--> Rust Dashboard

#include <Arduino.h>
#include <WiFi.h>
#include <esp_now.h>
#include <esp_wifi.h>
#include <esp_idf_version.h>
#include <stdlib.h>
#include <string.h>

#ifndef H2GP_ESPNOW_CHANNEL
#define H2GP_ESPNOW_CHANNEL 1
#endif

#ifndef H2GP_WIFI_TX_POWER
#define H2GP_WIFI_TX_POWER WIFI_POWER_13dBm
#endif

// 0 = čistý binární USB výstup pro Rust dashboard (žádné textové logy do Serial!)
#ifndef H2GP_RECEIVER_DEBUG
#define H2GP_RECEIVER_DEBUG 0
#endif

namespace {

constexpr uint8_t USB_FRAME_MAGIC[4] = {0x48, 0x32, 0x47, 0x50}; // "H2GP"
constexpr uint8_t USB_FRAME_VERSION = 1;
constexpr uint8_t USB_KIND_MAIN_TELEMETRY = 1;
constexpr uint8_t USB_KIND_COMPACT = 2;
constexpr uint8_t USB_KIND_AUX = 42;
constexpr uint8_t USB_KIND_CONTROL_ACK = 45;
constexpr size_t TELEMETRY_MAIN_PAYLOAD_SIZE = 88;
constexpr size_t TELEMETRY_COMPACT_PAYLOAD_SIZE = 12;
constexpr size_t TELEMETRY_AUX_PAYLOAD_SIZE = 15;
constexpr size_t CONTROL_ACK_PAYLOAD_SIZE = 10;
constexpr uint8_t ACK_STATUS_OK = 0;
constexpr uint8_t ACK_STATUS_TIMEOUT = 1;

// Binární ESP-NOW řídicí paket (12 B, identický s MCU.ino)
constexpr uint8_t CTRL_MAGIC_0 = 0x48; // 'H'
constexpr uint8_t CTRL_MAGIC_1 = 0x32; // '2'
constexpr uint8_t CTRL_VER = 1;
constexpr uint8_t CTRL_KIND_FAN = 1;
constexpr uint8_t CTRL_KIND_SIGN = 2;
constexpr uint8_t CTRL_KIND_ACK = 3;
constexpr uint8_t CTRL_KIND_HELLO = 4;
constexpr size_t CTRL_PACKET_SIZE = 12;
constexpr uint32_t HELLO_INTERVAL_MS = 2000;

constexpr uint8_t FAN_MODE_AUTO = 0;
constexpr uint8_t FAN_MODE_MANUAL = 1;
constexpr uint8_t FAN_MODE_OFF = 2;

constexpr size_t RX_FRAME_MAX_LEN = 250;
constexpr uint8_t RX_QUEUE_CAP = 8;
constexpr uint8_t PENDING_CMD_CAP = 4;
constexpr uint8_t CMD_MAX_ATTEMPTS = 6;
constexpr uint32_t CMD_RETRY_INTERVAL_MS = 35;
constexpr size_t SERIAL_LINE_CAP = 160;
constexpr uint8_t kBroadcastMac[6] = {0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF};

struct RxFrame {
    uint8_t srcMac[6] = {};
    uint16_t len = 0;
    uint8_t data[RX_FRAME_MAX_LEN] = {};
};

struct PendingUplinkCmd {
    bool active = false;
    uint16_t cmdId = 0;
    uint8_t cmdKind = 0;
    uint8_t attempts = 0;
    uint32_t lastAttemptMs = 0;
    uint32_t queuedAtUs = 0;
    uint8_t packet[CTRL_PACKET_SIZE] = {};
};

portMUX_TYPE rxMux = portMUX_INITIALIZER_UNLOCKED;
RxFrame rxQueue[RX_QUEUE_CAP];
volatile uint8_t rxHead = 0;
volatile uint8_t rxTail = 0;
volatile uint8_t rxCount = 0;

PendingUplinkCmd pendingCmds[PENDING_CMD_CAP];
uint16_t nextCmdId = 1;
bool espNowReady = false;
bool hasMcuPeer = false;
uint8_t mcuPeerMac[6] = {};
volatile bool radioTxBusy = false;
volatile uint32_t radioTxBusyAtMs = 0;
uint32_t lastHelloSentMs = 0;
bool helloRequested = false;

volatile uint32_t rxQueueOverflowCount = 0;
uint32_t rxTotalPackets = 0;
uint32_t rxForwardedPackets = 0;
uint32_t rxDroppedPackets = 0;
uint32_t ackOkCount = 0;
uint32_t ackTimeoutCount = 0;
uint32_t lastRxAtMs = 0;

#if H2GP_RECEIVER_DEBUG
constexpr uint32_t DEBUG_STATS_INTERVAL_MS = 2000;
uint32_t lastDebugStatsMs = 0;
#endif

char serialLineBuf[SERIAL_LINE_CAP] = {};
size_t serialLineLen = 0;

inline uint16_t getU16Le(const uint8_t* in) {
    return static_cast<uint16_t>(in[0]) | (static_cast<uint16_t>(in[1]) << 8);
}

inline void putU16Le(uint8_t* out, const uint16_t value) {
    out[0] = static_cast<uint8_t>(value & 0xFFU);
    out[1] = static_cast<uint8_t>((value >> 8) & 0xFFU);
}

inline void putU32Le(uint8_t* out, const uint32_t value) {
    out[0] = static_cast<uint8_t>(value & 0xFFU);
    out[1] = static_cast<uint8_t>((value >> 8) & 0xFFU);
    out[2] = static_cast<uint8_t>((value >> 16) & 0xFFU);
    out[3] = static_cast<uint8_t>((value >> 24) & 0xFFU);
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
    memcpy(header, USB_FRAME_MAGIC, 4);
    header[4] = USB_FRAME_VERSION;
    header[5] = kind;
    putU16Le(header + 6, static_cast<uint16_t>(payloadLen));
    putU16Le(header + 8, usbCrc16(payload, payloadLen));

    return Serial.write(header, sizeof(header)) == sizeof(header) &&
           Serial.write(payload, payloadLen) == payloadLen;
}

bool enqueueRxFrame(const uint8_t* srcMac, const uint8_t* data, const int len) {
    if (srcMac == nullptr || data == nullptr || len <= 0 || len > static_cast<int>(RX_FRAME_MAX_LEN)) {
        return false;
    }
    bool queued = false;
    portENTER_CRITICAL(&rxMux);
    if (rxCount < RX_QUEUE_CAP) {
        RxFrame& slot = rxQueue[rxTail];
        memcpy(slot.srcMac, srcMac, 6);
        slot.len = static_cast<uint16_t>(len);
        memcpy(slot.data, data, static_cast<size_t>(len));
        rxTail = static_cast<uint8_t>((rxTail + 1U) % RX_QUEUE_CAP);
        rxCount = static_cast<uint8_t>(rxCount + 1U);
        queued = true;
    } else {
        rxQueueOverflowCount = rxQueueOverflowCount + 1U;
    }
    portEXIT_CRITICAL(&rxMux);
    return queued;
}

bool popRxFrame(RxFrame& out) {
    bool ok = false;
    portENTER_CRITICAL(&rxMux);
    if (rxCount > 0) {
        out = rxQueue[rxHead];
        rxHead = static_cast<uint8_t>((rxHead + 1U) % RX_QUEUE_CAP);
        rxCount = static_cast<uint8_t>(rxCount - 1U);
        ok = true;
    }
    portEXIT_CRITICAL(&rxMux);
    return ok;
}

#if ESP_IDF_VERSION >= ESP_IDF_VERSION_VAL(5, 5, 0)
void onEspNowSent(const esp_now_send_info_t* info, esp_now_send_status_t status) {
    (void)info;
    (void)status;
    radioTxBusy = false;
}
#else
void onEspNowSent(const uint8_t* mac, esp_now_send_status_t status) {
    (void)mac;
    (void)status;
    radioTxBusy = false;
}
#endif

#if ESP_IDF_VERSION >= ESP_IDF_VERSION_VAL(5, 0, 0)
void onEspNowRecv(const esp_now_recv_info_t* info, const uint8_t* data, int len) {
    if (info == nullptr || info->src_addr == nullptr) return;
    enqueueRxFrame(info->src_addr, data, len);
}
#else
void onEspNowRecv(const uint8_t* srcMac, const uint8_t* data, int len) {
    enqueueRxFrame(srcMac, data, len);
}
#endif

bool addEspNowPeer(const uint8_t* mac) {
    esp_now_peer_info_t peer = {};
    memcpy(peer.peer_addr, mac, 6);
    peer.channel = H2GP_ESPNOW_CHANNEL;
    peer.encrypt = false;
    peer.ifidx = WIFI_IF_STA;
    const esp_err_t err = esp_now_add_peer(&peer);
    return err == ESP_OK || err == ESP_ERR_ESPNOW_EXIST;
}

bool setupEspNow() {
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

    return addEspNowPeer(kBroadcastMac);
}

void learnMcuPeer(const uint8_t* srcMac) {
    if (srcMac == nullptr) return;
    if (hasMcuPeer && memcmp(mcuPeerMac, srcMac, 6) == 0) return;

    if (hasMcuPeer) {
        esp_now_del_peer(mcuPeerMac);
    }
    if (addEspNowPeer(srcMac)) {
        memcpy(mcuPeerMac, srcMac, 6);
        hasMcuPeer = true;
        helloRequested = true;
    }
}

bool isMainTelemetryFrame(const uint8_t* data, const size_t len) {
    return data != nullptr &&
           len == TELEMETRY_MAIN_PAYLOAD_SIZE &&
           data[0] == 0x48 && data[1] == 0x32 && // "H2"
           data[2] == 1 && data[3] == 41 &&
           getU16Le(data + 4) == TELEMETRY_MAIN_PAYLOAD_SIZE;
}

bool isCtrlAckPacket(const uint8_t* data, const size_t len) {
    return data != nullptr &&
           len == CTRL_PACKET_SIZE &&
           data[0] == CTRL_MAGIC_0 && data[1] == CTRL_MAGIC_1 &&
           data[2] == CTRL_VER && data[3] == CTRL_KIND_ACK &&
           usbCrc16(data, 10) == getU16Le(data + 10);
}

void emitControlAck(const PendingUplinkCmd& pending, const bool applied, const uint8_t status) {
    const uint32_t rttUs = micros() - pending.queuedAtUs;
    uint8_t payload[CONTROL_ACK_PAYLOAD_SIZE] = {};
    putU16Le(payload + 0, pending.cmdId);
    payload[2] = pending.cmdKind;
    payload[3] = applied ? 1U : 0U;
    payload[4] = status;
    payload[5] = pending.attempts;
    putU32Le(payload + 6, rttUs);
    writeUsbFrame(USB_KIND_CONTROL_ACK, payload, sizeof(payload));

#if H2GP_RECEIVER_DEBUG
    if (applied) {
        Serial.printf(
            "[RX] ACK id=%u kind=%u att=%u rtt=%luus\n",
            static_cast<unsigned>(pending.cmdId),
            static_cast<unsigned>(pending.cmdKind),
            static_cast<unsigned>(pending.attempts),
            static_cast<unsigned long>(rttUs)
        );
    } else {
        Serial.printf(
            "[RX] ACK TIMEOUT id=%u kind=%u att=%u rtt=%luus\n",
            static_cast<unsigned>(pending.cmdId),
            static_cast<unsigned>(pending.cmdKind),
            static_cast<unsigned>(pending.attempts),
            static_cast<unsigned long>(rttUs)
        );
    }
#endif
}

void handleCtrlAck(const uint8_t* data) {
    const uint16_t ackCmdId = getU16Le(data + 4);
    for (PendingUplinkCmd& pending : pendingCmds) {
        if (pending.active && pending.cmdId == ackCmdId) {
            ++ackOkCount;
            emitControlAck(pending, true, ACK_STATUS_OK);
            pending.active = false;
            return;
        }
    }
}

void processRxFrames() {
    RxFrame frame;
    while (popRxFrame(frame)) {
        ++rxTotalPackets;
        lastRxAtMs = millis();

        if (isCtrlAckPacket(frame.data, frame.len)) {
            handleCtrlAck(frame.data);
            continue;
        }

        if (isMainTelemetryFrame(frame.data, frame.len)) {
            learnMcuPeer(frame.srcMac);
            if (writeUsbFrame(USB_KIND_MAIN_TELEMETRY, frame.data, frame.len)) {
                ++rxForwardedPackets;
            } else {
                ++rxDroppedPackets;
            }
            continue;
        }

        // Volitelná podpora kompaktního ESP-NOW rámce (Kind 2 / Kind 42)
        if (frame.len == 3 + TELEMETRY_COMPACT_PAYLOAD_SIZE &&
            frame.data[0] == CTRL_MAGIC_0 && frame.data[1] == CTRL_MAGIC_1 &&
            frame.data[2] == USB_KIND_COMPACT) {
            learnMcuPeer(frame.srcMac);
            if (writeUsbFrame(USB_KIND_COMPACT, frame.data + 3, TELEMETRY_COMPACT_PAYLOAD_SIZE)) {
                ++rxForwardedPackets;
            } else {
                ++rxDroppedPackets;
            }
            continue;
        }
        if (frame.len == 3 + TELEMETRY_AUX_PAYLOAD_SIZE &&
            frame.data[0] == CTRL_MAGIC_0 && frame.data[1] == CTRL_MAGIC_1 &&
            frame.data[2] == USB_KIND_AUX) {
            learnMcuPeer(frame.srcMac);
            if (writeUsbFrame(USB_KIND_AUX, frame.data + 3, TELEMETRY_AUX_PAYLOAD_SIZE)) {
                ++rxForwardedPackets;
            } else {
                ++rxDroppedPackets;
            }
            continue;
        }

        ++rxDroppedPackets;
    }
}

// ==========================================
// JSON UPLINK Z RUST DASHBOARDU -> ESP-NOW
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

uint16_t allocCmdId() {
    const uint16_t id = nextCmdId++;
    if (nextCmdId == 0) nextCmdId = 1;
    return id == 0 ? allocCmdId() : id;
}

void queueCtrlPacket(const uint8_t kind, const uint8_t b6, const uint8_t b7, const uint8_t b8) {
    const uint16_t id = allocCmdId();
    uint8_t pkt[CTRL_PACKET_SIZE] = {};
    pkt[0] = CTRL_MAGIC_0;
    pkt[1] = CTRL_MAGIC_1;
    pkt[2] = CTRL_VER;
    pkt[3] = kind;
    putU16Le(pkt + 4, id);
    pkt[6] = b6;
    pkt[7] = b7;
    pkt[8] = b8;
    pkt[9] = 0;
    putU16Le(pkt + 10, usbCrc16(pkt, 10));

    for (PendingUplinkCmd& pending : pendingCmds) {
        if (!pending.active) {
            pending.active = true;
            pending.cmdId = id;
            pending.cmdKind = kind;
            pending.attempts = 0;
            pending.lastAttemptMs = 0;
            pending.queuedAtUs = micros();
            memcpy(pending.packet, pkt, sizeof(pkt));
            return;
        }
    }
    // Pokud je fronta plná, přepíšeme nejstarší slot 0
    pendingCmds[0].active = true;
    pendingCmds[0].cmdId = id;
    pendingCmds[0].cmdKind = kind;
    pendingCmds[0].attempts = 0;
    pendingCmds[0].lastAttemptMs = 0;
    pendingCmds[0].queuedAtUs = micros();
    memcpy(pendingCmds[0].packet, pkt, sizeof(pkt));
}

void handleJsonCommand(const char* line) {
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
            int duty = 70;
            jsonGetInt(line, "\"duty\"", duty);
            const uint8_t clamped = static_cast<uint8_t>(constrain(duty, 0, 100));
            queueCtrlPacket(CTRL_KIND_FAN, FAN_MODE_MANUAL, clamped, 0);
        } else if (strcmp(mode, "off") == 0) {
            queueCtrlPacket(CTRL_KIND_FAN, FAN_MODE_OFF, 0, 0);
        } else if (strcmp(mode, "auto") == 0) {
            queueCtrlPacket(CTRL_KIND_FAN, FAN_MODE_AUTO, 0, 0);
        }
        return;
    }

    if (strcmp(cmd, "sign") == 0) {
        char rawDriver[8] = {};
        if (!jsonGetString(line, "\"driver\"", rawDriver, sizeof(rawDriver))) {
            return;
        }
        char sanitized[3] = {'-', '-', '-'};
        for (uint8_t i = 0; i < 3; ++i) {
            char c = rawDriver[i];
            if (c == '\0') break;
            if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
            const bool ok = (c == '-') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9');
            sanitized[i] = ok ? c : '-';
        }
        queueCtrlPacket(
            CTRL_KIND_SIGN,
            static_cast<uint8_t>(sanitized[0]),
            static_cast<uint8_t>(sanitized[1]),
            static_cast<uint8_t>(sanitized[2])
        );
    }
}

void pollSerialCommands() {
    while (Serial.available() > 0) {
        const char ch = static_cast<char>(Serial.read());
        if (ch == '\r') continue;
        if (ch == '\n') {
            serialLineBuf[serialLineLen] = '\0';
            if (serialLineLen > 0) {
                handleJsonCommand(serialLineBuf);
            }
            serialLineLen = 0;
            continue;
        }
        if (serialLineLen + 1 < sizeof(serialLineBuf)) {
            serialLineBuf[serialLineLen++] = ch;
        } else {
            serialLineLen = 0;
        }
    }
}

void servicePendingUplink(const uint32_t nowMs) {
    if (!espNowReady) return;
    if (radioTxBusy) {
        if (nowMs - radioTxBusyAtMs < 100) return;
        radioTxBusy = false;
    }

    const uint8_t* target = hasMcuPeer ? mcuPeerMac : kBroadcastMac;
    for (PendingUplinkCmd& pending : pendingCmds) {
        if (!pending.active) continue;
        if (pending.attempts >= CMD_MAX_ATTEMPTS) {
            ++ackTimeoutCount;
            emitControlAck(pending, false, ACK_STATUS_TIMEOUT);
            pending.active = false;
            continue;
        }
        if (pending.attempts != 0 && (nowMs - pending.lastAttemptMs < CMD_RETRY_INTERVAL_MS)) {
            continue;
        }

        radioTxBusy = true;
        radioTxBusyAtMs = nowMs;
        if (esp_now_send(target, pending.packet, sizeof(pending.packet)) != ESP_OK) {
            radioTxBusy = false;
        }
        pending.lastAttemptMs = nowMs;
        pending.attempts = static_cast<uint8_t>(pending.attempts + 1U);
        return;
    }
}

void serviceHelloHeartbeat(const uint32_t nowMs) {
    if (!espNowReady || !hasMcuPeer || radioTxBusy) {
        return;
    }
    if (!helloRequested && (nowMs - lastHelloSentMs < HELLO_INTERVAL_MS)) {
        return;
    }

    uint8_t pkt[CTRL_PACKET_SIZE] = {};
    pkt[0] = CTRL_MAGIC_0;
    pkt[1] = CTRL_MAGIC_1;
    pkt[2] = CTRL_VER;
    pkt[3] = CTRL_KIND_HELLO;
    putU16Le(pkt + 4, 0);
    putU16Le(pkt + 10, usbCrc16(pkt, 10));

    radioTxBusy = true;
    radioTxBusyAtMs = nowMs;
    if (esp_now_send(mcuPeerMac, pkt, sizeof(pkt)) != ESP_OK) {
        radioTxBusy = false;
    }
    lastHelloSentMs = nowMs;
    helloRequested = false;
}

#if H2GP_RECEIVER_DEBUG
void maybePrintDebugStats(const uint32_t nowMs) {
    if (nowMs - lastDebugStatsMs < DEBUG_STATS_INTERVAL_MS) {
        return;
    }
    lastDebugStatsMs = nowMs;

    uint32_t ovf = 0;
    portENTER_CRITICAL(&rxMux);
    ovf = rxQueueOverflowCount;
    portEXIT_CRITICAL(&rxMux);

    char peerStr[18] = "none";
    if (hasMcuPeer) {
        snprintf(
            peerStr,
            sizeof(peerStr),
            "%02X:%02X:%02X:%02X:%02X:%02X",
            mcuPeerMac[0],
            mcuPeerMac[1],
            mcuPeerMac[2],
            mcuPeerMac[3],
            mcuPeerMac[4],
            mcuPeerMac[5]
        );
    }

    const long lastAgeMs = (rxTotalPackets > 0) ? static_cast<long>(nowMs - lastRxAtMs) : -1L;
    Serial.printf(
        "[RX] total=%lu ok=%lu drop=%lu ovf=%lu ack=%lu/%lu peer=%s temp=%.1fC last=%ldms\n",
        static_cast<unsigned long>(rxTotalPackets),
        static_cast<unsigned long>(rxForwardedPackets),
        static_cast<unsigned long>(rxDroppedPackets),
        static_cast<unsigned long>(ovf),
        static_cast<unsigned long>(ackOkCount),
        static_cast<unsigned long>(ackTimeoutCount),
        peerStr,
        static_cast<double>(temperatureRead()),
        lastAgeMs
    );
}
#endif

} // namespace

void setup() {
    setCpuFrequencyMhz(80);
    Serial.begin(115200);
    espNowReady = setupEspNow();
#if H2GP_RECEIVER_DEBUG
    Serial.printf(
        "[RX] ESP-NOW %s | mac=%s | ch=%d\n",
        espNowReady ? "ready" : "init failed",
        WiFi.macAddress().c_str(),
        static_cast<int>(H2GP_ESPNOW_CHANNEL)
    );
#endif
}

void loop() {
    const uint32_t nowMs = millis();
    pollSerialCommands();
    processRxFrames();
    servicePendingUplink(nowMs);
    serviceHelloHeartbeat(nowMs);
#if H2GP_RECEIVER_DEBUG
    maybePrintDebugStats(nowMs);
#endif
}
