-- What is shown always comes from tohru-assistant: the providers it finds, the chats it saves and the lines
-- it streams. settings = {provider = function() -> id, choose = function(id), value = function(key) -> value}.
return function(settings)
    local helper = "tohru-assistant"
    local providers, current = {}, nil
    local conversation, shown_turns = nil, {}
    -- The one answer in flight: its process, conversation, provider and text so far.
    local live = nil
    -- Voice turns handed to Home: they wait for Home's reply without holding the floor.
    local followers = {}
    local desktop_pending = nil
    local send, follow_event
    local draft = nil
    local pending_commit = nil
    local pending_voice_probe = nil
    local settled_turn = nil
    -- Each voice turn and acknowledgement starts a new helper. Keep their shared
    -- API state here for the lifetime of the desktop shell.
    local anthropic_disabled, anthropic_connect_failures = false, 0
    local function quick_voice_mode() return anthropic_disabled and "cli" or "desktop" end
    local function anthropic_event(event)
        if event.event ~= "anthropic_api" then return false end
        if anthropic_disabled then return true end
        local reason = event.disabled
        if event.connected then anthropic_connect_failures = 0 end
        if event.connection_failed then
            anthropic_connect_failures = anthropic_connect_failures + 1
            if anthropic_connect_failures >= 3 then reason = "repeated connection failures" end
        end
        if reason then
            anthropic_disabled = true
            log("tohru-assistant: direct Anthropic API disabled until restart (" .. reason .. ")")
        end
        return true
    end
    local DRAFT_PROVIDERS = {claude = true, codex = true}
    local DRAFT_NEEDS_TOOLS = "<<needs-tools>>"
    local function has_needs_tools(value)
        return tostring(value or ""):find(DRAFT_NEEDS_TOOLS, 1, true) ~= nil
    end
    local function marker_prefix(value)
        local trimmed = tostring(value or ""):gsub("^%s+", "")
        if trimmed == "" then return false end
        return has_needs_tools(trimmed) or DRAFT_NEEDS_TOOLS:sub(1, #trimmed) == trimmed
    end
    local function normalize(value)
        return (tostring(value or ""):lower():gsub("[^a-z0-9]+", " "):gsub("^%s+", ""):gsub("%s+$", ""))
    end
    local history, search_serial = {}, 0
    local answer_listeners, alert_listeners, visibility_listeners = {}, {}, {}
    local function visibility(on)
        for _, listener in ipairs(visibility_listeners) do listener(on) end
    end
    local speech_listeners = {}
    local probing, probed_at = nil, -1
    local PROBE_AGAIN = 30000
    local SYNC_EVERY = 15000
    local MEMORY_CHARS = 72
    -- A chat counts as ended, and is handed to memory, five minutes after its last answer or when it is left.
    local IDLE_ENDS = 300000
    local clock = 0
    local synced_at, syncing = -SYNC_EVERY, false
    local seen_chats, seen_seeded, home_chat = {}, false, nil
    -- Every chat Orca has called Home. Orca closes a Home when it starts a new one, so a turn
    -- aimed at any of them goes to whichever Home is current when it is sent.
    local homes = {}
    local want_new_chat = false
    local last_backend_sig = ""
    local unremembered = {}
    local remember, sync_orca

    local function setting(key, default)
        local value = settings.value and settings.value(key)
        if value == nil then return default end
        return value
    end
    local function is_orca() return setting("assistant.backend", "local") == "orca" end
    local function backend_signature()
        return table.concat({
            tostring(setting("assistant.backend", "local")),
            tostring(setting("assistant.orca_bot", "Tohru")),
            tostring(setting("assistant.orca_voice_chat", "foreground")),
            tostring(setting("assistant.orca_offline", "error")),
        }, "|")
    end
    local function append_backend(args)
        if not is_orca() then return args end
        args[#args + 1] = "--backend"
        args[#args + 1] = "orca"
        args[#args + 1] = "--orca-bot"
        args[#args + 1] = tostring(setting("assistant.orca_bot", "Tohru"))
        args[#args + 1] = "--orca-voice-chat"
        args[#args + 1] = tostring(setting("assistant.orca_voice_chat", "foreground"))
        args[#args + 1] = "--orca-offline"
        args[#args + 1] = tostring(setting("assistant.orca_offline", "error"))
        return args
    end
    local PROVIDER_IDS = {"claude", "codex", "gemini", "agy", "opencode"}
    local function model_flags(id, voice, opts)
        local args = {"--model", setting("assistant.models." .. id .. ".model", ""), "--effort", setting("assistant.models." .. id .. ".effort", "")}
        if voice and opts and opts.draft then
            local group = opts.semantic and "semantic_models" or "voice_models"
            args[#args+1] = "--scenario-model"
            args[#args+1] = setting("assistant." .. group .. "." .. id .. ".model", "")
            args[#args+1] = "--scenario-effort"
            args[#args+1] = setting("assistant." .. group .. "." .. id .. ".effort", "")
        end
        return args
    end
    local DISCORD_KEYS = {"enabled", "read", "post", "token_file", "guild_id", "channels", "allowed_user_id", "desktop_first", "desktop_timeout_seconds", "destination", "receive"}
    local function discord_config()
        local values = {}
        for _, key in ipairs(DISCORD_KEYS) do
            local default = ""
            if key == "enabled" or key == "read" or key == "post" or key == "desktop_first" or key == "receive" then default = false end
            if key == "destination" then default = "channel" end
            if key == "desktop_timeout_seconds" then default = 60 end
            values[key] = setting("assistant.discord." .. key, default)
        end
        return values
    end
    local discord_previous = nil
    local function memory_on() return setting("assistant.memory", true) == true end
    local function models_config()
        local models = {}
        for _, id in ipairs(PROVIDER_IDS) do
            models[id] = {model = setting("assistant.models." .. id .. ".model", ""), effort = setting("assistant.models." .. id .. ".effort", "")}
            for _, group in ipairs({"voice_models", "semantic_models"}) do
                models[id][group] = {model=setting("assistant."..group.."."..id..".model", ""), effort=setting("assistant."..group.."."..id..".effort", "")}
            end
        end
        return models
    end
    local function model_signature()
        local fields = {}
        for _, id in ipairs(PROVIDER_IDS) do
            for _, group in ipairs({"models", "voice_models", "semantic_models"}) do
                for _, field in ipairs({"model", "effort"}) do
                    fields[#fields+1] = setting("assistant."..group.."."..id.."."..field, "")
                end
            end
        end
        return table.concat(fields, "|")
    end

    function remember(id)
        unremembered[id] = nil
        if not id or not memory_on() or is_orca() then return end
        run(helper, {"remember", id, "--memory", "on", "--models", json.encode(models_config())}, nil, {output = false})
    end

    local function decode(line)
        local ok, value = pcall(json.decode, line)
        if ok and type(value) == "table" then return value end
        return nil
    end

    local function fail(message)
        text.ai_error = message or ""
        fact.ai_failed = message ~= nil and message ~= ""
    end

    local function placeholder()
        local name = text.ai_provider_name
        if fact.ai_live_here then
            text.ai_placeholder = "Answering…"
        elseif fact.ai_current >= 0 and not fact.ai_signed_in then
            text.ai_placeholder = fact.ai_can_signin == false and (name .. " is unavailable") or ("Sign in to chat with " .. name)
        elseif fact.ai_current < 0 then
            text.ai_placeholder = "No AI CLIs found"
        elseif #shown_turns > 0 then
            text.ai_placeholder = "Reply to " .. name
        else
            text.ai_placeholder = "Ask " .. name
        end
    end

    local function publish_current()
        local provider = current and providers[current]
        fact.ai_current = current and (current - 1) or -1
        fact.ai_slot = provider and provider.slot or 0
        fact.ai_signed_in = provider and provider.signed_in == true or false
        fact.ai_can_signin = provider == nil or provider.can_signin ~= false
        text.ai_provider_name = provider and provider.name or "Assistant"
        text.ai_provider_model = provider and provider.model or ""
        text.ai_provider_cli = provider and provider.id or ""
        local name = text.ai_provider_name
        local cli = text.ai_provider_cli
        text.ai_offline_title = (provider and provider.offline_title and provider.offline_title ~= "")
            and provider.offline_title or (name .. " isn’t signed in")
        text.ai_offline_body = (provider and provider.offline_body and provider.offline_body ~= "")
            and provider.offline_body or ("Its " .. cli .. " is installed. Sign in once in a terminal; chats open here afterwards.")
        placeholder()
    end

    local function index_of(id)
        for index, provider in ipairs(providers) do
            if provider.id == id then return index end
        end
        return nil
    end

    -- The configured provider when it is installed and signed in, else the first signed-in one, else the first.
    local function settle()
        local wanted = index_of(settings.provider())
        if wanted and providers[wanted].signed_in then current = wanted; return publish_current() end
        if current and providers[current] and providers[current].signed_in then return publish_current() end
        current = nil
        for index, provider in ipairs(providers) do
            if provider.signed_in then current = index; break end
        end
        if not current and #providers > 0 then current = wanted or 1 end
        publish_current()
    end

    local function probe(force, on_result)
        local signature = backend_signature()
        if probing and probing.signature == signature then
            if on_result then probing.waiters[#probing.waiters + 1] = on_result end
            return
        end
        if not force and probed_at >= 0 and clock - probed_at < PROBE_AGAIN then return end
        local mine = {signature = signature, waiters = {on_result}}
        probing = mine
        local args = append_backend({"providers", "--models", json.encode(models_config())})
        run(helper, args, function(out, code)
            local list
            if probing == mine then
                probing = nil
                if signature == backend_signature() then
                    probed_at = clock
                    list = code == 0 and decode(out) or nil
                    if list then
                        for _, provider in ipairs(list) do
                            provider.meta = provider.model ~= "" and provider.model or "Signed in"
                        end
                        local id = current and providers[current] and providers[current].id
                        providers = list
                        model.ai_providers = list
                        current = id and index_of(id) or nil
                        fact.ai_loaded = true
                        settle()
                    else
                        fail("Could not list the AI CLIs")
                    end
                end
            end
            for _, waiter in ipairs(mine.waiters) do waiter(list ~= nil) end
        end)
    end

    local function provider_ready()
        local provider = current and providers[current]
        return provider and provider.signed_in
    end

    every(1000, function()
        clock = clock + 1000
        for id, at in pairs(unremembered) do
            if clock - at >= IDLE_ENDS and not (live and live.conversation == id) then remember(id) end
        end
        local provider = current and providers[current]
        if is_orca() and (not provider_ready() or provider.offline_fallback) then probe(false) end
        if sync_orca and not live and clock - synced_at >= SYNC_EVERY then sync_orca(false) end
    end)

    local function show_turns(turns)
        shown_turns = turns
        local rows = {}
        local first = math.max(1, #turns - 63)
        for i = first, #turns do
            local turn = turns[i]
            local shown = turn.text or ""
            if turn.error then
                shown = "⚠ " .. (shown ~= "" and (shown .. "\n\n") or "") .. turn.error
            elseif turn.stopped then
                shown = (shown ~= "" and (shown .. " ") or "") .. "*— stopped*"
            end
            rows[#rows + 1] = {text = shown, mine = turn.role == "user", failed = turn.error ~= nil,
                stopped = turn.stopped == true, voice = turn.voice == true}
        end
        model.ai_turns = rows
        local last = turns[#turns]
        fact.ai_actions = last ~= nil and last.role == "assistant" and last.error == nil and (last.text or "") ~= ""
            and not fact.ai_live_here
        fact.ai_copied = false
        placeholder()
    end

    local function live_here()
        return live ~= nil and not live.discord and conversation ~= nil and live.conversation == conversation
    end

    local function refresh_live()
        fact.ai_live_here = live_here() or (live ~= nil and not live.discord and live.conversation == nil and conversation == nil)
        text.ai_live = live and live.text or ""
        fact.ai_streaming = live ~= nil
        fact.ai_stream_slot = live and live.slot or 0
        placeholder()
    end

    local ready_for = nil
    local function seen()
        if fact.ai_open and fact.ai_view == 0 and ready_for ~= nil and ready_for == conversation then
            fact.ai_ready = false
            ready_for = nil
        end
    end

    local function leave(next)
        if conversation and conversation ~= next and unremembered[conversation] and not (live and live.conversation == conversation) then
            remember(conversation)
        end
    end

    local function load(id, done)
        run(helper, append_backend({"show", id}), function(out, code)
            local data = code == 0 and decode(out) or nil
            if not data then fail("That chat could not be opened"); return end
            leave(data.id)
            conversation = data.id
            want_new_chat = false
            show_turns(data.turns or {})
            refresh_live()
            seen()
            if done then done(data) end
        end)
    end

    local function discard_draft()
        local old = draft
        draft = nil
        if old and not old.done and not old.failed and old.id then
            kill(old.id, "int")
        end
    end

    local function rollback_conversation(cid, done, origin_backend)
        local backend = is_orca() and "orca" or "local"
        if not cid or (origin_backend or backend) == "orca" then
            if done then done(false) end
            return
        end
        run(helper, {"rollback", cid}, function(out, code)
            local res = code == 0 and decode(out) or nil
            local deleted = res and res.deleted == true
            if conversation == cid and (not origin_backend or origin_backend == backend) then
                if deleted then
                    conversation = nil
                    show_turns({})
                else
                    load(cid)
                end
            end
            if done then done(deleted) end
        end)
    end

    local function commit_draft(info, done)
        local args = {"commit", "--provider", info.provider, "--voice"}
        if info.conversation then
            args[#args + 1] = "--conversation"
            args[#args + 1] = info.conversation
        end
        if info.session and info.session ~= "" then
            args[#args + 1] = "--session"
            args[#args + 1] = info.session
        end
        run(helper, args, function(out, code)
            local res = code == 0 and decode(out) or nil
            done(res and res.conversation, res ~= nil)
        end, {input = json.encode({prompt = info.prompt, answer = info.text, interrupted = info.interrupted})})
    end

    sync_orca = function(force)
        if not is_orca() or syncing then return end
        if not force and clock - synced_at < SYNC_EVERY then return end
        syncing = true
        synced_at = clock
        run(helper, append_backend({"sync"}), function(out, code)
            syncing = false
            local data = code == 0 and decode(out) or nil
            if not data or not data.online then return end
            if data.home_chat and data.home_chat ~= "" then
                local previous = home_chat
                home_chat = data.home_chat
                homes[home_chat] = true
                if previous ~= home_chat and conversation ~= home_chat and homes[conversation] and not live then
                    if fact.ai_open and fact.ai_view == 0 then load(home_chat) else conversation = nil end
                end
            end
            local changed_chat = nil
            for _, chat in ipairs(data.chats or {}) do
                local cid = chat.id
                local upd = tonumber(chat.updated) or 0
                if cid and cid ~= "" then
                    local prev = seen_chats[cid]
                    if seen_seeded and (prev == nil or upd > prev) and (chat.last_said or "") ~= "" then
                        changed_chat = cid
                    end
                    seen_chats[cid] = upd
                end
            end
            seen_seeded = true
            if changed_chat then
                if fact.ai_open and fact.ai_view == 0 and conversation == changed_chat and not live then
                    load(changed_chat)
                elseif not (live and live.conversation == changed_chat) then
                    fact.ai_ready = true
                    fact.ai_ready_slot = fact.ai_slot or 0
                    ready_for = changed_chat
                end
            elseif fact.ai_open and fact.ai_view == 0 and conversation == nil and not want_new_chat and home_chat and not live then
                load(home_chat)
            end
        end)
    end
    local function finish(event)
        local finished = live
        live = nil
        refresh_live()
        if not finished then return end
        if finished.discord then
            if finished.discard and finished.on_discard then finished.on_discard(conversation, false) end
            if event.event == "error" then fail(event.message or "Discord answer failed") end
            if finished.conversation and conversation == finished.conversation then load(finished.conversation) end
            local queued = desktop_pending
            desktop_pending = nil
            if queued then
                if queued.conversation == conversation and send(queued.prompt, false) then
                    if text.ai_prompt == queued.prompt then text.ai_prompt = ""; fact.ai_typed = false end
                else
                    fail("Desktop message was not sent after interrupting Discord; review the prompt and submit again.")
                end
            end
            return
        end
        if finished.discard then
            if finished.draft or not finished.conversation then
                if finished.on_discard then finished.on_discard(finished.conversation, false) end
            else
                rollback_conversation(finished.conversation, function(deleted)
                    if finished.on_discard then
                        finished.on_discard(deleted and nil or finished.conversation, deleted)
                    end
                end)
            end
            return
        end
        if event.event == "error" then fail(event.message or "The answer failed") end
        if finished.conversation and (event.event == "done" or event.event == "stopped") then
            unremembered[finished.conversation] = clock
        end
        local here = conversation == finished.conversation
        if here then
            load(finished.conversation)
        end
        if event.event == "done" and (not fact.ai_open or not here or fact.ai_view ~= 0) then
            fact.ai_ready = true
            fact.ai_ready_slot = finished.slot
            ready_for = finished.conversation
        end
        local said = event.event == "error" and (event.spoken or "") or finished.text
        for _, listener in ipairs(answer_listeners) do
            listener(event.event, finished.conversation, said, finished.voice, finished.voice_generation, nil, finished.path)
        end
    end

    -- Home's reply to a followed turn is shown when it lands and offered to the voice once.
    follow_event = function(mine, event)
        if followers[mine.id] ~= mine then return end
        if event.event == "delta" then
            mine.text = mine.text .. (event.text or "")
            return
        end
        if event.event ~= "done" and event.event ~= "stopped" and event.event ~= "error" then return end
        followers[mine.id] = nil
        if event.event ~= "done" then return end
        if mine.conversation then
            seen_chats[mine.conversation] = math.floor(os.time())
            unremembered[mine.conversation] = clock
        end
        if conversation == mine.conversation and not live then load(mine.conversation) end
        if not fact.ai_open or conversation ~= mine.conversation or fact.ai_view ~= 0 then
            fact.ai_ready = true
            fact.ai_ready_slot = mine.slot
            ready_for = mine.conversation
        end
        if mine.text == "" then return end
        for _, listener in ipairs(speech_listeners) do
            listener("follow_result", mine.conversation, mine.text, true, nil, mine.voice_request, nil, "follow:" .. mine.voice_request)
        end
    end

    local function chat_args(provider_id, cid, voice, opts)
        local args = {"chat", "--provider", provider_id}
        local is_draft = opts and opts.draft == true
        if not is_draft then append_backend(args) end
        if cid and not (is_orca() and homes[cid]) then
            args[#args + 1] = "--conversation"
            args[#args + 1] = cid
        elseif not cid and is_orca() and want_new_chat and not voice and not is_draft then
            args[#args + 1] = "--new-chat"
        end
        if voice then
            args[#args + 1] = "--voice"
            args[#args + 1] = "--quick-voice-mode"
            args[#args + 1] = quick_voice_mode()
        end
        if opts and opts.draft then args[#args + 1] = "--draft" end
        if opts and opts.semantic then args[#args + 1] = "--semantic" end
        if opts and opts.interrupted and opts.interrupted ~= "" then
            args[#args + 1] = "--interrupted"
            args[#args + 1] = opts.interrupted
        end
        for _, flag in ipairs(model_flags(provider_id, voice, opts)) do args[#args + 1] = flag end
        args[#args + 1] = "--persona"
        args[#args + 1] = setting("assistant.persona", true) == true and "on" or "off"
        args[#args + 1] = "--persona-file"
        args[#args + 1] = setting("assistant.persona_file", "")
        args[#args + 1] = "--memory"
        args[#args + 1] = memory_on() and "on" or "off"
        local orca = setting("assistant.orca", "auto")
        if orca == true then orca = "true" elseif orca == false then orca = "false" end
        args[#args + 1] = "--orca"
        args[#args + 1] = (orca == "true" or orca == "false") and orca or "auto"
        args[#args + 1] = "--discord-settings"
        args[#args + 1] = json.encode(discord_config())
        return args
    end

    send = function(prompt, voice, opts, already_settled)
        prompt = (prompt or ""):gsub("^%s+", ""):gsub("%s+$", "")
        if prompt == "" or live or pending_commit or pending_voice_probe then return false end
        local provider = current and providers[current]
        if not provider or not provider.signed_in then return false end
        discard_draft()
        fail(nil)
        local incoming = opts and opts.discord
        local target = conversation
        if incoming then target = nil end
        local args = chat_args(provider.id, target, voice, opts)
        if incoming then
            args[#args + 1] = "--discord-incoming"
            args[#args + 1] = incoming
        end
        -- Orca turns cost a whole Home turn once admitted, so a spoken one waits for the voice
        -- service to say the owner has not carried on; the helper prepares meanwhile.
        local settle_turn = voice and is_orca() and opts and opts.capture_id or nil
        if settle_turn then args[#args + 1] = "--await-settle" end
        live = {conversation = target, discord = incoming, slot = provider.slot, text = "", voice = voice == true, provider = provider.id, voice_generation = opts and opts.voice_generation, settle_turn = settle_turn}
        local turns = {}
        for _, turn in ipairs(shown_turns) do turns[#turns + 1] = turn end
        turns[#turns + 1] = {role = "user", text = prompt, voice = voice}
        if not incoming and (conversation or not voice or fact.ai_open) then show_turns(turns) end
        fact.ai_actions = false
        refresh_live()
        local mine = live
        mine.id = spawn(helper, args, function(line)
            local event = decode(line)
            if not event then return end
            if anthropic_event(event) then return end
            if mine.following then
                follow_event(mine, event)
                return
            end
            if live ~= mine then return end
            if event.event == "start" then
                mine.conversation = event.conversation
                mine.voice_request = event.voice_request
                mine.path = event.path
                if incoming then refresh_live(); return end
                want_new_chat = false
                for _, listener in ipairs(speech_listeners) do
                    listener("start", mine.conversation, "", mine.voice, mine.voice_generation, event.voice_request, mine.path)
                end
                if event.home and is_orca() and event.conversation then
                    homes[event.conversation] = true
                    home_chat = event.conversation
                    if target and conversation == target then conversation = event.conversation end
                end
                if conversation == nil and (not voice or fact.ai_open) then conversation = event.conversation end
                refresh_live()
            elseif event.event == "voice_origin" then
                mine.voice_request = event.request
                for _, listener in ipairs(speech_listeners) do
                    listener("origin", mine.conversation, event.canonical_request or "", mine.voice, mine.voice_generation, event.request)
                end
            elseif event.event == "voice_notice" then
                for _, listener in ipairs(speech_listeners) do
                    listener("notice", mine.conversation, event.text or "", mine.voice, mine.voice_generation)
                end
            elseif event.event == "follow" then
                if not mine.voice or mine.discard or not mine.voice_request or mine.voice_request == "" then return end
                mine.following = true
                followers[mine.id] = mine
                live = nil
                refresh_live()
                for _, listener in ipairs(answer_listeners) do
                    listener("done", mine.conversation, "", true, mine.voice_generation, nil, mine.path)
                end
            elseif event.event == "delta" then
                mine.text = mine.text .. (event.text or "")
                if incoming then return end
                for _, listener in ipairs(speech_listeners) do
                    listener("delta", mine.conversation, event.text or "", mine.voice, mine.voice_generation)
                end
                if live_here() then text.ai_live = mine.text end
            elseif event.event == "done" or event.event == "stopped" or event.event == "error" then
                if is_orca() and mine.conversation then seen_chats[mine.conversation] = math.floor(os.time()) end
                finish(event)
            end
        end, function(_, code)
            if mine.id then followers[mine.id] = nil end
            if live == mine then finish({event = "error", message = "tohru-assistant exited with " .. tostring(code)}) end
        end, settle_turn and {input = json.encode(prompt) .. "\n", stdin = "open"} or {input = prompt})
        if settle_turn and (already_settled or settle_turn == settled_turn) then
            mine.settle_turn = nil
            write(mine.id, "settled\n")
        end
        return true
    end

    local function send_voice(prompt, voice_conversation, opts, already_settled)
        local keep = conversation
        conversation = voice_conversation
        local ok = send(prompt, true, opts, already_settled)
        if not ok then conversation = keep end
        return ok, live
    end

    local function finish_voice_probe(request, kind, spoken)
        for _, listener in ipairs(answer_listeners) do
            listener(kind, request.conversation, spoken, true, request.generation)
        end
    end

    local pending_text_probe = false
    local function submit_text(prompt, on_sent)
        if not (prompt or ""):match("%S") or live or pending_commit or pending_voice_probe or pending_text_probe then return end
        if is_orca() and not provider_ready() then
            local target, new_chat, signature = conversation, want_new_chat, backend_signature()
            pending_text_probe = true
            probe(true, function(ok)
                pending_text_probe = false
                local same_home = (target == nil or homes[target]) and homes[conversation]
                if not ok or signature ~= backend_signature() or new_chat ~= want_new_chat
                    or (target ~= conversation and not same_home) then return end
                if send(prompt, false) and on_sent then
                    on_sent()
                end
            end)
        elseif send(prompt, false) and on_sent then
            on_sent()
        end
    end

    local function desktop_composing()
        return (text.ai_prompt or ""):match("%S") ~= nil
    end

    local function interrupt_discord()
        if not live or not live.discord then return false end
        if not live.desktop_interrupted then
            live.desktop_interrupted = true
            kill(live.id, "int")
            fail("Discord turn interrupted for desktop input; claimed requests are not replayed and an in-flight delivery may have completed.")
        end
        return true
    end

    -- The shell owns idle reception. Only one bounded poll and one pending request;
    -- busy turns defer on Discord rather than filling a local content queue.
    local discord_poll = nil
    local discord_generation = 0
    local discord_resetting = false
    every(5000, function()
        local values = discord_config()
        if is_orca() or values.enabled ~= true or values.read ~= true or values.receive ~= true or values.destination ~= "dm" then return end
        if discord_poll or discord_resetting then return end
        local generation = discord_generation
        local mine = {}
        discord_poll = mine
        mine.id = spawn("tohru-discord", {"poll", "--settings", json.encode(values)}, function(line)
            if discord_poll ~= mine or generation ~= discord_generation then return end
            local event = decode(line)
            local provider = current and providers[current]
            if event and event.event == "error" then fail(event.message) end
            if event and event.event == "incoming" and provider and provider.signed_in and not is_orca() and not desktop_composing() and not live and not draft and not pending_commit and not fact.ai_listening and not fact.ai_speaking and not fact.ai_voice_conversation then
                send("Discord DM request", false, {discord = event.id})
            end
        end, function() if discord_poll == mine then discord_poll = nil end end)
    end)

    local function start_draft(prompt, voice_conversation, opts)
        if is_orca() then return false end
        prompt = (prompt or ""):gsub("^%s+", ""):gsub("%s+$", "")
        if prompt == "" or live then return false end
        local provider = current and providers[current]
        if not provider or not provider.signed_in or not DRAFT_PROVIDERS[provider.id] then return false end
        discard_draft()
        local interrupted = opts and opts.interrupted or ""
        local args = chat_args(provider.id, voice_conversation, true, {draft = true, interrupted = interrupted, semantic = opts and opts.semantic})
        local mine = {
            prompt = prompt, norm = normalize(prompt), provider = provider.id, slot = provider.slot,
            conversation = voice_conversation, target_conversation = voice_conversation, session = "",
            text = "", done = false, failed = false, interrupted = interrupted,
        }
        draft = mine
        local function fallback_from_draft(active)
            live = nil
            conversation = active.base_conversation
            refresh_live()
            if not send(active.prompt, true, active.opts) then
                for _, listener in ipairs(answer_listeners) do
                    listener("error", active.base_conversation, "", true, active.voice_generation)
                end
            end
        end
        mine.id = spawn(helper, args, function(line)
            local event = decode(line)
            if not event then return end
            if live and live.draft == mine then
                if event.event == "start" then
                    mine.target_conversation = event.conversation or mine.target_conversation
                    live.conversation = mine.target_conversation
                    if conversation == nil and fact.ai_open then conversation = live.conversation end
                    refresh_live()
                elseif event.event == "delta" then
                    live.text = live.text .. (event.text or "")
                    if live_here() and not marker_prefix(live.text) then text.ai_live = live.text end
                elseif event.event == "needs_tools" or event.event == "error" or event.event == "draft_unsupported" then
                    if live.discard then
                        finish({event = "stopped"})
                    else
                        fallback_from_draft(live)
                    end
                elseif event.event == "done" then
                    mine.session = event.session or mine.session
                    if live.discard then
                        finish({event = "stopped"})
                    elseif has_needs_tools(live.text) then
                        fallback_from_draft(live)
                    else
                        local active = live
                        commit_draft({
                            provider = active.provider, conversation = active.conversation,
                            session = mine.session, prompt = active.prompt, text = active.text, interrupted = mine.interrupted,
                        }, function(cid, committed)
                            if not committed then
                                if live == active then finish({event = "error", message = "Could not save the speculative answer"}) end
                                return
                            end
                            active.draft = nil
                            active.conversation = cid or active.conversation
                            if live == active then finish(event) end
                        end)
                    end
                elseif event.event == "stopped" then
                    finish(event)
                end
                return
            end
            if draft ~= mine then return end
            if event.event == "semantic" then
                mine.decision = event.decision
                if opts and opts.on_semantic then opts.on_semantic(event.decision) end
            elseif event.event == "draft_unsupported" or event.event == "needs_tools" then
                mine.failed = true
                draft = nil
            elseif event.event == "start" then
                mine.target_conversation = event.conversation or mine.target_conversation
            elseif event.event == "delta" then
                mine.text = mine.text .. (event.text or "")
            elseif event.event == "done" then
                if has_needs_tools(mine.text) then
                    mine.failed = true
                    draft = nil
                else
                    mine.done = true
                    mine.session = event.session or ""
                    mine.target_conversation = event.conversation or mine.target_conversation
                end
            elseif event.event == "stopped" or event.event == "error" then
                if opts and opts.on_semantic then opts.on_semantic("error") end
                mine.failed = true
                if draft == mine then draft = nil end
            end
        end, function(_, code)
            if live and live.draft == mine then
                if live.discard then
                    finish({event = "stopped"})
                else
                    fallback_from_draft(live)
                end
            elseif draft == mine and not mine.done then
                draft = nil
            end
        end, {input = prompt})
        return true
    end

    local function open()
        fact.ai_picker = false
        fact.ai_menu_open = false
        fact.ai_open = true
        visibility(true)
        probe(false)
        if fact.ai_ready and ready_for then
            fact.ai_view = 0
            if conversation ~= ready_for then load(ready_for) else seen() end
        else
            seen()
            if is_orca() then
                if conversation == nil and not want_new_chat and home_chat and not live then
                    load(home_chat)
                end
                sync_orca(true)
            end
        end
    end
    local function close()
        local was_open = fact.ai_open
        fact.ai_open = false
        if was_open then visibility(false) end
        fact.ai_picker = false
        fact.ai_menu_open = false
        fact.ai_forget_armed = false
        if conversation and unremembered[conversation] and not (live and live.conversation == conversation) then
            remember(conversation)
        end
    end

    local function new_chat()
        discard_draft()
        leave(nil)
        conversation = nil
        want_new_chat = true
        show_turns({})
        fact.ai_view = 0
        fact.ai_picker = false
        text.ai_prompt = ""
        fact.ai_typed = false
        fail(nil)
        refresh_live()
    end

    local function list_history()
        search_serial = search_serial + 1
        local serial = search_serial
        local args = append_backend({"history", "--limit", "30"})
        fact.ai_searching = text.ai_search ~= ""
        if text.ai_search ~= "" then
            args[#args + 1] = "--query"
            args[#args + 1] = text.ai_search
        end
        run(helper, args, function(out, code)
            if serial ~= search_serial then return end
            local list = code == 0 and decode(out) or {}
            history = {}
            local rows, group = {}, nil
            for _, chat in ipairs(list) do
                if chat.group ~= group then
                    group = chat.group
                    rows[#rows + 1] = {header = true, group = group or "", title = "", when = "", id = ""}
                end
                rows[#rows + 1] = {id = chat.id, title = chat.title or "", when = chat.when or "", slot = chat.slot or 0,
                    voice = chat.voice == true, match = chat.match or "", matched = (chat.match or "") ~= "" and chat.match ~= chat.title,
                    group = group or ""}
                if #rows >= 40 then break end
            end
            history = rows
            model.ai_history = rows
            fact.ai_history_sel = -1
        end)
    end

    local memories = {}
    local function list_memory()
        fact.ai_memory_on = memory_on()
        fact.ai_forget_armed = false
        run(helper, append_backend({"memory", "list", "--json"}), function(out, code)
            local data = code == 0 and decode(out) or {}
            memories = data.memories or {}
            local rows = {}
            for i, m in ipairs(memories) do
                if i > 40 then break end
                local line = m.text or ""
                if #line > MEMORY_CHARS then
                    line = line:sub(1, MEMORY_CHARS):gsub("%s+%S*$", "") .. "…"
                end
                rows[#rows + 1] = {id = m.id, text = line, kind = m.kind or "fact"}
            end
            model.ai_memories = rows
            local state = data.relationship or {}
            if state.source == "orca" then
                text.ai_memory_note = string.format("%d remembered in Orca (%s’s MEMORY.md).", #memories, tostring(state.bot or "Tohru"))
            elseif not fact.ai_memory_on then
                text.ai_memory_note = "Memory is off: chats are kept in history, nothing else is learned."
            elseif (state.conversations or 0) > 0 then
                text.ai_memory_note = string.format("%d remembered from %d chats. Say \"forget that\" in a chat to drop it.", #memories, state.conversations)
            else
                text.ai_memory_note = "Things Tohru learns about you appear here."
            end
        end)
    end

    local function pick(index)
        local row = history[index + 1]
        if not row or row.header then return end
        fact.ai_view = 0
        load(row.id, function(data)
            local provider = index_of(data.provider)
            if provider and providers[provider].signed_in then current = provider; publish_current() end
        end)
    end

    local function choose(index)
        local provider = providers[index + 1]
        if not provider then return end
        if not provider.signed_in then
            current = index + 1
            publish_current()
            fact.ai_picker = false
            return
        end
        discard_draft()
        current = index + 1
        publish_current()
        if provider.backend ~= "orca" and (provider.id or ""):sub(1, 5) ~= "orca:" then settings.choose(provider.id) end
        fact.ai_picker = false
    end

    local function signin(index)
        local provider = providers[index + 1]
        if not provider or provider.can_signin == false then return end
        run(helper, {"signin", provider.id}, function(out, code)
            if code ~= 0 then fail("Could not open a terminal to sign in"); return end
            probe(true)
        end)
    end

    on("assistant_open", function() open() end)
    on("assistant_show_request", function()
        local id = text.ai_show_request or ""
        if id:match("^[0-9a-fA-F%-]+$") then fact.ai_view = 0; load(id) end
    end)
    on("assistant_alert", function(speak)
        local chat_id = text.ai_alert_chat or ""
        local msg = text.ai_alert_text or ""
        if chat_id ~= "" and fact.ai_open and fact.ai_view == 0 and conversation == chat_id and not live then
            load(chat_id)
        else
            fact.ai_ready = true
            fact.ai_ready_slot = fact.ai_slot or 0
            if chat_id ~= "" then ready_for = chat_id end
        end
        for _, listener in ipairs(alert_listeners) do
            listener(chat_id, msg, speak == 1 or speak == 2 or speak == true, speak == 2)
        end
    end)
    on("assistant_close", function() close() end)
    on("assistant_toggle", function() if fact.ai_open then close() else open() end end)
    on("assistant_picker", function()
        if fact.ai_view == 1 and not fact.ai_picker then fact.ai_view = 0 end
        fact.ai_picker = not fact.ai_picker
        if fact.ai_picker then probe(false) end
    end)
    on("assistant_choose", function(index) choose(index) end)
    on("assistant_signin", function(index) signin(index) end)
    on("assistant_memory", function()
        fact.ai_picker = false
        fact.ai_view = 2
        list_memory()
    end)
    on("assistant_memory_forget", function(index)
        local row = model.ai_memories and model.ai_memories[index + 1]
        if not row then return end
        run(helper, append_backend({"memory", "forget", row.id}), function() list_memory() end)
    end)
    on("assistant_memory_clear", function()
        if not fact.ai_forget_armed then
            fact.ai_forget_armed = true
            after(4000, function() fact.ai_forget_armed = false end)
            return
        end
        fact.ai_forget_armed = false
        run(helper, append_backend({"memory", "clear"}), function() list_memory() end)
    end)
    on("assistant_history", function()
        fact.ai_picker = false
        if fact.ai_view ~= 0 then fact.ai_view = 0; seen(); return end
        fact.ai_view = 1
        text.ai_search = ""
        list_history()
    end)
    on("assistant_new", function() new_chat() end)
    on("assistant_menu", function()
        local opening = not fact.ai_menu_open
        fact.ai_open = false
        fact.ai_picker = false
        fact.ai_menu_open = opening
        if opening then probe(false) end
    end)
    on("assistant_menu_close", function() fact.ai_menu_open = false end)
    on("assistant_show_history", function()
        open()
        fact.ai_view = 1
        text.ai_search = ""
        list_history()
    end)
    on("assistant_send", function()
        if live and live.discord and desktop_composing() then
            if desktop_pending then
                fail("A desktop message is already queued while Discord stops; this submission was not sent. New edits remain in the prompt.")
                return
            end
            desktop_pending = {prompt = text.ai_prompt, conversation = conversation}
            interrupt_discord()
            return
        end
        if live and live_here() then
            kill(live.id, "int")
            return
        end
        local prompt = text.ai_prompt
        submit_text(prompt, function()
            if text.ai_prompt == prompt then text.ai_prompt = ""; fact.ai_typed = false end
        end)
    end)
    on("assistant_stop", function() if live then kill(live.id, "int") end end)
    on("assistant_copy", function()
        local last = shown_turns[#shown_turns]
        if not last or last.role ~= "assistant" then return end
        local ok = pcall(run, "wl-copy", {}, nil, {input = last.text, output = false})
        fact.ai_copied = ok
        if ok then after(1500, function() fact.ai_copied = false end) end
    end)
    on("assistant_retry", function()
        for i = #shown_turns, 1, -1 do
            if shown_turns[i].role == "user" then submit_text(shown_turns[i].text); return end
        end
    end)
    on("assistant_pick", function(index) pick(index) end)
    on("assistant_search", function() if fact.ai_view == 1 then list_history() end end)
    on("text:ai_search", function() if fact.ai_view == 1 then list_history() end end)
    on("text:ai_prompt", function(value)
        fact.ai_typed = value ~= nil and value:match("%S") ~= nil
        if fact.ai_typed then interrupt_discord() end
    end)
    on("assistant_move", function(delta)
        if fact.ai_picker then
            local count = #providers
            if count == 0 then return end
            local index = ((fact.ai_current < 0 and 0 or fact.ai_current) + delta) % count
            choose(index)
            fact.ai_picker = true
            return
        end
        local index = fact.ai_history_sel
        repeat index = index + delta until index < 0 or index >= #history or not history[index + 1].header
        if index >= 0 and index < #history then fact.ai_history_sel = index end
    end)
    on("assistant_activate", function()
        if fact.ai_picker then fact.ai_picker = false; return end
        if fact.ai_history_sel >= 0 then pick(fact.ai_history_sel) end
    end)

    last_backend_sig = backend_signature()
    local last_model_sig = model_signature()
    probe(true)
    if is_orca() then sync_orca(true) end

    local function configure()
        local models = model_signature()
        if models ~= last_model_sig then
            last_model_sig = models
            discard_draft()
            probe(true)
        end
        local sig = backend_signature()
        if sig == last_backend_sig then
            if #providers > 0 then settle() end
            return
        end
        last_backend_sig = sig
        discard_draft()
        conversation = nil
        want_new_chat = false
        home_chat = nil
        homes = {}
        seen_chats = {}
        seen_seeded = false
        show_turns({})
        probe(true)
        if is_orca() then sync_orca(true) end
    end

    return {
        configure_discord = function()
            local next_values = discord_config()
            local changed = false
            if discord_previous then
                for _, key in ipairs(DISCORD_KEYS) do
                    if discord_previous[key] ~= next_values[key] then changed = true end
                end
            end
            discord_previous = next_values
            if changed then
                discord_generation = discord_generation + 1
                if discord_poll then kill(discord_poll.id, "int"); discord_poll = nil end
                discord_resetting = true
                local generation = discord_generation
                run("tohru-discord", {"reset-receiver"}, function(_, code)
                    if generation ~= discord_generation then return end
                    discord_resetting = false
                    if code ~= 0 then fail("Discord receiver reset failed; run tohru-discord reset-receiver before enabling reception") end
                end)
            end
            if changed and not is_orca() then
                if pending_commit then pending_commit.cancelled = true end
                discard_draft()
                if live then kill(live.id, "int") end
            end
        end,
        open = open,
        close = close,
        toggle = function() if fact.ai_open then close() else open() end end,
        new_chat = new_chat,
        show_history = function()
            open()
            fact.ai_view = 1
            text.ai_search = ""
            list_history()
        end,
        listening = function(on) fact.ai_listening = on == true end,
        remember = function(id) if id then remember(id) end end,
        choose = choose,
        signin = signin,
        settle = function() if #providers > 0 then settle() end end,
        configure = configure,
        anthropic_event = anthropic_event,
        quick_voice_mode = quick_voice_mode,
        -- Voice: one conversation per spell of conversation mode; answers go to the provider in use.
        ask = function(prompt, voice_conversation, opts, still_current)
            if live or pending_commit or pending_voice_probe then return false, "busy" end
            prompt = (prompt or ""):gsub("^%s+", ""):gsub("%s+$", "")
            if prompt == "" then return false, "empty" end
            if not provider_ready() then
                if not is_orca() then return false, "signin" end
                local signature = backend_signature()
                local capture = opts and opts.capture_id
                local request = {
                    conversation = voice_conversation, generation = opts and opts.voice_generation,
                    capture = capture, settled = capture ~= nil and capture == settled_turn,
                }
                pending_voice_probe = request
                probe(true, function(ok)
                    if pending_voice_probe ~= request then return end
                    pending_voice_probe = nil
                    if signature ~= backend_signature() or (still_current and not still_current()) then
                        finish_voice_probe(request, "stopped", "")
                    elseif ok and not provider_ready() then
                        finish_voice_probe(request, "error", "I can't reach Orca at the moment.")
                    elseif not ok or not send_voice(prompt, voice_conversation, opts, request.settled) then
                        finish_voice_probe(request, "error", "")
                    end
                end)
                return true
            end
            local provider = current and providers[current]
            local interrupted = opts and opts.interrupted or ""
            if not is_orca() and draft and provider and draft.provider == provider.id
                and draft.conversation == voice_conversation
                and draft.interrupted == interrupted
                and draft.norm == normalize(prompt) and not draft.failed and not has_needs_tools(draft.text) then
                local taken = draft
                draft = nil
                fail(nil)
                if taken.done then
                    local pending = {backend = "local"}
                    pending_commit = pending
                    local cid = taken.target_conversation or voice_conversation
                    commit_draft({
                        provider = taken.provider, conversation = cid,
                        session = taken.session, prompt = prompt, text = taken.text, interrupted = taken.interrupted,
                    }, function(saved, committed)
                        if pending_commit == pending then pending_commit = nil end
                        if pending.cancelled then
                            local function cancelled(deleted)
                                if pending.on_done then pending.on_done(deleted and nil or saved, deleted)
                                else
                                    for _, listener in ipairs(answer_listeners) do
                                        listener("stopped", saved, "", true, opts and opts.voice_generation)
                                    end
                                end
                            end
                            if committed and saved then rollback_conversation(saved, cancelled, pending.backend) else cancelled(false) end
                            return
                        end
                        if not committed then
                            for _, listener in ipairs(answer_listeners) do
                                listener("error", cid, "", true, opts and opts.voice_generation)
                            end
                            return
                        end
                        if saved then
                            unremembered[saved] = clock
                            if conversation == saved then load(saved) end
                        end
                        if not fact.ai_open or conversation ~= saved or fact.ai_view ~= 0 then
                            fact.ai_ready = true
                            fact.ai_ready_slot = taken.slot
                            ready_for = saved
                        end
                        for _, listener in ipairs(answer_listeners) do
                            listener("done", saved, taken.text, true, opts and opts.voice_generation, nil, "draft")
                        end
                    end)
                    return true
                end
                conversation = taken.target_conversation or voice_conversation
                live = {
                    id = taken.id, draft = taken, prompt = prompt, opts = opts, voice_generation = opts and opts.voice_generation,
                    base_conversation = voice_conversation,
                    conversation = taken.target_conversation or voice_conversation,
                    slot = taken.slot, text = taken.text, voice = true, provider = taken.provider, path = "draft",
                }
                local turns = {}
                for _, turn in ipairs(shown_turns) do turns[#turns + 1] = turn end
                turns[#turns + 1] = {role = "user", text = prompt, voice = true}
                if conversation or fact.ai_open then show_turns(turns) end
                fact.ai_actions = false
                refresh_live()
                if live_here() and marker_prefix(live.text) then text.ai_live = "" end
                return true, live
            end
            return send_voice(prompt, voice_conversation, opts)
        end,
        draft = start_draft,
        discard_draft = discard_draft,
        settled = function(turn_id)
            settled_turn = turn_id
            if turn_id and pending_voice_probe and pending_voice_probe.capture == turn_id then
                pending_voice_probe.settled = true
            end
            if turn_id and live and live.settle_turn == turn_id and live.id then
                live.settle_turn = nil
                write(live.id, "settled\n")
            end
        end,
        stop = function()
            if pending_voice_probe then
                local request = pending_voice_probe
                pending_voice_probe = nil
                finish_voice_probe(request, "stopped", "")
                return
            end
            if pending_commit then pending_commit.cancelled = true end
            discard_draft()
            if live then kill(live.id, "int") end
        end,
        cancel = function(on_done)
            if pending_voice_probe then
                local request = pending_voice_probe
                pending_voice_probe = nil
                if on_done then on_done(request.conversation, false) end
                return
            end
            if pending_commit then
                pending_commit.cancelled = true
                pending_commit.on_done = on_done
                return
            end
            discard_draft()
            if live then
                live.discard = true
                live.on_discard = on_done
                kill(live.id, "int")
            elseif on_done then
                on_done(conversation, false)
            end
        end,
        rollback = rollback_conversation,
        streaming = function() return live ~= nil or pending_commit ~= nil or pending_voice_probe ~= nil end,
        on_speech = function(listener) speech_listeners[#speech_listeners + 1] = listener end,
        voice_ready = function(chat, request)
            if not is_orca() or not request or request == "" then return end
            run(helper, {"voice-ready", "--conversation", chat, "--request", request})
        end,
        detach_voice = function(request)
            for pid, follower in pairs(followers) do
                if follower.voice_request == request then
                    followers[pid] = nil
                    kill(pid, "int")
                end
            end
            if not is_orca() or not live or not live.voice or live.discard or live.voice_request ~= request then return false end
            local poller = live
            live = nil
            refresh_live()
            kill(poller.id, "int")
            return true
        end,
        on_answer = function(listener) answer_listeners[#answer_listeners + 1] = listener end,
        on_alert = function(listener) alert_listeners[#alert_listeners + 1] = listener end,
        on_visibility = function(listener) visibility_listeners[#visibility_listeners + 1] = listener end,
        show = function(id)
            if is_orca() and homes[id] and home_chat then id = home_chat end
            open(); fact.ai_view = 0; load(id)
        end,
        status = function()
            return {open = fact.ai_open, streaming = live ~= nil, ready = fact.ai_ready, conversation = conversation,
                provider = current and providers[current] and providers[current].id or "",
                backend = is_orca() and "orca" or "local"}
        end,
    }
end
