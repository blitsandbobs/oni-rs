-- #107, projectile alerts (`AI2iKnowledge_UpdateProjectileAlertness`): a
-- Mercury Bow shot (alert radius 50) flying past a soldier's back, 30 to
-- its side, tells it of the shooter, as a strong gunshot. Both soldiers
-- stand out of earshot of the bow (60) and of the shot's impact on the far
-- wall; the second, 120 to the side, is outside the radius and learns
-- nothing.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos 200,8,300 --script scenarios/projectile_alert.lua

step(20)
local px, py, pz = pos()
facing(0)
local function soldier(dz)
    local s = spawn(px + dz, py + 5, pz + 70, 0, "striker_easy_1")
    goals(s)
    watch(s)
    team(s, "syndicate")
    set_hp(s, 2000)
    return s
end
local near, far = soldier(30), soldier(120)
assert(give_weapon(0, "w8_mbo"))
step(40)
assert(contact_of(near, 0) == nil and contact_of(far, 0) == nil, "nothing known yet")
fire(1)
for _ = 1, 90 do
    aim(0, 0)
    step(1)
end
fire(0)
local n, f = contact_of(near, 0), contact_of(far, 0)
print(string.format("near: %s, %s; far: %s", tostring(n), alert_of(near), tostring(f)))
assert(n == "strong" or n == "definite", "the shot passing tells the near soldier of its shooter")
assert(f == nil, "the far one learns nothing")
print("ok")
