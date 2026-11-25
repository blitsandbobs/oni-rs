-- The playthrough bot's plain route (world/bot.rs): follow the objective
-- arrow, fighting on the way; use the console found there; with no arrow,
-- go into the nearest trigger volume not yet entered; again.
--
--   oni <level>/environment.glb --play --mission [--save-point N] \
--     --exec scripting/bot/autopilot.lua
F.start = function()
  C.bot_on()
  while true do
    C.bot_follow()
    C.bot_use_near(60)
    C.bot_explore()
    SLEEP(30)
  end
end
