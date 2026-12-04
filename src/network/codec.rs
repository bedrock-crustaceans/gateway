use crate::{BedrockConnection, BedrockProtocol};
use bedrock::network::codec::{join_batch, split_batch};
use bedrock::protocol::codec::trace::{FieldSpan, trace};
use bedrock::protocol::codec::{PacketDyn, PacketHeader, Packets, ProtoCodec, UnknownPacket};
use bedrock::protocol::error::PacketCodecError;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

pub type Frame = Vec<u8>;

pub async fn read_frames(conn: &mut BedrockConnection) -> Result<Vec<Frame>, String> {
    let batch = conn.recv_batch().await.map_err(|e| e.to_string())?;
    let frames = split_batch(&batch).map_err(|e| e.to_string())?;
    Ok(frames.into_iter().map(<[u8]>::to_vec).collect())
}

pub async fn write_frames(conn: &mut BedrockConnection, frames: &[Frame]) -> Result<(), String> {
    if frames.is_empty() {
        return Ok(());
    }

    conn.send_batch(join_batch(frames)).await.map_err(|e| e.to_string())
}

pub fn decode(frame: &[u8]) -> Option<BedrockProtocol> {
    let mut cursor = Cursor::new(frame);
    let (packet, _) = BedrockProtocol::deserialize(&mut cursor).ok()?;
    Some(packet)
}

pub fn packet_id(frame: &[u8]) -> Option<u16> {
    PacketHeader::deserialize(&mut Cursor::new(frame)).ok().map(|h| h.packet_id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Issue {
    Failed(String),
    Leftover(usize),
}

impl Issue {
    pub fn describe(&self) -> String {
        match self {
            Issue::Failed(error) => format!("decode failed: {error}"),
            Issue::Leftover(bytes) => format!("{bytes} unread bytes after decoding"),
        }
    }
}

pub struct Decoded {
    pub packet: Box<dyn PacketDyn>,
    pub name: &'static str,
    pub issue: Option<Issue>,
    pub disconnect: Option<String>,
}

fn disconnect_summary(packet: &BedrockProtocol) -> Option<String> {
    match packet {
        BedrockProtocol::DisconnectPacket(p) => Some(format!("reason {:?}, message {:?}", p.reason, p.message)),
        _ => None,
    }
}

fn unknown(frame: &[u8]) -> (Box<dyn PacketDyn>, &'static str) {
    let mut cursor = Cursor::new(frame);
    let id = PacketHeader::deserialize(&mut cursor).map(|h| h.packet_id).unwrap_or(u16::MAX);
    let body = &frame[(cursor.position() as usize).min(frame.len())..];
    (Box::new(UnknownPacket { id, buf: body.into() }), "UnknownPacket")
}

pub fn decode_checked(frame: &[u8]) -> Decoded {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut cursor = Cursor::new(frame);
        let result = BedrockProtocol::deserialize(&mut cursor);
        (result, cursor.position() as usize)
    }));

    match outcome {
        Ok((Ok((packet, _)), read)) => {
            let leftover = frame.len().saturating_sub(read);
            let disconnect = disconnect_summary(&packet);
            let dynamic: Box<dyn PacketDyn> = packet.into();
            let name = dynamic.meta().name;
            Decoded {
                packet: dynamic,
                name,
                issue: (leftover > 0).then_some(Issue::Leftover(leftover)),
                disconnect,
            }
        }
        Ok((Err(error), _)) => {
            let name = match &error {
                PacketCodecError::InvalidPacket { packet_name, .. } => *packet_name,
                PacketCodecError::InvalidHeader(_) => "UnknownPacket",
            };
            let (packet, _) = unknown(frame);
            Decoded {
                packet,
                name,
                issue: Some(Issue::Failed(error.to_string())),
                disconnect: None,
            }
        }
        Err(_) => {
            let (packet, name) = unknown(frame);
            Decoded {
                packet,
                name,
                issue: Some(Issue::Failed("decoder panicked".into())),
                disconnect: None,
            }
        }
    }
}

pub fn trace_fields(frame: &[u8]) -> Vec<FieldSpan> {
    let header_len = {
        let mut cursor = Cursor::new(frame);
        PacketHeader::deserialize(&mut cursor).map_or(0, |_| cursor.position() as usize)
    };

    let (_, fields) = trace(frame, BedrockProtocol::deserialize);

    let mut spans = vec![FieldSpan {
        name: "header",
        index: None,
        depth: 0,
        start: 0,
        end: header_len,
    }];
    spans.extend(fields);
    spans
}

pub fn encode(packet: &BedrockProtocol) -> Frame {
    let header = PacketHeader {
        packet_id: packet.id(),
        sender_sub_client_id: 0,
        target_sub_client_id: 0,
    };

    let mut buf = Vec::with_capacity(packet.size_hint(&header));
    packet.serialize(&header, &mut buf).expect("packet serialization into a Vec cannot fail");
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use bedrock::protocol::v662::packets::RequestNetworkSettingsPacket;

    #[test]
    fn trace_fields_maps_header_and_fields() {
        let packet = BedrockProtocol::RequestNetworkSettingsPacket(Box::new(RequestNetworkSettingsPacket { client_network_version: 2225 }));
        let frame = encode(&packet);

        let spans: Vec<_> = trace_fields(&frame).iter().map(|s| (s.name, s.start, s.end)).collect();

        assert_eq!(spans, vec![("header", 0, 2), ("client_network_version", 2, 6)]);
    }

    #[test]
    fn trailing_bytes_are_flagged() {
        let packet = BedrockProtocol::RequestNetworkSettingsPacket(Box::new(RequestNetworkSettingsPacket { client_network_version: 2225 }));
        let mut frame = encode(&packet);
        frame.extend([1, 2, 3]);

        let decoded = decode_checked(&frame);

        assert_eq!(decoded.name, "RequestNetworkSettingsPacket");
        assert_eq!(decoded.issue, Some(Issue::Leftover(3)));
    }

    #[test]
    fn truncated_packet_is_reported_with_its_name() {
        let packet = BedrockProtocol::RequestNetworkSettingsPacket(Box::new(RequestNetworkSettingsPacket { client_network_version: 2225 }));
        let mut frame = encode(&packet);
        frame.truncate(frame.len() - 2);

        let decoded = decode_checked(&frame);

        assert_eq!(decoded.name, "RequestNetworkSettingsPacket");
        assert!(matches!(decoded.issue, Some(Issue::Failed(_))));
        assert_eq!(decoded.packet.id(), 193);
    }

    #[test]
    fn garbage_frame_never_panics() {
        let decoded = decode_checked(&[]);
        assert!(decoded.issue.is_some());
    }
}
