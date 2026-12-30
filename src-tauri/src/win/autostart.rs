//! Login autostart: a value under the user's `Run` key whose presence is the setting.

use std::io::ErrorKind;

use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
use winreg::RegKey;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "Tiro";

pub fn is_enabled() -> bool {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN).and_then(|key| key.get_value::<String, _>(NAME)).is_ok()
}

/// Writes the value when `enabled`, starting this executable in the tray; otherwise removes it if it is there.
pub fn set_enabled(enabled: bool) -> std::io::Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    if enabled {
        let command = format!("\"{}\" --hidden", std::env::current_exe()?.display());
        return user.create_subkey(RUN)?.0.set_value(NAME, &command);
    }
    match user.open_subkey_with_flags(RUN, KEY_SET_VALUE).and_then(|key| key.delete_value(NAME)) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}
