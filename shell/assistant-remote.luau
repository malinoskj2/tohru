-- The bar's button when the standalone app runs the assistant (assistant.host = "app").
-- The app packs its state into one number, the only value an event carries.
return function(close_panels, settings)
    local reachable, notices = false, 0
    local function ask(request)
        local ok, failure = pcall(sys.call, "say", "tohru-assistant", request)
        text.routing_error = ok and "" or tostring(failure)
        return ok
    end
    local function show(state)
        local function bit(place) return math.floor(state / place) % 2 == 1 end
        fact.ai_streaming, fact.ai_ready, fact.ai_listening = bit(1), bit(2), bit(4)
        fact.ai_remote_open = bit(8)
        fact.ai_stream_slot = math.floor(state / 16) % 8
        fact.ai_ready_slot = math.floor(state / 128) % 8
    end
    -- The app reads the same files; only this process knows its overrides of managed settings.
    local function configure()
        if not ask("emit config_reload") then return end
        for key, setting in pairs(settings()) do
            if key:sub(1, 10) == "assistant." and key ~= "assistant.host" and setting.runtime_override then
                ask("text setting_key " .. key)
                ask("text setting_value " .. tostring(setting.value))
                ask("emit setting_assistant")
            end
        end
    end
    local function refresh()
        local was = reachable
        reachable = ask("emit host_report")
        if not reachable then
            show(0)
        elseif not was then
            configure()
            ask("emit notices_state " .. notices)
        end
    end
    on("assistant_remote_state", function(state)
        state = tonumber(state) or -1
        if state < 0 or state > 1023 or state ~= math.floor(state) then return end
        local was_open = fact.ai_remote_open
        show(state)
        if fact.ai_remote_open and not was_open then close_panels("assistant") end
    end)
    -- The notification daemon reports Do Not Disturb to the bar only.
    on("notices_state", function(state)
        notices = math.floor(tonumber(state) or 0)
        ask("emit notices_state " .. notices)
    end)
    for _, action in ipairs({"open", "close", "toggle", "menu"}) do
        on("assistant_" .. action, function() ask("emit assistant_" .. action) end)
    end
    -- A stopped app cannot clear its own marks.
    every(5000, refresh)
    refresh()
    return {
        close = function() if fact.ai_remote_open then ask("emit assistant_close") end end,
        configure = configure,
        configure_discord = function() end,
    }
end
