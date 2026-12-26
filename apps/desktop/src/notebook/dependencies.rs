//! Offline dependency hints for a deliberately small subset of Python and R.
//! A call, mutation, unresolved name or redefinition may affect arbitrary state.
//! In that case retain the original suffix invalidation rule.
use super::{Cell, Language};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Serialize, Debug)]
pub(super) struct Dependencies {
    /// One-based notebook positions, only for statically resolved cells.
    pub upstream: BTreeSet<usize>,
    pub conservative: bool,
}

fn name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !s.starts_with("__")
}

// Accept arithmetic on scalar names, numbers, Python list literals, and plain
// assignments. This is a dependency recognizer, never an interpreter.
fn analyze<'a>(
    language: Language,
    code: &'a str,
    number: usize,
    writers: &mut HashMap<&'a str, usize>,
) -> Option<BTreeSet<usize>> {
    let mut upstream = BTreeSet::new();
    for line in code.lines() {
        let line = line.split('#').next()?.trim();
        if line.is_empty() {
            continue;
        }
        let assignment = match language {
            Language::Python => line.split_once('='),
            Language::R => line.split_once("<-").or_else(|| line.split_once('=')),
        };
        let expr = assignment.map_or(line, |(_, rhs)| rhs).trim();
        // Do not confuse function calls or indexing with grouping or literals.
        let mut prev = None;
        for c in expr.chars().filter(|c| !c.is_whitespace()) {
            if matches!(c, '(' | '[')
                && prev.is_some_and(|p: char| p.is_ascii_alphanumeric() || "_)]".contains(p))
            {
                return None;
            }
            prev = Some(c);
        }
        let delimiter = |c: char| {
            c.is_whitespace()
                || "+-*/^()".contains(c)
                || (language == Language::Python && "[],".contains(c))
                || (language == Language::R && c == ':')
        };
        for token in expr.split(delimiter).filter(|s| !s.is_empty()) {
            if token.starts_with(|c: char| c.is_ascii_digit() || c == '.')
                && token.parse::<f64>().is_ok()
            {
                continue;
            }
            let writer = *writers.get(token)?;
            if writer != number {
                upstream.insert(writer);
            }
        }
        if let Some((target, _)) = assignment {
            let target = target.trim();
            if !name(target) || expr.is_empty() || writers.insert(target, number).is_some() {
                return None;
            }
        }
    }
    Some(upstream)
}

pub(super) fn graph(language: Language, cells: &[Cell]) -> Vec<Dependencies> {
    let mut writers = HashMap::new();
    let mut conservative = false;
    cells
        .iter()
        .enumerate()
        .map(|(i, cell)| {
            let mut upstream = BTreeSet::new();
            if !conservative {
                match analyze(language, &cell.code, i + 1, &mut writers) {
                    Some(deps) => upstream = deps,
                    None => conservative = true,
                }
            }
            Dependencies {
                upstream,
                conservative,
            }
        })
        .collect()
}

/// Include the changed cells themselves. For edits we propagate on both sides
/// of the change, so a removed or renamed definition cannot hide old readers.
pub(super) fn propagate(language: Language, cells: &[Cell], changed: &mut HashSet<String>) {
    let mut earlier = false;
    for (cell, deps) in cells.iter().zip(graph(language, cells)) {
        if changed.contains(&cell.id)
            || (earlier && deps.conservative)
            || deps
                .upstream
                .iter()
                .any(|n| changed.contains(&cells[n - 1].id))
        {
            changed.insert(cell.id.clone());
            earlier = true;
        }
    }
}

pub(super) fn ready(
    language: Language,
    cells: &[Cell],
    index: usize,
    epoch: Option<&str>,
) -> Result<(), String> {
    for n in &graph(language, cells)[index].upstream {
        let cell = &cells[n - 1];
        if cell.stale
            || !cell
                .output
                .as_ref()
                .is_some_and(|o| o.ok && Some(o.epoch.as_str()) == epoch)
        {
            return Err(format!(
                "请先在当前内核运行上游单元 {n}，确认成功后再重算。"
            ));
        }
    }
    Ok(())
}
