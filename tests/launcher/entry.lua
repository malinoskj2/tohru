-- Execute the actual private entry with native frontier fixtures, not a parallel factory.
local events,watches={},{}
_G.fact={launcher_visible=false,launcher_closing=false,launcher_outputs_known=false,launcher_output_count=0,["rail.goal.0"]=16,["rail.land.0"]=0,["rail.serial.0"]=0}
_G.text={launcher_outputs="",["screen.0.name"]="DP-1",["screen.1.name"]="DP-2"}
_G.model={}
_G.on=function(name,fn)events[name]=fn end
local timers,timer_id={},0
_G.after=function(ms,fn)assert(ms>0);timer_id=timer_id+1;timers[timer_id]=fn;return timer_id end
_G.cancel=function(id)timers[id]=nil end
local function settle()local due=timers;timers={};for _,fn in pairs(due)do fn()end end
local said
_G.sys={ask=function(name)assert(name=="files.read");return {}end,call=function(name,role,request)if name=="say" then said=role.." "..request end end,watch=function(name,fn)watches[name]=fn;return true end}
-- Native scene entry returns no value. Execute just the chunk.
local function run()
 local loaded={}
 _G.require=function(name)
  if not loaded[name] then loaded[name]=assert(loadfile("shell/launcher/"..name..".luau"))() end
  return loaded[name]
 end
 local chunk=assert(loadfile("shell/launcher/entry.luau"));chunk()
end
run();watches.window({monitor="DP-2"});watches.apps({{id="fixture",name="Fixture",exec="private-marker",categories="Utility",icon=""}})
events.launcher_open();assert(fact.launcher_visible and text.launcher_outputs=="DP-2")
events.launcher_close();assert(not fact.launcher_visible and fact.launcher_closing and text.launcher_outputs=="DP-2")
-- Actual entry recreation preserves the closing ownership flag and role route.
events,watches={},{};run();assert(fact.launcher_closing and text.launcher_outputs=="DP-2")
events.launcher_unmap(fact.launcher_close_token);assert(not fact.launcher_closing and text.launcher_outputs=="")
assert(said=="tohru emit launcher_bar 0","a settled close lowers the bar")
watches.window({monitor="DP-1"});events.launcher_open();events.launcher_close();events.launcher_open();events.launcher_unmap(fact.launcher_close_token)
assert(fact.launcher_visible and not fact.launcher_closing and text.launcher_outputs=="DP-1")
print("Actual launcher entry resolves all modules and retains native close/reopen ownership")
events.launcher_close();local first_token=fact.launcher_close_token
events.launcher_open();events.launcher_close();local second_token=fact.launcher_close_token
events.launcher_unmap(first_token);assert(fact.launcher_closing and text.launcher_outputs~="")
events.launcher_unmap(second_token);assert(not fact.launcher_closing and text.launcher_outputs=="")
print("Actual entry rejects delayed prior-close completion after a newer close")
-- Native removed-role leave can arrive after settled close/reopen. Until the
-- replacement actually gains the keyboard, that event belongs to no open role.
events.launcher_open();events.focus();assert(fact.launcher_focus_armed)
events.launcher_close();events.launcher_unmap(fact.launcher_close_token)
events.launcher_open();events.blur()
assert(fact.launcher_visible and not fact.launcher_focus_armed)
events.blur();events.focus()
assert(fact.launcher_visible and fact.launcher_focus_armed)
-- A focused visible VM reload preserves ownership: real subsequent blur closes.
events,watches={},{};run();assert(fact.launcher_focus_armed)
events.blur();assert(fact.launcher_visible);settle();assert(not fact.launcher_visible and fact.launcher_closing)
local token=fact.launcher_close_token;events.blur();settle();assert(fact.launcher_close_token==token)
-- Focus gained while closed cannot arm a later open.
events.focus();events.launcher_open();events.blur();settle();assert(fact.launcher_visible)
events.focus();events.blur();settle();assert(not fact.launcher_visible)
events.launcher_open();events.focus();events.launcher_open()
assert(fact.launcher_focus_armed)
events.blur();settle();assert(not fact.launcher_visible)
print("Actual entry ignores old-role blur before new focus, retains real blur dismissal and reload ownership")
-- Sway re-focuses a layer that turns from on-demand to exclusive with a leave and an
-- enter in one dispatch, just after the first open gained the keyboard.
events.launcher_close();events.launcher_unmap(fact.launcher_close_token)
events.launcher_open();events.focus();events.blur();events.focus();settle()
assert(fact.launcher_visible and fact.launcher_focus_armed)
-- A real click-away is a blur that no focus follows: it still closes.
events.blur();assert(fact.launcher_visible);settle();assert(not fact.launcher_visible)
-- A blur still settling cannot close the next open.
events.launcher_unmap(fact.launcher_close_token)
events.launcher_open();events.focus();events.blur();events.launcher_close();events.launcher_open();settle()
assert(fact.launcher_visible)
events.focus();events.blur();events.blur();settle();assert(not fact.launcher_visible)
print("Actual entry keeps the launcher through a leave and enter on refocus, and closes on a blur no focus follows")
