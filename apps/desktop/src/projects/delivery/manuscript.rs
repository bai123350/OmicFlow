use super::*;

impl ProjectStore {
    pub(crate) async fn deliver_manuscript_meta(
        &self,
        project: String,
        csl: String,
        review: String,
    ) -> Result<(String, String), String> {
        self.run(move |store| {
            store.in_report_directory(&project, true, |directory| {
                let write = |text: String, ext: &str| -> Result<String, String> {
                    let bytes = text.as_bytes();
                    let digest = format!("{:x}", Sha256::digest(bytes));
                    let path = directory.join(format!("OmicFlow-manuscript-{digest}.{ext}"));
                    publish(directory, &path, bytes, &digest)?;
                    Ok(path.to_string_lossy().into_owned())
                };
                Ok((write(csl, "csl.json")?, write(review, "review.md")?))
            })
        })
        .await
    }
}
