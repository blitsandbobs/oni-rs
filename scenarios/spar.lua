-- A sparring partner (`spar`: its class's melee AI): it closes in on its
-- opponent, is stopped by its opponent's body (characters can't walk into
-- each other, issue #29), lands hits, and stops once its opponent is dead.
-- (Getting up after a knockdown: `melee_ai.lua`.)
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos 200,8,300 --script scenarios/spar.lua

local function dist(a, b)
    local ax, _, az = pos_of(a); local bx, _, bz = pos_of(b)
    return math.sqrt((ax - bx)^2 + (az - bz)^2)
end

step(20)
local px, py, pz = pos()
-- A passive target on open floor, its back to the sparring partner, which
-- starts 20 units behind it.
local d = spawn(px + 10, py + 5, pz + 4, 0)
local a = spawn(px + 10, py + 5, pz - 16, 0)
step(60)
team(d, "konoko") -- an enemy of the (Syndicate) attacker: friends' blows pass through
spar(a, d)

-- It closes in, never walks through its opponent, and lands hits.
local hp0, closed, closest = hp(d), nil, 99
for t = 1, 600 do
    step(1)
    local r = dist(a, d)
    if r < closest then closest = r end
    if not closed and r < 9 then closed = t end
end
print(string.format("closed in at t=%s, closest %.1f, target hp %d -> %d", tostring(closed), closest, hp0, hp(d)))
assert(closed, "the sparring partner closed in")
assert(closest > 3.0, "it never walked into its opponent's body (closest " .. closest .. ")")
assert(hp(d) < hp0, "it landed hits")

-- Once its opponent is dead it stops attacking.
damage(d, hp(d))
step(120)
assert(dead(d), "its opponent is dead")
local busy = 0
for _ = 1, 120 do
    step(1)
    if anim_of(a):find("comb") then busy = busy + 1 end
end
print("attack ticks after the opponent died: " .. busy)
assert(busy == 0, "it stops fighting a dead opponent")
print("spar ok: closes in, hits, stops when its opponent is dead")
