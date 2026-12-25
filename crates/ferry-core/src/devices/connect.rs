//! Devices: finding them on USB and the computer’s disks, connecting and disconnecting. The UIs
//! call these from a background thread: they ask adb, MTP and usbmuxd, which can take seconds.

use super::{adb, mtp};
use crate::state::{AppState, Conn};
use crate::*;

/// A device on USB that isn't connected yet.
#[derive(Serialize, Clone, Debug)]
pub struct Found {
    /// "adb:SERIAL", "mtp:BUS-DEV" or "iphone:UDID".
    pub usb: String,
    pub transport: &'static str,
    /// What `connect` takes as `which`: the adb serial, the MTP location or the iPhone's UDID.
    pub which: String,
    pub name: String,
    /// The USB serial number when known; an adb device and an MTP device with the same one are
    /// the same phone.
    pub serial: Option<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Devices {
    pub found: Vec<Found>,
    pub adb_found: bool,
    pub mtp_error: Option<String>,
    /// Why iPhones can't be looked for (Apple's device service is missing).
    pub iphone_error: Option<String>,
    /// A phone is on USB with adb but hasn't allowed this computer yet.
    pub adb_waiting: bool,
    /// Disks mounted on the computer (USB drives, SD cards, disk images), as (name, path).
    pub drives: Vec<(String, String)>,
    /// The cloud folders on the computer (OneDrive, Google Drive…), as (name, path).
    pub clouds: Vec<(String, String)>,
    /// The paths of those that can be ejected (not the disks inside the computer).
    pub ejectable: Vec<String>,
    /// Connected devices that went from USB (unplugged, or the Mac slept), now disconnected, as
    /// (id, name).
    pub gone: Vec<(String, String)>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Info {
    /// "pc", or the id ("d1", ...) that commands take as `src`.
    pub id: String,
    pub usb: Option<String>,
    pub serial: Option<String>,
    pub label: String,
    pub transport: &'static str,
    pub default_dir: String,
    pub quick_dirs: Vec<(String, String)>,
    pub backup_dir: String,
}

pub fn info_of(id: &str, c: Option<&Conn>, d: &Device) -> Info {
    Info {
        id: id.to_string(),
        usb: c.and_then(|c| c.usb.clone()),
        serial: c.and_then(|c| c.serial.clone()),
        label: d.label(),
        transport: d.kind(),
        default_dir: d.default_dir(),
        quick_dirs: d.quick_dirs(),
        backup_dir: crate::platform::app_path(&device::backup_dir()),
    }
}

/// Disks other than the one the system is on.
pub fn drives() -> Vec<(String, String)> {
    crate::platform::drives()
}

/// Whether a connected device is still there: an adb one while adb lists it (in any state, and
/// over Wi-Fi too), an MTP one while its serial number is on USB, an iPhone while usbmuxd lists
/// it. `None` when that can't be told (adb or usbmuxd didn't answer, the USB devices couldn't be
/// listed, or the device has no serial number).
fn still_there(
    c: &Conn,
    adb: &Option<Vec<String>>,
    usb: &Option<Vec<crate::devices::usb::UsbDev>>,
    iphones: &Option<Vec<String>>,
) -> Option<bool> {
    let place = c.usb.as_deref()?;
    if let Some(serial) = place.strip_prefix("adb:") {
        return adb.as_ref().map(|l| l.iter().any(|s| s == serial));
    }
    if let Some(udid) = place.strip_prefix("iphone:") {
        return iphones.as_ref().map(|l| l.iter().any(|s| s == udid));
    }
    // Windows' MTP devices aren't in `usb::try_list`, which then gives nothing.
    if place.starts_with("mtp:") && !cfg!(windows) {
        let serial = c.serial.as_deref()?;
        return usb.as_ref().map(|l| l.iter().any(|d| d.serial == serial));
    }
    None
}

/// What the last look at USB found: libmtp's devices (or why it couldn't look) and the USB
/// devices with their serial numbers.
type UsbSeen = (
    Result<Vec<mtp::Detected>, String>,
    Option<Vec<crate::devices::usb::UsbDev>>,
);

/// The last look at USB, kept for the looks while nothing is plugged in or taken out: libmtp
/// prints a line for each phone every time it looks.
static USB_SEEN: Mutex<Option<UsbSeen>> = Mutex::new(None);

/// The devices on USB: looked at again when `scan` (or never yet), else as last seen.
fn usb_seen(scan: bool) -> UsbSeen {
    let mut seen = USB_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    match &*seen {
        Some(s) if !scan => s.clone(),
        _ => {
            let now = (
                mtp::detect().map_err(|e| e.to_string()),
                crate::devices::usb::try_list(),
            );
            *seen = Some(now.clone());
            now
        }
    }
}

/// Disconnects the connected devices that have gone from USB: missing at two looks in a row,
/// since adb loses a phone for a moment now and then. Returns them as (id, name).
fn drop_gone(
    st: &AppState,
    usb: &Option<Vec<crate::devices::usb::UsbDev>>,
) -> Vec<(String, String)> {
    let adb = adb::listed();
    let any_iphone = st
        .devs()
        .values()
        .any(|c| c.usb.as_deref().is_some_and(|u| u.starts_with("iphone:")));
    let iphones = if any_iphone {
        crate::devices::iphone::listed()
    } else {
        None
    };
    // Named after the locks are let go of: a name may take asking the device.
    let looked: Vec<(String, Option<bool>, Arc<Device>)> = st
        .devs()
        .iter()
        .map(|(id, c)| {
            (
                id.clone(),
                still_there(c, &adb, usb, &iphones),
                c.dev.clone(),
            )
        })
        .collect();
    let gone: Vec<(String, Arc<Device>)> = {
        let mut missing = st.missing.lock().unwrap_or_else(|e| e.into_inner());
        let was = std::mem::take(&mut *missing);
        looked
            .into_iter()
            .filter(|(id, there, _)| {
                let lost = *there == Some(false);
                if lost && !was.contains(id) {
                    missing.insert(id.clone());
                }
                lost && was.contains(id)
            })
            .map(|(id, _, d)| (id, d))
            .collect()
    };
    let gone: Vec<(String, String)> = gone.into_iter().map(|(id, d)| (id, d.label())).collect();
    if !gone.is_empty() {
        st.close(&gone.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>());
    }
    gone
}

/// Devices on USB that aren't connected yet, and the computer's mounted disks. Connected devices
/// no longer on USB are disconnected (`gone`).
pub fn look(st: &AppState) -> Devices {
    look_with(st, true)
}

/// As `look`, but with the USB devices as last seen: for looking again while `usb::watch` says
/// nothing was plugged in or taken out. adb, iPhones and the disks are asked again all the same
/// (a phone allowing this computer, adb over Wi-Fi and a disk mounted aren't USB changes).
pub fn look_unplugged(st: &AppState) -> Devices {
    look_with(st, false)
}

fn look_with(st: &AppState, scan_usb: bool) -> Devices {
    // A connected phone can still show here the other way (same serial), so the app can offer to
    // switch; `connect` refuses to connect it twice.
    let taken: Vec<Option<String>> = st.devs().values().map(|c| c.usb.clone()).collect();
    {
        let (mtp_seen, usb) = usb_seen(scan_usb);
        let gone = drop_gone(st, &usb);
        let mut found: Vec<Found> = adb::ready_devices()
            .into_iter()
            .map(|(serial, name)| Found {
                usb: format!("adb:{serial}"),
                transport: "adb",
                which: serial.clone(),
                name,
                serial: Some(serial),
            })
            .collect();
        let mtp_error = match mtp_seen {
            Ok(v) => {
                found.extend(v.into_iter().map(|d| Found {
                    usb: format!("mtp:{}", d.location),
                    transport: "mtp",
                    serial: d.serial,
                    which: d.location,
                    name: d.name,
                }));
                None
            }
            Err(e) => Some(e),
        };
        let iphone_error = match crate::devices::iphone::detect() {
            Ok(v) => {
                found.extend(v.into_iter().map(|d| Found {
                    usb: format!("iphone:{}", d.udid),
                    transport: "iphone",
                    which: d.udid.clone(),
                    name: d.name,
                    serial: Some(d.udid),
                }));
                None
            }
            Err(e) => Some(e.to_string()),
        };
        found.retain(|f| !taken.contains(&Some(f.usb.clone())));
        let adb_waiting = !adb::unauthorized().is_empty();
        let drives = drives();
        let ejectable = drives
            .iter()
            .map(|(_, p)| p.clone())
            .filter(|p| crate::platform::ejectable(p))
            .collect();
        Devices {
            found,
            adb_found: adb::adb_path().is_some(),
            mtp_error,
            iphone_error,
            adb_waiting,
            drives,
            clouds: crate::platform::cloud_folders(),
            ejectable,
            gone,
        }
    }
}

/// Refuses a device that's already connected: the same place on USB (`usb`, "adb:SERIAL"), or
/// the same USB serial number another way.
pub fn check_new(
    st: &AppState,
    usb: &Option<String>,
    serial: &Option<String>,
) -> Result<(), String> {
    let same =
        |c: &Conn| (usb.is_some() && c.usb == *usb) || (serial.is_some() && c.serial == *serial);
    if st.devs().values().any(same) {
        return Err("That device is already connected.".into());
    }
    Ok(())
}

/// Adds a device just opened to the connected ones, with its own id ("d1", "d2", ...).
pub fn add(st: &AppState, dev: Device, usb: Option<String>, serial: Option<String>) -> Info {
    let id = format!("d{}", st.next_dev.fetch_add(1, Ordering::Relaxed));
    // Its serial number, else where it is ("sftp:me@host"): noted with its backups.
    let dev = dev.with_ident(serial.clone().or_else(|| usb.clone()));
    let conn = Conn {
        dev: Arc::new(dev),
        usb,
        serial,
    };
    let info = info_of(&id, Some(&conn), &conn.dev);
    st.devs().insert(id, conn);
    info
}

/// Where a device found by `look` is on USB, and its serial number, as `check_new` and `add` take
/// them (`which` is its adb serial, MTP location or iPhone UDID).
pub fn place(
    transport: &str,
    which: &Option<String>,
    serial: Option<String>,
) -> (Option<String>, Option<String>) {
    let usb = which.as_ref().map(|w| format!("{transport}:{w}"));
    let serial = serial.or_else(|| which.clone().filter(|_| transport == "adb"));
    (usb, serial)
}

/// Connects a device found by `look`, alongside any already connected. Slow: asks the device.
pub fn connect(
    st: &AppState,
    transport: &str,
    which: Option<String>,
    serial: Option<String>,
) -> Result<Info, String> {
    let (usb, serial) = place(transport, &which, serial);
    check_new(st, &usb, &serial)?;
    let dev = device::connect(transport, which, serial.as_deref()).map_err(msg)?;
    Ok(add(st, dev, usb, serial))
}

/// Which of the devices `look` found to connect on their own: one way per phone (adb, else
/// iPhone, else MTP; a phone on USB is often listed both by adb and MTP, with the same serial
/// number), none for a phone already connected (`connected`: their serial numbers), and none of
/// those `tried` (their `usb`) already.
pub fn to_connect<'a>(
    found: &'a [Found],
    connected: &[Option<String>],
    tried: &std::collections::HashSet<String>,
) -> Vec<&'a Found> {
    let rank = |f: &Found| match f.transport {
        "adb" => 0,
        "iphone" => 1,
        _ => 2,
    };
    let mut out: Vec<&Found> = vec![];
    for f in found {
        let same = |g: &Found| f.serial.is_some() && g.serial == f.serial;
        if f.serial.is_some() && connected.contains(&f.serial) {
            continue;
        }
        // Another way to the same phone ranks higher: that one, then.
        if found.iter().any(|g| same(g) && rank(g) < rank(f)) {
            continue;
        }
        // A way to it tried already (the user may have disconnected it): left alone.
        if found
            .iter()
            .any(|g| (same(g) || g.usb == f.usb) && tried.contains(&g.usb))
        {
            continue;
        }
        if !out.iter().any(|g| same(g)) {
            out.push(f);
        }
    }
    out
}

/// The connected devices, oldest first.
pub fn connections(st: &AppState) -> Vec<Info> {
    let devs = st.devs();
    let mut out: Vec<Info> = devs
        .iter()
        .map(|(id, c)| info_of(id, Some(c), &c.dev))
        .collect();
    out.sort_by_key(|i| i.id[1..].parse::<u32>().unwrap_or(0));
    out
}

/// A connected device, or with `src` "pc", the computer's own files.
pub fn info(st: &AppState, src: &str) -> Option<Info> {
    match src {
        "pc" => Some(info_of("pc", None, &st.pc)),
        id => st.devs().get(id).map(|c| info_of(id, Some(c), &c.dev)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_when_a_connected_device_is_gone() {
        use crate::devices::usb::UsbDev;
        let conn = |usb: &str, serial: Option<&str>| Conn {
            dev: Arc::new(Device::new(Box::new(crate::local::Local))),
            usb: Some(usb.into()),
            serial: serial.map(String::from),
        };
        let on_usb = |serial: &str| UsbDev {
            bus: 0,
            address: 1,
            vendor: 0x04e8,
            product: 0x6860,
            serial: serial.into(),
        };
        let adb = Some(vec![
            "R3CR406TEMA".to_string(),
            "192.168.1.5:5555".to_string(),
        ]);
        let usb = Some(vec![on_usb("R3CR406TEMA")]);
        let phones = Some(vec!["00008110-001A2B3C4D5E801E".to_string()]);
        let there = |c: &Conn| still_there(c, &adb, &usb, &phones);
        assert_eq!(
            there(&conn("adb:R3CR406TEMA", Some("R3CR406TEMA"))),
            Some(true)
        );
        assert_eq!(there(&conn("adb:192.168.1.5:5555", None)), Some(true));
        assert_eq!(there(&conn("adb:OTHER", Some("OTHER"))), Some(false));
        if !cfg!(windows) {
            assert_eq!(there(&conn("mtp:0-1", Some("R3CR406TEMA"))), Some(true));
            // Plugged in again elsewhere is still there: the serial is what counts.
            assert_eq!(there(&conn("mtp:0-9", Some("R3CR406TEMA"))), Some(true));
            assert_eq!(there(&conn("mtp:0-2", Some("OTHER"))), Some(false));
        }
        // Can't tell: no serial, or adb or the USB list not answering.
        assert_eq!(there(&conn("mtp:0-2", None)), None);
        assert_eq!(
            still_there(&conn("adb:R3CR406TEMA", None), &None, &usb, &phones),
            None
        );
        assert_eq!(
            still_there(&conn("mtp:0-1", Some("R3CR406TEMA")), &adb, &None, &phones),
            None
        );
        assert_eq!(
            there(&conn("iphone:00008110-001A2B3C4D5E801E", None)),
            Some(true)
        );
        assert_eq!(
            there(&conn("iphone:00008030-000000000000002E", None)),
            Some(false)
        );
        assert_eq!(
            still_there(
                &conn("iphone:00008110-001A2B3C4D5E801E", None),
                &adb,
                &usb,
                &None
            ),
            None
        );
    }

    #[test]
    fn one_way_per_phone_is_connected_on_its_own() {
        let f = |transport: &'static str, which: &str, serial: Option<&str>| Found {
            usb: format!("{transport}:{which}"),
            transport,
            which: which.into(),
            name: "Phone".into(),
            serial: serial.map(String::from),
        };
        let found = vec![
            f("mtp", "0-1", Some("A")),
            f("adb", "A", Some("A")),
            f("mtp", "0-2", Some("B")),
            f("mtp", "0-3", None),
            f("mtp", "0-4", Some("C")),
        ];
        let none = std::collections::HashSet::new();
        let usb = |v: Vec<&Found>| v.into_iter().map(|f| f.usb.clone()).collect::<Vec<_>>();
        // adb for A, MTP for B and the one with no serial; C is connected already.
        assert_eq!(
            usb(to_connect(&found, &[Some("C".into())], &none)),
            ["adb:A", "mtp:0-2", "mtp:0-3"]
        );
        // A tried already, one way or the other: not again.
        let tried = std::collections::HashSet::from(["mtp:0-1".to_string()]);
        assert_eq!(
            usb(to_connect(&found, &[], &tried)),
            ["mtp:0-2", "mtp:0-3", "mtp:0-4"]
        );
    }

    #[test]
    fn drives_are_disks_in_order() {
        let drives = super::drives();
        assert!(drives.windows(2).all(|w| w[0].1 <= w[1].1), "{drives:?}");
        for (name, path) in &drives {
            assert!(!name.starts_with('.'), "{name}");
            assert!(crate::platform::native(path).is_dir(), "{path}");
        }
        if cfg!(windows) {
            // Every drive, the system's too, which is never one to eject.
            let system = format!(
                "/{}",
                std::env::var("SystemDrive")
                    .unwrap_or_else(|_| "C:".into())
                    .to_uppercase()
            );
            assert!(drives.iter().any(|(_, p)| *p == system), "{drives:?}");
            assert!(!crate::platform::ejectable(&system));
        } else {
            // Not the disk the system is on.
            let root = std::fs::canonicalize("/").unwrap();
            for (_, path) in &drives {
                assert_ne!(
                    std::fs::canonicalize(crate::platform::native(path)).unwrap(),
                    root,
                    "{path}"
                );
            }
        }
    }
}
