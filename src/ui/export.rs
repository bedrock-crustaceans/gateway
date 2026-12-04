use crate::network::codec::Issue;
use crate::ui::capture::{Capture, Severity, dir_label};
use serde_json::{Value, json};
use std::fmt::Write;
use std::path::PathBuf;

const EXPORT_DIR: &str = "captures";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        _ = write!(out, "{b:02x}");
        out
    })
}

fn issue_json(issue: &Option<Issue>) -> Value {
    match issue {
        None => Value::Null,
        Some(Issue::Failed(error)) => json!({ "kind": "decode_failed", "error": error }),
        Some(Issue::Leftover(bytes)) => json!({ "kind": "unread_bytes", "unread": bytes }),
    }
}

pub fn to_json(capture: &Capture) -> Value {
    let start = capture.entries.first().map(|e| e.timestamp);
    let packets: Vec<Value> = capture
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            json!({
                "index": i + 1,
                "time": e.timestamp.to_rfc3339(),
                "offset_ms": start.map_or(0, |s| (e.timestamp - s).num_milliseconds()),
                "direction": dir_label(e.source),
                "client": e.addr.to_string(),
                "id": e.packet.id(),
                "name": e.name,
                "size": e.frame.len(),
                "issue": issue_json(&e.issue),
                "disconnect": e.disconnect,
                "decoded": format!("{:#?}", e.packet),
                "hex": hex(&e.frame),
            })
        })
        .collect();
    let events: Vec<Value> = capture
        .events
        .iter()
        .map(|e| json!({ "time": e.at.to_rfc3339(), "error": e.severity == Severity::Error, "text": e.text }))
        .collect();

    json!({ "motd": capture.motd, "decode_issues": capture.issues, "events": events, "packets": packets })
}

pub fn save(capture: &Capture) -> Result<PathBuf, String> {
    std::fs::create_dir_all(EXPORT_DIR).map_err(|e| format!("Failed to create {EXPORT_DIR}: {e}"))?;
    let path = PathBuf::from(EXPORT_DIR).join(format!("gateway-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    let text = serde_json::to_string_pretty(&to_json(capture)).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
    Ok(std::fs::canonicalize(&path).unwrap_or(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::codec::decode_checked;
    use crate::network::source::Source;
    use chrono::Local;

    #[test]
    fn export_keeps_failed_packets_with_raw_bytes_and_error() {
        let mut capture = Capture::default();
        let frame = vec![0x05, 0xff, 0xff, 0xff];
        let decoded = decode_checked(&frame);
        capture.push(decoded, frame, Source::Server, "127.0.0.1:1".parse().unwrap(), Local::now());

        let json = to_json(&capture);
        let packet = &json["packets"][0];

        assert_eq!(packet["hex"], "05ffffff");
        assert_eq!(packet["direction"], "S2C");
        assert!(packet["issue"]["kind"].is_string());
        assert_eq!(json["decode_issues"], 1);
    }
}
