//! Text transformations within an evidence cell.

// Recognize a complete measurement before searching the chosen quotation.
// An exponent, decimal, grouping separator or sign is part of the number.
fn number(s: &str) -> Option<&str> {
    let unsigned = s.strip_prefix(['+', '-', '−']).unwrap_or(s);
    let digits = |c: char| c.is_ascii_digit();
    let mut rest = unsigned.trim_start_matches(digits);
    let has_digits = rest.len() < unsigned.len();
    while let Some(more) = rest.strip_prefix(['.', ',']) {
        if !more.starts_with(digits) || (!has_digits && rest.starts_with(',')) {
            break;
        }
        rest = more.trim_start_matches(digits);
    }
    if rest.len() == unsigned.len() {
        return None;
    }
    if let Some(e) = rest.strip_prefix(['e', 'E']) {
        let exponent = e.strip_prefix(['+', '-', '−']).unwrap_or(e);
        if exponent.starts_with(digits) {
            rest = exponent.trim_start_matches(digits)
        }
    }
    Some(&s[..s.len() - rest.len()])
}

pub(in crate::storage::studies) fn supports(text: &str, quote: &str, raw: &str) -> bool {
    if quote.trim().is_empty() || raw.trim().is_empty() {
        return false;
    }
    // The UI highlights the first matching quotation, so use the same anchor.
    let Some(start) = text.find(quote) else {
        return false;
    };
    let mut cursor = 0;
    for (offset, _) in quote.match_indices(raw) {
        let left = start + offset;
        let right = left + raw.len();
        for boundary in [left, right] {
            while cursor < boundary {
                let rest = &text[cursor..];
                cursor +=
                    number(rest).map_or_else(|| rest.chars().next().unwrap().len_utf8(), str::len);
            }
            if cursor != boundary {
                break;
            }
            if boundary == right {
                return true;
            }
        }
    }
    false
}

// Labelled, single-value lines only. Preserve the exact original string;
// neither convert the unit nor combine observations.
pub(super) fn candidate<'a>(label: &str, line: &'a str) -> Option<(&'a str, &'a str)> {
    let (name, body) = line.split_once([':', '：', '='])?;
    if !label.eq_ignore_ascii_case(name.trim()) || line.chars().count() > 800 {
        return None;
    }
    let value = body.trim();
    let raw = number(value)?;
    let unit = value[raw.len()..]
        .trim()
        .trim_end_matches(['。', '.', ';', '；'])
        .trim_end();
    if raw.len() > 80
        || unit.chars().count() > 24
        || !unit
            .chars()
            .all(|c| c.is_alphabetic() || "°%‰μ℃/²³·".contains(c))
        || !raw
            .replace('−', "-")
            .parse::<f64>()
            .is_ok_and(f64::is_finite)
    {
        return None;
    }
    Some((raw, unit))
}

pub(super) fn bib(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\\' => out.push_str(r"{\textbackslash{}}"),
            '{' => out.push_str(r"{\char123}"),
            '}' => out.push_str(r"{\char125}"),
            '^' => out.push_str(r"{\textasciicircum{}}"),
            '~' => out.push_str(r"{\textasciitilde{}}"),
            '%' | '#' | '&' | '_' | '$' => {
                out.push('\\');
                out.push(c)
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_has_to_be_the_actual_reading_not_the_last_digit_or_a_partial_decimal() {
        let source = "地点 A 温度差 0°C，地点 B 温度差 -10.5°C。";
        assert!(supports(source, "温度差 0°C", "0"));
        assert!(supports(source, "地点 B 温度差 -10.5°C", "-10.5"));
        assert!(!supports(source, "地点 B 温度差 -10.5°C", "10.5"));
        assert!(!supports(source, "-10.5°C", "0"));
        assert!(!supports(source, "0.5°C", "0.5"));
        assert!(!supports(source, "地点 A 温度差 2°C", "2"));
        assert!(!supports("E=1e-5", "1e-5", "-5"));
        assert!(!supports("E=.05", "05", "05"));
        assert!(!supports("x=−.05", "−.05", ".05"));
        assert!(!supports("x=−.05", "−.05", "05"));
        assert!(!supports("x=1.5e+10", "1.5e+10", "1.5"));
        assert!(supports("x=1.5e+10", "1.5e+10", "1.5e+10"));
        assert!(supports("n=12.", "n=12.", "12"));
        assert!(!supports("n=12,500 sites", "n=12,500", "12"));
        assert!(!supports("T=-1.2e-3 K", "T=-1.2e-3 K", "-1.2"));
    }

    #[test]
    fn labelled_measurements_only_match_unambiguous_fields() {
        assert_eq!(
            candidate("Sample size", "Sample size: 120"),
            Some(("120", ""))
        );
        assert_eq!(candidate("温差", "温差：2.5 °C。"), Some(("2.5", "°C")));
        assert_eq!(candidate("Sample size", "sample size=0"), Some(("0", "")));
        assert_eq!(candidate("温差", "年均温差：2.5 °C"), None);
        assert_eq!(candidate("温差", "温差：1.2 ± 0.4 °C"), None);
        assert_eq!(candidate("温差", "温差：1 °C, 2 °C"), None);
    }
    #[test]
    fn exported_labels_never_become_tex_commands() {
        assert!(!bib("x} \\input{local}\n  @article{").contains("\\input"));
        assert!(bib("A & B").contains("\\&"));
    }
}
