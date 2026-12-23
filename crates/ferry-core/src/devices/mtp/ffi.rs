//! libmtp, loaded at runtime: the structs and functions used, finding the library, and listing
//! the devices it sees.

use super::*;

/// How to get libmtp, when it isn't there.
#[cfg(target_os = "macos")]
pub const INSTALL: &str = "libmtp not found. Install it with: brew install libmtp";
#[cfg(not(target_os = "macos"))]
pub const INSTALL: &str = "libmtp not found. Install it with your package manager (libmtp9 on Debian and Ubuntu, \
libmtp on Fedora and Arch).";

/// Where libmtp may be: next to the app first (a bundle carries its own), then where it's installed.
pub fn candidates() -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    #[cfg(target_os = "macos")]
    {
        if let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("../Frameworks")))
        {
            out.push(dir.join("libmtp.9.dylib"));
        }
        for p in [
            "/opt/homebrew/lib/libmtp.dylib",
            "/usr/local/lib/libmtp.dylib",
            "libmtp.dylib",
        ] {
            out.push(p.into());
        }
    }
    #[cfg(not(target_os = "macos"))]
    for p in ["libmtp.so.9", "libmtp.so"] {
        out.push(p.into());
    }
    out
}

// ---- libmtp structs (only what we use; layouts match libmtp 1.1.x on 64-bit macOS and Linux) ----------

#[repr(C)]
pub struct MtpFile {
    pub item_id: u32,
    pub parent_id: u32,
    pub storage_id: u32,
    pub filename: *mut c_char,
    pub filesize: u64,
    pub modificationdate: i64, // time_t
    pub filetype: c_int,
    pub next: *mut MtpFile,
}

#[repr(C)]
pub struct MtpStorage {
    pub id: u32,
    pub storage_type: u16,
    pub filesystem_type: u16,
    pub access_capability: u16,
    pub max_capacity: u64,
    pub free_space_in_bytes: u64,
    pub free_space_in_objects: u64,
    pub storage_description: *mut c_char,
    pub volume_identifier: *mut c_char,
    pub next: *mut MtpStorage,
    pub prev: *mut MtpStorage,
}

#[repr(C)]
pub struct MtpError {
    pub errornumber: c_int,
    pub error_text: *mut c_char,
    pub next: *mut MtpError,
}

#[repr(C)]
pub struct MtpDevice {
    // Leading fields only; libmtp allocates this struct.
    pub object_bitsize: u8,
    pub params: *mut c_void,
    pub usbinfo: *mut c_void,
    pub storage: *mut MtpStorage,
    pub errorstack: *mut MtpError,
}

#[repr(C)]
pub struct DeviceEntry {
    pub vendor: *mut c_char,
    pub vendor_id: u16,
    pub product: *mut c_char,
    pub product_id: u16,
    pub device_flags: u32,
}

#[repr(C)]
pub struct RawDevice {
    pub device_entry: DeviceEntry,
    pub bus_location: u32,
    pub devnum: u8,
}

pub type Dev = *mut MtpDevice;

pub struct Lib {
    pub detect: unsafe extern "C" fn(*mut *mut RawDevice, *mut c_int) -> c_int,
    pub open_uncached: unsafe extern "C" fn(*mut RawDevice) -> Dev,
    pub release: unsafe extern "C" fn(Dev),
    pub modelname: unsafe extern "C" fn(Dev) -> *mut c_char,
    pub friendlyname: unsafe extern "C" fn(Dev) -> *mut c_char,
    pub get_storage: unsafe extern "C" fn(Dev, c_int) -> c_int,
    pub errorstack: unsafe extern "C" fn(Dev) -> *mut MtpError,
    pub clear_errorstack: unsafe extern "C" fn(Dev),
    pub files_and_folders: unsafe extern "C" fn(Dev, u32, u32) -> *mut MtpFile,
    pub filemetadata: unsafe extern "C" fn(Dev, u32) -> *mut MtpFile,
    pub destroy_file: unsafe extern "C" fn(*mut MtpFile),
    pub get_file_to_file:
        unsafe extern "C" fn(Dev, u32, *const c_char, Option<Progress>, *const c_void) -> c_int,
    pub send_file_from_file: unsafe extern "C" fn(
        Dev,
        *const c_char,
        *mut MtpFile,
        Option<Progress>,
        *const c_void,
    ) -> c_int,
    pub set_file_name: unsafe extern "C" fn(Dev, *mut MtpFile, *const c_char) -> c_int,
    pub delete_object: unsafe extern "C" fn(Dev, u32) -> c_int,
    pub create_folder: unsafe extern "C" fn(Dev, *mut c_char, u32, u32) -> u32,
    /// `LIBMTP_GetPartialObject`; missing from old libmtp builds.
    pub get_partial:
        Option<unsafe extern "C" fn(Dev, u32, u64, u32, *mut *mut u8, *mut u32) -> c_int>,
}

/// `LIBMTP_progressfunc_t`: called as a file is copied; anything but 0 stops the copy.
pub type Progress = extern "C" fn(sent: u64, total: u64, data: *const c_void) -> c_int;

/// Set when the app quits: file copies to and from the phone stop at their next piece, so the
/// phone can be let go of without waiting for them.
pub static QUITTING: AtomicBool = AtomicBool::new(false);

/// Stops the file copies under way, for quitting.
pub fn stop_copies() {
    QUITTING.store(true, Ordering::Relaxed);
}

/// `data` is the device's stop flag (`Link::stop`).
pub extern "C" fn progress(_sent: u64, _total: u64, data: *const c_void) -> c_int {
    let stopped =
        !data.is_null() && unsafe { (*data.cast::<AtomicBool>()).load(Ordering::Relaxed) };
    (stopped || QUITTING.load(Ordering::Relaxed)) as c_int
}

/// `data` is a `[&AtomicBool; 2]`: the device's stop flag and the copy's own.
pub extern "C" fn progress_either(_sent: u64, _total: u64, data: *const c_void) -> c_int {
    let flags = unsafe { &*data.cast::<[&AtomicBool; 2]>() };
    (flags.iter().any(|f| f.load(Ordering::Relaxed)) || QUITTING.load(Ordering::Relaxed)) as c_int
}

unsafe extern "C" {
    /// libmtp hands back buffers from malloc.
    pub fn free(p: *mut c_void);
}

/// libmtp isn't thread-safe, and several devices can be open at once (each used from its own
/// thread), so every libmtp call holds this one lock. Taking it again on the same thread is a
/// no-op, so code that already holds it (e.g. `open` dropping a half-opened device) can't deadlock.
pub struct LibLock(Option<std::sync::MutexGuard<'static, ()>>);

thread_local! {
    static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn lib_lock() -> LibLock {
    static LOCK: Mutex<()> = Mutex::new(());
    if HELD.with(|h| h.get()) {
        return LibLock(None);
    }
    let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    HELD.with(|h| h.set(true));
    LibLock(Some(g))
}

impl Drop for LibLock {
    fn drop(&mut self) {
        if self.0.is_some() {
            HELD.with(|h| h.set(false));
        }
    }
}

pub fn lib() -> Result<&'static Lib> {
    static LIB: OnceLock<std::result::Result<Lib, String>> = OnceLock::new();
    LIB.get_or_init(load)
        .as_ref()
        .map_err(|e| DevError::Msg(e.clone()))
}

pub fn load() -> std::result::Result<Lib, String> {
    let library = candidates()
        .iter()
        .find_map(|p| unsafe { libloading::Library::new(p) }.ok())
        .ok_or(INSTALL)?;
    // The library stays loaded for the life of the app.
    let library: &'static libloading::Library = Box::leak(Box::new(library));
    macro_rules! sym {
        ($name:literal) => {
            *unsafe { library.get(concat!($name, "\0").as_bytes()) }
                .map_err(|e| format!("libmtp is missing {}: {e}", $name))?
        };
    }
    let lib = Lib {
        detect: sym!("LIBMTP_Detect_Raw_Devices"),
        open_uncached: sym!("LIBMTP_Open_Raw_Device_Uncached"),
        release: sym!("LIBMTP_Release_Device"),
        modelname: sym!("LIBMTP_Get_Modelname"),
        friendlyname: sym!("LIBMTP_Get_Friendlyname"),
        get_storage: sym!("LIBMTP_Get_Storage"),
        errorstack: sym!("LIBMTP_Get_Errorstack"),
        clear_errorstack: sym!("LIBMTP_Clear_Errorstack"),
        files_and_folders: sym!("LIBMTP_Get_Files_And_Folders"),
        filemetadata: sym!("LIBMTP_Get_Filemetadata"),
        destroy_file: sym!("LIBMTP_destroy_file_t"),
        get_file_to_file: sym!("LIBMTP_Get_File_To_File"),
        send_file_from_file: sym!("LIBMTP_Send_File_From_File"),
        set_file_name: sym!("LIBMTP_Set_File_Name"),
        delete_object: sym!("LIBMTP_Delete_Object"),
        create_folder: sym!("LIBMTP_Create_Folder"),
        get_partial: unsafe { library.get(b"LIBMTP_GetPartialObject\0") }
            .ok()
            .map(|f| *f),
    };
    let init: unsafe extern "C" fn() = sym!("LIBMTP_Init");
    unsafe { init() };
    Ok(lib)
}

pub fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

pub fn raw_devices(lib: &Lib) -> Result<Vec<*mut RawDevice>> {
    let mut raws: *mut RawDevice = std::ptr::null_mut();
    let mut count: c_int = 0;
    let rc = unsafe { (lib.detect)(&mut raws, &mut count) };
    if rc == ERROR_NO_DEVICE_ATTACHED || count == 0 {
        return Ok(vec![]);
    }
    if rc != 0 {
        return err(format!("libmtp couldn't scan USB devices (error {rc})."));
    }
    // The array is malloc'd by libmtp and small; it's deliberately not freed (open copies from it).
    Ok((0..count as usize)
        .map(|i| unsafe { raws.add(i) })
        .collect())
}

/// Where a raw device is on USB ("bus-devnum"): tells two connected devices apart.
pub fn location(r: *mut RawDevice) -> String {
    unsafe { format!("{}-{}", (*r).bus_location, (*r).devnum) }
}

/// Where a raw device is on USB, and what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub location: String,
    pub bus: u32,
    pub vendor: u16,
    pub product: u16,
    pub serial: Option<String>,
}

impl Seen {
    /// `r`, with its serial number from the USB devices `usb`.
    pub fn of(r: *mut RawDevice, usb: &[crate::devices::usb::UsbDev]) -> Seen {
        let (bus, address, vendor, product) = unsafe {
            (
                (*r).bus_location,
                (*r).devnum as u32,
                (*r).device_entry.vendor_id,
                (*r).device_entry.product_id,
            )
        };
        Seen {
            location: location(r),
            bus,
            vendor,
            product,
            serial: crate::devices::usb::serial_of(usb, bus, address, vendor, product),
        }
    }
}

/// Which of `seen` to open: the one with serial number `serial` wherever it is, else the one at
/// `location` (unless it has another serial number), or the first when none is asked for. Once one
/// was `tried` (its bus, vendor and product), it's looked for at another address too, as a reset
/// gives it one, unless two are alike: then there's no telling which it was.
pub fn pick(
    seen: &[Seen],
    location: Option<&str>,
    serial: Option<&str>,
    tried: Option<(u32, u16, u16)>,
) -> Option<usize> {
    if let Some(i) = serial.and_then(|s| seen.iter().position(|d| d.serial.as_deref() == Some(s))) {
        return Some(i);
    }
    let another = |d: &Seen| serial.is_some() && d.serial.is_some();
    let Some(loc) = location else {
        return (!seen.is_empty()).then_some(0);
    };
    if let Some(i) = seen.iter().position(|s| s.location == loc && !another(s)) {
        return Some(i);
    }
    let tried = tried?;
    let mut alike = seen
        .iter()
        .enumerate()
        .filter(|(_, s)| (s.bus, s.vendor, s.product) == tried && !another(s));
    let (i, _) = alike.next()?;
    alike.next().is_none().then_some(i)
}

/// Keeps libmtp from crashing when the phone doesn't answer as it's opened. libmtp then resets it
/// and closes it, asking it about its endpoints first; on macOS the reset can leave libusb
/// (1.0.30) without the device, and that question reads a null pointer. With this flag libmtp
/// closes it without asking, nor releasing its interface, which libusb does itself as it closes.
///
/// # Safety
/// `raw` is a device from `raw_devices`.
pub unsafe fn close_safely(raw: *mut RawDevice) {
    #[cfg(target_os = "macos")]
    unsafe {
        (*raw).device_entry.device_flags |= NO_RELEASE_INTERFACE;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = raw;
}

/// libmtp's `DEVICE_FLAG_NO_RELEASE_INTERFACE` (device-flags.h, 1.1.23).
#[cfg(target_os = "macos")]
const NO_RELEASE_INTERFACE: u32 = 0x0000_0040;

/// An MTP device on USB, not opened.
#[derive(Clone)]
pub struct Detected {
    /// "bus-devnum": what `open` takes.
    pub location: String,
    pub name: String,
    /// The USB serial number, which adb shows too: tells that both are the same phone.
    pub serial: Option<String>,
}

/// MTP devices on USB, without opening them.
pub fn detect() -> Result<Vec<Detected>> {
    let lib = lib()?;
    let _lib = lib_lock();
    let raws = raw_devices(lib)?;
    let usb = if raws.is_empty() {
        vec![]
    } else {
        crate::devices::usb::list()
    };
    Ok(raws
        .into_iter()
        .map(|r| {
            let (e, bus, devnum) = unsafe { (&(*r).device_entry, (*r).bus_location, (*r).devnum) };
            let name = format!("{} {}", cstr(e.vendor), cstr(e.product))
                .trim()
                .to_string();
            let name = if name.is_empty() {
                format!("{:04x}:{:04x}", e.vendor_id, e.product_id)
            } else {
                name
            };
            Detected {
                location: location(r),
                name,
                serial: crate::devices::usb::serial_of(
                    &usb,
                    bus,
                    devnum as u32,
                    e.vendor_id,
                    e.product_id,
                ),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(location: &str, product: u16) -> Seen {
        Seen {
            location: location.into(),
            bus: 1,
            vendor: 0x04e8,
            product,
            serial: None,
        }
    }

    #[test]
    fn a_phone_reset_is_found_at_its_new_address() {
        let tried = Some((1, 0x04e8, 0x6860));
        let one = [seen("1-9", 0x1234), seen("1-7", 0x6860)];
        // Not tried yet: only where it was said to be.
        assert_eq!(pick(&one, Some("1-5"), None, None), None);
        assert_eq!(pick(&one, Some("1-5"), None, tried), Some(1));
        assert_eq!(pick(&one, Some("1-9"), None, tried), Some(0));
        assert_eq!(pick(&one, None, None, None), Some(0));
        assert_eq!(pick(&[], None, None, tried), None);
        // Two alike: never a guess.
        let two = [seen("1-7", 0x6860), seen("1-8", 0x6860)];
        assert_eq!(pick(&two, Some("1-5"), None, tried), None);
    }

    #[test]
    fn a_phone_is_opened_by_its_serial_wherever_it_is() {
        let with = |location: &str, serial: &str| Seen {
            serial: Some(serial.into()),
            ..seen(location, 0x6860)
        };
        // Two phones of one model that changed places.
        let two = [with("1-5", "BBB"), with("1-7", "AAA")];
        assert_eq!(pick(&two, Some("1-5"), Some("AAA"), None), Some(1));
        assert_eq!(pick(&two, Some("1-7"), Some("BBB"), None), Some(0));
        // Another phone in its place isn't it, even one like it.
        let tried = Some((1, 0x04e8, 0x6860));
        assert_eq!(pick(&two[..1], Some("1-5"), Some("AAA"), tried), None);
        // One whose serial number can't be read is taken by its place.
        assert_eq!(
            pick(&[seen("1-5", 0x6860)], Some("1-5"), Some("AAA"), None),
            Some(0)
        );
    }
}
