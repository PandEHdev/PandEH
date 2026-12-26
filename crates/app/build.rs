//! Puts the icon into the Windows executable, so Explorer, shortcuts and the
//! taskbar show it. The window's own icon is set at launch in main.rs.
//! Also gathers PandEH's own wording (the text in its sources), which a problem
//! report without gallery data keeps, leaving out everything else (src/scrub.rs).

use std::path::Path;

/// The text of every string in a Rust source, up to its tests.
fn strings(src: &str, out: &mut std::collections::BTreeSet<String>) {
    let src = src.replace("\r\n", "\n");
    let c: Vec<char> = src
        .split("#[cfg(test)]\nmod ")
        .next()
        .unwrap_or("")
        .chars()
        .collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '/' if at(i + 1) == '/' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '/' if at(i + 1) == '*' => {
                i += 2;
                while i < c.len() && !(c[i] == '*' && at(i + 1) == '/') {
                    i += 1;
                }
                i += 2;
            }
            // A character, or a lifetime.
            '\'' if at(i + 1) == '\\' => {
                i += 3;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            '\'' if at(i + 2) == '\'' => i += 3,
            'r' if (at(i + 1) == '"' || at(i + 1) == '#')
                && !(i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_')) =>
            {
                let hashes = c[i + 1..].iter().take_while(|h| **h == '#').count();
                i += 1 + hashes;
                if at(i) != '"' {
                    continue;
                }
                i += 1;
                let mut s = String::new();
                while i < c.len() && !(c[i] == '"' && (1..=hashes).all(|h| at(i + h) == '#')) {
                    s.push(c[i]);
                    i += 1;
                }
                i += 1 + hashes;
                keep(&s, out);
            }
            '"' => {
                i += 1;
                let mut s = String::new();
                while i < c.len() && c[i] != '"' {
                    if c[i] == '\\' {
                        i += 1;
                        match at(i) {
                            // A line carried on: its indent is not part of the text.
                            '\n' => {
                                while at(i + 1).is_whitespace() {
                                    i += 1;
                                }
                            }
                            'n' | 'r' | 't' => s.push(' '),
                            other => s.push(other),
                        }
                    } else {
                        s.push(c[i]);
                    }
                    i += 1;
                }
                i += 1;
                keep(&s, out);
            }
            _ => i += 1,
        }
    }
}

/// Sentences only: single words are names of things (tags, settings), not wording.
fn keep(s: &str, out: &mut std::collections::BTreeSet<String>) {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let sql = ["SELECT ", "INSERT ", "UPDATE ", "DELETE ", "CREATE "]
        .iter()
        .any(|w| line.contains(w));
    if line.contains(' ') && !sql {
        // The space before what is filled in tells "Queued {name}" from "{name}s".
        out.insert(line);
    }
}

fn sources(dir: &Path, out: &mut std::collections::BTreeSet<String>) {
    println!("cargo:rerun-if-changed={}", dir.display());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            strings(&std::fs::read_to_string(&p).unwrap_or_default(), out);
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    let mut wording = std::collections::BTreeSet::new();
    for dir in ["src", "../core/src", "../lookup/src"] {
        sources(Path::new(dir), &mut wording);
    }
    let to = Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("wording.txt");
    std::fs::write(to, wording.into_iter().collect::<Vec<_>>().join("\n"))
        .expect("the wording is written");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("FileDescription", "PandEH");
        res.set("ProductName", "PandEH");
        if let Err(e) = res.compile() {
            // A missing resource compiler costs the exe its icon, not the build.
            println!("cargo:warning=no icon in the executable: {e}");
        }
    }
}
