# dou

管理自己豆瓣图书记录的命令行工具。主要用途是**批量整理**：把“想读”里早已读完的书改成“读过”，并逐本填写短评、评分和标签。

默认输出 JSON，供 AI agent 调用；加 `--table` 给人看。支持 Linux、macOS 和 Windows。非官方工具。

## 安装

需要 Rust 1.89 或更新版本：

```bash
cargo install --path .
```

给 agent 用时，把 `skills/dou` 复制或链接到 agent 的 skills 目录，例如 `~/.claude/skills/dou`。

## 整理想读清单

```bash
dou login                                        # 用豆瓣 App 扫码
dou sync                                         # 拉取全部图书记录
dou plan export --status 想读 -o books.csv       # 导出修改清单
# 编辑 books.csv
dou plan run books.csv --table                   # 预览
dou plan run books.csv --apply                   # 写入豆瓣
```

清单里只需要填写这几列，留空表示不改：

| 列 | 填写内容 |
|---|---|
| `new_status` | `想读`、`在读`、`读过`，或 `wish`、`doing`、`done` |
| `new_rating` | 1 到 5，`-` 清空 |
| `new_comment` | 短评，最多 350 字，`-` 清空 |
| `new_tags` | 空格或逗号分隔，**替换**原有标签，`-` 清空 |
| `read_date` | 读完日期，如 `2019`、`2019-05`、`2019-05-03`；目前只存本地 |

中途被限流或断网时，重新执行同一份清单即可，已完成的行会跳过。导出后在别处改过的记录会报冲突，不会被覆盖。

### 标记日期

改变状态后，豆瓣会把标记日期改成当天，不能指定；原来的状态和日期保留在豆瓣 App 的标记历史里。首次执行会停下，请你选择：

- `accept`：接受新日期。原日期也可以用 `dou history` 查看。
- `comment`：另外把原日期附在短评末尾，例如“（想读于 2015-06-07）”。

加 `--on-date-change accept` 只对本次生效；`dou config set on_date_change accept` 长期生效。

### 短评

标记历史里每个状态各有自己的短评。改状态时没填 `new_comment`，新状态的短评就为空，旧短评留在原来的状态下。想把旧短评带过去，加 `--keep-comment`，或把 `comment_on_status_change` 设为 `keep`。

## 其他命令

```bash
dou list --untagged --marked-before 2016-01-01   # 查本地记录
dou tags                                         # 标签库和使用次数
dou set 2567698 --status 读过 --rating 5 --comment "短评"
dou delete 2567698
dou history                                      # 写入历史和批次号
dou undo <批次号>
dou export -o backup.json                        # 备份，也支持 .csv
dou inspect 2567698                              # 查看豆瓣返回的原始记录
```

`set`、`delete`、`undo` 和 `plan run` 默认只预览，加 `--apply` 才写入。撤销不保证恢复豆瓣上的标记日期。

## 配置

`dou config list` 查看，`dou config set <名称> <值>` 修改。

| 名称 | 默认 | 说明 |
|---|---|---|
| `write_single` | `preview` | `dou set`：`deny` 禁止，`preview` 默认预览，`apply` 直接写入 |
| `write_batch` | `preview` | `dou plan run` 和 `dou undo` |
| `write_delete` | `preview` | `dou delete` |
| `broadcast` | `false` | 修改时是否发广播；单次可用 `--broadcast`、`--no-broadcast` |
| `on_date_change` | `ask` | 见“标记日期” |
| `comment_on_status_change` | `separate` | 见“短评” |
| `request_interval_ms` | `1000` | 两次请求的最短间隔 |

`deny` 防的是 agent 误操作；能运行 `dou config set` 的程序也能改掉它。

## 数据位置

Linux 上配置和登录信息在 `~/.config/dou/`，数据库在 `~/.local/share/dou/`；其他系统使用各自的标准目录。设置 `DOU_HOME` 可以集中到一个目录。登录信息以明文保存，文件权限为仅本人可读。

## 退出码

0 成功；1 一般错误；2 参数或清单有误；3 需要登录；4 被限流或要求验证；5 批次没有全部完成；6 需要用户决定，或被配置禁止。

## 开发

```bash
cargo test
cargo clippy --all-targets
cargo fmt --check
```

`tests/cli.rs` 用本机的模拟豆瓣运行真正的程序，不访问外网。术语见 [GLOSSARY.md](GLOSSARY.md)，设计见 [docs/superpowers/specs](docs/superpowers/specs)。

写入参数以豆瓣移动网页的标记脚本 `talion/js/card/interest.js` 为准：标签用逗号连接，广播由 `sync_douban` 控制。接口出问题时先对照它。

## 许可

MIT。部分代码移植自 MrCroxx/douban-cli，见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
