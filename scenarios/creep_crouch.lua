-- An AI in creep mode holds crouch standing still, as moving
-- (`AI2rExecutor_Update`): level 10's Shinatama, whose patrol only sets
-- creep (`shin_crouch`), crouches from the start — for her class, sitting
-- in her chair — and the intro keeps her so (passive, `ai2_setmovementmode
-- creep`) until her scene.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/10/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos 0,0,0 --script scenarios/creep_crouch.lua

mission_begin(true)
step(1)
local shin = named("ShinShin")
assert(shin, "Shinatama is here")
local function sitting() return string.find(anim_of(shin), "^SHINATsit") ~= nil end
step(60)
print("at the start:", anim_of(shin), goal_of(shin))
assert(sitting(), "she sits from the start")
-- After the intro (its film stands her up a moment, then she sits again).
step(900)
print("after the intro:", anim_of(shin), goal_of(shin))
assert(sitting(), "and sits once it is over")
print("ok")
