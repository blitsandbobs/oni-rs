-- The playthrough bot's route for level 1, the warehouse (src/bot/): from
-- a save point past the training, console by console as the objective
-- arrow leads, fighting whoever comes. Each stage begins at a save point
-- and runs on into the next.
--
--   oni ../generated/oni/levels/01/environment.glb --play --mission \
--     --save-point 2 --exec scripting/bot/01.lua

local stages = {}

-- Where each stage begins (its save point's place), for a run begun there
-- with no save to restore.
local starts = {
    [3] = { 517, 50, -654 },
    [4] = { 481, 50, 654 },
    [5] = { 26, 0, -50 },
}

-- Save point 2: on the ledge in the first bay's stairwell.
stages[2] = function()
    C.bot_use(1) -- unlock6: door 6, out of the stairwell
    C.bot_goto(-486, 0, -654) -- t64: the thug A_t48 comes for her
    C.bot_fight(200) -- t48_dead: door 108; the compass
    C.bot_use(2) -- unlock1: the first loading bay's doors
    C.bot_fight(120)
    C.bot_use(3) -- unlock2
    C.bot_goto(84, 15)
    C.bot_pickup("lsi") -- checkLSI: door 37, arrow 7053
    C.bot_fight(120)
end

-- Save point 3: past door 37.
stages[3] = function()
    C.bot_goto(7053, 15)
    C.bot_fight(150)
    C.bot_goto(62, 20)
    C.bot_fight(150)
    C.bot_use(5) -- unlock4
    C.bot_fight(150)
end

-- Save point 4: past door 65, above console 7's bay.
stages[4] = function()
    -- (Console 7's bay: down from the floor above, over its edge.)
    C.bot_goto(304, 50, 674, 4)
    C.bot_drop(300, 0, 700)
    C.bot_use(7) -- unlock5
    C.bot_fight(150)
    C.bot_goto(72, 15)
    C.bot_goto(-212, 50, 656) -- spawn_bay6_top: the truck driver
    C.bot_fight(150)
    C.bot_goto(92, 15)
    C.bot_use(9) -- open_warehouse
    C.bot_goto(93, 15)
    C.bot_fight(150)
end

-- Save point 5: the middle of the warehouse, the clock running.
stages[5] = function()
    C.bot_goto(96, 15)
    C.bot_goto(31, 15)
    C.bot_fight(150)
    C.bot_goto(81, 15)
    C.bot_use(8) -- end_console
    C.bot_fight(200)
    C.bot_log("the warehouse: done")
end

F.start = function()
    C.bot_on()
    C.bot_brawl(1) -- her own judgement in a fight (src/bot/brawl/)
    local from = math.max(W("save_point") or 2, 2)
    if starts[from] then
        C.bot_start(table.unpack(starts[from]))
    end
    for n = from, 5 do
        C.bot_log("stage " .. n)
        stages[n]()
    end
end
