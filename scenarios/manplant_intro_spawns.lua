-- The manufacturing plant's intro (level 2, `intro`): characters the
-- script spawns stand on the floor from their first tick (their placement is
-- their feet, snapped to the floor: `ONrGameState_NewCharacter`), not
-- dropped from above. S6 (docs/deviations.md): the receptionist is in her
-- chair from the tick she spawns, as the Anniversary Edition's script seats
-- her; the shipped script leaves her standing in the lobby, in view of the
-- outside shot, until the camera cuts inside (--faithful).
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/02/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --script scenarios/manplant_intro_spawns.lua

mission_begin()
-- (The cops: the seated receptionist's feet move as her sitting clip
-- blends in.)
local names = { "partner_cop_1", "partner_cop_2" }
local first = {}
local r
for _ = 1, 200 do
    step(1)
    r = named("Recep")
    if r then
        break
    end
end
assert(r, "the intro spawns the receptionist")
-- Where she is on her first tick: her chair (the env anim's path), or
-- her placement in the lobby.
local rx, _, rz = pos_of(r)
local seated = math.sqrt((rx - 113.5) ^ 2 + (rz + 45.3) ^ 2) < 5
print(string.format("the receptionist's first tick: %s", seated and "in her chair" or "in the lobby"))
if faithful() then
    assert(not seated, "shipped: she stands at her placement")
else
    assert(seated, "fixed: seated as she spawns")
end
for _, n in ipairs(names) do
    local _, y = pos_of(named(n))
    first[n] = y
end
step(10)
for _, n in ipairs(names) do
    local _, y = pos_of(named(n))
    print(string.format("%s: y %.1f then %.1f", n, first[n], y))
    assert(math.abs(y - first[n]) < 0.5, n .. " stands where it spawned, not falling")
end

print("ok")
