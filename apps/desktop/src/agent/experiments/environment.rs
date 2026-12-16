//! Only the host can turn a measured, supported Linux environment into a lock.
//! Library and interpreter fingerprints are observations, not an installation recipe.
use super::{helper, transport, Dispatcher, Recipe, Run};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

type Map = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Environment {
    pub sha256: String,
    pub manifest: Map,
}

impl Environment {
    fn valid(&self) -> bool {
        let m = &self.manifest;
        let encoded = serde_json::to_vec(m).unwrap();
        encoded.len() <= 8192
            && self.sha256 == format!("{:x}", Sha256::digest(encoded))
            && m.get("profile").is_some_and(|s| s == "python-stdlib-v1")
            && m.get("system").is_some_and(|s| s == "Linux")
            && m.get("threads").is_some_and(|s| s == "1")
            && m.get("timezone").is_some_and(|s| s == "UTC")
            && ["python", "executable", "kernel", "machine"]
                .iter()
                .all(|&key| {
                    m.get(key)
                        .is_some_and(|s| !s.is_empty() && !s.chars().any(char::is_control))
                })
            && m.contains_key("libc")
            && [
                "executable_sha256",
                "stdlib_sha256",
                "runner_sha256",
                "probe_sha256",
            ]
            .iter()
            .all(|&key| m.get(key).is_some_and(|s| transport::digest(s)))
            && m.get("comparison_sha256")
                .is_some_and(|s| s == "unavailable" || transport::digest(s))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Lock {
    pub sha256: String,
    pub manifest: Map,
    pub inputs: Map,
    pub companions: Map,
}

impl Lock {
    pub(super) fn valid_for(&self, recipe: &Recipe) -> bool {
        recipe.script.to_ascii_lowercase().ends_with(".py")
            && self.inputs.keys().eq(recipe.inputs.keys())
            && self.companions.keys().eq(recipe.companions.keys())
            && self
                .inputs
                .values()
                .chain(self.companions.values())
                .all(|hash| transport::digest(hash))
            && Environment {
                sha256: self.sha256.clone(),
                manifest: self.manifest.clone(),
            }
            .valid()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inspection {
    script_sha256: String,
    environment: Environment,
    inputs: Map,
    companions: Map,
}

pub(super) async fn inspect(routes: &Dispatcher, recipe: &Recipe) -> Result<Lock, String> {
    if !recipe.script.to_ascii_lowercase().ends_with(".py") {
        return Err("严格锁定仅支持 Python 标准库脚本。".into());
    }
    let path = helper(routes, &recipe.host)?;
    let packet = json!({"root":recipe.root,"script":recipe.script,
        "inputs":recipe.inputs,"companions":recipe.companions});
    let reply = transport::call(&recipe.host, &path, "lock", packet)
        .await
        .map_err(|e| format!("锁定失败。请核对输入并更新 Linux 端辅助程序。{e}"))?;
    let result: Inspection = serde_json::from_value(reply)
        .map_err(|_| "服务器未提供完整的环境锁，请更新 Linux 端辅助程序。")?;
    if result.script_sha256 != recipe.script_sha256 {
        return Err("脚本自预览后已更改，请重新读取并登记当前版本。".into());
    }
    let lock = Lock {
        sha256: result.environment.sha256,
        manifest: result.environment.manifest,
        inputs: result.inputs,
        companions: result.companions,
    };
    if !lock.valid_for(recipe) {
        return Err("环境或输入指纹无法核验，未登记脚本。".into());
    }
    Ok(lock)
}

pub(super) fn apply(spec: &mut Value, recipe: &Recipe, input: &str) -> Result<(), String> {
    let Some(lock) = &recipe.environment_lock else {
        if recipe.companions.is_empty() {
            return Ok(());
        }
        return Err("多文件运行需要有效环境锁。".into());
    };
    if !lock.valid_for(recipe) {
        return Err("环境锁与登记配方不一致，已阻止启动。".into());
    }
    spec["environment_sha256"] = json!(lock.sha256);
    spec["expected_input_sha256"] = json!(lock.inputs.get(input).ok_or("输入未锁定。")?);
    spec["companions"] = json!(recipe
        .companions
        .iter()
        .map(|(alias, path)| (alias, json!({"path":path,"sha256":lock.companions[alias]})))
        .collect::<BTreeMap<_, _>>());
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct File {
    pub path: String,
    pub sha256: String,
}

pub(super) fn verify(
    run: &Run,
    actual: Option<&Environment>,
    files: Option<&BTreeMap<String, File>>,
    measured: Option<&str>,
    started: bool,
) -> Result<(), String> {
    let Some(lock) = &run.recipe.environment_lock else {
        return if actual.is_none() && files.is_none() && run.recipe.companions.is_empty() {
            Ok(())
        } else {
            Err("旧版配方没有登记环境或附加文件。".into())
        };
    };
    if !lock.valid_for(&run.recipe) || actual.is_some_and(|e| !e.valid()) {
        return Err("环境清单的 SHA-256 或运行配置无效。".into());
    }
    if let Some(files) = files {
        for (alias, file) in files {
            let source = run
                .recipe
                .companions
                .get(alias)
                .ok_or("回执包含未登记的文件。")?;
            let name = source.rsplit('/').next().unwrap();
            if file.path != format!(".inputs/files/{alias}/{name}")
                || !transport::digest(&file.sha256)
                || (started && lock.companions[alias] != file.sha256)
            {
                return Err("附加文件与登记的 SHA-256 或路径不一致。".into());
            }
        }
    }
    if started
        && (!actual.is_some_and(|e| e.sha256 == lock.sha256 && e.manifest == lock.manifest)
            || !files.is_some_and(|f| f.len() == lock.companions.len())
            || measured.is_none()
            || lock.inputs.get(&run.input).map(String::as_str) != measured)
    {
        return Err("回执未证明实际运行环境和全部输入与登记版本一致。".into());
    }
    Ok(())
}
