//! Runs an installed upscaler the way the reader does. Needs the program on PATH:
//! `PANDEH_UPSCALE_IMG=<picture> PANDEH_UPSCALE=waifu2x PANDEH_DATA=<empty dir> cargo test --release --test upscale_real -- --ignored --nocapture`

use pandeh_core::upscale::{self, Upscaler};

#[test]
#[ignore]
fn upscales_pages_of_odd_sizes() {
    let Some(path) = std::env::var_os("PANDEH_UPSCALE_IMG") else {
        return;
    };
    let u = Upscaler::from_id(&std::env::var("PANDEH_UPSCALE").unwrap_or_default());
    let src = pandeh_core::formats::decode(&std::fs::read(path).unwrap())
        .unwrap()
        .img;
    for (i, (w, h)) in [(1057u32, 1500u32), (800, 1138), (1280, 1807), (640, 905)]
        .into_iter()
        .enumerate()
    {
        let page = pandeh_core::decode::resize(src.clone(), w, h).unwrap();
        let t = std::time::Instant::now();
        let big = upscale::run(u, &format!("test{i}"), &page).unwrap();
        // Garbage tiles show as pixels far from the plain enlargement of the same page.
        let plain = pandeh_core::decode::resize(page, w * 2, h * 2).unwrap();
        let far = big
            .data
            .chunks(4)
            .zip(plain.data.chunks(4))
            .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 90))
            .count();
        println!(
            "{w}x{h}: {:.1?}, {far} of {} pixels far from a plain enlargement",
            t.elapsed(),
            w * 2 * h * 2
        );
        assert!(far < (w * h / 50) as usize, "garbage in the result");
    }
}
