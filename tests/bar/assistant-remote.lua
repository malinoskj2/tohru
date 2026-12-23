-- The bar's side of the standalone assistant, with the app present, absent and restarted.
local handlers, ticks, said, up = {}, {}, {}, false
_G.fact, _G.text = {}, {}
_G.on = function(name, callback) handlers[name] = callback end
_G.every = function(_, callback) ticks[#ticks + 1] = callback end
_G.sys = {call = function(kind, role, request)
    assert(kind == "say" and role == "tohru-assistant")
    if not up then error("nobody answers") end
    said[#said + 1] = request
end}
local settings = {
    ["assistant.host"] = {value = "app", runtime_override = true},
    ["assistant.voice"] = {value = false, runtime_override = true},
    ["assistant.provider"] = {value = "claude", runtime_override = false},
    ["bar.mooncoil"] = {value = true, runtime_override = true},
}
local closed = {}
local remote = assert(loadfile("shell/assistant-remote.luau"))()(function(keep) closed[#closed + 1] = keep end,
    function() return settings end)
local function sent(...)
    local want = {...}
    assert(#said == #want, table.concat(said, " | "))
    for i, request in ipairs(want) do assert(said[i] == request, said[i]) end
    said = {}
end

handlers.assistant_toggle()
assert(fact.ai_streaming == false and text.routing_error ~= "", "without the app the button only reports why")
remote.close(); remote.configure()
sent()

handlers.notices_state(2)
up = true
ticks[1]()
sent("emit host_report", "emit config_reload", "text setting_key assistant.voice", "text setting_value false", "emit setting_assistant", "emit notices_state 2")
ticks[1]()
sent("emit host_report")

handlers.assistant_remote_state(1 + 4 + 8 + 16 * 3 + 128 * 4)
assert(fact.ai_streaming and not fact.ai_ready and fact.ai_listening and fact.ai_remote_open)
assert(fact.ai_stream_slot == 3 and fact.ai_ready_slot == 4 and #closed == 1 and closed[1] == "assistant")
handlers.assistant_remote_state(8)
assert(#closed == 1, "only opening closes the bar's panels")
for _, bad in ipairs({-1, 1024, 1.5, "x"}) do handlers.assistant_remote_state(bad) end
assert(fact.ai_remote_open)
for _, action in ipairs({"open", "close", "toggle", "menu"}) do handlers["assistant_" .. action]() end
sent("emit assistant_open", "emit assistant_close", "emit assistant_toggle", "emit assistant_menu")
remote.close()
sent("emit assistant_close")

up = false
ticks[1]()
assert(not fact.ai_remote_open and not fact.ai_listening, "a stopped app leaves no marks")
print("Bar assistant remote passed")
