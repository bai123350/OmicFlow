use super::*;

impl ProjectStore {
    pub(crate) async fn deliver_screening(
        &self,
        project: String,
        content: String,
        csl: bool,
    ) -> Result<String, String> {
        self.run(move |store| {
            store.in_report_directory(&project, true, |directory| {
                let bytes = content.as_bytes();
                let digest = format!("{:x}", Sha256::digest(bytes));
                let ext = if csl { "csl.json" } else { "csv" };
                let path = directory.join(format!("OmicFlow-screening-{digest}.{ext}"));
                publish(directory, &path, bytes, &digest)?;
                Ok(path.to_string_lossy().into_owned())
            })
        })
        .await
    }
}
