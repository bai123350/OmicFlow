//! Optional human annotations live separately from immutable evidence.
//! Pin both endpoints to their version digest and locator. A future record
//! with the same label cannot inherit an older annotation.
use super::*;

const TABLE: &str = "CREATE TABLE IF NOT EXISTS desktop_graph_links(
    project TEXT NOT NULL,study INTEGER NOT NULL,src TEXT NOT NULL,dst TEXT NOT NULL,
    note TEXT NOT NULL,digest TEXT NOT NULL,
    PRIMARY KEY(study,src,dst),
    FOREIGN KEY(project,study) REFERENCES desktop_studies(project,id) ON DELETE CASCADE
)";

fn stamp(graph: &Graph, project: &str, edge: &Edge) -> Result<String, String> {
    fingerprint((
        project,
        graph.study,
        edge,
        &graph.nodes.get(&edge.from).ok_or(STALE)?.digest,
        &graph.nodes.get(&edge.to).ok_or(STALE)?.digest,
    ))
}

// The latest graph moves as records arrive. Return only the two version
// numbers for an out-of-window link after validating its project and seal.
// The note is shown only after both complete records have been checked.
fn outside(
    c: &Connection,
    project: &str,
    study: Option<i64>,
    edge: &Edge,
    hash: &str,
) -> Result<Option<(i64, i64)>, String> {
    let version = |id: &str| id.strip_prefix('v')?.split_once(':')?.0.parse::<i64>().ok();
    let (Some(a), Some(b)) = (version(&edge.from), version(&edge.to)) else {
        return Ok(None);
    };
    let mut q = c
        .prepare_cached(
            "SELECT a.digest,b.digest FROM desktop_study_versions a
        JOIN desktop_study_versions b ON a.project=b.project AND a.study=b.study
        WHERE a.project=?1 AND a.study=?2 AND a.id=?3 AND b.id=?4",
        )
        .map_err(db)?;
    let pair = q
        .query_row(params![project, study, a, b], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .optional()
        .map_err(db)?;
    let Some((left, right)) = pair else {
        return Ok(None);
    };
    Ok((fingerprint((project, study, edge, left, right))? == hash).then_some((a, b)))
}

pub(super) fn attach(c: &Connection, project: &str, graph: &mut Graph) -> Result<(), String> {
    if !exists(c, "desktop_graph_links")? {
        return Ok(());
    }
    let keys = CredentialSnapshot::read();
    let mut query = c
        .prepare(
            "SELECT src,dst,note,digest FROM desktop_graph_links
        WHERE project=?1 AND study=?2",
        )
        .map_err(db)?;
    let mut links = query.query(params![project, graph.study]).map_err(db)?;
    while let Some(row) = links.next().map_err(db)? {
        let edge = Edge {
            from: row.get(0).map_err(db)?,
            to: row.get(1).map_err(db)?,
            kind: "manual",
            detail: row.get(2).map_err(db)?,
        };
        let hash: String = row.get(3).map_err(db)?;
        if keys.contains_key(&edge.detail) {
            graph.hidden += 1;
        } else if !graph.nodes.contains_key(&edge.from) || !graph.nodes.contains_key(&edge.to) {
            if let Some(pair) = outside(c, project, graph.study, &edge, &hash)? {
                let latest = pair.0.max(pair.1);
                if graph.before == latest.checked_add(1) {
                    graph.unresolved += 1;
                } else {
                    graph.outside.insert(pair);
                }
            } else {
                graph.hidden += 1;
            }
        } else if hash != stamp(graph, project, &edge)? {
            graph.hidden += 1;
        } else {
            graph.edges.insert(edge);
        }
    }
    Ok(())
}

pub(super) fn change(
    c: &Connection,
    project: &str,
    graph: &mut Graph,
    from: String,
    to: String,
    note: Option<String>,
) -> Result<(), String> {
    let src = graph.nodes.get(&from).ok_or(STALE)?;
    let dst = graph.nodes.get(&to).ok_or(STALE)?;
    let study = graph.study.ok_or(STALE)?;
    if from == to {
        return Err("请选择两个不同节点。".into());
    }
    if let Some(note) = note {
        let note = note.trim();
        if note.is_empty()
            || note.chars().count() > 256
            || note.chars().any(char::is_control)
            || crate::models::contains_provider_key(note)
        {
            return Err("请输入最多 256 字、不含凭据的一行关联理由。".into());
        }
        if !src.warning.is_empty() || !dst.warning.is_empty() {
            return Err("有待复查的记录不能新建关联。".into());
        }
        let edge = Edge {
            from,
            to,
            kind: "manual",
            detail: note.into(),
        };
        let hash = stamp(graph, project, &edge)?;
        c.execute_batch(TABLE).map_err(db)?;
        let count = c
            .execute(
                "INSERT OR IGNORE INTO desktop_graph_links(project,study,src,dst,note,digest)
            SELECT ?1,?2,?3,?4,?5,?6 WHERE
            (SELECT count(*) FROM desktop_graph_links WHERE study=?2)<1000",
                params![project, study, edge.from, edge.to, note, hash],
            )
            .map_err(db)?;
        if count != 1 {
            return Err("手动关联已存在或已达到每课题 1000 条上限。".into());
        }
        graph.edges.insert(edge);
    } else {
        let edge = graph
            .edges
            .iter()
            .find(|e| e.kind == "manual" && e.from == from && e.to == to)
            .ok_or(STALE)?;
        let count=c.execute(
            "DELETE FROM desktop_graph_links WHERE project=?1 AND study=?2 AND src=?3 AND dst=?4 AND digest=?5",
            params![project,study,from,to,stamp(graph,project,edge)?]).map_err(db)?;
        if count != 1 {
            return Err(STALE.into());
        }
        graph
            .edges
            .retain(|e| e.kind != "manual" || e.from != from || e.to != to);
    }
    Ok(())
}
