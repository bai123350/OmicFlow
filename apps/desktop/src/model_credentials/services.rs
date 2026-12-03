//! Research credentials have their own vault namespace and explicit consumers.
use super::{native, valid_key};
use crate::models::{catalog::ModelProvider, CredentialSnapshot};
use reqwest::{Client, RequestBuilder, Url};
use serde::Serialize;
use tokio::process::Command;

const PREFIX: &str = "Kagent/research-service/";
const ALEX: &str = "Kagent/research-service/openalex";
const ALEX_VAR: &str = "OPENALEX_API_KEY";
const WISP: &str = "Kagent/research-service/wisp-study/";

#[derive(Serialize)]
pub(crate) struct ServiceCredential {
    scope: &'static str,
    variable: String,
    name: String,
    stored: bool,
    from_env: bool,
}

#[derive(Serialize)]
pub(crate) struct CredentialList {
    supported: bool,
    items: Vec<ServiceCredential>,
}

fn custom_variable(variable: &str) -> bool {
    variable.len() <= 64
        && variable
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_uppercase)
        && variable
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"]
            .iter()
            .any(|suffix| variable.ends_with(suffix))
        && variable != ALEX_VAR
        && !ModelProvider::ALL.iter().any(|p| p.key_env() == variable)
}

fn target(scope: &str, variable: &str) -> Result<String, String> {
    match scope {
        "openalex" if variable == ALEX_VAR => Ok(ALEX.into()),
        "wisp-study" if custom_variable(variable) => Ok(format!("{WISP}{variable}")),
        _ => Err("请选择有效的凭据目标。自定义变量须以大写字母开头，以 _KEY、_TOKEN、_SECRET 或 _PASSWORD 结尾，最多 64 个字符；模型与 OpenAlex 变量由各自的设置管理。".into()),
    }
}

fn env_key(variable: &str) -> Option<String> {
    std::env::var(variable)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| valid_key(s))
}

fn custom_labels() -> Result<Vec<(String, String)>, String> {
    Ok(native::labels(WISP)?
        .into_iter()
        .filter_map(|(target, name)| {
            let variable = target.strip_prefix(WISP)?;
            custom_variable(variable).then(|| (variable.to_owned(), name))
        })
        .collect())
}

#[tauri::command]
pub(crate) fn list_service_credentials() -> Result<CredentialList, String> {
    let stored = native::read(ALEX)?.is_some();
    let mut items = vec![ServiceCredential {
        scope: "openalex",
        name: "OpenAlex".into(),
        variable: ALEX_VAR.into(),
        stored,
        from_env: !stored && env_key(ALEX_VAR).is_some(),
    }];
    let credentials = CredentialSnapshot::read();
    let mut custom = custom_labels()?;
    custom.sort_by(|a, b| a.0.cmp(&b.0));
    for (variable, name) in custom {
        if credentials.contains_key(&variable) {
            continue;
        }
        let name = if credentials.contains_key(&name) || name.is_empty() {
            variable.clone()
        } else {
            name
        };
        items.push(ServiceCredential {
            scope: "wisp-study",
            variable,
            name,
            stored: true,
            from_env: false,
        });
    }
    Ok(CredentialList {
        supported: cfg!(windows),
        items,
    })
}

#[tauri::command]
pub(crate) fn save_service_credential(
    scope: String,
    variable: String,
    name: String,
    key: String,
) -> Result<(), String> {
    let target = target(&scope, &variable)?;
    let name = if scope == "openalex" {
        "OpenAlex"
    } else {
        name.trim()
    };
    let key = key.trim();
    if !valid_key(key) {
        return Err("请输入 1–2048 个 ASCII 可见字符作为密钥。".into());
    }
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("凭据名称应为 1–80 个单行字符。".into());
    }
    let credentials = CredentialSnapshot::read();
    if [name, &variable]
        .iter()
        .any(|field| field.contains(key) || credentials.contains_key(field))
    {
        return Err("凭据名称和变量名不能包含密钥。".into());
    }
    check_service_key(key)?;
    native::write_labeled(&target, key, name)
}

#[tauri::command]
pub(crate) fn remove_service_credential(scope: String, variable: String) -> Result<(), String> {
    native::remove(&target(&scope, &variable)?)
}

fn check_service_key(key: &str) -> Result<(), String> {
    if CredentialSnapshot::read_models().contains_key(key) {
        return Err("此值与模型凭据重复，请使用目标服务自己的凭据。".into());
    }
    Ok(())
}

pub(crate) fn private_values() -> Vec<String> {
    let mut values = super::custom_mcp::private_values();
    values.extend(env_key(ALEX_VAR));
    for (target, key) in native::entries(PREFIX) {
        if let Some(variable) = target.strip_prefix(WISP).filter(|v| custom_variable(v)) {
            values.extend(env_key(variable));
        }
        values.push(key);
    }
    values
}

pub(super) fn scrub_child(command: &mut Command) {
    command.env_remove(ALEX_VAR);
    match custom_labels() {
        Ok(labels) => {
            for (variable, _) in labels {
                command.env_remove(variable);
            }
        }
        // A locked vault cannot identify registered names. Exclude every eligible
        // credential variable from the child until its metadata can be read again.
        Err(_) => {
            for (variable, _) in std::env::vars_os() {
                if variable
                    .to_str()
                    .is_some_and(|v| custom_variable(&v.to_ascii_uppercase()))
                {
                    command.env_remove(variable);
                }
            }
        }
    }
}

pub(crate) fn configure_wisp_study(command: &mut Command) -> Result<(), String> {
    let models = CredentialSnapshot::read_models();
    for (variable, _) in custom_labels()? {
        if let Some(key) = native::read(&format!("{WISP}{variable}"))? {
            if models.contains_key(&key) {
                return Err("WispStudy 的服务凭据与模型凭据重复，请更新凭据。".into());
            }
            command.env(&variable, key);
        }
    }
    Ok(())
}

fn openalex_key() -> Result<Option<String>, String> {
    let key = native::read(ALEX)?.or_else(|| env_key(ALEX_VAR));
    if let Some(key) = &key {
        check_service_key(key)?;
    }
    Ok(key)
}

pub(crate) fn configure_openalex_mcp(command: &mut Command) -> Result<(), String> {
    // The built-in worker reads the same vault. Only its environment fallback
    // needs to cross the process boundary; saved credentials stay in the vault.
    if native::read(ALEX)?.is_none() {
        if let Some(key) = env_key(ALEX_VAR) {
            check_service_key(&key)?;
            command.env(ALEX_VAR, key);
        }
    }
    Ok(())
}

pub(crate) fn openalex_get(client: &Client, url: Url) -> Result<RequestBuilder, String> {
    openalex_get_with(client, url, openalex_key)
}

fn openalex_get_with(
    client: &Client,
    url: Url,
    key: impl FnOnce() -> Result<Option<String>, String>,
) -> Result<RequestBuilder, String> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err("OpenAlex 接口地址不能带有登录信息。".into());
    }
    let official = url.scheme() == "https"
        && url.host_str() == Some("api.openalex.org")
        && url.port_or_known_default() == Some(443);
    let request = client.get(url);
    if official {
        if let Some(key) = key()? {
            return Ok(request.bearer_auth(key));
        }
    }
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_and_target_cannot_redirect_another_credential() {
        for invalid in [
            "PATH",
            "LD_PRELOAD",
            "OPENALEX_API_KEY",
            "../MY_TOKEN",
            "lower_KEY",
            "API-KEY",
            "9_API_KEY",
        ] {
            assert!(target("wisp-study", invalid).is_err());
        }
        for provider in ModelProvider::ALL {
            assert!(target("wisp-study", provider.key_env()).is_err());
        }
        assert!(target("openalex", "MY_API_KEY").is_err());
        assert!(target("process", "MY_API_KEY").is_err());
        assert!(target("openalex", ALEX_VAR).is_ok());
        assert_eq!(
            target("wisp-study", "LAB_SERVICE_TOKEN").unwrap(),
            format!("{WISP}LAB_SERVICE_TOKEN")
        );
    }

    #[test]
    fn openalex_uses_bearer_only_on_the_exact_https_origin() {
        use reqwest::header::AUTHORIZATION;
        let client = Client::new();
        for url in [
            "https://api.openalex.org/works",
            "https://api.openalex.org:443/works/W123",
        ] {
            let request = openalex_get_with(&client, url.parse().unwrap(), || {
                Ok(Some("synthetic".into()))
            })
            .unwrap()
            .build()
            .unwrap();
            assert_eq!(request.headers()[AUTHORIZATION], "Bearer synthetic");
            assert!(!request.url().as_str().contains("synthetic"));
        }
        for url in [
            "http://api.openalex.org/works",
            "https://api.openalex.org:8443/works",
            "https://api.openalex.org.example/works",
        ] {
            let request = openalex_get_with(&client, url.parse().unwrap(), || {
                panic!("foreign host accessed vault")
            })
            .unwrap()
            .build()
            .unwrap();
            assert!(!request.headers().contains_key(AUTHORIZATION));
        }
        let userinfo = "https://user@api.openalex.org/works".parse().unwrap();
        assert!(
            openalex_get_with(&client, userinfo, || panic!("userinfo accessed vault")).is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "roundtrips one isolated synthetic Windows Credential Manager entry"]
    fn custom_vault_roundtrip_limits_the_secret_to_its_opted_in_child() {
        let variable = format!(
            "KAGENT_FIXTURE_{}_TOKEN",
            uuid::Uuid::new_v4()
                .simple()
                .to_string()
                .to_ascii_uppercase()
        );
        let name = target("wisp-study", &variable).unwrap();
        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = native::remove(&self.0);
            }
        }
        let _cleanup = Cleanup(name.clone());
        let first = uuid::Uuid::new_v4().to_string();
        let replacement = uuid::Uuid::new_v4().to_string();
        save_service_credential(
            "wisp-study".into(),
            variable.clone(),
            "Fixture".into(),
            first.clone(),
        )
        .unwrap();
        let raw_labels = native::labels(&name).unwrap();
        assert!(
            raw_labels
                .iter()
                .any(|(target, _)| target.eq_ignore_ascii_case(&name)),
            "saved target must be enumerable"
        );
        assert!(
            raw_labels.iter().any(|(target, _)| target == &name),
            "Windows normalized target case"
        );
        assert!(
            raw_labels.iter().any(|(_, label)| label == "Fixture"),
            "Windows omitted the display label"
        );
        assert!(
            !CredentialSnapshot::read().contains_key(&variable),
            "fixture variable overlaps a configured secret"
        );
        let list = list_service_credentials().unwrap();
        assert!(list
            .items
            .iter()
            .any(|s| s.name == "Fixture" && s.variable == variable && s.stored));
        assert!(!serde_json::to_string(&list).unwrap().contains(&first));
        assert!(CredentialSnapshot::read().contains_key(&first));
        save_service_credential(
            "wisp-study".into(),
            variable.clone(),
            "Replacement".into(),
            replacement.clone(),
        )
        .unwrap();
        assert!(!CredentialSnapshot::read().contains_key(&first));
        let mut cmd = crate::model_credentials::command_without_model_keys("fixture");
        fn variable_value<'a>(
            cmd: &'a Command,
            variable: &str,
        ) -> Option<Option<&'a std::ffi::OsStr>> {
            cmd.as_std()
                .get_envs()
                .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(variable))
                .map(|(_, v)| v)
        }
        assert_eq!(variable_value(&cmd, &variable), Some(None));
        assert_eq!(variable_value(&cmd, ALEX_VAR), Some(None));
        configure_wisp_study(&mut cmd).unwrap();
        assert!(variable_value(&cmd, &variable)
            .flatten()
            .is_some_and(|v| v == std::ffi::OsStr::new(&replacement)));
        assert_eq!(variable_value(&cmd, ALEX_VAR), Some(None));
        for provider in ModelProvider::ALL {
            assert_eq!(variable_value(&cmd, provider.key_env()), Some(None));
        }
        remove_service_credential("wisp-study".into(), variable.clone()).unwrap();
        assert!(!list_service_credentials()
            .unwrap()
            .items
            .iter()
            .any(|s| s.variable == variable));
        assert!(!CredentialSnapshot::read().contains_key(&replacement));
    }
}
