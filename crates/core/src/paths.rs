//! Where app data lives. Always a local folder, never inside the library.

use anyhow::{anyhow, bail, ensure, Context, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The data folder's name.
const NAME: &str = "PandEH";

/// The single relocatable app-data folder: the database, thumbnails, page cache, logs and
/// backups.
///
/// Order: the `PANDEH_DATA` environment variable; a folder chosen in Settings (kept in
/// `data-location.txt`, see `location_file`); portable mode (a file named `portable` beside
/// the executable puts it in `<exe dir>/data`); the per-user application data folder.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = environment_dir() {
        return dir;
    }
    if let Some(dir) = chosen_dir() {
        return dir;
    }
    standard_dir()
}

fn environment_dir() -> Option<PathBuf> {
    std::env::var_os("PANDEH_DATA")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
}

/// The folder data lives in when none was chosen: `<exe dir>/data` in portable mode, else
/// the per-user application data folder.
pub fn standard_dir() -> PathBuf {
    if let Some(dir) = portable_dir() {
        return dir.join("data");
    }
    user_base().join(NAME)
}

/// Where each user's programs keep their data.
fn user_base() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    base.unwrap_or_else(std::env::temp_dir)
}

/// The executable's folder, in portable mode.
fn portable_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join("portable").exists().then(|| dir.to_path_buf())
}

/// Where the chosen data folder is written down: beside the executable in portable mode,
/// else in the standard data folder (which then holds only this and the pending move).
pub fn location_file() -> PathBuf {
    match portable_dir() {
        Some(dir) => dir.join("data-location.txt"),
        None => standard_dir().join("data-location.txt"),
    }
}

/// A move asked for in Settings, done at the next start: beside the location file.
fn move_file() -> PathBuf {
    location_file().with_file_name("data-move.txt")
}

fn chosen_dir() -> Option<PathBuf> {
    let text = std::fs::read_to_string(location_file()).ok()?;
    let dir = PathBuf::from(text.trim());
    (!text.trim().is_empty() && dir.is_absolute()).then_some(dir)
}

/// Whether the data folder was chosen by an environment variable (then it cannot be moved
/// from Settings).
pub fn set_by_environment() -> bool {
    environment_dir().is_some()
}

pub fn default_db_path() -> PathBuf {
    data_dir().join("library.db")
}

/// Ask for the data folder to move to `to` when PandEH starts next (nothing is open
/// then). The standard folder clears the choice. Refused when `to` cannot take it.
pub fn request_move(to: &Path) -> Result<()> {
    check_destination(&data_dir(), to, &kept())?;
    let file = move_file();
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&file, to.to_string_lossy().as_bytes())
        .with_context(|| format!("writing {}", file.display()))
}

/// A move waiting for the next start, if any.
pub fn pending_move() -> Option<PathBuf> {
    let text = std::fs::read_to_string(move_file()).ok()?;
    let to = PathBuf::from(text.trim());
    (!text.trim().is_empty()).then_some(to)
}

pub fn cancel_move() {
    let _ = std::fs::remove_file(move_file());
}

/// The notes that stay where they are when data moves.
fn kept() -> [PathBuf; 2] {
    [location_file(), move_file()]
}

/// In the new folder while data moves into it: names the folder it comes from, so that a
/// move cut short (a power cut) is carried on at the next start.
const MOVING: &str = "data-moving.txt";

/// Whether `to` holds the part of `from` a move cut short had got to.
fn half_moved(from: &Path, to: &Path) -> bool {
    std::fs::read_to_string(to.join(MOVING)).is_ok_and(|t| t == from.to_string_lossy())
}

/// What is in `dir`, but for the notes that are not part of the data.
fn contents(dir: &Path, keep: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.file_name().is_some_and(|n| n == MOVING) || keep.iter().any(|k| same_dir(k, &path))
        {
            continue;
        }
        out.push(path);
    }
    Ok(out)
}

/// The new folder must be one of its own: not inside the data folder (it would be moved
/// into itself), and with nothing in it (a library there would be written over).
fn check_destination(from: &Path, to: &Path, keep: &[PathBuf]) -> Result<()> {
    ensure!(to.is_absolute(), "{} is not a full path", to.display());
    if same_dir(from, to) {
        return Ok(());
    }
    ensure!(
        !real(to).starts_with(real(from)),
        "{} is inside the data folder itself",
        to.display()
    );
    if to.exists() && !half_moved(from, to) {
        if let Some(found) = contents(to, keep)?.first() {
            let name = found.file_name().unwrap_or_default().to_string_lossy();
            bail!(
                "{} is not empty (it has \"{name}\"): choose an empty folder",
                to.display()
            );
        }
    }
    Ok(())
}

/// At start, before anything is opened: carry out a move asked for in Settings. Everything
/// in the data folder goes over (renamed on the same drive, copied then removed across
/// drives), then the new place is written down. Files still held by a closing instance are
/// tried again for a while. Returns where data went, or None when nothing was waiting.
///
/// When it fails, everything is put back and the data stays where it was. Should that fail
/// too, the data is in two places and the move is still waiting (`pending_move`): nothing may
/// be opened then, as that would start an empty library. The next start carries on.
pub fn apply_pending_move() -> Result<Option<PathBuf>> {
    let Some(to) = pending_move() else {
        return Ok(None);
    };
    let from = data_dir();
    if same_dir(&from, &to) {
        // Also one cut short just after the new place was written down.
        let _ = std::fs::remove_file(to.join(MOVING));
        cancel_move();
        return Ok(Some(to));
    }
    let keep = kept();
    if let Err(e) = check_destination(&from, &to, &keep) {
        cancel_move();
        return Err(e);
    }
    let write_down = || -> Result<()> {
        // The new place (or forget the choice when it is the standard one).
        let file = location_file();
        if same_dir(&to, &standard_dir()) {
            if file.exists() {
                std::fs::remove_file(&file)?;
            }
            return Ok(());
        }
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Whole or not at all.
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, to.to_string_lossy().as_bytes())?;
        std::fs::rename(&tmp, &file)?;
        Ok(())
    };
    let rename = |a: &Path, b: &Path| std::fs::rename(a, b);
    let patience = Duration::from_secs(20);
    match move_data(&from, &to, &keep, &rename, patience, &write_down) {
        Ok(()) => {
            cancel_move();
            Ok(Some(to))
        }
        Err(e) => {
            if !half_moved(&from, &to) {
                cancel_move();
            }
            Err(e)
        }
    }
}

type Rename<'a> = &'a dyn Fn(&Path, &Path) -> std::io::Result<()>;

/// Move what is in `from` to `to`, then `write_down` the new place. On an error all of it is
/// put back; only if that fails as well is `to` left marked (`half_moved`).
fn move_data(
    from: &Path,
    to: &Path,
    keep: &[PathBuf],
    rename: Rename,
    patience: Duration,
    write_down: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let marker = to.join(MOVING);
    let made = !to.exists();
    let mut copied = Vec::new();
    let moved = (|| -> Result<()> {
        std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
        std::fs::write(&marker, to_text(from))
            .with_context(|| format!("writing to {}", to.display()))?;
        if from.exists() {
            let deadline = Instant::now() + patience;
            for path in contents(from, keep)? {
                let dest = to.join(path.file_name().unwrap_or_default());
                // Left by a move cut short while copying: the original is still whole.
                if dest.exists() {
                    remove(&dest).with_context(|| format!("removing {}", dest.display()))?;
                }
                if !move_entry(&path, &dest, rename, deadline)
                    .with_context(|| format!("moving {}", path.display()))?
                {
                    copied.push(path);
                }
            }
        }
        write_down().context("writing down the new place")
    })();
    let Err(why) = moved else {
        // From here on the data is in the new place: what cannot be removed is only left over.
        let _ = std::fs::remove_file(&marker);
        for path in copied {
            let _ = remove(&path);
        }
        return Ok(());
    };
    if marker.exists() {
        put_back(from, to, keep, rename, patience).map_err(|e| {
            anyhow!("{why:#}; and putting back what had moved failed as well: {e:#}")
        })?;
        std::fs::remove_file(&marker)?;
    }
    if made {
        // Only goes when nothing is in it.
        let _ = std::fs::remove_dir(to);
    }
    Err(why)
}

/// Undo a move that got part of the way: what is still in `from` was only copied (the copy
/// goes), the rest was renamed (and is renamed back).
fn put_back(
    from: &Path,
    to: &Path,
    keep: &[PathBuf],
    rename: Rename,
    patience: Duration,
) -> Result<()> {
    let deadline = Instant::now() + patience;
    for path in contents(to, keep)? {
        let home = from.join(path.file_name().unwrap_or_default());
        if home.exists() {
            remove(&path).with_context(|| format!("removing {}", path.display()))?;
        } else {
            retrying(deadline, || rename(&path, &home))
                .with_context(|| format!("moving {}", path.display()))?;
        }
    }
    Ok(())
}

fn to_text(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

fn remove(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// Try until it works, it is no use (another drive), or `deadline` has passed.
fn retrying(deadline: Instant, mut f: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    loop {
        match f() {
            Err(e)
                if e.kind() != std::io::ErrorKind::CrossesDevices && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(300));
            }
            done => return done,
        }
    }
}

/// The path as the system knows it; for one not there yet, its nearest folder that is.
fn real(p: &Path) -> PathBuf {
    if let Ok(r) = std::fs::canonicalize(p) {
        return r;
    }
    match (p.parent(), p.file_name()) {
        (Some(dir), Some(name)) => real(dir).join(name),
        _ => p.to_path_buf(),
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    norm(a) == norm(b)
}

/// Move a file or folder: renamed (true), or on another drive copied, the original left for
/// the caller to remove (false).
fn move_entry(from: &Path, to: &Path, rename: Rename, deadline: Instant) -> Result<bool> {
    match retrying(deadline, || rename(from, to)) {
        Ok(()) => return Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {}
        Err(e) => return Err(e.into()),
    }
    // Renamed to its own name, which changes nothing but fails while a closing PandEH still
    // has it open: a database is not copied while it is being written.
    retrying(deadline, || std::fs::rename(from, from))?;
    copy_all(from, to)?;
    Ok(false)
}

fn copy_all(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_all(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

/// The data folder's size in bytes (everything in it), for Settings.
pub fn size_of(dir: &Path) -> u64 {
    let mut total = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() => total += size_of(&e.path()),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{Error, ErrorKind};

    /// A data folder with a database, a log and thumbnails, and where it is to go.
    fn data() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("old"), tmp.path().join("new"));
        fs::create_dir_all(from.join("thumbs/ab")).unwrap();
        fs::write(from.join("library.db"), b"db").unwrap();
        fs::write(from.join("a.log"), b"log").unwrap();
        fs::write(from.join("thumbs/ab/x.webp"), b"thumb").unwrap();
        (tmp, from, to)
    }

    fn whole(dir: &Path) -> bool {
        let is = |f: &str, want: &[u8]| fs::read(dir.join(f)).is_ok_and(|b| b == want);
        is("library.db", b"db") && is("a.log", b"log") && is("thumbs/ab/x.webp", b"thumb")
    }

    fn other_drive(_: &Path, _: &Path) -> std::io::Result<()> {
        Err(Error::from(ErrorKind::CrossesDevices))
    }

    fn go(from: &Path, to: &Path, rename: Rename, write_down: Result<()>) -> Result<()> {
        let result = std::cell::RefCell::new(Some(write_down));
        move_data(from, to, &[], rename, Duration::ZERO, &|| {
            result.borrow_mut().take().unwrap()
        })
    }

    #[test]
    fn across_drives_it_is_copied_and_the_originals_go_last() {
        let (_tmp, from, to) = data();
        move_data(&from, &to, &[], &other_drive, Duration::ZERO, &|| {
            assert!(whole(&from) && whole(&to), "nothing gone before it counts");
            Ok(())
        })
        .unwrap();
        assert!(whole(&to) && !to.join(MOVING).exists());
        assert_eq!(fs::read_dir(&from).unwrap().count(), 0);
    }

    #[test]
    fn a_move_that_fails_part_way_is_put_back() {
        // The thumbnails cannot be moved, whatever has gone before them.
        let stuck = |a: &Path, b: &Path| {
            if a.ends_with("thumbs") {
                return Err(Error::from(ErrorKind::PermissionDenied));
            }
            fs::rename(a, b)
        };
        let (_tmp, from, to) = data();
        assert!(go(&from, &to, &stuck, Ok(())).is_err());
        assert!(whole(&from) && !to.exists());

        // All of it over, but the new place could not be written down: renamed or copied.
        let plain = |a: &Path, b: &Path| fs::rename(a, b);
        for rename in [&plain as Rename, &other_drive] {
            assert!(go(&from, &to, rename, Err(anyhow!("full"))).is_err());
            assert!(whole(&from) && !to.exists());
        }
    }

    #[test]
    fn a_move_cut_short_is_carried_on() {
        let (_tmp, from, to) = data();
        fs::create_dir_all(&to).unwrap();
        fs::write(to.join(MOVING), to_text(&from)).unwrap();
        // The database had been renamed over, the log only half copied.
        fs::rename(from.join("library.db"), to.join("library.db")).unwrap();
        fs::write(to.join("a.log"), b"l").unwrap();
        check_destination(&from, &to, &[]).unwrap();
        go(&from, &to, &|a, b| fs::rename(a, b), Ok(())).unwrap();
        assert!(whole(&to) && !half_moved(&from, &to));
    }

    #[test]
    fn a_move_that_can_be_neither_finished_nor_put_back_stays_marked() {
        let (_tmp, from, to) = data();
        // Nothing goes back.
        let one_way = |a: &Path, b: &Path| {
            if a.starts_with(&to) {
                return Err(Error::from(ErrorKind::PermissionDenied));
            }
            fs::rename(a, b)
        };
        assert!(go(&from, &to, &one_way, Err(anyhow!("full"))).is_err());
        assert!(half_moved(&from, &to), "so the next start carries on");
        go(&from, &to, &|a, b| fs::rename(a, b), Ok(())).unwrap();
        assert!(whole(&to));
    }

    #[test]
    fn only_an_empty_folder_outside_the_data_folder_will_do() {
        let (tmp, from, to) = data();
        check_destination(&from, &to, &[]).unwrap();
        assert!(check_destination(&from, &from.join("new"), &[]).is_err());
        assert!(check_destination(&from, &from.join("thumbs/new"), &[]).is_err());
        assert!(check_destination(&from, tmp.path(), &[]).is_err());
        fs::create_dir_all(&to).unwrap();
        check_destination(&from, &to, &[]).unwrap();
        fs::write(to.join("library.db"), b"another").unwrap();
        assert!(check_destination(&from, &to, &[]).is_err());
        // The notes PandEH keeps there do not count.
        check_destination(&from, &to, &[to.join("library.db")]).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_database_still_open_is_not_copied() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_tmp, from, to) = data();
        // Shared for reading and writing but not deleting, as SQLite opens it.
        let open = fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(from.join("library.db"))
            .unwrap();
        assert!(go(&from, &to, &other_drive, Ok(())).is_err());
        assert!(whole(&from) && !to.exists());
        drop(open);
        go(&from, &to, &other_drive, Ok(())).unwrap();
        assert!(whole(&to));
    }
}
