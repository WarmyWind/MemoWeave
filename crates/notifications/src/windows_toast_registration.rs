//! Per-user unpackaged app identity. No notification permission is enabled here.
use super::*;
use windows::Win32::System::Registry::*;
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}
fn set(key: HKEY, name: &str, value: &str) -> windows::core::Result<()> {
    let name = wide(name);
    let value = wide(value);
    let bytes = value
        .iter()
        .flat_map(|n| n.to_le_bytes())
        .collect::<Vec<_>>();
    unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&bytes)).ok() }
}
fn get(key: HKEY, name: &str) -> windows::core::Result<String> {
    let name = wide(name);
    let mut data = [0u16; 4096];
    let mut bytes = std::mem::size_of_val(&data) as u32;
    unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()?;
    }
    Ok(String::from_utf16_lossy(
        &data[..data.iter().position(|n| *n == 0).unwrap_or(data.len())],
    ))
}
pub(super) fn register_id(
    appid: &str,
    profile: RunId,
    exe: &str,
    arguments: &str,
) -> windows::core::Result<()> {
    let location = wide(&format!("Software\\Classes\\AppUserModelId\\{appid}"));
    let mut raw = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(location.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut raw,
            Some(&mut disposition),
        )
        .ok()?;
    }
    let key = Key(raw);
    let expected = profile.to_string();
    if disposition != REG_CREATED_NEW_KEY && get(key.0, "MemoWeaveProfile")? != expected {
        return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
            0x80070005u32 as i32,
        )));
    }
    set(key.0, "MemoWeaveProfile", &expected)?;
    set(key.0, "MemoWeaveExecutable", exe)?;
    set(key.0, "DisplayName", "织记")?;
    set(key.0, "CustomActivator", &format!("{{{profile}}}"))?;
    let class_location = wide(&format!("Software\\Classes\\CLSID\\{{{profile}}}"));
    let mut raw = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(class_location.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut raw,
            Some(&mut disposition),
        )
        .ok()?;
    }
    let class = Key(raw);
    if disposition != REG_CREATED_NEW_KEY && get(class.0, "MemoWeaveProfile")? != expected {
        return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
            0x80070005u32 as i32,
        )));
    }
    set(class.0, "MemoWeaveProfile", &expected)?;
    let mut raw = HKEY::default();
    let child = wide("LocalServer32");
    unsafe {
        RegCreateKeyExW(
            class.0,
            PCWSTR(child.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut raw,
            None,
        )
        .ok()?;
    }
    let server = Key(raw);
    set(
        server.0,
        "",
        &format!("\"{exe}\" {arguments} --toast-activated"),
    )?;
    set(server.0, "ServerExecutable", exe)?;
    Ok(())
}
