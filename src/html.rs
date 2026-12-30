//! 处理豆瓣返回的 HTML 片段。只覆盖豆瓣用到的标签，不是通用的解析器。

/// `start` 和 `end` 之间的原文。
pub fn between<'a>(html: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = html.split_once(start)?.1;
    Some(rest.split_once(end)?.0)
}

pub fn unescape(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest[1..]
            .split_once(';')
            .and_then(|(name, tail)| Some((decode(name)?, tail)));
        match entity {
            Some((c, tail)) => {
                out.push(c);
                rest = tail;
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn decode(entity: &str) -> Option<char> {
    let code = |digits: &str, radix| char::from_u32(u32::from_str_radix(digits, radix).ok()?);
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        _ => match entity.strip_prefix('#')? {
            hex if hex.starts_with(['x', 'X']) => code(&hex[1..], 16),
            digits => code(digits, 10),
        },
    }
}

/// 去掉标签，空白合并成一个空格。
pub fn plain(html: &str) -> String {
    let (first, tagged) = html.split_once('<').unwrap_or((html, ""));
    let mut text = first.to_string();
    for piece in tagged.split('<') {
        text.push(' ');
        text.push_str(piece.split_once('>').map_or("", |(_, after)| after));
    }
    let text = unescape(&text);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 把文章正文转成 Markdown：保留段落、标题、引用、列表、链接和图片，去掉加粗等样式。
pub fn to_markdown(html: &str) -> String {
    let mut out = String::new();
    let mut links: Vec<String> = Vec::new();
    let mut quotes: Vec<usize> = Vec::new();
    let mut rest = html;
    while !rest.is_empty() {
        let Some(at) = rest.find('<') else {
            push_text(&mut out, rest);
            break;
        };
        push_text(&mut out, &rest[..at]);
        let Some((tag, tail)) = rest[at + 1..].split_once('>') else {
            break;
        };
        rest = tail;
        let is_end = tag.starts_with('/');
        let name = tag.trim_start_matches('/');
        let name = name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match (name.as_str(), is_end) {
            ("script" | "style", false) => {
                let close = format!("</{name}>");
                rest = rest.split_once(close.as_str()).map_or("", |(_, tail)| tail);
            }
            ("br", _) => out.push('\n'),
            ("hr", _) => {
                new_lines(&mut out, 2);
                out.push_str("---\n\n");
            }
            ("img", _) => {
                if let Some(src) = attribute(tag, "src") {
                    let alt = attribute(tag, "alt").unwrap_or_default();
                    out.push_str(&format!("![{alt}]({src})"));
                }
            }
            ("a", false) => {
                links.push(attribute(tag, "href").unwrap_or_default());
                out.push('[');
            }
            ("a", true) => {
                if let Some(href) = links.pop() {
                    out.push_str(&format!("]({href})"));
                }
            }
            ("blockquote", false) => {
                new_lines(&mut out, 2);
                quotes.push(out.len());
            }
            ("blockquote", true) => {
                if let Some(start) = quotes.pop() {
                    let quote = out.split_off(start);
                    let lines = quote
                        .trim()
                        .lines()
                        .map(|l| format!("> {l}").trim_end().to_string() + "\n");
                    out.extend(lines);
                    out.push('\n');
                }
            }
            ("li", false) => {
                new_lines(&mut out, 1);
                out.push_str("- ");
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                new_lines(&mut out, 2);
                let level = usize::from(name.as_bytes()[1] - b'0');
                out.push_str(&"#".repeat(level));
                out.push(' ');
            }
            ("p" | "figure" | "ul" | "ol" | "table", _)
            | ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", true) => new_lines(&mut out, 2),
            ("div" | "tr" | "figcaption" | "section", _) => new_lines(&mut out, 1),
            _ => {}
        }
    }
    // 连续的空行合并成一行。
    let mut text = String::new();
    for line in out.lines().map(str::trim_end) {
        if !line.is_empty() || !(text.is_empty() || text.ends_with("\n\n")) {
            text.push_str(line);
            text.push('\n');
        }
    }
    text.trim().to_string()
}

fn push_text(out: &mut String, html: &str) {
    let text = unescape(html);
    // 标签之间只用于排版的空白不算内容。
    if text.trim().is_empty() && (out.is_empty() || out.ends_with(char::is_whitespace)) {
        return;
    }
    out.push_str(&text);
}

/// 让后面的内容另起一行（1）或另起一段（2）。
fn new_lines(out: &mut String, count: usize) {
    let kept = out.trim_end().len();
    let existing = out[kept..].matches('\n').count().min(2);
    let count = count.max(existing);
    out.truncate(kept);
    if !out.is_empty() {
        out.push_str(&"\n".repeat(count));
    }
}

pub(crate) fn attribute(tag: &str, name: &str) -> Option<String> {
    ['"', '\''].iter().find_map(|quote| {
        let value = between(tag, &format!(" {name}={quote}"), &quote.to_string())?;
        Some(unescape(value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn articles_become_markdown() {
        let html = "<div id='content'><h2 id=\"一\">第一节</h2><p data-align=\"left\">甲<strong>乙</strong>&nbsp;丙<br>丁</p>\
            <script>var x = '<p>';</script><blockquote><p>引用一</p><p>引用二</p></blockquote>\
            <ul><li>其一</li><li><a href=\"https://a.b/?x=1&amp;y=2\">其二</a></li></ul>\
            <figure><img src=\"https://i/1.jpg\" alt=\"图\"></figure><p>1 &lt; 2 &#39;x&#39; A & B</p></div>";
        assert_eq!(
            to_markdown(html),
            "## 第一节\n\n甲乙 丙\n丁\n\n> 引用一\n>\n> 引用二\n\n- 其一\n- [其二](https://a.b/?x=1&y=2)\n\n![图](https://i/1.jpg)\n\n1 < 2 'x' A & B"
        );
    }

    #[test]
    fn plain_text_drops_tags() {
        assert_eq!(
            plain("前 <b>中</b>\n<i class=\"x\">后</i>&amp;"),
            "前 中 后 &"
        );
        assert_eq!(plain("<b>甲</b>"), "甲");
        assert_eq!(plain("没有标签"), "没有标签");
    }
}
