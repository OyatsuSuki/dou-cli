# 发表

0.11.0。`dou new` 加上日记、广播、帖子、评论和转发。

## 行为

- **正文**是 Markdown，用 pulldown-cmark 解析，再转成豆瓣编辑器的格式。单独的换行保留，因为中文写作通常一段一行。豆瓣没有的格式和图片怎样处理，见 `2026-12-31-markdown-design.md`。
- **预览**给出全文、发表在哪里、谁能看到。每次一篇，权限用 `write_publish`。
- **草稿**存在豆瓣，不存在本地，用户可以到网页上接着改。长评和转发没有草稿接口。
- **不重复发**：地点、标题和正文都相同，而且上次没有失败、也没有删掉，就拒绝。回复用同一个判断（`refuse_repeat`）。
- **核对**：发出后读回来。要求仅自己可见却没有确认到时，结果是 `unverified`，并提醒用户马上查看。
- **撤销**就是删除，权限用 `write_delete`。历史里存着全文，所以 `dou history` 列表只给开头，写明批次时才给全文。
- **评分**：长评没写评分时沿用已有的。发表后豆瓣是否会改动标记没有验证过，只提醒用户同步。

## 接口

移动接口在 `m.douban.com/rexxar/api/v2/` 下。发表和存草稿的请求体是 **JSON**，`ck` 放在 `X-CSRF-TOKEN` 请求头里；发成表单时豆瓣返回 500。

| 动作 | 请求 | 内容 |
|---|---|---|
| 发表 | `POST topic/post` | `subtype`（`note` 日记、`personal` 广播、`group` 帖子）、`title`、`content`（JSON 文本）、`send_status` 是否同步到动态、`accessible`（`public`、`private`）、`reply_limit`（`A` 所有人），帖子另有 `group_id`、没有后两项 |
| 存草稿 | `POST dwarf/drafts` | `draft_props`（JSON 文本）：`title`、`content`、`subtype`、`group`、`group_id` |
| 读、删草稿 | `GET`、`DELETE dwarf/{id}` | `ck` 写在地址里。`DELETE dwarf/drafts` 会清空全部草稿，不要用 |
| 长评 | `POST {book、movie…}/j/review/create`，表单 | `is_rich=1`、`review[subject_id]`、`review[title]`、`review[text]`（同样的 JSON 文本）、`review[rating]`、`review[spoiler]`（`on` 或空），游戏另有 `review[rtype]=R`。错误在 `errors` 里，验证码是其中的 `captcha` |
| 检查长评 | `POST {book、movie…}/j/review/preview` | 同上，只返回排版结果，不保存 |
| 转发 | `POST {部分}/{id}/reshare`，旧广播为 `POST www/j/status/reshare`（`sid`） | `text`，最多 350 字 |
| 删除 | 帖子、新版日记和广播 `POST group/topic/{id}/delete`；旧日记 `POST www/note/{id}/remove`；长评 `POST {book、movie…}/review/{id}/remove`；旧广播 `POST www/j/status/delete`（`sid`） | `ck` |

- 新发表的日记地址是 `/topic/{id}/`，和广播一样，靠 `subtype` 为 `note` 区分。旧日记仍是 `/note/{id}/`。
- 新版内容用 `is_private` 表示仅自己可见，旧日记用 `domain`（`P` 为公开）。
- 某人的日记列表：接口 `user/{id}/notes` 只返回旧日记，新日记只计入 `total`；网页 `www/people/{id}/notes` 两种都有，但没有赞数。同一个 `start` 两边对得上，所以合起来读，每页 10 篇。
- 要验证码时错误编号是 1078。
- 草稿的 ID 是数字，其他是文字。
- 短时间内发表同样的内容，豆瓣返回过“发布失败，请重试”（HTTP 400），那一次没有发出。

内容格式是 Draft.js：`blocks` 是一段段文字，种类有 `header-one` 到 `header-four`、`unstyled`、`blockquote`、`ordered-list-item`、`unordered-list-item`、`code-block`、`atomic`；加粗等样式和链接按 UTF-16 位置标出，链接在 `entityMap` 里，种类是 `LINK`；分隔线是种类为 `SEPARATOR` 的 `atomic`。

## 验证

2026-12-30 在真实账号上做过，做完即删：存草稿、发表仅自己可见的日记和广播。未登录打开仅自己可见的广播，豆瓣返回 403。长评的格式用检查接口确认过，没有真正发表。小组帖子、公开发表、长评和转发只在模拟环境里测过。
