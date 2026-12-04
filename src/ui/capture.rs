use crate::network::codec::{Decoded, Issue};
use crate::network::source::Source;
use crate::ui::filter::{Filter, PacketInfo, Rule};
use crate::ui::inspector::{Inspection, InspectorTab};
use crate::ui::theme;
use bedrock::network::motd::BedrockMOTD;
use bedrock::protocol::codec::PacketDyn;
use chrono::{DateTime, Local};
use egui::{Align, Label, Layout, Panel, RichText, ScrollArea, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use std::net::SocketAddr;

pub struct PacketEntry {
    pub timestamp: DateTime<Local>,
    pub source: Source,
    pub addr: SocketAddr,
    pub frame: Vec<u8>,
    pub packet: Box<dyn PacketDyn>,
    pub name: &'static str,
    pub issue: Option<Issue>,
    pub disconnect: Option<String>,
}

impl PacketEntry {
    pub fn name(&self) -> &'static str {
        self.name
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Severity {
    Info,
    Error,
}

pub struct LogEntry {
    pub at: DateTime<Local>,
    pub severity: Severity,
    pub text: String,
}

pub fn dir_label(source: Source) -> &'static str {
    match source {
        Source::Client => "C2S",
        Source::Server => "S2C",
    }
}

#[derive(Copy, Clone, PartialEq)]
pub enum View {
    Packets,
    Log,
}

pub struct Capture {
    pub entries: Vec<PacketEntry>,
    pub filter: Filter,
    pub paused: bool,
    pub follow: bool,
    pub motd: String,
    pub events: Vec<LogEntry>,
    pub issues: usize,
    pub sign_in: Option<(String, String)>,
    pub inspection: Option<Inspection>,
    pub view: View,
    pub inspector_tab: InspectorTab,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            filter: Filter::default(),
            paused: false,
            follow: true,
            motd: String::new(),
            events: Vec::new(),
            issues: 0,
            sign_in: None,
            inspection: None,
            view: View::Packets,
            inspector_tab: InspectorTab::default(),
        }
    }
}

impl Capture {
    pub fn push(&mut self, decoded: Decoded, frame: Vec<u8>, source: Source, addr: SocketAddr, at: DateTime<Local>) {
        if let Some(issue) = &decoded.issue {
            self.issues += 1;
            self.log_at(
                at,
                Severity::Error,
                format!("{} {} (id {}, {} bytes): {}", dir_label(source), decoded.name, decoded.packet.id(), frame.len(), issue.describe()),
            );
        }
        if let Some(summary) = &decoded.disconnect {
            self.log_at(at, Severity::Error, format!("{} DISCONNECT PACKET: {summary}", dir_label(source)));
        }
        if self.paused {
            return;
        }

        self.entries.push(PacketEntry {
            timestamp: at,
            source,
            addr,
            frame,
            packet: decoded.packet,
            name: decoded.name,
            issue: decoded.issue,
            disconnect: decoded.disconnect,
        });
    }

    pub fn set_motd(&mut self, raw: &[u8]) {
        self.motd = match BedrockMOTD::parse(raw) {
            Ok(motd) => format!("{}  ·  {} (protocol {})  ·  {}/{} players", motd.name, motd.version, motd.protocol, motd.player_count, motd.player_max),
            Err(_) => String::from_utf8_lossy(raw).into_owned(),
        };
    }

    pub fn log(&mut self, msg: String) {
        self.log_at(Local::now(), Severity::Info, msg);
    }

    pub fn log_error(&mut self, msg: String) {
        self.log_at(Local::now(), Severity::Error, msg);
    }

    pub fn log_at(&mut self, at: DateTime<Local>, severity: Severity, text: String) {
        self.events.push(LogEntry { at, severity, text });
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.events.clear();
        self.issues = 0;
        self.inspection = None;
    }

    fn select(&mut self, index: usize) {
        self.follow = false;
        self.inspection = Some(Inspection::new(index, &self.entries[index]));
    }

    fn visible(&mut self) -> Vec<usize> {
        let filter = &mut self.filter;
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                let info = PacketInfo {
                    name: e.name(),
                    id: e.packet.id(),
                    source: e.source,
                    addr: e.addr,
                    size: e.frame.len(),
                };
                filter.matches(&info)
            })
            .map(|(i, _)| i)
            .collect()
    }
}

enum RowAction {
    Select(usize),
    Rule(&'static str, Rule),
    OnlyClient(SocketAddr),
    HideClient(SocketAddr),
    ResetFilter,
}

pub fn main_view(ui: &mut Ui, capture: &mut Capture) {
    let visible = capture.visible();
    let packets_label = if visible.len() == capture.entries.len() {
        format!("Packets  {}", capture.entries.len())
    } else {
        format!("Packets  {} / {}", visible.len(), capture.entries.len())
    };
    let tabs = [(View::Packets, packets_label), (View::Log, format!("Log  {}", capture.events.len()))];
    if let Some((url, code)) = &capture.sign_in {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Microsoft sign-in: open {url} and enter code")).strong().color(theme::DANGER));
            ui.label(RichText::new(code).monospace().heading().strong());
            if ui.small_button("Copy code").clicked() {
                ui.ctx().copy_text(code.clone());
            }
            if ui.small_button("Open page").clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        });
        ui.add_space(6.);
    }
    theme::tabs(ui, &mut capture.view, &tabs);
    ui.add_space(6.);

    match capture.view {
        View::Packets => packet_table(ui, capture, visible),
        View::Log => log_view(ui, capture),
    }
}

fn packet_table(ui: &mut Ui, capture: &mut Capture, visible: Vec<usize>) {
    let selected = capture.inspection.as_ref().map(|i| i.index);
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 8.;
    let mut action = None;

    if visible.is_empty() {
        ui.add_space(40.);
        ui.vertical_centered(|ui| {
            let hint = if capture.entries.is_empty() {
                "No packets yet. Start the proxy and connect a client."
            } else {
                "No packets match the filter."
            };
            ui.label(RichText::new(hint).color(theme::TEXT_DIM));
        });
        return;
    }

    TableBuilder::new(ui)
        .striped(true)
        .sense(Sense::click())
        .stick_to_bottom(capture.follow)
        .auto_shrink(false)
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(56.))
        .column(Column::exact(92.))
        .column(Column::exact(56.))
        .column(Column::initial(280.).at_least(120.).resizable(true).clip(true))
        .column(Column::exact(72.))
        .column(Column::remainder().clip(true))
        .header(22., |mut header| {
            for title in ["#", "Time", "Dir", "Packet", "Size", "Client"] {
                header.col(|ui| {
                    ui.label(RichText::new(title).small().strong().color(theme::TEXT_DIM));
                });
            }
        })
        .body(|body| {
            body.rows(row_height, visible.len(), |mut row| {
                let index = visible[row.index()];
                let entry = &capture.entries[index];
                row.set_selected(selected == Some(index));

                let (dir, color) = theme::direction(entry.source);

                row.col(|ui| {
                    ui.label(RichText::new((index + 1).to_string()).monospace().color(theme::TEXT_DIM));
                });
                row.col(|ui| {
                    ui.label(RichText::new(entry.timestamp.format("%H:%M:%S%.3f").to_string()).monospace().color(theme::TEXT_DIM));
                });
                row.col(|ui| {
                    theme::badge(ui, &dir, color);
                });
                row.col(|ui| {
                    let unknown = entry.name() == "UnknownPacket";
                    let name = match (&entry.issue, entry.disconnect.is_some()) {
                        (Some(Issue::Failed(_)), _) if unknown => {
                            format!("DECODE FAILED: Unknown ({})", entry.packet.id())
                        }
                        (Some(Issue::Failed(_)), _) => {
                            format!("DECODE FAILED: {} ({})", entry.name(), entry.packet.id())
                        }
                        (Some(Issue::Leftover(bytes)), _) => {
                            format!("{} (+{bytes} unread)", entry.name())
                        }
                        (None, true) => format!("DISCONNECT: {}", entry.name()),
                        (None, false) if unknown => format!("Unknown ({})", entry.packet.id()),
                        (None, false) => entry.name().to_string(),
                    };
                    let flagged = entry.issue.is_some() || entry.disconnect.is_some() || unknown;
                    ui.add(Label::new(RichText::new(name).color(if flagged { theme::DANGER } else { theme::TEXT })).selectable(false).truncate());
                });
                row.col(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(format_size(entry.frame.len())).monospace().color(theme::TEXT_DIM));
                    });
                });
                row.col(|ui| {
                    ui.label(RichText::new(entry.addr.to_string()).monospace().color(theme::TEXT_DIM));
                });

                let response = row.response();
                if response.clicked() {
                    action = Some(RowAction::Select(index));
                }
                response.context_menu(|ui| {
                    let name = entry.name();
                    let mut item = |ui: &mut Ui, text: String, value: RowAction| {
                        if ui.button(text).clicked() {
                            action = Some(value);
                        }
                    };
                    item(ui, format!("Hide {name}"), RowAction::Rule(name, Rule::Hide));
                    item(ui, format!("Only show {name}"), RowAction::Rule(name, Rule::Only));
                    ui.separator();
                    item(ui, format!("Only show {}", entry.addr), RowAction::OnlyClient(entry.addr));
                    item(ui, format!("Hide {}", entry.addr), RowAction::HideClient(entry.addr));
                    ui.separator();
                    item(ui, "Reset filters".into(), RowAction::ResetFilter);
                });
            });
        });

    match action {
        Some(RowAction::Select(index)) => capture.select(index),
        Some(RowAction::Rule(name, rule)) => capture.filter.set_rule(name, rule),
        Some(RowAction::OnlyClient(addr)) => capture.filter.set_client_rule(addr, Rule::Only),
        Some(RowAction::HideClient(addr)) => capture.filter.set_client_rule(addr, Rule::Hide),
        Some(RowAction::ResetFilter) => capture.filter.reset(),
        None => {}
    }
}

fn log_view(ui: &mut Ui, capture: &Capture) {
    ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
        if capture.events.is_empty() {
            ui.label(RichText::new("Connections, disconnects and errors show up here.").color(theme::TEXT_DIM));
        }
        for event in &capture.events {
            let color = if event.severity == Severity::Error { theme::DANGER } else { theme::TEXT };
            ui.label(RichText::new(format!("{}  {}", event.at.format("%H:%M:%S%.3f"), event.text)).monospace().color(color));
        }
    });
}

pub fn status_bar(ui: &mut Ui, capture: &Capture, running: bool) {
    Panel::bottom("status")
        .frame(theme::panel_frame(theme::SURFACE).inner_margin(egui::Margin::symmetric(10, 4)))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (dot, text) = match (running, capture.motd.is_empty()) {
                    (false, _) => (theme::TEXT_DIM, "Stopped".to_string()),
                    (true, true) => (theme::DANGER, "Target not responding".to_string()),
                    (true, false) => (theme::CLIENT, capture.motd.clone()),
                };
                ui.label(RichText::new(egui_phosphor::fill::CIRCLE).small().color(dot));
                ui.label(RichText::new(text).small().color(theme::TEXT_DIM));

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if capture.paused {
                        ui.label(RichText::new("PAUSED").small().strong().color(theme::DANGER));
                    }
                    ui.label(RichText::new(format!("{} packets", capture.entries.len())).small().color(theme::TEXT_DIM));
                    if capture.issues > 0 {
                        ui.label(RichText::new(format!("{} decode issues", capture.issues)).small().strong().color(theme::DANGER));
                    }
                });
            });
        });
}

fn format_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f32 / 1024.),
        _ => format!("{:.1} MB", bytes as f32 / 1_048_576.),
    }
}
