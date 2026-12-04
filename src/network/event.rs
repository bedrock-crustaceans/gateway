use crate::network::codec::Decoded;
use crate::network::source::Source;
use chrono::{DateTime, Local};
use std::net::SocketAddr;

pub enum Captured {
    Packet { frame: Vec<u8>, source: Source, addr: SocketAddr, at: DateTime<Local> },
    Event(NetworkEvent),
}

pub enum NetworkEvent {
    Connected(SocketAddr),
    Disconnected(SocketAddr, String),
    Packet {
        decoded: Decoded,
        frame: Vec<u8>,
        source: Source,
        addr: SocketAddr,
        at: DateTime<Local>,
    },
    Pong(Box<[u8]>),
    SignIn {
        url: String,
        code: String,
    },
    SignedIn,
    Error(String),
}
