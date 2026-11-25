-- The playthrough bot (world/bot.rs) fights: a route's `bot_fight` sends
-- Konoko after a hard ninja with the melee AI at its sharpest (every attack
-- noticed, dodged or blocked when it can be); she wins, well clear of dying.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos 200,8,300 --script scenarios/bot_fight.lua

mission_begin(false)
step(20)
local px, py, pz = pos()
local d = spawn(px + 10, py + 5, pz + 60, 180, "ninja_hard_1")
goals(d)
watch(d)
team(d, "syndicate")
mission_exec([[
F.start = function()
  C.bot_on()
  C.bot_fight(200)
end
]])
mission_call("start")
local won
for t = 1, 3600 do
    step(1)
    if hp(d) <= 0 then won = t break end
    if hp(0) <= 0 then break end
end
print(string.format("the ninja down after %s ticks; Konoko's hp %d", tostring(won), hp(0)))
assert(won, "the bot beats a hard ninja")
assert(hp(0) >= 100, "with half her health or more")
print("ok")
