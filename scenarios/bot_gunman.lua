-- The playthrough bot brawling (src/bot/brawl/) against an elite with a
-- pistol far off and two strikers close: she fights the strikers near her
-- first, rushes the gunman, rolling aside when his gun is ready and aimed
-- at her, gets the gun out of play (picked up, or punishing whoever goes
-- for it), and wins.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos -671,-13,0 --script scenarios/bot_gunman.lua

mission_begin(false)
step(10)
local px, py, pz = pos()
local foes = {}
for k, f in ipairs({
    { "elite_easy_2", 0, 150 },
    { "striker_med_1", -35, 40 },
    { "striker_med_2", 35, 40 },
}) do
    local d = spawn(px + f[2], py + 5, pz + f[3], 180, f[1])
    goals(d)
    team(d, "syndicate")
    foes[k] = d
end
give_weapon(foes[1], "w1_tap")
seed(2)
mission_exec([[
F.start = function()
  C.bot_on()
  C.bot_brawl(1)
  C.bot_fight(300)
end
]])
mission_call("start")
local won, rolls, last = nil, 0, ""
for t = 1, 3600 do
    step(1)
    local a = anim_of(0)
    if a ~= last then
        if a == "KONCOMcrouch_lt" or a == "KONCOMcrouch_rt" then rolls = rolls + 1 end
        last = a
    end
    if hp(0) <= 0 then break end
    if hp(foes[1]) <= 0 and hp(foes[2]) <= 0 and hp(foes[3]) <= 0 then
        won = t
        break
    end
end
print(string.format("%d rolls aside; won after %s ticks, hp %d; her gun %s",
    rolls, tostring(won), hp(0), tostring(weapon(0))))
assert(rolls > 0, "she rolls aside from his aim")
assert(won, "she wins")
print("ok")
