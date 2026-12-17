//! GEDCOM 的 DATE 值解析。
//!
//! GEDCOM 允许的写法比想象中多：`1911`、`JAN 1911`、`12 MAR 1911`、`ABT 1911`、
//! `BET 1900 AND 1905`。而中文谱的导出文件里还常混进 `清宣统三年（1911）` 这类原文。
//!
//! 本项目的 `PartialDate` 只有“一个时间点”，没有区间类型，所以：
//! 限定词（ABT/BEF/…）和区间一律折成“起点 + 不确定”，原文保留在 `original` 里。
//! 宁可标成不确定，也不要把 `BET 1900 AND 1905` 说成 1900 年 1 月 1 日。

use zupu_domain::PartialDate;

pub fn parse_date(raw: &str) -> Option<PartialDate> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }

    let mut tokens: Vec<&str> = text.split_whitespace().collect();
    let mut approximate = false;

    if let Some(first) = tokens.first().copied() {
        match first.to_ascii_uppercase().as_str() {
            "ABT" | "ABOUT" | "CAL" | "EST" | "BEF" | "AFT" => {
                approximate = true;
                tokens.remove(0);
            }
            "BET" | "FROM" => {
                approximate = true;
                tokens.remove(0);
                if let Some(cut) = tokens
                    .iter()
                    .position(|token| matches!(token.to_ascii_uppercase().as_str(), "AND" | "TO"))
                {
                    tokens.truncate(cut);
                }
            }
            _ => {}
        }
    }

    let (year, month, day) = parse_tokens(&tokens).or_else(|| scan_year(text))?;

    // 原文只在被规范化过、或本身就不是纯 ASCII 时才留：`1911` 再存一份 "1911" 是噪音，
    // 而 `清宣统三年（1911）` 和 `ABT 1911` 的信息量是规范化后丢掉的。
    let original = (approximate || !text.is_ascii()).then(|| text.to_string());

    Some(PartialDate {
        year,
        month,
        day,
        original,
        approximate,
    })
}

fn parse_tokens(tokens: &[&str]) -> Option<(i32, Option<u8>, Option<u8>)> {
    match tokens {
        [] => None,
        [single] => parse_single(single),
        [first, second] => {
            // `JAN 1911` 和 `1911 JAN` 都合法，不假定顺序。
            if let Some(month) = month_of(second) {
                Some((year_of(first)?, Some(month), None))
            } else if let Some(month) = month_of(first) {
                Some((year_of(second)?, Some(month), None))
            } else {
                None
            }
        }
        [first, second, third] => {
            let day = day_of(first)?;
            let month = month_of(second)?;
            let year = year_of(third)?;
            Some((year, Some(month), Some(day)))
        }
        _ => None,
    }
}

fn parse_single(token: &str) -> Option<(i32, Option<u8>, Option<u8>)> {
    if let Some(iso) = parse_iso(token) {
        return Some(iso);
    }
    Some((year_of(token)?, None, None))
}

fn parse_iso(token: &str) -> Option<(i32, Option<u8>, Option<u8>)> {
    let parts: Vec<&str> = token.split(['-', '/']).collect();
    if parts.len() < 2 || parts.len() > 3 {
        return None;
    }
    let year = year_of(parts[0])?;
    let month: u8 = parts[1].parse().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let day = match parts.get(2) {
        Some(raw) => {
            let day: u8 = raw.parse().ok()?;
            (1..=31).contains(&day).then_some(day)
        }
        None => None,
    };
    Some((year, Some(month), day))
}

/// 从任意文本里捞一个四位年份。
///
/// 这是给中文原文兜底的：`清宣统三年（1911）` 的规范化部分没法解析，
/// 但括号里的公历年是可靠的，丢掉它等于丢掉整条记录的时间。
fn scan_year(text: &str) -> Option<(i32, Option<u8>, Option<u8>)> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index + 4 <= bytes.len() {
        // 只在连续四位数字且两侧都不是数字时才算数，避免切到 19110 的中间。
        let digits = bytes[index..index + 4].iter().all(u8::is_ascii_digit);
        let left_edge = index == 0 || !bytes[index - 1].is_ascii_digit();
        let right_edge = index + 4 >= bytes.len() || !bytes[index + 4].is_ascii_digit();
        if digits && left_edge && right_edge {
            let year: i32 = text[index..index + 4].parse().ok()?;
            if (1000..=2999).contains(&year) {
                return Some((year, None, None));
            }
        }
        index += 1;
    }
    None
}

fn year_of(token: &str) -> Option<i32> {
    let digits: String = token.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() != 4 {
        return None;
    }
    let year: i32 = digits.parse().ok()?;
    (1000..=2999).contains(&year).then_some(year)
}

fn day_of(token: &str) -> Option<u8> {
    let day: u8 = token.parse().ok()?;
    (1..=31).contains(&day).then_some(day)
}

fn month_of(token: &str) -> Option<u8> {
    const MONTHS: [(&str, u8); 12] = [
        ("JAN", 1),
        ("FEB", 2),
        ("MAR", 3),
        ("APR", 4),
        ("MAY", 5),
        ("JUN", 6),
        ("JUL", 7),
        ("AUG", 8),
        ("SEP", 9),
        ("OCT", 10),
        ("NOV", 11),
        ("DEC", 12),
    ];
    let upper = token.to_ascii_uppercase();
    if !upper.is_ascii() || upper.len() < 3 {
        return None;
    }
    // 用前缀匹配，`MAR` 和 `MARCH`、`SEP` 和 `SEPT` 都能认出来。
    MONTHS
        .iter()
        .find(|(name, _)| upper.starts_with(name))
        .map(|(_, month)| *month)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 只有年份() {
        let date = parse_date("1911").unwrap();
        assert_eq!(date.year, 1911);
        assert_eq!(date.month, None);
        assert_eq!(date.original, None);
    }

    #[test]
    fn 日月顺序是_gedcom_写法() {
        let date = parse_date("12 MAR 1911").unwrap();
        assert_eq!((date.year, date.month, date.day), (1911, Some(3), Some(12)));
    }

    #[test]
    fn 约_year_标记不确定并保留原文() {
        let date = parse_date("ABT 1911").unwrap();
        assert_eq!(date.year, 1911);
        assert!(date.approximate);
        assert_eq!(date.original.as_deref(), Some("ABT 1911"));
    }

    #[test]
    fn 区间取起点() {
        let date = parse_date("BET 1900 AND 1905").unwrap();
        assert_eq!(date.year, 1900);
        assert!(date.approximate);
    }

    #[test]
    fn 中文原文里捞出公历年并保留原文() {
        let date = parse_date("清宣统三年（1911）").unwrap();
        assert_eq!(date.year, 1911);
        assert_eq!(date.original.as_deref(), Some("清宣统三年（1911）"));
    }

    #[test]
    fn 无法解析的文本返回_none() {
        assert!(parse_date("unknown").is_none());
        assert!(parse_date("").is_none());
    }
}
