//! File pickers and "open with the default program", kept off the operating
//! system's recent-files lists. PandEH keeps its own history; nothing it
//! opens or picks needs to show up in Windows' Recent items or Quick Access.
//!
//! On Windows the pickers are the system's own dialogs with "don't add to
//! recent" set (rfd has no way to ask for that), and files are handed straight
//! to their registered program instead of going through the shell, which would
//! record them. Elsewhere rfd and the desktop's opener are used as they are.

use std::path::{Path, PathBuf};

/// Choose a folder.
pub fn pick_folder() -> Option<PathBuf> {
    imp::pick(true, &[], None)
}

/// Choose an existing file of one of the given extensions (without dots).
pub fn pick_file(kind: &str, exts: &[&str]) -> Option<PathBuf> {
    imp::pick(false, &[(kind, exts)], None)
}

/// Choose where to save, starting from `name`.
pub fn save_file(name: &str, kind: &str, exts: &[&str]) -> Option<PathBuf> {
    imp::pick(false, &[(kind, exts)], Some(name))
}

/// Say something went wrong before there is a window to say it in.
pub fn warn(text: &str) {
    imp::warn(text)
}

/// Open a file with its default program, or a folder in the file manager.
pub fn open_external(path: &Path) {
    imp::open_external(path)
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        AssocQueryStringW, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog,
        IFileSaveDialog, ShellExecuteW, ASSOCF_NONE, ASSOCSTR_COMMAND, FOS_DONTADDTORECENT,
        FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONWARNING, MB_OK, SW_SHOWNORMAL,
    };

    pub fn pick(
        folder: bool,
        filters: &[(&str, &[&str])],
        save_as: Option<&str>,
    ) -> Option<PathBuf> {
        let _com = Com::enter();
        // SAFETY: COM calls on a dialog this function creates and releases; every
        // string handed over outlives the call that reads it.
        unsafe {
            let dialog: IFileDialog = match save_as {
                Some(_) => CoCreateInstance::<_, IFileSaveDialog>(
                    &FileSaveDialog,
                    None,
                    CLSCTX_INPROC_SERVER,
                )
                .ok()?
                .into(),
                None => CoCreateInstance::<_, IFileOpenDialog>(
                    &FileOpenDialog,
                    None,
                    CLSCTX_INPROC_SERVER,
                )
                .ok()?
                .into(),
            };
            let mut options = dialog.GetOptions().ok()? | FOS_DONTADDTORECENT | FOS_FORCEFILESYSTEM;
            if folder {
                options |= FOS_PICKFOLDERS;
            }
            if save_as.is_some() {
                options |= FOS_OVERWRITEPROMPT;
            }
            dialog.SetOptions(options).ok()?;
            // Names and patterns kept alive until the dialog has closed.
            let strings: Vec<(HSTRING, HSTRING)> = filters
                .iter()
                .map(|(kind, exts)| {
                    let spec: Vec<String> = exts.iter().map(|e| format!("*.{e}")).collect();
                    (HSTRING::from(*kind), HSTRING::from(spec.join(";")))
                })
                .collect();
            let specs: Vec<COMDLG_FILTERSPEC> = strings
                .iter()
                .map(|(n, s)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(n.as_ptr()),
                    pszSpec: PCWSTR(s.as_ptr()),
                })
                .collect();
            if !specs.is_empty() {
                dialog.SetFileTypes(&specs).ok()?;
            }
            if let Some(name) = save_as {
                let _ = dialog.SetFileName(&HSTRING::from(name));
                if let Some(ext) = filters.first().and_then(|(_, e)| e.first()) {
                    let _ = dialog.SetDefaultExtension(&HSTRING::from(*ext));
                }
            }
            // Cancelling comes back as an error, and simply means no choice.
            dialog.Show(None).ok()?;
            let item = dialog.GetResult().ok()?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = PathBuf::from(std::ffi::OsString::from_wide(raw.as_wide()));
            CoTaskMemFree(Some(raw.0 as *const _));
            Some(path)
        }
    }

    pub fn warn(text: &str) {
        // SAFETY: a plain call with NUL-terminated strings that live through it.
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(text),
                &HSTRING::from("PandEH"),
                MB_OK | MB_ICONWARNING,
            );
        }
    }

    pub fn open_external(path: &Path) {
        if path.is_dir() {
            let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
            return;
        }
        // The registered program started directly. The shell's own "open" (as
        // "cmd /C start" or a double-click) would add the file to Recent items.
        if let Some(command) = open_command(path) {
            if let Some((program, args)) = super::split_program(&command) {
                if std::process::Command::new(program)
                    .raw_arg(args)
                    .spawn()
                    .is_ok()
                {
                    return;
                }
            }
        }
        // A store app, or anything without a plain command line: only the shell can start it.
        let file = HSTRING::from(path.as_os_str());
        // SAFETY: both strings are NUL-terminated and live through the call.
        unsafe {
            ShellExecuteW(
                None,
                &HSTRING::from("open"),
                &file,
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
    }

    #[cfg(test)]
    pub fn open_command_for_test(path: &Path) -> Option<String> {
        open_command(path)
    }

    /// The command line Windows would run to open `path`, with the file filled in.
    fn open_command(path: &Path) -> Option<String> {
        let ext = path.extension()?.to_str()?;
        let template = assoc_command(&format!(".{ext}"))?;
        super::fill_command(&template, &path.display().to_string())
    }

    fn assoc_command(ext: &str) -> Option<String> {
        let ext: Vec<u16> = std::ffi::OsStr::new(ext).encode_wide().chain([0]).collect();
        let verb: Vec<u16> = "open".encode_utf16().chain([0]).collect();
        let mut buf = vec![0u16; 2048];
        let mut len = buf.len() as u32;
        // SAFETY: both strings are NUL-terminated and `len` is the buffer's size in characters.
        let hr = unsafe {
            AssocQueryStringW(
                ASSOCF_NONE,
                ASSOCSTR_COMMAND,
                PCWSTR(ext.as_ptr()),
                PCWSTR(verb.as_ptr()),
                Some(PWSTR(buf.as_mut_ptr())),
                &mut len,
            )
        };
        if hr.is_err() {
            return None;
        }
        let s = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(0)]);
        (!s.trim().is_empty()).then_some(s)
    }

    /// COM switched on for this thread while a dialog is open, and off again
    /// only if this call switched it on.
    struct Com(bool);

    impl Com {
        fn enter() -> Com {
            // SAFETY: callable on any thread; RPC_E_CHANGED_MODE means COM is already on in the other mode.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Com(hr.is_ok() && hr != RPC_E_CHANGED_MODE)
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: balances the successful CoInitializeEx in `enter`.
                unsafe { CoUninitialize() };
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::{Path, PathBuf};

    pub fn pick(
        folder: bool,
        filters: &[(&str, &[&str])],
        save_as: Option<&str>,
    ) -> Option<PathBuf> {
        let mut d = rfd::FileDialog::new();
        for (kind, exts) in filters {
            d = d.add_filter(*kind, exts);
        }
        match (folder, save_as) {
            (true, _) => d.pick_folder(),
            (false, Some(name)) => d.set_file_name(name).save_file(),
            (false, None) => d.pick_file(),
        }
    }

    pub fn warn(text: &str) {
        rfd::MessageDialog::new()
            .set_title("PandEH")
            .set_description(text)
            .set_level(rfd::MessageLevel::Warning)
            .show();
    }

    pub fn open_external(path: &Path) {
        let _ = std::process::Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        })
        .arg(path)
        .spawn();
    }
}

/// Fill a registered open command (`"C:\...\player.exe" "%1"`) with a file.
/// `%1` and `%L` are the file; `%*` and the other placeholders are left empty;
/// environment variables are expanded; a command with no file placeholder gets
/// the file added at the end.
#[cfg_attr(not(windows), allow(dead_code))]
fn fill_command(template: &str, file: &str) -> Option<String> {
    let template = expand_vars(template.trim());
    if template.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut used = false;
    let mut chars = template.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('1') | Some('l') | Some('L') => {
                out.push_str(file);
                used = true;
            }
            Some('%') => out.push('%'),
            // %*, %2..%9, %I, %D, %V and the like: nothing to put there.
            Some(_) => {}
            None => out.push('%'),
        }
    }
    if !used {
        out.push_str(&format!(" \"{file}\""));
    }
    Some(out.trim().to_string())
}

/// `%SystemRoot%` and other environment variables in a registered command.
#[cfg_attr(not(windows), allow(dead_code))]
fn expand_vars(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let var = after
            .find('%')
            .filter(|&n| {
                n > 1
                    && after[..n]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
            .and_then(|n| std::env::var(&after[..n]).ok().map(|v| (n, v)));
        match var {
            Some((n, value)) => {
                out.push_str(&value);
                rest = &after[n + 1..];
            }
            None => {
                // Not a variable (a placeholder such as %1): kept for fill_command.
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A command line split into its program and the rest, as CreateProcess reads it.
#[cfg_attr(not(windows), allow(dead_code))]
fn split_program(command: &str) -> Option<(&str, &str)> {
    let command = command.trim_start();
    let (program, rest) = match command.strip_prefix('"') {
        Some(quoted) => {
            let end = quoted.find('"')?;
            (&quoted[..end], &quoted[end + 1..])
        }
        None => command.split_once(' ').unwrap_or((command, "")),
    };
    (!program.is_empty()).then_some((program, rest.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::{fill_command, split_program};

    #[test]
    fn fills_registered_commands() {
        let file = r"Z:\g\Cat & Dog 100%\clip 1.mp4";
        let mpc = fill_command(r#""C:\MPC\mpc-hc64.exe" "%1""#, file).unwrap();
        assert_eq!(
            mpc,
            r#""C:\MPC\mpc-hc64.exe" "Z:\g\Cat & Dog 100%\clip 1.mp4""#
        );
        assert_eq!(
            split_program(&mpc),
            Some((
                r"C:\MPC\mpc-hc64.exe",
                r#""Z:\g\Cat & Dog 100%\clip 1.mp4""#
            ))
        );
        assert_eq!(
            fill_command(r#""C:\VLC\vlc.exe" --started-from-file "%L" %*"#, file).unwrap(),
            r#""C:\VLC\vlc.exe" --started-from-file "Z:\g\Cat & Dog 100%\clip 1.mp4""#
        );
        assert_eq!(
            fill_command(r#""C:\p\player.exe""#, file).unwrap(),
            r#""C:\p\player.exe" "Z:\g\Cat & Dog 100%\clip 1.mp4""#
        );
        assert_eq!(fill_command("", file), None);
        // Environment variables are filled in.
        std::env::set_var("PANDEH_TEST_ROOT", r"C:\Win");
        assert_eq!(
            fill_command(r#"%PANDEH_TEST_ROOT%\player.exe "%1""#, "a.mp4").unwrap(),
            r#"C:\Win\player.exe "a.mp4""#
        );
        assert_eq!(
            split_program(r"C:\Win\player.exe a.mp4"),
            Some((r"C:\Win\player.exe", "a.mp4"))
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    /// Whatever this machine has registered: a command for an extension is
    /// either absent (a store app) or names a program that exists.
    #[test]
    fn registered_programs_exist() {
        for ext in ["txt", "mp4", "webm", "mkv", "png"] {
            let path = std::path::PathBuf::from(format!(r"Z:\gallery\clip.{ext}"));
            let command = super::imp::open_command_for_test(&path);
            println!("{ext}: {command:?}");
            if let Some(command) = command {
                let (program, args) = super::split_program(&command).unwrap();
                assert!(std::path::Path::new(program).exists(), "{program}");
                assert!(args.contains("clip."), "{args}");
            }
        }
    }
}
