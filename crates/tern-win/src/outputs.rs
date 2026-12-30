//! The speakers and headphones sound can go to, and choosing between them.

use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, ERole, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::{GUID, HRESULT, IUnknown, PCWSTR, PWSTR, interface};

use crate::wide;

pub struct Output {
    pub id: String,
    pub name: String,
    pub current: bool,
}

/// What Windows' own Sound settings use. It is not documented, but has kept
/// this shape since Windows 7. Only `set_default_endpoint` is called; the rest
/// hold their places in the table.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    unsafe fn get_mix_format(&self) -> HRESULT;
    unsafe fn get_device_format(&self) -> HRESULT;
    unsafe fn reset_device_format(&self) -> HRESULT;
    unsafe fn set_device_format(&self) -> HRESULT;
    unsafe fn get_processing_period(&self) -> HRESULT;
    unsafe fn set_processing_period(&self) -> HRESULT;
    unsafe fn get_share_mode(&self) -> HRESULT;
    unsafe fn set_share_mode(&self) -> HRESULT;
    unsafe fn get_property_value(&self) -> HRESULT;
    unsafe fn set_property_value(&self) -> HRESULT;
    unsafe fn set_default_endpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
}

const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// Takes a string Windows allocated, and frees it.
///
/// # Safety
/// `text` must be a live string from the COM allocator.
unsafe fn taken(text: PWSTR) -> String {
    // SAFETY: the caller's promise; not used after being freed.
    unsafe {
        let owned = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0 as *const c_void));
        owned
    }
}

fn id_of(device: &IMMDevice) -> Option<String> {
    // SAFETY: the string is ours to free.
    unsafe { device.GetId().ok().map(|id| taken(id)) }
}

fn name_of(device: &IMMDevice) -> Option<String> {
    // SAFETY: reading a property of a live device.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let value = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        PropVariantToStringAlloc(&value).ok().map(|n| taken(n))
    }
}

/// Those switched on and plugged in.
pub fn list() -> Vec<Output> {
    // SAFETY: COM is initialised by `apps::start`.
    let found = || unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let current = devices
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| id_of(&d));
        let all = devices
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .ok()?;
        let mut outputs = Vec::new();
        for n in 0..all.GetCount().ok()? {
            let device = all.Item(n).ok()?;
            let (Some(id), Some(name)) = (id_of(&device), name_of(&device)) else {
                continue;
            };
            let current = current.as_deref() == Some(id.as_str());
            outputs.push(Output { id, name, current });
        }
        Some(outputs)
    };
    found().unwrap_or_default()
}

/// Sends all sound to this one.
pub fn choose(id: &str) -> bool {
    let id = wide(Path::new(id));
    // SAFETY: a null terminated id that outlives the calls.
    unsafe {
        let policy: windows::core::Result<IPolicyConfig> =
            CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL);
        let Ok(policy) = policy else {
            return false;
        };
        [eConsole, eMultimedia, eCommunications]
            .into_iter()
            .all(|role| {
                policy
                    .set_default_endpoint(PCWSTR(id.as_ptr()), role)
                    .is_ok()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_output_at_most_is_current() {
        crate::apps::start();
        assert!(list().iter().filter(|o| o.current).count() <= 1);
    }
}
