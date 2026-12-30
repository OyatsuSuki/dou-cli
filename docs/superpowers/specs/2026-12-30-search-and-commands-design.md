# 查找、新增标记与命令层级

## 命令层级

顶层命令是对所有记录通用的动作，只属于某一类对象的操作收在它的子命令里。同一个动作只有一个入口，差别用参数表达。以后加入影视、音乐和游戏时，沿用同一批动作，不新增命令。

0.4.0 的归并：

| 原来 | 现在 |
|---|---|
| `plan export`、`export` | `export`，格式由扩展名决定 |
| `plan run` | `import` |
| `inspect` | `show`，原始数据加 `--raw` |
| `tags` | `tag list` |
| `tag collect` | `sync --details` |
| `tag books` | `list --details` |
| `tag common` | `stats --by common-tag` |
| `tag propose`、`tag approve` | `tag export`、`tag import` |

新增标记不另设命令：`set` 对没有记录的作品就是新增。

## 查找

- 用网页搜索 `search.douban.com/book/subject_search`，结果是网页脚本里的 `window.__DATA__`。每页 15 条，带副标题、译者和出版日期。实测 47 秒内连续 20 次没有被拦。
- 没有用移动接口 `rexxar/api/v2/search/subjects`：约 10 次后返回 403 `need_login`（登录后也一样），恢复时间不稳定，而且没有译者。
- 作者和译者在结果里混在一起，没有可靠的标记，所以一起放在 `authors`。
- 一个 ISBN 可能对应几个作品，例如 9787020002207 是《红楼梦》的全本和上、下册。`book.douban.com/isbn/` 会直接跳到其中一个，所以没有使用。

## 版本

书名去掉括号和空白后相同，并且有一位作者的姓氏部分相同，就视为同一本书的不同版本。两边作者写法完全不同（例如一边是原文）时认不出来，只影响提醒，不影响写入。

## 清单里的新书

没有记录的作品，版本标记写作 `none`，表示“应当还没有记录”。如果之后在别处标记过，执行时报告冲突，不覆盖。只写 `id` 和 `new_status` 的 CSV，本地没有的作品按同样的规则处理，预览时会读取豆瓣确认它存在。
