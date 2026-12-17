//! What tells one PC from another, for DS Explorer's license (docs/design/license.md).
//!
//! WHY Windows' `MachineGuid`: it is made once when Windows is installed and stays until Windows is installed again, so a license
//! stays on the same PC across updates, a new drive letter or a changed network card. ReconX used `wmic`, which current Windows 11
//! no longer has, and an 8-letter MD5, which two PCs can share. A reinstalled Windows counts as a new PC: the license is moved to it
//! with "Remove this PC" or on the website.

/// Windows' own id of this installation, `HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid`; `None` when it cannot be read.
pub fn machine_guid() -> Option<String> {
    let key = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Cryptography").ok()?;
    let guid = key.get_string("MachineGuid").ok()?;
    let guid = guid.trim().to_ascii_lowercase();
    (!guid.is_empty()).then_some(guid)
}

/// The name the user gave this PC, shown in the list of a license's PCs.
pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME").ok().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "PC".to_string())
}

/// A value DS Explorer keeps under `HKCU\Software\DS Explorer\License`: the license's local record is kept there as well as in a
/// file, so deleting one of the two does not give a new trial (the earlier start of the two counts).
pub fn license_value(name: &str) -> Option<String> {
    windows_registry::CURRENT_USER.open(r"Software\DS Explorer\License").ok()?.get_string(name).ok()
}

pub fn set_license_value(name: &str, value: &str) -> bool {
    windows_registry::CURRENT_USER
        .create(r"Software\DS Explorer\License")
        .and_then(|k| k.set_string(name, value))
        .is_ok()
}
