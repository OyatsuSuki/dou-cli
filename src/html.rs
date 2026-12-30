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

/// 把文章正文转成 Markdown，写回豆瓣时格式不变，见 `RichText::from_markdown`。
pub fn to_markdown(html: &str) -> String {
    let mut writer = Writer::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        writer.text(&unescape(&rest[..at]));
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, tail)| tail);
            continue;
        }
        let Some((tag, tail)) = rest.split_once('>') else {
            return writer.finish();
        };
        rest = tail;
        let is_end = tag.starts_with('/');
        let name = tag.trim_start_matches('/');
        let name = name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !is_end && matches!(name.as_str(), "script" | "style") {
            let close = format!("</{name}>");
            rest = rest.split_once(close.as_str()).map_or("", |(_, tail)| tail);
        } else {
            writer.tag(&name, tag, is_end);
        }
    }
    writer.text(&unescape(rest));
    writer.finish()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Bold,
    Italic,
    Strike,
    Underline,
    Mark,
    Code,
}

/// 引用、列表和列表项的内容先单独写好，结束时再加上前缀放回外层。
enum Frame {
    Quote,
    List { next: Option<u64> },
    Item,
}

struct Writer {
    /// 最外层在前，正在写的在最后。
    layers: Vec<(Option<Frame>, String)>,
    /// 还没有结束的标签，以及它带来的样式。
    tags: Vec<(String, Vec<Style>)>,
    /// 已经写出开头、还没写结尾的标记：样式和结尾的写法。
    open: Vec<(Style, &'static str)>,
    /// 行内代码，写完再决定用几个反引号。
    code: String,
    /// 还没写出的空白。
    space: String,
    /// 刚写过结尾标记，后面紧跟星号会连成一串。
    just_closed: bool,
    in_heading: bool,
    link: Option<String>,
    /// 说明在图片的后面，所以先等一等：说明和地址。
    image: Option<(String, String)>,
    /// 代码块或图片说明，里面的标签不处理：结束的标签和内容。
    raw: Option<(String, String)>,
}

impl Writer {
    fn new() -> Self {
        Writer {
            layers: vec![(None, String::new())],
            tags: Vec::new(),
            open: Vec::new(),
            code: String::new(),
            space: String::new(),
            just_closed: false,
            in_heading: false,
            link: None,
            image: None,
            raw: None,
        }
    }

    fn finish(mut self) -> String {
        self.new_lines(0);
        while self.layers.len() > 1 {
            self.close_layer();
        }
        self.out().trim_end().trim_start_matches('\n').to_string()
    }

    fn out(&mut self) -> &mut String {
        &mut self.layers.last_mut().expect("最外层一直在").1
    }

    fn tag(&mut self, name: &str, tag: &str, is_end: bool) {
        if let Some((end, content)) = &mut self.raw {
            if name == "br" {
                content.push('\n');
            } else if is_end && name == end {
                self.end_raw();
            }
            return;
        }
        match (name, is_end) {
            ("br", _) if self.in_heading => self.space.push(' '),
            ("br", _) => self.space.push('\n'),
            ("hr", _) => {
                self.new_lines(2);
                self.out().push_str("---\n\n");
            }
            ("img", _) => {
                if let Some(src) = attribute(tag, "src") {
                    self.flush_image();
                    self.image = Some((attribute(tag, "alt").unwrap_or_default(), src));
                }
            }
            ("pre", false) => {
                self.new_lines(2);
                self.raw = Some((name.into(), String::new()));
            }
            ("figcaption", false) => self.raw = Some((name.into(), String::new())),
            ("div", false) if has_class(tag, "image-caption") => {
                self.raw = Some((name.into(), String::new()));
            }
            ("a", false) => {
                self.flush_image();
                self.close_styles();
                self.write_space();
                self.out().push('[');
                self.link = Some(attribute(tag, "href").unwrap_or_default());
            }
            ("a", true) => self.end_link(),
            ("blockquote", false) => {
                self.new_lines(2);
                self.layers.push((Some(Frame::Quote), String::new()));
            }
            ("ul" | "ol", false) => {
                let is_nested = self.layers.len() > 1;
                self.new_lines(if is_nested { 1 } else { 2 });
                let start = attribute(tag, "start").and_then(|n| n.parse().ok());
                let next = (name == "ol").then(|| start.unwrap_or(1));
                self.layers
                    .push((Some(Frame::List { next }), String::new()));
            }
            ("li", false) => {
                self.new_lines(1);
                if matches!(self.layers.last(), Some((Some(Frame::Item), _))) {
                    self.close_layer();
                }
                self.layers.push((Some(Frame::Item), String::new()));
            }
            ("blockquote" | "ul" | "ol" | "li", true) => {
                self.new_lines(0);
                let is_it = |frame: &Option<Frame>| match frame {
                    Some(Frame::Quote) => name == "blockquote",
                    Some(Frame::List { next }) => name == if next.is_some() { "ol" } else { "ul" },
                    Some(Frame::Item) => name == "li",
                    None => false,
                };
                if let Some(at) = self.layers.iter().rposition(|(frame, _)| is_it(frame)) {
                    while self.layers.len() > at {
                        self.close_layer();
                    }
                }
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", _) => {
                self.new_lines(2);
                self.in_heading = !is_end;
                if !is_end {
                    let level = usize::from(name.as_bytes()[1] - b'0');
                    self.out().push_str(&"#".repeat(level));
                    self.out().push(' ');
                }
            }
            // 图片外面的几层 div 里，说明可能还在后面。
            ("div" | "figure", _) if self.image.is_some() => {}
            ("p" | "figure" | "table", _) => self.new_lines(2),
            ("div" | "tr" | "section", _) => self.new_lines(1),
            ("td" | "th", true) => self.space.push(' '),
            (_, false) => self.tags.push((name.into(), styles_of(name, tag))),
            (_, true) => {
                if let Some(at) = self.tags.iter().rposition(|(open, _)| open == name) {
                    self.tags.remove(at);
                }
            }
        }
    }

    fn text(&mut self, text: &str) {
        if let Some((_, content)) = &mut self.raw {
            content.push_str(text);
            return;
        }
        let words = text.trim();
        if words.is_empty() {
            self.space.push_str(text);
            return;
        }
        let (before, after) = text.split_once(words).unwrap_or_default();
        self.space.push_str(before);
        self.flush_image();
        let wanted: Vec<Style> = self.tags.iter().flat_map(|(_, s)| s.clone()).collect();
        // 空行隔开的两段不能用同一对标记。
        let is_apart = self.space.matches('\n').count() > 1;
        let kept = self.open.iter().take_while(|(s, _)| wanted.contains(s));
        let kept = if is_apart { 0 } else { kept.count() };
        let is_code = wanted.contains(&Style::Code);
        if !is_code || kept < self.open.len() {
            self.flush_code();
        }
        self.close_to(kept);
        if self.code.is_empty() {
            self.write_space();
        } else {
            self.code += &std::mem::take(&mut self.space);
        }
        for style in wanted {
            if style != Style::Code && !self.open.iter().any(|(open, _)| *open == style) {
                self.open_style(style);
            }
        }
        if is_code {
            self.code.push_str(words);
        } else {
            let in_link = self.link.is_some();
            let written = escape(words, self.starts_line(), in_link);
            self.out().push_str(&written);
            self.just_closed = false;
        }
        self.space.push_str(after);
    }

    fn starts_line(&mut self) -> bool {
        let in_heading = self.in_heading;
        let out = self.out();
        let line = out.rsplit('\n').next().unwrap_or_default();
        !in_heading && line.trim_start_matches('\u{3000}').is_empty()
    }

    fn open_style(&mut self, style: Style) {
        let (start, end) = match style {
            Style::Bold if self.just_closed => ("<b>", "</b>"),
            Style::Bold => ("**", "**"),
            Style::Italic if self.just_closed => ("<i>", "</i>"),
            Style::Italic => ("*", "*"),
            Style::Strike => ("~~", "~~"),
            Style::Underline => ("<u>", "</u>"),
            Style::Mark => ("<mark>", "</mark>"),
            Style::Code => return,
        };
        self.out().push_str(start);
        self.open.push((style, end));
        self.just_closed = false;
    }

    /// 只留下最外面的 `kept` 个样式。
    fn close_to(&mut self, kept: usize) {
        while self.open.len() > kept {
            if let Some((_, end)) = self.open.pop() {
                self.out().push_str(end);
                self.just_closed = true;
            }
        }
    }

    fn close_styles(&mut self) {
        self.flush_code();
        self.close_to(0);
    }

    fn flush_code(&mut self) {
        let code = std::mem::take(&mut self.code);
        if code.is_empty() {
            return;
        }
        let fence = "`".repeat(longest_run(&code) + 1);
        let pad = if code.starts_with('`') || code.ends_with('`') {
            " "
        } else {
            ""
        };
        self.out()
            .push_str(&format!("{fence}{pad}{code}{pad}{fence}"));
        self.just_closed = false;
    }

    fn write_space(&mut self) {
        let space = std::mem::take(&mut self.space);
        let lines = space.matches('\n').count();
        let indent = space.rsplit('\n').next().unwrap_or_default();
        let is_start = self.starts_line();
        let space = if lines > 0 && !is_start {
            "\n".repeat(lines.min(2)) + &full_width(indent)
        } else if is_start {
            full_width(indent)
        } else {
            space
        };
        if !space.is_empty() {
            self.just_closed = false;
        }
        self.out().push_str(&space);
    }

    fn flush_image(&mut self) {
        let Some((caption, src)) = self.image.take() else {
            return;
        };
        let space = std::mem::take(&mut self.space);
        let in_link = self.link.is_some();
        if !in_link {
            self.new_lines(2);
        }
        let caption = caption.split_whitespace().collect::<Vec<_>>().join(" ");
        let caption = escape(&caption, false, true);
        self.out()
            .push_str(&format!("![{caption}]({})", destination(&src)));
        if !in_link {
            self.new_lines(2);
        }
        self.space = space;
    }

    fn end_link(&mut self) {
        self.flush_image();
        self.close_styles();
        let Some(href) = self.link.take() else { return };
        self.just_closed = false;
        let out = self.out();
        if out.ends_with('[') {
            out.pop();
        } else {
            out.push_str(&format!("]({})", destination(&href)));
        }
    }

    fn end_raw(&mut self) {
        let Some((name, content)) = self.raw.take() else {
            return;
        };
        if name == "pre" {
            let fence = "`".repeat((longest_run(&content) + 1).max(3));
            let content = content.trim_matches('\n');
            self.out()
                .push_str(&format!("{fence}\n{content}\n{fence}\n\n"));
            return;
        }
        let caption = unescape(content.trim());
        match &mut self.image {
            Some((alt, _)) if !caption.is_empty() => *alt = caption,
            Some(_) => {}
            None => {
                self.new_lines(2);
                self.text(&caption);
                self.new_lines(2);
            }
        }
    }

    /// 让后面的内容另起一行（1）或另起一段（2）；0 只是结束当前的文字。
    fn new_lines(&mut self, count: usize) {
        self.flush_image();
        self.close_styles();
        self.space.clear();
        self.just_closed = false;
        let out = self.out();
        let kept = out.trim_end().len();
        if count == 0 || kept == 0 {
            return;
        }
        let existing = out[kept..].matches('\n').count().min(2);
        out.truncate(kept);
        out.push_str(&"\n".repeat(count.max(existing)));
    }

    fn close_layer(&mut self) {
        let Some((Some(frame), content)) = self.layers.pop() else {
            return;
        };
        let content = content.trim_end().trim_start_matches('\n');
        let indented = |first: &str, others: &str| {
            let mut text = String::new();
            for (at, line) in content.lines().enumerate() {
                let prefix = if at == 0 { first } else { others };
                text += format!("{prefix}{line}").trim_end();
                text.push('\n');
            }
            text
        };
        match frame {
            Frame::Quote if !content.is_empty() => {
                let quote = indented("> ", "> ");
                self.out().push_str(&(quote + "\n"));
            }
            Frame::Quote => {}
            Frame::Item => {
                let marker = match self.layers.last_mut() {
                    Some((Some(Frame::List { next: Some(n) }), _)) => {
                        *n += 1;
                        format!("{}. ", *n - 1)
                    }
                    _ => "- ".to_string(),
                };
                let item = indented(&marker, &" ".repeat(marker.len()));
                let item = if item.is_empty() { marker + "\n" } else { item };
                self.out().push_str(&item);
            }
            Frame::List { .. } => {
                // 有的网页把下一层列表直接写在列表里，而不是在某一项里。
                let indent = match self.layers.last() {
                    Some((Some(Frame::List { next: Some(_) }), _)) => "   ",
                    Some((Some(Frame::List { next: None }), _)) => "  ",
                    _ => "",
                };
                let list = indented(indent, indent);
                self.out().push_str(&list);
                if !matches!(self.layers.last(), Some((Some(_), _))) {
                    self.out().push('\n');
                }
            }
        }
    }
}

/// 标签带来的样式。
fn styles_of(name: &str, tag: &str) -> Vec<Style> {
    let style = match name {
        "b" | "strong" => Style::Bold,
        "i" | "em" => Style::Italic,
        "u" | "ins" => Style::Underline,
        "s" | "del" | "strike" => Style::Strike,
        "mark" => Style::Mark,
        "code" => Style::Code,
        "span" => {
            let css = attribute(tag, "style").unwrap_or_default();
            let known = [
                ("underline", Style::Underline),
                ("line-through", Style::Strike),
                ("font-weight: bold", Style::Bold),
                ("font-style: italic", Style::Italic),
            ];
            let found = known.iter().filter(|(word, _)| css.contains(word));
            return found.map(|(_, style)| *style).collect();
        }
        _ => return Vec::new(),
    };
    vec![style]
}

fn has_class(tag: &str, class: &str) -> bool {
    let classes = attribute(tag, "class").unwrap_or_default();
    classes.split_whitespace().any(|c| c == class)
}

/// 行首只保留中文排版用的全角空格，半角空格在 Markdown 里另有含义。
fn full_width(space: &str) -> String {
    space.chars().filter(|c| *c == '\u{3000}').collect()
}

fn longest_run(code: &str) -> usize {
    let runs = code.split(|c| c != '`').map(str::len);
    runs.max().unwrap_or(0)
}

/// 链接或图片的地址，里面有空格或括号时要用尖括号。
fn destination(url: &str) -> String {
    if url.contains([' ', '(', ')']) {
        format!("<{url}>")
    } else {
        url.into()
    }
}

/// 在会被当成 Markdown 语法的地方加上反斜杠。
fn escape(text: &str, starts_line: bool, in_link: bool) -> String {
    let mut out = String::new();
    let has_formula = text.matches('$').count() > 1;
    let mut before = ' ';
    let mut is_start = starts_line;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let tail = &rest[c.len_utf8()..];
        let after = tail.chars().next().unwrap_or(' ');
        if is_start {
            let line = rest.lines().next().unwrap_or_default();
            // 序号要在点号前面加，例如 `1\.`。
            let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if (1..10).contains(&digits) && is_marker(&line[digits..], &['.', ')']) {
                out += &format!("{}\\", &line[..digits]);
                rest = &rest[digits..];
                out.push_str(&rest[..1]);
                rest = &rest[1..];
                is_start = false;
                continue;
            }
            let hashes = line.trim_start_matches('#');
            let is_heading = hashes.len() < line.len() && hashes.starts_with([' ', '\t']);
            // 表头下面的一行。
            let is_table = line.contains('|')
                && line.contains('-')
                && line.chars().all(|c| "|-: ".contains(c));
            let is_rule = |c: char| line.len() > 1 && line.trim_end().chars().all(|l| l == c);
            if is_heading
                || is_table
                || c == '>'
                || is_marker(line, &['-', '+'])
                || is_rule('-')
                || is_rule('=')
            {
                out.push('\\');
            }
        }
        let is_special = match c {
            '\\' | '*' | '`' => true,
            '<' => after.is_ascii_alphabetic() || matches!(after, '/' | '!'),
            '$' => has_formula,
            '~' => after == '~' || before == '~',
            '_' => !(before.is_alphanumeric() && after.is_alphanumeric()),
            '[' => in_link || after == '^' || tail.contains("]("),
            ']' => in_link,
            '&' => {
                let name = tail.split(';').next().unwrap_or_default();
                name.len() < tail.len() && decode(name).is_some()
            }
            _ => false,
        };
        if is_special {
            out.push('\\');
        }
        out.push(c);
        // 全角空格的缩进之后仍然算行首。
        is_start = c == '\n' || (is_start && c == '\u{3000}');
        before = c;
        rest = tail;
    }
    out
}

/// 列表的开头：一个标记，后面是空白或者没有内容。
fn is_marker(line: &str, marks: &[char]) -> bool {
    let Some(after) = line.strip_prefix(marks) else {
        return false;
    };
    after.is_empty() || after.starts_with([' ', '\t'])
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
            "## 第一节\n\n甲**乙** 丙\n丁\n\n> 引用一\n>\n> 引用二\n\n- 其一\n- [其二](https://a.b/?x=1&y=2)\n\n![图](https://i/1.jpg)\n\n1 < 2 'x' A & B"
        );
    }

    #[test]
    fn styles_lists_and_code_are_kept() {
        for (html, markdown) in [
            (
                "<p>前<strong> 重点 </strong>后<em>斜</em><strong>粗</strong></p>",
                "前 **重点** 后*斜*<b>粗</b>",
            ),
            (
                "<p><strong>一</strong><b>二<strong>三</strong></b><i>四</i></p><p></p>",
                "**一二三**<i>四</i>",
            ),
            (
                "<p><b>粗<i>都有</i></b>和<span style=\"text-decoration: underline;\">下</span>\
                 <span style=\"text-decoration:line-through\">删</span><mark style=\"x\">亮</mark></p>",
                "**粗*都有***和<u>下</u>~~删~~<mark>亮</mark>",
            ),
            (
                "<p>用<code>a</code><code>*b`</code>。</p><pre class=\"code-block\">一\n\n  &lt;二&gt;</pre><p>后</p>",
                "用`` a*b` ``。\n\n```\n一\n\n  <二>\n```\n\n后",
            ),
            (
                "<ol><li>一<ul><li>甲</li><li><p>乙</p><p>又</p></li></ul></li><li>二</li></ol><ol start=\"5\"><li>五</li></ol>",
                "1. 一\n   - 甲\n   - 乙\n\n     又\n2. 二\n\n5. 五",
            ),
            (
                "<ol><li>一</li><ol><li>一之一</li></ol><li>二</li></ol>",
                "1. 一\n   1. 一之一\n2. 二",
            ),
            (
                "<div class=\"image-container\"><div class=\"image-wrapper\"><img src=\"https://i/1 (1).jpg\"></div>\
                 <div class=\"image-caption-wrapper\"><div class=\"image-caption\">图注</div></div></div><p>后</p>",
                "![图注](<https://i/1 (1).jpg>)\n\n后",
            ),
            (
                "<p><a href=\"https://a.b/\"><b>[甲]</b></a><a href=\"x\"></a></p>",
                "[**\\[甲\\]**](https://a.b/)",
            ),
        ] {
            assert_eq!(to_markdown(html), markdown, "{html}");
        }
    }

    #[test]
    fn plain_text_is_not_mistaken_for_markdown() {
        for (html, markdown) in [
            ("2*3 a_b _c_ C:\\x `", "2\\*3 a_b \\_c\\_ C:\\\\x \\`"),
            (
                "&lt;b&gt; 1 &lt; 2 &amp;lt; A&amp;B",
                "\\<b> 1 < 2 \\&lt; A&B",
            ),
            ("$5 $6 [^1] [注] [a](b)", "\\$5 \\$6 \\[^1] \\[注] \\[a](b)"),
            (
                "<p>1. 甲<br># 乙<br>- 丙<br>2026.1<br>#话题#</p>",
                "1\\. 甲\n\\# 乙\n\\- 丙\n2026.1\n#话题#",
            ),
            ("<p>&gt; 引</p><p>　　缩进</p>", "\\> 引\n\n　　缩进"),
        ] {
            assert_eq!(to_markdown(html), markdown, "{html}");
        }
    }

    #[test]
    fn text_survives_being_written_back() {
        for text in [
            "5~6天，7~8天，~~不删~~，约~10人~",
            "2*3*4 与 **两颗星** 和 *“引”*",
            "$5 到 $6，a_b_c，_下划线_",
            "1. 甲\n2. 乙\n# 丙\n> 丁\n- 戊\n---",
            "　　缩进\n　　• 圆点",
            "`代码` <b>不是标签</b> <!-- 也不是 --> &amp; &nbsp;",
            "[文](址) ![图](a.png) [^1] [x] \\ 反斜杠 | 竖线 | http://a.b/",
            "标题\n===\n| a | b |\n|---|---|\n| 1 | 2 |",
        ] {
            let html = text.replace('&', "&amp;").replace('<', "&lt;");
            let markdown = to_markdown(&format!("<p>{html}</p>"));
            let back = crate::richtext::RichText::from_markdown(&markdown).unwrap();
            assert_eq!(back.text(), text, "{markdown}");
            let back = serde_json::json!(back);
            assert_eq!(back["entityMap"], serde_json::json!({}), "{markdown}");
        }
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
