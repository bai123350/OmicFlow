use super::*;

impl ProjectStore {
    pub(crate) async fn deliver_matrix(
        &self,
        project: String,
        csv: String,
        bib: String,
    ) -> Result<(String, String), String> {
        self.run(move |store| {
            store.in_report_directory(&project, true, |directory| {
                let write = |extension: &str, body: &str| {
                    let bytes = body.as_bytes();
                    let hash = format!("{:x}", Sha256::digest(bytes));
                    let path = directory.join(format!("OmicFlow-evidence-{hash}.{extension}"));
                    publish(directory, &path, bytes, &hash)?;
                    Ok::<String, String>(path.to_string_lossy().into_owned())
                };
                let bib_path = write("bib", &bib)?;
                let csv_path = write("csv", &csv)?;
                Ok((csv_path, bib_path))
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn matrix_export_preserves_existing_revisions_and_refuses_modified_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ProjectStore::new(tmp.path().join("app"));
        let p = store.test_project(tmp.path(), "证据表");
        let send =
            |body: &str| store.deliver_matrix(p.clone(), body.to_string(), "@misc{record}".into());
        let (first, bib) = send("0").await.unwrap();
        assert_eq!(
            Path::new(&first).parent().unwrap(),
            Path::new(&p).join("reports")
        );
        let (next, same_bib) = send("1").await.unwrap();
        assert_ne!(first, next);
        assert_eq!(bib, same_bib);
        assert!(first.ends_with(".csv") && bib.ends_with(".bib"));
        assert_eq!(fs::read_to_string(&first).unwrap(), "0");
        fs::write(&first, "edited").unwrap();
        assert!(send("0").await.is_err());
        assert_eq!(fs::read_to_string(&first).unwrap(), "edited");
    }
}
