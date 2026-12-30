//! The notifications Windows is holding, for the dock's own list of them.
//! Every call waits on Windows, so make them away from a window's thread.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus as Access,
};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};

pub struct Notice {
    pub id: u32,
    pub app: String,
    /// The program's id, to open it with. Empty if Windows does not say.
    pub app_id: String,
    pub title: String,
    pub body: String,
    pub at: SystemTime,
}

fn listener() -> Option<UserNotificationListener> {
    let listener = UserNotificationListener::Current().ok()?;
    let mut access = listener.GetAccessStatus().ok()?;
    if access == Access::Unspecified {
        access = listener.RequestAccessAsync().ok()?.join().ok()?;
    }
    (access == Access::Allowed).then_some(listener)
}

/// Windows counts 100 ns steps from 1601.
fn moment(ticks: i64) -> SystemTime {
    const TO_1970: i64 = 116_444_736_000_000_000;
    let since = u64::try_from(ticks - TO_1970).unwrap_or(0);
    UNIX_EPOCH + Duration::from_nanos(since.saturating_mul(100))
}

fn read(held: &UserNotification) -> Option<Notice> {
    let info = held.AppInfo().ok();
    let text = |value: windows::core::Result<windows::core::HSTRING>| {
        value.map(|v| v.to_string_lossy()).unwrap_or_default()
    };
    let app = info
        .as_ref()
        .and_then(|i| i.DisplayInfo().ok())
        .map(|d| text(d.DisplayName()))
        .unwrap_or_default();
    let app_id = info
        .as_ref()
        .map(|i| text(i.AppUserModelId()))
        .unwrap_or_default();
    let mut lines = Vec::new();
    let binding = held
        .Notification()
        .and_then(|n| n.Visual())
        .and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric()?));
    if let Ok(elements) = binding.and_then(|b| b.GetTextElements()) {
        for element in elements {
            let line = text(element.Text());
            if !line.is_empty() {
                lines.push(line.replace(['\r', '\n'], " "));
            }
        }
    }
    let mut lines = lines.into_iter();
    Some(Notice {
        id: held.Id().ok()?,
        app,
        app_id,
        title: lines.next().unwrap_or_default(),
        body: lines.collect::<Vec<_>>().join(" "),
        at: moment(held.CreationTime().ok()?.universal_time),
    })
}

/// Newest first. `None` if Windows will not let them be read.
pub fn list() -> Option<Vec<Notice>> {
    let held = listener()?
        .GetNotificationsAsync(NotificationKinds::Toast)
        .ok()?
        .join()
        .ok()?;
    let mut notices: Vec<Notice> = held.into_iter().filter_map(|h| read(&h)).collect();
    notices.sort_by_key(|n| std::cmp::Reverse(n.at));
    Some(notices)
}

pub fn dismiss(id: u32) {
    if let Some(listener) = listener() {
        let _ = listener.RemoveNotification(id);
    }
}

pub fn clear() {
    if let Some(listener) = listener() {
        let _ = listener.ClearNotifications();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_time_becomes_ours() {
        assert_eq!(moment(116_444_736_000_000_000), UNIX_EPOCH);
        assert_eq!(
            moment(116_444_736_000_000_000 + 10_000_000),
            UNIX_EPOCH + Duration::from_secs(1)
        );
        assert_eq!(moment(0), UNIX_EPOCH);
    }
}
