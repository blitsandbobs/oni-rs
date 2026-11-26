-- The playthrough bot going for guns (src/bot/brawl/, bot_disarm): a thug
-- with a pistol on the open warehouse floor; she runs in, stops to stand
-- in reach (a running throw takes no gun) and takes his pistol with a
-- disarm throw, then beats him.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos -671,-13,0 --script scenarios/bot_disarm.lua

mission_begin(false)
step(10)
local px, py, pz = pos()
local d = spawn(px, py + 5, pz + 80, 180, "thug_wh_2")
goals(d)
team(d, "syndicate")
give_weapon(d, "w1_tap")
seed(1)
mission_exec([[
F.start = function()
  C.bot_on()
  C.bot_brawl(1)
  C.bot_disarm(1)
  C.bot_fight(300)
end
]])
mission_call("start")
local took, won
for t = 1, 1800 do
    step(1)
    if not took and weapon(0) then
        took = t
        assert(anim_of(0):find("^KONPISthrow"), "taken by a disarm throw: " .. anim_of(0))
    end
    if hp(d) <= 0 then won = t break end
    if hp(0) <= 0 then break end
end
print(string.format("took his gun after %s ticks (holding %s); he was down after %s",
    tostring(took), tostring(weapon(0)), tostring(won)))
assert(took, "she takes his gun")
assert(won, "she beats him")
print("ok")
