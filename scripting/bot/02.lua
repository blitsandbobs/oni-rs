-- The playthrough bot's route for level 2, the manufacturing plant
-- (src/bot/): from the start or a save point, console by console as the
-- objective arrow leads, fighting whoever comes. Each stage begins at a
-- save point and runs on into the next.
--
--   oni ../generated/oni/levels/02/environment.glb --play --mission \
--     [--save-point N] --exec scripting/bot/02.lua

local stages = {}

-- Where each stage begins (its save point's place), for a run begun there
-- with no save to restore.
local starts = {
    [2] = { -590, -1, 85 },
    [3] = { -650, 44, -405 },
    [4] = { -279, -76, 230 },
}

-- Save point 1: the lobby, after the ambush (the intro saves it).
stages[1] = function()
    C.bot_fight(150) -- the ambush's strikers, the tech thugs
    C.bot_use(1) -- door_1: doors 19 and 3
    -- (Door 11 opens once two of the hall's guards are down — `Chase`;
    -- they come at the bait_1 volume, past door 19.)
    C.bot_goto(-314, -1, -208, 10) -- bait_1: a comguy and a thug
    C.bot_fight(200)
    C.bot_goto(-590, -1, 85, 10) -- past door 11: save point 2
end

-- Save point 2: past door 11, in the hall to console 3.
stages[2] = function()
    C.bot_use(3) -- door_2: door 23 open, console 4 on
    C.bot_fight(150)
    C.bot_use(4) -- door_3: objective 2
    C.bot_fight(150)
    -- (Up the stairs to the long catwalk, then straight along it to door
    -- 23: the paths turn off it into the handrail by the stairs.)
    C.bot_goto(38, 44, 259)
    C.bot_drop(38, 44, -325)
    -- (And through door 23 by hand: from here the paths turn back too.)
    C.bot_drop(36, 44, -362)
    C.bot_press("action")
    C.bot_drop(35, 44, -388) -- flag 128: on to flag 54
    C.bot_fight(150)
    C.bot_goto(54, 15)
    C.bot_fight(150)
    C.bot_goto(-644, 44, -458, 10) -- lowthug_1: objective 3
    C.bot_goto(-650, 44, -399, 8) -- save point 3
end

-- Save point 3: up by the guard room. Console 6 (downstairs, by the laser
-- grid) turns console 5 on; 5 opens the hidden room, 7 the guard room, 8
-- the way down to the brain.
stages[3] = function()
    C.bot_use(6) -- trigger_deactivate_4: the lasers off, console 5 on
    C.bot_fight(150)
    C.bot_use(5) -- hidden_1: door 22, the scientist; arrow 127
    C.bot_fight(150)
    C.bot_use(7) -- guardroom_1: door 14; arrow 65
    C.bot_fight(150)
    C.bot_use(8) -- brainlock_1: door 6; arrow 129
    C.bot_fight(150)
    C.bot_goto(-279, -76, 230, 8) -- into save point 4's volume
    C.bot_goto(-279, -76, 200, 8) -- and out: the brain's first round
end

-- Save point 4: the brain. Its four consoles, three rounds over, then out.
stages[4] = function()
    for round = 1, 3 do
        C.bot_log("the brain: round " .. round)
        for _, k in ipairs({ 21, 22, 23, 24 }) do
            C.bot_fight(100)
            C.bot_use(k)
        end
    end
    C.bot_fight(150)
    for _ = 1, 6 do
        C.bot_follow()
        C.bot_fight(150)
    end
end

F.start = function()
    C.bot_on()
    C.bot_brawl(1) -- her own judgement in a fight (src/bot/brawl/)
    local from = math.max(W("save_point") or 1, 1)
    if starts[from] then
        C.bot_start(table.unpack(starts[from]))
    end
    for n = from, 4 do
        C.bot_log("stage " .. n)
        stages[n]()
    end
    C.bot_log("the route ends here")
end
