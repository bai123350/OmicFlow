//! Text transformations within an evidence cell.

pub(super) use crate::research::numbers::quoted_value as supports;

// Labelled, single-value lines only. Preserve the exact original string;
// neither convert the unit nor combine observations.
pub(super) fn candidate<'a>(label: &str, line: &'a str) -> Option<(&'a str, &'a str)> {
    let (name, body) = line.split_once([':', '：', '='])?;
    if !label.eq_ignore_ascii_case(name.trim()) || line.chars().count() > 800 {
        return None;
    }
    let value = body.trim();
    let raw = crate::research::numbers::measurement_prefix(value)?;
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
