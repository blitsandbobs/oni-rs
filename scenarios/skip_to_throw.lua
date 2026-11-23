-- `--exec scripting/skip_to_throw.lua` (play straight into level 1's throw
-- lesson): the mission begun, the script run, Konoko is at the throw room's
-- door with every control hers; walking in starts the lesson, and a throw
-- moves it on.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos 200,8,300 --script scenarios/skip_to_throw.lua

local function showing(m)
    for _, x in ipairs(mission_info().messages) do
        if x == m then return true end
    end
    return false
end
local function wait_for(cond, max)
    for t = 1, max do
        step(1)
        if cond() then return t end
    end
    return nil
end

step(5)
mission_begin()
local f = assert(io.open("scripting/skip_to_throw.lua"))
mission_exec(f:read("a"))
f:close()
assert(mission_call("start"), "the script has a start")
step(10)
local x, _, z = pos()
print(string.format("konoko at %.0f %.0f", x, z))
assert(math.abs(x + 805) < 3 and math.abs(z + 608) < 3, "at the throw room's door (flag 7024)")
assert(showing("goto_throw"), "told to go and throw")
local d = named("dum_train_throw")
assert(d, "the throw drone is there")

-- Into the room: the lesson.
teleport(0, -746, -296, -575)
local took = wait_for(function() return showing("c01_50_41") end, 1200)
print("throw lesson after", took)
assert(took, "walking in starts the throw lesson")
for _ = 1, 30 do if not dialog() then break end step(40) end

local thrown
for _ = 1, 6 do
    local dx, dy, dz = pos_of(d)
    teleport(0, dx, dy + 2, dz - 6)
    set_facing(d, 180)
    facing(0)
    step(5)
    input(true, false) step(2) punch() step(30) input(false, false) step(30)
    if not showing("c01_50_41") then thrown = true break end
end
print("throw:", thrown)
assert(thrown, "a throw moves the lesson on")
print("skip_to_throw ok")
