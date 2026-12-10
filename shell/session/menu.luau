-- Private native session-menu entry. No authentication/service owner lives here.
local pending = nil
local countdown = nil
local actions = { "lock", "sleep", "reboot", "poweroff", "logout" }
local labels = { "Lock Screen", "Sleep", "Restart", "Shut Down", "Log Out" }
local function set_error(message)
    text.error = message
    fact.has_error = message ~= ""
end
local function clear()
    if countdown then cancel(countdown); countdown = nil end
    pending = nil
    fact.confirming = 0
    fact.remaining = 0
end
local function close()
    clear()
    set_error("")
    fact.open = false
end
local function execute(action)
    clear()
    set_error("")
    local asynchronous = false
    local ok, err = pcall(function()
        if action == "lock" or action == "sleep" then
            asynchronous = true
            fact.open = false
            text.status = "Waiting for compositor-confirmed lock"
            run("tohru-session-action", { action }, function(out, code)
                if code ~= 0 then
                    set_error(out ~= "" and out or "Lock/sleep failed; inspect the session journal")
                    fact.open = true
                    text.status = "Lock/sleep failed"
                else
                    text.status = action == "lock" and "Lock confirmed" or "Suspend request completed after confirmed lock"
                end
            end, {errors = true})
        else
            sys.call("session." .. action)
        end
    end)
    if ok and asynchronous then return end
    if ok then
        text.status = "Request accepted; completion is not reported"
        fact.open = false
    else
        fact.open = true
        text.status = "Request rejected"
        set_error(tostring(err))
    end
end
local function choose(index)
    if not fact.open or not actions[index] then return end
    clear()
    fact.selected = index
    if index < 3 then execute(actions[index]); return end
    pending = actions[index]
    fact.confirming = index
    fact.remaining = 60
    text.prompt = labels[index] .. " now?"
    text.accept = labels[index]
    countdown = every(1000, function()
        fact.remaining = fact.remaining - 1
        if fact.remaining <= 0 then clear() end
    end)
end
-- Reload cancels an unfinished confirmation; never resumes destructive intent.
clear()
-- Opens under the bar: on its preferred output, or else the focused one. The surface moves only
-- while the menu is closed, and is placed at start so the first open has one to draw on.
local focused, preferred, outputs = "", "", {}
local PALETTE_INDEX = {mocha=0, macchiato=1, rose_pine=2, nord=3, gruvbox=4, tokyo_night=5, dracula=6, everforest=7}
local function refresh()
    if not tohru_settings then return end
    local ok, settings = pcall(tohru_settings.reload)
    if not ok then return end
    local value = settings["bar.preferred_output"].value or ""
    preferred = value:find(",", 1, true) and "" or value
    local palette = settings["appearance.palette"]
    if palette and PALETTE_INDEX[palette.value] ~= nil then fact.palette_id = PALETTE_INDEX[palette.value] end
end
local function settle()
    local present = {}
    for _, output in ipairs(outputs) do present[output.name] = true end
    local output = present[preferred] and preferred or present[focused] and focused or (outputs[1] and outputs[1].name or "")
    text.session_output = output
end
sys.watch("outputs", function(value)
    outputs = value.list or {}
    if not fact.open then settle()
    else
        local present = false
        for _, output in ipairs(outputs) do if output.name == text.session_output then present = true end end
        if not present then settle() end
    end
end)
sys.watch("window", function(value)
    focused = value.monitor or ""
    if not fact.open then settle() end
end)
refresh()
settle()
local function open() clear(); refresh(); settle(); set_error(""); fact.selected = 1; fact.open = true end
on("menu_open", open)
on("menu_toggle", function() if fact.open then close() else open() end end)
on("menu_close", close)
on("choose", choose)
on("cancel_choice", clear)
on("accept_choice", function() if pending then execute(pending) end end)
on("session_palette", function(id)
    id = math.floor(tonumber(id) or -1)
    if id >= 0 and id <= 7 then fact.palette_id = id end
end)
on("fact:open", function(open) if not open then clear() end end)
on("key", function(key)
    if not fact.open then return end
    if key == "Escape" then
        if pending then clear() else close() end
    elseif key == "Down" then fact.selected = fact.selected % 5 + 1
    elseif key == "Up" then fact.selected = (fact.selected + 3) % 5 + 1
    elseif key == "Return" then
        if pending then execute(pending) else choose(fact.selected) end
    end
end)
