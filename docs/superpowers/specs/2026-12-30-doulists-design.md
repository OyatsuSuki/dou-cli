# 豆列与自己的帖子

目标：在自己收着的、写过的内容里找文章，并能查看、导出和修改豆列。

## 命令

见 [命令的结构](2026-12-30-commands-design.md)。同一篇文章在几个豆列里时只列一次，`doulists` 写明在哪几个。核对正文、排序、保存表格与其他文章相同。

写入沿用现有的三项权限：新建和只加一项用 `write_single`，加多项用 `write_batch`，移除用 `write_delete`。写入后读回豆列核对，断网时也据此判断是否已经生效。

## 豆瓣接口（2026-12-30 实测）

都用网页。移动接口 `doulist/{id}/posts` 读不到非公开的豆列，返回 403。

| 内容 | 地址 | 说明 |
|---|---|---|
| 发过、回复过、喜欢过的帖子 | `www.douban.com/group/people/{id}/publish`、`/reply`、`/likes`，`?start=` | 每页 50；时间是最后回复时间，不当作发表时间；没有摘要 |
| 创建的豆列 | `www.douban.com/people/{id}/doulists/all` | 包括非公开的 |
| 关注的豆列 | `…/doulists/collect` | 实际给出的可能少于页面上写的数目 |
| 豆列内容 | `www.douban.com/doulist/{id}/?start=` | 每页 25；已删除或没有权限的条目没有 `data-id` |
| 豆列里的文章 | 同上，加 `sub_type=10&sort=time` | 跳过作品，少翻很多页 |

每个条目由分类编号和 ID 共同确定：1001 图书，1002 影视（分不出电影和剧集），1003 音乐，3114 游戏，1013 小组帖子和“动态”，1015 日记，1012 评论，3049 读书笔记，3055 旧式广播。

写入都是带 `ck` 的 `POST`：

| 操作 | 地址 | 表单 |
|---|---|---|
| 新建 | `/j/doulist/add` | `title`、`is_private`（`true` 或 `false`） |
| 添加 | `/j/doulist/{id}/additem` | `sid`、`skind`、`comment`、`sync_to_mb`（空表示不发广播）；已在里面的会改掉附言 |
| 移除 | `/j/doulist/{id}/removeitem` | `tid`、`tkind` |

## 不做的

- 删除整个豆列、改名、调整顺序：在网页上做更方便。
- 撤销豆列的改动：移除后重新添加，附言和位置都不会恢复，所以在预览里显示附言。
