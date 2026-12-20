//! Windows: which driver has a USB device or one function of it, and changing
//! that to the WinUSB driver that is part of Windows, or back. It does what
//! Device Manager does under "Let me pick from a list > Universal Serial Bus
//! devices > WinUsb Device", so it needs no INF file and no certificate.
//!
//! A device is restarted on its new driver only if no process has it open.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Child, CM_Get_Device_IDW, CM_Get_Sibling, CR_SUCCESS, DI_ENUMSINGLEINF,
    DI_FLAGSEX_ALLOWEXCLUDEDDRVS, DICS_FLAG_GLOBAL, DICS_PROPCHANGE, DIF_PROPERTYCHANGE,
    DIIRFLAG_FORCE_INF, DIREG_DEV, DiInstallDevice, HDEVINFO, SETUP_DI_REGISTRY_PROPERTY,
    SP_CLASSINSTALL_HEADER, SP_DEVINFO_DATA, SP_DEVINSTALL_PARAMS_W, SP_DRVINFO_DATA_V2_W,
    SP_DRVINFO_DETAIL_DATA_W, SP_PROPCHANGE_PARAMS, SPDIT_CLASSDRIVER, SPDRP_CLASSGUID,
    SPDRP_SERVICE, SetupDiBuildDriverInfoList, SetupDiCallClassInstaller, SetupDiCreateDevRegKeyW,
    SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList, SetupDiEnumDriverInfoW,
    SetupDiGetDeviceInstallParamsW, SetupDiGetDeviceRegistryPropertyW, SetupDiGetDriverInfoDetailW,
    SetupDiOpenDevRegKey, SetupDiOpenDeviceInfoW, SetupDiSetClassInstallParamsW,
    SetupDiSetDeviceInstallParamsW, SetupDiSetDeviceRegistryPropertyW, SetupDiSetSelectedDriverW,
};
use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Registry::{
    HKEY, KEY_SET_VALUE, REG_MULTI_SZ, RegCloseKey, RegDeleteValueW, RegSetValueExW,
};
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;

/// The setup class of winusb.inf ("USBDevice").
const USB_DEVICE_CLASS: &str = "{88BAE032-5A81-49F0-BC3D-A4FF138216D6}";
/// The device interface that WinUSB registers for what [`use_winusb`] gave it,
/// through which nusb finds it.
const INTERFACE_GUID: &str = "{7B3C9E4A-2D61-4F8B-9A5E-1C0D3F6B8E21}";
const INTERFACE_GUIDS: &str = "DeviceInterfaceGUIDs";

/// Whether a change works at once or only after Windows was restarted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Now,
    AfterRestart,
}

impl From<i32> for Effect {
    fn from(reboot: i32) -> Effect {
        match reboot {
            0 => Effect::Now,
            _ => Effect::AfterRestart,
        }
    }
}

/// The instance ID of each function of the composite device `device`, by its
/// first interface.
pub fn functions(device: &str) -> io::Result<Vec<(u8, String)>> {
    let mut node = 0;
    let mut result = unsafe { CM_Get_Child(&mut node, Node::open(device)?.data.DevInst, 0) };
    let mut found = Vec::new();
    while result == CR_SUCCESS {
        let mut buf = [0u16; 512];
        if unsafe { CM_Get_Device_IDW(node, buf.as_mut_ptr(), buf.len() as u32, 0) } == CR_SUCCESS {
            let id = from_wide(&buf);
            found.extend(interface(&id).map(|number| (number, id)));
        }
        result = unsafe { CM_Get_Sibling(&mut node, node, 0) };
    }
    Ok(found)
}

/// Whether WinUSB has the device or function `instance`.
pub fn is_winusb(instance: &str) -> io::Result<bool> {
    Ok(driver(instance)?.is_some_and(|s| s.eq_ignore_ascii_case("winusb")))
}

/// The service name of the driver that the device or function `instance` has.
pub fn driver(instance: &str) -> io::Result<Option<String>> {
    Ok(Node::open(instance)?.string(SPDRP_SERVICE))
}

/// Give the device or function `instance` to WinUSB. Needs an elevated
/// process. One that WinUSB has already is made usable by nusb.
pub fn use_winusb(instance: &str) -> io::Result<Effect> {
    let mut node = Node::open(instance)?;
    // WinUSB reads this when the device starts. Its entry in winusb.inf leaves
    // it to the device, which says nothing.
    node.set_interface_guid()?;
    if is_winusb(instance)? {
        node.restart()?;
        return Ok(Effect::Now);
    }
    // Windows offers the drivers of the device's class only.
    let class = node.string(SPDRP_CLASSGUID);
    node.set_class(USB_DEVICE_CLASS)?;
    let effect = node.install_winusb().inspect_err(|_| {
        if let Some(class) = &class {
            let _ = node.set_class(class);
        }
    })?;
    node.restart()?;
    Ok(effect)
}

/// Give the device or function `instance` to the driver that Windows itself
/// chooses for it. Needs an elevated process.
pub fn use_default(instance: &str) -> io::Result<Effect> {
    let node = Node::open(instance)?;
    if let Ok(key) = node.parameters(false) {
        let name = wide(INTERFACE_GUIDS);
        unsafe { RegDeleteValueW(key.0, name.as_ptr()) };
    }
    let mut reboot = 0;
    check(unsafe {
        DiInstallDevice(
            ptr::null_mut(),
            node.set,
            &node.data,
            ptr::null(),
            0,
            &mut reboot,
        )
    })?;
    Ok(reboot.into())
}

/// `MI_xx` of an instance ID such as `USB\VID_345F&PID_2131&MI_02\7&1A2B&0&0002`.
fn interface(instance: &str) -> Option<u8> {
    let ids = instance.split('\\').nth(1)?;
    let number = ids.split('&').find_map(|f| f.strip_prefix("MI_"))?;
    u8::from_str_radix(number, 16).ok()
}

/// Whether an entry of winusb.inf is the one for any device. Its name is
/// translated ("WinUsb Device", "WinUsb 장치"), these are not.
fn is_winusb_entry(section: &str, hardware_ids: &[String]) -> bool {
    section.eq_ignore_ascii_case("WINUSB")
        || hardware_ids
            .iter()
            .any(|id| id.eq_ignore_ascii_case(r"USB\MS_COMP_WINUSB"))
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// A present device or function, in an information set of its own.
struct Node {
    set: HDEVINFO,
    data: SP_DEVINFO_DATA,
}

impl Drop for Node {
    fn drop(&mut self) {
        unsafe { SetupDiDestroyDeviceInfoList(self.set) };
    }
}

/// "Device Parameters" of a node in the registry.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl Node {
    fn open(instance: &str) -> io::Result<Node> {
        let set = unsafe { SetupDiCreateDeviceInfoList(ptr::null(), ptr::null_mut()) };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return Err(io::Error::last_os_error());
        }
        let mut node = Node {
            set,
            data: SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            },
        };
        let id = wide(instance);
        check(unsafe {
            SetupDiOpenDeviceInfoW(set, id.as_ptr(), ptr::null_mut(), 0, &mut node.data)
        })?;
        Ok(node)
    }

    fn string(&self, property: SETUP_DI_REGISTRY_PROPERTY) -> Option<String> {
        let mut buf = [0u16; 512];
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                self.set,
                &self.data,
                property,
                ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                (buf.len() * 2) as u32,
                ptr::null_mut(),
            )
        };
        (ok != 0).then(|| from_wide(&buf)).filter(|s| !s.is_empty())
    }

    fn parameters(&self, create: bool) -> io::Result<Key> {
        let key = unsafe {
            if create {
                SetupDiCreateDevRegKeyW(
                    self.set,
                    &self.data,
                    DICS_FLAG_GLOBAL,
                    0,
                    DIREG_DEV,
                    ptr::null(),
                    ptr::null(),
                )
            } else {
                SetupDiOpenDevRegKey(
                    self.set,
                    &self.data,
                    DICS_FLAG_GLOBAL,
                    0,
                    DIREG_DEV,
                    KEY_SET_VALUE,
                )
            }
        };
        if std::ptr::eq(key, INVALID_HANDLE_VALUE) || key.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Key(key))
    }

    fn set_interface_guid(&self) -> io::Result<()> {
        let key = self.parameters(true)?;
        let name = wide(INTERFACE_GUIDS);
        // REG_MULTI_SZ: the GUID, its terminator and the list terminator.
        let mut value = wide(INTERFACE_GUID);
        value.push(0);
        let r = unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                REG_MULTI_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        };
        if r != 0 {
            return Err(io::Error::from_raw_os_error(r as i32));
        }
        Ok(())
    }

    /// Stop and start the node so its driver rereads its parameters.
    fn restart(&self) -> io::Result<()> {
        let params = SP_PROPCHANGE_PARAMS {
            ClassInstallHeader: SP_CLASSINSTALL_HEADER {
                cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
                InstallFunction: DIF_PROPERTYCHANGE,
            },
            StateChange: DICS_PROPCHANGE,
            Scope: DICS_FLAG_GLOBAL,
            HwProfile: 0,
        };
        check(unsafe {
            SetupDiSetClassInstallParamsW(
                self.set,
                &self.data,
                &params.ClassInstallHeader,
                size_of::<SP_PROPCHANGE_PARAMS>() as u32,
            )
        })?;
        check(unsafe { SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, self.set, &self.data) })
    }

    fn set_class(&mut self, guid: &str) -> io::Result<()> {
        let value = wide(guid);
        check(unsafe {
            SetupDiSetDeviceRegistryPropertyW(
                self.set,
                &mut self.data,
                SPDRP_CLASSGUID,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        })
    }

    fn install_winusb(&mut self) -> io::Result<Effect> {
        // Only winusb.inf, and its entries even though they match no ID of this
        // device.
        let mut params = SP_DEVINSTALL_PARAMS_W {
            cbSize: size_of::<SP_DEVINSTALL_PARAMS_W>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        check(unsafe { SetupDiGetDeviceInstallParamsW(self.set, &self.data, &mut params) })?;
        params.Flags |= DI_ENUMSINGLEINF;
        params.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
        // Not from the environment, which an unelevated process can change.
        let mut windows = [0u16; 260];
        let len = unsafe { GetSystemWindowsDirectoryW(windows.as_mut_ptr(), 260) };
        check(len as i32)?;
        let inf = wide(from_wide(&windows) + r"\INF\winusb.inf");
        params.DriverPath[..inf.len()].copy_from_slice(&inf);
        check(unsafe { SetupDiSetDeviceInstallParamsW(self.set, &self.data, &params) })?;
        check(unsafe { SetupDiBuildDriverInfoList(self.set, &mut self.data, SPDIT_CLASSDRIVER) })?;

        let mut drv = (0..)
            .map_while(|i| {
                let mut drv = SP_DRVINFO_DATA_V2_W {
                    cbSize: size_of::<SP_DRVINFO_DATA_V2_W>() as u32,
                    ..unsafe { std::mem::zeroed() }
                };
                let more = unsafe {
                    SetupDiEnumDriverInfoW(self.set, &self.data, SPDIT_CLASSDRIVER, i, &mut drv)
                };
                (more != 0).then_some(drv)
            })
            .find(|drv| {
                self.driver_detail(drv)
                    .is_ok_and(|(section, ids)| is_winusb_entry(&section, &ids))
            })
            .ok_or_else(|| io::Error::from_raw_os_error(ERROR_NOT_FOUND as i32))?;
        check(unsafe { SetupDiSetSelectedDriverW(self.set, &mut self.data, &mut drv) })?;
        let mut reboot = 0;
        check(unsafe {
            DiInstallDevice(
                ptr::null_mut(),
                self.set,
                &self.data,
                &drv,
                DIIRFLAG_FORCE_INF,
                &mut reboot,
            )
        })?;
        Ok(reboot.into())
    }

    /// Install section and hardware/compatible IDs of a driver entry.
    fn driver_detail(&self, drv: &SP_DRVINFO_DATA_V2_W) -> io::Result<(String, Vec<String>)> {
        // Header plus the variable-length ID list; u64 for the struct's alignment.
        let mut buf = vec![0u64; 2048];
        let detail = buf.as_mut_ptr().cast::<SP_DRVINFO_DETAIL_DATA_W>();
        unsafe { (*detail).cbSize = size_of::<SP_DRVINFO_DETAIL_DATA_W>() as u32 };
        let mut required = 0;
        check(unsafe {
            SetupDiGetDriverInfoDetailW(
                self.set,
                &self.data,
                drv,
                detail,
                (buf.len() * 8) as u32,
                &mut required,
            )
        })?;
        let (section, ids) = unsafe {
            let base = std::ptr::addr_of!((*detail).HardwareID).cast::<u16>();
            let end = buf
                .as_ptr()
                .cast::<u8>()
                .add((required as usize).min(buf.len() * 8));
            let chars = (end as usize - base as usize) / 2;
            let ids = std::slice::from_raw_parts(base, chars);
            (from_wide(&(*detail).SectionName), ids)
        };
        let ids = ids
            .split(|c| *c == 0)
            .filter(|s| !s.is_empty())
            .map(String::from_utf16_lossy)
            .collect();
        Ok((section, ids))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interface_is_in_the_id_of_a_function() {
        let of = |id| interface(id);
        assert_eq!(of(r"USB\VID_345F&PID_2131&MI_02\7&1A2B&0&0002"), Some(2));
        assert_eq!(of(r"USB\VID_345F&PID_2131&MI_1A\7&1A2B&0&001A"), Some(26));
        assert_eq!(of(r"USB\VID_345F&PID_2131\12345678"), None);
        assert_eq!(
            of(r"USB\VID_345F&PID_2131\A&MI_02"),
            None,
            "a serial number"
        );
    }

    #[test]
    fn the_entry_for_any_device_is_found_in_every_language() {
        let is = |section, id: &str| is_winusb_entry(section, &[id.to_string()]);
        assert!(is("WINUSB", r"USB\MS_COMP_WINUSB"));
        assert!(is("", r"usb\ms_comp_winusb"));
        assert!(is("WinUsb", ""));
        assert!(!is("BILLBOARD", r"USB\Class_11&SubClass_00&Prot_00"));
        assert!(!is("ADB", r"USB\Class_ff&SubClass_42&Prot_01"));
    }

    #[test]
    fn a_device_that_is_not_there_is_an_error() {
        assert!(is_winusb(r"USB\VID_0000&PID_0000\NONE").is_err());
        assert!(functions(r"USB\VID_0000&PID_0000\NONE").is_err());
    }
}
