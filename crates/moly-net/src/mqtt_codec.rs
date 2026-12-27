//! Pure `no_std + alloc` MQTT 3.1.1 packet encoder & streaming frame decoder.
//!
//! Zero external dependencies; shared across all networked Moly OS boards.

use alloc::string::String;
use alloc::vec::Vec;

pub const PKT_CONNACK: u8 = 0x20;
pub const PKT_PUBLISH: u8 = 0x30;
pub const PKT_SUBACK: u8 = 0x90;
pub const PKT_PINGRESP: u8 = 0xD0;

#[derive(Debug, Clone)]
pub enum MqttEvent {
    ConnAck(u8),
    Publish {
        topic: String,
        payload: String,
        qos: u8,
        pkt_id: Option<u16>,
    },
    SubAck {
        pkt_id: u16,
        code: u8,
    },
    PingResp,
    Other,
}

fn push_remaining_len(out: &mut Vec<u8>, mut len: usize) {
    loop {
        let mut byte = (len % 128) as u8;
        len /= 128;
        if len > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if len == 0 {
            break;
        }
    }
}

fn push_mqtt_str(out: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    let len = b.len().min(u16::MAX as usize) as u16;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&b[..len as usize]);
}

pub fn encode_connect(
    client_id: &str,
    user: Option<&str>,
    pass: Option<&str>,
    keepalive_s: u16,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(32 + client_id.len());
    body.extend_from_slice(&[0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04]);
    let mut flags: u8 = 0x02; // Clean Session
    if user.is_some() {
        flags |= 0x80;
    }
    if pass.is_some() {
        flags |= 0x40;
    }
    body.push(flags);
    body.extend_from_slice(&keepalive_s.to_be_bytes());
    push_mqtt_str(&mut body, client_id);
    if let Some(u) = user {
        push_mqtt_str(&mut body, u);
    }
    if let Some(p) = pass {
        push_mqtt_str(&mut body, p);
    }

    let mut pkt = Vec::with_capacity(5 + body.len());
    pkt.push(0x10);
    push_remaining_len(&mut pkt, body.len());
    pkt.extend_from_slice(&body);
    pkt
}

pub fn encode_publish_qos0(topic: &str, payload: &[u8], retain: bool) -> Vec<u8> {
    let mut body = Vec::with_capacity(2 + topic.len() + payload.len());
    push_mqtt_str(&mut body, topic);
    body.extend_from_slice(payload);

    let mut pkt = Vec::with_capacity(5 + body.len());
    pkt.push(0x30 | if retain { 0x01 } else { 0x00 });
    push_remaining_len(&mut pkt, body.len());
    pkt.extend_from_slice(&body);
    pkt
}

pub fn encode_subscribe(pkt_id: u16, topic: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(5 + topic.len());
    body.extend_from_slice(&pkt_id.to_be_bytes());
    push_mqtt_str(&mut body, topic);
    body.push(0x00); // QoS 0

    let mut pkt = Vec::with_capacity(5 + body.len());
    pkt.push(0x82);
    push_remaining_len(&mut pkt, body.len());
    pkt.extend_from_slice(&body);
    pkt
}

pub fn encode_puback(pkt_id: u16) -> [u8; 4] {
    let id = pkt_id.to_be_bytes();
    [0x40, 0x02, id[0], id[1]]
}

pub fn encode_pingreq() -> [u8; 2] {
    [0xC0, 0x00]
}

pub fn encode_disconnect() -> [u8; 2] {
    [0xE0, 0x00]
}

/// Try to pop one complete MQTT 3.1.1 packet from the front of `buf`.
pub fn try_decode_one(buf: &mut Vec<u8>) -> Option<MqttEvent> {
    if buf.len() < 2 {
        return None;
    }
    let header = buf[0];
    let mut mul: usize = 1;
    let mut rem_len: usize = 0;
    let mut len_bytes: usize = 0;

    for i in 1..buf.len().min(5) {
        let b = buf[i];
        rem_len += ((b & 0x7F) as usize) * mul;
        len_bytes += 1;
        if (b & 0x80) == 0 {
            break;
        }
        mul *= 128;
        if len_bytes == 4 && (b & 0x80) != 0 {
            buf.clear();
            return None;
        }
    }
    if len_bytes == 0 || (buf[len_bytes] & 0x80) != 0 {
        return None;
    }

    let total = 1 + len_bytes + rem_len;
    if buf.len() < total {
        return None;
    }

    let payload = &buf[1 + len_bytes..total];
    let pkt_type = header & 0xF0;

    let ev = match pkt_type {
        PKT_CONNACK if payload.len() >= 2 => MqttEvent::ConnAck(payload[1]),
        PKT_PINGRESP => MqttEvent::PingResp,
        PKT_SUBACK if payload.len() >= 3 => MqttEvent::SubAck {
            pkt_id: u16::from_be_bytes([payload[0], payload[1]]),
            code: payload[2],
        },
        PKT_PUBLISH if payload.len() >= 2 => {
            let tlen = u16::from_be_bytes([payload[0], payload[1]]) as usize;
            let qos = (header >> 1) & 0x03;
            let mut off = 2 + tlen;
            if off <= payload.len() {
                let topic = String::from_utf8_lossy(&payload[2..off]).into_owned();
                let pkt_id = if qos > 0 && off + 2 <= payload.len() {
                    let id = u16::from_be_bytes([payload[off], payload[off + 1]]);
                    off += 2;
                    Some(id)
                } else {
                    None
                };
                let body = if off <= payload.len() {
                    String::from_utf8_lossy(&payload[off..]).into_owned()
                } else {
                    String::new()
                };
                MqttEvent::Publish {
                    topic,
                    payload: body,
                    qos,
                    pkt_id,
                }
            } else {
                MqttEvent::Other
            }
        }
        _ => MqttEvent::Other,
    };

    buf.drain(..total);
    Some(ev)
}
