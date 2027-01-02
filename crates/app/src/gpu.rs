//! Which graphics card draws the window (Settings → General → Graphics card, used from the
//! next start). The cards are listed by their own names.
//!
//! Drawing on one card while the monitor hangs off the other makes every frame be copied
//! across between them, which can cost more than the drawing itself: measured on a desktop
//! with the monitor on the dedicated card, a GIF playing in the reader used about 17% of
//! the two GPUs drawn on the integrated one, and 2% drawn on the dedicated one. So by
//! default the card driving the main monitor draws: the integrated one on most laptops
//! (no battery cost), the dedicated one on a desktop whose monitor is plugged into it.

use eframe::egui_wgpu::NativeAdapterSelectorMethod;
use eframe::wgpu;
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum Choice {
    /// The card the main monitor is plugged into.
    #[default]
    Auto,
    /// A card by its name (as the driver gives it).
    Named(String),
    /// Older settings: the first integrated or dedicated card.
    Integrated,
    Dedicated,
}

impl Choice {
    /// As saved: "auto", "name:<card>", or the older "integrated" / "dedicated".
    pub fn id(&self) -> String {
        match self {
            Choice::Auto => "auto".into(),
            Choice::Named(n) => format!("name:{n}"),
            Choice::Integrated => "integrated".into(),
            Choice::Dedicated => "dedicated".into(),
        }
    }

    pub fn from_id(s: &str) -> Choice {
        match s {
            "integrated" => Choice::Integrated,
            "dedicated" => Choice::Dedicated,
            s => s
                .strip_prefix("name:")
                .filter(|n| !n.is_empty())
                .map_or(Choice::Auto, |n| Choice::Named(n.to_string())),
        }
    }

    /// What the settings show: the card's name; for Automatic, the name of the card it
    /// stands for here.
    pub fn label(&self) -> String {
        match self {
            Choice::Auto => match primary_display_adapter() {
                Some(name) => format!("Automatic ({name}, the main monitor's)"),
                None => "Automatic (the main monitor's)".into(),
            },
            Choice::Named(n) => n.clone(),
            Choice::Integrated => card_of_kind(wgpu::DeviceType::IntegratedGpu)
                .unwrap_or_else(|| "Integrated graphics".into()),
            Choice::Dedicated => card_of_kind(wgpu::DeviceType::DiscreteGpu)
                .unwrap_or_else(|| "Dedicated graphics".into()),
        }
    }
}

/// Graphics memory is reserved in blocks, and a block stays as long as anything in it does.
/// By default they are 128 to 256 MB, made for games; smaller ones are given back sooner.
/// Measured with 4,900 covers after scrolling and reading: 670 MB reserved became 570, and
/// the scrolling and page times stayed the same.
pub fn small_blocks(setup: &mut eframe::egui_wgpu::WgpuSetupCreateNew) {
    let usual = setup.device_descriptor.clone();
    setup.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..usual(adapter)
    });
}

/// The setting as stored, read before the window opens.
pub fn saved_choice(data_dir: &std::path::Path) -> Choice {
    pandeh_core::db::open(&data_dir.join("library.db"))
        .ok()
        .and_then(|c| pandeh_core::db::get_setting(&c, "gpu"))
        .map_or(Choice::Auto, |s| Choice::from_id(&s))
}

/// The name of the graphics card driving the main (primary) monitor, as Windows calls it.
#[cfg(windows)]
pub fn primary_display_adapter() -> Option<String> {
    #[repr(C)]
    struct DisplayDevice {
        cb: u32,
        device_name: [u16; 32],
        device_string: [u16; 128],
        state_flags: u32,
        device_id: [u16; 128],
        device_key: [u16; 128],
    }
    #[link(name = "user32")]
    extern "system" {
        fn EnumDisplayDevicesW(
            device: *const u16,
            index: u32,
            out: *mut DisplayDevice,
            flags: u32,
        ) -> i32;
    }
    const PRIMARY_DEVICE: u32 = 0x4;
    for i in 0..32 {
        let mut d = DisplayDevice {
            cb: std::mem::size_of::<DisplayDevice>() as u32,
            device_name: [0; 32],
            device_string: [0; 128],
            state_flags: 0,
            device_id: [0; 128],
            device_key: [0; 128],
        };
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), i, &mut d, 0) } == 0 {
            break;
        }
        if d.state_flags & PRIMARY_DEVICE != 0 {
            let end = d
                .device_string
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(d.device_string.len());
            return Some(
                String::from_utf16_lossy(&d.device_string[..end])
                    .trim()
                    .to_string(),
            );
        }
    }
    None
}

#[cfg(not(windows))]
pub fn primary_display_adapter() -> Option<String> {
    None
}

/// The graphics cards found at start (real ones, not software renderers): (name, kind).
static CARDS: std::sync::OnceLock<Vec<(String, wgpu::DeviceType)>> = std::sync::OnceLock::new();

/// The cards to choose from, by name, in the order the system lists them.
pub fn cards() -> Vec<String> {
    CARDS
        .get()
        .map(|c| c.iter().map(|(n, _)| n.clone()).collect())
        .unwrap_or_default()
}

fn card_of_kind(kind: wgpu::DeviceType) -> Option<String> {
    CARDS
        .get()?
        .iter()
        .find(|(_, k)| *k == kind)
        .map(|(n, _)| n.clone())
}

fn real(info: &wgpu::AdapterInfo) -> bool {
    matches!(
        info.device_type,
        wgpu::DeviceType::IntegratedGpu | wgpu::DeviceType::DiscreteGpu
    )
}

/// The adapter to draw with: for Auto, the one whose name matches the main monitor's card;
/// a named card by its name; the older choices by kind. None leaves it to the fallback.
pub fn pick(adapters: &[wgpu::Adapter], choice: &Choice, display: Option<&str>) -> Option<usize> {
    let infos: Vec<wgpu::AdapterInfo> = adapters.iter().map(|a| a.get_info()).collect();
    let of_kind = |kind: wgpu::DeviceType| (0..infos.len()).find(|i| infos[*i].device_type == kind);
    let named = |want: &str| {
        let want = want.to_lowercase();
        (0..infos.len()).filter(|i| real(&infos[*i])).find(|i| {
            let name = infos[*i].name.to_lowercase();
            !name.is_empty() && (name == want || name.contains(&want) || want.contains(&name))
        })
    };
    match choice {
        Choice::Integrated => of_kind(wgpu::DeviceType::IntegratedGpu),
        Choice::Dedicated => of_kind(wgpu::DeviceType::DiscreteGpu),
        Choice::Named(n) => named(n),
        Choice::Auto => named(display?),
    }
}

/// The graphics card drawing the window, once chosen (Tools → Benchmark shows it).
static CHOSEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn chosen() -> Option<&'static str> {
    CHOSEN.get().map(String::as_str)
}

/// eframe's adapter selector for the choice; it falls back to the power preference given.
pub fn selector(choice: Choice, fallback: wgpu::PowerPreference) -> NativeAdapterSelectorMethod {
    let display = primary_display_adapter();
    Arc::new(
        move |adapters: &[wgpu::Adapter], surface: Option<&wgpu::Surface<'_>>| {
            let usable: Vec<wgpu::Adapter> = adapters
                .iter()
                .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
                .cloned()
                .collect();
            if usable.is_empty() {
                return Err("No graphics adapter can draw to this window".to_string());
            }
            // Remember every real card, once each, for the settings to list by name.
            let mut cards: Vec<(String, wgpu::DeviceType)> = Vec::new();
            for info in usable.iter().map(|a| a.get_info()).filter(real) {
                if !cards.iter().any(|(n, _)| *n == info.name) {
                    cards.push((info.name.clone(), info.device_type));
                }
            }
            let _ = CARDS.set(cards);
            let chosen = match pick(&usable, &choice, display.as_deref()) {
                Some(i) => usable[i].clone(),
                None => {
                    // As wgpu would: integrated first for low power, dedicated first otherwise.
                    let want = if fallback == wgpu::PowerPreference::HighPerformance {
                        wgpu::DeviceType::DiscreteGpu
                    } else {
                        wgpu::DeviceType::IntegratedGpu
                    };
                    usable
                        .iter()
                        .find(|a| a.get_info().device_type == want)
                        .unwrap_or(&usable[0])
                        .clone()
                }
            };
            let info = chosen.get_info();
            let _ = CHOSEN.set(format!(
                "{} ({:?}, {:?})",
                info.name, info.device_type, info.backend
            ));
            pandeh_core::log::info(
                "app",
                format!(
                    "Drawing with {} ({:?}); graphics card setting: {}{}",
                    info.name,
                    info.device_type,
                    choice.id(),
                    display
                        .as_deref()
                        .map(|d| format!(", main monitor on {d}"))
                        .unwrap_or_default()
                ),
            );
            Ok(chosen)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_saved_by_name_and_older_choices_still_read() {
        let named = Choice::Named("NVIDIA GeForce RTX 4070".into());
        assert_eq!(named.id(), "name:NVIDIA GeForce RTX 4070");
        assert_eq!(Choice::from_id(&named.id()), named);
        assert_eq!(named.label(), "NVIDIA GeForce RTX 4070");
        assert_eq!(Choice::from_id("auto"), Choice::Auto);
        assert_eq!(Choice::from_id("integrated"), Choice::Integrated);
        assert_eq!(Choice::from_id("dedicated"), Choice::Dedicated);
        assert_eq!(Choice::from_id("name:"), Choice::Auto);
        assert_eq!(Choice::from_id("something else"), Choice::Auto);
    }
}
