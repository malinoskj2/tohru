-- The bar starts its own assistant only once the app is gone or says it holds nothing.
local handlers, later, answer, started
local function begin(first)
    handlers, later, answer, started = {}, nil, first, 0
    _G.text = {assistant_host = "starting"}
    _G.on = function(name, callback) handlers[name] = callback end
    _G.after = function(ms, callback) assert(ms == 500); later = callback end
    _G.sys = {call = function(kind, role, request)
        assert(kind == "say" and role == "tohru-assistant" and request == "emit host_yield")
        if answer then error(answer) end
    end}
    assert(loadfile("shell/assistant-claim.luau"))()(function()
        assert(text.assistant_host == "starting", "the bar says it holds the assistant only once it does")
        started = started + 1
    end)
end
local ABSENT = "the scene 'tohru-assistant' is not running (running: tohru)"

begin(ABSENT)
assert(started == 1 and text.assistant_host == "bar" and not later)

for _, unclear in ipairs({false, "the scene 'tohru-assistant' did not take the order within a second",
    "'tohru-assistant' was still being told when the second ran out: it may have the order",
    "'tohru-assistant': timed out", "'tohru-assistant' answers: no event named host_yield"}) do
    begin(unclear)
    for _ = 1, 3 do later() end
    assert(started == 0 and text.assistant_host == "starting", tostring(unclear))
    answer = ABSENT
    later()
    assert(started == 1 and text.assistant_host == "bar")
end

begin(false)
handlers.assistant_free()
assert(started == 1 and text.assistant_host == "bar", "an app that holds nothing need not quit")
later(); handlers.assistant_free()
assert(started == 1)
print("Bar assistant claim passed")
