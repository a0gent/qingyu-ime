-- 轻语输入法 · Rime 扩展（Windows 小狼毫 / macOS 鼠须管共用同一份代码）
--
-- 与 qingyu-daemon 的通信走「文件邮箱」：只用 Lua 自带的 io.open，
-- 不起子进程（Windows 不会闪黑窗）、不加载 .so/.dll、不做任何阻塞式 IO。
--   <QINGYU_HOME>/ipc/alive         后台心跳
--   <QINGYU_HOME>/ipc/<slot>.req    本文件写，后台读（后写覆盖先写，天然合并连击）
--   <QINGYU_HOME>/ipc/<slot>.res    后台写，本文件读
-- 协议细节见 docs/ARCHITECTURE_RIME.md。
--
-- 三条底线：
--   1. 后台没运行 / 报错 / 超时，一律等同原版雾凇拼音；
--   2. 默认从不等待 AI，结果没到就先不显示；
--   3. 永不改动第 1 候选，也不打乱首页已有候选的编号。

local M = { processor = {}, translator = {}, filter = {} }

local kAccepted, kNoop = 1, 2
local PROTO = "QY1"
local SCAN_LIMIT = 16    -- 参与 AI 判断时最多预读的候选数
local POOL_LIMIT = 8     -- 发给 AI 的候选数上限
local ALIVE_TTL = 6      -- 心跳超过这么多秒没更新，视为后台已退出

---------------------------------------------------------------- 邮箱

local function home_dir()
  local home = os.getenv("QINGYU_HOME")
  if home and home ~= "" then return home end
  if package.config:sub(1, 1) == "\\" then
    local base = os.getenv("LOCALAPPDATA")
    return base and (base .. "\\Qingyu")
  end
  local base = os.getenv("HOME")
  return base and (base .. "/Library/Application Support/Qingyu")
end

local IPC = (function()
  local home = home_dir()
  return home and (home .. "/ipc/")
end)()

-- 整个 Lua 虚拟机共享（所有应用的输入会话共用一个后台）
local S = {
  seq = (os.time() % 1000000) * 1000,
  alive_at = 0, alive = false, flags = "",
  sent = {},      -- slot -> { seq, key }  尚未收到回复的请求
  done = {},      -- slot -> { key, texts } 最近一次结果
}

local ESC = { ["\\"] = "\\\\", ["\n"] = "\\n", ["\r"] = "\\r", ["\t"] = "\\t" }
local UNESC = { ["\\"] = "\\", n = "\n", r = "\r", t = "\t" }
local function escape(s) return (s:gsub("[\\\n\r\t]", ESC)) end
local function unescape(s) return (s:gsub("\\(.)", UNESC)) end

local function read_file(name)
  local f = io.open(IPC .. name, "rb")
  if not f then return nil end
  local s = f:read("a")
  f:close()
  return s
end

local function alive()
  if not IPC then return false end
  local now = os.time()
  if S.alive_at ~= now then          -- 每秒最多查一次心跳
    S.alive_at = now
    local s = read_file("alive")
    local t, flags = (s or ""):match("^(%d+)%s*(%S*)")
    S.alive = t ~= nil and math.abs(now - tonumber(t)) <= ALIVE_TTL
    S.flags = flags or ""
  end
  return S.alive
end

local function supports(flag)
  return alive() and S.flags:find(flag, 1, true) ~= nil
end

local function send(slot, key, fields)
  local pending, done = S.sent[slot], S.done[slot]
  if (pending and pending.key == key) or (done and done.key == key) then return end
  S.seq = S.seq + 1
  local out = { PROTO .. "\t" .. S.seq }
  for _, kv in ipairs(fields) do
    out[#out + 1] = kv[1] .. "\t" .. escape(kv[2])
  end
  out[#out + 1] = "END\t" .. S.seq .. "\n"
  local f = io.open(IPC .. slot .. ".req", "wb")
  if not f then
    S.alive = false
    return
  end
  f:write(table.concat(out, "\n"))
  f:close()
  S.sent[slot] = { seq = S.seq, key = key }
end

-- 取回结果。返回 true 表示这次有新结果到达。
local function poll(slot)
  local pending = S.sent[slot]
  if not pending then return false end
  local s = read_file(slot .. ".res")
  if not s then return false end
  local head, tail = s:match("^" .. PROTO .. "\t(%d+)\n"), s:match("\nEND\t(%d+)\n$")
  if head ~= tail or tonumber(head) ~= pending.seq then return false end
  local texts = {}
  for v in s:gmatch("\ntext\t([^\n]*)") do texts[#texts + 1] = unescape(v) end
  S.sent[slot] = nil
  S.done[slot] = { key = pending.key, texts = texts }
  return true
end

local function result(slot, key)
  poll(slot)
  local done = S.done[slot]
  return done and done.key == key and done.texts or nil
end

local function now_ms()
  if rime_api and rime_api.get_time_ms then return rime_api.get_time_ms() end
  return os.clock() * 1000
end

local function wait_for(slot, key, budget)
  local got = result(slot, key)
  if got or budget <= 0 or not S.sent[slot] or S.sent[slot].key ~= key then return got end
  local deadline = now_ms() + budget
  while now_ms() < deadline do
    got = result(slot, key)
    if got then return got end
  end
  return nil
end

---------------------------------------------------------------- 配置与上文

local function load_options(env)
  local c = env.engine.schema.config
  local function bool(k, d)
    local v = c:get_bool("qingyu_ai/" .. k)
    if v == nil then return d end
    return v
  end
  local function int(k, d, lo, hi)
    return math.max(lo, math.min(hi, c:get_int("qingyu_ai/" .. k) or d))
  end
  local function str(k, d) return c:get_string("qingyu_ai/" .. k) or d end
  env.opt = {
    enabled = bool("enabled", true),
    rerank = bool("rerank", true),
    predict = bool("predict", true),
    mark = str("mark", "✦"),
    trigger = str("trigger", "vxx"),
    hotkey = str("hotkey", "Control+slash"),
    voice = str("voice_hotkey", "Control+Alt+v"),
    wait_ms = int("wait_ms", 0, 0, 40),
    hotkey_wait_ms = int("hotkey_wait_ms", 150, 0, 300),
    context_chars = int("context_chars", 80, 0, 200),
    page_size = env.engine.schema.page_size or 5,
  }
end

local CTX = "qingyu_context"      -- 每个输入会话各存一份，不跨应用串味
local function get_ctx(ctx) return ctx:get_property(CTX) or "" end

local function utf8_tail(s, n)
  local len = utf8.len(s)
  if not len then return "" end
  if len <= n then return s end
  return s:sub(utf8.offset(s, len - n + 1))
end

local function request_predict(ctx, opt)
  local text = get_ctx(ctx)
  if opt.predict and (utf8.len(text) or 0) >= 2 and supports("predict") then
    send("predict", text, { { "ctx", text } })
  end
end

---------------------------------------------------------------- processor

function M.processor.init(env)
  load_options(env)
  local opt = env.opt
  env.on_commit = env.engine.context.commit_notifier:connect(function(ctx)
    pcall(function()
      local text = ctx:get_commit_text()
      if text == "" then return end
      ctx:set_property(CTX, utf8_tail(get_ctx(ctx) .. text, opt.context_chars))
      if opt.enabled then request_predict(ctx, opt) end
    end)
  end)
end

function M.processor.fini(env)
  if env.on_commit then env.on_commit:disconnect() end
end

-- 高亮仍停在第 1 候选时才刷新，用户已经在挑选就不打扰。
local function refresh(ctx)
  local comp = ctx.composition
  if comp:empty() or comp:back().selected_index ~= 0 then return end
  ctx:refresh_non_confirmed_composition()
end

local PASS_IN_PANEL = {
  space = true, minus = true, equal = true, Tab = true, Left = true, Right = true,
  Up = true, Down = true, Prior = true, Next = true, Page_Up = true, Page_Down = true,
}

local function track_editing(ctx, name)
  if name == "BackSpace" then
    local text = get_ctx(ctx)
    local at = utf8.offset(text, -1)
    if at then ctx:set_property(CTX, text:sub(1, at - 1)) end
  elseif name == "Return" or name == "KP_Enter" then
    local text = get_ctx(ctx)
    if text ~= "" and text:sub(-1) ~= "\n" then ctx:set_property(CTX, text .. "\n") end
  elseif name == "Left" or name == "Right" or name == "Up" or name == "Down"
      or name == "Home" or name == "End" then
    ctx:set_property(CTX, "")     -- 光标挪走了，旧上文不再可信
  end
end

local function process(key, env)
  local opt, ctx = env.opt, env.engine.context

  if key:release() then
    -- 小狼毫会送来按键抬起事件：借它把刚算好的结果补上屏，不需要用户多按一键。
    if S.sent.rerank and ctx:is_composing() and poll("rerank") then refresh(ctx) end
    return kNoop
  end

  local name = key:repr()
  if name == opt.voice then
    if not supports("voice") then return kNoop end
    send("voice", tostring(S.seq), { { "op", "toggle" } })
    S.sent.voice = nil
    return kAccepted
  end

  if ctx.input == opt.trigger then            -- 续写面板打开中
    if name == "Escape" or name == "BackSpace" or name == "Return" or name == opt.hotkey then
      ctx:clear()
      return kAccepted
    end
    if not PASS_IN_PANEL[name] and not name:match("^%d$") and not name:match("^Shift") then
      ctx:clear()                             -- 直接继续打字：收起面板，按键照常生效
    end
    return kNoop
  end

  if ctx:is_composing() then
    if name == opt.hotkey and opt.rerank and S.sent.rerank then
      wait_for("rerank", S.sent.rerank.key, opt.hotkey_wait_ms)
      refresh(ctx)
      return kAccepted
    end
    return kNoop
  end

  if name == opt.hotkey then
    if ctx:get_option("ascii_mode") or not opt.predict or not supports("predict") then
      return kNoop
    end
    request_predict(ctx, opt)
    local texts = wait_for("predict", get_ctx(ctx), opt.hotkey_wait_ms)
    if not texts or #texts == 0 then return kNoop end
    ctx.input = opt.trigger
    return kAccepted
  end

  track_editing(ctx, name)
  return kNoop
end

function M.processor.func(key, env)
  if not env.opt.enabled then return kNoop end
  local ok, ret = pcall(process, key, env)
  return ok and ret or kNoop
end

---------------------------------------------------------------- translator：续写面板

function M.translator.init(env) load_options(env) end

local function predictions(env)
  if not env.opt.enabled or not env.opt.predict or not alive() then return nil end
  return result("predict", get_ctx(env.engine.context))
end

function M.translator.func(input, seg, env)
  if input ~= env.opt.trigger then return end
  local ok, texts = pcall(predictions, env)
  if not ok or not texts then return end
  for _, text in ipairs(texts) do
    local cand = Candidate("qingyu_ai", seg.start, seg._end, text, env.opt.mark)
    cand.preedit = env.opt.mark .. " 续写"
    cand.quality = 1000
    yield(cand)
  end
end

---------------------------------------------------------------- filter：重排建议 + 顺带续写

function M.filter.init(env) load_options(env) end

function M.filter.tags_match(seg, env)
  return env.opt.enabled and seg:has_tag("abc")
end

local function is_cjk_phrase(text)
  local n = 0
  for _, cp in utf8.codes(text) do
    if cp < 0x4E00 or cp > 0x9FFF then return false end
    n = n + 1
  end
  return n >= 2
end

-- 只调整 list（已预读的前若干候选），返回后由调用方依次 yield。
local function decorate(list, env)
  local opt, ctx = env.opt, env.engine.context
  local first = list[1]
  if #list == 0 or ctx.input == opt.trigger or not alive() then return end
  local text_before = get_ctx(ctx)
  local page = opt.page_size
  local last_slot_used = false

  if opt.rerank and text_before ~= "" and supports("rerank") and ctx.input:match("^[a-z']+$") and #ctx.input >= 4 then
    local pool = {}
    for _, c in ipairs(list) do
      if #pool < POOL_LIMIT and c.start == first.start and c._end == first._end
          and is_cjk_phrase(c.text) then
        pool[#pool + 1] = c.text
      end
    end
    if #pool >= 2 then
      local key = ctx.input .. "\0" .. text_before .. "\0" .. table.concat(pool, "\0")
      local fields = { { "ctx", text_before } }
      for _, t in ipairs(pool) do fields[#fields + 1] = { "cand", t } end
      send("rerank", key, fields)
      local texts = wait_for("rerank", key, opt.wait_ms)
      local pick = texts and texts[1]
      for i = 2, pick and #list or 0 do      -- 与第 1 候选一致时保持安静
        if list[i].text == pick then
          list[i]:get_genuine().comment = opt.mark
          if i > page then                   -- 不在首页：放到首页最后一格
            table.insert(list, page, table.remove(list, i))
            last_slot_used = true
          end
          break
        end
      end
    end
  end

  -- 正在打的词恰好是续写的开头：把整句续写放在首页最后一格。
  if opt.predict and not last_slot_used then
    local texts = result("predict", text_before)
    for _, text in ipairs(texts or {}) do
      for i = 1, math.min(3, #list) do
        local c = list[i]
        if c._end == first._end and #text > #c.text and text:sub(1, #c.text) == c.text
            and is_cjk_phrase(c.text) then
          local more = Candidate("qingyu_ai", first.start, first._end, text, opt.mark)
          more.preedit = first.preedit
          table.insert(list, math.min(page, #list + 1), more)
          return
        end
      end
    end
  end
end

function M.filter.func(translation, env)
  local list, exhausted = {}, true
  if alive() then
    for cand in translation:iter() do
      list[#list + 1] = cand
      if #list >= SCAN_LIMIT then
        exhausted = false
        break
      end
    end
    pcall(decorate, list, env)
    for _, cand in ipairs(list) do yield(cand) end
    if exhausted then return end
  end
  for cand in translation:iter() do yield(cand) end
end

return M
