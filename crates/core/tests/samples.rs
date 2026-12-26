//! Decodes every image in a folder of real-world samples, for formats with no
//! encoder here to make test files (AVIF and HEIC). Not run by default:
//!
//!   set PANDEH_SAMPLES=C:\path\to\samples
//!   cargo test -p pandeh-core --test samples -- --ignored --nocapture

#[test]
#[ignore]
fn decodes_sample_folder() {
    let dir =
        std::env::var("PANDEH_SAMPLES").expect("PANDEH_SAMPLES names a folder of sample images");
    let mut count = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let bytes = std::fs::read(&path).unwrap();
        let t = std::time::Instant::now();
        let d = pandeh_core::formats::decode(&bytes)
            .unwrap_or_else(|e| panic!("{}: {e:#}", path.display()));
        println!(
            "{}: {} {}x{} in {:?}",
            path.display(),
            d.format.name(),
            d.img.w,
            d.img.h,
            t.elapsed()
        );
        assert!(
            d.img.w > 0
                && d.img.h > 0
                && !d.damaged
                && d.img.data.len() == d.img.w as usize * d.img.h as usize * 4
        );
        // Not a blank picture: some pixels differ from the first.
        assert!(
            d.img
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p != &d.img.data[..4]),
            "{}",
            path.display()
        );
        count += 1;
    }
    assert!(count > 0);
}
