-- The playthrough bot's tactics (src/bot/tactics.rs) against three easy
-- strikers on the open warehouse floor: she turns to the one about to hit
-- her, and to one standing while hers is down, and wins with health to
-- spare. (arena/ measures it over many rounds.)
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos -671,-13,0 --script scenarios/bot_tactics.lua

mission_begin(false)
step(10)
local px, py, pz = pos()
local foes = {}
for k, at in ipairs({ { -50, 60 }, { 0, 75 }, { 50, 60 } }) do
    local d = spawn(px + at[1], py + 5, pz + at[2], 180, "striker_easy_1")
    goals(d)
    team(d, "syndicate")
    foes[k] = d
end
seed(3)
mission_exec([[
F.start = function()
  C.bot_on()
  C.bot_tactics(1)
  C.bot_fight(300)
end
]])
mission_call("start")
local won
for t = 1, 3600 do
    step(1)
    if hp(0) <= 0 then break end
    if hp(foes[1]) <= 0 and hp(foes[2]) <= 0 and hp(foes[3]) <= 0 then
        won = t
        break
    end
end
print(string.format("three strikers down after %s ticks; Konoko's hp %d", tostring(won), hp(0)))
assert(won, "the bot beats three strikers")
assert(hp(0) >= 50, "with a quarter of her health or more")
print("ok")
