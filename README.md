<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.png">
    <img src="docs/assets/banner-light.png" width="860" alt="dou：在终端里用豆瓣。标记、查找、阅读和发表，让 AI 替你做也可以">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/OyatsuSuki/dou-cli/actions/workflows/ci.yml"><img src="https://github.com/OyatsuSuki/dou-cli/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/OyatsuSuki/dou-cli/releases/latest"><img src="https://img.shields.io/github/v/release/OyatsuSuki/dou-cli?label=release&color=2f7a50" alt="最新版本"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS%20%7C%20Windows-3d76b0" alt="支持 Linux、macOS 和 Windows">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6b756f" alt="MIT 许可"></a>
</p>

dou 是一个豆瓣命令行工具。图书、电影、剧集、音乐和游戏用同一套命令标记、查询和统计，小组、日记、评论和广播也能查找、阅读和发表。

命令默认输出 JSON，方便 AI agent 调用；加 `--table` 就显示成表格。凡是会改动豆瓣的命令，默认都只给你看预览，加 `--apply` 才真正执行。这不是豆瓣官方的工具。

## 能做什么

### 一次整理几百条记录

“想读”里常常积着早就读完的书，在网页上要一本一本点开改。dou 把它们导出成一张表，你选好哪些读过、哪些在读，顺手填上评分、短评和标签，再一起写回豆瓣。

<p align="center"><img src="docs/assets/plan.png" width="860" alt="修改清单：在“新状态”列用下拉框选择，读过的行变绿，在读的行变蓝"></p>

### 用 Markdown 写豆瓣文章

日记、帖子和书评影评都可以写成 Markdown 再发表，图片会自动上传。豆瓣没有的表格、脚注和公式，会换成读得通的写法。

<p align="center"><img src="docs/assets/publish.png" width="860" alt="左边是 Markdown 原文，右边是发表到豆瓣后的样子"></p>

### 找到想看的那篇

dou 把豆瓣几个搜索入口的结果合在一起，逐篇核对你写的词是否真的出现，对得上的排在前面。可以只在一个小组、一个人或一个豆列里找，也可以找你自己写过、回复过、喜欢过的。

### 其他

看动态、提醒和榜单，查别人的记录并和自己的对照，管理豆列，关注、赞和回复，按标签归类藏书，把记录和文章备份到本机。

## 安装

程序只有一个文件，不需要其他依赖。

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

装好后重新打开终端，运行 `dou --version` 确认。以后有新版本会自动更新，也可以[关掉](docs/guide/reference.md#自动更新)。

<details>
<summary>其他安装方式</summary>

从 [Releases](https://github.com/OyatsuSuki/dou-cli/releases/latest) 手动下载，放进 `PATH` 里的任一目录；或者用 Rust 1.89 以上的版本自行编译：

```bash
cargo install --git https://github.com/OyatsuSuki/dou-cli
```

</details>

## 上手

先登录，再把自己的记录同步到本机。终端里会显示二维码，用豆瓣 App 扫码。

```bash
dou login
dou sync
```

然后试试这些：

```bash
dou stats --table                                # 这些年读过、看过多少
dou list --kind 剧集 --status 在看 --table       # 正在追的剧
dou search 盗梦空间 --kind 影视 --table          # 查找作品，得到它的 ID
dou set 3541415 --status 看过 --rating 5         # 预览这次标记，加 --apply 写入
dou search 精神现象学 译本 --kind 社区 --table   # 在帖子、日记、评论和广播里找
```

命令由动作和对象组成，`--of` 说明是谁的、哪个的。学会一个，换个对象就能用在别处：

```bash
dou list 日记                      # 我的日记
dou list 日记 --of 对方主页的链接  # 别人的日记
dou list 评论 --of 1292052         # 一部电影的长评
```

整理“想读”的完整步骤见[记录](docs/guide/records.md#整理想读)。

## 交给 AI agent

把 [`skills/dou`](skills/dou) 复制到 agent 的 skills 目录，例如 `~/.claude/skills/dou`，然后直接说想做的事：

> 把我想读里 2015 年以前标记的书列出来，我告诉你哪些读过。

agent 负责查找、填表和预览，等你同意后再写入。不想让它做的事，可以在[配置](docs/guide/reference.md#配置)里禁止。

## 文档

- [记录](docs/guide/records.md)：整理“想读”、新增标记、查询统计、按标签归类
- [文章、豆列和其他人](docs/guide/community.md)：查找和阅读文章，豆列、动态、关注、赞和回复
- [发表和修改](docs/guide/publish.md)：日记、帖子、长评和广播，修改和删除
- [参考](docs/guide/reference.md)：全部命令、配置、退出码、自动更新、数据和隐私
- [参与开发](CONTRIBUTING.md)：测试、发布和代码说明

记录和登录信息只保存在你的电脑上。dou 只与豆瓣通信，另外会访问 GitHub 检查更新，不读取浏览器里的 Cookie。

## 许可

[MIT](LICENSE)。部分代码移植自 [MrCroxx/douban-cli](https://github.com/MrCroxx/douban-cli)，见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
