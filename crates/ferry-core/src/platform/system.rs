//! What the computer is doing, for the rules (`scripts::rules`): how long since the last key
//! press or mouse move, whether it runs on battery, and which network it's on. Each is None where
//! the system doesn't say, which the rules take as not knowing.

#[cfg(not(windows))]
use super::command;

/// This computer's name on the network, to start with: "ann-laptop".
pub fn computer_name() -> String {
    #[cfg(unix)]
    let name = {
        let mut buf = [0u8; 256];
        // SAFETY: gethostname writes at most the length it's given into `buf`, whose last byte
        // it's not told of, so the name always ends in a zero.
        let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
        let end = buf.iter().position(|b| *b == 0).unwrap_or(0);
        match ok {
            true => String::from_utf8_lossy(&buf[..end]).into_owned(),
            false => String::new(),
        }
    };
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    match name.split('.').next().unwrap_or_default() {
        "" => super::COMPUTER.to_string(),
        n => n.to_string(),
    }
}

/// Seconds since the last key press or mouse move. macOS: IOKit's HIDIdleTime (through `ioreg`,
/// any user's, so a service sees it too); Windows: GetLastInputInfo, of this program's session
/// only (a service's has no keyboard: None there); Linux: `xprintidle`, where it's installed and
/// there's an X display.
pub fn idle_secs() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let out = command("ioreg")
            .args(["-c", "IOHIDSystem", "-d", "4"])
            .output()
            .ok()?;
        parse_hid_idle(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::GetTickCount;
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is a LASTINPUTINFO with its size set, as GetLastInputInfo needs.
        if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
            return None;
        }
        // Session 0 (a service) never sees input: its time stays at boot, which isn't idleness.
        if info.dwTime == 0 {
            return None;
        }
        // SAFETY: GetTickCount has no preconditions.
        let now = unsafe { GetTickCount() };
        // Both wrap every 49.7 days, together.
        Some(now.wrapping_sub(info.dwTime) as u64 / 1000)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = command("xprintidle").output().ok()?;
        if !out.status.success() {
            return None;
        }
        let ms: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(ms / 1000)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// `"HIDIdleTime" = 115031327708` (nanoseconds) in `ioreg`'s listing, as seconds.
pub fn parse_hid_idle(out: &str) -> Option<u64> {
    let line = out.lines().find(|l| l.contains("\"HIDIdleTime\""))?;
    let ns: u64 = line.rsplit('=').next()?.trim().parse().ok()?;
    Some(ns / 1_000_000_000)
}

/// Whether the computer runs on its battery: false when plugged in, or when it has none.
pub fn on_battery() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        let out = command("pmset").args(["-g", "ps"]).output().ok()?;
        parse_pmset(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut s = SYSTEM_POWER_STATUS::default();
        // SAFETY: `s` is a SYSTEM_POWER_STATUS for the call to fill.
        unsafe { GetSystemPowerStatus(&mut s) }.ok()?;
        // ACLineStatus: 0 offline, 1 online, 255 unknown.
        match s.ACLineStatus {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        linux_on_battery(std::path::Path::new("/sys/class/power_supply"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// `pmset -g ps`'s first line: "Now drawing from 'AC Power'" or "'Battery Power'".
pub fn parse_pmset(out: &str) -> Option<bool> {
    let first = out.lines().next()?;
    if first.contains("'Battery Power'") {
        Some(true)
    } else if first.contains("'AC Power'") || first.contains("'UPS Power'") {
        Some(false)
    } else {
        None
    }
}

/// Linux's power supplies: on battery when none of the mains ones is online; plugged in when one
/// is, or there's no battery at all.
#[cfg(all(unix, not(target_os = "macos")))]
fn linux_on_battery(dir: &std::path::Path) -> Option<bool> {
    let read = |p: std::path::PathBuf| {
        std::fs::read_to_string(p)
            .ok()
            .map(|s| s.trim().to_string())
    };
    let (mut mains, mut online, mut battery) = (false, false, false);
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        match read(e.path().join("type")).as_deref() {
            Some("Mains") | Some("USB") => {
                mains = true;
                online |= read(e.path().join("online")).as_deref() == Some("1");
            }
            Some("Battery") => battery = true,
            _ => {}
        }
    }
    match (battery, mains) {
        (false, _) => Some(false),
        (true, true) => Some(!online),
        (true, false) => None,
    }
}

/// The network the computer is on, by a name that stays the same while it's on it: "Wi-Fi NAME"
/// where the system tells the Wi-Fi network's name, else "router 04:5f:a6:c1:d7:85" (the
/// default gateway's hardware address, which tells one home's 192.168.1.1 from another's).
/// Some("") when it's on none; None when it can't tell. Recent macOS keeps the Wi-Fi name from
/// programs without Location access, so there it's the router's.
pub fn network() -> Option<String> {
    if let Some(ssid) = wifi_name() {
        return Some(format!("Wi-Fi {ssid}"));
    }
    let Some(gateway) = gateway() else {
        return Some(String::new());
    };
    Some(match router_mac(&gateway) {
        Some(mac) => format!("router {mac}"),
        None => format!("router {gateway}"),
    })
}

fn wifi_name() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let ports = command("networksetup")
            .arg("-listallhardwareports")
            .output()
            .ok()?;
        let dev = wifi_device(&String::from_utf8_lossy(&ports.stdout))?;
        let out = command("networksetup")
            .args(["-getairportnetwork", &dev])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .strip_prefix("Current Wi-Fi Network:")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    #[cfg(windows)]
    {
        let out = super::command("netsh")
            .args(["wlan", "show", "interfaces"])
            .output()
            .ok()?;
        parse_netsh_ssid(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = command("iwgetid").arg("-r").output().ok()?;
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !s.is_empty()).then_some(s)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// The Wi-Fi port's device ("en0") in `networksetup -listallhardwareports`.
pub fn wifi_device(out: &str) -> Option<String> {
    let mut lines = out.lines();
    while let Some(l) = lines.next() {
        if l.trim() == "Hardware Port: Wi-Fi" || l.trim() == "Hardware Port: AirPort" {
            return lines
                .next()?
                .trim()
                .strip_prefix("Device:")
                .map(|d| d.trim().to_string());
        }
    }
    None
}

/// `netsh wlan show interfaces`' "SSID : name" (not "BSSID"), when connected.
pub fn parse_netsh_ssid(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k.trim() == "SSID")
            .then(|| v.trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

/// The default gateway's address.
fn gateway() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = command("route")
            .args(["-n", "get", "default"])
            .output()
            .ok()?;
        parse_route_get(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(windows)]
    {
        let out = super::command("route")
            .args(["print", "-4", "0.0.0.0"])
            .output()
            .ok()?;
        parse_route_print(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = command("ip")
            .args(["route", "show", "default"])
            .output()
            .ok()?;
        parse_ip_route(&String::from_utf8_lossy(&out.stdout))
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// `route -n get default`'s "gateway: 192.168.1.1".
pub fn parse_route_get(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        l.trim()
            .strip_prefix("gateway:")
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
    })
}

/// `ip route show default`'s "default via 192.168.1.1 dev wlp2s0".
pub fn parse_ip_route(out: &str) -> Option<String> {
    let w: Vec<&str> = out.lines().next()?.split_whitespace().collect();
    let at = w.iter().position(|x| *x == "via")?;
    w.get(at + 1).map(|g| g.to_string())
}

/// `route print -4 0.0.0.0`'s first "0.0.0.0  0.0.0.0  192.168.1.1  192.168.1.20  25" row.
pub fn parse_route_print(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        (w.len() >= 5 && w[0] == "0.0.0.0" && w[1] == "0.0.0.0" && w[2] != "On-link")
            .then(|| w[2].to_string())
    })
}

/// The hardware address the system knows for `ip` (its ARP table), as aa:bb:cc:dd:ee:ff.
fn router_mac(ip: &str) -> Option<String> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let table = std::fs::read_to_string("/proc/net/arp").ok()?;
        table.lines().skip(1).find_map(|l| {
            let w: Vec<&str> = l.split_whitespace().collect();
            (w.first() == Some(&ip))
                .then(|| w.get(3).and_then(|m| mac(m)))
                .flatten()
        })
    }
    #[cfg(any(target_os = "macos", windows))]
    {
        let args: &[&str] = if cfg!(windows) {
            &["-a", ip]
        } else {
            &["-n", ip]
        };
        let out = super::command("arp").args(args).output().ok()?;
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .find_map(mac)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = ip;
        None
    }
}

/// A hardware address as six two-digit parts with colons: "4:5f:a6:c1:d7:85" (macOS's arp drops
/// leading zeros) and "04-5f-a6-c1-d7-85" (Windows') are both "04:5f:a6:c1:d7:85". None for
/// anything else, an incomplete entry's "(incomplete)" or "00:00:00:00:00:00" too.
pub fn mac(s: &str) -> Option<String> {
    let parts: Vec<&str> = s.split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut out = Vec::with_capacity(6);
    for p in parts {
        if p.is_empty() || p.len() > 2 {
            return None;
        }
        let b = u8::from_str_radix(p, 16).ok()?;
        out.push(format!("{b:02x}"));
    }
    let m = out.join(":");
    (m != "00:00:00:00:00:00").then_some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_systems_say_is_read() {
        let io = "    | |     \"HIDIdleTime\" = 115031327708\n";
        assert_eq!(parse_hid_idle(io), Some(115));
        assert_eq!(parse_hid_idle("nothing"), None);

        assert_eq!(
            parse_pmset("Now drawing from 'AC Power'\n -InternalBattery-0 100%"),
            Some(false)
        );
        assert_eq!(
            parse_pmset("Now drawing from 'Battery Power'\n"),
            Some(true)
        );
        assert_eq!(parse_pmset(""), None);

        let ports = "Hardware Port: Ethernet\nDevice: en1\n\nHardware Port: Wi-Fi\nDevice: en0\n";
        assert_eq!(wifi_device(ports).as_deref(), Some("en0"));
        let netsh = "    BSSID                  : 04:5f:a6:c1:d7:85\n    SSID                   : Home 5G\n";
        assert_eq!(parse_netsh_ssid(netsh).as_deref(), Some("Home 5G"));

        assert_eq!(
            parse_route_get("   route to: default\n    gateway: 192.168.1.1\n  interface: en0\n")
                .as_deref(),
            Some("192.168.1.1")
        );
        assert_eq!(
            parse_ip_route("default via 10.0.0.1 dev wlp2s0 proto dhcp metric 600\n").as_deref(),
            Some("10.0.0.1")
        );
        let print = "Network Destination        Netmask          Gateway       Interface  Metric\n          0.0.0.0          0.0.0.0      192.168.1.1     192.168.1.20     25\n";
        assert_eq!(parse_route_print(print).as_deref(), Some("192.168.1.1"));

        assert_eq!(
            mac("4:5f:a6:c1:d7:85").as_deref(),
            Some("04:5f:a6:c1:d7:85")
        );
        assert_eq!(
            mac("04-5F-A6-C1-D7-85").as_deref(),
            Some("04:5f:a6:c1:d7:85")
        );
        assert_eq!(mac("(incomplete)"), None);
        assert_eq!(mac("00:00:00:00:00:00"), None);
        assert_eq!(mac("192.168.1.1"), None);
    }
}
