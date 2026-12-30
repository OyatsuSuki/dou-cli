<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.png">
    <img src="docs/assets/banner-light.png" width="860" alt="dou：把早就读完的书，从“想读”归到“读过”">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/OyatsuSuki/dou-cli/actions/workflows/ci.yml"><img src="https://github.com/OyatsuSuki/dou-cli/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/OyatsuSuki/dou-cli/releases/latest"><img src="https://img.shields.io/github/v/release/OyatsuSuki/dou-cli?label=release&color=2f7a50" alt="最新版本"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-3d76b0" alt="支持 Linux、macOS 和 Windows">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6b756f" alt="MIT 许可"></a>
</p>

豆瓣的“想读”里常常积着几百本书，其中不少早就读完了，只是没有回去改。在网页上要一本一本点开。dou 把它们导出成一张表，你在表里选好哪些读过、哪些在读，顺手填上评分和短评，再一次写回豆瓣。

它也能查询、备份和修改单本记录。命令默认输出 JSON，方便 AI agent 调用；加 `--table` 则显示成表格。目前只处理图书。这不是豆瓣官方的工具。

## 安装

从 [Releases](https://github.com/OyatsuSuki/dou-cli/releases/latest) 下载对应系统的程序，放进 `PATH` 里的任一目录即可，不需要其他依赖。

**Linux 和 macOS**

```bash
mkdir -p ~/.local/bin
system=$(uname -s | sed 's/Darwin/macos/; s/Linux/linux/')
arch=$(uname -m | sed 's/arm64/aarch64/')
curl -fL "https://github.com/OyatsuSuki/dou-cli/releases/latest/download/dou-$system-$arch" -o ~/.local/bin/dou
chmod +x ~/.local/bin/dou
```

**Windows**（PowerShell）

```powershell
$dir = "$env:LOCALAPPDATA\Programs\dou"
mkdir -Force $dir | Out-Null
curl.exe -fL https://github.com/OyatsuSuki/dou-cli/releases/latest/download/dou-windows-x86_64.exe -o "$dir\dou.exe"
[Environment]::SetEnvironmentVariable("Path", [Environment]::GetEnvironmentVariable("Path", "User") + ";$dir", "User")
```

装好后重新打开终端，运行 `dou --version` 确认。也可以用 Rust 1.89 或更新版本自行编译：`cargo install --git https://github.com/OyatsuSuki/dou-cli`。

## 整理“想读”

**1. 登录并同步。** 终端里会显示二维码，用豆瓣 App 扫码。

```bash
dou login
dou sync
```

**2. 导出清单。** 命令会输出文件的位置，默认统一存放在一个目录里。

```bash
dou plan export --status 想读
```

**3. 填表。** 用 Excel、WPS、LibreOffice 或 OnlyOffice 打开，在黄色表头的列里填写，留空表示不改。选好状态后整行会变色：绿色是读过，蓝色是在读。

<p align="center"><img src="docs/assets/plan.png" width="860" alt="清单示意：在“新状态”列用下拉框选择，读过的行变绿，在读的行变蓝"></p>

习惯直接涂色也可以：给“新状态”格子涂绿色等于选“读过”，涂蓝色等于选“在读”。格子里有文字时以文字为准。颜色只有 `.xlsx` 能保存，存成 CSV 会丢失。

**4. 预览，再写入。** 只写文件名也可以，dou 会到清单目录里找。

```bash
dou plan run wish-20261230-140000.xlsx --table     # 只预览
dou plan run wish-20261230-140000.xlsx --apply     # 写入豆瓣
```

<p align="center"><img src="docs/assets/preview.png" width="560" alt="预览结果：逐本列出状态、评分、短评和标签的变化"></p>

偶尔断网时会自动重试，并先确认上一次有没有写进去。长时间断网或被豆瓣限流时，会停下来，过一会儿重新执行同一份清单，已完成的会跳过。导出之后又在别处改过的书会报告冲突，不会被覆盖。写错了可以用 `dou undo <批次号>` 撤销。

### 可以填写的列

| Excel 表头 | CSV 列名 | 填写内容 |
|---|---|---|
| 新状态 | `new_status` | `想读`、`在读`、`读过` |
| 新评分 | `new_rating` | 1 到 5，`-` 清空 |
| 新短评 | `new_comment` | 最多 350 字，`-` 清空 |
| 新标签 | `new_tags` | 用空格或逗号分隔，会替换原有标签，`-` 清空 |
| 读过日期 | `read_date` | `2019`、`2019-05` 或 `2019-05-03`，只保存在本机 |
| 发广播 | `broadcast` | 勾选框，`☑` 发、`☐` 不发，默认不勾；CSV 里留空则按命令参数和配置处理 |

想要 CSV 时用 `-o 文件名.csv` 导出。

## 用标签归类

豆瓣没有现成的学科分类，但每本书都有其他用户常用的标签、简介和丛书信息。dou 用这些线索给出候选，由你决定用哪些标签，再批量写回去。

```bash
dou tag collect                  # 收集线索，只读；约每本 2 秒，中断后可继续
dou tag propose                  # 导出标签表，勾选要用的标签
dou tag approve <标签表>.xlsx    # 读回你批准的标签
dou tag assign                   # 生成填好标签的清单，供你审核
dou plan run <清单>.xlsx --apply # 写入豆瓣
```

你在豆瓣上已有的标签会直接复用。新标签默认至少适用 5 本书才会列入候选，并且要经你批准；其他命令写入时如果会新建标签，也会先停下。标签表里可以改名，把两行改成同一个名字就是合并；也可以把“批准”格子涂成绿色代替勾选。

同一个人的不同写法（如“谢林”“F. W. J. Schelling”）记为别名后，会归到同一个标签。原有标签只补充，不删除。实测只改内容、不改状态时，标记日期不变。

主题是否合适需要理解内容，建议交给 AI agent 判断：它会整理候选、逐本选择，把握不大的在清单里标为“待核对”。不用 agent 时，dou 只按书名、作者、丛书和常用标签匹配。

## 写入之前值得知道的事

**标记日期会变成当天。** 豆瓣不允许指定日期，但原来的状态和日期会保留在豆瓣 App 的标记历史里。第一次执行时 dou 会停下来让你选择：`accept` 接受新日期；`comment` 另外把原日期附在短评末尾，例如“（想读于 2015-06-07）”。用 `--on-date-change accept` 只对本次生效，用 `dou config set on_date_change accept` 长期生效。

**旧短评不会带到新状态。** 标记历史里每个状态各有自己的短评，所以改状态时如果没填新短评，新状态的短评就是空的。想沿用旧短评，加 `--keep-comment`。

**默认不发广播。** 想让某几本发到个人动态，在清单的“发广播”列勾上 ☑。清单里没有这一列或留空的书，以及用 `dou set` 修改时，可以加 `--broadcast`。

## 查询和统计

```bash
dou list --author 谢林 --rating - --table           # 谢林的书里还没评分的
dou stats --table                                  # 概览：状态、年份、评分、作者、出版社、标签
dou stats --status 读过 --by month --by author     # 只看某几项
```

`list`、`stats` 和导出清单用同一套筛选条件：`--status`、`--tag`、`--untagged`、`--query`、`--author`、`--press`、`--rating`（`-` 为没有评分）、`--min-rating`、`--commented`、`--uncommented`、`--marked-before`、`--marked-after`。`list` 还可以用 `--sort` 按标记日期、评分、书名或出版时间排序。

年份和月份优先用你填的“读过日期”，没填的用标记日期。批量改过状态的书，标记日期是改的那天，统计时会提示有多少本是这种情况。同一位作者的“[德]谢林”“[德] 谢林”会合并计数；标签表里有这个人时，外文写法也会合并。

## 其他命令

```bash
dou list --untagged --marked-before 2016-01-01     # 筛选本地记录
dou tags                                           # 标签和使用次数
dou set 2567698 --status 读过 --rating 5 --comment "短评"
dou delete 2567698
dou history                                        # 写入历史和批次号
dou undo <批次号>
dou export -o backup.json                          # 备份，也支持 .csv
```

会修改豆瓣的命令都默认只预览，加 `--apply` 才写入。

## 交给 AI agent

把 [`skills/dou`](skills/dou) 复制到 agent 的 skills 目录，例如 `~/.claude/skills/dou`，然后直接说“把我想读里 2015 年以前的书列出来，我告诉你哪些读过”。哪些书读过只有你知道，agent 负责填表、预览，等你同意后再写入。

不希望 agent 执行某类写入时，可以把对应的配置设为 `deny`，例如 `dou config set write_delete deny`。这只能防止误操作，因为能运行 `dou config set` 的程序也能把它改回来。

<details>
<summary>退出码</summary>

| 退出码 | 含义 |
|---|---|
| 0 | 成功 |
| 1 | 一般错误 |
| 2 | 参数或清单有误 |
| 3 | 需要登录 |
| 4 | 被限流或要求验证 |
| 5 | 批次没有全部完成 |
| 6 | 需要用户决定，或被配置禁止 |

</details>

## 自动更新

从 Releases 下载的程序每天在后台检查一次新版本，自动下载并替换自己，下次运行时会告诉你。更新不会拖慢正在执行的命令；下载的文件要通过 SHA-256 校验，并且能在本机运行，才会换上。

```bash
dou update                             # 立即更新
dou update --check                     # 只看有没有新版本
dou config set auto_update notify      # 只提示，不自动安装
dou config set auto_update off         # 不检查
```

自己编译的程序不会自动更新。

## 配置

`dou config list` 查看全部配置，`dou config set <名称> <值>` 修改。

| 名称 | 默认值 | 说明 |
|---|---|---|
| `write_single` | `preview` | `dou set`：`deny` 禁止写入，`preview` 默认只预览，`apply` 直接写入 |
| `write_batch` | `preview` | `dou plan run` 和 `dou undo`，取值同上 |
| `write_delete` | `preview` | `dou delete`，取值同上 |
| `broadcast` | `false` | 修改时是否发广播 |
| `on_date_change` | `ask` | 标记日期会改变时：`ask` 停下询问，`accept` 接受，`comment` 附在短评末尾 |
| `comment_on_status_change` | `separate` | 改状态时旧短评：`separate` 留在旧状态，`keep` 沿用 |
| `new_tags` | `ask` | 写入会新建标签时：`ask` 停下等你同意，`allow` 直接新建 |
| `plan_dir` | 数据目录下的 `plans` | 清单默认存放的目录 |
| `auto_update` | `on` | `on` 自动更新，`notify` 只提示，`off` 不检查 |
| `request_interval_ms` | `1000` | 两次请求的最短间隔，单位毫秒 |

## 数据和隐私

记录保存在本机的 SQLite 数据库里。dou 只与豆瓣通信，另外会访问 GitHub 检查更新，不向其他地方发送数据。它不读取浏览器里的 Cookie；无法扫码时可以用 `dou login --cookie` 自己粘贴。

Linux 上，配置和登录信息在 `~/.config/dou/`，数据库和清单在 `~/.local/share/dou/`，其他系统使用各自的标准目录。设置环境变量 `DOU_HOME` 可以把它们集中到一处。登录信息以明文保存，在 Linux 和 macOS 上只有你自己的账号可以读取。`dou logout` 会删除它。

## 参与开发

```bash
cargo test
cargo clippy --all-targets
cargo fmt --check
```

`tests/cli.rs` 用本机的模拟豆瓣运行真正的程序，不访问外网。术语见 [GLOSSARY.md](GLOSSARY.md)，设计见 [docs/superpowers/specs](docs/superpowers/specs)。写入参数以豆瓣移动网页的标记脚本 `talion/js/card/interest.js` 为准，接口出问题时先对照它。

发布新版本时，修改 `Cargo.toml` 里的 `version`，运行一次 `cargo build` 更新 `Cargo.lock`，然后推送到 `main`。三个系统的测试都通过后，GitHub Actions 会编译并发布，使用者随后自动收到更新。没有改版本号的推送不会发布。

## 许可

[MIT](LICENSE)。部分代码移植自 [MrCroxx/douban-cli](https://github.com/MrCroxx/douban-cli)，见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
