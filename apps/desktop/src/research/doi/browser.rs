use crate::{
    models::CredentialSnapshot,
    research::{pubmed, sources},
    storage::{chat::ChatStore, research_settings},
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::PathBuf, process::Stdio};

const SECTION: &str = "research_browser";

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Browser {
    #[default]
    System,
    Edge,
    Chrome,
    Firefox,
}

impl Browser {
    fn installed(self) -> Option<PathBuf> {
        #[cfg(windows)]
        {
            let relative = match self {
                Self::System => return None,
                Self::Edge => "Microsoft/Edge/Application/msedge.exe",
                Self::Chrome => "Google/Chrome/Application/chrome.exe",
                Self::Firefox => "Mozilla Firefox/firefox.exe",
            };
            ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|root| root.join(relative))
                .find(|p| p.is_file())
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Block {
    domain: String,
    reason: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct BrowserSettings {
    browser: Browser,
    auto_open: bool,
    blocked: Vec<Block>,
    preferred: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct BrowserView {
    settings: BrowserSettings,
    available: Vec<Browser>,
}

fn view(settings: BrowserSettings) -> BrowserView {
    let available = [
        Browser::System,
        Browser::Edge,
        Browser::Chrome,
        Browser::Firefox,
    ]
    .into_iter()
    .filter(|b| *b == Browser::System || b.installed().is_some())
    .collect();
    BrowserView {
        settings,
        available,
    }
}

fn domain(input: &str) -> Result<String, String> {
    let value = input.trim().trim_end_matches('.').to_ascii_lowercase();
    let valid = value.len() <= 253
        && value.contains('.')
        && value
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.bytes().any(|b| b.is_ascii_alphabetic()))
        && value.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    valid
        .then_some(value)
        .ok_or("请输入域名，例如 pubmed.ncbi.nlm.nih.gov。".into())
}

fn matches(host: &str, rule: &str) -> bool {
    host == rule
        || host
            .strip_suffix(rule)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

impl BrowserSettings {
    fn checked(mut self) -> Result<Self, String> {
        if self.preferred.is_empty() && self.blocked.is_empty() {
            return Ok(self);
        }
        if self.preferred.len() > 40 || self.blocked.len() > 40 {
            return Err("每份域名名单最多 40 项。".into());
        }
        let keys = CredentialSnapshot::read();
        let mut seen = HashSet::new();
        for block in &mut self.blocked {
            if keys.contains_key(&block.domain) || keys.contains_key(&block.reason) {
                return Err("域名规则不能包含凭据。".into());
            }
            block.domain = domain(&block.domain)?;
            block.reason = block.reason.trim().to_owned();
            if block.reason.chars().count() > 160 || block.reason.chars().any(char::is_control) {
                return Err("禁用原因最多 160 个单行字符。".into());
            }
            if !seen.insert(block.domain.clone()) {
                return Err("禁用名单中有重复域名。".into());
            }
        }
        for preference in &mut self.preferred {
            if keys.contains_key(preference) {
                return Err("域名规则不能包含凭据。".into());
            }
            *preference = domain(preference)?;
            if self.blocked.iter().any(|b| matches(preference, &b.domain)) {
                return Err("优先域名已包含在禁用规则中。".into());
            }
            if !seen.insert(preference.clone()) {
                return Err("优先名单中有重复域名。".into());
            }
        }
        Ok(self)
    }

    fn blocked_reason(&self, url: &Url) -> Option<String> {
        let host = url.host_str()?;
        let block = self
            .blocked
            .iter()
            .filter(|b| matches(host, &b.domain))
            .max_by_key(|b| b.domain.len())?;
        let reason = if block.reason.is_empty() {
            "已在浏览器设置中禁用"
        } else {
            &block.reason
        };
        Some(format!("{host} · {reason}"))
    }

    fn preferred_url(&self, urls: &[String]) -> Result<Url, String> {
        let mut blocked = None;
        let candidates = urls
            .iter()
            .filter_map(|s| {
                if pubmed::id_from_url(s).is_some() {
                    Url::parse(s).ok()
                } else {
                    sources::citation_url(s)
                }
            })
            .filter(|url| {
                if let Some(reason) = self.blocked_reason(url) {
                    blocked.get_or_insert(reason);
                    false
                } else {
                    true
                }
            });
        candidates
            .min_by_key(|url| {
                self.preferred
                    .iter()
                    .position(|rule| matches(url.host_str().unwrap_or_default(), rule))
                    .unwrap_or(usize::MAX)
            })
            .ok_or_else(|| blocked.unwrap_or_else(|| "没有可打开的受支持科研来源。".into()))
    }
}

async fn read(store: &ChatStore) -> Result<BrowserSettings, String> {
    store
        .run(|conn| research_settings::read::<BrowserSettings>(&conn, SECTION)?.checked())
        .await
}

#[tauri::command]
pub(crate) async fn get_browser_settings(
    store: tauri::State<'_, ChatStore>,
) -> Result<BrowserView, String> {
    Ok(view(read(&store).await?))
}

#[tauri::command]
pub(crate) async fn save_browser_settings(
    settings: BrowserSettings,
    store: tauri::State<'_, ChatStore>,
) -> Result<BrowserView, String> {
    let settings = settings.checked()?;
    if settings.browser != Browser::System && settings.browser.installed().is_none() {
        return Err("未检测到所选浏览器，请选择已安装的浏览器。".into());
    }
    let saved = settings.clone();
    store
        .run(move |conn| research_settings::write(&conn, SECTION, &saved))
        .await?;
    Ok(view(settings))
}

async fn launch(browser: Browser, url: Url) -> Result<(), String> {
    if crate::models::contains_provider_key(url.as_str()) {
        return Err("来源链接不能包含凭据。".into());
    }
    if browser == Browser::System {
        return super::open_source(url).await;
    }
    let executable = browser
        .installed()
        .ok_or("所选浏览器当前不可用，请在设置中更换浏览器。")?;
    let mut child = crate::model_credentials::command_without_model_keys(executable)
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动所选浏览器。")?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

pub(super) async fn open(store: &ChatStore, url: Url) -> Result<(), String> {
    let settings = read(store).await?;
    if let Some(reason) = settings.blocked_reason(&url) {
        return Err(reason);
    }
    launch(settings.browser, url).await
}

#[tauri::command]
pub(crate) async fn open_preferred_research_source(
    urls: Vec<String>,
    automatic: bool,
    store: tauri::State<'_, ChatStore>,
) -> Result<bool, String> {
    if urls.is_empty() || urls.len() > 512 {
        return Err("本轮需要 1–512 条科研来源链接。".into());
    }
    let settings = read(&store).await?;
    if automatic && !settings.auto_open {
        return Ok(false);
    }
    let url = settings.preferred_url(&urls)?;
    launch(settings.browser, url).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_rank_verified_links_and_blocks_cover_only_domain_boundaries() {
        let mut choices = BrowserSettings::default();
        choices.blocked.push(Block {
            domain: "nih.gov".into(),
            reason: "机构限制".into(),
        });
        choices.preferred = vec!["arxiv.org".into(), "doi.org".into()];
        let pmid = "https://pubmed.ncbi.nlm.nih.gov/123/";
        let doi = "https://doi.org/10.1234/original";
        let article = "https://arxiv.org/abs/1200.0001";
        let external = "https://arxiv.org.unrelated.test/abs/123";
        let urls = [pmid, external, doi, article].map(str::to_owned);
        assert_eq!(choices.preferred_url(&urls).unwrap().as_str(), article);
        assert_eq!(choices.preferred_url(&urls[..3]).unwrap().as_str(), doi);
        assert!(choices
            .preferred_url(&urls[..2])
            .unwrap_err()
            .contains("机构限制"));
        assert!(!matches("unrelatednih.gov", "nih.gov"));
        assert!(!matches("nih.gov.unrelated.test", "nih.gov"));
        choices.preferred.clear();
        assert_eq!(choices.preferred_url(&urls).unwrap().as_str(), doi);
        assert!(choices
            .preferred_url(&["file:///private".into(), "https://elsewhere.test/".into()])
            .is_err());
    }

    #[tokio::test]
    async fn saved_rules_survive_reopen_and_block_manual_legacy_urls_without_launch() {
        let dir = tempfile::tempdir().unwrap();
        let store = ChatStore::new(dir.path().to_owned());
        assert!(!read(&store).await.unwrap().auto_open);
        let configured = BrowserSettings {
            blocked: vec![Block {
                domain: "DOI.ORG.".into(),
                reason: "单位约定".into(),
            }],
            ..Default::default()
        }
        .checked()
        .unwrap();
        store
            .run(move |conn| research_settings::write(&conn, SECTION, &configured))
            .await
            .unwrap();
        let reopened = ChatStore::new(dir.path().to_owned());
        let error = open(
            &reopened,
            super::super::resolver_url("10.1234/a#b").unwrap(),
        )
        .await
        .unwrap_err();
        assert!(error.contains("单位约定"));
        let stored = read(&reopened).await.unwrap();
        assert_eq!(stored.blocked[0].domain, "doi.org");
        let conflicting = BrowserSettings {
            preferred: vec!["sub.doi.org".into()],
            ..stored
        };
        assert!(conflicting.checked().is_err());
        for invalid in [
            "https://doi.org",
            "*.org",
            "localhost",
            "127.0.0.1",
            "-x.org",
            "name@example.org",
            "doi.org/path",
        ] {
            assert!(domain(invalid).is_err());
        }
    }
}
