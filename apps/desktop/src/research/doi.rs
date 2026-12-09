use crate::storage::chat::ChatStore;
use reqwest::Url;
pub(crate) mod browser;

/// Build only DOI resolver URLs. A legacy DOI suffix can itself contain URL
/// delimiters, so append its raw path segments instead of interpolating a URL.
pub(crate) fn resolver_url(doi: &str) -> Option<Url> {
    let (prefix, suffix) = doi.split_once('/')?;
    let mut numbers = prefix.strip_prefix("10.")?.split('.');
    let registrant = numbers.next()?;
    if doi.len() > 2048
        || !(4..=9).contains(&registrant.len())
        || !registrant.bytes().all(|b| b.is_ascii_digit())
        || !numbers.all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        || suffix.is_empty()
        || suffix.contains('\\')
        || suffix.chars().any(|c| c.is_control() || c.is_whitespace())
        || suffix.split('/').any(|part| matches!(part, "." | ".."))
    {
        return None;
    }
    let mut url = Url::parse("https://doi.org/").ok()?;
    url.path_segments_mut().ok()?.extend(doi.split('/'));
    Some(url)
}

fn checked_url(doi: &str) -> Result<Url, String> {
    resolver_url(doi).ok_or_else(|| "DOI 格式无效，无法打开来源。".to_owned())
}

#[tauri::command]
pub(crate) async fn open_literature_doi(
    doi: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<(), String> {
    browser::open(&store, checked_url(&doi)?).await
}

#[tauri::command]
pub(crate) async fn open_pubmed_record(
    pmid: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<(), String> {
    if !super::pubmed::valid_pmid(&pmid) {
        return Err("PubMed 记录需要有效的 PMID。".into());
    }
    let url = Url::parse(&format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/"))
        .map_err(|_| "PubMed 来源地址无效。".to_owned())?;
    browser::open(&store, url).await
}

#[tauri::command]
pub(crate) async fn open_research_source(
    url: String,
    store: tauri::State<'_, ChatStore>,
) -> Result<(), String> {
    let source = super::sources::citation_url(&url).ok_or("科研来源地址不在支持的来源范围内。")?;
    browser::open(&store, source).await
}

#[cfg(windows)]
async fn open_source(url: Url) -> Result<(), String> {
    shell_open(&url).map_err(|code| format!("系统浏览器未能打开文献来源（错误码 {code}）。"))
}

#[cfg(windows)]
pub(super) fn shell_open(url: &Url) -> Result<(), isize> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

    let target: Vec<_> = url.as_str().encode_utf16().chain(Some(0)).collect();
    // SAFETY: both UTF-16 strings are NUL terminated, the URL lives through
    // this call, and the optional parent, parameters and directory are null.
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            windows_sys::core::w!("open"),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result > 32 {
        Ok(())
    } else {
        Err(result)
    }
}

#[cfg(not(windows))]
async fn open_source(url: Url) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let status = crate::model_credentials::command_without_model_keys(opener)
        .arg(url.as_str())
        .status()
        .await
        .map_err(|e| format!("无法启动系统浏览器：{e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("系统浏览器未能打开文献来源。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doi_identifiers_are_encoded_as_resolver_paths_only() {
        let url = checked_url("10.1234.5/X/实?#%").unwrap();
        assert_eq!(
            url.as_str(),
            "https://doi.org/10.1234.5/X/%E5%AE%9E%3F%23%25"
        );
        assert_eq!(
            checked_url("10.1234/%2e%2e/x").unwrap().path(),
            "/10.1234/%252e%252e/x"
        );
        for invalid in [
            "https://elsewhere.test/",
            "file:///a",
            "10.a/b",
            "10.1234/",
            "10.1234/../x",
            "10.1234/./x",
            "10.1234/x\\path",
            "10.1234/x\nnext",
            "10.1234/x\0",
        ] {
            assert!(checked_url(invalid).is_err(), "{invalid:?}");
        }
    }
}
