---@meta island.quota

---@class IslandQuotaRequest
local request = {}

---未完成时无返回值。完成或出错即回收子进程或统计线程，调用者应停止轮询。
---@return string? json, "timeout"|"invalid"|"unavailable"|"closed"|nil err
function request:poll() end

---停止并回收请求，可重复调用。
function request:cancel() end

---@class IslandQuota
local quota = {}

---启动本机订阅查询，最长 15 秒，输出上限 1 MiB。
---@param provider "codex"|"agy"
---@return IslandQuotaRequest? request, "missing"|"invalid"|"unavailable"|nil err
function quota.start(provider) end

---按需汇总本机 Token。poll 成功时返回 JSON：total 和可用的 sessions、input、output、date。
---@param provider "codex"|"claude"|"agy"
---@return IslandQuotaRequest? request, "invalid"|"unavailable"|nil err
function quota.tokens(provider) end

---只读 Codex 的 ChatGPT 登录。套餐和到期日只在账户匹配时成对返回，展示前还须核对实时套餐。
---@return string? token, string account_or_error, string? plan, string? expiry
function quota.codex_token() end

---只读 Claude Code 当前登录。成功返回访问令牌和可选套餐名，失败返回 nil 和错误码。
---@return string? token, string? plan_or_error
function quota.claude_token() end

---只读本机 Kiro 登录，优先 IDE，文件缺失时读取 CLI。无 profile 时 ARN 为空串。
---@return string? token, string profile_arn_or_error, "IDE"|"CLI"|nil source
function quota.kiro_token() end

---只读 Trae CN 桌面端（含 TRAE SOLO CN）的加密登录文件，返回授权令牌；企业账号返回 unsupported。
---@return string? token, "missing"|"invalid"|"unavailable"|"unsupported"|nil err
function quota.trae_token() end

---只读 DeepSeek Harness 的账户授权与 Models 页保存的 API Key；两者都可能为空串。
---授权只在签发来源为公开平台时返回，令牌仅用于该平台固定地址。
---@return string? grant, string? api_key_or_error
function quota.dsh_token() end

---用系统默认浏览器打开 WorkBuddy 官网登录页；只接受官网登录路径、有唯一 state 的链接。
---@param url string
---@return 1|nil ok, "invalid"|"unavailable"|nil err
function quota.open_url(url) end

---读取当前用户的 Windows 系统代理（Internet Settings 的显式代理，不执行 PAC）。
---未启用、无效或只配置 PAC 时返回空串。
---@return string proxy
function quota.system_proxy() end

---读取或保存手动翻到的页根 Key。没有有效记录时无返回值。
---@alias IslandQuotaPage "overview"|"codex"|"claude"|"agy"|"kiro"|"doubao"|"dsh"|"trae"|"workbuddy"|"traecn"|"traeintl"|"mimoplan"|"glm"|"minimax"|"wallets"
---@param key? IslandQuotaPage
---@return IslandQuotaPage? key, "invalid"|"unavailable"|nil err
function quota.page(key) end

return quota
