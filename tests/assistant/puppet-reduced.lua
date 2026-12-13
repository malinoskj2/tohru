_G.fact, _G.text = {}, {}
local tick = nil
_G.every = function(_, f) tick = f; return 1 end
_G.cancel = function() tick = nil end
_G.after = function() end
local art = assert(loadfile("shell/assistant/full-body.luau"))()
local create = assert(loadfile("shell/assistant/puppet.luau"))()

local function fresh(reduced)
    math.randomseed(11)
    local p = create(art)
    p.reduced(reduced)
    p.visible(true)
    return p
end

local blinked = false
local function still(p, n, label)
    for i = 1, n do
        tick()
        local pose, target = p.pose()
        assert(pose == "neutral" and target == "neutral",
            string.format("%s: tick %d moved to %s -> %s", label, i, pose, target))
        assert(fact.ai_dg_tilt == 0, label .. ": head tilted")
        if fact.ai_dg_eye == 0 or fact.ai_dg_eye == 1 then blinked = true end
    end
end

local function speak(p, label)
    p.speaking(true)
    p.sentence("That is wonderful! Does that make sense?")
    for _, v in ipairs({2, 5, 3, 7, 0}) do
        p.mouth(0.7, v)
        tick()
        assert(fact.ai_dg_mouth == v, label .. ": mouth cue " .. v .. " drew " .. tostring(fact.ai_dg_mouth))
    end
    for _ = 1, 8 do p.mouth(0.02) end
    still(p, 120, label .. " speaking")
end

-- Without reduced motion a finished speech settles into a rest posture, so the checks below can fail.
local moving = fresh(false)
moving.speaking(true)
moving.speaking(false)
assert(select(2, moving.pose()) ~= "neutral", "control: speech end should pick a rest posture")
moving.visible(false)

local p = fresh(true)
assert(fact.ai_dg_reduced)
still(p, 48, "shown")

speak(p, "finished")
p.speaking(false)
tick()
assert(fact.ai_dg_mouth == -1, "mouth stayed open after speech end")
still(p, 900, "after speech end")

speak(p, "interrupted")
p.speaking(false, "interrupted")
still(p, 600, "after interruption")

speak(p, "paused")
p.speaking(false, "paused")
still(p, 300, "after pause")

speak(p, "hushed")
p.speaking(false, "interrupted")
p.calm()
still(p, 600, "after hush")

p.hearing(true)
still(p, 60, "hearing")
p.hearing(false)
p.thinking()
still(p, 60, "thinking")
speak(p, "after a turn")
p.speaking(false)
still(p, 600, "after the turn's speech end")

assert(blinked, "she never blinked in reduced motion")
p.visible(false)
assert(tick == nil)
print("Reduced motion keeps the dragon neutral through speech end, interruption, pause and hush, with blinks and mouth cues")
