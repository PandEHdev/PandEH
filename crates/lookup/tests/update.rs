//! New versions of PandEH itself, against made-up answers and a made-up program.

use pandeh_lookup::update::{clean_up, install, latest, parse_version, Release};
use pandeh_lookup::{Response, Transport};
use std::io::Write;

struct Answers(u16, String);

impl Transport for Answers {
    fn get(&self, url: &str, cookie: Option<&str>) -> anyhow::Result<Response> {
        assert!(url.starts_with("https://api.github.com/repos/PandEHdev/PandEH/"));
        assert!(cookie.is_none(), "nothing of the user's goes along");
        Ok(Response {
            status: self.0,
            body: self.1.clone(),
            retry_after: None,
        })
    }
    fn post_json(&self, _: &str, _: &str, _: Option<&str>) -> anyhow::Result<Response> {
        unreachable!()
    }
}

fn answer(tag: &str, file: &str, digest: serde_json::Value) -> Answers {
    let body = serde_json::json!({
        "tag_name": tag, "draft": false, "prerelease": false,
        "body": "- **One**: better\n\n**SHA-256**\n\n```\nabc\n```\n",
        "assets": [
            {"name": "other.txt", "size": 1, "digest": "sha256:00", "browser_download_url": "https://example.com/other.txt"},
            // The address is not taken from here: this one leads elsewhere.
            {"name": file, "size": 123, "digest": digest, "browser_download_url": "https://example.com/evil.zip"},
        ],
    });
    Answers(200, body.to_string())
}

fn zip_with(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn release(zip: &[u8]) -> Release {
    Release {
        version: (9, 0, 0),
        notes: String::new(),
        size: zip.len() as u64,
        url: String::new(),
        sha256: pandeh_core::filehash::sha256(zip),
    }
}

#[test]
fn the_newest_release_is_read() {
    let sum = "ab".repeat(32);
    let good = serde_json::json!(format!("sha256:{sum}"));
    let r = latest(&answer(
        "v1.2.3",
        "PandEH-1.2.3-windows-x64.zip",
        good.clone(),
    ))
    .unwrap()
    .unwrap();
    assert_eq!((r.version, r.name().as_str()), ((1, 2, 3), "1.2.3"));
    assert_eq!(r.notes, "- **One**: better");
    assert_eq!(r.sha256, sum);
    assert_eq!(
        r.url,
        "https://github.com/PandEHdev/PandEH/releases/download/v1.2.3/PandEH-1.2.3-windows-x64.zip"
    );
    // Nothing for Windows in it, or no release at all.
    let none = latest(&answer("v1.2.3", "PandEH-1.2.3-source.zip", good.clone()));
    assert_eq!(none.unwrap(), None);
    assert_eq!(latest(&Answers(404, String::new())).unwrap(), None);
    // Without a checksum it is not offered, nor with a version that isn't one.
    for digest in [
        serde_json::Value::Null,
        serde_json::json!("md5:abcd"),
        serde_json::json!("sha256:short"),
    ] {
        assert!(latest(&answer("v1.2.3", "PandEH-1.2.3-windows-x64.zip", digest)).is_err());
    }
    assert!(latest(&answer("../../x", "x", good)).is_err());
    assert!(latest(&Answers(403, String::new())).is_err());
    assert!(latest(&Answers(200, "<html>".into())).is_err());
    assert!(parse_version("1.10.0") > parse_version("v1.9.9"));
}

#[test]
fn the_program_is_swapped_and_the_old_one_goes_once_the_new_one_runs() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("pandeh.exe");
    let old = dir.path().join("pandeh.exe.old");
    std::fs::write(&exe, b"MZ before").unwrap();
    std::fs::write(dir.path().join("README.md"), "someone's own").unwrap();
    let zip = zip_with(&[
        ("PandEH-9.0.0-windows-x64/README.md", b"new"),
        ("PandEH-9.0.0-windows-x64/pandeh.exe", b"MZ after"),
    ]);
    install(&release(&zip), &zip, &exe).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"MZ after");
    assert_eq!(std::fs::read(&old).unwrap(), b"MZ before");
    // Only the program: what else is in the folder may not be PandEH's.
    assert_eq!(
        std::fs::read(dir.path().join("README.md")).unwrap(),
        b"someone's own"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    // Again before a restart: the one put aside is replaced.
    install(&release(&zip), &zip, &exe).unwrap();
    clean_up(&exe);
    assert!(!old.exists() && exe.exists());
    clean_up(&exe);
}

#[test]
fn a_download_that_is_not_the_release_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("pandeh.exe");
    std::fs::write(&exe, b"MZ before").unwrap();
    let good = zip_with(&[("PandEH/pandeh.exe", b"MZ after")]);
    // Another file than GitHub lists; and zips that are listed but hold no program.
    let mut cases = vec![(release(b"something else"), good)];
    for files in [
        &[("PandEH/readme.txt", b"MZ" as &[u8])][..],
        &[("PandEH/pandeh.exe", b"<html>")],
        &[("../pandeh.exe/x", b"MZ")],
        &[("PandEH/sub/pandeh.exe", b"MZ")],
    ] {
        let z = zip_with(files);
        cases.push((release(&z), z));
    }
    cases.push((release(b"not a zip"), b"not a zip".to_vec()));
    for (r, zip) in cases {
        assert!(install(&r, &zip, &exe).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ before");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
