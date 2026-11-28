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
    -- (NET: the net's file, `bot_net`.)
    net = "C.bot_on() C.bot_brawl(1) C.bot_net(" .. string.format("%q", os.getenv("NET") or "") .. ") C.bot_fight(%d)",
}
-- (A fighter's knobs follow its name: "brawl+mode=2+quick=99" sets her
-- brawl's tunables, `bot_knob`.)
local spec = os.getenv("FIGHTER") or "stock"
local name = spec:match("^[^+]+")
local route = assert(fighters[name], "FIGHTER: " .. name .. "?")
for knob, v in spec:gmatch("%+(%w+)=([%d%.%-]+)") do
    route = route:gsub(" C%.bot_fight", string.format(" C.bot_knob(%q, %s) C.bot_fight", knob, v))
end
-- (RECORD: where her brawl's choices go, `bot_record`.)
local record = os.getenv("RECORD")
if record then
    route = route:gsub(" C%.bot_fight", string.format(" C.bot_record(%q) C.bot_fight", record))
end
-- (TEACHER: a net she is taught by, but for her rules' gun actions,
-- `bot_teacher`: the brawl fighter fights as it says, the net fighter's
-- recording takes its labels.)
local teacher = os.getenv("TEACHER")
if teacher then
    route = route:gsub(" C%.bot_fight", string.format(" C.bot_teacher(%q) C.bot_fight", teacher))
end

mission_begin(false)
step(10)
local px, py, pz = pos()
-- (A wave: the foes, all at their places again; `full` their health.
-- With `A.waves` more than 1 they come again as each wave falls, her
-- health as the last left it: what she keeps counts.)
local foes, full, foe_of = {}, 0, {}
local first = true
local function wave()
    full = 0
    for k, f in ipairs(A.foes) do
        -- (A later wave may come from elsewhere: `again`, facing her.)
        local at, facing = f.at, f.facing
        if f.again and not first then
            local mx, _, mz = pos()
            at = f.again
            facing = math.deg(math.atan(mx - at[1], mz - at[2])) % 360
        end
        local d = spawn(at[1], py + 5, at[2], facing, f.class)
        goals(d)
        team(d, "syndicate")
        if f.gun then
            give_weapon(d, f.gun)
        end
        foes[k] = d
        foe_of[d] = k
        log_wounds(d)
        full = full + hp(d)
    end
    first = false
end
wave()
-- (Her own gun: `A.gun`, with `A.clips` clips and `A.cells` cells.)
if A.gun then
    give_weapon(0, A.gun)
    give_ammo(0, A.clips or 0, A.cells or 0)
end
local waves, cleared = A.waves or 1, 0
seed(A.seed)
local hp0 = hp(0)
log_wounds(0)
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
-- (Ticks foes held a gun; her disarms: a pistol or rifle throw; foes
-- arming again, picking up a gun.)
local armed, disarms, last, rearmed = 0, 0, "", 0
local held = {}

-- (Her wounds, summed by kind: "how:blow", "side:back", "foe:2:shot", …;
-- "n:blocked" counts the blows she blocked; "dealt:blow", "dealt:throw":
-- the damage she dealt so, "dealt:n:blow" how many, "dealt:blocked" her
-- blows blocked.)
local hurt = {}
local had_gun, was_lying, last_ammo, was_stowed = false, false, nil, false
local function add(key, n)
    hurt[key] = (hurt[key] or 0) + n
end
local function side(b)
    if not b then
        return "none"
    end
    b = math.abs(b)
    return b <= 45 and "front" or b >= 135 and "back" or "flank"
end
local function note_wounds()
    for _, w in ipairs(wounds(0)) do
        if w.how == "blocked" then
            add("n:blocked", 1)
        end
        local n = w.damage
        if n > 0 then
            local k = w.by and foe_of[w.by] or 0
            add("how:" .. w.how, n)
            add("side:" .. side(w.bearing), n)
            add("foe:" .. k .. ":" .. w.how, n)
            add("doing:" .. w.doing, n)
            if w.why then
                add("why:" .. w.why, n)
                if w.why == "busy" then
                    add("busy:" .. tostring(w.anim), n)
                end
            end
            if w.striking then
                add("striking", n)
            end
            if w.floored then
                add("floored", n)
            end
        end
    end
end

-- (WATCH: a directory to film the round into, `arena.py --watch`: a frame
-- every other tick, the game's camera, and a line a frame of what she was
-- doing — her brawl's last action, her health, the wave; WATCH_FAR: from
-- high up.)
local watch = os.getenv("WATCH")
local film, frame = nil, 0
if watch then
    film = assert(io.open(watch .. "/frames.txt", "w"))
end
local function shoot(t)
    if not film or t % 2 ~= 0 then
        return
    end
    frame = frame + 1
    if os.getenv("WATCH_FAR") then
        -- (From high up behind where she started: the whole fight.)
        local x, y, z = pos()
        cam(x, y + 135, z - 95, x, y, z + 20)
    end
    screenshot(string.format("%s/%05d.png", watch, frame), 960, 540)
    film:write(string.format("%d %d %s %d %d\n", frame, t, bot_action() or "-", math.max(hp(0), 0), cleared + 1))
end

-- (Her swings: each attack clip she starts, and whether it landed — a blow
-- or a blow blocked on any foe — else a whiff: "swing:n", "swing:hit",
-- "swing:blocked", "whiff:n" — "whiff:cut" before its first blow's frame,
-- "whiff:missed" after; a whiff by her action, by how far the
-- nearest foe stood and where.)
local swing, swing_clip, swing_frame = nil, nil, 0
local function nearest()
    local mx, _, mz = pos()
    local best, bd, bb = nil, 1e9, nil
    for _, d in ipairs(foes) do
        if hp(d) > 0 then
            local x, _, z = pos_of(d)
            local dist = math.sqrt((x - mx) ^ 2 + (z - mz) ^ 2)
            if dist < bd then
                local b = math.deg(math.atan(x - mx, z - mz)) - facing_of(0)
                best, bd, bb = d, dist, (b + 180) % 360 - 180
            end
        end
    end
    return best, bd, bb
end
local function swing_done()
    if not swing then
        return
    end
    add("swing:n", 1)
    if swing.hit then
        add("swing:hit", 1)
    elseif swing.blocked then
        add("swing:blocked", 1)
    else
        add("whiff:n", 1)
        add("whiff:" .. (swing.reached and "missed" or "cut"), 1)
        add("whiff:act:" .. swing.action, 1)
        local d = swing.near
        add("whiff:near:" .. (d < 10 and "0-10" or d < 20 and "10-20" or d < 30 and "20-30" or "30+"), 1)
        add("whiff:side:" .. side(swing.bearing), 1)
    end
    swing = nil
end
local function swings()
    local clip, fr, first = attack_of(0)
    if clip and (clip ~= swing_clip or fr < swing_frame) then
        swing_done()
        local _, d, b = nearest()
        swing = { action = bot_action() or "-", near = d, bearing = b }
    elseif not clip then
        swing_done()
    end
    if swing and fr and fr >= first then
        swing.reached = true
    end
    swing_clip, swing_frame = clip, fr or 0
end

local outcome, t = "time", 0
while t < A.ticks * (A.waves or 1) do
    local before = {}
    for k, d in ipairs(foes) do
        local s = state_of(d)
        before[k] = (s == FALLEN_BACK or s == FALLEN_FRONT) and hp(d)
    end
    step(1)
    t = t + 1
    shoot(t)
    swings()
    local a = anim_of(0)
    if a ~= last and (a:find("^KONPISthrow") or a:find("^KONRIFthrow")) and not a:find("_tgt$") then
        disarms = disarms + 1
    end
    last = a
    note_wounds()
    -- (Her own gun: ticks held, rounds in it when she got it, shots fired
    -- — a round gone — and reloads.)
    local _, ammo = weapon(0)
    if ammo then
        add("gun:ticks", 1)
        if not had_gun then
            add("gun:got", 1)
            add("gun:ammo", ammo)
        elseif ammo < last_ammo then
            add("gun:shots", last_ammo - ammo)
        elseif ammo > last_ammo then
            add("gun:reloads", 1)
        end
    end
    -- (Her gun leaving her hand: stowed, let go of empty, or lost —
    -- knocked from it or taken — with rounds in it.)
    local stowed = holster_of(0) ~= nil
    if had_gun and not ammo then
        if stowed and not was_stowed then
            add("gun:stowed", 1)
        elseif not stowed then
            add(last_ammo == 0 and "gun:dropped" or "gun:lost", 1)
        end
    end
    had_gun, last_ammo, was_stowed = ammo ~= nil, ammo, stowed
    -- (Her time lying on the floor, and how many times she went down.)
    local st = state_of(0)
    local lying = st == FALLEN_BACK or st == FALLEN_FRONT
    if lying then
        add("down:ticks", 1)
        if not was_lying then
            add("down:n", 1)
        end
    end
    was_lying = lying
    for _, d in ipairs(foes) do
        for _, w in ipairs(wounds(d)) do
            if w.by == 0 then
                if swing and (w.how == "blow" or w.how == "throw") then
                    swing.hit = true
                elseif swing and w.how == "blocked" then
                    swing.blocked = true
                end
                add("dealt:" .. w.how, w.how == "blocked" and 1 or w.damage)
                if w.how ~= "blocked" then
                    add("dealt:n:" .. w.how, 1)
                end
            end
        end
    end
    for k, d in ipairs(foes) do
        local has = hp(d) > 0 and weapon(d)
        if has then
            armed = armed + 1
            if held[k] == false then
                rearmed = rearmed + 1
            end
        end
        held[k] = has and true or false
        if before[k] then
            floored = floored + math.max(before[k] - math.max(hp(d), 0), 0)
        end
    end
    if hp(0) <= 0 then
        outcome = "lost"
        break
    end
    if left() == 0 then
        cleared = cleared + 1
        if cleared == waves then
            outcome = "won"
            break
        end
        wave()
        held = {}
    end
end
swing_done()
if film then
    film:close()
end
local n, sum = left()
local parts = {}
for key, v in pairs(hurt) do
    parts[#parts + 1] = string.format('"%s": %d', key, v)
end
table.sort(parts)
print(string.format(
    'ARENA {"outcome": "%s", "ticks": %d, "hp": %d, "hp0": %d, '
        .. '"foes_left": %d, "foe_hp_left": %d, "foe_hp": %d, "floored": %d, '
        .. '"armed": %d, "disarms": %d, "rearmed": %d, "waves": %d, "cleared": %d, '
        .. '"hurt": {%s}}',
    outcome, t, math.max(hp(0), 0), hp0, n, sum, full, floored, armed, disarms, rearmed,
    waves, cleared,
    table.concat(parts, ", ")
))
