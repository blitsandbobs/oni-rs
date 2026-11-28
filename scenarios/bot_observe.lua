-- The playthrough bot's brawl recorded (src/bot/brawl/observe.rs,
-- `bot_record`): a striker straight ahead of her on the open warehouse
-- floor; each line is her action's number and what she saw, which must
-- make sense — full health, the foe ahead and near, walls far.
--
--   cargo run --release -p oni -- \
--     ../generated/oni/levels/01/environment.glb \
--     --character ../generated/oni/common/characters/konoko_body_high/model.glb \
--     --anim ../generated/oni/common/animations/KONOKOrun_lt.glb \
--     --char-pos -671,-13,0 --script scenarios/bot_observe.lua

-- (Where in a line: 1 the action, then what she saw from 2 on.)
local HEALTH, FOE_X, FOE_Z, FOE_DIST, WALLS, GUN = 2, 53, 54, 55, 81, 89
local SIZE, ACTIONS = 94, 32

mission_begin(false)
step(10)
local px, py, pz = pos()
set_facing(0, 0)
local d = spawn(px, py + 5, pz + 30, 180, "striker_easy_1")
goals(d)
team(d, "syndicate")
seed(1)
local path = os.tmpname()
mission_exec(string.format([[
F.start = function()
  C.bot_on()
  C.bot_brawl(1)
  C.bot_record(%q)
  C.bot_fight(300)
end
]], path))
mission_call("start")
step(240)

local lines = {}
for l in io.lines(path) do
    local t = {}
    for x in l:gmatch("%S+") do
        t[#t + 1] = tonumber(x)
    end
    lines[#lines + 1] = t
end
os.remove(path)
print(string.format("%d decisions recorded", #lines))
assert(#lines > 20, "she decides, many times")
for _, t in ipairs(lines) do
    assert(#t == SIZE, "each line: the action and what she saw")
    assert(t[1] >= 0 and t[1] < ACTIONS, "an action of the list")
    for k = 2, SIZE do
        assert(t[k] >= -1.001 and t[k] <= 1.001, "seen within -1..1")
    end
end
local first = lines[1]
print(string.format("first: health %.2f, foe at (%.2f, %.2f) %.2f off; walls %.2f",
    first[HEALTH], first[FOE_X], first[FOE_Z], first[FOE_DIST], first[WALLS]))
assert(first[HEALTH] == 1, "full health at first")
assert(first[FOE_Z] > 0.3 and math.abs(first[FOE_X]) < 0.3, "the foe straight ahead")
assert(first[FOE_DIST] > 0.1 and first[FOE_DIST] < 0.4, "the foe near")
assert(first[WALLS] > 0.9, "open floor ahead")
for k = GUN, SIZE do
    assert(first[k] == 0, "no gun: its numbers nought")
end
print("ok")
