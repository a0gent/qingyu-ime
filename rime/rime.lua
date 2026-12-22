-- 轻语输入法。rime_ice.custom.yaml 用 `*qingyu_ai*processor` 语法自动加载模块，不依赖本文件；
-- 这里导出全局名，方便在自定义方案里写 lua_filter@qingyu_ai_filter 这种传统形式。
local ok, qingyu = pcall(require, "qingyu_ai")
if ok then
  qingyu_ai_processor = qingyu.processor
  qingyu_ai_translator = qingyu.translator
  qingyu_ai_filter = qingyu.filter
end
