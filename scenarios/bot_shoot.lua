-- The playthrough bot shoots (`bot_brawl`, `Shoot`): her pistol in hand, an
-- elite with a pistol far off on the open warehouse floor in her line of
-- fire, she aims at its chest and fires — shots land, though it dodges
-- most — reloads when it is empty, and wins. With no clip to reload it, an
-- empty gun she lets go of (`Drop`) and leaves lying.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos -671,-13,0 --script scenarios/bot_shoot.lua

mission_begin(false)
step(10)
local px, py, pz = pos()
local g = spawn(px, py + 5, pz + 150, 180, "elite_easy_2")
goals(g)
team(g, "syndicate")
give_weapon(g, "w1_tap")
give_weapon(0, "w1_tap")
give_ammo(0, 1)
log_wounds(g)
seed(1)
mission_exec([[
F.start = function()
  C.bot_on()
  C.bot_brawl(1)
  C.bot_fight(300)
end
]])
mission_call("start")
local shots, hits, reloaded, last = 0, 0, false, nil
for _ = 1, 1200 do
    step(1)
    local _, ammo = weapon(0)
    if ammo and last then
        if ammo < last then
            shots = shots + last - ammo
        elseif ammo > last then
            reloaded = true
        end
    end
    last = ammo
    for _, w in ipairs(wounds(g)) do
        if w.by == 0 and w.how == "shot" then
            hits = hits + 1
        end
    end
    if hp(g) <= 0 or hp(0) <= 0 then
        break
    end
end
print(string.format("shots %d, hits %d, reloaded %s, his hp %d, hers %d",
    shots, hits, tostring(reloaded), math.max(hp(g), 0), hp(0)))
assert(shots >= 5, "she fires")
assert(hits >= 3, "her shots land")
assert(reloaded, "she reloads when empty")
assert(hp(g) <= 0 and hp(0) > 0, "and wins")

-- Her pistol emptied, no clips: she drops it and fights on unarmed.
local e = spawn(px, py + 5, pz + 150, 180, "elite_easy_2")
goals(e)
team(e, "syndicate")
give_weapon(e, "w1_tap")
local dropped
for t = 1, 1800 do
    step(1)
    if not weapon(0) and not holster_of(0) then
        dropped = t
        break
    end
end
print("dropped after " .. tostring(dropped))
assert(dropped, "she drops the empty gun")
step(120)
assert(not weapon(0), "and leaves it")
print("ok")
