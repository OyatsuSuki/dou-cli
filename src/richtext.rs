//! 把 Markdown 转成豆瓣编辑器使用的内容格式（Draft.js）。
//! 豆瓣没有的格式换一种写法：表格逐行列出，脚注列在文末，公式写成普通符号。

use crate::error::{Result, invalid};
use crate::formula;
use crate::html::attribute;
use crate::post::normalize;
use pulldown_cmark::{BlockQuoteKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// 豆瓣编辑器里的一篇内容。
#[derive(Debug, Clone, Default, Serialize)]
pub struct RichText {
    blocks: Vec<Block>,
    #[serde(rename = "entityMap")]
    entities: Map<String, Value>,
    /// 正文里的图片，按出现的次序。上传之后用 `set_image` 补上豆瓣给的信息。
    #[serde(skip)]
    pub images: Vec<Image>,
    /// 文件开头的属性区里写的标题。
    #[serde(skip)]
    front_title: Option<String>,
    /// 换了写法的格式。
    #[serde(skip)]
    rewritten: BTreeSet<&'static str>,
    /// 转不成普通符号的公式。
    #[serde(skip)]
    formulas: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Markdown 里写的路径或网址。
    pub source: String,
    pub caption: String,
    /// 在 `entityMap` 里的编号。
    entity: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
struct Block {
    key: String,
    text: String,
    #[serde(rename = "type")]
    kind: &'static str,
    depth: usize,
    #[serde(rename = "inlineStyleRanges")]
    styles: Vec<Style>,
    #[serde(rename = "entityRanges")]
    links: Vec<EntityRange>,
    data: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize)]
struct Style {
    offset: usize,
    length: usize,
    style: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct EntityRange {
    offset: usize,
    length: usize,
    key: usize,
}

impl RichText {
    pub fn from_markdown(markdown: &str) -> Result<Self> {
        let options = Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TABLES
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_MATH
            | Options::ENABLE_GFM
            | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
        let marked = mark_emphasis(markdown);
        let events: Vec<Event> = Parser::new_ext(&marked, options).collect();
        let mut writer = Writer::default();
        for (at, event) in events.iter().enumerate() {
            writer.take(event, &events[at..])?;
        }
        Ok(writer.finish())
    }

    /// 不算空白的字数。
    pub fn length(&self) -> usize {
        let text = self.blocks.iter().flat_map(|b| b.text.chars());
        text.filter(|c| !c.is_whitespace()).count()
    }

    /// 不带格式的文字，每段一行。
    pub fn text(&self) -> String {
        let lines: Vec<_> = self.blocks.iter().map(|b| b.text.as_str()).collect();
        lines.join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.length() == 0 && self.images.is_empty()
    }

    /// 定下标题：先用 `given`，再用属性区或正文开头的大标题。正文开头与标题相同时去掉，免得重复。
    pub fn take_title(&mut self, given: Option<&str>) -> Option<String> {
        let first = self.blocks.first().filter(|b| b.kind == "header-one");
        let heading = first.map(|b| b.text.clone());
        let title = (given.map(str::to_string))
            .or(self.front_title.clone())
            .or(heading.clone())?;
        if heading.is_some_and(|h| normalize(&h) == normalize(&title)) {
            self.blocks.remove(0);
        }
        Some(title)
    }

    pub fn front_title(&self) -> Option<&str> {
        self.front_title.as_deref()
    }

    /// 发表前要告诉用户的变化。
    pub fn notices(&self) -> Vec<String> {
        let mut notices = Vec::new();
        if !self.rewritten.is_empty() {
            let names: Vec<_> = self.rewritten.iter().copied().collect();
            notices.push(format!("豆瓣显示不了{}，会换成文字来写", names.join("、")));
        }
        if !self.formulas.is_empty() {
            notices.push(format!(
                "有 {} 个公式转不成普通符号，会原样显示 LaTeX：{}",
                self.formulas.len(),
                self.formulas.join("；")
            ));
        }
        notices
    }
}

/// 在提交的正文里填上豆瓣给这张图片的信息。
pub fn set_image(content: &mut Value, image: &Image, mut data: Value) {
    data["caption"] = json!(image.caption);
    content["entityMap"][image.entity.to_string()]["data"] = data;
}

/// 正文里已经上传的图片的 ID，同一张只算一次。
pub fn image_ids(content: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    for data in images_in(content) {
        let id = match &data["id"] {
            Value::String(id) => id.clone(),
            Value::Number(id) => id.to_string(),
            _ => continue,
        };
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// 正文里各张图片的信息，按出现的次序。
pub fn images_in(content: &Value) -> Vec<&Value> {
    let blocks = content["blocks"].as_array().into_iter().flatten();
    let ranges = blocks.flat_map(|b| b["entityRanges"].as_array().into_iter().flatten());
    let entities = ranges.map(|range| {
        let key = match &range["key"] {
            Value::String(key) => key.clone(),
            key => key.to_string(),
        };
        &content["entityMap"][key]
    });
    let images = entities.filter(|e| e["type"] == "IMAGE");
    images.map(|e| &e["data"]).collect()
}

/// 几乎没有人用的标点，解析时用来占位，之后去掉。
const MARK: char = '\u{2e4f}';

/// Markdown 规定加粗的星号两侧要有空白或标点，汉字紧挨着“**“引文”**”时就不算数。
/// 中文不用空格分隔，所以在这种地方垫一个标点。
fn mark_emphasis(markdown: &str) -> String {
    let is_blank = |c: char| c.is_whitespace();
    let is_word = |c: char| c.is_alphanumeric();
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    let mut before = '\n';
    while let Some(first) = rest.chars().next() {
        if first != '*' && !rest.starts_with("~~") {
            out.push(first);
            before = first;
            rest = &rest[first.len_utf8()..];
            continue;
        }
        let end = rest.find(|c| c != first).unwrap_or(rest.len());
        let (run, tail) = rest.split_at(end);
        let after = tail.chars().next().unwrap_or('\n');
        let is_chinese = !before.is_ascii() || !after.is_ascii();
        if is_chinese && is_word(before) && !is_word(after) && !is_blank(after) {
            out.push(MARK);
        }
        out.push_str(run);
        if is_chinese && is_word(after) && !is_word(before) && !is_blank(before) {
            out.push(MARK);
        }
        before = first;
        rest = tail;
    }
    out
}

fn clean(text: &str) -> String {
    text.replace(MARK, "")
}

enum Container {
    List {
        /// 下一项的编号，无序列表没有。
        next: Option<u64>,
        /// 用豆瓣自己的列表格式，否则把编号和圆点写成文字。
        native: bool,
    },
    Quote,
}

#[derive(Default)]
struct TableState {
    headers: Vec<String>,
    in_head: bool,
    column: usize,
    has_rows: bool,
    /// 这一格开始之前，以及写完列名之后，正文的长度。
    cell: (usize, usize),
}

#[derive(Default)]
struct Writer {
    done: RichText,
    block: Option<Block>,
    /// 刚开始的列表项，还没有写内容。
    is_fresh: bool,
    containers: Vec<Container>,
    /// 写成文字的列表各项放在同一段里分行，这是那一段写完时的段数。
    text_list: Option<usize>,
    /// 还没有结束的加粗等样式，以及开始的位置。
    styles: Vec<(&'static str, usize)>,
    link: Option<(String, String, usize)>,
    /// 正在读的图片：地址和说明。
    image: Option<(String, String)>,
    table: Option<TableState>,
    /// 脚注的名字和内容，按正文里引用的次序。
    footnotes: Vec<(String, Vec<Block>)>,
    /// 正在读的脚注，以及先放在一边的正文。
    footnote: Option<(usize, Vec<Block>)>,
    /// 属性区或 HTML 的原文，读完再处理。
    raw: Option<String>,
    /// `<sub>` 或 `<sup>` 开始的位置。
    script: Option<(bool, usize)>,
}

/// Draft.js 的位置按 UTF-16 计。
fn width(text: &str) -> usize {
    text.encode_utf16().count()
}

/// 豆瓣的有序列表里夹着别的东西，就会从 1 重新编号；也不能从别的数字开始。
fn douban_numbers_right(list: &[Event]) -> bool {
    let mut lists: Vec<bool> = Vec::new();
    for event in list {
        let in_ordered = lists.contains(&true);
        match event {
            Event::Start(Tag::List(first)) => {
                if first.is_some_and(|n| n != 1) || (first.is_none() && in_ordered) {
                    return false;
                }
                lists.push(first.is_some());
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                if lists.is_empty() {
                    break;
                }
            }
            Event::Rule
            | Event::Start(
                Tag::CodeBlock(_)
                | Tag::BlockQuote(_)
                | Tag::Table(_)
                | Tag::HtmlBlock
                | Tag::Heading { .. }
                | Tag::Image { .. },
            ) if in_ordered => return false,
            _ => {}
        }
    }
    true
}

impl Writer {
    /// `ahead` 从这个事件开始，直到结尾。
    fn take(&mut self, event: &Event, ahead: &[Event]) -> Result<()> {
        match event {
            Event::Start(tag) => self.start(tag, ahead)?,
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.push(&clean(text)),
            Event::Html(text) => self.push(&clean(text)),
            Event::InlineHtml(text) => self.html(&clean(text)),
            Event::Code(text) => self.push_styled(&clean(text), "CODE"),
            Event::InlineMath(tex) => self.formula(&clean(tex), "$"),
            Event::DisplayMath(tex) => self.formula(&clean(tex), "$$"),
            // 中文写作通常一段一行，单独的换行是有意的。
            Event::SoftBreak | Event::HardBreak => {
                if self.block.as_ref().is_some_and(|b| !b.text.is_empty()) {
                    self.push("\n");
                }
            }
            Event::Rule => self.push_atomic("SEPARATOR", json!({})),
            Event::FootnoteReference(name) => {
                self.done.rewritten.insert("脚注");
                let number = self.footnote_number(name) + 1;
                self.push(&format!("[{number}]"));
            }
            Event::TaskListMarker(done) => self.push(if *done { "☑ " } else { "☐ " }),
        }
        Ok(())
    }

    fn start(&mut self, tag: &Tag, ahead: &[Event]) -> Result<()> {
        match tag {
            Tag::Paragraph => self.start_paragraph(),
            Tag::Heading { level, .. } => self.start_block(match level {
                HeadingLevel::H1 => "header-one",
                HeadingLevel::H2 => "header-two",
                HeadingLevel::H3 => "header-three",
                _ => "header-four",
            }),
            Tag::BlockQuote(kind) => {
                self.end_block();
                self.containers.push(Container::Quote);
                // GitHub 的提示框。
                if let Some(kind) = kind {
                    self.start_block("blockquote");
                    let label = match kind {
                        BlockQuoteKind::Note => "说明",
                        BlockQuoteKind::Tip => "提示",
                        BlockQuoteKind::Important => "重要",
                        BlockQuoteKind::Warning => "警告",
                        BlockQuoteKind::Caution => "注意",
                    };
                    self.push_styled(label, "BOLD");
                }
            }
            Tag::CodeBlock(_) => self.start_block("code-block"),
            Tag::HtmlBlock => {
                self.end_block();
                self.raw = Some(String::new());
            }
            Tag::MetadataBlock(_) => self.raw = Some(String::new()),
            Tag::List(first) => {
                self.end_block();
                let outer = self.containers.iter().rev().find_map(|c| match c {
                    Container::List { native, .. } => Some(*native),
                    Container::Quote => None,
                });
                if outer.is_none() {
                    self.text_list = None;
                }
                let native = outer.unwrap_or_else(|| douban_numbers_right(ahead));
                if !native {
                    self.done
                        .rewritten
                        .insert("夹着其他内容或不从 1 开始的编号列表");
                }
                self.containers.push(Container::List {
                    next: *first,
                    native,
                });
            }
            Tag::Item => self.start_item(),
            Tag::FootnoteDefinition(name) => {
                self.end_block();
                let number = self.footnote_number(name);
                let body = std::mem::take(&mut self.done.blocks);
                self.footnote = Some((number, body));
            }
            Tag::Table(_) => {
                self.end_block();
                self.done.rewritten.insert("表格");
                self.table = Some(TableState::default());
            }
            Tag::TableHead => {
                self.start_block("unstyled");
                if let Some(table) = &mut self.table {
                    table.in_head = true;
                }
            }
            Tag::TableRow => {
                self.start_block("unordered-list-item");
                self.current().depth = 0;
                if let Some(table) = &mut self.table {
                    table.column = 0;
                    table.has_rows = true;
                }
            }
            Tag::TableCell => self.start_cell(),
            Tag::Strong => self.styles.push(("BOLD", self.position())),
            Tag::Emphasis => self.styles.push(("ITALIC", self.position())),
            Tag::Strikethrough => self.styles.push(("STRIKETHROUGH", self.position())),
            Tag::Link {
                dest_url, title, ..
            } => self.link = Some((clean(dest_url), clean(title), self.position())),
            Tag::Image { dest_url, .. } => {
                if dest_url.is_empty() {
                    return invalid("正文里有一张图片没有写地址");
                }
                self.image = Some((clean(dest_url), String::new()));
            }
            // 没有打开的扩展语法不会出现。
            _ => {}
        }
        Ok(())
    }

    fn end(&mut self, tag: &TagEnd) {
        match tag {
            // 列表里同一项的几段写在一起。
            TagEnd::Paragraph if matches!(self.containers.last(), Some(Container::List { .. })) => {
            }
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::Item => {
                self.end_block();
            }
            TagEnd::HtmlBlock => {
                let html = self.raw.take().unwrap_or_default();
                self.start_block("unstyled");
                self.html(&html);
                self.end_block();
            }
            TagEnd::MetadataBlock(_) => {
                let front = self.raw.take().unwrap_or_default();
                self.done.front_title = front.lines().find_map(front_title);
            }
            TagEnd::BlockQuote(_) | TagEnd::List(_) => {
                self.end_block();
                self.containers.pop();
            }
            TagEnd::FootnoteDefinition => {
                self.end_block();
                if let Some((number, body)) = self.footnote.take() {
                    self.footnotes[number].1 = std::mem::replace(&mut self.done.blocks, body);
                }
            }
            TagEnd::TableHead => {
                self.block = None;
                if let Some(table) = &mut self.table {
                    table.in_head = false;
                }
            }
            TagEnd::TableRow => self.end_block(),
            TagEnd::TableCell => self.end_cell(),
            TagEnd::Table => {
                let table = self.table.take().unwrap_or_default();
                if !table.has_rows {
                    self.start_block("unstyled");
                    self.push(&table.headers.join(" / "));
                    self.end_block();
                }
            }
            TagEnd::Strong => self.end_style("BOLD"),
            TagEnd::Emphasis => self.end_style("ITALIC"),
            TagEnd::Strikethrough => self.end_style("STRIKETHROUGH"),
            TagEnd::Link => {
                self.write_link();
                self.link = None;
            }
            TagEnd::Image => {
                if let Some((source, caption)) = self.image.take() {
                    self.push_image(source, caption.trim().to_string());
                }
            }
            _ => {}
        }
    }

    fn finish(mut self) -> RichText {
        self.end_block();
        let mut done = self.done;
        if !self.footnotes.is_empty() && done.blocks.last().is_none_or(|b| !is_heading(b)) {
            done.blocks.push(Block {
                text: "注释".into(),
                kind: "header-three",
                ..Block::default()
            });
        }
        for (number, (_, mut blocks)) in (1..).zip(self.footnotes) {
            if blocks.first().is_none_or(|b| b.kind != "unstyled") {
                blocks.insert(
                    0,
                    Block {
                        kind: "unstyled",
                        ..Block::default()
                    },
                );
            }
            blocks[0].prefix(&format!("[{number}] "));
            done.blocks.extend(blocks);
        }
        for (number, block) in done.blocks.iter_mut().enumerate() {
            block.key = format!("dou{number:02}");
        }
        done
    }

    fn footnote_number(&mut self, name: &str) -> usize {
        let known = self.footnotes.iter().position(|(n, _)| n == name);
        known.unwrap_or_else(|| {
            self.footnotes.push((name.into(), Vec::new()));
            self.footnotes.len() - 1
        })
    }

    fn start_paragraph(&mut self) {
        match self.containers.last() {
            Some(Container::Quote) => self.start_block("blockquote"),
            None => self.start_block("unstyled"),
            Some(Container::List { native, .. }) => {
                let indent = if *native {
                    String::new()
                } else {
                    INDENT.repeat(self.list_depth())
                };
                if self.block.is_none() {
                    self.start_block("unstyled");
                    self.current().depth = 0;
                    self.push(&indent);
                } else if !self.is_fresh {
                    self.push(&format!("\n{indent}"));
                }
            }
        }
    }

    fn start_item(&mut self) {
        let indent = INDENT.repeat(self.list_depth().saturating_sub(1));
        let Some(Container::List { next, native }) = self.containers.last_mut() else {
            return;
        };
        let number = *next;
        *next = number.map(|n| n + 1);
        let marker = number.map_or("• ".to_string(), |n| format!("{n}. "));
        if *native {
            self.start_block(match number {
                Some(_) => "ordered-list-item",
                None => "unordered-list-item",
            });
        } else {
            self.end_block();
            if self.text_list == Some(self.done.blocks.len()) {
                self.block = self.done.blocks.pop();
                self.push("\n");
            } else {
                self.start_block("unstyled");
            }
            self.push(&format!("{indent}{marker}"));
        }
        self.is_fresh = true;
    }

    fn start_cell(&mut self) {
        let Some(table) = self.table.as_mut().filter(|t| !t.in_head) else {
            return;
        };
        let header = table.headers.get(table.column).cloned();
        let header = header.filter(|h| table.column > 0 && !h.is_empty());
        let text = &mut self.current().text;
        let start = text.len();
        if start > 0 {
            text.push('\n');
        }
        if let Some(header) = header {
            text.push_str(&format!("{header}："));
        }
        let cell = (start, text.len());
        if let Some(table) = &mut self.table {
            table.cell = cell;
        }
    }

    fn end_cell(&mut self) {
        let Some(table) = &mut self.table else { return };
        table.column += 1;
        let Some(block) = &mut self.block else { return };
        if table.in_head {
            table.headers.push(std::mem::take(&mut block.text));
        } else if block.text.len() == table.cell.1 {
            // 空着的格子不写。
            block.text.truncate(table.cell.0);
        }
    }

    fn list_depth(&self) -> usize {
        let is_list = |c: &&Container| matches!(c, Container::List { .. });
        self.containers.iter().filter(is_list).count()
    }

    fn start_block(&mut self, kind: &'static str) {
        self.end_block();
        self.block = Some(Block {
            kind,
            depth: match kind {
                "ordered-list-item" | "unordered-list-item" => self.list_depth().saturating_sub(1),
                _ => 0,
            },
            ..Block::default()
        });
    }

    fn end_block(&mut self) {
        // 没有写完的 HTML 标签到这一段为止。
        self.styles.clear();
        self.script = None;
        let Some(mut block) = self.block.take() else {
            return;
        };
        block.text.truncate(block.text.trim_end().len());
        if block.text.is_empty() {
            return;
        }
        let end = width(&block.text);
        for style in &mut block.styles {
            style.length = style.length.min(end.saturating_sub(style.offset));
        }
        for link in &mut block.links {
            link.length = link.length.min(end.saturating_sub(link.offset));
        }
        block.styles.retain(|s| s.length > 0);
        block.links.retain(|l| l.length > 0);
        let is_plain = block.kind == "unstyled";
        self.done.blocks.push(block);
        if let Some(Container::List { native: false, .. }) = self.containers.last()
            && is_plain
        {
            self.text_list = Some(self.done.blocks.len());
        }
    }

    fn current(&mut self) -> &mut Block {
        if self.block.is_none() {
            self.start_paragraph();
        }
        self.block.as_mut().expect("刚刚建好")
    }

    fn push(&mut self, text: &str) {
        if let Some((_, caption)) = &mut self.image {
            caption.push_str(text);
        } else if let Some(raw) = &mut self.raw {
            raw.push_str(text);
        } else {
            self.current().text.push_str(text);
            self.is_fresh = false;
        }
    }

    fn push_styled(&mut self, text: &str, style: &'static str) {
        self.current();
        self.styles.push((style, self.position()));
        self.push(text);
        self.end_style(style);
    }

    /// 占一整行的东西：分隔线和图片。返回它的编号。
    fn push_atomic(&mut self, kind: &str, data: Value) {
        self.end_block();
        let key = self.add_entity(kind, data);
        self.done.blocks.push(Block {
            text: " ".into(),
            kind: "atomic",
            links: vec![EntityRange {
                offset: 0,
                length: 1,
                key,
            }],
            ..Block::default()
        });
    }

    /// 图片单独占一行，把所在的一段从中间分开；分开前后的样式和链接都保留。
    fn push_image(&mut self, source: String, caption: String) {
        for (style, offset) in self.styles.clone() {
            self.write_style(style, offset);
        }
        self.write_link();
        let styles = std::mem::take(&mut self.styles);
        let kind = self.block.as_ref().map(|b| b.kind);
        self.push_atomic("IMAGE", json!({"src": source, "caption": caption}));
        self.done.images.push(Image {
            source,
            caption,
            entity: self.done.entities.len(),
        });
        if let Some(kind) = kind {
            self.start_block(match kind {
                "ordered-list-item" | "unordered-list-item" => "unstyled",
                kind => kind,
            });
        }
        self.styles = styles.into_iter().map(|(style, _)| (style, 0)).collect();
        if let Some(link) = &mut self.link {
            link.2 = 0;
        }
    }

    fn formula(&mut self, tex: &str, fence: &str) {
        // “$5 到 $”之间有汉字时是价钱，不是公式。
        if fence == "$" && tex.chars().any(|c| ('\u{3000}'..='\u{9fff}').contains(&c)) {
            self.push(&format!("${tex}$"));
            return;
        }
        self.done.rewritten.insert("公式");
        match formula::to_text(tex) {
            Some(text) => self.push(&text),
            None => {
                self.done.formulas.push(tex.trim().into());
                self.push_styled(tex.trim(), "CODE");
            }
        }
    }

    /// 认得的标签转成样式，注释去掉，其他的当作普通文字。
    fn html(&mut self, html: &str) {
        let mut rest = html;
        while let Some(at) = rest.find('<') {
            self.push(&rest[..at]);
            rest = &rest[at..];
            if let Some(comment) = rest.strip_prefix("<!--") {
                rest = comment.split_once("-->").map_or("", |(_, tail)| tail);
                continue;
            }
            let Some(end) = rest.find('>') else { break };
            let (tag, tail) = rest.split_at(end + 1);
            rest = tail;
            let name = tag.trim_matches(['<', '>', '/']).to_ascii_lowercase();
            let name = name.split([' ', '\n']).next().unwrap_or_default();
            let is_end = tag.starts_with("</");
            let style = match name {
                "b" | "strong" => "BOLD",
                "i" | "em" => "ITALIC",
                "u" | "ins" => "UNDERLINE",
                "s" | "del" | "strike" => "STRIKETHROUGH",
                "mark" => "MARK",
                "code" => "CODE",
                "br" => {
                    self.push("\n");
                    continue;
                }
                "sub" | "sup" => {
                    self.script(name == "sup", is_end);
                    continue;
                }
                "img" => {
                    match attribute(tag, "src") {
                        Some(source) if !source.is_empty() => {
                            let caption = attribute(tag, "alt").unwrap_or_default();
                            self.push_image(source, caption);
                        }
                        _ => self.push(tag),
                    }
                    continue;
                }
                _ => {
                    self.push(tag);
                    continue;
                }
            };
            if is_end {
                self.end_style(style);
            } else {
                self.current();
                self.styles.push((style, self.position()));
            }
        }
        self.push(rest);
    }

    fn script(&mut self, is_super: bool, is_end: bool) {
        if !is_end {
            self.script = Some((is_super, self.current().text.len()));
            return;
        }
        let start = self.script.take().map(|(_, start)| start);
        let text = &mut self.current().text;
        if let Some(start) = start.filter(|start| *start <= text.len()) {
            let inside = text.split_off(start);
            let mark = if is_super { '^' } else { '_' };
            let written = formula::script(&inside, is_super);
            text.push_str(&written.unwrap_or(format!("{mark}{inside}")));
        }
    }

    fn position(&self) -> usize {
        self.block.as_ref().map_or(0, |b| width(&b.text))
    }

    fn end_style(&mut self, style: &'static str) {
        if let Some(at) = self.styles.iter().rposition(|(s, _)| *s == style) {
            let (_, offset) = self.styles.remove(at);
            self.write_style(style, offset);
        }
    }

    fn write_style(&mut self, style: &'static str, offset: usize) {
        let length = self.position().saturating_sub(offset);
        if length > 0 {
            self.current().styles.push(Style {
                offset,
                length,
                style,
            });
        }
    }

    fn write_link(&mut self) {
        let Some((url, title, offset)) = self.link.clone() else {
            return;
        };
        let length = self.position().saturating_sub(offset);
        if length > 0 {
            let data = json!({"url": url, "title": title, "display": "inline"});
            let key = self.add_entity("LINK", data);
            self.current().links.push(EntityRange {
                offset,
                length,
                key,
            });
        }
    }

    fn add_entity(&mut self, kind: &str, data: Value) -> usize {
        let key = self.done.entities.len() + 1;
        let entity = json!({"type": kind, "mutability": "IMMUTABLE", "data": data});
        self.done.entities.insert(key.to_string(), entity);
        key
    }
}

/// 写成文字的列表，每深一层缩进这么多。行首的半角空格会显得太窄。
const INDENT: &str = "\u{3000}\u{3000}";

fn is_heading(block: &Block) -> bool {
    block.kind.starts_with("header")
}

impl Block {
    fn prefix(&mut self, text: &str) {
        self.text.insert_str(0, text);
        let moved = width(text);
        self.styles.iter_mut().for_each(|s| s.offset += moved);
        self.links.iter_mut().for_each(|l| l.offset += moved);
    }
}

/// 属性区里的 `title: 标题`，标题可以带引号。
fn front_title(line: &str) -> Option<String> {
    let title = line.strip_prefix("title:")?.trim();
    let title = serde_json::from_str(title).unwrap_or_else(|_| {
        let inside = title.strip_prefix('\'').and_then(|t| t.strip_suffix('\''));
        inside.map_or(title.into(), |t| t.replace("''", "'"))
    });
    (!title.is_empty()).then_some(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(markdown: &str) -> Vec<(String, String, usize)> {
        let text = RichText::from_markdown(markdown).unwrap();
        let blocks = text.blocks.into_iter();
        blocks.map(|b| (b.kind.into(), b.text, b.depth)).collect()
    }

    fn block(kind: &str, text: &str, depth: usize) -> (String, String, usize) {
        (kind.into(), text.into(), depth)
    }

    #[test]
    fn each_kind_of_paragraph_keeps_its_role() {
        let markdown = "## 小标题\n\n第一行\n第二行\n\n> 引文一\n>\n> 引文二\n\n- 甲\n  - 甲之一\n- 乙\n\n  乙的第二段\n\n1. 一\n2. 二\n\n---\n\n```\nlet x;\n\ny\n```\n\n结尾";
        assert_eq!(
            blocks(markdown),
            [
                block("header-two", "小标题", 0),
                block("unstyled", "第一行\n第二行", 0),
                block("blockquote", "引文一", 0),
                block("blockquote", "引文二", 0),
                block("unordered-list-item", "甲", 0),
                block("unordered-list-item", "甲之一", 1),
                block("unordered-list-item", "乙\n乙的第二段", 0),
                block("ordered-list-item", "一", 0),
                block("ordered-list-item", "二", 0),
                block("atomic", " ", 0),
                block("code-block", "let x;\n\ny", 0),
                block("unstyled", "结尾", 0),
            ]
        );
    }

    #[test]
    fn styles_and_links_count_in_utf16() {
        let text =
            RichText::from_markdown("😀**粗*斜*体**和[链接](https://example.com/a?b=1&c=2)。")
                .unwrap();
        let written = json!(text);
        let block = &written["blocks"][0];
        assert_eq!(block["text"], "😀粗斜体和链接。");
        assert_eq!(
            block["inlineStyleRanges"],
            json!([
                {"offset": 3, "length": 1, "style": "ITALIC"},
                {"offset": 2, "length": 3, "style": "BOLD"},
            ])
        );
        assert_eq!(
            block["entityRanges"],
            json!([{"offset": 6, "length": 2, "key": 1}])
        );
        assert_eq!(
            written["entityMap"]["1"],
            json!({"type": "LINK", "mutability": "IMMUTABLE", "data": {
                "url": "https://example.com/a?b=1&c=2", "title": "", "display": "inline"}})
        );
        assert_eq!(text.length(), 8);
    }

    #[test]
    fn unsupported_content_is_not_dropped_silently() {
        assert!(RichText::from_markdown("![图]()").is_err());
        assert_eq!(
            blocks("a <kbd>键</kbd>\n\n<div>块</div>"),
            [
                block("unstyled", "a <kbd>键</kbd>", 0),
                block("unstyled", "<div>块</div>", 0)
            ]
        );
        assert!(blocks(" \n\n").is_empty());
    }

    /// 一段文字里每种样式盖住的字。
    fn styled(markdown: &str) -> Vec<(String, String)> {
        let text = RichText::from_markdown(markdown).unwrap();
        let found = text.blocks.iter().flat_map(|b| {
            b.styles.iter().map(|s| {
                let units: Vec<u16> = b.text.encode_utf16().collect();
                let covered = &units[s.offset..s.offset + s.length];
                (s.style.to_string(), String::from_utf16(covered).unwrap())
            })
        });
        found.collect()
    }

    #[test]
    fn emphasis_works_next_to_chinese_punctuation() {
        let markdown = "汉字**“标点”**后面。汉字**加粗。**后面，**《书》**的*“斜”*和~~（删）~~了";
        assert_eq!(
            blocks(markdown),
            [block(
                "unstyled",
                "汉字“标点”后面。汉字加粗。后面，《书》的“斜”和（删）了",
                0
            )]
        );
        let bold = |text: &str| ("BOLD".to_string(), text.to_string());
        assert_eq!(
            styled(markdown),
            [
                bold("“标点”"),
                bold("加粗。"),
                bold("《书》"),
                ("ITALIC".into(), "“斜”".into()),
                ("STRIKETHROUGH".into(), "（删）".into()),
            ]
        );
        assert_eq!(
            styled("**重点：“甲”**和**“乙”**"),
            [bold("重点：“甲”"), bold("“乙”")]
        );
        // 不是强调的星号照旧。
        assert_eq!(
            blocks("2 * 3 \\*星\\*\n\n`**“码”**后`"),
            [
                block("unstyled", "2 * 3 *星*", 0),
                block("unstyled", "**“码”**后", 0)
            ]
        );
    }

    #[test]
    fn numbers_stay_right_where_douban_would_restart_them() {
        assert_eq!(
            blocks(
                "1. 一\n   - 甲\n\n     甲的第二段\n   - 乙\n2. 二\n\n   ```\n   码\n   ```\n\n   续\n3. 三"
            ),
            [
                block(
                    "unstyled",
                    "1. 一\n　　• 甲\n　　　　甲的第二段\n　　• 乙\n2. 二",
                    0
                ),
                block("code-block", "码", 0),
                block("unstyled", "　　续\n3. 三", 0),
            ]
        );
        assert_eq!(blocks("3. 从三开始")[0].1, "3. 从三开始");
        assert_eq!(
            blocks("1. 一\n   1. 一之一\n2. 二"),
            [
                block("ordered-list-item", "一", 0),
                block("ordered-list-item", "一之一", 1),
                block("ordered-list-item", "二", 0),
            ]
        );
        assert_eq!(
            blocks("- [x] 完成\n- [ ] 待办\n  > 引文\n"),
            [
                block("unordered-list-item", "☑ 完成", 0),
                block("unordered-list-item", "☐ 待办", 0),
                block("blockquote", "引文", 0),
            ]
        );
    }

    #[test]
    fn tables_footnotes_and_formulas_are_written_out() {
        let markdown = "| 书名 | 作者 | 评分 |\n|---|---|--:|\n| 国富论 | **亚当·斯密** | 5 |\n| 三体 | | 4 |\n\n\
            先引后面的[^b]，再引[^1]。$x^2$ 和 $\\frac{1}{2}$，价格$5到$6，$100 元$。\n\n[^1]: 第一条**重**\n[^b]: 第二条";
        assert_eq!(
            blocks(markdown),
            [
                block("unordered-list-item", "国富论\n作者：亚当·斯密\n评分：5", 0),
                block("unordered-list-item", "三体\n评分：4", 0),
                block(
                    "unstyled",
                    "先引后面的[1]，再引[2]。x² 和 \\frac{1}{2}，价格$5到$6，$100 元$。",
                    0
                ),
                block("header-three", "注释", 0),
                block("unstyled", "[1] 第二条", 0),
                block("unstyled", "[2] 第一条重", 0),
            ]
        );
        assert_eq!(
            styled(markdown),
            [
                ("BOLD".to_string(), "亚当·斯密".to_string()),
                ("CODE".into(), "\\frac{1}{2}".into()),
                ("BOLD".into(), "重".into()),
            ]
        );
        let notices = RichText::from_markdown(markdown).unwrap().notices();
        assert!(notices[0].contains("公式、脚注、表格"), "{notices:?}");
        assert!(notices[1].contains("\\frac{1}{2}"), "{notices:?}");
    }

    #[test]
    fn common_html_becomes_styles() {
        assert_eq!(
            blocks("<u>下</u>H<sub>2</sub>O x<sup>2</sup> x<sup>乙</sup><br>换行<!-- 注释 -->"),
            [block("unstyled", "下H₂O x² x^乙\n换行", 0)]
        );
        assert_eq!(
            styled("<u>下</u><mark>亮</mark>"),
            [
                ("UNDERLINE".to_string(), "下".to_string()),
                ("MARK".into(), "亮".into())
            ]
        );
        assert!(blocks("<!--\n几行\n注释\n-->").is_empty());
        assert_eq!(
            blocks("> [!NOTE]\n> 正文")[..],
            [
                block("blockquote", "说明", 0),
                block("blockquote", "正文", 0)
            ]
        );
    }

    #[test]
    fn images_split_the_paragraph_and_take_their_captions() {
        let markdown =
            "第一段\n![图一](a.png)\n**粗![](b.png)体**\n\n<img src=\"c.png\" alt=\"图三\">";
        let text = RichText::from_markdown(markdown).unwrap();
        let kinds = text.blocks.iter().map(|b| (b.kind, b.text.as_str()));
        assert_eq!(
            kinds.collect::<Vec<_>>(),
            [
                ("unstyled", "第一段"),
                ("atomic", " "),
                ("unstyled", "粗"),
                ("atomic", " "),
                ("unstyled", "体"),
                ("atomic", " "),
            ]
        );
        assert_eq!(styled(markdown).len(), 2, "两半都是粗体");
        let sources: Vec<_> = text.images.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(sources, ["a.png", "b.png", "c.png"]);
        let mut written = json!(text);
        let uploaded = json!({"id": "9", "src": "https://img/9.jpg"});
        set_image(&mut written, &text.images[2], uploaded);
        assert_eq!(image_ids(&written), ["9"]);
        assert_eq!(images_in(&written)[2]["caption"], "图三");
        assert!(!RichText::from_markdown("![](a.png)").unwrap().is_empty());
    }

    #[test]
    fn the_title_is_found_and_not_repeated() {
        let title = |markdown: &str, given: Option<&str>| {
            let mut text = RichText::from_markdown(markdown).unwrap();
            let title = text.take_title(given);
            let first = text.blocks.first().map(|b| b.text.clone());
            (title.unwrap_or_default(), first.unwrap_or_default())
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(title("# 题目\n\n正文", None), pair("题目", "正文"));
        assert_eq!(title("# 题目\n\n正文", Some("题目")), pair("题目", "正文"));
        assert_eq!(
            title("# 第一章\n\n正文", Some("题目")),
            pair("题目", "第一章")
        );
        let front = "---\ntitle: \"带：冒号\"\ntags: [a]\n---\n正文";
        assert_eq!(title(front, None), pair("带：冒号", "正文"));
        assert_eq!(title("## 小节", None), pair("", "小节"));
    }
}
