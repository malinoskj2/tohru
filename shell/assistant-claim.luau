-- Takes the assistant for the bar once the standalone app has positively let go of it.
return function(start)
    local waiting = true
    local function hold()
        if not waiting then return end
        waiting = false
        start()
        text.assistant_host = "bar"
    end
    on("assistant_free", hold)
    local function claim()
        if not waiting then return end
        local ok, failure = pcall(sys.call, "say", "tohru-assistant", "emit host_yield")
        -- A slow or unclear answer may still come from an app that holds the microphone.
        if not ok and tostring(failure):find("the scene 'tohru-assistant' is not running", 1, true) then
            hold()
        else
            after(500, claim)
        end
    end
    claim()
end
