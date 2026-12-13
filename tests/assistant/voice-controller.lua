package.path = "shell/?.luau;" .. package.path
local encoded = {__concat = function(a) return a end}
local json = {encode = function(value) return setmetatable({value = value}, encoded) end, decode = function(value) return value end}
_G.json = json
local events, spawned, killed, written, timers = {}, {}, {}, {}, {}
_G.fact = {}
_G.text = {}
_G.on = function(name, handler) events[name] = handler end
local ack_timers, expiry_timers = {}, {}
_G.after = function(seconds, f)
    if seconds == 16 then f()
    elseif seconds == 1500 then ack_timers[#ack_timers + 1] = f
    elseif seconds == 2500 then expiry_timers[#expiry_timers + 1] = f
    else timers[#timers + 1] = f end
end
local ticking = {}
_G.every = function(ms, f) ticking[#ticking + 1] = f; return #ticking end
_G.cancel = function(t) ticking[t] = nil end
local helper_killed = {}
_G.kill = function(id, how)
    if type(id) == "string" and id:match("^helper%-") then helper_killed[#helper_killed + 1] = {id, how}
    else killed[#killed + 1] = {id, how} end
end
local diagnostics, presences, prepared = {}, {}, {}
local last_presence
_G.write = function(id, line)
    if line.value.cmd == "diagnostic" then diagnostics[#diagnostics + 1] = line.value
    elseif line.value.cmd == "presence" then
        last_presence = line.value
        presences[#presences + 1] = line.value.visible
    elseif line.value.cmd == "prepare" then prepared[#prepared + 1] = line.value.texts
    else written[#written + 1] = {id = id, message = line.value} end
end
local helpers = {}
_G.spawn = function(command, args, line, exit, how)
    if command == "tohru-assistant" then
        helpers[#helpers + 1] = {command = command, args = args, line = line, exit = exit, how = how}
        return "helper-" .. #helpers
    end
    spawned[#spawned + 1] = {command = command, args = args, line = line, exit = exit, how = how}
    return #spawned
end

local asked, remembered, stopped, listeners, alert_listeners, visibility_listeners = {}, {}, 0, {}, {}, {}
local drafted, discarded, cancelled, rolled_back = {}, 0, 0, {}
local refusing = false
local draft_ok = true
local shown = nil
local assistant = {
    listening = function(on) fact.ai_listening = on end,
    ask = function(prompt, conversation, opts)
        asked[#asked + 1] = {prompt, conversation, opts}
        return not refusing, refusing
    end,
    draft = function(prompt, conversation, opts) drafted[#drafted + 1] = {prompt, conversation, opts}; return draft_ok end,
    discard_draft = function() discarded = discarded + 1 end,
    streaming = function() return refusing == "busy" end,
    stop = function() stopped = stopped + 1 end,
    cancel = function(on_done) cancelled = cancelled + 1; if on_done then on_done(nil, true) end end,
    rollback = function(cid, on_done) rolled_back[#rolled_back + 1] = cid; if on_done then on_done(true) end end,
    remember = function(id) remembered[#remembered + 1] = id end,
    show = function(id) shown = id end,
    on_answer = function(listener) listeners[#listeners + 1] = listener end,
    on_alert = function(listener) alert_listeners[#alert_listeners + 1] = listener end,
    on_visibility = function(listener) visibility_listeners[#visibility_listeners + 1] = listener end,
}
local speech_listener
assistant.on_speech = function(listener) speech_listener = listener end
local puppet = assert(loadfile("shell/assistant/puppet.luau"))()()
local voice = assert(loadfile("shell/assistant/voice.luau"))()(assistant, puppet)
local function settings(values)
    local rows = {}
    for key, value in pairs(values) do rows[key] = {value = value} end
    return rows
end
local function has(list, a, b)
    for i = 1, #list - 1 do if list[i] == a and list[i + 1] == b then return true end end
    return false
end

-- Disabled means no process at all.
voice.configure(settings({["assistant.voice"] = false}))
assert(#spawned == 0 and not voice.running() and not fact.ai_voice_enabled)

-- Enabling starts one service with stdin open and the speech settings.
voice.configure(settings({["assistant.voice"] = true, ["assistant.tts_voicepack"] = "tide", ["assistant.vad_model"] = "/v.onnx", ["assistant.asr_model"] = "/asr"}))
assert(#spawned == 1 and spawned[1].command == "tohru-voice" and spawned[1].how.stdin == "open")
assert(has(spawned[1].args, "--vad-model", "/v.onnx") and has(spawned[1].args, "--asr-model", "/asr") and has(spawned[1].args, "--turn-model", "") and has(spawned[1].args, "--tts-engine", "kokoro") and has(spawned[1].args, "--tts-voicepack", "tide"))
for _, a in ipairs(spawned[1].args) do assert(a ~= "--tts-load-on-conversation") end
local service = spawned[1]
service.line({event = "ready", warning = "speech: assistant.tts_model is not set; using espeak-ng", dragon = "/art"})
-- The sheets are set once the service is ready and drawn unseen for a moment, so they are loaded before she shows.
assert(fact.ai_dg_warm and #timers == 1)
timers[1]()
assert(not fact.ai_dg_warm)
timers = {}
assert(text.ai_voice_error == "speech: assistant.tts_model is not set; using espeak-ng" and fact.ai_voice_failed)
service.line({event = "listening", on = true})
assert(fact.ai_listening)

-- A turn goes to the assistant; its answer is spoken in the same conversation.
service.line({event = "conversation", on = true})
service.line({event = "turn", text = "What time is it", turn_id = "capture-1"})
assert(asked[1][1] == "What time is it" and asked[1][2] == nil and asked[1][3].capture_id == "capture-1")
local settled = {}
assistant.settled = function(turn_id) settled[#settled + 1] = turn_id end
service.line({event = "settled", turn_id = "capture-1"})
assert(#settled == 1 and settled[1] == "capture-1", "the settle signal reaches the turn's helper")
listeners[1]("done", "v1", "Half past two.", true)
assert(written[1].message.cmd == "say" and written[1].message.text == "Half past two." and written[1].message.conversation == "v1")
listeners[1]("done", "c9", "Typed answer", false)
assert(#written == 1)
-- Failures are spoken in Tohru's own words when the helper voiced them, with a short fallback otherwise.
listeners[1]("error", "v1", "I tripped over that model name.", true)
assert(written[#written].message.cmd == "say" and written[#written].message.text == "I tripped over that model name.")
listeners[1]("error", "v1", "", true)
assert(written[#written].message.text == "Sorry, that went wrong on my end.")
table.remove(written); table.remove(written)
service.line({event = "turn", text = "And tomorrow"})
assert(asked[2][2] == "v1")
service.line({event = "speaking", on = true, conversation = "v1"})
assert(fact.ai_dragon_open and fact.ai_speaking and #ticking == 2)
service.line({event = "mouth", level = 0.6, viseme = 5})
assert(fact.ai_mouth == 0.6)
-- In a conversation she stays on screen, listening for the next turn; a click opens what she said.
service.line({event = "speaking", on = false, conversation = "v1"})
assert(fact.ai_mouth == 0 and fact.ai_dragon_open and #timers == 0)
events.assistant_dragon()
assert(shown == "v1" and not fact.ai_dragon_open and ticking[1] and ticking[2] == nil)
service.line({event = "barge"})
assert(stopped == 1)

-- Pausing speech for barge-in closes the mouth and moves her to listening without lingering; resuming talks again.
service.line({event = "conversation", on = true})
service.line({event = "speaking", on = true, conversation = "v1"})
service.line({event = "mouth", level = 0.5, viseme = 3})
service.line({event = "speaking", on = false, paused = true, conversation = "v1"})
assert(not fact.ai_speaking and fact.ai_mouth == 0 and fact.ai_dragon_open and #timers == 0)
local _, target = puppet.pose()
assert(target == "listening")
service.line({event = "speaking", on = true, conversation = "v1"})
_, target = puppet.pose()
assert(fact.ai_speaking and target == "explain")
-- A mouth packet the speaker flushed before a pause, hush or new reply never moves the next utterance.
service.line({event = "mouth", level = 0.6, viseme = 2, utterance = 3})
assert(fact.ai_mouth == 0)
service.line({event = "speaking", on = false, paused = true, conversation = "v1", utterance = 4})
service.line({event = "mouth", level = 0.7, viseme = 1, utterance = 3})
assert(fact.ai_mouth == 0)
service.line({event = "speaking", on = true, conversation = "v1", utterance = 5})
service.line({event = "mouth", level = 0.7, viseme = 1, utterance = 3})
assert(fact.ai_mouth == 0)
service.line({event = "mouth", level = 0.4, viseme = 4, utterance = 5})
assert(fact.ai_mouth == 0.4)
-- Confirming barge leaves her listening/thinking instead of switching to pleased when interrupted speaking ends.
service.line({event = "speaking", on = false, paused = true, conversation = "v1"})
service.line({event = "barge"})
service.line({event = "speaking", on = false, interrupted = true, conversation = "v1"})
_, target = puppet.pose()
assert(target == "listening")

-- Hushing ends her speech at once: the service's speaking-off for the old generation is dropped.
service.line({event = "turn", text = "Read me a story"})
local hushed_generation = asked[#asked][3].voice_generation
service.line({event = "speaking", on = true, generation = hushed_generation, conversation = "v1"})
service.line({event = "mouth", level = 0.7, viseme = 4})
assert(fact.ai_speaking and fact.ai_mouth == 0.7)
events.assistant_hush()
assert(written[#written].message.cmd == "hush")
assert(not fact.ai_speaking and fact.ai_mouth == 0 and fact.ai_dragon_open and #timers == 0)
service.line({event = "mouth", level = 0.7, viseme = 4, generation = hushed_generation})
service.line({event = "mouth", level = 0.7, viseme = 4})
assert(fact.ai_mouth == 0, "a packet the hushed speech flushed late never reopens her mouth")
service.line({event = "speaking", on = false, interrupted = true, generation = hushed_generation, conversation = "v1"})
assert(not fact.ai_speaking)
table.remove(written)

-- Interrupting while thinking cancels the pending answer, swallows its stale reply and sends the replacement turn.
local streaming_now = true
local real_streaming = assistant.streaming
local real_cancel = assistant.cancel
assistant.streaming = function() return streaming_now end
local cancel_cb = nil
assistant.cancel = function(cb) cancelled = cancelled + 1; cancel_cb = cb end
local asked_before, written_before = #asked, #written
service.line({event = "barge", continuation = true})
assert(cancelled == 1)
service.line({event = "turn", text = "Tell me about the history of Rome"})
assert(#asked == asked_before and #written == written_before + 1 and written[#written].message.cmd == "hush")
streaming_now = false
cancel_cb("v1", false)
assert(#written == written_before + 1)
assert(#asked == asked_before + 1 and asked[#asked][1] == "Tell me about the history of Rome")
listeners[1]("done", "v1", "Rome started in 753 BC.", true)
assert(written[#written].message.cmd == "say" and written[#written].message.text == "Rome started in 753 BC.")

-- Barge with spoken progress passes --interrupted context on the next draft/turn.
service.line({event = "barge", spoken = "Rome started in…"})
service.line({event = "draft", text = "Wait what about Greece instead"})
assert(drafted[#drafted][1] == "Wait what about Greece instead" and drafted[#drafted][3].interrupted == "Rome started in…")
service.line({event = "draft_cancel"})
assert(discarded > 0)
service.line({event = "turn", text = "Wait what about Athens instead"})
assert(asked[#asked][1] == "Wait what about Athens instead" and asked[#asked][3].interrupted == "Rome started in…")
-- Unsupported draft notifies tohru-voice so it waits the full silence window.
draft_ok = false
service.line({event = "draft", text = "Tell me another quick fact"})
assert(written[#written].message.cmd == "draft" and written[#written].message.ok == false)
draft_ok = true
assistant.streaming = real_streaming
assistant.cancel = real_cancel

-- The wake word alone gets a short spoken reply, never the same one twice running.
local greetings = {}
for i = 1, 12 do
    service.line({event = "wake"})
    local said = written[#written].message
    assert(said.cmd == "say" and said.text ~= "" and said.text ~= greetings[i - 1])
    greetings[i] = said.text
end
-- A turn the assistant cannot take when signed out is answered aloud; when streaming it queues silently without the busy line.
refusing = "signin"
service.line({event = "turn", text = "Are you there"})
assert(written[#written].message.cmd == "say" and written[#written].message.text:find("sign me in"))
local w_count = #written
refusing = "busy"
service.line({event = "turn", text = "Are you there"})
assert(#written == w_count)
refusing = false
listeners[1]("done", "c9", "Typed answer", false)
assert(asked[#asked][1] == "Are you there")

-- Completed committed sentences stream, final does not repeat the full answer.
service.line({event = "turn", text = "Stream this answer"})
local turn = asked[#asked][3].voice_generation
speech_listener("start", "v1", "", true, turn)
assert(written[#written].message.cmd == "speech_start")
local before_notice_timers = #timers
speech_listener("notice", "v1", "I've queued that for Home.", true, turn)
assert(#timers == before_notice_timers)
assert(written[#written].message.cmd == "speech_end" and written[#written].message.text == "I've queued that for Home.")
local before_answer = #written
speech_listener("delta", "v1", "First sentence. ", true, turn)
assert(#written == before_answer)
listeners[1]("done", "v1", "First sentence. ", true, turn)
assert(#written == before_answer)
-- Slow acknowledgement synthesis is not evidence of idle playback.
for _, tick in pairs(ticking) do tick() end
assert(#written == before_answer)
service.line({event = "speaking", on = true, generation = turn, conversation = "v1"})
service.line({event = "hearing", on = true})
service.line({event = "speaking", on = false, generation = turn, conversation = "v1"})
assert(#written == before_answer)
service.line({event = "hearing", on = false})
assert(written[before_answer + 1].message.cmd == "speech_start")
assert(written[#written].message.cmd == "speech_end")
assert(written[#written].message.text == "First sentence. ")
timers[#timers]() -- finish the hearing transcript linger timer
table.remove(timers)
local count = #written
speech_listener("delta", "v1", "Typed", false, turn)
assert(#written == count)
service.line({event = "barge"})
count = #written
speech_listener("delta", "v1", "Obsolete.", true, turn)
listeners[1]("done", "v1", "Obsolete.", true, turn)
assert(#written == count)
service.line({event = "transcript", text = "Recognized words", final = false})
assert(text.ai_transcript == "Recognized words")

-- The end of a voice conversation hands it to memory and hushes her mid-speech; she lingers, then goes.
service.line({event = "speaking", on = true, conversation = "v1"})
service.line({event = "mouth", level = 0.4, viseme = 2})
service.line({event = "conversation", on = false})
assert(remembered[1] == "v1" and not fact.ai_voice_conversation and fact.ai_dragon_open)
assert(written[#written].message.cmd == "hush" and not fact.ai_speaking and fact.ai_mouth == 0 and #timers == 1)
service.line({event = "speaking", on = false, interrupted = true, generation = turn, conversation = "v1"})
assert(not fact.ai_speaking and #timers == 1)
service.line({event = "speaking", on = true, conversation = "v1"})
timers[1]()
assert(fact.ai_dragon_open)
service.line({event = "speaking", on = false, conversation = "v1"})
timers[2]()
assert(not fact.ai_dragon_open)
timers = {}

-- The sheets load from the service's folder once it is ready, and unload when voice is turned off.
assert(text.ai_dg_body_src == "/art/body.webp" and text.ai_dg_heart_src == "/art/heart.png" and fact.ai_dg_ready)

-- Speech settings change in place; loading on conversation is passed through.
voice.configure(settings({["assistant.voice"] = true, ["assistant.tts_voicepack"] = "af_heart", ["assistant.vad_model"] = "/v.onnx", ["assistant.asr_model"] = "/asr", ["assistant.tts_load_on_conversation"] = true}))
assert(#spawned == 1 and written[#written].message.cmd == "tts" and written[#written].message.voicepack == "af_heart")
assert(written[#written].message.load_on_conversation == true)

-- Disabling stops it completely and clears the mic dot; a late exit does not restart it.
voice.configure(settings({["assistant.voice"] = false}))
assert(#killed == 1 and killed[1][1] == 1 and killed[1][2] == "term" and not fact.ai_listening and not voice.running())
assert(text.ai_dg_body_src == "" and not fact.ai_dg_ready)
service.exit(nil, 0)
assert(#spawned == 1 and #timers == 0)

-- A crash restarts it after a pause; missing models (exit 3) do not.
voice.configure(settings({["assistant.voice"] = true, ["assistant.tts_load_on_conversation"] = true}))
assert(#spawned == 2 and has(spawned[2].args, "--vad-model", "") and has(spawned[2].args, "--asr-model", "") and spawned[2].args[#spawned[2].args] == "--tts-load-on-conversation")
spawned[2].exit(nil, 1)
assert(#timers == 1)
timers[1]()
assert(#spawned == 3)
spawned[3].line({event = "error", message = "voice models missing"})
spawned[3].exit(nil, 3)
assert(#timers == 1 and text.ai_voice_error == "voice models missing" and fact.ai_voice_failed)
-- Changing how the wake word is heard restarts the service; the spotter is only asked for with kws.
assert(has(spawned[3].args, "--wake", "asr"))
voice.configure(settings({["assistant.voice"] = true, ["assistant.voice_wake"] = "kws", ["assistant.kws_model"] = "/k"}))
assert(#spawned == 4 and has(spawned[4].args, "--wake", "kws") and has(spawned[4].args, "--kws-model", "/k"))
local kills = #killed
voice.configure(settings({["assistant.voice"] = true, ["assistant.voice_wake"] = "asr"}))
assert(#killed == kills + 1 and #spawned == 5 and has(spawned[5].args, "--wake", "asr"))
-- Motion preferences apply live without restarting the microphone/model service.
local starts = #spawned
voice.configure(settings({["assistant.voice"] = true, ["assistant.voice_wake"] = "asr", ["assistant.reduced_motion"] = true}))
assert(#spawned == starts and fact.ai_dg_reduced)
voice.configure(settings({["assistant.voice"] = true, ["assistant.voice_wake"] = "asr", ["assistant.reduced_motion"] = false}))
assert(#spawned == starts and not fact.ai_dg_reduced)

-- Proactive alerts speak only when --speak is set and neither locked nor in DND.
local before_alert = #written
alert_listeners[1]("4f71ebb6-db33-43e9-af8f-e5bc79a11077", "Silent update", false)
assert(#written == before_alert)
fact.notices_dnd = true
alert_listeners[1]("4f71ebb6-db33-43e9-af8f-e5bc79a11077", "Suppressed by DND", true)
assert(#written == before_alert)
fact.notices_dnd = false
fact.ai_voice_paused = true
alert_listeners[1]("4f71ebb6-db33-43e9-af8f-e5bc79a11077", "Suppressed while locked", true)
assert(#written == before_alert)
fact.ai_voice_paused = false
alert_listeners[1]("4f71ebb6-db33-43e9-af8f-e5bc79a11077", "Your overnight task finished.", true)
assert(#written == before_alert + 2 and written[#written].message.cmd == "speech_end"
    and written[#written].message.text == "Your overnight task finished."
    and written[#written-1].message.cmd == "speech_start"
    and written[#written].message.generation == written[#written-1].message.generation
    and written[#written-1].message.conversation == "4f71ebb6-db33-43e9-af8f-e5bc79a11077")

-- A stale Orca provider fact cannot mislabel another refusal as an outage.
refusing = "other"
fact.ai_can_signin = false
spawned[5].line({event = "turn", text = "Hello"})
assert(written[#written].message.text == "Sorry, that went wrong on my end.")
refusing = false
fact.ai_can_signin = true

print("Voice service gating, turns, spoken answers, barge-in, memory hand-off, proactive alerts, reduced motion, settings and restarts passed")
-- Repeated identical transcript text gets its own linger lifetime.
local current_service = spawned[#spawned]
current_service.line({event="transcript", text="Repeat this", final=true})
local old_caption_timer = timers[#timers]
current_service.line({event="transcript", text="Repeat this", final=true})
old_caption_timer()
assert(text.ai_transcript == "Repeat this")
timers[#timers]()
assert(text.ai_transcript == "")
-- Retired process callbacks cannot restore captions after a restart.
service.line({event="transcript",text="Old process",final=false})
assert(text.ai_transcript == "")
-- A stale terminal callback still releases the queued replacement turn.
local real_stream = assistant.streaming
assistant.streaming = function() return false end
current_service.line({event="turn",text="Start old answer"})
local old_generation = asked[#asked][3].voice_generation
assistant.streaming = function() return true end
current_service.line({event="barge"})
current_service.line({event="turn",text="Replacement answer"})
local count_asked = #asked
assistant.streaming = function() return false end
listeners[1]("stopped","v1","obsolete",true,old_generation)
assert(#asked == count_asked+1 and asked[#asked][1] == "Replacement answer")
assistant.streaming = real_stream

print("Voice service gating, turns, spoken answers, barge-in, memory hand-off, settings and restarts passed")

-- A backend without deltas still delivers its full final answer exactly once.
current_service.line({event="turn",text="Ask Orca"})
local final_generation = asked[#asked][3].voice_generation
local ready_origins = {}
assistant.voice_ready = function(chat, request) ready_origins[#ready_origins + 1] = {chat, request} end
speech_listener("start","orca-chat","",true,final_generation, "")
assert(#ready_origins == 0, "a queued receipt is not yet an admitted desktop origin")
speech_listener("origin","orca-chat","orca:canonical",true,final_generation,"orca:queued")
assert(#ready_origins == 1 and ready_origins[1][2] == "orca:queued")
assert(diagnostics[#diagnostics].stage == "assistant_origin" and diagnostics[#diagnostics].canonical_request == "orca:canonical")
listeners[1]("done","orca-chat","The bot finished successfully.",true,final_generation)
assert(written[#written].message.cmd=="speech_end" and written[#written].message.text=="The bot finished successfully.")
local final_count = #written
events.assistant_hush()
speech_listener("delta","orca-chat","Obsolete.",true,final_generation)
assert(#written==final_count+1 and written[#written].message.cmd=="hush")
-- Busy turns hold proactive speech until they end rather than interrupting or invalidating their generation.
assistant.streaming=function() return true end
final_count=#written
alert_listeners[1]("orca-chat","Wait for the current answer",true)
alert_listeners[1]("orca-chat","And then this one",true)
assert(#written==final_count)
timers[#timers]()
assert(#written==final_count)
assistant.streaming=real_stream
fact.ai_voice_conversation=true
timers[#timers]()
assert(#written==final_count)
fact.ai_voice_conversation=false
timers[#timers]()
assert(#written==final_count+2 and written[#written].message.text=="Wait for the current answer")
timers[#timers]()
assert(#written==final_count+4 and written[#written].message.text=="And then this one")
-- Do Not Disturb drops held speech instead of saving it for later.
assistant.streaming=function() return true end
final_count=#written
alert_listeners[1]("orca-chat","Held then hushed",true)
assistant.streaming=real_stream
fact.notices_dnd=true
timers[#timers]()
fact.notices_dnd=false
assert(#written==final_count)
alert_listeners[1]("orca-chat","Spoken straight away",true)
assert(#written==final_count+2 and written[#written].message.text=="Spoken straight away")
print("Cross-feature final-only replies, alert generations and held alerts passed")

-- An analyzed continuation uses the current visible voice origin, without opening a popup.
refusing = false
fact.ai_voice_paused, fact.notices_dnd, fact.ai_speaking, fact.ai_listening = false, false, false, false
current_service.line({event="turn", text="Inspect in the background"})
local background_generation = asked[#asked][3].voice_generation
speech_listener("start", "voice-origin-chat", "", true, background_generation, "orca:spoken-request")
listeners[1]("done", "voice-origin-chat", "I will inspect it.", true, background_generation)
fact.ai_dragon_open = true
local popup_shown = shown
local function background_result(id, visible, chat, request)
    fact.ai_dragon_open = visible
    text.ai_voice_result_chat = chat or "voice-origin-chat"
    text.ai_voice_result_request = request or "orca:spoken-request"
    text.ai_voice_result_completion = id
    text.ai_voice_result_text = "The analyzed result."
    events.assistant_voice_result()
end
local before_result = #written
current_service.line({event="listening", on=true}) -- the microphone stays open between utterances
background_result("final-summary", true)
assert(#written == before_result + 2 and written[#written].message.cmd == "speech_end")
background_result("final-summary", true)
assert(#written == before_result + 2)
background_result("hidden-summary", false)
background_result("hidden-summary", true)
background_result("foreign-summary", true, "other-chat")
assert(#written == before_result + 2 and shown == popup_shown)
assistant.status = function() return {open=true, conversation="another-popup-chat"} end
background_result("other-popup-summary", true)
assert(#written == before_result + 2)
assistant.status = nil
current_service.line({event="hearing", on=true})
background_result("capturing-summary", true)
assert(#written == before_result + 2)
current_service.line({event="hearing", on=false})
background_result("capturing-summary", true)
assert(#written == before_result + 2) -- rejected during speech, never replayed afterward
background_result("idle-listening-summary", true)
assert(#written == before_result + 4)
events.assistant_hush()
before_result = #written
background_result("interrupted-summary", true)
assert(#written == before_result)
speech_listener("start", "voice-origin-chat", "", true, nil, "orca:new-request")
speech_listener("start", "typed-chat", "", false)
background_result("typed-superseded", true, nil, "orca:new-request")
assert(#written == before_result + 1) -- only the preceding voice stream start
print("Visible, hidden, duplicate, cross-chat and interrupted background delivery passed")

-- Explicit task speech is independent of final-only answer streaming. It retires
-- the poller, never the Orca task, and the microphone can remain open.
local detached = {}
local registered = {}
assistant.voice_ready = function(chat, request)
    assert(written[#written].message.cmd == "speech_start")
    registered[#registered+1] = {chat, request}
end
local retired_pollers = {}
assistant.detach_voice = function(request)
    if retired_pollers[request] then return false end
    retired_pollers[request] = true
    detached[#detached+1] = request
    return true
end
fact.ai_voice_paused, fact.notices_dnd, fact.ai_speaking, fact.ai_listening = false, false, false, true
fact.ai_dragon_open = true
current_service.line({event="turn", text="Create an independent workspace"})
speech_listener("start", "task-chat", "", true, asked[#asked][3].voice_generation, "task-request")
assert(registered[#registered][1] == "task-chat" and registered[#registered][2] == "task-request")
local function task_update(kind, sequence, message, task_request)
    text.ai_voice_task_chat, text.ai_voice_task_request = "task-chat", task_request or "task-request"
    text.ai_voice_task_id, text.ai_voice_task_sequence = "workspace", tostring(sequence)
    text.ai_voice_task_kind, text.ai_voice_task_text = kind, message
    events.assistant_voice_task()
end
task_update("ack", 1, "I'll create that workspace now.")
assert(detached[#detached] == "task-request")
assert(written[#written].message.cmd == "speech_end" and written[#written].message.text == "I'll create that workspace now.")
local ack_generation = written[#written].message.generation
assert(written[#written - 1].message.cmd == "speech_start" and written[#written - 1].message.background == true)
assert(diagnostics[#diagnostics].stage == "task_update" and diagnostics[#diagnostics].request == "task-request")
local after_ack = #written
task_update("ack", 1, "Replay")
assert(#written == after_ack)
current_service.line({event="speaking", on=true, generation=ack_generation, conversation="task-chat"})
task_update("progress", 2, "The workspace exists; the agent is starting.")
current_service.line({event="speaking", on=false, generation=ack_generation})
ticking[1]()
assert(written[#written].message.text == "The workspace exists; the agent is starting.")
local progress_generation = written[#written].message.generation
current_service.line({event="speaking", on=true, generation=progress_generation})
task_update("done", 3, "The agent session is attached and verified.")
assert(written[#written].message.text == "The agent session is attached and verified.")
local completion_generation = written[#written].message.generation
current_service.line({event="speaking", on=false, generation=progress_generation})
assert(completion_generation ~= progress_generation)
current_service.line({event="turn", text="Another question while that task finishes"})
local after_new_turn = #written
task_update("done", 4, "Late replay")
assert(#written == after_new_turn)
current_service.line({event="speaking", on=true, generation=completion_generation})
assert(not fact.ai_speaking)
speech_listener("start", "task-chat", "", true, asked[#asked][3].voice_generation, "next-task-request")
fact.ai_dragon_open = true
task_update("ack", 1, "I'll check it now.", "next-task-request")
events.assistant_dragon()
local hidden_count = #written
task_update("progress", 2, "Hidden progress", "next-task-request")
assert(#written == hidden_count and not fact.ai_dragon_open)
assert(diagnostics[#diagnostics].stage == "task_update_dropped" and diagnostics[#diagnostics].reason == "hidden")
fact.ai_dragon_open = true
current_service.line({event="hearing", on=true})
task_update("progress", 3, "Owner has the floor", "next-task-request")
assert(diagnostics[#diagnostics].stage == "task_update_dropped" and diagnostics[#diagnostics].reason == "hearing")
current_service.line({event="hearing", on=false})
-- Durable task acceptance must release foreground continuation even when speech
-- is ineligible. This is a work-state transition, not permission to play audio.
speech_listener("start", "task-chat", "", true, nil, "hidden-accepted-request")
local pending_poll_request = "hidden-accepted-request"
assistant.detach_voice = function(request)
    if request ~= pending_poll_request then return false end
    pending_poll_request = nil
    return true
end
fact.ai_dragon_open = false
local hidden_accept_before = #written
task_update("ack", 1, "Accepted but hidden", "hidden-accepted-request")
assert(written[hidden_accept_before + 1] and written[hidden_accept_before + 1].message.cmd == "task_accepted", "hidden admission must release foreground thinking before the speech gate")
assert(written[#written].message.cmd == "hush")
assert(diagnostics[#diagnostics].reason == "hidden")
fact.ai_dragon_open = true
speech_listener("start", "task-chat", "", true, nil, "hearing-accepted-request")
pending_poll_request = "hearing-accepted-request"
current_service.line({event="hearing", on=true})
local hearing_accept_before = #written
task_update("ack", 1, "Accepted while owner speaks", "hearing-accepted-request")
assert(written[hearing_accept_before + 1].message.cmd == "task_accepted")
assert(#written == hearing_accept_before + 2 and written[#written].message.cmd == "hush")
assert(diagnostics[#diagnostics].reason == "hearing")
current_service.line({event="hearing", on=false})
speech_listener("start", "task-chat", "", true, nil, "new-question-request")
pending_poll_request = "new-question-request"
local stale_ack_before = #written
task_update("ack", 1, "Stale accepted event", "hearing-accepted-request")
assert(#written == stale_ack_before and pending_poll_request == "new-question-request", "late admission must not retire a new owner poller")
-- A completed follow-up can queue before the acceptance event arrives. Retire
-- old authority first, drain once, and do not play the old ack over the new turn.
for _, visible in ipairs({false, true}) do
    local request = visible and "visible-queued-request" or "hidden-queued-request"
    local poller_busy = true
    assistant.streaming = function() return poller_busy end
    assistant.detach_voice = function(candidate)
        if candidate ~= request or not poller_busy then return false end
        poller_busy = false
        return true
    end
    speech_listener("start", "task-chat", "", true, nil, request)
    fact.ai_dragon_open = visible
    local queued_before, release_before = #asked, #written
    current_service.line({event="turn", text="Follow up before acknowledgement", turn_id="capture-queued"})
    assert(#asked == queued_before)
    task_update("ack", 1, "An obsolete acknowledgement", request)
    assert(#asked == queued_before + 1 and asked[#asked][1] == "Follow up before acknowledgement")
    assert(asked[#asked][3].capture_id == "capture-queued")
    assert(written[release_before + 1].message.cmd == "task_accepted")
    assert(written[release_before + 2].message.cmd == "hush")
    assert(#written == release_before + 2 and diagnostics[#diagnostics].stage == "assistant_request")
    local submitted = #asked
    task_update("ack", 1, "Replayed obsolete acknowledgement", request)
    assert(#asked == submitted and #written == release_before + 2)
end
assistant.streaming = real_stream
fact.ai_dragon_open = true
-- A capture onset that never becomes a turn (a VAD blip) stops task audio but
-- keeps the voice origin, so a background launch's ack and readiness still speak.
assistant.detach_voice = function() return false end
assistant.voice_ready = function() end
speech_listener("origin", "task-chat", "orca:blip-canonical", true, nil, "blip-request")
current_service.line({event="hearing", on=true})
current_service.line({event="hearing", on=false})
task_update("ack", 1, "I have accepted that work.", "blip-request")
assert(diagnostics[#diagnostics].stage == "task_update", diagnostics[#diagnostics].reason)
assert(written[#written].message.cmd == "speech_end" and written[#written].message.text == "I have accepted that work.")
local blip_ack = written[#written].message.generation
current_service.line({event="speaking", on=true, generation=blip_ack, conversation="task-chat"})
local before_blip = #written
current_service.line({event="hearing", on=true})
assert(#written == before_blip + 1 and written[#written].message.cmd == "hush")
task_update("progress", 2, "Recorded while the owner has the floor.", "blip-request")
assert(diagnostics[#diagnostics].stage == "task_update_dropped" and diagnostics[#diagnostics].reason == "hearing")
current_service.line({event="hearing", on=false})
current_service.line({event="speaking", on=false, generation=blip_ack})
ticking[1]()
assert(written[#written].message.cmd == "hush", "a progress muted during capture is never replayed")
task_update("progress", 3, "The background worker is ready.", "blip-request")
assert(diagnostics[#diagnostics].stage == "task_update", diagnostics[#diagnostics].reason)
assert(written[#written].message.cmd == "speech_end" and written[#written].message.text == "The background worker is ready.")
-- A spoken turn may be a quick exchange Home never sees: the running task keeps its
-- completion, and only Home's next owner turn retires it.
current_service.line({event="turn", text="How is it going?"})
local after_committed = #written
task_update("done", 4, "It finished while we talked.", "blip-request")
assert(diagnostics[#diagnostics].stage == "task_update", diagnostics[#diagnostics].reason)
assert(written[#written].message.cmd == "speech_end" and written[#written].message.text == "It finished while we talked.")
speech_listener("origin", "task-chat", "orca:next-canonical", true, nil, "next-owner-request")
after_committed = #written
task_update("done", 5, "Superseded completion", "blip-request")
assert(#written == after_committed and diagnostics[#diagnostics].reason == "origin_mismatch")
print("Task updates: a capture blip keeps the origin; the next ack and progress speak")

-- Home's reply to a followed turn waits for the floor, then speaks once.
speech_listener("origin", "task-chat", "orca:follow-canonical", true, nil, "follow-request")
fact.ai_dragon_open, fact.ai_speaking = true, true
local before_follow, timers_before = #written, #timers
speech_listener("follow_result", "task-chat", "The build passed.", true, nil, "follow-request", nil, "follow:follow-request")
assert(#written == before_follow and #timers == timers_before + 1, "a followed reply never talks over speech")
speech_listener("follow_result", "task-chat", "An older reply.", true, nil, "older-request", nil, "follow:older-request")
assert(#written == before_follow and diagnostics[#diagnostics].reason == "origin_mismatch")
fact.ai_speaking = false
timers[#timers]()
assert(written[#written].message.cmd == "speech_end" and written[#written].message.text == "The build passed.")
assert(diagnostics[#diagnostics].stage == "follow_speech")
before_follow = #written
speech_listener("follow_result", "task-chat", "The build passed.", true, nil, "follow-request", nil, "follow:follow-request")
assert(#written == before_follow and diagnostics[#diagnostics].reason == "duplicate")
speech_listener("follow_result", "task-chat", "Stale reply.", true, nil, "older-request", nil, "follow:older-request")
assert(#written == before_follow and diagnostics[#diagnostics].reason == "origin_mismatch")
print("Followed Home replies: held behind speech, spoken once, stale origins dropped")
print("Task updates: prompt acknowledgement, microphone open, progress, completion priority, replay, follow-up input and hide passed")

-- Switching backends invalidates old audio and never reuses a local conversation ID.
local before_switch = #spawned
voice.configure(settings({["assistant.voice"]=true, ["assistant.backend"]="orca"}))
assert(#spawned==before_switch and written[#written].message.cmd=="end")
current_service.line({event="turn",text="A fresh Orca conversation"})
assert(asked[#asked][2]==nil)
final_count=#written
listeners[1]("done","local-old","Old local reply.",true,final_generation)
assert(#written==final_count)


-- The service hears when she comes onto the screen, by dragon or popup, once per change.
local function arg(list, name)
    for i = 1, #list - 1 do if list[i] == name then return list[i + 1] end end
end
local profiled = {["assistant.voice"] = true, ["assistant.voice_profiles.high.enabled"] = true,
    ["assistant.voice_profiles.high.python"] = "/gpu/bin/python3", ["assistant.voice_profiles.vram_threshold_percent"] = 40,
    ["assistant.voice_profiles.low.precision"] = "int8"}
local before_profiles = #spawned
voice.configure(settings(profiled))
assert(#spawned == before_profiles + 1, "enabling the high profile restarts the service")
local profile_args = spawned[#spawned].args
local encoded_profiles = arg(profile_args, "--profiles").value
assert(encoded_profiles.high.enabled == true and encoded_profiles.high.python == "/gpu/bin/python3")
assert(encoded_profiles.vram_threshold_percent == 40 and encoded_profiles.low.precision == "int8")
assert(arg(profile_args, "--source") == "")
voice.configure(settings(profiled))
assert(#spawned == before_profiles + 1, "unchanged profiles keep the running service")
local profile_service = spawned[#spawned]
presences = {}
fact.ai_open = false
profile_service.line({event = "conversation", on = true})
assert(#presences == 1 and presences[1] == true)
profile_service.line({event = "speaking", on = true})
assert(#presences == 1, "a second reason to stay visible sends nothing")
fact.ai_open = true
visibility_listeners[1](true)
assert(#presences == 1)
events.assistant_dragon()
assert(#presences == 1, "the open popup keeps her present after the dragon hides")
fact.ai_open = false
visibility_listeners[1](false)
assert(#presences == 2 and presences[2] == false)
fact.ai_open = true
visibility_listeners[1](true)
assert(#presences == 3 and presences[3] == true)
-- A restarted service is told at once that she is already visible.
profiled["assistant.voice_profiles.high.tts_speaker"] = "Vivian"
voice.configure(settings(profiled))
assert(#spawned == before_profiles + 2 and presences[#presences] == true)
fact.ai_open = false
visibility_listeners[1](false)
print("Voice profile settings and presence passed")

-- Needs You waits out the model load while hidden and commits one speech job using that worker.
local alert_service = spawned[#spawned]
local function warm_alert(message)
    local before = #written
    alert_listeners[1]("orca-chat", message, true, true)
    local request = written[#written].message
    assert(#written == before + 1 and request.cmd == "prepare_alert" and not fact.ai_dragon_open)
    return request.token
end
local function prepared_alert(token, worker)
    alert_service.line({event = "alert_prepared", token = token, worker = worker})
end
local function finish_alert(token, worker, message)
    local before = #written
    prepared_alert(token, worker)
    assert(fact.ai_dragon_open and last_presence.visible and last_presence.load_high == false)
    local start, finish = written[before + 1].message, written[before + 2].message
    assert(#written == before + 2 and start.cmd == "speech_start" and start.alert_worker == (worker or 0))
    assert(finish.cmd == "speech_end" and finish.text == message and finish.generation == start.generation)
    prepared_alert(token, worker)
    assert(#written == before + 2, "duplicate readiness never speaks again")
    alert_service.line({event = "speaking", on = true, generation = start.generation, conversation = "orca-chat"})
    alert_service.line({event = "speaking", on = false, generation = start.generation})
    events.assistant_dragon()
    assert(not fact.ai_dragon_open)
end
finish_alert(warm_alert("Ready to review"), 17, "Ready to review")
finish_alert(warm_alert("CPU fallback"), nil, "CPU fallback")

for _, cancel_warming in ipairs({
    function() fact.notices_dnd = true; voice.dnd(); fact.notices_dnd = false end,
    function() events.assistant_hush() end,
    function()
        alert_service.line({event = "hearing", on = true})
        alert_service.line({event = "hearing", on = false})
    end,
}) do
    local token = warm_alert("Retired alert")
    local before = #written
    cancel_warming()
    assert(written[before + 1].message.cmd == "cancel_alert")
    assert(written[before + 1].message.token == token)
    local cancelled = #written
    prepared_alert(token, 17)
    assert(#written == cancelled and not fact.ai_dragon_open)
end
local token = warm_alert("A turn took the floor")
local before_busy = #written
assistant.streaming = function() return true end
prepared_alert(token, 17)
assistant.streaming = real_stream
assert(#written == before_busy and not fact.ai_dragon_open)
print("Needs You waits offscreen, speaks once with the prepared profile or low, and ignores stale readiness")

local pending_alert = warm_alert("Still synthesizing")
prepared_alert(pending_alert, 17)
local retired_generation = written[#written].message.generation
assert(fact.ai_dragon_open and not fact.ai_speaking)
profiled["assistant.tts_speed"] = 90
voice.configure(settings(profiled))
assert(spawned[#spawned] == alert_service and written[#written].message.cmd == "tts")
assert(not fact.ai_dragon_open and last_presence.visible == false, "hide releases the prepared worker")
alert_service.line({event = "speaking", on = true, generation = retired_generation})
prepared_alert(pending_alert, 17)
assert(not fact.ai_dragon_open and not fact.ai_speaking, "retired output cannot reopen the dragon")
finish_alert(warm_alert("Next alert"), 18, "Next alert")

local offscreen = warm_alert("Still loading")
profiled["assistant.tts_speed"] = 91
voice.configure(settings(profiled))
assert(written[#written - 1].message.cmd == "cancel_alert" and written[#written - 1].message.token == offscreen)
prepared_alert(offscreen, 18)
assert(not fact.ai_dragon_open)
finish_alert(warm_alert("After settings change"), nil, "After settings change")
print("Needs You settings changes retire pending synthesis and offscreen warmup")

-- Right-clicking her while summoned ends the conversation at once: the service is told to hush and end,
-- she leaves without lingering, and nothing opens. Right-clicking when she is not shown does nothing.
local dismiss_service = spawned[#spawned]
dismiss_service.line({event = "conversation", on = true})
dismiss_service.line({event = "transcript", text = "Tohru, what's the weather"})
dismiss_service.line({event = "turn", text = "what's the weather"})
local dismiss_turn = asked[#asked][3].voice_generation
dismiss_service.line({event = "speaking", on = true, conversation = "d1"})
dismiss_service.line({event = "mouth", level = 0.7, viseme = 2})
assert(fact.ai_dragon_open and fact.ai_speaking and fact.ai_voice_conversation)
shown = nil
timers = {}
local before_dismiss, discarded_before = #written, discarded
events.assistant_dismiss()
assert(#written == before_dismiss + 2)
assert(written[before_dismiss + 1].message.cmd == "hush" and written[before_dismiss + 2].message.cmd == "end")
assert(not fact.ai_dragon_open and not fact.ai_speaking and fact.ai_mouth == 0 and not fact.ai_voice_conversation)
assert(text.ai_transcript == "" and shown == nil and #timers == 0 and discarded == discarded_before + 1)
local _, dismissed_target = puppet.pose()
assert(dismissed_target ~= "explain")
-- The answer still in flight for the dismissed turn is no longer spoken.
local after_dismiss = #written
speech_listener("delta", "d1", "It's sunny.", true, dismiss_turn)
speech_listener("done", "d1", "It's sunny.", true, dismiss_turn)
assert(#written == after_dismiss, "a dismissed turn's answer is not spoken")
-- The service then reports the conversation over; she stays hidden.
dismiss_service.line({event = "conversation", on = false})
dismiss_service.line({event = "speaking", on = false, interrupted = true, conversation = "d1"})
assert(not fact.ai_dragon_open)
for _, timer in ipairs(timers) do timer() end
assert(not fact.ai_dragon_open)
local idle_written = #written
events.assistant_dismiss()
assert(#written == idle_written, "a right-click with her hidden sends nothing")
print("Right-click dismiss passed")

-- Acknowledgements are written by a small model, drafted while the owner is still talking:
-- a "now" line plays as the turn starts, a "late" one only when no answer has started by the
-- deadline, "none" never. A changed request drops its draft. The answer streams in behind it.
do
    local busy, asks = false, {}
    local speech
    local stub = {
        listening = function() end, discard_draft = function() end, remember = function() end, stop = function() end,
        ask = function(prompt, conversation, opts) asks[#asks + 1] = opts; busy = true; return true end,
        streaming = function() return busy end,
        on_answer = function() end,
    }
    stub.on_speech = function(listener) speech = listener end
    fact.ai_dragon_open, fact.ai_voice_paused, fact.notices_dnd, fact.ai_speaking = true, false, false, false
    local acking = assert(loadfile("shell/assistant/voice.luau"))()(stub, puppet)
    acking.configure(settings({["assistant.voice"] = true, ["assistant.persona_file"] = "/p.md"}))
    local me = #spawned
    local proc = spawned[me]
    proc.line({event = "ready"})
    local function mine()
        local out = {}
        for _, w in ipairs(written) do if w.id == me then out[#out + 1] = w.message end end
        return out
    end
    local function ack_helper()
        local job = helpers[#helpers]
        assert(job.command == "tohru-assistant" and job.args[1] == "ack" and has(job.args, "--persona-file", "/p.md"))
        return job
    end
    local function decision(at, stage)
        for i = #diagnostics, 1, -1 do if diagnostics[i].stage == "ack_decision" then return diagnostics[i] end end
    end
    assert(#prepared == 0, "no stock lines are prepared")
    proc.line({event = "conversation", on = true})

    -- A draft whose request changed is cancelled before the turn.
    proc.line({event = "ack_draft", text = "Fix the calendar", token = "a0"})
    local stale = ack_helper()
    assert(stale.how.input.value.text == "Fix the calendar")
    local kills = #helper_killed
    proc.line({event = "ack_cancel", token = "a0"})
    assert(#helper_killed == kills + 1 and helper_killed[#helper_killed][1] == "helper-" .. #helpers and helper_killed[#helper_killed][2] == "int")

    proc.line({event = "ack_draft", text = "Fix the calendar rail", token = "a1"})
    local drafted_ack = ack_helper()
    drafted_ack.line({event = "ack", when = "now", text = "I'll look at the calendar rail."})
    assert(prepared[#prepared][1] == "I'll look at the calendar rail.", "the drafted line is synthesized ahead")
    local started = #helpers
    proc.line({event = "turn", text = "Fix the calendar rail", turn_id = "t1", ack = "a1"})
    assert(#helpers == started, "a matching draft is used, not redrafted")
    local out = mine()
    local generation = asks[#asks].voice_generation
    assert(out[#out - 1].cmd == "speech_start" and out[#out - 1].path == "ack" and out[#out - 1].turn_id == "t1")
    assert(out[#out].cmd == "speech_end" and out[#out].text == "I'll look at the calendar rail.", "a now line plays at once")
    assert(decision().when == "now" and decision().speculative == true)
    local count = #out
    speech("start", "home-chat", "", true, generation, "", "home")
    speech("delta", "home-chat", "I'm on", true, generation)
    assert(#mine() == count, "the answer waits behind the acknowledgement")
    proc.line({event = "speaking", on = true, generation = generation})
    proc.line({event = "speaking", on = false, generation = generation})
    out = mine()
    assert(out[count + 1].cmd == "speech_start" and out[count + 1].path == "home" and out[count + 1].turn_id == "t1")
    assert(out[count + 2].cmd == "speech_delta" and out[count + 2].text == "I'm on")
    speech("delta", "home-chat", " it now.", true, generation)
    assert(mine()[count + 3].cmd == "speech_delta" and mine()[count + 3].text == " it now.", "later text streams straight through")
    busy = false
    speech("done", "home-chat", "I'm on it now.", true, generation)
    assert(mine()[count + 4].cmd == "speech_end" and mine()[count + 4].text == nil)

    -- A turn without a matching draft drafts one from the final words; "none" says nothing.
    proc.line({event = "turn", text = "Thanks", turn_id = "t2"})
    local fresh = ack_helper()
    assert(fresh.how.input.value.text == "Thanks")
    count = #mine()
    fresh.line({event = "ack", when = "none", text = ""})
    ack_timers[#ack_timers]()
    assert(#mine() == count and decision().when == "none" and decision().speculative == false)
    busy = false
    speech("done", "home-chat", "Any time.", true, asks[#asks].voice_generation)

    -- A late line waits for the deadline and is skipped when the answer has already started.
    proc.line({event = "ack_draft", text = "What's the time", token = "a2"})
    ack_helper().line({event = "ack", when = "late", text = "Let me see."})
    proc.line({event = "turn", text = "What's the time", turn_id = "t3", ack = "a2"})
    generation = asks[#asks].voice_generation
    count = #mine()
    assert(count == #mine(), "a late line does not play at once")
    speech("start", "home-chat", "", true, generation, "", "quick")
    speech("delta", "home-chat", "Half past two.", true, generation)
    count = #mine()
    ack_timers[#ack_timers]()
    assert(#mine() == count, "an answer already under way is not acknowledged")
    busy = false
    speech("done", "home-chat", "Half past two.", true, generation)

    proc.line({event = "ack_draft", text = "Tell me about Rome", token = "a3"})
    local slow = ack_helper()
    proc.line({event = "turn", text = "Tell me about Rome", turn_id = "t4", ack = "a3"})
    speech("start", "home-chat", "", true, asks[#asks].voice_generation, "", "quick")
    count = #mine()
    ack_timers[#ack_timers]()
    assert(#mine() == count, "an undecided draft says nothing at the deadline")
    slow.line({event = "ack", when = "late", text = "Hmm, where to begin."})
    out = mine()
    assert(out[#out - 1].path == "ack" and out[#out].text == "Hmm, where to begin.", "a late line that arrives after the deadline still covers the wait")
    busy = false
    speech("done", "home-chat", "Rome began as a village.", true, asks[#asks].voice_generation)

    -- A line that misses its window is dropped and its helper stopped.
    proc.line({event = "turn", text = "Check the build", turn_id = "t5"})
    local tardy = ack_helper()
    local tardy_id = "helper-" .. #helpers
    speech("start", "home-chat", "", true, asks[#asks].voice_generation, "", "home")
    kills = #helper_killed
    expiry_timers[#expiry_timers]()
    assert(#helper_killed == kills + 1 and helper_killed[#helper_killed][1] == tardy_id, "an expired line's helper is stopped")
    assert(decision().when == "expired")
    count = #mine()
    tardy.line({event = "ack", when = "now", text = "I'll check the build."})
    ack_timers[#ack_timers]()
    assert(#mine() == count, "an expired line is never spoken")
    busy = false
    speech("done", "home-chat", "The build passed.", true, asks[#asks].voice_generation)

    -- A claimed helper still running is stopped by a barge, the next turn, and voice turning off;
    -- its late result reports nothing.
    proc.line({event = "turn", text = "Merge the branch", turn_id = "t6"})
    local claimed_id = "helper-" .. #helpers
    local claimed = ack_helper()
    kills = #helper_killed
    proc.line({event = "barge", continuation = false})
    assert(#helper_killed == kills + 1 and helper_killed[#helper_killed][1] == claimed_id, "a barge stops the claimed helper")
    local reports = #diagnostics
    claimed.line({event = "ack", when = "now", text = "Merging it now."})
    assert(#diagnostics == reports, "a retired helper's result is ignored")
    busy = false

    proc.line({event = "turn", text = "Open the settings", turn_id = "t7"})
    claimed_id = "helper-" .. #helpers
    kills = #helper_killed
    proc.line({event = "turn", text = "Open the launcher", turn_id = "t8"})
    assert(helper_killed[kills + 1][1] == claimed_id, "the next turn stops the previous turn's helper")
    claimed_id = "helper-" .. #helpers
    kills = #helper_killed
    acking.configure(settings({["assistant.voice"] = false}))
    local stopped_claimed = false
    for i = kills + 1, #helper_killed do if helper_killed[i][1] == claimed_id then stopped_claimed = true end end
    assert(stopped_claimed, "turning voice off stops the claimed helper")
    busy = false
    print("Acknowledgements: model-written, drafted ahead, now/late/none, expiry, retirement, answer streams behind passed")
end

-- Drive the actual controller and voice together with a delayed providers helper.
do
    local online = {{id = "orca:Tohru", name = "Tohru", slot = 0, signed_in = true, model = "Orca bot", backend = "orca", can_signin = false}}
    local offline = {{id = "orca:Tohru", name = "Tohru", slot = 0, signed_in = false, model = "Orca offline", backend = "orca", can_signin = false}}
    local probe_reply
    local chats = {}
    local logs = {}
    _G.log = function(message) logs[#logs + 1] = message end
    local spawn_fixture = spawn
    _G.model = {}
    _G.spawn = function(command, args, line, exit, how)
        if command == "tohru-assistant" and args[1] == "chat" then
            chats[#chats + 1] = {line = line, prompt = how.input, args = args}
        end
        return spawn_fixture(command, args, line, exit, how)
    end
    _G.run = function(_, args, done)
        if args[1] == "providers" then
            assert(not probe_reply, "voice should join the probe already in flight")
            probe_reply = done
        elseif args[1] == "sync" then
            done({online = false}, 0)
        elseif args[1] == "show" then
            done({id = args[2], turns = {}}, 0)
        end
    end
    local function reply(providers, code)
        local done = assert(probe_reply)
        probe_reply = nil
        done(providers, code or 0)
    end
    local backend = settings({["assistant.voice"] = true, ["assistant.backend"] = "orca"})
    local controller = assert(loadfile("shell/assistant/controller.luau"))()({
        provider = function() return "codex" end,
        value = function(key) return backend[key] and backend[key].value end,
    })
    local routed_voice = assert(loadfile("shell/assistant/voice.luau"))()(controller, puppet)
    routed_voice.configure(backend)
    local proc = spawned[#spawned]
    reply(offline)

    local spoken_before = #written
    proc.line({event = "turn", text = "Is Orca ready yet?"})
    assert(probe_reply and #written == spoken_before and #chats == 0)
    reply(offline)
    assert(#written == spoken_before + 1 and written[#written].message.text == "I can't reach Orca at the moment.")

    proc.line({event = "turn", text = "Did the probe fail?"})
    reply(nil, 1)
    assert(written[#written].message.text == "Sorry, that went wrong on my end.")

    proc.line({event = "turn", text = "Read my calendar"})
    proc.line({event = "barge", continuation = true})
    proc.line({event = "turn", text = "Read my messages instead"})
    spoken_before = #written
    reply(online)
    assert(#written == spoken_before and #chats == 1 and chats[1].prompt == "Read my messages instead")
    proc.line({event = "turn", text = "And today's reminders"})
    assert(not probe_reply and #chats == 1 and #written == spoken_before)
    chats[1].line({event = "done", conversation = "home"})
    assert(#chats == 2 and chats[2].prompt == "And today's reminders")

    chats[2].line({event = "start", conversation = "voice-thread"})
    chats[2].line({event = "done"})
    controller.show("popup-thread")
    assert(controller.status().conversation == "popup-thread")
    backend["assistant.models.codex.effort"] = {value = "high"}
    controller.configure()
    reply(offline)

    proc.line({event = "turn", text = "Read the work calendar"})
    proc.line({event = "barge", continuation = true})
    proc.line({event = "turn", text = "Read the personal calendar instead"})
    assert(probe_reply and #chats == 2)
    reply(online)
    assert(#chats == 3 and chats[3].prompt == "Read the personal calendar instead")
    assert(not has(chats[3].args, "--conversation", "popup-thread"), "replacement was sent to the popup chat")
    assert(has(chats[3].args, "--conversation", "voice-thread"), "replacement must stay in its voice chat")

    for _ = 1, 2 do chats[3].line({event = "anthropic_api", connection_failed = true}) end
    assert(controller.quick_voice_mode() == "desktop")
    chats[3].line({event = "anthropic_api", connected = true})
    chats[3].line({event = "anthropic_api", connection_failed = true})
    assert(controller.quick_voice_mode() == "desktop")
    chats[3].line({event = "anthropic_api", disabled = "credits or billing blocked the request"})
    chats[3].line({event = "anthropic_api", disabled = "credits or billing blocked the request"})
    assert(controller.quick_voice_mode() == "cli" and #logs == 1 and logs[1]:find("billing", 1, true))
    chats[3].line({event = "done"})
    proc.line({event = "ack_draft", text = "Check the build", token = "latched"})
    local ack = helpers[#helpers]
    assert(ack.args[1] == "ack" and has(ack.args, "--quick-voice-mode", "cli"))
    proc.line({event = "turn", text = "Check the build", ack_token = "latched"})
    assert(#chats == 4 and has(chats[4].args, "--quick-voice-mode", "cli"))

    local restarted = assert(loadfile("shell/assistant/controller.luau"))()({
        provider = function() return "codex" end,
        value = function(key) return backend[key] and backend[key].value end,
    })
    assert(restarted.quick_voice_mode() == "desktop")
    for _ = 1, 3 do restarted.anthropic_event({event = "anthropic_api", connection_failed = true}) end
    assert(restarted.quick_voice_mode() == "cli" and #logs == 2 and logs[2]:find("repeated connection failures", 1, true))
end
