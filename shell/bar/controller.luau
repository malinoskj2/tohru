-- Native subscriptions only. Caller owns output placement and settings lifecycle.
return function(window_changed)
    local icons, window = {}, {}
    local function app_icon()
        local class = window.class or ""
        local tail = class:match("([^/]+)$") or class
        local icon = icons[class] or icons[class:lower()] or icons[tail] or ""
        text.bar_icon = icon
        fact.bar_has_icon = icon ~= ""
    end
    local function index_apps(apps)
        icons = {}
        local function add(key, icon)
            if key == "" or #key > 1024 or icon == "" or #icon > 4096 then return end
            if not icons[key] then icons[key] = icon end
            if not icons[key:lower()] then icons[key:lower()] = icon end
        end
        for _, app in ipairs(apps) do
            local id, icon = app.id or "", app.icon or ""
            add(id, icon)
            local suffix = id:match("%.([^%.]+)$")
            if suffix then add(suffix, icon) end
            local base, ending = id:match("^(.*)%-([^%-]+)$")
            if ending == "bin" or ending == "desktop" then add(base, icon) end
            add(app.wmclass or "", icon)
        end
        app_icon()
    end
    if not sys.watch("window", function(value)
        if window_changed then window_changed(value) end
        window = value
        text.bar_title = value.title or ""
        app_icon()
    end) then text.bar_error = "Focused-window service unavailable" end
    sys.watch("apps", index_apps)
    local media, sounding = {}, {}
    local function app_key(name)
        return ((name or ""):lower():gsub("^%.", ""):gsub("%-wrapped$", ""):gsub("%-bin$", ""))
    end
    -- Firefox shares one MPRIS player among its tabs, and it can stay on a paused tab while another
    -- plays: a stream of the player's own app that is running says it plays all the same.
    local function audible(player)
        local id = app_key((player.id or ""):match("^[^.]*"))
        local name = app_key(player.name)
        return (id ~= "" and sounding[id]) or (name ~= "" and sounding[name]) or false
    end
    local function publish_media()
        local value = media
        local title, artist = value.title or "", value.artist or ""
        local players = value.players or {}
        local playing, heard = value.playing == true, nil
        if not playing then
            local reported
            for _, player in ipairs(players) do
                if (player.id or ""):match("^[^.]*") == value.player then reported = reported or player end
                if not heard and audible(player) then heard = player end
            end
            if reported and audible(reported) then heard = reported end
        end
        local label = title
        if title ~= "" and artist ~= "" then label = title .. " - " .. artist
        elseif title == "" then label = artist end
        -- The paused player's song is another tab's: name the app that is playing.
        if heard then label = heard.name ~= "" and heard.name or heard.id end
        if label == "" then
            local chosen, first_playing
            for _, player in ipairs(players) do
                if player.chosen then chosen = player end
                if player.playing and not first_playing then first_playing = player end
            end
            local player = chosen or first_playing
            label = player and player.name or ""
            -- Shown with nothing playing only while the media popup is open from it.
            if label == "" then label = #players > 0 and "Playing" or "Media" end
        end
        text.bar_media = label
        fact.bar_playing = playing or heard ~= nil
    end
    sys.watch("media", function(value)
        media = type(value) == "table" and value or {}
        publish_media()
    end)
    -- A scene without the audio service still shows what MPRIS reports.
    pcall(sys.watch, "audio", function(value)
        sounding = {}
        for _, app in ipairs(type(value) == "table" and value.apps or {}) do
            if app.playing then
                for _, key in ipairs({app_key(app.binary), app_key(app.name), app_key(app.icon)}) do
                    if key ~= "" then sounding[key] = true end
                end
            end
        end
        publish_media()
    end)
    sys.watch("clock", function(value)
        local days = {"Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"}
        local months = {"Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"}
        text.bar_date = string.format("%s %d %s", days[value.weekday + 1], value.day, months[value.month])
        text.bar_time = string.format("%02d:%02d %s", (value.hour + 11) % 12 + 1, value.minute, value.hour < 12 and "AM" or "PM")
    end)
end
