# 图书记录整理：设计

## 目标

把“想读”里其实已读完的书批量改为“读过”，原有标签保留，并可逐本填写短评、评分、标签和读过日期。术语见 [GLOSSARY.md](../../../GLOSSARY.md)。

首版不包含：影视、音乐、游戏等作品，作品查询，社区内容，MCP。

## 流程

1. `dou login`：豆瓣 App 扫码。备用：`dou login --cookie` 从标准输入读取。不读取浏览器数据。
2. `dou sync`：把全部图书记录拉到本地 SQLite。三种状态全部取完才更新“已在豆瓣移除”的标记，不删除本地旧数据。
3. `dou plan export --status wish`：导出 Excel 修改清单，默认存到 `plan_dir`；`-o x.csv` 导出 CSV。
4. 人或 agent 填写 `new_*` 列。
5. `dou plan run <文件>`：预览；加 `--apply` 写入。

## 修改清单

只读列：`id,title,authors,press,pubdate,marked_at,status,rating,comment,tags,rev`。
可填列：`new_status,new_rating,new_comment,new_tags,read_date`。

- 可填列为空表示不改，`-` 表示清空（评分、短评、标签可清空）。
- `rev` 是导出时的版本标记。豆瓣上的记录之后又变过，该行报 `conflict`，不写入。
- 只有 `id` 是必需列，agent 可以生成只含所需列的 CSV。缺 `rev` 时用本地库的版本标记。

## 写入规则

- 每一行：读取现状 → 比较 → 先记日志 → 提交一次 → 读回核对。未指定的字段保留原值；例外是改变状态时，短评默认从空开始（见“短评”）。
- 只在原记录上修改，绝不先删除再标记，以免丢失豆瓣上的历史。
- 遇到限流、验证码、登录失效、网络错误或读回不一致，立即停下，其余行为 `pending`。再次执行同一清单会跳过已完成的行。
- 每次写入都记入批次，`dou undo <批次>` 恢复旧值。豆瓣上的标记日期不保证能恢复。

## 权限与配置

| 配置项 | 取值 | 默认 |
|---|---|---|
| `write_single` | `deny` / `preview` / `apply` | `preview` |
| `write_batch` | 同上，也管 `undo` | `preview` |
| `write_delete` | 同上 | `preview` |
| `broadcast` | `true` / `false` | `false` |
| `on_date_change` | `ask` / `accept` / `comment` | `ask` |
| `comment_on_status_change` | `separate` / `keep` | `separate` |
| `request_interval_ms` | 毫秒 | `1000` |

- `deny` 时加 `--apply` 也不写入。
- 每类写入命令首次运行时，输出的 `notices` 说明对应配置项。

## 标记日期

豆瓣网页的标记表单没有日期字段，不能指定日期。实测（2026-12-30）改变状态后标记日期变为当天，App 的标记历史保留原状态和原日期。因此：

- `ask`：遇到会改变已有记录状态的写入时，在写任何一本之前停下，返回 `date_decision_required` 和可选项。
- `accept`：接受豆瓣给出的日期；原标记日期留在本地的批次日志里。
- `comment`：把原标记日期附在短评末尾。
- `--on-date-change` 可只对本次生效，用于拿一本书试验。
- 读过日期只存本地。

## 短评

标记历史里每个状态各有短评。实测若把旧短评随新状态提交，历史里会出现两份相同的短评。因此改变状态且没有填写新短评时，默认提交空短评；`keep` 或 `--keep-comment` 可沿用旧短评。撤销时原样恢复。

## 输出

标准输出始终是一个 JSON 对象：`{"ok":true,"data":…,"notices":[…]}` 或 `{"ok":false,"error":{"code","message"}}`。`--table` 供人阅读。进度和二维码走标准错误。

退出码：0 成功，1 一般错误，2 参数错误，3 需要登录，4 被限流或要求验证，5 批次未全部完成，6 需要用户决定或被配置禁止。

## 清单的颜色和广播

用户习惯用颜色标记，所以 `.xlsx` 清单的“新状态”没有文字时按底色识别：绿色为读过，蓝色为在读，白、灰、黑忽略，其他颜色报错。`broadcast` 列决定单本是否发广播，优先于命令参数和配置。它用 ☐ 和 ☑ 字符做勾选框，因为 Excel 自带的勾选框在 OnlyOffice 里只显示 TRUE 和 FALSE。

## 发布和更新

`main` 上的版本号还没有发布过时，CI 在测试通过后为五个平台编译单文件程序，连同 `SHA256SUMS` 发布到 GitHub Releases。发布版编译时带有 `DOU_RELEASE`，只有它们会自动更新，以免替换掉开发者自己编译的程序。

命令执行完后，距上次检查超过一天就启动一个后台进程：从 `releases/latest` 的跳转地址得到版本号，下载并核对校验值，试运行新程序，再用改名的方式替换自己。结果写入 `update.json`，由下一次命令显示在 `notices` 里。校验文件与程序来自同一个发布页，所以它防的是下载损坏，不能防仓库本身被入侵。
