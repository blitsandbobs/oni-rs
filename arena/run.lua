-- One arena round (arena/arena.py runs many): the foes in ARENA (a Lua
-- table, made by arena.py) come for Konoko, driven by the fighter FIGHTER
-- names, until she wins, dies or the time runs out. Prints one line,
-- "ARENA {json}": the round's outcome.

local A = load(assert(os.getenv("ARENA"), "ARENA: the round, as Lua"))()

-- The fighters under test: the route each runs for her.
local fighters = {
    stock = "C.bot_on() C.bot_fight(%d)",
    tactics = "C.bot_on() C.bot_tactics(1) C.bot_fight(%d)",
    brawl = "C.bot_on() C.bot_brawl(1) C.bot_fight(%d)",
    disarm = "C.bot_on() C.bot_brawl(1) C.bot_disarm(1) C.bot_fight(%d)",
}
local name = os.getenv("FIGHTER") or "stock"
local route = assert(fighters[name], "FIGHTER: " .. name .. "?")

mission_begin(false)
step(10)
local px, py, pz = pos()
local foes, full = {}, 0
for _, f in ipairs(A.foes) do
    local d = spawn(f.at[1], py + 5, f.at[2], f.facing, f.class)
    goals(d)
    team(d, "syndicate")
    if f.gun then
        give_weapon(d, f.gun)
    end
    foes[#foes + 1] = d
    full = full + hp(d)
end
seed(A.seed)
local hp0 = hp(0)
mission_exec("F.start = function() " .. string.format(route, A.reach) .. " end")
mission_call("start")

local function left()
    local n, sum = 0, 0
    for _, d in ipairs(foes) do
        if hp(d) > 0 then
            n, sum = n + 1, sum + hp(d)
        end
    end
    return n, sum
end

-- (Damage done to foes lying on the floor.)
local FALLEN_BACK, FALLEN_FRONT = 18, 50
local floored = 0
-- (Ticks foes held a gun; her disarms: a pistol or rifle throw.)
local armed, disarms, last = 0, 0, ""

local outcome, t = "time", 0
while t < A.ticks do
    local before = {}
    for k, d in ipairs(foes) do
        local s = state_of(d)
        before[k] = (s == FALLEN_BACK or s == FALLEN_FRONT) and hp(d)
    end
    step(1)
    t = t + 1
    local a = anim_of(0)
    if a ~= last and (a:find("^KONPISthrow") or a:find("^KONRIFthrow")) and not a:find("_tgt$") then
        disarms = disarms + 1
    end
    last = a
    for k, d in ipairs(foes) do
        if hp(d) > 0 and weapon(d) then
            armed = armed + 1
        end
        if before[k] then
            floored = floored + math.max(before[k] - math.max(hp(d), 0), 0)
        end
    end
    if hp(0) <= 0 then
        outcome = "lost"
        break
    end
    if left() == 0 then
        outcome = "won"
        break
    end
end
local n, sum = left()
print(string.format(
    'ARENA {"outcome": "%s", "ticks": %d, "hp": %d, "hp0": %d, '
        .. '"foes_left": %d, "foe_hp_left": %d, "foe_hp": %d, "floored": %d, '
        .. '"armed": %d, "disarms": %d}',
    outcome, t, math.max(hp(0), 0), hp0, n, sum, full, floored, armed, disarms
))
