//! Finding Ferrys on the network, and being found: multicast DNS (Bonjour), as printers are. What
//! it says is seen by everyone on the network and can be made up by anyone on it, so it only says
//! where to try: who answers there is checked by its certificate (`tls`).

use super::wire;
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

const KIND: &str = "_ferry-files._tcp.local.";
/// The most computers listed, however many are announced.
const MOST: usize = 200;

/// A computer that announced itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// The start of its certificate's fingerprint (`super::short`).
    pub id: String,
    /// The name it gives itself.
    pub name: String,
    pub at: Vec<SocketAddr>,
}

/// Looking and announcing, until dropped.
pub struct Finder {
    mdns: ServiceDaemon,
    /// By the name each is announced under.
    found: Arc<Mutex<BTreeMap<String, Found>>>,
    announced: Mutex<Option<String>>,
}

fn said(e: mdns_sd::Error) -> String {
    format!("Can't look for computers on the network: {e}")
}

impl Finder {
    pub fn new(me: String, changed: impl Fn() + Send + 'static) -> Result<Self, String> {
        let mdns = ServiceDaemon::new().map_err(said)?;
        // The port answers on IPv4 alone (`super::listen`).
        mdns.disable_interface(IfKind::IPv6).map_err(said)?;
        let events = mdns.browse(KIND).map_err(said)?;
        let found = Arc::new(Mutex::new(BTreeMap::new()));
        let to = found.clone();
        std::thread::Builder::new()
            .name("nearby-find".into())
            .spawn(move || {
                while let Ok(e) = events.recv() {
                    let mut all = to.lock().unwrap_or_else(|e| e.into_inner());
                    match e {
                        ServiceEvent::ServiceResolved(s) => {
                            let Some(id) = s.get_property_val_str("id").filter(|i| is_id(i)) else {
                                continue;
                            };
                            if id == me || (all.len() >= MOST && !all.contains_key(&s.fullname)) {
                                continue;
                            }
                            let mut at: Vec<SocketAddr> = s
                                .get_addresses_v4()
                                .into_iter()
                                .map(|a| SocketAddr::new(IpAddr::V4(a), s.port))
                                .collect();
                            at.sort();
                            at.truncate(8);
                            let f = Found {
                                id: id.to_string(),
                                name: wire::computer(s.get_property_val_str("name").unwrap_or("")),
                                at,
                            };
                            all.insert(s.fullname.clone(), f);
                        }
                        ServiceEvent::ServiceRemoved(_, name) => {
                            if all.remove(&name).is_none() {
                                continue;
                            }
                        }
                        ServiceEvent::SearchStopped(_) => return,
                        _ => continue,
                    }
                    drop(all);
                    changed();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Finder {
            mdns,
            found,
            announced: Mutex::new(None),
        })
    }

    /// The computers there now, one row each. More than one can announce the same id (that's how
    /// someone would try to pass for another): all their addresses are tried.
    pub fn found(&self) -> Vec<Found> {
        let all = self.found.lock().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<Found> = Vec::new();
        for f in all.values() {
            match out.iter_mut().find(|o| o.id == f.id) {
                Some(o) => o.at.extend(
                    f.at.iter()
                        .filter(|a| !o.at.contains(a))
                        .copied()
                        .collect::<Vec<_>>(),
                ),
                None => out.push(f.clone()),
            }
        }
        out
    }

    /// Announces this computer on `port`; None: no longer.
    pub fn announce(&self, id: &str, name: &str, port: Option<u16>) -> Result<(), String> {
        let mut now = self.announced.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(port) = port {
            let txt = [("v", "1"), ("id", id), ("name", name)];
            let host = format!("ferry-{id}.local.");
            let info = ServiceInfo::new(KIND, id, &host, "", port, &txt[..])
                .map_err(said)?
                .enable_addr_auto();
            *now = Some(info.get_fullname().to_string());
            return self.mdns.register(info).map_err(said);
        }
        if let Some(name) = now.take() {
            let _ = self.mdns.unregister(&name);
        }
        Ok(())
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        let _ = self.announce("", "", None);
        let _ = self.mdns.shutdown();
    }
}

fn is_id(s: &str) -> bool {
    s.len() == super::SHORT && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
