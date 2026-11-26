-- The playthrough bot's net fighting (`bot_net`, crates/oni-net): the net
-- trained to fight as her brawl does (arena/nets/imitation.txt) picks her
-- actions against a striker on the open warehouse floor, and she beats it.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos -671,-13,0 --script scenarios/bot_net.lua

mission_begin(false)
step(10)
local px, py, pz = pos()
local s = spawn(px, py + 5, pz + 40, 180, "striker_med_1")
goals(s)
team(s, "syndicate")
seed(1)
mission_exec([[
F.start = function()
  C.bot_on()
  C.bot_brawl(1)
  C.bot_net("arena/nets/imitation.txt")
  C.bot_fight(300)
end
]])
mission_call("start")
local won
for t = 1, 2400 do
    step(1)
    if hp(0) <= 0 then break end
    if hp(s) <= 0 then
        won = t
        break
    end
end
print(string.format("won after %s ticks, hp %d", tostring(won), hp(0)))
assert(won, "the net beats the striker")
assert(hp(0) > 100, "with health to spare")
print("ok")
