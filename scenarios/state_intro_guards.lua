-- The State Building's intro (level 11, `state_cs_intro`): two security
-- guards confront Konoko; once the cutscene ends they fight. The player's
-- placement puts her on the rogue Konoko team there (as on levels 10, 13,
-- 14 and 18), to whom security guards and the TCTF are hostile; on the
-- Konoko team they'd be neutral and stand idle.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/11/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --script scenarios/state_intro_guards.lua

mission_begin()
local a, b
local ended
for _ = 1, 4000 do
    step(1)
    a, b = a or named("IntroSec1"), b or named("IntroSec2")
    if a and passive_of(a) == false then
        ended = true
        break
    end
end
assert(ended, "the intro ends, its guards no longer passive")
local fighting = {}
for _ = 1, 300 do
    step(1)
    for _, g in ipairs({ a, b }) do
        if alert_of(g) == "combat" then
            fighting[g] = true
        end
    end
end
print(string.format("IntroSec1: %s; IntroSec2: %s", goal_of(a), goal_of(b)))
assert(fighting[a] and fighting[b], "both guards fight Konoko")
print("ok")
