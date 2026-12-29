//! Small, isolated platform-specific helpers.

use std::path::Path;

/// Rename, retrying for a moment if it fails. Windows refuses to rename a folder
/// while any file inside it is open, and the reader, a thumbnail worker or a
/// prefetch may be holding one for a fraction of a second.
pub fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut attempt = 0;
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if attempt >= 5 => return Err(e),
            Err(_) => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        }
    }
}

/// Force a file just written onto the disk. Until then a power cut can lose what is in it
/// even after it was renamed: to be done before anything it replaces is deleted.
pub fn sync_file(path: &Path) -> std::io::Result<()> {
    match std::fs::File::options().write(true).open(path)?.sync_all() {
        // A share that has no such request: nothing more can be done there.
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => Ok(()),
        done => done,
    }
}

/// Where a file or folder is written before it takes `path`'s name: beside it, always the
/// same for the same path (one left by a stop midway is written over the next time), and
/// starting with a dot, so a scan never takes it for a gallery.
pub fn temp_beside(path: &Path) -> std::path::PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let id = blake3::hash(name.as_bytes()).to_hex();
    path.with_file_name(format!(".pandeh-{}.tmp", &id[..16]))
}

/// Give a file or a folder this modified time.
pub fn set_modified(path: &Path, at: std::time::SystemTime) -> std::io::Result<()> {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        // Only its attributes; and a folder can be opened only when asked for as one.
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        std::fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?
    };
    #[cfg(not(windows))]
    let file = std::fs::File::open(path)?;
    file.set_modified(at)
}

/// Whether this error says the drive or the network went away, rather than something about
/// the file: worth trying again once it is back.
pub fn went_away(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    // Windows' own codes for a share that stopped answering (net use's "error 53", 59, 64 …).
    #[cfg(windows)]
    if let Some(
        21 | 51 | 53 | 54 | 55 | 58 | 59 | 64 | 67 | 121 | 240 | 1167 | 1203 | 1222 | 1225 | 1231
        | 1232 | 1233 | 1235 | 1236,
    ) = e.raw_os_error()
    {
        return true;
    }
    matches!(
        e.kind(),
        ConnectionReset
            | ConnectionAborted
            | ConnectionRefused
            | NotConnected
            | BrokenPipe
            | TimedOut
            | HostUnreachable
            | NetworkUnreachable
            | NetworkDown
            | StaleNetworkFileHandle
    )
}

/// Keeps the computer from going to sleep by itself while this is held (on the thread that
/// made it), for work that takes hours. Sleep or hibernation someone asks for still happens.
pub struct Awake(std::marker::PhantomData<*const ()>);

pub fn keep_awake() -> Awake {
    awake(true);
    Awake(std::marker::PhantomData)
}

impl Drop for Awake {
    fn drop(&mut self) {
        awake(false);
    }
}

#[cfg(windows)]
fn awake(on: bool) {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }
    const ES_CONTINUOUS: u32 = 0x8000_0000;
    const ES_SYSTEM_REQUIRED: u32 = 1;
    // SAFETY: takes flags only, and changes nothing but this thread's own request.
    unsafe {
        SetThreadExecutionState(ES_CONTINUOUS | if on { ES_SYSTEM_REQUIRED } else { 0 });
    }
}

#[cfg(not(windows))]
fn awake(_on: bool) {}

/// Whether `path` is on a network share.
///
/// The scanner needs this because of an NTFS quirk: a directory listing on a
/// local NTFS volume returns each sub-folder's modified time from the parent's
/// index, which is refreshed lazily and can be stale. A network listing is
/// answered by the server with real values.
pub fn is_network_path(path: &Path) -> bool {
    imp::is_network_path(path)
}

/// What kind of storage a folder is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveKind {
    Network,
    /// A spinning hard disk (it incurs a seek penalty): slow to read many small files.
    Hdd,
    Ssd,
    Unknown,
}

impl DriveKind {
    pub fn label(self) -> &'static str {
        match self {
            DriveKind::Network => "network share",
            DriveKind::Hdd => "hard disk",
            DriveKind::Ssd => "SSD",
            DriveKind::Unknown => "drive of unknown kind",
        }
    }
}

/// The kind of storage `path` is on: a network share, or a local hard disk or SSD (asked of
/// the drive). Unknown when Windows does not say (or elsewhere than on Windows).
pub fn drive_kind(path: &Path) -> DriveKind {
    if cfg!(windows) && is_network_path(path) {
        return DriveKind::Network;
    }
    imp::local_kind(path)
}

#[cfg(windows)]
mod imp {
    use std::path::Path;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    const DRIVE_REMOTE: u32 = 4;

    pub fn is_network_path(path: &Path) -> bool {
        let s = path.to_string_lossy().replace('/', "\\");
        let s = match s.strip_prefix(r"\\?\") {
            Some(rest) if rest.to_ascii_uppercase().starts_with(r"UNC\") => return true,
            Some(rest) => rest.to_string(),
            None => s,
        };
        if s.starts_with(r"\\") {
            return true;
        }
        let b = s.as_bytes();
        if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
            let root: Vec<u16> = [b[0] as u16, b':' as u16, b'\\' as u16, 0].to_vec();
            // SAFETY: `root` is a valid NUL-terminated UTF-16 string that outlives the call.
            return unsafe { GetDriveTypeW(root.as_ptr()) } == DRIVE_REMOTE;
        }
        false
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const u8,
            disposition: u32,
            flags: u32,
            template: isize,
        ) -> isize;
        fn DeviceIoControl(
            device: isize,
            code: u32,
            input: *const u8,
            in_size: u32,
            output: *mut u8,
            out_size: u32,
            returned: *mut u32,
            overlapped: *mut u8,
        ) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }

    /// Whether a local drive incurs a seek penalty (a hard disk) or not (an SSD), asked of the
    /// volume (IOCTL_STORAGE_QUERY_PROPERTY, StorageDeviceSeekPenaltyProperty).
    pub fn local_kind(path: &Path) -> super::DriveKind {
        let s = path.to_string_lossy().replace('/', "\\");
        let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
        let b = s.as_bytes();
        if b.len() < 2 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
            return super::DriveKind::Unknown;
        }
        let volume: Vec<u16> = format!(r"\\.\{}:", b[0] as char)
            .encode_utf16()
            .chain([0])
            .collect();
        const FILE_SHARE_READ_WRITE: u32 = 3;
        const OPEN_EXISTING: u32 = 3;
        const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
        // STORAGE_PROPERTY_QUERY { PropertyId = StorageDeviceSeekPenaltyProperty (7), QueryType = PropertyStandardQuery (0), AdditionalParameters[1] }
        let query: [u32; 3] = [7, 0, 0];
        // DEVICE_SEEK_PENALTY_DESCRIPTOR { Version, Size, IncursSeekPenalty (a BOOLEAN) }
        let mut answer = [0u32; 3];
        let mut returned = 0u32;
        // SAFETY: plain Win32 calls with buffers that outlive them; the handle is closed below.
        unsafe {
            let h = CreateFileW(
                volume.as_ptr(),
                0,
                FILE_SHARE_READ_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                0,
            );
            if h == -1 || h == 0 {
                return super::DriveKind::Unknown;
            }
            let ok = DeviceIoControl(
                h,
                IOCTL_STORAGE_QUERY_PROPERTY,
                query.as_ptr() as *const u8,
                std::mem::size_of_val(&query) as u32,
                answer.as_mut_ptr() as *mut u8,
                std::mem::size_of_val(&answer) as u32,
                &mut returned,
                std::ptr::null_mut(),
            );
            CloseHandle(h);
            if ok == 0 || returned < 9 {
                return super::DriveKind::Unknown;
            }
        }
        if answer[2] & 0xFF != 0 {
            super::DriveKind::Hdd
        } else {
            super::DriveKind::Ssd
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::Path;

    /// Elsewhere a listing never carries stale times (each entry is stat'ed),
    /// so the distinction does not matter.
    pub fn is_network_path(_path: &Path) -> bool {
        true
    }

    pub fn local_kind(_path: &Path) -> super::DriveKind {
        super::DriveKind::Unknown
    }
}

/// Seconds to add to UTC for local time now (daylight saving included).
pub fn utc_offset_secs() -> i64 {
    offset::utc_offset_secs()
}

#[cfg(windows)]
mod offset {
    #[repr(C)]
    struct TimeZoneInformation {
        bias: i32,
        standard_name: [u16; 32],
        standard_date: [u16; 8],
        standard_bias: i32,
        daylight_name: [u16; 32],
        daylight_date: [u16; 8],
        daylight_bias: i32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetTimeZoneInformation(info: *mut TimeZoneInformation) -> u32;
    }
    const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
    const TIME_ZONE_ID_INVALID: u32 = 0xFFFF_FFFF;

    pub fn utc_offset_secs() -> i64 {
        // SAFETY: the struct matches TIME_ZONE_INFORMATION and is written by the call only.
        let mut info: TimeZoneInformation = unsafe { std::mem::zeroed() };
        let kind = unsafe { GetTimeZoneInformation(&mut info) };
        if kind == TIME_ZONE_ID_INVALID {
            return 0;
        }
        let extra = if kind == TIME_ZONE_ID_DAYLIGHT {
            info.daylight_bias
        } else {
            info.standard_bias
        };
        -((info.bias + extra) as i64) * 60
    }
}

#[cfg(not(windows))]
mod offset {
    pub fn utc_offset_secs() -> i64 {
        0
    }
}

#[cfg(all(test, windows))]
mod drive_tests {
    use super::*;

    #[test]
    fn the_system_drive_and_a_share_are_told_apart() {
        // The system drive is local: a hard disk or an SSD (or unknown in some virtual machines),
        // never a network share; a UNC path always is one.
        let sys = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        let k = drive_kind(Path::new(&format!("{sys}/Windows")));
        assert!(
            matches!(k, DriveKind::Ssd | DriveKind::Hdd | DriveKind::Unknown),
            "{k:?}"
        );
        assert_eq!(
            drive_kind(Path::new(r"\\server\share\Galleries")),
            DriveKind::Network
        );
        assert_eq!(drive_kind(Path::new("relative/folder")), DriveKind::Unknown);
        eprintln!("system drive: {}", k.label());
    }
}
