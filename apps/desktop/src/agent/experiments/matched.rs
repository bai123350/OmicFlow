//! Start only the checked, parameter-free comparison shipped with this build.
use super::{
    catalog, dispatch, helper, records, run_packet, transport, ChatStore, Dispatcher, Recipe, Run,
};
use crate::storage::studies;
use rusqlite::TransactionBehavior;
use sha2::{Digest, Sha256};

pub(super) struct Request {
    pub spoken: bool,
    pub project: String,
    pub session: i64,
    pub study: i64,
    pub id: String,
    pub matrix: String,
    pub samples: String,
}

fn bundled(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Request {
    pub(super) fn select(&self, recipes: Vec<Recipe>) -> Result<(Recipe, String), String> {
        let script = bundled(include_bytes!(
            "../../../../../examples/group-comparison/compare.py"
        ));
        let reader = bundled(include_bytes!("../../../../../remote/kagent_comparison.py"));
        let mut picked = None;
        for recipe in recipes {
            let Some(lock) = &recipe.environment_lock else {
                continue;
            };
            if recipe.validate().is_err()
                || recipe.script_sha256 != script
                || recipe.dataset_output.is_some()
                || !recipe.parameters.is_empty()
                || lock.companions.len() != 1
                || lock.companions.get("samples") != Some(&self.samples)
                || lock.manifest.get("comparison_sha256") != Some(&reader)
            {
                continue;
            }
            for (alias, sha) in &lock.inputs {
                if sha == &self.matrix {
                    if picked.is_some() {
                        return Err("多个登记输入匹配，未自动选择主机或配方。".into());
                    }
                    picked = Some((recipe.clone(), alias.clone()));
                }
            }
        }
        picked.ok_or_else(||"未找到唯一可用的锁定配方。请核对内置 compare.py、辅助程序、矩阵和 samples 附加文件的版本。".into())
    }

    pub(super) async fn submit(
        self,
        store: &ChatStore,
        routes: &Dispatcher,
    ) -> Result<Run, String> {
        records::check_id(&self.id)?;
        studies::verify_comparison(
            store,
            &self.project,
            self.session,
            self.study,
            &self.matrix,
            &self.samples,
            self.spoken,
        )
        .await?;
        let (recipe, input) = self.select(catalog::recipes(store, &self.project).await?)?;
        let path = helper(routes, &recipe.host)?;
        let run = store
            .run(move |mut conn| {
                let tx = conn
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .map_err(catalog::db)?;
                records::initialize(&tx)?;
                studies::verify_comparison_in(
                    &tx,
                    &self.project,
                    self.session,
                    self.study,
                    &self.matrix,
                    &self.samples,
                    self.spoken,
                )?;
                let (current, alias) = self.select(catalog::all(&tx, &self.project)?)?;
                if current != recipe || alias != input {
                    return Err("登记配方已改变，未执行比较。".into());
                }
                let mut intended = Run {
                    run_id: self.id,
                    project: self.project,
                    session_id: self.session,
                    input,
                    params: Default::default(),
                    timeout_seconds: recipe.max_seconds.min(300),
                    recipe,
                    helper: path,
                    question: Some(format!("课题 #{} · 已锁定的两组比较", self.study)),
                    baseline_id: None,
                    expected_input_sha256: Some(self.matrix),
                    replication_id: None,
                    receipt: None,
                };
                intended.recipe.check_selection(
                    &intended.input,
                    &intended.params,
                    intended.timeout_seconds,
                )?;
                transport::command(
                    &intended.recipe.host,
                    &intended.helper,
                    "start",
                    &run_packet(&intended)?,
                )?;
                if let Some(mut previous) = records::lookup(
                    &tx,
                    &intended.project,
                    intended.session_id,
                    &intended.run_id,
                )? {
                    let receipt = previous.receipt.take();
                    if previous != intended {
                        return Err("请求编号已绑定其他运行，未执行比较。".into());
                    }
                    intended.receipt = receipt;
                } else {
                    records::insert(&tx, &intended)?;
                }
                tx.commit().map_err(catalog::db)?;
                Ok(intended)
            })
            .await?;
        dispatch::submit(store, run).await
    }
}

#[test]
fn registration_name_cannot_substitute_for_method_or_input_identity() {
    use super::environment;
    use std::collections::BTreeMap;
    let matrix = "a".repeat(64);
    let samples = "b".repeat(64);
    let request = Request {
        spoken: true,
        project: "A".into(),
        session: 1,
        study: 1,
        id: uuid::Uuid::new_v4().to_string(),
        matrix: matrix.clone(),
        samples: samples.clone(),
    };
    let mut manifest: BTreeMap<String, String> = [
        ("profile", "python-stdlib-v1"),
        ("system", "Linux"),
        ("threads", "1"),
        ("timezone", "UTC"),
        ("python", "3.10"),
        ("executable", "/usr/bin/python3"),
        ("kernel", "test"),
        ("machine", "x86_64"),
        ("libc", "test"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect();
    for key in [
        "executable_sha256",
        "stdlib_sha256",
        "runner_sha256",
        "probe_sha256",
    ] {
        manifest.insert(key.into(), "f".repeat(64));
    }
    manifest.insert(
        "comparison_sha256".into(),
        bundled(include_bytes!("../../../../../remote/kagent_comparison.py")),
    );
    let lock = environment::Lock {
        sha256: bundled(&serde_json::to_vec(&manifest).unwrap()),
        manifest,
        inputs: [("main".into(), matrix)].into(),
        companions: [("samples".into(), samples)].into(),
    };
    let recipe = Recipe {
        name: "anything".into(),
        host: "node-a".into(),
        root: "/project".into(),
        script: "program.py".into(),
        script_sha256: bundled(include_bytes!(
            "../../../../../examples/group-comparison/compare.py"
        )),
        dataset_output: None,
        input_check: None,
        environment_lock: Some(lock),
        max_seconds: 40,
        parameters: BTreeMap::new(),
        inputs: [("main".into(), "matrix.csv".into())].into(),
        companions: [("samples".into(), "samples.csv".into())].into(),
    };
    assert_eq!(request.select(vec![recipe.clone()]).unwrap().1, "main");
    let mut same = recipe.clone();
    same.name = "another".into();
    assert!(request.select(vec![recipe.clone(), same]).is_err());
    let mut altered = recipe.clone();
    altered.script_sha256 = "0".repeat(64);
    assert!(request.select(vec![altered]).is_err());
    let mut altered = recipe.clone();
    altered
        .environment_lock
        .as_mut()
        .unwrap()
        .companions
        .insert("samples".into(), "d".repeat(64));
    assert!(request.select(vec![altered]).is_err());
    let mut altered = recipe.clone();
    altered
        .environment_lock
        .as_mut()
        .unwrap()
        .inputs
        .insert("main".into(), "d".repeat(64));
    assert!(request.select(vec![altered]).is_err());
    let mut altered = recipe.clone();
    altered.parameters.insert("option".into(), vec!["1".into()]);
    assert!(request.select(vec![altered]).is_err());
}
