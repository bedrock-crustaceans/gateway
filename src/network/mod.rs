use crate::BedrockProtocol;
use crate::network::codec::decode_checked;
use crate::network::command::NetworkCommand;
use crate::network::event::{Captured, NetworkEvent};
use crate::network::microsoft::Microsoft;
use bedrock::network::nethernet::IdentityStore;
use bedrock::network::tokio::Listener;
use bedrock::network::tokio::transport::NetherNetConnection;
use bedrock::protocol::ProtoVersion;
use raknet_tokio::prelude::RakClient;
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;
use tokio::time::interval;

const NETHERNET_IDENTITY_PATH: &str = "nethernet.pem";

pub mod codec;
pub mod command;
pub mod event;
pub mod login;
pub mod microsoft;
pub mod proxy;
pub mod source;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transport {
    #[default]
    RakNet,
    NetherNet,
}

impl Transport {
    pub const ALL: [Transport; 2] = [Transport::RakNet, Transport::NetherNet];

    pub fn label(self) -> &'static str {
        match self {
            Transport::RakNet => "RakNet",
            Transport::NetherNet => "NetherNet (HTTP)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthMode {
    #[default]
    Offline,
    Online,
}

impl AuthMode {
    pub const ALL: [AuthMode; 2] = [AuthMode::Offline, AuthMode::Online];

    pub fn label(self) -> &'static str {
        match self {
            AuthMode::Offline => "Offline login",
            AuthMode::Online => "Xbox Live login",
        }
    }
}

pub struct Network {
    pub transport: Transport,
    pub auth: AuthMode,
    pub rx_addr: SocketAddr,
    pub tx_addr: SocketAddr,

    pub cm_tx: UnboundedSender<NetworkCommand>,
    pub ev_rx: UnboundedReceiver<NetworkEvent>,
}

impl Network {
    pub fn new(transport: Transport, auth: AuthMode, rx_addr: SocketAddr, tx_addr: SocketAddr) -> Self {
        let (cm_tx, cm_rx) = unbounded_channel();
        let (ev_tx, ev_rx) = unbounded_channel();

        tokio::spawn(async move {
            if let Err(err) = run(transport, auth, rx_addr, tx_addr, cm_rx, ev_tx.clone()).await {
                _ = ev_tx.send(NetworkEvent::Error(err));
            }
        });

        Network {
            transport,
            auth,
            rx_addr,
            tx_addr,

            cm_tx,
            ev_rx,
        }
    }

    pub fn close(&self) {
        _ = self.cm_tx.send(NetworkCommand::Stop);
    }
}

async fn run(transport: Transport, auth: AuthMode, rx_addr: SocketAddr, tx_addr: SocketAddr, mut cm_rx: UnboundedReceiver<NetworkCommand>, ev_tx: UnboundedSender<NetworkEvent>) -> Result<(), String> {
    let online = match auth {
        AuthMode::Offline => None,
        AuthMode::Online => {
            let microsoft = Microsoft::default();
            let prompt_tx = ev_tx.clone();
            let sign_in = microsoft.sign_in(|code| {
                eprintln!("Sign in at {} with code {}", code.verification_uri, code.user_code);
                _ = prompt_tx.send(NetworkEvent::SignIn {
                    url: code.verification_uri.clone(),
                    code: code.user_code.clone(),
                });
            });
            tokio::select! {
                result = sign_in => result?,
                _ = wait_for_stop(&mut cm_rx) => return Ok(()),
            }
            _ = ev_tx.send(NetworkEvent::SignedIn);
            Some(microsoft)
        }
    };

    let builder = Listener::builder()
        .name("Gateway")
        .sub_name("https://bedrock-crustaceans.org/gateway")
        .max_players(1000)
        .protocol::<BedrockProtocol>();
    let builder = match transport {
        Transport::RakNet => builder.raknet(rx_addr),
        Transport::NetherNet => {
            let store = IdentityStore::load_or_generate(NETHERNET_IDENTITY_PATH).map_err(|e| format!("Failed to prepare NetherNet identity: {e}"))?;
            builder.nethernet_http(rx_addr, store.identity().map_err(|e| format!("Invalid NetherNet identity: {e}"))?)
        }
    };
    let mut server = builder.bind().await.map_err(|e| format!("Failed to bind {rx_addr}: {e}"))?;

    let capture = spawn_decoder(ev_tx.clone());
    let mut tasks = JoinSet::new();

    let ping_tx = ev_tx.clone();
    match transport {
        Transport::RakNet => {
            let mut pinger = RakClient::new(|conf| conf.protocol = BedrockProtocol::RAKNET_VERSION);
            pinger.start().await.map_err(|e| format!("Failed to start client: {e:?}"))?;

            tasks.spawn(async move {
                let mut tick = interval(Duration::from_secs(3));
                loop {
                    tick.tick().await;
                    if let Ok((msg, _)) = pinger.ping(tx_addr).await {
                        _ = ping_tx.send(NetworkEvent::Pong(msg));
                    }
                }
            });
        }
        Transport::NetherNet => {
            tasks.spawn(async move {
                let mut tick = interval(Duration::from_secs(3));
                loop {
                    tick.tick().await;
                    if let Ok(motd) = NetherNetConnection::query_http(tx_addr).await {
                        _ = ping_tx.send(NetworkEvent::Pong(Box::<[u8]>::from(&motd)));
                    }
                }
            });
        }
    }

    loop {
        tokio::select! {
            cmd = cm_rx.recv() => match cmd {
                Some(NetworkCommand::Stop) | None => break,
            },
            connection = server.accept::<BedrockProtocol>() => match connection {
                Ok(connection) => {
                    tasks.spawn(proxy::run(transport, connection, tx_addr, online.clone(), capture.clone()));
                }
                Err(err) => {
                    _ = ev_tx.send(NetworkEvent::Error(format!("Listener closed: {err:?}")));
                    break;
                }
            },
        }
    }

    tasks.shutdown().await;
    _ = server.shutdown().await;

    Ok(())
}

async fn wait_for_stop(cm_rx: &mut UnboundedReceiver<NetworkCommand>) {
    cm_rx.recv().await;
}

fn spawn_decoder(ev_tx: UnboundedSender<NetworkEvent>) -> UnboundedSender<Captured> {
    let (tx, mut rx) = unbounded_channel::<Captured>();

    std::thread::spawn(move || {
        while let Some(captured) = rx.blocking_recv() {
            let event = match captured {
                Captured::Packet { frame, source, addr, at } => NetworkEvent::Packet {
                    decoded: decode_checked(&frame),
                    at,
                    frame,
                    source,
                    addr,
                },
                Captured::Event(event) => event,
            };
            if ev_tx.send(event).is_err() {
                break;
            }
        }
    });

    tx
}
