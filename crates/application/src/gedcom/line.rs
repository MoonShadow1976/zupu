//! GEDCOM 的词法与树结构。
//!
//! 一行的形态是 `<层号> [@记录号@] <标签> [值]`：
//!
//! ```text
//! 0 @I1@ INDI
//! 1 NAME 刘 /德明/
//! 2 DATE 12 MAR 1911
//! ```
//!
//! 层号决定父子关系，所以整份文件天然是一棵树；这里只负责把这棵树建出来，
//! 具体标签怎么解释留给上层——词法和语义分开，换一份导出文件时只需要改上层。

pub struct Line {
    pub level: u16,
    pub xref: Option<String>,
    pub tag: String,
    pub value: String,
}

pub struct Node {
    pub tag: String,
    pub xref: Option<String>,
    pub value: String,
    pub children: Vec<Node>,
}

/// 建树。
///
/// 坏行只丢一行并记一条告警，不中断整份文件：别人的导出文件里出现半行乱码是常事，
/// 为了它把几千人的谱拒绝掉，代价远大于收益。
pub fn build(source: &str, warnings: &mut Vec<String>) -> Vec<Node> {
    let mut lines = Vec::new();
    for (index, raw) in source.lines().enumerate() {
        // UTF-8 BOM 会让第一行的层号解析失败，这是最容易踩的一次性坑。
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let raw = raw.trim_end_matches(['\r', ' ', '\t']);
        if raw.trim().is_empty() {
            continue;
        }
        match parse_line(raw) {
            Some(line) => lines.push(line),
            None => warnings.push(format!("第 {} 行不是合法的 GEDCOM 行，已跳过", index + 1)),
        }
    }

    let mut position = 0;
    let mut nodes = build_level(&lines, &mut position, None);
    for node in &mut nodes {
        merge_continuations(node);
    }
    nodes
}

fn build_level(lines: &[Line], position: &mut usize, parent: Option<u16>) -> Vec<Node> {
    let mut nodes = Vec::new();
    while *position < lines.len() {
        let line = &lines[*position];
        if let Some(parent_level) = parent
            && line.level <= parent_level
        {
            break;
        }
        *position += 1;
        let mut node = Node {
            tag: line.tag.clone(),
            xref: line.xref.clone(),
            value: line.value.clone(),
            children: Vec::new(),
        };
        node.children = build_level(lines, position, Some(line.level));
        nodes.push(node);
    }
    nodes
}

/// 合并 CONC / CONT。
///
/// GEDCOM 规定单行有长度上限，长文本会被拆成若干续行：CONC 直接拼接，
/// CONT 表示换行。不先合并的话，一段谱序会被读成十几个互不相干的标签。
fn merge_continuations(node: &mut Node) {
    let mut kept = Vec::new();
    for mut child in std::mem::take(&mut node.children) {
        merge_continuations(&mut child);
        match child.tag.as_str() {
            "CONC" => node.value.push_str(&child.value),
            "CONT" => {
                node.value.push('\n');
                node.value.push_str(&child.value);
            }
            _ => kept.push(child),
        }
    }
    node.children = kept;
}

fn parse_line(raw: &str) -> Option<Line> {
    let (level_text, rest) = take_token(raw)?;
    let level: u16 = level_text.parse().ok()?;

    let mut rest = rest;
    let mut xref = None;
    if rest.trim_start().starts_with('@') {
        let (token, after) = take_token(rest)?;
        xref = Some(token.to_string());
        rest = after;
    }

    let (tag, after) = take_token(rest)?;
    Some(Line {
        level,
        xref,
        tag: tag.to_string(),
        value: after.trim().to_string(),
    })
}

/// 取下一个空白分隔的记号，返回值保留其后的空白以便下一次继续切。
fn take_token(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    if text.is_empty() {
        return None;
    }
    match text.find(char::is_whitespace) {
        Some(index) => Some((&text[..index], &text[index..])),
        None => Some((text, "")),
    }
}
