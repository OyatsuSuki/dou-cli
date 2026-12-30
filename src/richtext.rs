//! 把 Markdown 转成豆瓣编辑器使用的内容格式（Draft.js）。

use crate::error::{Result, invalid};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// 豆瓣编辑器里的一篇内容。
#[derive(Debug, Clone, Default, Serialize)]
pub struct RichText {
    blocks: Vec<Block>,
    #[serde(rename = "entityMap")]
    entities: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize)]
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
        let mut writer = Writer::default();
        for event in Parser::new_ext(markdown, Options::ENABLE_STRIKETHROUGH) {
            writer.take(event)?;
        }
        writer.end_block();
        Ok(writer.done)
    }

    /// 不算空白的字数。
    pub fn length(&self) -> usize {
        let text = self.blocks.iter().flat_map(|b| b.text.chars());
        text.filter(|c| !c.is_whitespace()).count()
    }
}

#[derive(Default)]
struct Writer {
    done: RichText,
    block: Option<Block>,
    /// 外层的列表，是否有序。
    lists: Vec<bool>,
    quotes: usize,
    /// 还没有结束的加粗等样式，以及开始的位置。
    styles: Vec<(&'static str, usize)>,
    link: Option<(String, String, usize)>,
}

/// Draft.js 的位置按 UTF-16 计。
fn width(text: &str) -> usize {
    text.encode_utf16().count()
}

impl Writer {
    fn take(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Start(tag) => self.start(tag)?,
            Event::End(tag) => self.end(tag),
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => self.push(&text),
            Event::Code(text) => {
                self.styles.push(("CODE", self.position()));
                self.push(&text);
                self.end_style();
            }
            // 中文写作通常一段一行，单独的换行是有意的。
            Event::SoftBreak | Event::HardBreak => self.push("\n"),
            Event::Rule => {
                self.start_block("atomic");
                let key = self.add_entity("SEPARATOR", json!({}));
                let block = self.current();
                block.text = " ".into();
                block.links.push(EntityRange {
                    offset: 0,
                    length: 1,
                    key,
                });
                self.end_block();
            }
            // 没有打开的扩展语法不会出现。
            _ => {}
        }
        Ok(())
    }

    fn start(&mut self, tag: Tag) -> Result<()> {
        match tag {
            Tag::Paragraph if !self.lists.is_empty() => {
                // 列表里同一项的第二段。
                if self.block.as_ref().is_some_and(|b| !b.text.is_empty()) {
                    self.push("\n");
                }
            }
            Tag::Paragraph => self.start_block(if self.quotes > 0 {
                "blockquote"
            } else {
                "unstyled"
            }),
            Tag::Heading { level, .. } => self.start_block(match level {
                HeadingLevel::H1 => "header-one",
                HeadingLevel::H2 => "header-two",
                HeadingLevel::H3 => "header-three",
                _ => "header-four",
            }),
            Tag::BlockQuote(_) => self.quotes += 1,
            Tag::CodeBlock(_) => self.start_block("code-block"),
            Tag::HtmlBlock => self.start_block("unstyled"),
            Tag::List(first) => {
                self.end_block();
                self.lists.push(first.is_some());
            }
            Tag::Item => self.start_block(if self.lists.last() == Some(&true) {
                "ordered-list-item"
            } else {
                "unordered-list-item"
            }),
            Tag::Strong => self.styles.push(("BOLD", self.position())),
            Tag::Emphasis => self.styles.push(("ITALIC", self.position())),
            Tag::Strikethrough => self.styles.push(("STRIKETHROUGH", self.position())),
            Tag::Link {
                dest_url, title, ..
            } => self.link = Some((dest_url.into(), title.into(), self.position())),
            Tag::Image { .. } => {
                return invalid(
                    "正文里有图片，dou 还不能上传。可以去掉图片，或者存成草稿（--draft）后到网页上加",
                );
            }
            _ => {}
        }
        Ok(())
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph if !self.lists.is_empty() => {}
            TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::CodeBlock
            | TagEnd::HtmlBlock
            | TagEnd::Item => self.end_block(),
            TagEnd::BlockQuote(_) => self.quotes -= 1,
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough => self.end_style(),
            TagEnd::Link => {
                let Some((url, title, offset)) = self.link.take() else {
                    return;
                };
                let length = self.position() - offset;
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
            _ => {}
        }
    }

    fn start_block(&mut self, kind: &'static str) {
        self.end_block();
        self.block = Some(Block {
            key: format!("dou{:02}", self.done.blocks.len()),
            text: String::new(),
            kind,
            depth: self.lists.len().saturating_sub(1),
            styles: Vec::new(),
            links: Vec::new(),
            data: Map::new(),
        });
    }

    fn end_block(&mut self) {
        let Some(mut block) = self.block.take() else {
            return;
        };
        if block.kind != "atomic" {
            block.text.truncate(block.text.trim_end().len());
        }
        if !block.text.is_empty() {
            self.done.blocks.push(block);
        }
    }

    fn current(&mut self) -> &mut Block {
        if self.block.is_none() {
            self.start_block("unstyled");
        }
        self.block.as_mut().expect("刚刚建好")
    }

    fn push(&mut self, text: &str) {
        self.current().text.push_str(text);
    }

    fn position(&self) -> usize {
        self.block.as_ref().map_or(0, |b| width(&b.text))
    }

    fn end_style(&mut self) {
        let Some((style, offset)) = self.styles.pop() else {
            return;
        };
        let length = self.position() - offset;
        if length > 0 {
            self.current().styles.push(Style {
                offset,
                length,
                style,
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
        assert!(RichText::from_markdown("看图：![图](a.png)").is_err());
        assert_eq!(
            blocks("a <b>粗</b>\n\n<div>块</div>"),
            [
                block("unstyled", "a <b>粗</b>", 0),
                block("unstyled", "<div>块</div>", 0)
            ]
        );
        assert!(blocks(" \n\n").is_empty());
    }
}
