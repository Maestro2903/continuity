use crate::certs::Identity;
use crate::mdns::{DiscoveredPeer, MdnsBrowser};
use crate::proto;
use crate::quic_client::QuicConnection;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, Mutex, RwLock};
use tracing::{debug, info, warn};

const PREFERRED_LINK_PORT: u16 = 42817;

struct PooledConn {
    host: String,
    port: u16,
    quic: QuicConnection,
}

/// Manages persistent QUIC connections with heartbeat and mDNS recovery.
pub struct PeerPool {
    identity: Identity,
    mdns: MdnsBrowser,
    discovered: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    control: Mutex<Option<PooledConn>>,
    event_tx: broadcast::Sender<proto::Envelope>,
}

impl PeerPool {
    pub fn new(
        identity: Identity,
        mdns: MdnsBrowser,
        discovered: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    ) -> Arc<Self> {
        let (event_tx, _) = broadcast::channel(64);
        let pool = Arc::new(Self {
            identity,
            mdns,
            discovered,
            control: Mutex::new(None),
            event_tx,
        });
        pool.clone().spawn_heartbeat();
        pool
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<proto::Envelope> {
        self.event_tx.subscribe()
    }

    fn spawn_heartbeat(self: Arc<Self>) {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(10));
            interval.tick().await;
            loop {
                interval.tick().await;
                let mut guard = self.control.lock().await;
                if let Some(entry) = guard.as_mut() {
                    let ping = proto::envelope::Payload::DeviceStatusRequest(
                        proto::DeviceStatusRequest {},
                    );
                    if !matches!(
                        tokio::time::timeout(Duration::from_secs(3), entry.quic.request(ping)).await,
                        Ok(Ok(_))
                    ) {
                        warn!(
                            "QUIC heartbeat failed for {}:{}; dropping pooled connection",
                            entry.host, entry.port
                        );
                        *guard = None;
                    }
                }
            }
        });
    }

    async fn discovered_quic_port(&self, host: &str) -> u16 {
        let guard = self.discovered.read().await;
        guard
            .values()
            .find(|p| p.ip == host)
            .and_then(|p| p.quic_port)
            .unwrap_or(PREFERRED_LINK_PORT)
    }

    async fn refresh_endpoint(&self, fallback_host: &str, fallback_port: u16) -> (String, u16) {
        let _ = self.mdns.refresh().await;
        for _ in 0..7 {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let guard = self.discovered.read().await;
            if let Some(peer) = guard.values().next() {
                return (
                    peer.ip.clone(),
                    peer.quic_port.unwrap_or(peer.port),
                );
            }
        }
        (fallback_host.to_string(), fallback_port)
    }

    async fn connect_quic(
        &self,
        host: &str,
        port: u16,
        cert_der: Vec<u8>,
    ) -> Result<(String, u16, QuicConnection)> {
        let qport = if port > 0 {
            port
        } else {
            self.discovered_quic_port(host).await
        };
        if let Ok(q) = tokio::time::timeout(
            Duration::from_millis(1500),
            QuicConnection::connect(
                host,
                qport,
                &self.identity,
                Some(cert_der.clone()),
                None,
                Some(self.event_tx.clone()),
            ),
        )
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("QUIC connect timeout")))
        {
            info!("Connected to {host}:{qport} via QUIC");
            return Ok((host.to_string(), qport, q));
        }

        let (nh, nqp) = self.refresh_endpoint(host, qport).await;
        debug!("Retrying QUIC connect via refreshed endpoint {nh}:{nqp}");
        let q = QuicConnection::connect(
            &nh,
            nqp,
            &self.identity,
            Some(cert_der),
            None,
            Some(self.event_tx.clone()),
        )
        .await?;
        info!("Connected to {nh}:{nqp} via QUIC");
        Ok((nh, nqp, q))
    }

    pub async fn active_quic(&self) -> Option<QuicConnection> {
        self.control.lock().await.as_ref().map(|e| e.quic.clone())
    }

    /// The pooled connection, but only if it is to the phone pinned with `cert_der`.
    pub async fn active_quic_for(&self, cert_der: &[u8]) -> Option<QuicConnection> {
        self.control
            .lock()
            .await
            .as_ref()
            .filter(|e| e.quic.server_cert_der == cert_der)
            .map(|e| e.quic.clone())
    }

    pub async fn request(
        &self,
        host: &str,
        port: u16,
        cert_der: Vec<u8>,
        payload: proto::envelope::Payload,
    ) -> Result<proto::Envelope> {
        let mut guard = self.control.lock().await;
        let needs_reconnect = match guard.as_ref() {
            Some(entry) => {
                entry.host != host
                    || (port > 0 && entry.port != port)
                    || entry.quic.server_cert_der != cert_der
            }
            None => true,
        };
        if needs_reconnect {
            let (ch, cp, quic) = self.connect_quic(host, port, cert_der.clone()).await?;
            *guard = Some(PooledConn {
                host: ch,
                port: cp,
                quic,
            });
        }

        if let Some(entry) = guard.as_ref() {
            if let Ok(resp) = entry.quic.request(payload.clone()).await {
                return Ok(resp);
            }
        }

        *guard = None;
        let (nh, np, quic) = self.connect_quic(host, port, cert_der).await?;
        let resp = quic.request(payload).await?;
        *guard = Some(PooledConn {
            host: nh,
            port: np,
            quic,
        });
        Ok(resp)
    }

    pub async fn send_input(
        &self,
        host: &str,
        port: u16,
        cert_der: Vec<u8>,
        payload: proto::envelope::Payload,
    ) -> Result<()> {
        if let Some(q) = self.active_quic_for(&cert_der).await {
            if q.send_input(payload.clone()).await.is_ok() {
                return Ok(());
            }
        }

        let mut guard = self.control.lock().await;
        let (nh, np, quic) = self.connect_quic(host, port, cert_der).await?;
        quic.send_input(payload).await?;
        *guard = Some(PooledConn {
            host: nh,
            port: np,
            quic,
        });
        Ok(())
    }

    pub async fn send_file(
        &self,
        host: &str,
        port: u16,
        cert_der: Vec<u8>,
        path: &std::path::Path,
    ) -> Result<crate::proto::FileTransferAck> {
        if let Some(q) = self.active_quic_for(&cert_der).await {
            if let Ok(ack) = crate::file_transfer::send_file_over_quic(&q.conn, path).await {
                return Ok(ack);
            }
        }
        let (nh, np, quic) = self.connect_quic(host, port, cert_der).await?;
        let ack = crate::file_transfer::send_file_over_quic(&quic.conn, path).await?;
        let mut guard = self.control.lock().await;
        *guard = Some(PooledConn {
            host: nh,
            port: np,
            quic,
        });
        Ok(ack)
    }

    pub async fn fs_request(&self, req: crate::proto::FsRequest) -> Result<crate::proto::FsResponse> {
        let q = self
            .active_quic()
            .await
            .ok_or_else(|| anyhow::anyhow!("No active Android QUIC connection"))?;
        q.fs_request(req).await
    }
}
