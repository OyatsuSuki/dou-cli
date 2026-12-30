# 关注、赞和回复

0.10.0。命令是 `follow`、`like`、`reply`，对象和其他命令一样用链接写。

## 行为

- **关注和赞**是两种状态，先读现状，已经符合的不动；写完再读回来，一致才算成功。一次最多 20 个，读不到的一个不影响其余的，被要求验证或断网时停下。
- **小组**：不需要审核的直接加入；需要审核的提交申请，理由由 `--reason` 给出；要答题、只能邀请或要验证手机的请用户去网页。管理员不能用 dou 退出，免得误操作。
- **回复**一次一条，不同步到广播。同一处发过同样的内容就拒绝，除非那条已经删掉：agent 重试时最容易重复发。断网或回应读不懂时结果是 `unverified`，不重发。
- **豆邮**只回复已有的对话，受 `doumail` 限制。历史里只记发给了谁，不记内容。
- **权限**：关注和赞用 `write_single`、`write_batch`；以用户名义说话的用 `write_publish`；撤销回复是删除，用 `write_delete`。
- **历史**：`actions` 表，与记录的 `writes` 分开存，`history` 和 `undo` 合在一起处理。
- **转发**会在用户主页产生新广播，留到“发表”一起做。

## 接口

取自豆瓣网页的脚本，移动接口在 `m.douban.com/rexxar/api/v2/` 下。`{部分}` 是 `group/topic`、`note`、`review` 或 `status`，新版“动态”也用 `group/topic`。写入都带 `ck`；**读取也要带 `ck`**，否则豆瓣当作没有登录，关注过、赞过的都显示为没有。

| 动作 | 请求 | 参数 | 怎样读回 |
|---|---|---|---|
| 关注人 | `POST www/j/contact/addcontact`、`removecontact` | `people` 数字 ID | `user/{id}` 的 `followed` |
| 加入小组 | `POST group/{id}/join` | `type` 为 `join`、`request_join`（加 `reason`）或 `quit` | `group/{id}` 的 `member_role`：1000 陌生人，1001 成员，1002 管理员，1004 被禁止，1005 已申请 |
| 能否加入 | `GET group/{id}/allow_join` | | `approve_join_apply` 为 `quiz` 要答题，`unlimited` 不用写理由；`join_type` 为 `A` 直接加入，`R` 要审核 |
| 关注豆列 | `GET www/doulist/{id}/?collect=yes`，取消为 `POST www/j/doulist/decollect` | `dl_id` | `doulist/{id}` 的 `is_follow` |
| 赞文章 | `POST {部分}/{id}/react` | `reaction_type` 1 或 0 | 文章的 `reaction_type` |
| 赞回复 | `POST {部分}/comment/{cid}/react`，帖子为 `group/topic/{id}/comment/{cid}/react` | 同上 | `GET {部分}/comment/{cid}` |
| 短评“有用” | `POST {book、movie…}/j/comment/{id}/vote` | `id` | 热门短评列表的 `is_voted`；不在前 50 条里的读不回来，以回应为准 |
| 回复 | `POST {部分}/{id}/create_comment` | `text`，回复某条时加 `ref_cid` | `GET {部分}/comment/{cid}` |
| 能否回复 | `GET {部分}/{id}/allow_comment` | | |
| 删除回复 | `POST {部分}/{id}/delete_comment` | `comment_id`、`cid` | 同上，404 为已删除 |
| 豆邮 | `POST www/j/doumail/send` | `to`、`m_text`、`m_reply` | 对话页面 |

2026-12-30 在真实账号上做过再撤销的：关注人、关注豆列、赞帖子、回复日记和删除回复。加入小组、赞回复、短评“有用”和豆邮只核对过读取和预览，没有真正写入。
