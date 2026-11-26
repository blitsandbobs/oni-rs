-- The playthrough bot fighting by her own judgement (src/bot/brawl/): a
-- striker knocked down in front of her is hit while it lies on the floor
-- (the melee AI waits for it to get up), and she beats it.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos -671,-13,0 --script scenarios/bot_brawl.lua

local FALLEN_BACK, FALLEN_FRONT = 18, 50
local function down(id)
    local s = state_of(id)
    return s == FALLEN_BACK or s == FALLEN_FRONT
end

mission_begin(false)
step(10)
local px, py, pz = pos()
local s = spawn(px, py + 5, pz + 20, 180, "striker_med_1")
goals(s)
team(s, "syndicate")
seed(1)
mission_exec([[
F.start = function()
  C.bot_on()
  C.bot_brawl(1)
  C.bot_fight(300)
end
]])
mission_call("start")
step(30)
knock(s, 79)
local lying, hurt = 0, 0
for _ = 1, 240 do
    local before = hp(s)
    step(1)
    if down(s) then
        lying = lying + 1
        hurt = hurt + math.max(before - hp(s), 0)
    end
end
print(string.format("lay %d ticks, hit for %d while down", lying, hurt))
assert(lying > 0, "knocked down")
assert(hurt > 0, "she hits it while it lies on the floor")
local won
for t = 1, 3600 do
    step(1)
    if hp(s) <= 0 then won = t break end
    if hp(0) <= 0 then break end
end
print(string.format("the striker down after %s more ticks; Konoko's hp %d", tostring(won), hp(0)))
assert(won, "she beats it")
print("ok")
