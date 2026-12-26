//! A fixed, offline protocol exercise. Use the real worker claim and archive,
//! the same typed requests as the desktop, and both export serializers.
use super::*;

#[test]
fn joint_receipt_to_public_matrix_rechecks_only_the_corrected_paper() -> Result<(), String> {
    let c = crate::storage::test_connection();
    let request = "23456789-1234-4123-8234-123456789012";
    let study = worker::enqueue(&c, "A", 1, None, request, "urban temperature")?;
    assert_eq!(
        joint::followup(&c, "A", Some(1), request)?.0.state,
        "queued"
    );
    // The discovery index retains both database records for two of the ten papers.
    let papers = (0..10)
        .map(|i| {
            let lane = if i == 1 { "counter" } else { "primary" };
            let mut sources = vec![json!({"database":"Crossref","lane":lane})];
            if let Some(delta) = ["0", "2.5"].get(i) {
                sources.push(json!({"database":"PubMed","lane":lane,
                    "abstract":{"text":format!("Temperature: {delta} °C. Protected appendix.")}}));
            }
            json!({"title":format!("Site {i}"),"lanes":[lane],
                "identifiers":[format!("https://doi.org/10.1234/park{i}")],"sources":sources})
        })
        .collect::<Vec<_>>();
    worker::finish_fixture(
        &c,
        json!({"status":"partial","question":"urban temperature","papers":papers,
        "datasets":[{"title":"observations"}],"summary":"one unavailable provider"}),
    )?;
    let receipt = joint::followup(&c, "A", Some(1), request)?.0;
    assert_eq!(receipt.state, "partial");
    assert!(receipt.papers[0].primary && receipt.papers[1].counter);
    let version = receipt.version.unwrap();
    let screen = |v| screening::run(&c, "A", 1, serde_json::from_value(v).unwrap());
    let list = screen(
        json!({"action":"create","study":study,"revision":0,"include":"temperature","exclude":"","versions":[version]}),
    )?;
    let rows = list["current"]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 10);
    let total: usize = rows
        .iter()
        .map(|r| r["sources"].as_array().unwrap().len())
        .sum();
    assert_eq!(total, 12);
    assert_eq!(rows[2]["suggestion"], "review");
    let ids: Vec<_> = rows.iter().map(|r| r["id"].clone()).collect();
    let mut selection = list;
    for (range, decision, reason) in [
        (0..4, "include", "eligible sites"),
        (4..7, "exclude", "no control area"),
        (7..9, "review", "check design"),
    ] {
        selection = screen(json!({
            "action":"decide","study":study,"round":1,"revision":selection["revision"],
            "ids":ids[range],"decision":decision,"reason":reason
        }))?;
    }
    assert_eq!(selection["current"]["rows"][9]["decision"], "pending");
    let list_csv = screen(
        json!({"action":"export","study":study,"round":1,"revision":selection["revision"]}),
    )?;
    let matrix = |v| execute(&c, "A", 1, serde_json::from_value(v).unwrap());
    let read = || matrix(json!({"action":"read","study":study,"round":1})).map(|x| x.0);
    let list_csv = list_csv["csv"].as_str().unwrap();
    assert_eq!(list_csv.matches("no control area").count(), 3);
    let mut state = matrix(json!({
        "action":"fields","study":study,"round":1,"revision":read()?["revision"],
        "fields":["Temperature"]
    }))?
    .0;
    let admitted = state["papers"].as_array().unwrap();
    assert_eq!(admitted.len(), 4);
    for (paper, id) in admitted.iter().zip(&ids) {
        assert_eq!(paper["id"], *id);
        assert!(list_csv.contains(paper["key"].as_str().unwrap()));
    }
    for (i, delta) in ["0", "2.5"].iter().enumerate() {
        let paper = &state["papers"][i];
        let source = &paper["sources"][1];
        assert_eq!(source["version"], version);
        state = matrix(json!({
            "action":"cell","study":study,"round":1,"revision":state["revision"],
            "paper":paper["id"],"field":"Temperature","condition":"",
            "value":{"state":"reported","raw":delta,"unit":"°C","version":version,"locator":source["locator"],
            "quote":format!("Temperature: {delta} °C."),"confirmed":true,
            "pdf":{"page":2,"bounds":[100,200,300,400],"sha256":"b".repeat(64),"text":format!("Site A {delta}"),
                "ocr":{"engine":"Windows.Media.Ocr/123","language":"en-US"}}}
        }))?.0;
    }
    let export = |state: &Value| {
        matrix(
            json!({"action":"export","study":study,"round":1,"revision":state["revision"],"fields":["Temperature"]}),
        )
    };
    let original = export(&state)?.1.unwrap();
    assert!(original.csv.contains("Temperature.pdf_sha256"));
    assert!(original.csv.contains(&"b".repeat(64)));
    assert!(original.csv.contains("100 200 300 400"));
    assert!(original.csv.contains("Windows.Media.Ocr/123") && original.csv.contains("en-US"));
    assert!(!original.csv.contains("Site A 2.5"));
    let region = PdfRegion {
        sha256: "b".repeat(64),
        page: 1,
        bounds: [10, 20, 30, 40],
        text: "Site A -12.5".into(),
        ocr: None,
    };
    assert!(!region.supports("2.5"));
    assert!(region.supports("-12.5"));
    assert!(!PdfRegion {
        bounds: [30, 20, 10, 40],
        ..region
    }
    .supports("-12.5"));
    let audit = coverage(&c, "A", 1)?;
    assert_eq!(audit["total"], 4);
    assert_eq!(audit["counts"]["confirmed"], 2);
    assert_eq!(audit["counts"]["unread"], 2);
    assert_eq!(original.bib.matches("@misc{").count(), 4);
    assert_eq!(original.csv.matches("\"unread\"").count(), 2);
    for paper in state["papers"].as_array().unwrap() {
        let key = paper["key"].as_str().unwrap();
        assert!(original.csv.contains(key) && original.bib.contains(key));
    }
    assert!(original.csv.contains("\"0\"") && original.csv.contains("\"2.5\""));
    assert!(
        !original.csv.contains("Protected appendix")
            && !original.bib.contains("Protected appendix")
    );
    validation::apply(
        &c,
        "A",
        1,
        study,
        validation::Action::Notice {
            target: version,
            source_id: Some(1),
            state: "corrected".into(),
            reason: "figure changed".into(),
            source: "publisher".into(),
        },
    )?;
    assert!(export(&state).is_err());
    let revised = read()?;
    let audit = coverage(&c, "A", 1)?;
    assert_eq!(audit["counts"]["confirmed"], 1);
    assert_eq!(audit["counts"]["stale"], 1);
    assert_eq!(revised["rows"][0]["cells"]["Temperature"]["stale"], true);
    assert_eq!(revised["rows"][1]["cells"]["Temperature"]["stale"], false);
    let checked = export(&revised)?.1.unwrap();
    assert!(!checked.csv.contains("\"0\"") && checked.csv.contains("\"2.5\""));
    let receipt = joint::followup(&c, "A", Some(1), request)?.0;
    assert!(receipt.papers[0].blocked && receipt.papers[0].urls.is_empty());
    assert!(!receipt.papers[1].blocked && !receipt.datasets[0].blocked);
    Ok(())
}
