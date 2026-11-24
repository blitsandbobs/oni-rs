-- Moves gated by level (TRAM `firstLevel`, `TRrCollection_Lookup`): the
-- running throw from behind needs its victim clip, KONCOMrun_throw_bk_tgt,
-- which comes at level 9. A throw's own clip isn't gated (the throw search,
-- `TRrCollection_Lookup_Range`, skips no level): only its victim's is.
-- Running up to a dummy's back and punching: on level 09, it is a throw.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/09/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos 1098.75,1140,-985.40 --script scenarios/throw_level_09.lua

local RUN_THROW_BEHIND_PUNCH = 111
local yaw = 331.6 -- Konoko's start facing (degrees)

step(20)
local px, py, pz = pos()
local dx, dz = math.sin(math.rad(yaw)), math.cos(math.rad(yaw))
-- A dummy 45 units ahead, facing the way Konoko does (its back to her).
local d = spawn(px + dx * 45, py + 5, pz + dz * 45, yaw)
step(60)
set_facing(0, yaw)
input(true, false)
local punched, threw = false, false
for _ = 1, 200 do
  local x, _, z = pos()
  local fx, _, fz = pos_of(d)
  if not punched and math.sqrt((fx - x)^2 + (fz - z)^2) < 13 then punch(); punched = true end
  step(1)
  if anim_type() == RUN_THROW_BEHIND_PUNCH then threw = true break end
end
input(false, false)
print("level 09: punched", punched, "me", anim(), "dummy", anim_of(d))
assert(punched, "Konoko ran up to the dummy")
assert(threw, "the running throw from behind, from level 9")
print("ok")
