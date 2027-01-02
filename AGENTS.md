# Working on PandEH

For anyone who contributes, and for the coding assistant they use, whichever it is.

PandEH is a local gallery manager and reader for downloaded E-Hentai galleries: Rust, egui,
SQLite. It is made and released for Windows only for now. Linux and macOS may come
later, so keep what is Windows-only behind `cfg(windows)`.
`README.md` says what it does, `BUILDING.md` how to build it, and `crates/app/assets/help.md`
(the in-app help) how each feature behaves.

## Where things are

| Path | What |
| --- | --- |
| `crates/core` | Database, scanner, decoding, caches, search, tools. No UI. |
| `crates/lookup` | Online lookup (one module a site), downloads, the companion's local server, AI check. |
| `crates/app` | The egui application. |
| `crates/cli` | `peh`: made-up libraries for tests and screenshots, benchmarks. |
| `companion/pandeh.user.js` | The browser userscript, built into the app. |

## Before you call a change done

```
cargo fmt --all
cargo clippy --workspace --all-targets
cargo test --workspace
```

All three are clean on `main`; keep them so. Then, where they apply:

- `node --check companion/pandeh.user.js` after changing the script, and raise its `@version`,
  or nobody's browser takes the update.
- `python scripts/third-party.py` after changing a dependency (a test fails otherwise).
- `help.md` when a feature behaves differently, and a line in `CHANGELOG.md`.
- Look at it, for anything drawn. This uses a made-up library:

  ```
  cargo run -p pandeh-tool -- showcase --out bench-data/showcase
  cargo run -p pandeh -- --data-dir bench-data/showcase/data --no-scan --window 1500x1000 --screenshot bench-data/out.png
  ```

Say what you could not check (a live site, another system) rather than implying it was.

## Rules

- **No real gallery data** in code, tests, docs, commit messages or issues: no titles, artists,
  gallery numbers or tokens, or links to real galleries. Invent them.
- **Never** put sign-ins, cookies, API keys, torrent trackers or passkeys in the log, an error
  message or a test. Tests make no network requests; they answer from a made-up `Transport`.
- **Don't run it on someone's own library** while developing: always pass `--data-dir`.
- **Files are the user's.** Nothing changes or deletes them except a tool they started.
  Galleries go through the delete queue, and changes are kept in the History
  (`history::change`, or `change_steps` for many) so they can be undone.
- **Survive being stopped halfway.** Write beside the file and rename into place
  (`platform::temp_beside`, `sync_file`); write the History entry before the change.
- **Database:** add a new entry at the end of `MIGRATIONS` in `crates/core/src/db.rs`. Never edit
  an existing one: it has already run on people's libraries.
- **Never block the window.** Network shares are slow, and libraries hold tens of thousands of
  galleries: use `App::job` or a worker, and `db::in_steps` for many changes.
- **Untrusted input:** archives, pictures, metadata files and web pages. Keep the limits and path
  checks, and add a case to `crates/core/tests/hostile.rs` when you touch them.
- **Be polite to the sites.** Keep the pacing and its minimums, don't work around bot checks, and
  don't add a request that spends a user's points or quota without them starting it. The one
  exception, Download newer versions by itself, is off until turned on, held to the limits set
  there, and has all its spending in `crates/lookup/src/newer.rs`: keep it there.
- **Follow E-Hentai** for tags, namespaces and colors. Decensored, uncensored and colorized
  editions are not the original: never duplicates or newer versions of it.

## Style

- Comments say why, in plain words. Match the code around you.
- American spelling everywhere: on screen, in the help, comments, names and commit messages.
- Labels, menus and settings never show key bindings; those go in the hover text (`KeyTip`).
- Lists of columns use `list_header` and `col_header`, so they resize alike everywhere.
- Something being tried out is an ordinary setting, off by default, with "(Experimental)" after
  its label.
- Keep a pull request to one thing, and say in it if an AI assistant helped. You are
  responsible for what you send: read it, and be able to explain it.
