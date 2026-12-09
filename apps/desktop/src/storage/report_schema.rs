use rusqlite::{Connection, Result, TransactionBehavior};

pub(super) fn initialize(conn: &mut Connection) -> Result<()> {
    conn.execute_batch(include_str!("sql/report_exports.sql"))?;
    let installed = |c: &Connection, table: &str| -> Result<bool> {
        c.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name='evidence_package')",
            [table],
            |row| row.get(0),
        )
    };
    const TABLES: [&str; 2] = ["research_report_exports", "literature_summaries"];
    if installed(conn, TABLES[0])? && installed(conn, TABLES[1])? {
        return Ok(());
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for table in TABLES {
        if !installed(&tx, table)? {
            tx.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN evidence_package TEXT"
            ))?;
        }
    }
    tx.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrading_does_not_attach_new_evidence_to_old_reports() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE literature_summaries(markdown TEXT);
            INSERT INTO literature_summaries VALUES('旧版报告');
            CREATE TABLE research_report_exports(pending_markdown TEXT);
            INSERT INTO research_report_exports VALUES('冻结的待交付报告');",
        )
        .unwrap();
        initialize(&mut db).unwrap();
        initialize(&mut db).unwrap();
        for table in ["literature_summaries", "research_report_exports"] {
            assert!(db
                .query_row(
                    &format!("SELECT evidence_package IS NULL FROM {table}"),
                    [],
                    |row| row.get::<_, bool>(0)
                )
                .unwrap());
        }
    }
}
