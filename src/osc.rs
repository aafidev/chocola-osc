// src/osc.rs
use std::net::UdpSocket;
use rosc::{encoder, OscMessage, OscPacket, OscType};

pub fn send_osc(addr: &str, args: Vec<OscType>) {
    let socket = UdpSocket::bind("0.0.0.0:0").expect("Failed to bind socket");
    let vrchat_addr = "127.0.0.1:9000";

    let msg = OscMessage {
        addr: addr.to_string(),
        args,
    };

    let packet = OscPacket::Message(msg);
    let buf = encoder::encode(&packet).expect("Failed to encode OSC packet");
    let _ = socket.send_to(&buf, vrchat_addr);
}

pub fn send_message_to_chat(message: &str) {
    send_chatbox(message, true);
}

/// `/chatbox/input s b n`: text, send immediately (skip the keyboard), and
/// whether VRChat plays the notification sound. Live updates pass `notify =
/// false` so a status ticking every few seconds doesn't ping everyone nearby.
pub fn send_chatbox(message: &str, notify: bool) {
    send_osc(
        "/chatbox/input",
        vec![
            OscType::String(message.to_string()),
            OscType::Bool(true),
            OscType::Bool(notify),
        ],
    );
}

pub fn send_osc_control(addr: &str, value: OscType) {
    send_osc(addr, vec![value]);
}
