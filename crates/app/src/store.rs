//! Background database worker: owns its own connection and runs queries and
//! writes off the UI thread, so a busy writer (a scan) can never stall a frame.

use anyhow::Result;
use pandeh_core::rusqlite::Connection;
use std::path::PathBuf;
use std::sync::mpsc;

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

pub struct DbWorker {
    tx: mpsc::Sender<Job>,
    /// Number of the newest list request; older ones still waiting are skipped.
    pub newest_list: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl DbWorker {
    pub fn new(db_path: PathBuf) -> Result<Self> {
        let mut conn = pandeh_core::db::open(&db_path)?;
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("db-worker".into())
            .spawn(move || {
                for job in rx {
                    job(&mut conn);
                }
            })?;
        Ok(DbWorker {
            tx,
            newest_list: Default::default(),
        })
    }

    pub fn run(&self, f: impl FnOnce(&mut Connection) + Send + 'static) {
        let _ = self.tx.send(Box::new(f));
    }
}

/// A long job (a Tools check, the statistics) on a thread of its own with its own
/// connection, so the worker stays free for the library list and everything else.
/// The connection is opened here, so an error comes back before anything runs.
pub fn own_thread(
    db_path: &std::path::Path,
    name: &str,
    f: impl FnOnce(&mut Connection) + Send + 'static,
) -> Result<()> {
    let mut conn = pandeh_core::db::open(db_path)?;
    std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || f(&mut conn))?;
    Ok(())
}
