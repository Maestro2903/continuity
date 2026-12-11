use anyhow::Result;
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, warn};

pub const SERVICE_TYPE: &str = "_continuity._tcp.local.";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub fullname: String,
    pub device_id: String,
    pub name: String,
    pub ip: String,
    pub port: u16,
    pub quic_port: Option<u16>,
    pub fp_prefix: String,
}

#[derive(Clone)]
pub struct MdnsBrowser {
    daemon: ServiceDaemon,
    peers: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
}

impl MdnsBrowser {
    pub fn start(peers: Arc<RwLock<HashMap<String, DiscoveredPeer>>>) -> Result<Self> {
        let daemon = ServiceDaemon::new()?;
        let browser = Self {
            daemon,
            peers: peers.clone(),
        };
        browser.spawn_browse()?;
        Ok(browser)
    }

    pub async fn refresh(&self) -> Result<()> {
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        self.peers.write().await.clear();
        self.spawn_browse()
    }

    fn spawn_browse(&self) -> Result<()> {
        let receiver = self.daemon.browse(SERVICE_TYPE)?;
        let peers = self.peers.clone();

        tokio::task::spawn_blocking(move || {
            while let Ok(event) = receiver.recv() {
                match event {
                    ServiceEvent::ServiceResolved(info) => {
                        let ip = info
                            .get_addresses_v4()
                            .into_iter()
                            .next()
                            .map(|a| a.to_string());
                        let Some(ip) = ip else {
                            continue;
                        };
                        let props = info.get_properties();
                        let device_id = props
                            .get_property_val_str("id")
                            .unwrap_or_else(|| info.get_fullname())
                            .to_string();
                        let name = props
                            .get_property_val_str("name")
                            .unwrap_or("Android Device")
                            .to_string();
                        let fp_prefix = props
                            .get_property_val_str("fp")
                            .unwrap_or("")
                            .to_string();
                        let quic_port = props
                            .get_property_val_str("qport")
                            .and_then(|s| s.parse::<u16>().ok())
                            .filter(|&p| p > 0);

                        let peer = DiscoveredPeer {
                            fullname: info.get_fullname().to_string(),
                            device_id: device_id.clone(),
                            name,
                            ip,
                            port: info.get_port(),
                            quic_port,
                            fp_prefix,
                        };
                        debug!("mDNS resolved: {:?}", peer);
                        let mut guard = peers.blocking_write();
                        guard.insert(device_id, peer);
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        let mut guard = peers.blocking_write();
                        guard.retain(|_, v| v.fullname != fullname);
                    }
                    ServiceEvent::SearchStopped(_) => break,
                    _ => {}
                }
            }
            warn!("mDNS browse receiver exited");
        });

        Ok(())
    }
}
