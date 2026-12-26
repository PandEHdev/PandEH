//! One PandEH per data folder. Starting it again brings the running one forward (out of
//! the notification area too) instead of opening a second window that would share its
//! database and could not get the browser companion's port.
//!
//! Windows: a named mutex says one runs, a named event asks it to show itself. The name
//! comes from the data folder, so a test copy with `--data-dir` runs beside the real one.

use std::path::Path;

/// Held while this instance runs.
pub struct Guard {
    #[cfg(windows)]
    mutex: windows::Win32::Foundation::HANDLE,
}

/// What `claim` found.
// Only Windows finds another instance; elsewhere `Shown` is never made.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Claim {
    /// This is the only instance (`Guard` held until it exits).
    First(Guard),
    /// Another one runs and was asked to show itself: exit.
    Shown,
}

/// The names' common part: a stable hash of the data folder (FNV-1a, the same in every
/// build, so different versions find each other).
#[cfg_attr(not(windows), allow(dead_code))]
fn key(dir: &Path) -> String {
    let text = dir
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_lowercase();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

impl Guard {
    /// Let go before starting PandEH again from this process (the graphics fallback).
    pub fn release(self) {}
}

#[cfg(windows)]
mod imp {
    use super::{key, Claim, Guard};
    use crate::notify::{send_command, TrayCommand};
    use std::path::Path;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, ReleaseMutex, SetEvent, WaitForSingleObject,
        EVENT_MODIFY_STATE, INFINITE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                let _ = ReleaseMutex(self.mutex);
                let _ = CloseHandle(self.mutex);
            }
        }
    }

    /// `wait_ms`: when another instance runs, wait this long for it to close (a restart)
    /// rather than showing it.
    pub fn claim(dir: &Path, wait_ms: u32) -> Claim {
        let k = key(dir);
        let mutex_name = HSTRING::from(format!("Local\\PandEH-{k}"));
        let event_name = HSTRING::from(format!("Local\\PandEH-show-{k}"));
        let mutex = match unsafe { CreateMutexW(None, true, &mutex_name) } {
            Ok(m) => m,
            // Not expected; better two windows than none.
            Err(_) => {
                return Claim::First(Guard {
                    mutex: HANDLE::default(),
                })
            }
        };
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            let got = wait_ms > 0 && {
                let r = unsafe { WaitForSingleObject(mutex, wait_ms) };
                r == WAIT_OBJECT_0 || r == WAIT_ABANDONED
            };
            if !got {
                if let Ok(event) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &event_name) } {
                    unsafe {
                        // This process was just started by the user, so it may hand the
                        // foreground to the one coming forward.
                        let _ = AllowSetForegroundWindow(ASFW_ANY);
                        let _ = SetEvent(event);
                        let _ = CloseHandle(event);
                    }
                }
                unsafe {
                    let _ = CloseHandle(mutex);
                }
                return Claim::Shown;
            }
        }
        // First (or the old one has closed): listen for "show yourself".
        if let Ok(event) = unsafe { CreateEventW(None, false, false, &event_name) } {
            let event = event.0 as isize;
            let _ = std::thread::Builder::new()
                .name("single instance".into())
                .spawn(move || loop {
                    if unsafe { WaitForSingleObject(HANDLE(event as *mut _), INFINITE) }
                        != WAIT_OBJECT_0
                    {
                        break;
                    }
                    pandeh_core::log::info("app", "PandEH was started again: showing this window");
                    send_command(TrayCommand::Open);
                });
        }
        Claim::First(Guard { mutex })
    }
}

#[cfg(windows)]
pub use imp::claim;

/// Elsewhere every start opens a window, as before.
#[cfg(not(windows))]
pub fn claim(_dir: &Path, _wait_ms: u32) -> Claim {
    Claim::First(Guard {})
}

#[cfg(test)]
mod tests {
    use super::key;
    use std::path::Path;

    #[test]
    fn the_name_ignores_case_and_a_trailing_slash() {
        assert_eq!(
            key(Path::new(r"C:\Data\PandEH")),
            key(Path::new(r"c:\data\pandeh\"))
        );
        assert_ne!(
            key(Path::new(r"C:\Data\PandEH")),
            key(Path::new(r"C:\Data\Other"))
        );
    }
}
