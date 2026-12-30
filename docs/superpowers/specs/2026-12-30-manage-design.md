# 修改和删除自己的内容

`dou set` 和 `dou delete` 原来只管记录，现在也接受自己的文章和豆列的链接，`delete` 还接受回复和草稿。不加新命令。

## 决定

- **链接决定删什么**：作品链接删记录，其他链接删它本身，两种不能写在一条命令里。豆列只认链接，不认名字，免得名字相近时删错。
- **只动自己的**：先读出作者核对。文章作者能删别人的回复，dou 不做。
- **留底**：删除前，文章和回复的文字记入历史，豆列的条目存成 `deleted-doulist-<ID>-<时间>.json`。存不下就不删。
- **修改能撤销，删除不能**：修改前的内容按豆瓣自己的格式存在 `actions.before`（库的第 3 版），撤销时原样写回。撤销不检查之后有没有在网页上又改过，预览会列出改动。
- **图片和视频**：图片可以沿用和新增，见 `2026-12-31-markdown-design.md`。原文有视频或画廊时不修改；换正文时，有作品卡片等也不修改。旧版日记的可见范围有单独的接口，不受影响。
- **权限**：删除用 `write_delete`，修改文章用 `write_publish`，修改豆列用 `write_single`。
- **黑名单不做**：加入有接口（`POST www/j/contact/addtoblacklist`，`people`），但名单为空时看不到移出的入口，不能保证撤得回来。

## 接口

都要登录。编辑页带有原文的 Draft.js 内容和全部设置，没改的项也要一起提交。

| 用途 | 接口 | 说明 |
|---|---|---|
| 新版日记、广播的编辑页 | `GET www/topic/{id}/edit` | 原文和设置在 `__INIT_STATE__.topic`，图片在 `__INIT_STATE__.topic.photos` |
| 小组帖子的编辑页 | `GET www/group/topic/{id}/edit` | 同上，另有 `__INIT_STATE__.group`。日记用这个地址是 404 |
| 修改上面三种 | `POST group/topic/{id}/post`（移动接口） | JSON，`ck` 放请求头；`accessible` 是 `public` 或 `private` |
| 旧版日记 | `GET www/note/{id}/edit`，`POST www/j/note/publish` | 表单 `note-editor-form`，另加 `action=edit`；开关提交为 `on` 或空 |
| 旧版日记的可见范围 | `POST www/j/note/settings` | `note_privacy`：`P` 公开，`S` 朋友可见，`X` 仅自己可见 |
| 长评 | `GET {book、movie…}/review/{id}/edit`，`POST …/j/review/{id}/update` | 表单 `review-editor-form`，参数与发表相同 |
| 豆列的设置 | `GET`、`POST www/doulist/{id}/edit` | `dl_title`、`dl_about`、`dl_private`、`dl_tags`（可重复）、`dl_submit`；返回 `r` |
| 删除豆列 | `POST www/doulist/{id}/remove` | 只有 `ck` |

其他删除接口见 publish-design 和 engage-design。

## 实测

2026-12-30 在真实账号上，只用当时新建的内容，做完即删：私密豆列改名、改介绍、撤销、删除；仅自己可见的新版日记改标题和正文、撤销、删除。改可见范围、旧版日记、长评和小组帖子只核对过读取和预览，没有真正提交。
