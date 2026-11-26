-- The playthrough bot fighting by her own judgement (src/bot/brawl/) jumps
-- in at three strikers on the open warehouse floor and flips over one set
-- to block her (Konoko's jump flip: jump forward, crouch in the air),
-- and wins.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos -671,-13,0 --script scenarios/bot_flip.lua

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
seed(4)
mission_exec([[
F.start = function()
  C.bot_on()
  C.bot_brawl(1)
  C.bot_fight(300)
end
]])
mission_call("start")
local won, flips, jumps, last = nil, 0, 0, ""
for t = 1, 3600 do
    step(1)
    local a = anim_of(0)
    if a ~= last then
        if a == "KONOKOjump_fw_crouch" then flips = flips + 1 end
        if a == "KONOKOjump_fw_start" then jumps = jumps + 1 end
        last = a
    end
    if hp(0) <= 0 then break end
    if hp(foes[1]) <= 0 and hp(foes[2]) <= 0 and hp(foes[3]) <= 0 then
        won = t
        break
    end
end
print(string.format("%d jumps, %d flips; won after %s ticks, hp %d", jumps, flips, tostring(won), hp(0)))
assert(flips > 0, "she flips")
assert(won, "she beats three strikers")
print("ok")
