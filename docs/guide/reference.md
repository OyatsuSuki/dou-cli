[首页](../../README.md) | [记录](records.md) | [文章、豆列和其他人](community.md) | [发表和修改](publish.md) | **参考**

# 参考

全部命令、配置、自动更新，以及数据存在哪里。

- [全部命令](#全部命令)
- [交给 AI agent](#交给-ai-agent)
- [配置](#配置)
- [自动更新](#自动更新)
- [数据和隐私](#数据和隐私)

## 全部命令

| 用途 | 命令 | 说明 |
|---|---|---|
| 查找和查看 | `dou search <词>` | 在豆瓣上查找作品或文章；`--of`、`--in` 限定范围，`--from` 批量查找作品 |
| | `dou show <作品>` | 一个作品的信息、你的记录和标记过的其他版本 |
| | `dou show <文章链接>…` | 文章全文；`--replies` 附上回复，`-o <目录>` 存成 Markdown |
| | `dou show <人、小组或豆列>` | 介绍和各项数量 |
| | `dou list [什么] [--of 对象]` | 列出对象里的东西，默认是你的记录，见下表 |
| | `dou stats [--of <人>]` | 统计记录，默认是你的 |
| 修改 | `dou set <作品>…` | 新增或修改记录 |
| | `dou set <文章或豆列的链接>` | 修改自己的文章或豆列 |
| | `dou delete <作品>…` | 删除记录 |
| | `dou delete <文章、回复、草稿或豆列的链接>…` | 删除自己的内容 |
| | `dou new 豆列 <名字>` | 新建豆列 |
| | `dou new 日记、广播、帖子、评论、转发 …` | 发表文章，`--draft` 只存草稿 |
| | `dou add <内容>… --to <豆列>`、`dou remove <内容>… --from <豆列>` | 放进豆列、从豆列移除 |
| 互动 | `dou follow <人、小组或豆列>…` | 关注，或加入小组；`--cancel` 取消 |
| | `dou like <文章、回复或短评>…` | 赞；`--cancel` 取消 |
| | `dou reply <文章、回复或人> <内容>` | 公开回复，或回复豆邮；内容写 `-` 从标准输入读 |
| 清单和历史 | `dou export [什么] [--of 对象]` | 导出 `list` 能列出的作品和文章：作品存成修改清单，文章存成表格或 Markdown；`-o backup.json` 备份记录 |
| | `dou import <清单>` | 读回清单，预览或写入 |
| | `dou history`、`dou undo <批次号>` | 写入历史和撤销 |
| 标签表 | `dou tag export`、`import`、`assign` | 申请、批准标签，按标签归类 |
| 本机 | `dou sync` | 同步记录，`--kind` 可以只同步一类；`--details` 再收集归类线索 |
| | `dou login`、`logout`、`whoami` | 账号 |
| | `dou config`、`dou update` | 配置和更新 |

`list` 能列出的东西，加粗的是省略时的默认。其中的作品和文章也能用 `export` 导出：

| 对象 | `--of` 的写法 | 里面有什么 |
|---|---|---|
| 你自己 | 不写，或写 `我` | **记录**、豆列、标签、社区、帖子、日记、评论、广播、笔记、喜欢过、回复过、关注、粉丝、小组、动态、小组动态、提醒、豆邮、推荐、榜单 |
| 别人 | 主页链接 | **记录**、关注、粉丝、小组、豆列、社区、日记、评论、广播、笔记、豆邮（和对方的对话） |
| 作品 | 作品 ID、ISBN 或链接 | **评论**、短评、相似，图书还有笔记 |
| 小组 | 链接，或你加入的小组的名字 | **帖子** |
| 豆列 | 链接，或你的豆列的名字 | **条目** |
| 榜单 | 链接，或名字里的一段 | **条目** |
| 文章 | 链接 | **回复** |

`<作品>` 可以是作品 ID、ISBN 或豆瓣链接。舞台剧、播客等其他类型还不支持。

会修改豆瓣的命令都默认只预览，加 `--apply` 才写入。

## 交给 AI agent

把 [`skills/dou`](../../skills/dou) 复制到 agent 的 skills 目录，例如 `~/.claude/skills/dou`，然后直接说“把我想读里 2015 年以前的书列出来，我告诉你哪些读过”。哪些书读过只有你知道，agent 负责填表、预览，等你同意后再写入。

不希望 agent 执行某类写入时，可以把对应的配置设为 `deny`，例如 `dou config set write_delete deny`。这只能防止误操作，因为能运行 `dou config set` 的程序也能把它改回来。

### 退出码

| 退出码 | 含义 |
|---|---|
| 0 | 成功 |
| 1 | 一般错误 |
| 2 | 参数或清单有误 |
| 3 | 需要登录 |
| 4 | 被限流或要求验证 |
| 5 | 批次没有全部完成 |
| 6 | 需要用户决定，或被配置禁止 |

## 配置

`dou config list` 查看全部配置，`dou config set <名称> <值>` 修改。

| 名称 | 默认值 | 说明 |
|---|---|---|
| `write_single` | `preview` | 只写了一项的 `dou set`、`dou add`，`dou follow`、`dou like`，以及 `dou new 豆列`：`deny` 禁止写入，`preview` 默认只预览，`apply` 直接写入 |
| `write_batch` | `preview` | `dou import`、`dou undo`，以及写了多项的上述命令，取值同上 |
| `write_delete` | `preview` | `dou delete`、`dou remove`，以及撤销发表和回复，取值同上 |
| `write_publish` | `preview` | `dou reply`（包括豆邮）、用 `dou new` 发表和用 `dou set` 修改文章，取值同上 |
| `broadcast` | `false` | 修改时是否发广播 |
| `on_date_change` | `ask` | 标记日期会改变时：`ask` 停下询问，`accept` 接受，`comment` 附在短评末尾 |
| `comment_on_status_change` | `separate` | 改状态时旧短评：`separate` 留在旧状态，`keep` 沿用 |
| `new_tags` | `ask` | 写入会新建标签时：`ask` 停下等你同意，`allow` 直接新建 |
| `doumail` | `off` | 是否允许读和回复豆邮，`on` 为允许 |
| `plan_dir` | 数据目录下的 `plans` | 清单默认存放的目录 |
| `auto_update` | `on` | `on` 自动更新，`notify` 只提示，`off` 不检查 |
| `request_interval_ms` | `1000` | 两次请求的最短间隔，单位毫秒 |

## 自动更新

从 Releases 下载的程序每天在后台检查一次新版本，自动下载并替换自己，下次运行时会告诉你。更新不会拖慢正在执行的命令；下载的文件要通过 SHA-256 校验，并且能在本机运行，才会换上。

```bash
dou update                             # 立即更新
dou update --check                     # 只看有没有新版本
dou config set auto_update notify      # 只提示，不自动安装
dou config set auto_update off         # 不检查
```

自己编译的程序不会自动更新。

## 数据和隐私

你的记录和读过全文的文章保存在本机的 SQLite 数据库里，动态、提醒、豆邮和别人的记录不保存。你用 dou 发表、修改和删除的内容，包括回复和草稿，会留在写入历史里，豆邮只记发给了谁。dou 只与豆瓣通信，另外会访问 GitHub 检查更新，不向其他地方发送数据。它不读取浏览器里的 Cookie；无法扫码时可以用 `dou login --cookie` 自己粘贴。

Linux 上，配置和登录信息在 `~/.config/dou/`，数据库和清单在 `~/.local/share/dou/`，其他系统使用各自的标准目录。设置环境变量 `DOU_HOME` 可以把它们集中到一处。登录信息以明文保存，在 Linux 和 macOS 上只有你自己的账号可以读取。`dou logout` 会删除它。
