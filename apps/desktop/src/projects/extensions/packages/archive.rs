use super::{Package, Skill};
use crate::models::CredentialSnapshot;
use crate::research::custom_mcp::imports;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
};

pub(super) const MAX_UPLOAD: usize = 2 * 1024 * 1024;
const MANIFEST: &str = ".wisp-plugin/plugin.json";
const CLAUDE: &str = ".claude-plugin/plugin.json";

#[derive(Deserialize)]
struct Manifest {
    schema: String,
    id: String,
    display_name: String,
    version: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    mcp_servers: Vec<serde_json::Value>,
}
#[derive(Deserialize)]
struct ClaudeManifest {
    name: String,
    #[serde(rename = "displayName")]
    display: Option<String>,
    version: String,
    #[serde(default)]
    description: String,
}

fn clean(text: &str, max: usize, credentials: &CredentialSnapshot) -> bool {
    text.len() <= max && !text.chars().any(char::is_control) && !credentials.contains_key(text)
}

fn relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && !path.contains(['\\', ':'])
        && path.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && !part.chars().any(char::is_control)
        })
}

fn skill(bytes: &[u8], credentials: &CredentialSnapshot) -> Result<Skill, String> {
    let (metadata, body) = super::super::skill_metadata::imported(bytes, credentials)?;
    Ok(Skill {
        name: metadata.name,
        description: metadata.text,
        body,
    })
}

fn standalone(skill: Skill) -> Package {
    Package {
        key: format!("skill:{}", skill.name),
        kind: "skill".into(),
        title: skill.name.clone(),
        description: skill.description.clone(),
        version: String::new(),
        skills: vec![skill],
        source: String::new(),
        sha256: String::new(),
        declarations: Vec::new(),
    }
}

fn from_zip(bytes: &[u8], credentials: &CredentialSnapshot) -> Result<Package, String> {
    let mut zip =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "所选文件不是可读取的 ZIP。")?;
    if zip.len() > 256 {
        return Err("ZIP 超过 256 个条目。".into());
    }
    let mut files = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut manifests = Vec::new();
    let mut total = 0;
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(|_| "无法读取 ZIP 条目。")?;
        let path = entry.name().trim_end_matches('/').to_owned();
        if !relative(&path)
            || entry.is_symlink()
            || entry.encrypted()
            || !names.insert(path.to_lowercase())
        {
            return Err("ZIP 含有无效、重复、加密或链接条目。".into());
        }
        if entry.is_dir() {
            continue;
        }
        let leaf = path.rsplit('/').next().unwrap_or("");
        let manifest = [MANIFEST, CLAUDE]
            .iter()
            .any(|suffix| path == *suffix || path.ends_with(&format!("/{suffix}")));
        if !manifest && !matches!(leaf, "SKILL.md" | ".mcp.json") {
            continue;
        }
        if manifest {
            manifests.push(path.clone());
        }
        const MAX_ENTRY: u64 = 32 * 1024;
        if entry.size() > MAX_ENTRY {
            return Err("清单或 SKILL.md 超过 32 KiB。".into());
        }
        let mut body = Vec::new();
        entry
            .take(MAX_ENTRY + 1)
            .read_to_end(&mut body)
            .map_err(|_| "无法解压技能包条目。")?;
        total += body.len();
        if body.len() as u64 > MAX_ENTRY || total > 256 * 1024 {
            return Err("技能包的清单或正文总量超限。".into());
        }
        files.insert(path, body);
    }
    if manifests.is_empty() && files.len() == 1 {
        let (path, body) = files.first_key_value().unwrap();
        if path == "SKILL.md" || (path.ends_with("/SKILL.md") && path.split('/').count() == 2) {
            return Ok(standalone(skill(body, credentials)?));
        }
    }
    let [manifest_path] = manifests.as_slice() else {
        return Err("请选择单个 SKILL.md 的 ZIP，或仅含一个 Wisp / Claude 插件清单的 ZIP。".into());
    };
    let (root, manifest) = if let Some(root) = manifest_path.strip_suffix(MANIFEST) {
        let m: Manifest =
            serde_json::from_slice(&files[manifest_path]).map_err(|_| "Wisp 插件清单格式无效。")?;
        if m.schema != "wisp.plugin.v1" {
            return Err("插件清单 schema 需要为 wisp.plugin.v1。".into());
        }
        (root, m)
    } else {
        let root = manifest_path.strip_suffix(CLAUDE).unwrap();
        let m: ClaudeManifest = serde_json::from_slice(&files[manifest_path])
            .map_err(|_| "Claude 插件清单格式无效。")?;
        let skills = files
            .keys()
            .filter_map(|path| {
                let dir = path.strip_prefix(root)?.strip_suffix("/SKILL.md")?;
                (dir.starts_with("skills/") && dir.split('/').count() == 2).then(|| dir.to_owned())
            })
            .collect();
        (
            root,
            Manifest {
                schema: String::new(),
                display_name: m.display.unwrap_or_else(|| m.name.clone()),
                id: m.name,
                version: m.version,
                description: m.description,
                skills,
                mcp_servers: Vec::new(),
            },
        )
    };
    let sidecar = format!("{root}.mcp.json");
    if files
        .keys()
        .any(|path| path.rsplit('/').next() == Some(".mcp.json") && path != &sidecar)
    {
        return Err("MCP 声明必须位于插件根目录的 .mcp.json。".into());
    }
    if manifest
        .mcp_servers
        .iter()
        .any(|s| s.get("id").and_then(|v| v.as_str()).is_none())
    {
        return Err("Wisp 原生 MCP 声明缺少 id。".into());
    }
    let mut declarations = imports::native(&manifest.mcp_servers, credentials)?;
    if let Some(content) = files.get(&sidecar) {
        declarations.extend(imports::sidecar(content, credentials)?);
    }
    let id = &manifest.id;
    if id.is_empty()
        || id.len() > 96
        || id.starts_with('-')
        || id.ends_with('-')
        || id.contains("--")
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || !clean(id, 96, credentials)
        || !clean(&manifest.display_name, 480, credentials)
        || manifest.display_name.trim().is_empty()
        || !clean(&manifest.version, 80, credentials)
        || manifest.version.trim().is_empty()
        || !clean(&manifest.description, 2048, credentials)
        || manifest.skills.len() > 16
        || declarations.len() > 128
        || manifest.skills.is_empty() && declarations.is_empty()
    {
        return Err(
            "请核对插件 ID、名称、版本、技能目录（最多 16 项）或 MCP 声明（最多 128 项）。".into(),
        );
    }
    let mut skills = Vec::new();
    let mut ids = BTreeSet::new();
    for dir in &manifest.skills {
        if !relative(dir) {
            return Err("清单中的技能目录无效。".into());
        }
        let path = format!("{root}{dir}/SKILL.md");
        let item = skill(
            files.get(&path).ok_or("清单声明的技能缺少 SKILL.md。")?,
            credentials,
        )?;
        if Some(item.name.as_str()) != dir.rsplit('/').next() || !ids.insert(item.name.clone()) {
            return Err("技能的 name 与目录不符或在插件内重复。".into());
        }
        skills.push(item);
    }
    Ok(Package {
        key: format!("plugin:{id}"),
        kind: "plugin".into(),
        title: manifest.display_name.trim().into(),
        description: manifest.description,
        version: manifest.version,
        skills,
        declarations,
        source: String::new(),
        sha256: String::new(),
    })
}

pub(super) fn parse(source: &str, bytes: &[u8]) -> Result<Package, String> {
    if bytes.is_empty() || bytes.len() > MAX_UPLOAD {
        return Err("请选择不超过 2 MiB 的 SKILL.md 或 ZIP 文件。".into());
    }
    let credentials = CredentialSnapshot::read();
    if source.contains(['/', '\\', ':']) || !clean(source, 255, &credentials) {
        return Err("来源文件名无效。".into());
    }
    let mut package = if source.eq_ignore_ascii_case("SKILL.md") {
        standalone(skill(bytes, &credentials)?)
    } else if source.to_lowercase().ends_with(".zip") {
        from_zip(bytes, &credentials)?
    } else {
        return Err("请选择 SKILL.md 或 ZIP 文件。".into());
    };
    package.source = source.into();
    package.sha256 = format!("{:x}", Sha256::digest(bytes));
    Ok(package)
}
