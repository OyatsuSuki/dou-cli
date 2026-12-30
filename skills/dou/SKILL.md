---
name: dou
description: 用 dou 命令查询、备份和修改用户自己的豆瓣图书记录，包括想读/在读/读过状态、评分、短评和标签。用户提到豆瓣书单、想读清单、标记读过、整理标签、豆瓣读书备份或撤销豆瓣改动时使用。
---

# dou

每条命令向标准输出打印一个 JSON 对象：成功为 `{"ok":true,"data":…,"notices":[…]}`，失败为 `{"ok":false,"error":{"code","message"}}`。把 `notices` 的内容转告用户。参数细节用 `dou <命令> --help` 查看。

## 概念

- **状态**（想读、在读、读过）每本书只有一个；**标签**是用户自己写的词，可以有多个。用户说“改成已读标签”时，通常指把状态改为读过。
- **短评**是附在记录上的简短评论，不是独立发布的书评。标记历史里每个状态各有短评：改状态时不填新短评，新状态的短评就为空；用户想沿用旧短评时加 `--keep-comment`。

## 查询

先 `dou sync`，再用 `dou list` 和 `dou tags` 查本地数据。筛选：`--status`、`--tag`、`--untagged`、`--query`、`--marked-before`、`--marked-after`。`dou list` 默认返回 50 条，`total` 大于 `returned` 时加 `--all`。

## 批量修改

1. 导出清单。用户自己填表时用 `dou plan export --status 想读`，得到带下拉框的 Excel 文件，把输出里的路径告诉用户；由你填写时加 `-o <文件>.csv`。
2. 由用户判断哪些书读过，豆瓣上没有这个信息。可以按作者、年份分组列出，方便用户确认；把用户的回答填入 `new_status`、`new_rating`、`new_comment`、`new_tags`、`read_date`。留空表示不改，`-` 表示清空，`new_tags` 会替换全部原有标签。选标签时优先用 `dou tags` 里已有的词。
3. `dou plan run <文件>` 预览，把改动概要告诉用户。
4. 用户同意后加 `--apply`。每本书约 3 秒。

也可以自己生成 CSV，只有 `id` 列是必需的。

“发广播”列（`broadcast`，`☑` 或 `☐`）决定单本是否发到个人动态，留空按配置，默认不发。只有用户明确要求时才勾选。

`.xlsx` 清单里，“新状态”格子的颜色也会被识别：绿色为读过，蓝色为在读。按颜色识别时，预览的 `notices` 会写明数量，请和用户核对。

## 修改一本

`dou set <id> --status 读过 --rating 5`，预览后加 `--apply`。

## 需要用户决定的情况

- `date_decision_required`：把 `accept` 和 `comment` 的区别告诉用户，由用户选择，再加 `--on-date-change <选项>`；用户希望长期生效时才写入配置。
- `write_denied`：用户禁止了这类写入。告诉用户，不要自行修改配置。
- `auth_required`：请用户在自己的终端运行 `dou login` 扫码。

## 结果

- `summary` 里有 `conflict`：这些书在导出清单后又被改过。重新 `dou sync` 并导出这几本。
- `unverified`：已提交但没确认成功。用 `dou inspect <id>` 查看现状，再决定下一步。
- `pending`：因限流、断网等提前停下。退出码为 4 时先等一段时间，再执行同一份清单，已完成的会跳过。
- 改错了：`dou undo <batch>` 预览，加 `--apply` 恢复。
