//! The installed font families, from DirectWrite.

use std::collections::BTreeSet;

use windows::core::{w, BOOL};
use windows::Win32::Graphics::DirectWrite::{DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED};

/// Sorted; empty when DirectWrite cannot list them.
pub fn installed() -> Vec<String> {
    families().map_or_else(|e| {
        tracing::warn!("could not list the installed fonts: {e}");
        Vec::new()
    }, |f| f.into_iter().collect())
}

fn families() -> windows::core::Result<BTreeSet<String>> {
    let mut families = BTreeSet::new();
    // SAFETY: plain DirectWrite calls; each name buffer has room for the length asked for, plus the NUL.
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut collection = None;
        factory.GetSystemFontCollection(&mut collection, false)?;
        let Some(collection) = collection else { return Ok(families) };
        for i in 0..collection.GetFontFamilyCount() {
            let names = collection.GetFontFamily(i)?.GetFamilyNames()?;
            let (mut index, mut found) = (0u32, BOOL::default());
            names.FindLocaleName(w!("en-us"), &mut index, &mut found)?;
            if !found.as_bool() {
                index = 0;
            }
            let mut name = vec![0u16; names.GetStringLength(index)? as usize + 1];
            names.GetString(index, &mut name)?;
            name.pop();
            families.insert(String::from_utf16_lossy(&name));
        }
    }
    Ok(families)
}
