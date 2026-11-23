-- Level 1: straight to the training's throw lesson, the lessons before it
-- skipped. Play it with
--
--   oni ../generated/oni/levels/01/environment.glb --play --mission \
--     --exec scripting/skip_to_throw.lua
--
-- (In the level scripts' Lua form. It sets up what the lessons before
-- leave behind — the throw room open, its drone spawned and death-locked,
-- every control unlocked — and puts Konoko at its door.)
F["start"] = function()
  V["can_train_movement"] = 0
  V["how_far_along"] = 6
  C["lock_keys"]("keys_all")
  F["music_train2"]()
  C["door_unlock"](100)
  C["particle"]("door3_locklight02", "do", "start")
  C["ai2_spawn"]("dum_train_throw")
  C["chr_lock_active"]("dum_train_throw")
  C["chr_death_lock"]("dum_train_throw", 1)
  C["ai2_makeignoreplayer"]("dum_train_throw", 1)
  C["chr_teleport"](0, 7024)
  C["message"]("goto_throw")
end
