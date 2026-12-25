# HTTP 表单示例与响应处理

`island.http` 由宿主内置。在 Header 声明 `@min_host 0.4.2`。请求参数、响应和取消规则见 `island` 仓库的 `docs/plugin-api/http.md`。

## 在表单中测试连接

在 [AI 额度示例](../examples/index.md)中用以下函数替换 `mock_connect`，在 `f.form` 中指定 `test = test_http`。将示例 URL 换成服务方可信的 HTTPS 端点。

```lua
local function test_http(_, secret, done)
  local key = secret("key")
  if not key or key == "" then return false end
  local cancel = require("island.http").request_async({
    url = "https://api.example.invalid/v1/quota",
    headers = { Authorization = "Bearer " .. key },
    timeout_ms = 5000,
  }, function(reply, err)
    done(not err and reply ~= nil and reply.status >= 200 and reply.status < 300)
  end)
  return cancel or false
end
```

`test(values, secret, done)` 可直接返回布尔值，或返回取消函数，稍后调用 `done(ok)`。修改字段、返回或关闭时表单会取消测试。只在本次测试读取待保存的值或原凭据。不要展示或记录密钥、响应正文和错误原文。

手写会话时，重试前和 `close` 中取消旧请求；回执先核对请求身份与 `session:is_open()`。`close` 可能还在排队。

## JSON

随包带上 `island/json.dll` 后使用 `local json = require "island.json"`。两个函数都接受最多 1 MiB 的 UTF-8 字节串，失败返回 `nil, err`，错误不包含输入内容。

- `json.quote(text)` 把一段文本转为带双引号的 JSON 字符串，可直接填入固定请求模板。
- `json.decode(body)` 返回 Lua 值。对象和数组变成表，数组下标从 1 开始。`null` 对应 `nil`，数组中的空位不改变后续下标。有空位的数组按预期下标读取，避免依赖 `#` 和 `ipairs`。数字为双精度，超过精确整数范围的标识符应由服务端以字符串返回。

检查 HTTP 状态、响应类型和字段后再展示数据。勿记录密钥、请求或响应正文。

## 本机 AI 订阅

[AI 额度](../examples/quota.md) 随包携带 `island/quota.dll` 和 `island/json.dll`。用 `local quota = require "island.quota"` 加载。查询只在实际呈现或用户操作时启动。

- `quota.codex_token()` 只读 `CODEX_HOME` 或 `%USERPROFILE%\.codex` 的 `auth.json`，返回 ChatGPT 访问令牌、账户 ID 和可选的套餐、订阅到期时间，失败返回 `nil, err`。访问令牌和账户 ID 仅用于向 `https://chatgpt.com/backend-api/wham/usage` 发送禁用跳转的请求，不记录、不保存。核对返回的 `account_id` 后读取 `rate_limit`，仅在 `plan_type` 也匹配时显示 ID token 中的到期时间。插件不自行续期或写回登录凭据。
- `quota.start("codex")` 通过 `codex app-server` 的 `account/rateLimits/read` 查询，作为本机无可读登录或直接查询失败时的后备（限流时不重试）。返回 RPC 的 `result`，移除 `accountId`。若 ID token 与当前账户和套餐匹配，附上 `subscriptionExpiresAt`（`chatgpt_subscription_active_until`），仅用于展示。
- `quota.start("agy")` 运行 `agy usage --json` 查询 Antigravity。两种 `start` 都返回单次请求或 `nil, err`，只查找绝对 PATH 目录和已知的默认安装目录，不执行命令脚本。
- `quota.claude_token()` 只读 `CLAUDE_CONFIG_DIR` 或 `%USERPROFILE%\.claude` 下的 `.credentials.json`，返回当前 `claudeAiOauth.accessToken` 和可选的套餐名，失败返回 `nil, err`。令牌仅用于向 `https://api.anthropic.com/api/oauth/usage` 发起禁用跳转的请求，不记录、不保存。`expiresAt` 是令牌有效期。
- `quota.kiro_token()` 返回访问令牌、profile ARN（缺失时为空串）和来源 `IDE` 或 `CLI`，失败返回 `nil, err`。优先只读 `%USERPROFILE%\.aws\sso\cache\kiro-auth-token.json`；文件不存在时查 CLI 的 `data.sqlite3`（`KIRO_DATA_DIR`，默认依次查 `%APPDATA%\kiro-cli` 和 `%LOCALAPPDATA%\kiro-cli`）。不启动 CLI，不续期或写回。插件按 profile 数据区向 `https://codewhisperer.us-east-1.amazonaws.com/`（美东或无 profile）或 `https://q.eu-central-1.amazonaws.com/`（法兰克福）发送禁用跳转的 `GetUsageLimits` 请求。其他区域或无效 ARN 不发送请求。
- `quota.trae_token()` 只读 `%APPDATA%\Trae CN` 和 `%APPDATA%\TRAE SOLO CN` 下最近的 `User\globalStorage\storage.json`，返回可用的 Trae CN 登录令牌，失败返回 `nil, err`。从 `iCubeAuthInfo://icube.cloudide`（优先）或其他 `iCubeAuthInfo://` 提供商读取登录串，忽略 `usertag` 与 `icube-dc:` 设备键；按 byteCrypto AES-128-CBC 与 SHA-512 校验和解密，也接受旧版明文 JSON，不修改或续期登录。`account.scope` 为 `saas` 时返回 `unsupported`。令牌仅用于向 `https://api.trae.cn/trae/api/v2/pay/ide_user_ent_usage` 发送禁用跳转、带 `Cloud-IDE-JWT` 的请求（`req_source: 1`），不记录、不保存。
- `quota.dsh_token()` 只读 `DSH_HOME` 或 `%USERPROFILE%\.dsh` 的 `.credentials.yaml`，返回 `deepseek-account-platform/default` 的授权令牌和 `refs.DEEPSEEK_API_KEY`，任一为空时返回空串；失败返回 `nil, err`。只有 `kind: grant`、`version: 1` 且 `issuer` 为 `https://platform.deepseek.com` 的授权才会返回，令牌仅用于向 `https://platform.deepseek.com` 的 `/api/v0/users/get_user_summary` 与 `/api/v0/usage/cost?month=&year=` 发禁用跳转的请求，不记录、不保存；后者按当月逐日费用合计今日消耗，失败不影响余额与累计消耗。没有账户授权时可用 Models 页保存的 API Key 查询 `/user/balance`，但只能得到充值与赠送余额。不解析 YAML 序列或块标量。
- `quota.tokens("codex" | "claude" | "agy")` 返回本机统计请求或 `nil, err`。点开订阅卡才启动。成功结果含累计 `total`，Codex 另有 `sessions`，Claude 和 Antigravity 有 `input`（含缓存）、`output`（含推理），Claude 可能还有统计截止日 `date`。只读 Codex 最新的 `state_*.sqlite`、Claude 的 `stats-cache.json` 或 `GEMINI_CLI_HOME`（默认 `%USERPROFILE%\.gemini`）下的 `antigravity-cli/conversations/*.db`，不返回对话。
- CLI 和统计请求都每 200 ms 调用 `request:poll()`。等待中无返回值，成功返回 JSON 字节串，失败返回 `nil, err`。超时 15 秒，CLI 输出上限 1 MiB。结束时停止计时器；隐藏、切换设置或卸载时还要 `request:cancel()` 回收子进程或统计线程，可重复取消。
- `quota.open_url(url)` 用系统默认浏览器打开 WorkBuddy 官网登录页，只接受 `https://www.workbuddy.cn/login?` 开头、带唯一非空 `state` 且不超过 1024 字节的登录地址。成功返回 `1`，失败返回 `nil, err`（`invalid` 或 `unavailable`）。调用方还须核对 `state` 与本次申请一致。
- `quota.system_proxy()` 只读当前用户注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings` 的 `ProxyEnable` 和 `ProxyServer`，返回规范化后的系统代理地址（如 `http://127.0.0.1:7890`；支持 `https=`、`http=`、`socks=` 项及 `http://`、`https://`、`socks5://`、`socks5h://` 前缀）；未启用、地址无效或只配置 PAC 时返回空串。插件查询额度时若返回非空地址，经该代理向固定官方地址请求，传输失败后再直连重试一次。WorkBuddy 续期可能轮换令牌，不自动重发。Magpie 始终直连本机。
- `quota.page()` 读取 `%LOCALAPPDATA%\Island\state\quota-page`，无有效记录时无返回值。`quota.page(key)` 保存并返回 `overview`、`wallets` 或订阅页首卡的固定键（`codex`、`claude`、`agy`、`kiro`、`doubao`、`trae`、`dsh`、`workbuddy`、`traecn`、`traeintl`、`mimoplan`、`glm`、`minimax`），失败返回 `nil, err`。不保存账号标识。

错误为 `missing`（未安装或未登录）、`invalid`（参数或数据无效）、`unavailable`（读写或查询失败）、`timeout`（超时）或 `closed`（已结束）。

## B 站响应与消息入口

[哔哩哔哩](../examples/plugins.md#哔哩哔哩)随包携带 `island/bilibili.dll`。`local bili = require "island.bilibili"`。

- `bili.decode(body)` 解析不超过 1 MiB 的 JSON 字节串。返回外层 `code`，非零时没有其他字段。成功时按响应提取扫码挑战 `qr` / `key`、结果 `status` / `session`、用户 `uid` / `name` / `face` 或启动时的未读计数。`whisper` 仅在已关注、未关注两个计数都有效时返回其和。扫码确认成功时插件优先从 `reply.set_cookies` 读取 `SESSDATA`，缺失时才用回跳地址中的 `session`。登录凭据不能进入页面、日志或配置。
- 已登录的导航响应从 `data.level_info` 提取 `level`（0–6）、`exp`（累计经验）和 `next_exp`（下一等级的累计经验门槛）。缺失或无效的字段省略。满级时 `next_exp` 为 `--`，不返回该字段；只有门槛高于当前经验才返回数值。
- 每日任务响应中，`signed == 1` 表示已完成主站每日登录，`signed == 0` 表示未完成。`data.login` 缺失或不是布尔值时省略该字段。Lua 中 `0` 为真，不能直接用 `if r.signed` 判断。经验流水响应的 `login_date` 是最近一笔正向「登录奖励」的北京时间日期（`YYYY-MM-DD`），无记录时省略。
- `bili.decode(body, source)` 从列表响应提取 `items`。`at`、`reply`、`like`、`sys_msg` 和 `messages`（私信正文）返回 `id`、`author`、`time`、`text` 和 `quote`。提及、私信、回复还可带发送者 `mid`，私信带序列号 `seq`，响应外层 `last` 是过滤撤回消息前的最大序列号。`whisper` 返回会话的 `mid`、`seq`、最新消息时间 `time` 和启动回填用的 `unread`。UID、消息 ID 和序列号用字符串传递。
- `like` 的 `likers` 按接口顺序返回最多三位点赞者，每位可带 `mid`、`face` 和 `vip`。缺少头像时插件按 UID 补查名片。`author` 中的人数仍按整条通知计算。
- `whisper` 的系统会话另有 `account`，其中 `author`、`face` 来自会话的 `account_info.name`、`account_info.pic_url`，可分别缺省。系统会话不按普通 UID 查名片；同步时也用会话资料补齐本机历史。
- `cards` 返回 `mid` 和可选的 `author`。名片、提及、回复和登录用户资料可附带 `face` 与 `vip`（`1` 有效，`0` 无效，未知省略）。`bili.noface()` 返回随包的 [B 站默认空头像](https://i0.hdslb.com/bfs/face/member/noface.jpg) JPEG 字节；远端头像只从 `i数字.hdslb.com/bfs/` 和 `message.biliimg.com/bfs/im/` 通过 HTTPS 加载，不附带凭据。
- `bili.archive(uid)` 读取 `%LOCALAPPDATA%\Island\state\bilibili\<uid>.dat`，文件不存在返回空串。`bili.archive(uid, data)` 接受 1 字节至 4 MiB，用 Windows 当前用户的 DPAPI 和账号 UID 加密，同目录原子替换后返回空串。读取或解密失败时保留原文件。
- `bili.open("home")` 用默认浏览器打开 `https://www.bilibili.com/`，不接受自定义目标。`bili.open(category, target?)` 的消息分类为 `at`、`whisper`、`reply`、`like` 和 `sys_msg`。传入列表项或会话的 `target` 时校验站内地址并用默认浏览器打开，省略时打开对应分类。成功返回 `1`。以上函数失败时返回 `nil, err`。

[随包模块](index.md)
