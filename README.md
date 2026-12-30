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

它也能查找作品并新增标记，查询、统计、备份和修改已有的记录，还能在小组帖子、日记、长篇评论和广播里[查找文章](#查找文章)，查看和修改[豆列](#豆列)，看[动态、提醒和别人的记录](#动态提醒和其他人)，[关注、赞、回复](#关注赞和回复)，[发表日记、帖子和书评影评](#发表)，[修改和删除自己的内容](#修改和删除自己的内容)。命令只有列出、查看、查找、修改等几个通用的动作，用 `--of` 说明是谁的、哪个的。图书、电影、剧集、音乐和游戏用的是同一套命令。命令默认输出 JSON，方便 AI agent 调用；加 `--table` 则显示成表格。这不是豆瓣官方的工具。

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
dou export --status 想读
```

**3. 填表。** 用 Excel、WPS、LibreOffice 或 OnlyOffice 打开，在黄色表头的列里填写，留空表示不改。选好状态后整行会变色：绿色是读过，蓝色是在读。影视、音乐和游戏的清单也一样，只是说法换成“看过”“听过”“玩过”。

<p align="center"><img src="docs/assets/plan.png" width="860" alt="清单示意：在“新状态”列用下拉框选择，读过的行变绿，在读的行变蓝"></p>

习惯直接涂色也可以：给“新状态”格子涂绿色等于选“读过”，涂蓝色等于选“在读”。格子里有文字时以文字为准。颜色只有 `.xlsx` 能保存，存成 CSV 会丢失。

**4. 预览，再写入。** 只写文件名也可以，dou 会到清单目录里找。

```bash
dou import wish-20261230-140000.xlsx --table     # 只预览
dou import wish-20261230-140000.xlsx --apply     # 写入豆瓣
```

<p align="center"><img src="docs/assets/preview.png" width="560" alt="预览结果：逐本列出状态、评分、短评和标签的变化"></p>

偶尔断网时会自动重试，并先确认上一次有没有写进去。长时间断网或被豆瓣限流时，会停下来，过一会儿重新执行同一份清单，已完成的会跳过。导出之后又在别处改过的书会报告冲突，不会被覆盖。写错了可以用 `dou undo <批次号>` 撤销。

### 可以填写的列

| Excel 表头 | CSV 列名 | 填写内容 |
|---|---|---|
| 新状态 | `new_status` | `想读`、`在读`、`读过`；影视用“看”，音乐用“听”，游戏用“玩”；`wish`、`doing`、`done` 通用 |
| 新评分 | `new_rating` | 1 到 5，`-` 清空 |
| 新短评 | `new_comment` | 最多 350 字，`-` 清空 |
| 新标签 | `new_tags` | 用空格或逗号分隔，会替换原有标签，`-` 清空 |
| 读过日期（看过日期等） | `done_date` | `2019`、`2019-05` 或 `2019-05-03`，只保存在本机 |
| 发广播 | `broadcast` | 勾选框，`☑` 发、`☐` 不发，默认不勾；CSV 里留空则按命令参数和配置处理 |

想要 CSV 时用 `-o 文件名.csv` 导出。清单里有图书以外的作品时，会多出“类型”列。

## 查找并新增标记

```bash
dou search 存在与时间 陈嘉映 --table             # 书名、作者、译者都可以搜
dou set 25939476 --status 读过 --rating 5        # 用搜到的 ID 标记
dou set 9787020042494 --status 想读              # 也可以直接用 ISBN 或豆瓣链接

dou search 盗梦空间 --kind 影视 --table          # 不写 --kind 时找图书
dou set 3541415 --status 看过 --rating 5
```

`dou set` 既能修改已有的记录，也能新增。写多个 ID 就一次标记多个。搜索结果会标出你已经标记过的；要加的作品如果标记过别的版本，预览时会提醒，但不阻止。状态的说法要与类型相符，给图书写“看过”会报错，免得写错 ID；豆瓣上的电影没有“在看”，剧集有。

同一本书往往有许多版本，dou 不替你选。ISBN 也可能对应几本，例如一套书的全本和各分册，这时会列出来让你改用 ID。

**一次加很多。** 把标题、ISBN 或链接写进文本文件，每行一个，标题后面可以加作者。影视还可以用 IMDb 编号：

```bash
dou search --from 书单.txt --status 读过         # 逐个查找，存成修改清单
dou import search-20261230-150000.xlsx --apply   # 核对之后写入
```

`--status 看过` 会去找影视，`听过` 找音乐，`玩过` 找游戏；也可以用 `--kind` 指明。

能确定是哪一个的，已经填好 `--status` 给的状态；有几个版本的，在要的那一行选“新状态”，其余留空。“说明”列写着哪些需要核对。

## 查找文章

豆瓣自己的搜索常常给出一堆不相干的内容，想找的那篇反而排在后面，或者只有到小组里面才搜得到。dou 把几个搜索入口的结果合在一起，逐篇核对你写的词是不是真的出现，对得上的排在前面。

```bash
dou search 精神现象学 译本 --kind 社区 --table        # 帖子、日记、评论和广播一起找
dou search '"存在与时间" 翻译' --kind 日记,评论       # 只找其中几类；引号里的内容要原样出现
dou search 康德 --of 小组链接或名字                    # 只在一个小组里找
dou search 康德 --of 对方主页的链接                    # 只找一个人写的日记、评论和广播
dou search 康德 --of 主页链接 --of 小组链接            # 这个人在这个小组里发的帖子
dou search 结局 --of 1292052                           # 只找一部作品的长篇评论
dou search 康德 --of 豆列链接或名字                    # 只在一个豆列里找
dou search 康德 --in 豆列                              # 在你创建和关注的全部豆列里找
```

空格隔开的每个词都要出现。结果会写明词出现在标题还是正文里；豆瓣给出了、但标题和摘要里没有这些词的，标为“未核对”，排在最后。加 `--full` 会打开这些文章读正文，不相符的去掉，相符的显示命中的那一段。默认最多读 30 篇，可以写成 `--full=100`；读过的存在本机，下次不用再读。

`--sort time` 按时间排，`--sort likes` 按赞数排。默认列出 20 篇，用 `--limit` 改；`-o 结果.xlsx` 把全部结果存成表格。

**找自己留下的。** `--of 我` 找你写的日记、评论、广播和在小组里发过的帖子；`--in 回复过`、`--in 喜欢过` 找你回复过、喜欢过的小组帖子，可以和 `--in 豆列` 一起写。

**不找词，全部列出。** 用 `dou list`，后面写要列哪一种，`--of` 写谁的、哪个的，不写就是你自己：

```bash
dou list 回复过 --table                                # 喜欢过、帖子（发过的）同理
dou list 日记 --of 对方主页的链接 --table              # 评论、广播、笔记、社区（前几类一起）同理
dou list 评论 --of 1292052 --table                     # 一部作品的长篇评论
dou export 日记 --of 我 -o 我的日记                    # 每篇存成一个 Markdown 文件；-o 写 .xlsx 则存成表格
```

**读全文。** 把结果里的链接原样交给 `dou show`，可以一次写几个。链接里有问号，要加引号：

```bash
dou show '<链接>' --table                              # 在终端里读
dou show '<链接>' '<链接>' --replies -o 文章           # 连同回复，每篇存成一个 Markdown 文件
```

有几点限制来自豆瓣：

- 全站查找会依次搜索你加入的每个小组，加入得多就要等半分钟以上。没有加入的小组只能靠全站搜索，可能漏掉；知道在哪个小组时，用 `--of` 指定最准，没加入的公开小组也可以。
- 评论和广播没有专门的搜索入口，全站查找时找到的较少。知道作者或作品时，用 `--of` 指定。
- 豆瓣不提供某个人发过的帖子，找某人的帖子要同时写上小组。广播只能看到最近约 200 条，作品的评论只看最热门的约 200 篇。
- 较新的帖子要用搜索结果里带 `_spm_id` 的完整链接才能打开。

这些命令只读取，不会在豆瓣上发布或修改任何内容。

## 豆列

```bash
dou list 豆列 --table                                  # 你创建和关注的豆列；加 --of 主页链接 看别人的
dou list --of 豆列链接或名字 --table                   # 一个豆列里的东西，作品会注明你标记过没有
dou export --of 豆列链接或名字                         # 把里面的作品做成修改清单，填好后用 dou import 写入
dou export --of 豆列链接 --kind 社区 -o 文章           # 把里面的文章每篇存成一个 Markdown 文件
```

修改自己的豆列也是默认只预览，加 `--apply` 才写入：

```bash
dou new 豆列 今年要读的 --private                      # 新建，--private 是仅自己可见
dou add 1084336 '<文章链接>' --to 今年要读的 --comment 朋友推荐
dou remove 1084336 --from 今年要读的
```

添加时不发广播。已经在豆列里的不会重复添加，写了 `--comment` 则更新附言。`dou undo` 不能恢复移除的条目：可以再加回来，但原来的附言和位置不会恢复，所以预览会列出附言。改名和删除见[修改和删除自己的内容](#修改和删除自己的内容)，调整顺序请在豆瓣网页上做。

关注的豆列以豆瓣列出的为准，可能比页面上写的数目少。在全部豆列里查找时，要逐个打开，二三十个约需一分钟。

## 动态、提醒和其他人

```bash
dou list 动态 --table                                  # 关注的人最近发的、标记的和转发的
dou list 小组动态 --new --table                        # 加入的小组里，上次看过之后新发的或有新回复的帖子
dou list 提醒 --table                                  # 谁赞了、回复了你
dou list 关注 --table                                  # 粉丝、小组同理；加 --of 主页链接 看别人的
dou list --of 对方主页的链接 --kind 图书 --table       # 别人标记过的书，并注明你标记过没有
dou stats --of 对方主页的链接 --kind 影视 --table      # 统计别人的记录
dou show 对方主页的链接 --table                        # 人、小组或豆列的介绍

dou list 短评 --of 1292052 --table                     # 一部作品的热门短评；相似 是豆瓣认为相近的作品
dou list 榜单 --table                                  # 豆瓣现有的榜单
dou list --of 电影Top250 --table                       # 榜单里的作品，注明你标记过没有
dou export --of 电影Top250                             # 做成修改清单，挑几部标成想看
dou list 推荐 --kind 电影 --table                      # 豆瓣按你的记录推荐的
```

动态、小组动态、小组里的帖子和提醒会标出哪些是新的，加 `--new` 只列新的。dou 只在本机记下每处上次看到什么时间，不保存内容。动态里的广告不会列出。

这些内容可能有很多页，默认只列 20 条，后面还有时会说明，用 `--limit` 多列一些，或用 `--offset` 往后翻。别人的记录不会存到你的本地库；按评分等排序和统计时要先读完对方的全部记录，用 `--kind`、`--status` 缩小范围会快很多。

**提醒**只要读过一次，豆瓣就会把它们都标为已读，和你自己打开提醒页一样。

**豆邮**默认不读。用 `dou config set doumail on` 打开之后，`dou list 豆邮` 列出和谁有对话，`dou list 豆邮 --of 对方主页的链接` 读一段对话，读过的对话会被标为已读。

有几点限制来自豆瓣：标签、动态、提醒、喜欢过和回复过的帖子只有本人能看；热门短评只能翻到前几百条；音乐和游戏没有推荐；小组动态不写作者和发表时间。

## 关注、赞和回复

```bash
dou follow 对方主页的链接                               # 预览；小组、豆列也写链接，可以一次写几个
dou follow 对方主页的链接 --apply                       # 加 --apply 才执行
dou follow 小组的链接 --reason '想和大家一起读书' --apply # 要审核的小组，附上申请理由
dou follow 对方主页的链接 --cancel --apply              # 取消关注，退出小组同理

dou like '文章的链接' --apply                          # 帖子、日记、评论、广播，加 --cancel 取消
dou list 回复 --of '文章的链接' --table                # 每条回复都有自己的链接，短评也是
dou like '回复的链接' --apply

dou reply '文章的链接' '写得真好' --apply              # 公开回复；写某条回复的链接，就是回复那一条
dou reply 对方主页的链接 '好的，谢谢' --apply           # 回复豆邮，要先打开豆邮
```

关注和赞做完会读回来核对，一次最多 20 个。回复一次只发一条，不会同步到广播；同一处已经发过同样的内容时不会再发。这些操作都记在 `dou history` 里，用 `dou undo` 撤销，撤销回复就是把它删掉。

对方可能立刻收到通知，撤销也收不回通知。豆邮发出后不能撤回，给短评投的“有用”不能取消。豆邮只能回复已有的对话。遇到验证码、入组答题，dou 会停下来，请你到网页上完成。

## 发表

```bash
dou new 日记 文章.md --title '标题'                     # 预览全文，加 --apply 才发表
dou new 日记 文章.md --title '标题' --draft --apply     # 只存成豆瓣草稿，到网页上接着写
dou new 日记 文章.md --title '标题' --private --apply   # 仅自己可见
dou new 广播 '今天读完了' --apply
dou new 帖子 文章.md --title '标题' --to 小组的链接 --apply
dou new 评论 文章.md --title '标题' --of 1008145 --rating 5 --apply   # 书评、影评等，至少 140 字
dou new 转发 '文章的链接' '值得一读' --apply
```

正文用 Markdown 写，小标题、加粗、列表、引用、链接、代码、图片等都会转成豆瓣的格式，单独的换行也会保留。不写 `--title` 时，用正文开头的 `# 标题`。文件名写 `-` 就从标准输入读。

图片可以是本机的文件（路径从 Markdown 文件所在的目录算起），也可以是网址，图片的说明会作为图注。预览只列出图片，加 `--apply` 后才上传；有一张失败就不发表。

豆瓣没有表格、脚注和公式，dou 会换一种写法，并在预览时提醒：表格逐行列出，脚注放到文末，简单的公式写成 `x²`、`α ≤ β` 这样的符号，复杂的公式保留 LaTeX 原文。

日记默认不同步到动态，加 `--broadcast` 才同步。评论没写 `--rating` 时沿用你已有的评分；评论和转发豆瓣没有草稿，也不能设为仅自己可见。

一次只发一篇，发出后会读回来核对。同样的内容不会发第二遍。发错了用 `dou undo` 删掉，删掉就不能恢复，但原文还在 `dou history --batch <批次>` 里。遇到验证码时不会发出，可以改存草稿，再到网页上发表。

## 修改和删除自己的内容

```bash
dou set '文章的链接' --title '新标题' --file 文章.md     # 预览，加 --apply 才修改
dou set '日记或广播的链接' --private --apply            # 改成仅自己可见，--public 是公开
dou set '豆列的链接' --title '新名字' --about '介绍' --public
dou delete '文章、回复或豆列的链接' …                  # 预览要删除的内容，加 --apply 才删除
```

修改时只动写出来的项，`--file` 会换掉整篇正文。用 `dou show 文章的链接 -o 目录` 存下的文件可以改好后直接写回，格式和原有的图片都不变，新加的图片会上传。旧版日记不能加新图片。原文有视频或图片排成画廊时不修改，有作品卡片时不能换正文，以免丢掉它们；旧版日记的可见范围是例外，总能改。帖子和长评没有可见范围。旧式的广播、读书笔记和回复，豆瓣不能修改。改错了可以用 `dou undo` 写回原来的内容。

删除只认链接，一次最多 20 个，而且只能删自己的。删掉的东西豆瓣不能恢复，文章下别人的回复也会一起消失。dou 会先在本机留底：文章和回复的文字在 `dou history --batch <批次>` 里，豆列的条目和附言存成清单目录里的一个 JSON 文件。图片和别人的回复不留。

## 用标签归类

豆瓣没有现成的学科分类，但每本书都有其他用户常用的标签、简介和丛书信息。dou 用这些线索给出候选，由你决定用哪些标签，再批量写回去。

```bash
dou sync --details               # 收集线索，只读；约每条 2 秒，中断后可继续
dou tag export                   # 导出标签表，勾选要用的标签
dou tag import <标签表>.xlsx     # 读回你批准的标签
dou tag assign                   # 生成填好标签的清单，供你审核
dou import <清单>.xlsx --apply   # 写入豆瓣
```

你在豆瓣上已有的标签会直接复用。新标签默认至少适用 5 条记录才会列入候选，并且要经你批准；其他命令写入时如果会新建标签，也会先停下。标签表里可以改名，把两行改成同一个名字就是合并；也可以把“批准”格子涂成绿色代替勾选。

同一个人的不同写法（如“谢林”“F. W. J. Schelling”）记为别名后，会归到同一个标签。原有标签只补充，不删除。实测只改内容、不改状态时，标记日期不变。

主题是否合适需要理解内容，建议交给 AI agent 判断：它会整理候选、逐本选择，把握不大的在清单里标为“待核对”。不用 agent 时，dou 只按标题、作者、导演、演员、题材、丛书和常用标签匹配。只想整理一类时，给 `sync --details`、`tag export` 和 `tag assign` 加 `--kind 图书`。语言标签只用于图书。

## 写入之前值得知道的事

**标记日期会变成当天。** 豆瓣不允许指定日期，但原来的状态和日期会保留在豆瓣 App 的标记历史里。第一次执行时 dou 会停下来让你选择：`accept` 接受新日期；`comment` 另外把原日期附在短评末尾，例如“（想读于 2015-06-07）”。用 `--on-date-change accept` 只对本次生效，用 `dou config set on_date_change accept` 长期生效。

**旧短评不会带到新状态。** 标记历史里每个状态各有自己的短评，所以改状态时如果没填新短评，新状态的短评就是空的。想沿用旧短评，加 `--keep-comment`。

**默认不发广播。** 想让某几条发到个人动态，在清单的“发广播”列勾上 ☑。清单里没有这一列或留空的，以及用 `dou set` 修改时，可以加 `--broadcast`。

## 查询和统计

```bash
dou list --creator 谢林 --rating - --table          # 谢林的书里还没评分的
dou list --kind 剧集 --status 在看 --table          # 正在追的剧
dou stats --table                                  # 概览：类型、状态、年份、评分、创作者、题材等
dou stats --status 看过 --by year --by creator     # 只看影视的某几项
```

`list`、`stats` 和 `export` 用同一套筛选条件：`--kind`、`--status`、`--tag`、`--untagged`、`--query`、`--creator`、`--publisher`、`--rating`（`-` 为没有评分）、`--min-rating`、`--commented`、`--uncommented`、`--marked-before`、`--marked-after`。`--kind` 和 `--status` 可以用逗号写几个，例如 `--status 在看,看过`。`list` 还可以用 `--sort` 按标记日期、评分、标题或出版时间排序。

`--kind` 可以写 `book`、`movie`、`tv`、`music`、`game`，或“图书”“电影”“剧集”“影视”“音乐”“游戏”，用逗号分隔几种，不写就是全部。`--creator` 是作者、导演、音乐人或开发商，`--publisher` 是出版社、唱片公司或发行商。

年份和月份优先用你填的读过、看过日期，没填的用标记日期。批量改过状态的，标记日期是改的那天，统计时会提示有多少条是这种情况。同一位作者的“[德]谢林”“[德] 谢林”会合并计数；标签表里有这个人时，外文写法也会合并。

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

## 数据和隐私

你的记录和读过全文的文章保存在本机的 SQLite 数据库里，动态、提醒、豆邮和别人的记录不保存。你用 dou 发表、修改和删除的内容，包括回复和草稿，会留在写入历史里，豆邮只记发给了谁。dou 只与豆瓣通信，另外会访问 GitHub 检查更新，不向其他地方发送数据。它不读取浏览器里的 Cookie；无法扫码时可以用 `dou login --cookie` 自己粘贴。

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
