//! The Wi-Fi networks in reach, and joining one. Calls can take a moment, so
//! make them away from a window's thread.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::core::{GUID, PCWSTR};

const CONNECTED: u32 = 1;
const HAS_PROFILE: u32 = 2;
/// A profile for this user alone, which needs no administrator.
const FOR_THIS_USER: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    Open,
    /// A shared password, WPA2 or the newer WPA3.
    Password {
        newer: bool,
    },
    /// Work and school sign-ins, and older kinds: Windows' page handles them.
    Other,
}

#[derive(Clone, Debug)]
pub struct Network {
    ssid: Vec<u8>,
    pub name: String,
    /// 0 to 100.
    pub signal: u32,
    pub security: Security,
    /// The saved settings for it, if it was joined before.
    pub profile: Option<String>,
    pub connected: bool,
}

struct Adapter {
    handle: HANDLE,
    id: GUID,
}

impl Adapter {
    fn open() -> Option<Self> {
        let mut handle = HANDLE::default();
        let mut version = 0;
        // SAFETY: room for both answers.
        if unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) } != 0 {
            return None;
        }
        let mut adapter = Self {
            handle,
            id: GUID::default(),
        };
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = null_mut();
        // SAFETY: the list is read within its count and then freed.
        unsafe {
            if WlanEnumInterfaces(handle, None, &mut list) != 0 {
                return None;
            }
            let first = ((*list).dwNumberOfItems > 0).then(|| (*list).InterfaceInfo[0]);
            WlanFreeMemory(list as *const c_void);
            adapter.id = first?.InterfaceGuid;
        }
        Some(adapter)
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        // SAFETY: the handle opened above.
        unsafe { WlanCloseHandle(self.handle, None) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn read(entry: &WLAN_AVAILABLE_NETWORK) -> Option<Network> {
    let length = (entry.dot11Ssid.uSSIDLength as usize).min(32);
    let ssid = entry.dot11Ssid.ucSSID[..length].to_vec();
    if ssid.is_empty() {
        return None;
    }
    let security = if !entry.bSecurityEnabled.as_bool() {
        Security::Open
    } else {
        match entry.dot11DefaultAuthAlgorithm {
            DOT11_AUTH_ALGO_RSNA_PSK => Security::Password { newer: false },
            DOT11_AUTH_ALGO_WPA3_SAE => Security::Password { newer: true },
            _ => Security::Other,
        }
    };
    let end = entry.strProfileName.iter().position(|&c| c == 0);
    let profile = String::from_utf16_lossy(&entry.strProfileName[..end.unwrap_or(256)]);
    Some(Network {
        name: String::from_utf8_lossy(&ssid).into_owned(),
        ssid,
        signal: entry.wlanSignalQuality,
        security,
        profile: (entry.dwFlags & HAS_PROFILE != 0).then_some(profile),
        connected: entry.dwFlags & CONNECTED != 0,
    })
}

/// One entry for each name, the connected one first, then by signal. Windows
/// lists a network once for each saved setting and again without.
fn tidy(found: Vec<Network>) -> Vec<Network> {
    let mut kept: Vec<Network> = Vec::new();
    for network in found {
        match kept.iter_mut().find(|k| k.ssid == network.ssid) {
            Some(held) => {
                held.signal = held.signal.max(network.signal);
                held.connected |= network.connected;
                if held.profile.is_none() {
                    held.profile = network.profile;
                }
            }
            None => kept.push(network),
        }
    }
    kept.sort_by_key(|n| (!n.connected, std::cmp::Reverse(n.signal)));
    kept
}

/// `None` if there is no Wi-Fi adapter or Windows will not say.
pub fn list() -> Option<Vec<Network>> {
    let adapter = Adapter::open()?;
    let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = null_mut();
    // SAFETY: the entries follow the header, as many as it says; freed after.
    let found = unsafe {
        if WlanGetAvailableNetworkList(adapter.handle, &adapter.id, 0, None, &mut list) != 0 {
            return None;
        }
        let count = (*list).dwNumberOfItems as usize;
        let first = (&raw const (*list).Network).cast::<WLAN_AVAILABLE_NETWORK>();
        let found = std::slice::from_raw_parts(first, count)
            .iter()
            .filter_map(read)
            .collect();
        WlanFreeMemory(list as *const c_void);
        found
    };
    Some(tidy(found))
}

/// Asks the adapter to look again; the answers show up a few seconds later.
pub fn scan() {
    if let Some(adapter) = Adapter::open() {
        // SAFETY: a live handle and adapter.
        unsafe { WlanScan(adapter.handle, &adapter.id, None, None, None) };
    }
}

fn connect_profile(adapter: &Adapter, profile: &str) -> bool {
    let profile = wide(profile);
    let parameters = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(profile.as_ptr()),
        dot11BssType: dot11_BSS_type_any,
        ..Default::default()
    };
    // SAFETY: the name outlives the call, which copies what it needs.
    unsafe { WlanConnect(adapter.handle, &adapter.id, &parameters, None) == 0 }
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The settings Windows saves for a network.
fn profile_text(network: &Network, password: &str) -> String {
    let name = escaped(&network.name);
    let hex: String = network.ssid.iter().map(|b| format!("{b:02X}")).collect();
    let (authentication, encryption) = match network.security {
        Security::Password { newer: false } => ("WPA2PSK", "AES"),
        Security::Password { newer: true } => ("WPA3SAE", "AES"),
        _ => ("open", "none"),
    };
    let key = match network.security {
        Security::Password { .. } => format!(
            "<sharedKey><keyType>passPhrase</keyType><protected>false</protected>\
             <keyMaterial>{}</keyMaterial></sharedKey>",
            escaped(password)
        ),
        _ => String::new(),
    };
    format!(
        "<?xml version=\"1.0\"?>\
         <WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name}</name>\
         <SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>auto</connectionMode>\
         <MSM><security><authEncryption><authentication>{authentication}</authentication>\
         <encryption>{encryption}</encryption><useOneX>false</useOneX></authEncryption>\
         {key}</security></MSM></WLANProfile>"
    )
}

/// Joins with the saved settings, or saves new ones from `password` first.
/// True only means Windows began; `list` shows whether it got there.
pub fn connect(network: &Network, password: &str) -> bool {
    let Some(adapter) = Adapter::open() else {
        return false;
    };
    if let Some(profile) = &network.profile {
        return connect_profile(&adapter, profile);
    }
    let text = wide(&profile_text(network, password));
    let mut reason = 0;
    // SAFETY: the text is null terminated and outlives the call. Nothing saved
    // is written over.
    let saved = unsafe {
        WlanSetProfile(
            adapter.handle,
            &adapter.id,
            FOR_THIS_USER,
            PCWSTR(text.as_ptr()),
            PCWSTR::null(),
            false,
            None,
            &mut reason,
        )
    };
    saved == 0 && connect_profile(&adapter, &network.name)
}

/// Removes saved settings, so that a wrong password is asked for again.
pub fn forget(profile: &str) {
    if let Some(adapter) = Adapter::open() {
        let profile = wide(profile);
        // SAFETY: a null terminated name.
        unsafe {
            WlanDeleteProfile(adapter.handle, &adapter.id, PCWSTR(profile.as_ptr()), None);
        }
    }
}

pub fn disconnect() {
    if let Some(adapter) = Adapter::open() {
        // SAFETY: a live handle and adapter.
        unsafe { WlanDisconnect(adapter.handle, &adapter.id, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(name: &str, signal: u32, connected: bool) -> Network {
        Network {
            ssid: name.as_bytes().to_vec(),
            name: name.into(),
            signal,
            security: Security::Password { newer: false },
            profile: None,
            connected,
        }
    }

    #[test]
    fn one_line_each_with_the_connected_one_first() {
        let mut saved = network("home", 40, false);
        saved.profile = Some("home".into());
        let found = tidy(vec![
            network("cafe", 90, false),
            network("home", 60, true),
            saved,
        ]);
        let names: Vec<&str> = found.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["home", "cafe"]);
        assert_eq!((found[0].signal, found[0].profile.is_some()), (60, true));
    }

    #[test]
    fn saved_settings_cannot_be_broken_out_of() {
        let text = profile_text(&network("a<b&\"c", 1, false), "</keyMaterial>&");
        assert!(text.contains("<name>a&lt;b&amp;&quot;c</name>"));
        assert!(text.contains("<keyMaterial>&lt;/keyMaterial&gt;&amp;</keyMaterial>"));
        assert!(text.contains("<hex>613C62262263</hex>"));
    }
}
