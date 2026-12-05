//! One font fallback chain for the desktop UI (egui) and the SteamVR panels
//! (ab_glyph): Inter for text, the Nerd Font for icons, then the Windows
//! system fonts that cover what VRChat names and statuses actually use —
//! Japanese, Chinese, Korean, Thai, Indic, symbols, emoji.
//!
//! System fonts are memory-mapped, not read: the CJK files alone are ~50 MB
//! and only the glyphs that get drawn are ever paged in.

use eframe::egui;
use once_cell::sync::Lazy;

pub struct Face {
    pub name: &'static str,
    pub data: &'static [u8],
    /// Face index inside a .ttc collection.
    pub index: u32,
}

/// Windows fonts in fallback order (file, index). Missing files are skipped.
const SYSTEM: [(&str, u32); 17] = [
    ("segoeui.ttf", 0),   // Latin extended, Greek, Cyrillic, Arabic, Hebrew
    ("seguisym.ttf", 0),  // symbols, arrows, box drawing, dingbats, braille
    ("YuGothM.ttc", 0),   // Japanese
    ("msyh.ttc", 0),      // Chinese
    ("malgun.ttf", 0),    // Korean
    ("LeelawUI.ttf", 0),  // Thai, Lao, Khmer
    ("Nirmala.ttc", 0),   // Devanagari and other Indic scripts
    ("ebrima.ttf", 0),    // Ethiopic, N'Ko, Tifinagh
    ("mmrtext.ttf", 0),   // Myanmar
    ("gadugi.ttf", 0),    // Cherokee, Canadian syllabics
    ("himalaya.ttf", 0),  // Tibetan
    ("javatext.ttf", 0),  // Javanese
    ("msyi.ttf", 0),      // Yi (the ꒰ ꒱ brackets in kaomoji names)
    ("sylfaen.ttf", 0),   // Armenian, Georgian
    ("monbaiti.ttf", 0),  // Mongolian
    ("seguihis.ttf", 0),  // historic scripts (runic, gothic…)
    ("seguiemj.ttf", 0),  // emoji (monochrome outlines)
];

/// The full chain, loaded once: Inter, Nerd Font, then system fonts.
pub static CHAIN: Lazy<Vec<Face>> = Lazy::new(|| {
    let leak = |v: Vec<u8>| -> &'static [u8] { Box::leak(v.into_boxed_slice()) };
    let mut chain = vec![
        Face {
            name: "inter",
            data: leak(crate::assets::read_asset("fonts/extras/ttf/Inter-Regular.ttf", crate::assets::INTER_TTF)),
            index: 0,
        },
        Face {
            name: "nerd",
            data: leak(crate::assets::read_asset("fonts/FiraCodeNerdFont-Regular.ttf", crate::assets::NERD_TTF)),
            index: 0,
        },
    ];
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("Fonts");
    for (file, index) in SYSTEM {
        match map_file(&dir.join(file)) {
            Some(data) if ab_glyph::FontRef::try_from_slice_and_index(data, index).is_ok() => {
                chain.push(Face { name: file, data, index });
            }
            _ => println!("[fonts] {file} not available"),
        }
    }
    println!("[fonts] {} fonts in the fallback chain", chain.len());
    chain
});

/// Read-only memory map of `path` that lives for the rest of the process.
fn map_file(path: &std::path::Path) -> Option<&'static [u8]> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, GetFileSizeEx, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING,
    };
    use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, PAGE_READONLY};

    let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
    unsafe {
        let file = CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()?;
        let mut size = 0i64;
        let sized = GetFileSizeEx(file, &mut size).is_ok() && size > 0;
        let mapping = if sized { CreateFileMappingW(file, None, PAGE_READONLY, 0, 0, PCWSTR::null()).ok() } else { None };
        // The mapping keeps the file open; the handles aren't needed after.
        let _ = CloseHandle(file);
        let mapping = mapping?;
        let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
        let _ = CloseHandle(mapping);
        if view.Value.is_null() {
            return None;
        }
        // The view is never unmapped, so the slice is valid for 'static.
        Some(std::slice::from_raw_parts(view.Value as *const u8, size as usize))
    }
}

/// egui font setup: Inter first, egui's defaults, then the rest of the chain
/// as fallbacks for both families.
pub fn egui_definitions() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    for face in CHAIN.iter() {
        let mut data = egui::FontData::from_static(face.data);
        data.index = face.index;
        fonts.font_data.insert(face.name.to_owned(), data);
    }
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let list = fonts.families.entry(family.clone()).or_default();
        if family == egui::FontFamily::Proportional {
            list.insert(0, "inter".to_owned());
        } else {
            list.push("inter".to_owned());
        }
        list.extend(CHAIN.iter().skip(1).map(|f| f.name.to_owned()));
    }
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;
    use ab_glyph::Font;

    /// The characters that used to render as boxes all resolve to a font.
    #[test]
    fn covers_common_vrchat_scripts() {
        let faces: Vec<_> = CHAIN
            .iter()
            .map(|f| ab_glyph::FontRef::try_from_slice_and_index(f.data, f.index).unwrap())
            .collect();
        for ch in "あア漢字한국어ไทยहिन्दीЖΩ†★♡☆✿ツ┊꒰꒱ʚɞ😊🎵".chars() {
            assert!(faces.iter().any(|f| f.glyph_id(ch).0 != 0), "no font has {ch:?} (U+{:04X})", ch as u32);
        }
    }
}
