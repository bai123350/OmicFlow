//! OS-backed credentials scoped to an official provider or an exact deployment.
use serde::Serialize;
use std::collections::HashMap;

pub(crate) mod custom_mcp;
pub(crate) mod services;

const ENDPOINT_PREFIX: &str = "Kagent/model-endpoint/";

/// Desktop helpers do not call the model. Keep their own configuration and
/// remove the provider key variables before the OS creates the child.
pub(crate) fn command_without_model_keys(
    program: impl AsRef<std::ffi::OsStr>,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    for provider in crate::models::catalog::ModelProvider::ALL {
        command.env_remove(provider.key_env());
    }
    services::scrub_child(&mut command);
    command
}

#[derive(Serialize)]
pub(crate) struct KeyStatus {
    supported: bool,
    stored: bool,
}

fn target(provider: &str, base: Option<&str>) -> Result<String, String> {
    if let Some(base) = base {
        use std::fmt::Write;
        let url = crate::models::credential_endpoint(provider, base)?;
        // Windows compares credential target names case-insensitively. Preserve
        // case-sensitive URL paths, e.g. two deployments under /Lab/ and /lab/.
        let mut name = format!("{ENDPOINT_PREFIX}{provider}/");
        for byte in url.bytes() {
            write!(name, "{byte:02x}").expect("writing to String");
        }
        return Ok(name);
    }
    if !crate::models::supports_saved_key(provider) {
        return Err("请先指定兼容服务的基础地址。".into());
    }
    Ok(format!("Kagent/model-provider/{provider}"))
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 2048 && key.bytes().all(|b| b.is_ascii_graphic())
}

pub(crate) fn saved_key(provider: &str) -> Option<String> {
    native::read(&target(provider, None).ok()?).ok().flatten()
}

pub(crate) fn endpoint_keys() -> HashMap<String, String> {
    native::entries(ENDPOINT_PREFIX)
        .into_iter()
        .filter_map(|(name, key)| {
            let (provider, encoded) = name.strip_prefix(ENDPOINT_PREFIX)?.split_once('/')?;
            if !matches!(provider, "custom" | "ollama")
                || !encoded.is_ascii()
                || encoded.len() % 2 != 0
            {
                return None;
            }
            let url = (0..encoded.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16).ok())
                .collect::<Option<Vec<_>>>()?;
            Some((format!("{provider}/{}", String::from_utf8(url).ok()?), key))
        })
        .collect()
}

#[tauri::command]
pub(crate) fn model_key_status(
    provider: String,
    base_url: Option<String>,
) -> Result<KeyStatus, String> {
    if !cfg!(windows) || (base_url.is_none() && !crate::models::supports_saved_key(&provider)) {
        return Ok(KeyStatus {
            supported: false,
            stored: false,
        });
    }
    Ok(KeyStatus {
        supported: true,
        stored: native::read(&target(&provider, base_url.as_deref())?)?.is_some(),
    })
}

#[tauri::command]
pub(crate) fn model_save_key(
    provider: String,
    base_url: Option<String>,
    key: String,
) -> Result<(), String> {
    let name = target(&provider, base_url.as_deref())?;
    let key = key.trim();
    if !valid_key(key) {
        return Err("请输入有效的 API 密钥（最多 2048 个 ASCII 可见字符）。".into());
    }
    if base_url
        .as_deref()
        .is_some_and(|url| url.contains(key) || crate::models::contains_provider_key(url))
    {
        return Err("基础地址不能包含密钥。".into());
    }
    native::write(&name, key)
}

#[tauri::command]
pub(crate) fn model_remove_key(provider: String, base_url: Option<String>) -> Result<(), String> {
    native::remove(&target(&provider, base_url.as_deref())?)
}

#[cfg(windows)]
mod native {
    use std::{io, ptr, slice, str};
    use windows_sys::Win32::{
        Foundation::ERROR_NOT_FOUND,
        Security::Credentials::{
            CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW, CREDENTIALW,
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
        },
    };

    fn wide(name: &str) -> Vec<u16> {
        name.encode_utf16().chain(Some(0)).collect()
    }

    fn failure(error: io::Error) -> String {
        format!(
            "无法访问 Windows 凭据管理器（系统错误 {}）。",
            error.raw_os_error().unwrap_or_default()
        )
    }

    pub(super) fn read(name: &str) -> Result<Option<String>, String> {
        let name = wide(name);
        let mut record = ptr::null_mut();
        // CredReadW owns the record and its blob until the matching CredFree.
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut record) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                return Ok(None);
            }
            return Err(failure(error));
        }
        let value = blob(unsafe { &*record });
        unsafe { CredFree(record.cast()) };
        value
            .map(Some)
            .ok_or_else(|| "已保存的凭据格式无效，请替换。".into())
    }

    fn blob(record: &CREDENTIALW) -> Option<String> {
        let size = record.CredentialBlobSize as usize;
        if record.CredentialBlob.is_null() || !(1..=2048).contains(&size) {
            None
        } else {
            let blob = unsafe { slice::from_raw_parts(record.CredentialBlob, size) };
            str::from_utf8(blob)
                .ok()
                .filter(|key| super::valid_key(key))
                .map(str::to_owned)
        }
    }

    fn enumerate(
        prefix: &str,
        value: impl Fn(&CREDENTIALW) -> Option<String>,
    ) -> Result<Vec<(String, String)>, String> {
        let filter = wide(&format!("{prefix}*"));
        let mut count = 0;
        let mut records = ptr::null_mut();
        if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut records) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                Ok(Vec::new())
            } else {
                Err(failure(error))
            };
        }
        let mut result = Vec::new();
        // The OS returns one allocation containing the array, credentials and
        // their NUL-terminated UTF-16 names. Copy bounded data before CredFree.
        for i in 0..count as usize {
            let entry = unsafe { &**records.add(i) };
            if entry.Type == CRED_TYPE_GENERIC && !entry.TargetName.is_null() {
                let name = unsafe { windows::core::PCWSTR::from_raw(entry.TargetName).to_string() };
                if let (Ok(name), Some(value)) = (name, value(entry)) {
                    result.push((name, value));
                }
            }
        }
        unsafe { CredFree(records.cast()) };
        Ok(result)
    }

    pub(super) fn entries(prefix: &str) -> Vec<(String, String)> {
        enumerate(prefix, blob).unwrap_or_default()
    }

    pub(super) fn labels(prefix: &str) -> Result<Vec<(String, String)>, String> {
        enumerate(prefix, |entry| {
            if entry.Comment.is_null() {
                Some(String::new())
            } else {
                unsafe { windows::core::PCWSTR::from_raw(entry.Comment).to_string() }.ok()
            }
        })
    }

    pub(super) fn write(name: &str, value: &str) -> Result<(), String> {
        write_labeled(name, value, "")
    }

    pub(super) fn write_labeled(name: &str, value: &str, label: &str) -> Result<(), String> {
        let mut name = wide(name);
        let mut label = wide(label);
        // CredWriteW copies the input blob during this call.
        let record = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            Comment: label.as_mut_ptr(),
            CredentialBlob: value.as_ptr().cast_mut(),
            CredentialBlobSize: value.len() as u32,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        if unsafe { CredWriteW(&record, 0) } == 0 {
            return Err(failure(io::Error::last_os_error()));
        }
        crate::models::CredentialSnapshot::invalidate();
        Ok(())
    }

    pub(super) fn remove(name: &str) -> Result<(), String> {
        let name = wide(name);
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
                return Err(failure(error));
            }
        }
        crate::models::CredentialSnapshot::invalidate();
        Ok(())
    }
}

#[cfg(not(windows))]
mod native {
    const UNAVAILABLE: &str = "此平台请使用供应商专用环境变量。";
    pub(super) fn read(_: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    pub(super) fn entries(_: &str) -> Vec<(String, String)> {
        Vec::new()
    }
    pub(super) fn labels(_: &str) -> Result<Vec<(String, String)>, String> {
        Ok(Vec::new())
    }
    pub(super) fn write_labeled(_: &str, _: &str, _: &str) -> Result<(), String> {
        Err(UNAVAILABLE.into())
    }
    pub(super) fn write(_: &str, _: &str) -> Result<(), String> {
        Err(UNAVAILABLE.into())
    }
    pub(super) fn remove(_: &str) -> Result<(), String> {
        Err(UNAVAILABLE.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_origins_and_invalid_values_do_not_reach_the_system_key_store() {
        assert!(target("custom", None).is_err());
        assert!(target("ollama", None).is_err());
        assert!(target("../openai", None).is_err());
        assert!(target("openai", None).is_ok());
        assert!(target("openai", Some("https://example.test/v1")).is_err());
        let first = target("custom", Some("https://example.test/Lab")).unwrap();
        let second = target("custom", Some("https://example.test/lab")).unwrap();
        assert!(!first.eq_ignore_ascii_case(&second));
        assert!(!valid_key("fixture\nvalue"));
        assert!(!valid_key(""));
        assert!(!valid_key(&"a".repeat(2049)));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "writes an isolated synthetic Windows Credential Manager entry"]
    fn windows_credential_can_be_replaced_and_removed() {
        let address = format!(
            "https://kagent-vault-{}.invalid/CaseSensitive/",
            std::process::id()
        );
        let name = target("custom", Some(&address)).unwrap();
        let scope = format!("custom/{address}");
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = native::remove(&self.0);
            }
        }
        let _cleanup = Cleanup(name.clone());
        native::write(&name, "fixture-first").unwrap();
        assert_eq!(
            native::read(&name).unwrap().as_deref(),
            Some("fixture-first")
        );
        native::write(&name, "fixture-second").unwrap();
        assert_eq!(
            endpoint_keys().get(&scope).map(String::as_str),
            Some("fixture-second")
        );
        assert_eq!(
            native::read(&name).unwrap().as_deref(),
            Some("fixture-second")
        );
        native::remove(&name).unwrap();
        assert!(native::read(&name).unwrap().is_none());
        assert!(!endpoint_keys().contains_key(&scope));
        native::remove(&name).unwrap();
    }
}
