//! The web browsers installed on this computer, to open a link in a chosen one.

/// (name, program) for each installed browser that can run userscripts.
pub fn installed() -> Vec<(String, String)> {
    imp::installed()
}

/// Open `url` in this browser (or the default one, with `None`, or when that program is gone).
pub fn open(url: &str, program: Option<&str>) {
    match program.filter(|exe| std::path::Path::new(exe).exists()) {
        Some(exe) => {
            let _ = std::process::Command::new(exe).arg(url).spawn();
        }
        None => imp::open_default(url),
    }
}

/// Whether this is a web page's address. Links come from other people too (metadata files,
/// imports, uploader comments): one to a file or a program, here or on someone's server, is
/// never opened.
fn is_web(url: &str) -> bool {
    let scheme = url.split_once("://").map_or("", |(s, _)| s);
    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
}

/// Send the links opened this frame (hyperlinks, "open the gallery page"…) to the
/// browser chosen in Settings instead of the system's default one.
pub fn route_links(ctx: &eframe::egui::Context, program: Option<&str>) {
    ctx.output_mut(|o| {
        o.commands.retain(|c| match c {
            eframe::egui::OutputCommand::OpenUrl(u) if !is_web(&u.url) => {
                pandeh_core::log::warn("app", "A link that is not a web page was not opened");
                false
            }
            eframe::egui::OutputCommand::OpenUrl(u) if program.is_some() => {
                open(&u.url, program);
                false
            }
            _ => true,
        })
    });
}

#[cfg(test)]
mod link_tests {
    #[test]
    fn only_web_pages_are_opened() {
        for ok in ["https://example.org/g/1/", "HTTP://example.org"] {
            assert!(super::is_web(ok), "{ok}");
        }
        for bad in [
            "file:///C:/Windows/System32/calc.exe",
            r"\\server\share\x.exe",
            r"C:\x.exe",
            "httpx://a",
            "javascript:alert(1)",
            "ms-settings:about",
            "",
        ] {
            assert!(!super::is_web(bad), "{bad}");
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// `reg query` output, without a console window flashing up.
    fn reg(args: &[&str]) -> String {
        Command::new("reg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }

    /// A key's default value.
    fn default_value(key: &str) -> Option<String> {
        reg(&["query", key, "/ve"])
            .lines()
            .find_map(|l| l.split_once("REG_SZ").map(|(_, v)| v.trim().to_string()))
            .filter(|v| !v.is_empty())
    }

    pub fn installed() -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        // Browsers register themselves here, for everyone and for this user.
        for root in [
            r"HKLM\SOFTWARE\Clients\StartMenuInternet",
            r"HKCU\SOFTWARE\Clients\StartMenuInternet",
        ] {
            // Sub-keys are listed in full: HKEY_LOCAL_MACHINE\SOFTWARE\Clients\StartMenuInternet\Brave.
            for key in reg(&["query", root])
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with("HKEY_") && l.contains(r"StartMenuInternet\"))
            {
                let Some(cmd) = default_value(&format!(r"{key}\shell\open\command")) else {
                    continue;
                };
                let exe = cmd
                    .trim()
                    .trim_matches('"')
                    .split("\" ")
                    .next()
                    .unwrap_or("")
                    .trim_matches('"')
                    .to_string();
                let name = default_value(key)
                    .unwrap_or_else(|| key.rsplit('\\').next().unwrap_or("").to_string());
                // Internet Explorer cannot run userscripts.
                if exe.is_empty()
                    || exe.to_ascii_lowercase().ends_with("iexplore.exe")
                    || out.iter().any(|(_, e)| e.eq_ignore_ascii_case(&exe))
                {
                    continue;
                }
                out.push((name, exe));
            }
        }
        out.sort_by_key(|a| a.0.to_lowercase());
        out
    }

    pub fn open_default(url: &str) {
        // Through the shell's URL handler, not "cmd /C start", which would split a link at its "&".
        let _ = Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn installed() -> Vec<(String, String)> {
        Vec::new()
    }

    pub fn open_default(url: &str) {
        let _ = std::process::Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        })
        .arg(url)
        .spawn();
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn finds_installed_browsers_with_their_programs() {
        // Whatever is installed here: every entry has a name and an existing program.
        for (name, exe) in super::installed() {
            assert!(
                !name.is_empty() && std::path::Path::new(&exe).exists(),
                "{name}: {exe}"
            );
        }
    }
}
