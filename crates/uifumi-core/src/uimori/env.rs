use std::env;

pub const DEFAULT_UIMORI_URL: &str = "http://127.0.0.1:4310";

pub fn env_or_winreg(name: &str) -> Option<String> {
    let key = name.trim();
    if key.is_empty() || key.contains('\0') {
        return None;
    }
    if let Ok(val) = env::var(key) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    winreg_env_var(key)
}

pub fn resolve_uimori_url(explicit_url: Option<&str>) -> String {
    explicit_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| env_or_winreg("UIMORI_URL"))
        .or_else(|| env_or_winreg("UIMORI_PUBLIC_ORIGIN"))
        .unwrap_or_else(|| DEFAULT_UIMORI_URL.to_string())
}

pub fn resolve_uimori_token(
    explicit_token: Option<&str>,
    token_env_name: Option<&str>,
) -> Option<String> {
    let env_name = token_env_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("UIMORI_ACCESS_TOKEN");
    explicit_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| env_or_winreg(env_name))
}

#[cfg(windows)]
fn winreg_env_var(name: &str) -> Option<String> {
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr};

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as i32 as isize;
    const REG_EXPAND_SZ: u32 = 2;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const RRF_RT_REG_EXPAND_SZ: u32 = 0x0000_0004;
    // Win32 RegGetValueW returns ERROR_INVALID_PARAMETER when combining RRF_RT_REG_SZ with RRF_RT_REG_EXPAND_SZ unless RRF_NOEXPAND is set.
    const RRF_NOEXPAND: u32 = 0x1000_0000;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_MORE_DATA: i32 = 234;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            lp_sub_key: *const u16,
            lp_value: *const u16,
            dw_flags: u32,
            pdw_type: *mut u32,
            pv_data: *mut core::ffi::c_void,
            pcb_data: *mut u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn ExpandEnvironmentStringsW(lp_src: *const u16, lp_dst: *mut u16, n_size: u32) -> u32;
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn expand_env_strings(raw: &str) -> String {
        let src_w = to_wide_null(raw);
        let needed = unsafe { ExpandEnvironmentStringsW(src_w.as_ptr(), ptr::null_mut(), 0) };
        if needed == 0 {
            return raw.to_string();
        }
        let mut dst = vec![0u16; needed as usize];
        let written =
            unsafe { ExpandEnvironmentStringsW(src_w.as_ptr(), dst.as_mut_ptr(), needed) };
        if written == 0 || (written as usize) > dst.len() {
            return raw.to_string();
        }
        let slice = &dst[..written as usize];
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let expanded = String::from_utf16_lossy(&slice[..end]);
        let trimmed = expanded.trim();
        if trimmed.is_empty() {
            raw.to_string()
        } else {
            trimmed.to_string()
        }
    }

    fn query_value(
        hkey: isize,
        subkey_w: &[u16],
        name_w: &[u16],
        flags: u32,
    ) -> Option<(u32, String)> {
        let mut reg_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let status = unsafe {
            RegGetValueW(
                hkey,
                subkey_w.as_ptr(),
                name_w.as_ptr(),
                flags,
                &mut reg_type,
                ptr::null_mut(),
                &mut byte_len,
            )
        };
        if status != ERROR_SUCCESS || byte_len == 0 {
            return None;
        }

        let mut buf = vec![0u16; (byte_len as usize).div_ceil(2) + 1];
        let mut cap_bytes = (buf.len() * 2) as u32;
        let mut read_status = unsafe {
            RegGetValueW(
                hkey,
                subkey_w.as_ptr(),
                name_w.as_ptr(),
                flags,
                &mut reg_type,
                buf.as_mut_ptr().cast(),
                &mut cap_bytes,
            )
        };
        if read_status == ERROR_MORE_DATA && cap_bytes > 0 {
            buf.resize((cap_bytes as usize).div_ceil(2) + 1, 0);
            cap_bytes = (buf.len() * 2) as u32;
            read_status = unsafe {
                RegGetValueW(
                    hkey,
                    subkey_w.as_ptr(),
                    name_w.as_ptr(),
                    flags,
                    &mut reg_type,
                    buf.as_mut_ptr().cast(),
                    &mut cap_bytes,
                )
            };
        }
        if read_status != ERROR_SUCCESS {
            return None;
        }

        let used_u16 = (cap_bytes as usize) / 2;
        let slice = &buf[..used_u16.min(buf.len())];
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        let decoded = String::from_utf16_lossy(&slice[..end]);
        let trimmed = decoded.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some((reg_type, trimmed.to_string()))
        }
    }

    let name_w = to_wide_null(name);
    let locations = [
        (HKEY_CURRENT_USER, "Environment"),
        (
            HKEY_LOCAL_MACHINE,
            "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment",
        ),
    ];

    for (hkey, subkey) in locations {
        let subkey_w = to_wide_null(subkey);
        if let Some((reg_type, raw_val)) = query_value(
            hkey,
            &subkey_w,
            &name_w,
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
        ) {
            if reg_type == REG_EXPAND_SZ {
                return Some(expand_env_strings(&raw_val));
            }
            return Some(raw_val);
        }
    }

    None
}

#[cfg(not(windows))]
fn winreg_env_var(_name: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_or_winreg_handles_missing_and_invalid_keys_safely() {
        assert_eq!(
            env_or_winreg("UIFUMI_NONEXISTENT_ENV_KEY_9F8A7B6C5D4E"),
            None
        );
        assert_eq!(env_or_winreg(""), None);
        assert_eq!(env_or_winreg("   "), None);
        assert_eq!(env_or_winreg("BAD\0KEY"), None);

        assert_eq!(
            resolve_uimori_url(Some("https://uimori.example.com/")),
            "https://uimori.example.com/"
        );
        assert_eq!(
            resolve_uimori_url(Some(DEFAULT_UIMORI_URL)),
            DEFAULT_UIMORI_URL
        );
        assert_eq!(
            resolve_uimori_token(Some("explicit-value"), Some("UIFUMI_NONEXISTENT_TOKEN_ENV")),
            Some("explicit-value".to_string())
        );
        assert_eq!(
            resolve_uimori_token(None, Some("UIFUMI_NONEXISTENT_TOKEN_ENV")),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn winreg_env_var_reads_machine_and_expand_sz_values_on_windows() {
        assert_eq!(
            winreg_env_var("UIFUMI_NONEXISTENT_WINREG_KEY_9F8A7B6C5D4E"),
            None
        );
        assert_eq!(winreg_env_var("OS").as_deref(), Some("Windows_NT"));
        if let Some(temp_val) = winreg_env_var("TEMP") {
            assert!(!temp_val.is_empty());
            assert!(!temp_val.contains("%USERPROFILE%"));
        }
    }
}
