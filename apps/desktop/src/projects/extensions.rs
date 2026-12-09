use crate::models::CredentialSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

pub(crate) mod packages;
mod skill_metadata;
use skill_metadata::SkillDetails;
#[cfg(test)]
mod mcp_mount_tests;

const MAX_ENTRIES: usize = 512;
const MAX_CONFIG_BYTES: u64 = 256 * 1024;
const MAX_RESEARCH_SKILLS: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct ResearchSkill {
    pub name: String,
    pub description: String,
}

#[derive(Default, Serialize)]
pub(crate) struct Extensions {
    skills: Vec<String>,
    skill_details: Vec<SkillDetails>,
    mcp: Vec<String>,
    builtin_skills: Vec<&'static crate::research::paper_skills::BuiltinSkill>,
    pubmed_url: Option<&'static str>,
    wisp_mounted: bool,
    wisp_error: Option<String>,
    skills_error: Option<String>,
    mcp_error: Option<String>,
}

#[cfg(windows)]
fn guard_directory(path: &Path) -> Result<Vec<fs::File>, String> {
    crate::research::local::hold_local_directories(path)
}

#[cfg(not(windows))]
fn guard_directory(path: &Path) -> Result<(), String> {
    super::check_local_directory(path)
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法检查项目扩展文件：{error}")),
    }
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DEVICE) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn displayable(name: &str, credentials: &CredentialSnapshot) -> bool {
    !name.trim().is_empty()
        && name.len() <= 255
        && !name.chars().any(char::is_control)
        && !credentials.contains_key(name)
}

fn project_skills(
    root: &Path,
    credentials: &CredentialSnapshot,
) -> Result<Vec<SkillDetails>, String> {
    let agents = root.join(".agents");
    if metadata(&agents)?.is_none() {
        return Ok(Vec::new());
    }
    let _agents = guard_directory(&agents)?;
    let skills = agents.join("skills");
    if metadata(&skills)?.is_none() {
        return Ok(Vec::new());
    }
    let _skills = guard_directory(&skills)?;
    let entries = fs::read_dir(skills).map_err(|e| format!("无法打开 Skills 目录：{e}"))?;
    let mut details = Vec::new();
    for (index, entry) in entries.enumerate() {
        if index == MAX_ENTRIES {
            return Err(format!("Skills 目录超过 {MAX_ENTRIES} 项。"));
        }
        let entry = entry.map_err(|e| format!("无法枚举 Skills：{e}"))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !displayable(&name, credentials)
            || !kagent_core::agent::research::valid_folder_name(&name)
        {
            continue;
        }
        let folder = entry.path();
        if !metadata(&folder)?.is_some_and(|m| m.is_dir() && !linked(&m)) {
            continue;
        }
        let _package = guard_directory(&folder)?;
        let path = folder.join("SKILL.md");
        let Some(initial) = metadata(&path)?.filter(|m| m.is_file() && !linked(m)) else {
            continue;
        };
        let info = skill_metadata::describe(&path, &initial, &name, credentials);
        let (description, issue, research) = match info {
            Ok(metadata) => (Some(metadata.text), None, metadata.research),
            Err(issue) => (None, Some(issue), false),
        };
        details.push(SkillDetails {
            name,
            description,
            issue,
            research,
        });
    }
    details.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(details)
}

#[derive(Deserialize)]
struct McpFile {
    #[serde(rename = "mcpServers", default)]
    servers: BTreeMap<String, BTreeMap<String, Value>>,
}

pub(crate) fn open_regular(
    path: &Path,
    initial: &fs::Metadata,
    label: &str,
) -> Result<fs::File, String> {
    open_regular_with(initial, label, |options| options.open(path))
}

pub(super) fn open_regular_with(
    initial: &fs::Metadata,
    label: &str,
    open: impl FnOnce(&fs::OpenOptions) -> std::io::Result<fs::File>,
) -> Result<fs::File, String> {
    if !initial.is_file() || linked(initial) {
        return Err(format!("{label} 需要是项目内的普通文件。"));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(FILE_SHARE_READ);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = open(&options).map_err(|e| format!("无法打开 {label}：{e}"))?;
    let opened = file
        .metadata()
        .map_err(|e| format!("无法检查 {label}：{e}"))?;
    if !opened.is_file() || linked(&opened) {
        return Err(format!("{label} 需要是项目内的普通文件。"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if initial.dev() != opened.dev() || initial.ino() != opened.ino() {
            return Err(format!("{label} 读取期间发生变化，请重试。"));
        }
    }
    Ok(file)
}

fn mcp_bytes(root: &Path) -> Result<Option<Vec<u8>>, String> {
    let path = root.join(".mcp.json");
    let Some(initial) = metadata(&path)? else {
        return Ok(None);
    };
    let file = open_regular(&path, &initial, ".mcp.json")?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("无法读取 .mcp.json：{e}"))?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(".mcp.json 超过 256 KiB。".into());
    }
    Ok(Some(bytes))
}
pub(crate) fn project_mcp_bytes(project: &str) -> Result<Option<Vec<u8>>, String> {
    let root = project_root(project)?;
    let _root = guard_directory(root)?;
    mcp_bytes(root)
}
fn mcp_file(root: &Path) -> Result<Option<McpFile>, String> {
    let Some(bytes) = mcp_bytes(root)? else {
        return Ok(None);
    };
    // Never serialize server definitions or JSON parser messages containing user values.
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    if json.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(".mcp.json 的根需要是 JSON 对象。".into());
    }
    let config: McpFile = serde_json::from_slice(json)
        .map_err(|_| ".mcp.json 格式错误，请检查 JSON 和 mcpServers 对象。".to_string())?;
    if config.servers.len() > MAX_ENTRIES {
        return Err(format!(".mcp.json 包含超过 {MAX_ENTRIES} 个服务。"));
    }
    Ok(Some(config))
}

fn mcp_names(root: &Path, credentials: &CredentialSnapshot) -> Result<Vec<String>, String> {
    let Some(config) = mcp_file(root)? else {
        return Ok(Vec::new());
    };
    Ok(config
        .servers
        .into_keys()
        .filter(|name| displayable(name, credentials))
        .collect())
}

pub(crate) fn wisp_study_library(project: Option<&str>) -> Result<Option<String>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Transport {
        Stdio,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WispStudy {
        #[serde(rename = "type")]
        _transport: Transport,
        library: String,
    }

    let Some(project) = project else {
        return Ok(None);
    };
    let root = project_root(project)?;
    let _root = guard_directory(root)?;
    let Some(mut config) = mcp_file(root)? else {
        return Ok(None);
    };
    let Some(server) = config.servers.remove("wisp-study") else {
        return Ok(None);
    };
    let settings: WispStudy = serde_json::from_value(Value::Object(server.into_iter().collect()))
        .map_err(|_| "WispStudy 挂载需要 type 为 stdio，并填写 library。")?;
    let library = &settings.library;
    if !library.strip_prefix("L-").is_some_and(|id| {
        (1..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) || CredentialSnapshot::read().contains_key(library)
    {
        return Err("请输入 WispStudy 返回的文献库 ID。".into());
    }
    Ok(Some(settings.library))
}

pub(crate) async fn project_research_skills(
    project: Option<&str>,
) -> Result<Vec<ResearchSkill>, String> {
    let Some(project) = project.map(str::to_owned) else {
        return Ok(Vec::new());
    };
    tauri::async_runtime::spawn_blocking(move || {
        let root = project_root(&project)?;
        let _root = guard_directory(root)?;
        let credentials = CredentialSnapshot::read();
        Ok(project_skills(root, &credentials)?
            .into_iter()
            .filter(|details| details.research)
            .filter_map(|details| {
                Some(ResearchSkill {
                    name: details.name,
                    description: details.description?,
                })
            })
            .take(MAX_RESEARCH_SKILLS)
            .collect())
    })
    .await
    .map_err(|_| "项目科研技能清单读取中断。".to_string())?
}

pub(crate) async fn load_project_research_skill(
    project: Option<&str>,
    chosen: &ResearchSkill,
) -> Result<String, String> {
    let project = project
        .ok_or("请先打开项目以使用项目科研技能。")?
        .to_owned();
    let chosen = chosen.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let credentials = CredentialSnapshot::read();
        if !skill_metadata::valid_name(&chosen.name) || !displayable(&chosen.name, &credentials) {
            return Err("项目科研技能名称无效。".into());
        }
        let root = project_root(&project)?;
        let _root = guard_directory(root)?;
        let agents = root.join(".agents");
        let _agents = guard_directory(&agents)?;
        let skills = agents.join("skills");
        let _skills = guard_directory(&skills)?;
        let package = skills.join(&chosen.name);
        let _package = guard_directory(&package)?;
        let path = package.join("SKILL.md");
        let initial = metadata(&path)?.ok_or("项目科研技能已经移除。")?;
        skill_metadata::load_research(&path, &initial, &chosen, &credentials).map_err(str::to_owned)
    })
    .await
    .map_err(|_| "项目科研技能正文读取中断。".to_string())?
}

fn project_root(project: &str) -> Result<&Path, String> {
    #[cfg(windows)]
    if !kagent_core::agent::research::valid_local_research_path(project) {
        return Err("请选择带盘符的本机项目目录。".into());
    }
    Ok(Path::new(project))
}

fn discover(project: Option<&str>) -> Result<Extensions, String> {
    let Some(project) = project else {
        return Ok(Extensions::default());
    };
    let root = project_root(project)?;
    let _root = guard_directory(root)?;
    let mut found = Extensions {
        builtin_skills: crate::research::paper_skills::all().collect(),
        pubmed_url: Some(crate::research::pubmed::ENDPOINT),
        ..Extensions::default()
    };
    let credentials = CredentialSnapshot::read();
    match project_skills(root, &credentials) {
        Ok(details) => {
            found.skills = details.iter().map(|skill| skill.name.clone()).collect();
            found.skill_details = details;
        }
        Err(error) => found.skills_error = Some(error),
    }
    match mcp_names(root, &credentials) {
        Ok(names) => found.mcp = names,
        Err(error) => found.mcp_error = Some(error),
    }
    if found.mcp.iter().any(|name| name == "wisp-study") {
        match crate::research::wisp_study::Mount::for_project(Some(project)) {
            Ok(Some(_)) => found.wisp_mounted = true,
            Ok(None) => {
                found.wisp_error =
                    Some("请将 OMICFLOW_WISP_STUDY 设置为本机 WispStudy CLI 的绝对路径。".into());
            }
            Err(_) => {
                found.wisp_error =
                    Some("请检查本机 WispStudy CLI 路径及 .mcp.json 的 stdio 文献库配置。".into());
            }
        }
    }
    Ok(found)
}

#[tauri::command]
pub(crate) async fn project_extensions(project_path: Option<String>) -> Result<Extensions, String> {
    tauri::async_runtime::spawn_blocking(move || discover(project_path.as_deref()))
        .await
        .map_err(|_| "项目扩展读取中断。".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn invalid_wisp_mount_is_reported_without_revealing_configuration() {
        let root = tempdir().unwrap();
        fs::write(
            root.path().join(".mcp.json"),
            r#"{"mcpServers":{"wisp-study":{"command":"private command"}}}"#,
        )
        .unwrap();
        let found = discover(root.path().to_str()).unwrap();
        assert_eq!(found.mcp, ["wisp-study"]);
        assert!(!found.wisp_mounted && found.wisp_error.is_some());
        assert!(!serde_json::to_string(&found).unwrap().contains("private"));
    }

    #[tokio::test]
    async fn research_skill_catalog_only_offers_opted_in_metadata_and_loads_one_body() {
        let root = tempdir().unwrap();
        let skills = root.path().join(".agents/skills");
        for (name, header, body) in [
            ("manual-review", "", "仅在项目清单中显示"),
            (
                "research-review",
                "metadata: {omicflow-research: \"true\"}\r\n",
                "按数据划分检查实验偏差。",
            ),
            (
                "broken-body",
                "metadata: {omicflow-research: \"true\"}\r\n",
                "",
            ),
        ] {
            fs::create_dir_all(skills.join(name)).unwrap();
            fs::write(
                skills.join(name).join("SKILL.md"),
                format!("---\r\nname: {name}\r\ndescription: 研究流程\r\n{header}---\r\n{body}"),
            )
            .unwrap();
        }
        let project = root.path().to_str();
        let candidates = project_research_skills(project).await.unwrap();
        let selected = candidates
            .iter()
            .find(|skill| skill.name == "research-review")
            .unwrap();
        assert_eq!(selected.description, "研究流程");
        assert_eq!(candidates.len(), 2);
        assert_eq!(
            load_project_research_skill(project, selected)
                .await
                .unwrap(),
            "按数据划分检查实验偏差。"
        );
        let mut stale = selected.clone();
        stale.description = "过期的描述".into();
        assert!(load_project_research_skill(project, &stale).await.is_err());
        stale.name = "../../outside".into();
        assert!(load_project_research_skill(project, &stale).await.is_err());
        let bad = candidates
            .iter()
            .find(|skill| skill.name == "broken-body")
            .unwrap();
        assert!(load_project_research_skill(project, bad).await.is_err());

        let path = skills.join("research-review/SKILL.md");
        let header = "---\nname: research-review\ndescription: 研究流程\nmetadata: {omicflow-research: \"true\"}\n---\n";
        fs::write(&path, format!("{header}{}", "x".repeat(8 * 1024 + 1))).unwrap();
        assert!(load_project_research_skill(project, selected)
            .await
            .unwrap_err()
            .contains("8 KiB"));
        fs::write(&path, header.replace("\"true\"", "\"false\"") + "正常正文").unwrap();
        assert!(load_project_research_skill(project, selected)
            .await
            .is_err());
    }

    #[test]
    fn empty_project_and_unselected_workspace_are_read_only() {
        let tmp = tempdir().unwrap();
        for project in [None, tmp.path().to_str()] {
            let found = discover(project).unwrap();
            assert!(found.skills.is_empty() && found.mcp.is_empty());
            assert!(found.skills_error.is_none() && found.mcp_error.is_none());
        }
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
        assert!(discover(Some("../elsewhere")).is_err());
    }

    #[test]
    fn returns_only_sorted_names_and_skips_unrelated_items() {
        let tmp = tempdir().unwrap();
        let skills = tmp.path().join(".agents/skills");
        for name in ["zeta", "baseline"] {
            fs::create_dir_all(skills.join(name)).unwrap();
            fs::write(skills.join(name).join("SKILL.md"), b"private instructions").unwrap();
        }
        fs::create_dir_all(skills.join("empty")).unwrap();
        fs::write(skills.join("notes.md"), "not a package").unwrap();
        fs::write(tmp.path().join(".mcp.json"),
            b"\xef\xbb\xbf{\"mcpServers\":{\"zotero\":{\"command\":\"private binary\"},\"papers\":{\"env\":{\"KEY\":\"private credential\"}}}}"
        ).unwrap();
        let found = discover(tmp.path().to_str()).unwrap();
        assert_eq!(found.skills, ["baseline", "zeta"]);
        assert_eq!(found.mcp, ["papers", "zotero"]);
        assert!(found.skills_error.is_none() && found.mcp_error.is_none());
        assert!(!serde_json::to_string(&found).unwrap().contains("private"));
    }

    #[test]
    fn skill_metadata_reports_local_errors_and_serializes_only_public_fields() {
        let tmp = tempdir().unwrap();
        let skills = tmp.path().join(".agents/skills");
        for (name, header, body) in [
            ("forecast-review", "\u{feff}---\r\nname: forecast-review\r\ndescription: >-\r\n  检查数据划分\r\n  并记录基线。\r\nmetadata: {internal: 'hidden extra field'}\r\n---\r\n", vec![0xff; 32768]),
            ("mismatch", "---\nname: other-name\ndescription: hidden mismatch value\n---\n", Vec::new()),
            ("legacy", "", b"hidden body without frontmatter".to_vec()),
            ("paper-close-reading", "---\nname: paper-close-reading\ndescription: hidden collision value\n---\n", Vec::new()),
        ] {
            let folder = skills.join(name);
            fs::create_dir_all(&folder).unwrap();
            let mut content = header.as_bytes().to_vec();
            content.extend(body);
            fs::write(folder.join("SKILL.md"), content).unwrap();
        }
        let found = discover(tmp.path().to_str()).unwrap();
        assert_eq!(
            found.skills,
            [
                "forecast-review",
                "legacy",
                "mismatch",
                "paper-close-reading"
            ]
        );
        assert!(found.skills_error.is_none());
        let rows = &found.skill_details;
        assert_eq!(
            rows[0].description.as_deref(),
            Some("检查数据划分 并记录基线。")
        );
        assert!(rows[0].issue.is_none());
        for (row, issue) in rows[1..].iter().zip(["YAML 头部", "不一致", "冲突"]) {
            assert!(row.issue.unwrap().contains(issue));
            assert!(row.description.is_none());
        }
        let response = serde_json::to_string(&found).unwrap();
        assert!(!response.contains("hidden"));
        assert!(response.contains("skill_details"));
    }

    #[test]
    fn broken_or_oversized_mcp_does_not_hide_skills_or_echo_config() {
        let tmp = tempdir().unwrap();
        let skill = tmp.path().join(".agents/skills/metadata");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), []).unwrap();
        for bytes in [
            b"[]".to_vec(),
            br#"{"mcpServers":"private token"}"#.to_vec(),
            vec![b' '; MAX_CONFIG_BYTES as usize + 1],
        ] {
            fs::write(tmp.path().join(".mcp.json"), bytes).unwrap();
            let found = discover(tmp.path().to_str()).unwrap();
            assert_eq!(found.skills, ["metadata"]);
            assert!(found.mcp.is_empty() && found.mcp_error.is_some());
            assert!(!serde_json::to_string(&found).unwrap().contains("private"));
        }
    }

    #[test]
    fn referenced_skills_directories_are_not_followed_outside_the_project() {
        let tmp = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let skill = outside.path().join("skills/other");
        fs::create_dir_all(&skill).unwrap();
        fs::write(skill.join("SKILL.md"), []).unwrap();
        let link = tmp.path().join(".agents");
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        fs::write(
            tmp.path().join(".mcp.json"),
            br#"{"mcpServers":{"papers":{}}}"#,
        )
        .unwrap();
        let found = discover(tmp.path().to_str()).unwrap();
        assert!(found.skills.is_empty() && found.skills_error.is_some());
        assert_eq!(found.mcp, ["papers"]);
    }
}
