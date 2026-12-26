//! `peh`: command-line companion for PandEH — synthetic library
//! generator, scanner and benchmark.

mod bench;
mod showcase;
mod synth;

use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use pandeh_core::{db, scan};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "peh", about = "PandEH command-line tools")]
struct Cli {
    /// Index database (defaults to the app data folder).
    #[arg(long, global = true)]
    db: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Generate a synthetic library (<out>/library and <out>/inbox).
    Gen {
        #[arg(long)]
        out: PathBuf,
        /// Number of galleries.
        #[arg(short = 'n', long, default_value_t = 1000)]
        galleries: usize,
        /// Average pages per gallery.
        #[arg(short = 'm', long, default_value_t = 20)]
        pages: usize,
        /// Image size, e.g. 64x96 (tiny, for index benchmarks) or 1600x2300.
        #[arg(long, default_value = "64x96")]
        size: String,
        #[arg(long, default_value_t = 2)]
        inbox_pct: u32,
        #[arg(long, default_value_t = 0)]
        archive_pct: u32,
        #[arg(long, default_value_t = 0)]
        nested_pct: u32,
        #[arg(long, default_value_t = 1)]
        seed: u64,
        /// Make page 2 of every folder gallery an animated GIF.
        #[arg(long)]
        anim: bool,
    },
    /// Make a small made-up library for screenshots (<out>/library, <out>/inbox, <out>/data):
    /// generated landscapes, safe-for-work tags, ratings, collections and tag highlights.
    Showcase {
        #[arg(long)]
        out: PathBuf,
    },
    /// Manage library roots.
    Root {
        #[command(subcommand)]
        cmd: RootCmd,
    },
    /// Scan all roots into the index.
    Scan {
        /// Ignore stored modified times and list every folder.
        #[arg(long)]
        force: bool,
        #[arg(long, default_value_t = 8)]
        io_threads: usize,
    },
    /// Read or change the app's stored settings (for testing). Reading opens the
    /// database read-only; changing one needs an explicit --db, so the real
    /// library's database is never written by accident.
    Setting {
        #[command(subcommand)]
        cmd: SettingCmd,
    },
    /// Dupe Checker decisions (Not duplicates, Not versions, Mark as chapter, Use the newer
    /// one, Not doubled): list them and take them back, as Tools → Undo does. Changing
    /// anything needs an explicit --db.
    Undo {
        #[command(subcommand)]
        cmd: UndoCmd,
    },
    /// Run one SQL query on the database, opened read-only (it cannot change anything),
    /// and print the rows tab-separated. For looking into problems.
    Query { sql: String },
    /// Run SQL statements that change a database, for making test data. Needs an explicit
    /// --db: the app's own database is never written from here.
    Exec { sql: String },
    /// Benchmark against the spec's targets using a library at <data>
    /// (as produced by `gen`; any folder with `library` and optional `inbox`).
    Bench {
        #[arg(long)]
        data: PathBuf,
        /// Generate the synthetic library first if <data> is empty.
        #[arg(short = 'n', long, default_value_t = 25000)]
        galleries: usize,
        #[arg(short = 'm', long, default_value_t = 20)]
        pages: usize,
        #[arg(long, default_value = "64x96")]
        size: String,
        #[arg(long, default_value_t = 8)]
        io_threads: usize,
    },
}

#[derive(Subcommand)]
enum RootCmd {
    Add {
        name: String,
        path: PathBuf,
        /// Galleries in this root count as unread.
        #[arg(long)]
        inbox: bool,
    },
    List,
}

#[derive(Subcommand)]
enum UndoCmd {
    /// The latest decisions, newest first, with the number to undo them by.
    List {
        #[arg(default_value_t = 50)]
        limit: usize,
    },
    /// Take back decision <id> (a number from `undo list`).
    Run { id: i64 },
    /// Every pair never shown again (Not duplicates / Not versions / chapter), older ones too.
    Pairs,
    /// Pair galleries <a> and <b> again (numbers from `undo pairs`).
    Unpair { a: i64, b: i64 },
}

#[derive(Subcommand)]
enum SettingCmd {
    /// Every setting whose key contains <filter> (all of them without one).
    List {
        filter: Option<String>,
    },
    Get {
        key: String,
    },
    Set {
        key: String,
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    Delete {
        key: String,
    },
}

fn open_read_only(path: &std::path::Path) -> Result<rusqlite::Connection> {
    Ok(rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}

pub fn parse_size(s: &str) -> Result<(u32, u32)> {
    let Some((w, h)) = s.split_once(['x', 'X']) else {
        bail!("size must look like 64x96")
    };
    Ok((w.parse()?, h.parse()?))
}

pub fn print_report(r: &scan::ScanReport) {
    println!(
        "scan: {:.2?} — {} roots, {} folders listed, {} galleries seen, {} added, {} updated, {} moved, {} missing, {} restored",
        r.elapsed, r.roots_scanned, r.dirs_listed, r.galleries_seen, r.added, r.updated, r.moved, r.missing, r.restored
    );
    for name in &r.roots_offline {
        println!("  offline root: {name}");
    }
    for e in r.errors.iter().take(20) {
        println!("  error: {e}");
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let db_path = cli
        .db
        .clone()
        .unwrap_or_else(pandeh_core::paths::default_db_path);
    match cli.cmd {
        Cmd::Gen {
            out,
            galleries,
            pages,
            size,
            inbox_pct,
            archive_pct,
            nested_pct,
            seed,
            anim,
        } => {
            let (width, height) = parse_size(&size)?;
            let t = std::time::Instant::now();
            let (n, bytes) = synth::generate(&synth::GenOptions {
                out: out.clone(),
                galleries,
                pages,
                width,
                height,
                inbox_pct,
                archive_pct,
                nested_pct,
                seed,
                anim,
            })?;
            println!(
                "generated {n} galleries ({:.1} MB) in {:.1?} at {}",
                bytes as f64 / 1e6,
                t.elapsed(),
                out.display()
            );
        }
        Cmd::Showcase { out } => {
            if out.join("data").join("library.db").exists() {
                bail!(
                    "{} already holds a showcase library; remove it first",
                    out.display()
                );
            }
            let t = std::time::Instant::now();
            let n = showcase::build(&out)?;
            println!(
                "showcase: {n} galleries in {:.1?} at {} (data folder: {})",
                t.elapsed(),
                out.display(),
                out.join("data").display()
            );
        }
        Cmd::Root { cmd } => {
            let conn = db::open(&db_path)?;
            match cmd {
                RootCmd::Add { name, path, inbox } => {
                    let role = if inbox {
                        db::RootRole::Inbox
                    } else {
                        db::RootRole::Library
                    };
                    db::add_root(&conn, &name, &path.to_string_lossy(), role)?;
                    println!("added root {name}");
                }
                RootCmd::List => {
                    for r in db::list_roots(&conn)? {
                        println!("{}\t{}\t{}\t{}", r.id, r.name, r.role.as_str(), r.path);
                    }
                }
            }
        }
        Cmd::Scan { force, io_threads } => {
            let mut conn = db::open(&db_path)?;
            let progress = Arc::new(scan::ScanProgress::default());
            let report = scan::scan_all(
                &mut conn,
                &scan::ScanOptions {
                    io_threads,
                    force,
                    trust_listing: None,
                },
                &progress,
            )?;
            print_report(&report);
        }
        Cmd::Undo { cmd } => {
            let name = |conn: &rusqlite::Connection, id: i64| -> String {
                conn.query_row("SELECT folder_name FROM galleries WHERE id=?1", [id], |r| {
                    r.get::<_, String>(0)
                })
                .unwrap_or_else(|_| "(no longer in the library)".into())
            };
            match cmd {
                UndoCmd::List { limit } => {
                    for e in pandeh_core::history::list(&open_read_only(&db_path)?, limit)? {
                        let at = pandeh_core::log::stamp(e.at);
                        let state = match e.undone_at {
                            Some(_) => "undone",
                            None => "",
                        };
                        println!("{:>5}  {}  {:<7} {}", e.id, at.get(..16).unwrap_or(&at), state, e.summary);
                    }
                }
                UndoCmd::Pairs => {
                    let conn = open_read_only(&db_path)?;
                    for (a, b) in pandeh_core::history::ignored_pairs(&conn)? {
                        println!("{a:>6} {b:>6}  {}  /  {}", name(&conn, a), name(&conn, b));
                    }
                }
                _ if cli.db.is_none() => bail!("undoing needs an explicit --db (the app's own database is never written from here unless you name it)"),
                UndoCmd::Run { id } => println!("{}", pandeh_core::history::undo(&mut db::open(&db_path)?, id)?),
                UndoCmd::Unpair { a, b } => {
                    let conn = db::open(&db_path)?;
                    if pandeh_core::history::unignore(&conn, a, b)? {
                        println!("Paired again: {}  /  {}", name(&conn, a), name(&conn, b));
                    } else {
                        bail!("{a} and {b} were not a pair never shown again");
                    }
                }
            }
        }
        Cmd::Setting { cmd } => match cmd {
            SettingCmd::List { filter } => {
                let conn = open_read_only(&db_path)?;
                let mut q = conn.prepare(
                    "SELECT key, value FROM settings WHERE instr(key, ?1) > 0 ORDER BY key",
                )?;
                let rows = q.query_map([filter.unwrap_or_default()], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (k, v) = row?;
                    println!("{k}\t{v}");
                }
            }
            SettingCmd::Get { key } => match db::get_setting(&open_read_only(&db_path)?, &key) {
                Some(v) => println!("{v}"),
                None => bail!("no setting {key}"),
            },
            SettingCmd::Set { .. } | SettingCmd::Delete { .. } if cli.db.is_none() => {
                bail!("changing a setting needs an explicit --db (the app's own database is never written from here)")
            }
            SettingCmd::Set { key, value } => {
                db::set_setting(&db::open(&db_path)?, &key, &value)?;
                println!("{key} = {value}");
            }
            SettingCmd::Delete { key } => {
                db::open(&db_path)?.execute("DELETE FROM settings WHERE key=?1", [&key])?;
                println!("deleted {key}");
            }
        },
        Cmd::Exec { sql } => {
            if cli.db.is_none() {
                bail!("exec needs an explicit --db (the app's own database is never written from here)");
            }
            db::open(&db_path)?.execute_batch(&sql)?;
            println!("done");
        }
        Cmd::Query { sql } => {
            let conn = open_read_only(&db_path)?;
            let mut q = conn.prepare(&sql)?;
            let n = q.column_count();
            println!(
                "{}",
                (0..n)
                    .map(|i| q.column_name(i).unwrap_or("?").to_string())
                    .collect::<Vec<_>>()
                    .join("\t")
            );
            let mut rows = q.query([])?;
            while let Some(row) = rows.next()? {
                let cells: Vec<String> = (0..n)
                    .map(|i| match row.get_ref(i) {
                        Ok(rusqlite::types::ValueRef::Null) => "NULL".to_string(),
                        Ok(rusqlite::types::ValueRef::Integer(v)) => v.to_string(),
                        Ok(rusqlite::types::ValueRef::Real(v)) => v.to_string(),
                        Ok(rusqlite::types::ValueRef::Text(t)) => {
                            String::from_utf8_lossy(t).replace(['\t', '\n'], " ")
                        }
                        Ok(rusqlite::types::ValueRef::Blob(b)) => format!("<{} bytes>", b.len()),
                        Err(_) => "?".to_string(),
                    })
                    .collect();
                println!("{}", cells.join("\t"));
            }
        }
        Cmd::Bench {
            data,
            galleries,
            pages,
            size,
            io_threads,
        } => {
            bench::run(&bench::BenchOptions {
                data,
                galleries,
                pages,
                size: parse_size(&size)?,
                io_threads,
                db: cli.db,
            })?;
        }
    }
    Ok(())
}
