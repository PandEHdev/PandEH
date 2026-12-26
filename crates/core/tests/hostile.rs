//! Files made to do harm: nothing is written outside the gallery, no more memory is taken
//! than a page needs, and the program goes on.

use pandeh_core::{decode, io, pack, scan};
use std::io::Write;
use std::path::Path;

fn zip_of(path: &Path, entries: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (n, b) in entries {
        z.start_file(*n, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b).unwrap();
    }
    z.finish().unwrap();
}

#[test]
fn unpacking_never_writes_outside_the_gallery() {
    let here = std::env::current_dir().unwrap();
    let drive = here.display().to_string().chars().next().unwrap();
    for bad in [
        // On Windows, a file in that drive's current folder: PandEH's own, most often.
        format!("{drive}:pandeh-test-escaped.txt"),
        format!("sub/{drive}:pandeh-test-escaped.txt"),
        "001.jpg:hidden".into(),
        "sub/.".into(),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        zip_of(&tmp.path().join("G.cbz"), &[("1.jpg", b"x"), (&bad, b"y")]);
        let result = pack::unpack(tmp.path(), "G.cbz");
        let out = here.join("pandeh-test-escaped.txt");
        let escaped = out.exists();
        let _ = std::fs::remove_file(out);
        assert!(!escaped, "{bad} was written outside");
        assert!(result.is_err(), "{bad}");
        // The archive is left as it was, and nothing else.
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1, "{bad}");
    }
    // One that only climbs is flattened into the folder, as before.
    let tmp = tempfile::tempdir().unwrap();
    zip_of(&tmp.path().join("G.cbz"), &[("../../up.jpg", b"x")]);
    pack::unpack(tmp.path(), "G.cbz").unwrap();
    assert!(tmp.path().join("G").join("up.jpg").exists());
}

#[test]
fn a_page_takes_the_memory_it_needs_not_what_the_archive_claims() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("G.cbz");
    zip_of(&path, &[("001.jpg", b"xxxx")]);
    // The unpacked size in the archive's directory.
    let mut b = std::fs::read(&path).unwrap();
    let at = b.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    b[at + 24..at + 28].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
    std::fs::write(&path, b).unwrap();
    let src = io::PageSource::new(tmp.path(), "G.cbz", scan::KIND_ARCHIVE, "001.jpg");
    if let Ok(page) = io::read_page(&src) {
        assert!(page.capacity() <= 64 << 20, "{} bytes", page.capacity());
    }
    // One that unpacks without end is given up on.
    assert!(io::read_at_most(&mut std::io::repeat(0), 10, 1 << 20).is_err());
    let all = io::read_at_most(&mut &[7u8; 100][..], 100, 100).unwrap();
    assert_eq!(all.len(), 100);
}

#[test]
fn a_picture_that_claims_a_huge_size_is_refused_at_once() {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0D".to_vec();
    let mut head = b"IHDR".to_vec();
    head.extend(60_000u32.to_be_bytes());
    head.extend(60_000u32.to_be_bytes());
    head.extend([8, 6, 0, 0, 0]);
    let mut crc = u32::MAX;
    for b in &head {
        crc ^= *b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 * (crc & 1));
        }
    }
    png.extend(&head);
    png.extend((!crc).to_be_bytes());
    png.extend(b"\0\0\0\0IDAT\x35\xAF\x06\x1E");
    let mut psd = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
    psd.extend(30_000u32.to_be_bytes());
    psd.extend(30_000u32.to_be_bytes());
    psd.extend([0, 8, 0, 3]);
    psd.extend([0; 40]);
    let mut gif = b"GIF89a\xFF\xFF\xFF\xFF\0\0\0".to_vec();
    gif.extend(b"\x2C\0\0\0\0\xFF\xFF\xFF\xFF\0\x02\0\x3B");
    let began = std::time::Instant::now();
    for (what, bytes) in [("png", &png), ("psd", &psd), ("gif", &gif)] {
        assert!(decode::decode(bytes).is_err(), "{what}");
    }
    assert!(!matches!(decode::decode_animation(&gif), Ok(Some(_))));
    assert!(began.elapsed().as_secs() < 5, "{:?}", began.elapsed());
}

#[test]
fn a_damaged_picture_is_an_error_not_a_crash() {
    // The PSD decoder panics on some of these; the thread that makes covers must live on.
    let mut psd = b"8BPS\0\x01\0\0\0\0\0\0\0\x03\0\0\0\x08\0\0\0\x08\0\x08\0\x03".to_vec();
    psd.extend([0; 40]);
    for n in 4..psd.len() {
        let _ = decode::decode(&psd[..n]);
    }
}
