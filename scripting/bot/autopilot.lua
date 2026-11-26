-- The playthrough bot's plain route, for a level without its own
-- (src/bot/): follow the objective arrow, fighting on the way, and use the
-- console found there; again. It stalls where the arrow is off or leads
-- where no path goes (a drop, a jump): a level's own route
-- (scripting/bot/NN.lua) says what to do there.
--
--   oni <level>/environment.glb --play --mission [--save-point N] \
--     --exec scripting/bot/autopilot.lua
F.start = function()
    C.bot_on()
    while true do
        C.bot_follow()
        C.bot_use_near(60)
        SLEEP(30)
    end
end
