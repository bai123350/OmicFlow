//! Validate references with the same literal-code and link syntax as the answer view.
use std::collections::HashMap;

pub(super) fn cites_known_sources(summary: &str, visible: impl Fn(usize) -> bool) -> bool {
    checked_citations(summary, &visible) == Some(true)
}

fn checked_citations(summary: &str, visible: &impl Fn(usize) -> bool) -> Option<bool> {
    let summary = summary.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = summary.split('\n').peekable();
    let mut paragraph = String::new();
    let mut cited = false;
    let flush = |paragraph: &mut String, cited: &mut bool| {
        *cited |= inline_citations(paragraph, visible)?;
        paragraph.clear();
        Some(())
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if line.trim().is_empty() {
            flush(&mut paragraph, &mut cited)?;
        } else if let Some((marker, count, _)) = fence(line) {
            flush(&mut paragraph, &mut cited)?;
            // An unclosed fence would also hide the host's appended bibliography.
            lines.find(|line| {
                fence(line).is_some_and(|(end, length, tail)| {
                    end == marker && length >= count && tail.trim().is_empty()
                })
            })?;
        } else if indent >= 4 || line.starts_with('\t') {
            flush(&mut paragraph, &mut cited)?;
        } else if horizontal_rule(trimmed) {
            flush(&mut paragraph, &mut cited)?;
        } else if let Some(item) = list_item(line) {
            flush(&mut paragraph, &mut cited)?;
            cited |= inline_citations(item, visible)?;
            while let Some(next) = lines.peek() {
                if let Some(item) = list_item(next) {
                    cited |= inline_citations(item, visible)?;
                    lines.next();
                } else if !next.trim().is_empty() && next.starts_with(' ') {
                    cited |= inline_citations(next.trim_start(), visible)?;
                    lines.next();
                } else if next.trim().is_empty()
                    && lines.clone().nth(1).and_then(list_item).is_some()
                {
                    lines.next();
                } else {
                    break;
                }
            }
        } else if let Some(quote) = trimmed.strip_prefix('>') {
            flush(&mut paragraph, &mut cited)?;
            push_line(&mut paragraph, quote.trim_start_matches([' ', '\t']));
            while let Some(quote) = lines.peek().and_then(|line| {
                let trimmed = line.trim_start_matches(' ');
                (line.len() - trimmed.len() < 4)
                    .then(|| trimmed.strip_prefix('>'))
                    .flatten()
            }) {
                if quote.trim().is_empty() {
                    flush(&mut paragraph, &mut cited)?;
                } else {
                    push_line(&mut paragraph, quote.trim_start_matches([' ', '\t']));
                }
                lines.next();
            }
            flush(&mut paragraph, &mut cited)?;
        } else if let Some(title) = heading(trimmed) {
            flush(&mut paragraph, &mut cited)?;
            cited |= inline_citations(title, visible)?;
        } else if let Some(columns) = table_width(line, lines.peek().copied()) {
            flush(&mut paragraph, &mut cited)?;
            for cell in table_cells(line) {
                cited |= inline_citations(cell, visible)?;
            }
            lines.next();
            while let Some(row) = lines.peek().filter(|row| row.contains('|')) {
                let cells = table_cells(row);
                if cells.len() != columns {
                    break;
                }
                for cell in cells {
                    cited |= inline_citations(cell, visible)?;
                }
                lines.next();
            }
        } else if let Some((label, body)) = leading_label(line.trim_start()) {
            flush(&mut paragraph, &mut cited)?;
            cited |= inline_citations(label, visible)?;
            push_line(&mut paragraph, body);
        } else {
            push_line(&mut paragraph, line);
        }
    }
    flush(&mut paragraph, &mut cited)?;
    Some(cited)
}

fn push_line(paragraph: &mut String, line: &str) {
    if !paragraph.is_empty() {
        paragraph.push('\n');
    }
    paragraph.push_str(line);
}

fn fence(line: &str) -> Option<(u8, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() >= 4 {
        return None;
    }
    let marker = *trimmed.as_bytes().first()?;
    if !matches!(marker, b'`' | b'~') {
        return None;
    }
    let count = trimmed.bytes().take_while(|byte| *byte == marker).count();
    (count >= 3).then(|| (marker, count, &trimmed[count..]))
}

fn list_item(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    let (marker, tail) = trimmed.split_once([' ', '\t'])?;
    let bullet = matches!(marker, "-" | "+" | "*");
    let numbered = marker.strip_suffix(['.', ')']).is_some_and(|number| {
        (1..=9).contains(&number.len()) && number.bytes().all(|byte| byte.is_ascii_digit())
    });
    ((bullet || numbered) && !tail.is_empty()).then_some(tail)
}

fn heading(line: &str) -> Option<&str> {
    let (marker, tail) = line.split_once([' ', '\t'])?;
    ((1..=6).contains(&marker.len()) && marker.bytes().all(|byte| byte == b'#')).then_some(tail)
}

fn horizontal_rule(line: &str) -> bool {
    let Some(&marker) = line
        .as_bytes()
        .first()
        .filter(|&&byte| matches!(byte, b'-' | b'*' | b'_'))
    else {
        return false;
    };
    let mut marks = line.bytes().filter(|byte| !matches!(byte, b' ' | b'\t'));
    marks.clone().take(3).count() == 3 && marks.all(|byte| byte == marker)
}

fn leading_label(line: &str) -> Option<(&str, &str)> {
    let marker = ["**", "__"]
        .into_iter()
        .find(|marker| line.starts_with(marker))?;
    let (label, body) = line[marker.len()..].split_once(marker)?;
    if !(1..=180).contains(&label.chars().count()) {
        return None;
    }
    let label = label.trim();
    let digits = label.bytes().take_while(u8::is_ascii_digit).count();
    let numbered = (1..=3).contains(&digits)
        && label[digits..]
            .strip_prefix(['.', '、', '．', ')'])
            .is_some_and(|tail| !tail.trim().is_empty());
    (numbered || label.ends_with(['：', ':']))
        .then_some((label, body.trim_start_matches([' ', '\t'])))
}

fn table_width(line: &str, separator: Option<&str>) -> Option<usize> {
    let separator = separator.filter(|line| {
        line.contains('|')
            && line
                .bytes()
                .all(|byte| matches!(byte, b' ' | b'\t' | b':' | b'|' | b'-'))
    })?;
    if !line.contains('|') {
        return None;
    }
    let columns = table_cells(line).len();
    let rules = table_cells(separator);
    (columns == rules.len()
        && rules.iter().all(|rule| {
            let rule = rule.trim();
            let rule = rule.strip_prefix(':').unwrap_or(rule);
            let rule = rule.strip_suffix(':').unwrap_or(rule);
            rule.len() >= 3 && rule.bytes().all(|byte| byte == b'-')
        }))
    .then_some(columns)
}

fn table_cells(line: &str) -> Vec<&str> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = if line.ends_with('|') && !line.ends_with("\\|") {
        &line[..line.len() - 1]
    } else {
        line
    };
    let mut cells = Vec::new();
    let mut start = 0;
    for (index, _) in line.match_indices('|') {
        if index == 0 || line.as_bytes()[index - 1] != b'\\' {
            cells.push(&line[start..index]);
            start = index + 1;
        }
    }
    cells.push(&line[start..]);
    cells
}

fn inline_citations(text: &str, visible: &impl Fn(usize) -> bool) -> Option<bool> {
    let mut open = HashMap::new();
    let mut closes = HashMap::new();
    let mut offset = 0;
    while let Some(index) = text[offset..].find('`') {
        let start = offset + index;
        let length = text[start..]
            .bytes()
            .take_while(|byte| *byte == b'`')
            .count();
        if let Some(previous) = open.insert(length, start) {
            closes.insert(previous, start + length);
        }
        offset = start + length;
    }
    let mut cited = false;
    let mut literal_bracket = false;
    offset = 0;
    while let Some(ch) = text[offset..].chars().next() {
        if let Some(&end) = closes.get(&offset) {
            offset = end;
            continue;
        }
        let rest = &text[offset + ch.len_utf8()..];
        match ch {
            '\\' if rest.starts_with(['\\', '`', '[', ']']) => {
                match rest.as_bytes()[0] {
                    b'[' => literal_bracket = true,
                    b']' => literal_bracket = false,
                    _ => {}
                }
                offset += 2;
                continue;
            }
            '[' => {
                let (id, tail) = rest.split_once(']')?;
                if id.starts_with('0')
                    || !id.bytes().all(|byte| byte.is_ascii_digit())
                    || !id.parse::<usize>().is_ok_and(visible)
                    || tail.starts_with('(')
                {
                    return None;
                }
                cited = true;
                literal_bracket = false;
                offset += id.len() + 2;
                continue;
            }
            ']' if literal_bracket => literal_bracket = false,
            ']' => return None,
            '［' | '【' | '〔' | '〖' if numeric_bracket(ch, rest) => return None,
            _ => {}
        }
        offset += ch.len_utf8();
    }
    Some(cited)
}

fn numeric_bracket(open: char, rest: &str) -> bool {
    let close = match open {
        '［' => '］',
        '【' => '】',
        '〔' => '〕',
        _ => '〗',
    };
    let mut numeric = false;
    for ch in rest.chars() {
        if ch == close {
            return numeric;
        }
        if ch.is_ascii_digit() || ('０'..='９').contains(&ch) {
            numeric = true;
        } else if !matches!(
            ch,
            ' ' | '\t' | ',' | '，' | '、' | '-' | '–' | '—' | '~' | '～'
        ) {
            return false;
        }
    }
    false
}
