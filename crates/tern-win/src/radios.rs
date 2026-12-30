//! Turning Wi-Fi and Bluetooth on and off. Every call waits on Windows, so make
//! them away from a window's thread.

use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wifi,
    Bluetooth,
}

fn radios(kind: Kind) -> Vec<Radio> {
    let wanted = match kind {
        Kind::Wifi => RadioKind::WiFi,
        Kind::Bluetooth => RadioKind::Bluetooth,
    };
    let all = Radio::GetRadiosAsync().and_then(|a| a.join());
    let Ok(all) = all else {
        return Vec::new();
    };
    all.into_iter().filter(|r| r.Kind() == Ok(wanted)).collect()
}

/// Whether it is on, or `None` if this PC has none.
pub fn is_on(kind: Kind) -> Option<bool> {
    let found = radios(kind);
    (!found.is_empty()).then(|| found.iter().any(|r| r.State() == Ok(RadioState::On)))
}

/// Returns false if Windows refused.
pub fn set(kind: Kind, on: bool) -> bool {
    let allowed = Radio::RequestAccessAsync().and_then(|a| a.join());
    if allowed != Ok(RadioAccessStatus::Allowed) {
        return false;
    }
    let state = if on { RadioState::On } else { RadioState::Off };
    radios(kind)
        .iter()
        .all(|r| r.SetStateAsync(state).and_then(|a| a.join()) == Ok(RadioAccessStatus::Allowed))
}
