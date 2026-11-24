-- A stray blow in a fight gives no offense (`AI2rKnowledge_HurtBy`): on
-- level 4 a TCTF trooper (team neutral) fighting a striker, punched by
-- Konoko, keeps fighting the striker; it doesn't turn on her.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/04/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos 146,-105,1050 --script scenarios/friendly_fire.lua

step(20)
local px, py, pz = 146, -105, 1050
teleport(0, px, py, pz)
local cop = place("LoadingBay_Thug_1")
local striker = place("BoothStriker01")
teleport(cop, px, py, pz + 6)
teleport(striker, px + 25, py, pz + 6)
step(60)
assert(contact_of(cop, striker) == "definite", "the trooper is fighting the striker")

-- Konoko punches the trooper in the back.
teleport(cop, px, py, pz + 6)
set_facing(cop, 0)
facing(0)
local hp0 = hp(cop)
punch()
for _ = 1, 40 do step(1) end
print("trooper hp", hp0, "->", hp(cop), "goal", goal_of(cop))
assert(hp(cop) < hp0, "the punch landed")
assert(not goal_of(cop):find("→ 0$"), "the trooper doesn't turn on Konoko: " .. goal_of(cop))
print("ok")
