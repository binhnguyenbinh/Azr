//! Windows toast capture for the notch.
//!
//! Windows exposes the notification history through WinRT
//! (`UserNotificationListener`). The listener needs a one-time user consent that
//! this account has already granted, and it works for unpackaged processes as
//! long as the app has been opened once. Polling is used instead of the
//! `NotificationChanged` event so no COM event handler has to outlive the thread.
use std::collections::HashSet;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use windows::UI::Notifications::Management::UserNotificationListener;
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds};

pub struct Toast {
    pub key: String,
    pub aumid: String,
    pub app: String,
    pub title: String,
    pub body: String,
    /// exe path when the app registered one, else empty
    pub exe: String,
}

pub struct Watch {
    pub toasts: Receiver<Toast>,
}

const POLL: Duration = Duration::from_millis(1200);

/// Image lookups want a filesystem path; notification metadata only carries the
/// app name, so the icon pack stem is used when the app is a packaged one.
fn exe_hint(aumid: &str) -> String {
    if aumid.is_empty() || aumid.contains('!') {
        return String::new();
    }
    let key = format!(r"Software\Classes\AppUserModelId\{aumid}");
    for root in [
        windows::Win32::System::Registry::HKEY_CURRENT_USER,
        windows::Win32::System::Registry::HKEY_LOCAL_MACHINE,
    ] {
        if let Some(uri) = reg_str(root, &key, "IconUri") {
            let path = uri.split(',').next().unwrap_or("").trim().to_string();
            if path.to_lowercase().ends_with(".exe") {
                return path;
            }
        }
    }
    String::new()
}

fn reg_str(
    root: windows::Win32::System::Registry::HKEY,
    path: &str,
    name: &str,
) -> Option<String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
    unsafe {
        let (p, n) = (HSTRING::from(path), HSTRING::from(name));
        let mut size = 0u32;
        RegGetValueW(root, &p, &n, RRF_RT_REG_SZ, None, None, Some(&mut size))
            .ok()
            .ok()?;
        let mut buf = vec![0u16; (size as usize).div_ceil(2).max(1)];
        RegGetValueW(
            root,
            &p,
            &n,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .ok()
        .ok()?;
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

/// GetResults fails while a WinRT operation is still pending; poll it the way
/// the shell does instead of pulling in a future runtime.
fn poll<T>(get: impl Fn() -> windows::core::Result<T>) -> windows::core::Result<T> {
    let mut left = 250;
    loop {
        match get() {
            Ok(v) => return Ok(v),
            Err(e) if left > 0 => {
                left -= 1;
                std::thread::sleep(Duration::from_millis(20));
                let _ = e;
            }
            Err(e) => return Err(e),
        }
    }
}

fn read(listener: &UserNotificationListener) -> windows::core::Result<Vec<Toast>> {
    unsafe {
        let op = listener.GetNotificationsAsync(NotificationKinds::Toast)?;
        let list = poll(|| op.GetResults())?;
        let mut out = Vec::new();
        for n in &list {
            let Ok(app) = n.AppInfo() else { continue };
            let aumid = app
                .AppUserModelId()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let name = match app.DisplayInfo().and_then(|d| d.DisplayName()) {
                Ok(s) => s.to_string(),
                Err(_) => aumid.clone(),
            };
            let mut texts: Vec<String> = Vec::new();
            if let Ok(visual) = n.Notification().and_then(|u| u.Visual()) {
                if let Ok(binding) =
                    visual.GetBinding(&KnownNotificationBindings::ToastGeneric().unwrap_or_default())
                {
                    if let Ok(items) = binding.GetTextElements() {
                        for t in &items {
                            if let Ok(s) = t.Text() {
                                let s = s.to_string();
                                if !s.is_empty() {
                                    texts.push(s);
                                }
                            }
                        }
                    }
                }
            }
            let id = n.Id().map(|i| i.to_string()).unwrap_or_default();
            let title = texts.first().cloned().unwrap_or_default();
            let body = texts.iter().skip(1).cloned().collect::<Vec<_>>().join("  ");
            out.push(Toast {
                key: format!("{aumid}#{id}"),
                exe: exe_hint(&aumid),
                aumid,
                app: name,
                title,
                body,
            });
        }
        Ok(out)
    }
}

pub fn spawn(notify: impl Fn() + Send + 'static) -> Watch {
    let (tx, rx) = channel::<Toast>();
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            );
        }
        let Ok(listener) = (unsafe { UserNotificationListener::Current() }) else {
            azr_platform::log::line("toast", "listener tidak tersedia");
            return;
        };
        if let Ok(op) = (unsafe { listener.RequestAccessAsync() }) {
            let _ = poll(|| unsafe { op.GetResults() });
        }
        // The first snapshot is the history; only later additions are new.
        let Ok(seen) = read(&listener) else {
            azr_platform::log::line("toast", "tidak bisa membaca riwayat");
            return;
        };
        let mut known: HashSet<String> = seen.iter().map(|t| t.key.clone()).collect();
        azr_platform::log::line("toast", &format!("pemantau mulai: {} riwayat", known.len()));
        loop {
            std::thread::sleep(POLL);
            let Ok(list) = read(&listener) else { continue };
            let mut fresh = Vec::new();
            for t in list {
                if known.insert(t.key.clone()) {
                    fresh.push(t);
                }
            }
            for t in fresh.into_iter().rev() {
                if tx.send(t).is_err() {
                    return;
                }
                notify();
            }
        }
    });
    Watch { toasts: rx }
}
