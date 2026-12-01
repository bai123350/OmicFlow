pub(crate) fn counts(text: &str) -> Vec<(usize, usize, usize)> {
    let mut result: Vec<(usize, usize, usize)> = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, first)) = chars.next() {
        let class: fn(char) -> bool = match first {
            '0'..='9' | '０'..='９' => |c| c.is_ascii_digit() || ('０'..='９').contains(&c),
            'a'..='z' => |c| c.is_ascii_lowercase(),
            c if chinese_digit(c).is_some() || "十百千".contains(c) => {
                |c| chinese_digit(c).is_some() || "十百千".contains(c)
            }
            _ => continue,
        };
        while chars.next_if(|(_, c)| class(*c)).is_some() {}
        let end = chars.peek().map_or(text.len(), |(i, _)| *i);
        let token = &text[start..end];
        let value = if first.is_ascii_lowercase() {
            const SMALL: &str = "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen";
            const TENS: &str = "twenty thirty forty fifty sixty seventy eighty ninety";
            SMALL
                .split_whitespace()
                .position(|word| word == token)
                .map(|i| i + 1)
                .or_else(|| {
                    TENS.split_whitespace()
                        .position(|word| word == token)
                        .map(|i| 10 * (i + 2))
                })
        } else if first.is_ascii_digit() || ('０'..='９').contains(&first) {
            token.chars().try_fold(0usize, |n, c| {
                let digit = c.to_digit(10).unwrap_or_else(|| c as u32 - '０' as u32);
                n.checked_mul(10)?.checked_add(digit as usize)
            })
        } else {
            chinese_count(token)
        };
        if let Some(value) = value {
            if first.is_ascii_alphabetic() && value < 10 {
                if let Some((previous_start, previous_end, tens)) = result.last_mut() {
                    if text[*previous_start..*previous_end]
                        .starts_with(|c: char| c.is_ascii_alphabetic())
                        && matches!(*tens, 20 | 30 | 40 | 50 | 60 | 70 | 80 | 90)
                        && matches!(text[*previous_end..start].trim(), "" | "-")
                    {
                        *tens += value;
                        *previous_end = end;
                        continue;
                    }
                }
            }
            result.push((start, end, value));
        }
    }
    result
}

fn chinese_digit(c: char) -> Option<usize> {
    if c == '两' {
        Some(2)
    } else {
        "零一二三四五六七八九".chars().position(|d| d == c)
    }
}

fn chinese_count(token: &str) -> Option<usize> {
    let mut total = 0;
    let mut digit = None;
    let mut previous_unit = 10_000;
    for c in token.chars() {
        if let Some(value) = chinese_digit(c) {
            if digit.is_some_and(|n| n != 0) {
                return None;
            }
            digit = Some(value);
        } else {
            let unit = match c {
                '十' => 10,
                '百' => 100,
                '千' => 1000,
                _ => return None,
            };
            if unit >= previous_unit {
                return None;
            }
            total += digit.take().unwrap_or(1) * unit;
            previous_unit = unit;
        }
    }
    Some(total + digit.unwrap_or(0))
}

/// Read one whole number from a reference such as 第十二篇 or [12].
pub(crate) fn source_number(token: &str) -> Option<usize> {
    match counts(token).as_slice() {
        [(0, end, value)] if *end == token.len() && *value > 0 => Some(*value),
        _ => None,
    }
}
