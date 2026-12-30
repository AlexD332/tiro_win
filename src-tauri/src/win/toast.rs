//! Toast notifications with buttons. Windows shows a toast only for a registered application id, so `register`
//! runs at startup; the installer's Start menu shortcut carries the same id. Tested by hand.

use windows::core::{h, IInspectable, Interface, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    ToastActivatedEventArgs, ToastDismissalReason, ToastDismissedEventArgs, ToastNotification, ToastNotificationManager,
    ToastNotifier,
};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

/// The bundle identifier in tauri.conf.json.
const APP_ID: &str = "app.tiro";

/// Registers the application id, so toasts appear under Tiro's name however it was started.
pub fn register() {
    let registered = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(format!(r"Software\Classes\AppUserModelId\{APP_ID}"))
        .and_then(|(key, _)| key.set_value("DisplayName", &"Tiro"));
    if let Err(e) = registered {
        tracing::warn!("could not register for notifications: {e}");
    }
}

pub struct Toast {
    notifier: ToastNotifier,
    toast: ToastNotification,
}

impl Toast {
    pub fn hide(&self) {
        let _ = self.notifier.Hide(&self.toast);
    }
}

/// Shows a toast. `actions` are (id, label) pairs; `on_action` gets the id of the button pressed, and
/// `on_dismiss` runs when the user closes it. A `lasting` toast stays on screen until answered or closed.
pub fn show(
    title: &str,
    body: &str,
    actions: &[(&str, &str)],
    lasting: bool,
    on_action: impl Fn(String) + Send + 'static,
    on_dismiss: impl Fn() + Send + 'static,
) -> windows::core::Result<Toast> {
    let buttons: String = actions
        .iter()
        .map(|(id, label)| format!(r#"<action content="{}" arguments="{}"/>"#, escaped(label), escaped(id)))
        .collect();
    let scenario = if lasting { r#" scenario="reminder""# } else { "" };
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        r#"<toast{scenario}><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><actions>{buttons}</actions></toast>"#,
        escaped(title),
        escaped(body),
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(move |_, args| {
        let pressed = args.as_ref().and_then(|a| a.cast::<ToastActivatedEventArgs>().ok()).and_then(|a| a.Arguments().ok());
        // Empty when the toast's body was clicked.
        if let Some(action) = pressed.filter(|a| a != h!("")) {
            on_action(action.to_string_lossy());
        }
        Ok(())
    }))?;
    toast.Dismissed(&TypedEventHandler::<ToastNotification, ToastDismissedEventArgs>::new(move |_, args| {
        let reason = args.as_ref().and_then(|a| a.Reason().ok());
        if reason == Some(ToastDismissalReason::UserCanceled) {
            on_dismiss();
        }
        Ok(())
    }))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?;
    notifier.Show(&toast)?;
    Ok(Toast { notifier, toast })
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
