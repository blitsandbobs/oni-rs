# Arenas

Konoko's fights measured: spots on the levels' own floors (`arenas.toml`)
where the playthrough bot (`src/bot/`) fights a set of foes, many rounds at
once, scored. Kept apart from the game: the engine sees only an ordinary
scenario (`run.lua`) and the bot's `bot_*` commands.

    cargo build --release -p oni
    python3 arena/arena.py                          # stock, 20 seeds a training arena
    python3 arena/arena.py --compare stock tactics  # the same seeds, side by side
    python3 arena/arena.py --reserve --seeds 50     # the reserve arenas too
    python3 arena/arena.py --fighter brawl --wounds # where her damage came from

A round is one engine process (~0.5 s, every core busy). The seed shifts every
start by up to the arena's `jitter` and reseeds every roll (`seed()`), so a
round with the same seed plays the same.

- **Fighters** are named in `run.lua`: `stock` (the melee AI on one foe till
  it is gone), `tactics` (`bot_tactics`: whom she fights among several),
  `brawl` (`bot_brawl`: her own hand-to-hand judgement in place of the melee
  AI, `src/bot/brawl/`). Knobs follow a name: `brawl+mode=1+quick=99`
  sets her brawl's tunables (`bot_knob`), so variants run side by side.
- **--waves N**: the foes come again N times, her health carried over (in
  the game she must win the next fight too); a foe's `again` is where it
  stands in the later waves (further off); **--ticks**: a wave's time
  limit (an arena's `ticks`: longer where she must go to them).
- **Her gun**: an arena's `gun`, with `clips` and `cells` to reload it.
  Her brawl shoots (`Shoot`) whenever no blow of hers lands and her foe is
  in her line of fire, her aim on its chest as a player's mouse would put
  it; a gun she picks up she shoots too. She stows hers (`Stow`) with a foe
  close, out of a knockdown's or a disarm's reach, and draws it (`Draw`)
  with none; one with nothing left to shoot she drops (`Drop`). The round
  counts her shots, reloads, stows, and guns dropped empty or lost
  (`gun:shots`, `gun:reloads`, `gun:stowed`, `gun:dropped`, `gun:lost`).
- **Score**, 0 to 3: the share of the foes' health she took, plus 1 for a win
  and her share of health left.
- **floor**: the damage foes took lying on the floor, a round; **gun s**:
  seconds foes held a gun; **disarm**: her disarm throws.
- **--wounds**: the damage she took, by how (blow, shot, throw, fall),
  from which side, what she was doing, and, for a blow she didn't block,
  why not (`busy`: neither still nor backing off; `facing` away; …); her
  blows landed and blocked; her swings (attack clips started), and the
  share that missed (reached their blow's frame, touched no one) or were
  cut short; and by foe. From the engine's wound log
  (`log_wounds`, `wounds`), which watches without changing play.
- **--record DIR**: her brawl's choices, a file a round: a line each time
  she may act — the action's number, then what she saw (`bot_record`).
- **net**: the fighter whose actions a net picks (`bot_net`), the file in
  `NET`. To train one by imitation:

      python3 arena/arena.py --fighter brawl --seeds 100 --first-seed 1001 --record /tmp/rec
      NET=arena/nets/imitation.txt python3 arena/arena.py --fighter net \
        --seeds 100 --first-seed 1101 --record /tmp/rec   # where the net leads her
      cargo run --release -p oni-net --bin train -- /tmp/rec /tmp/net.txt
      NET=/tmp/net.txt python3 arena/arena.py --compare brawl net --reserve --seeds 50

  (Train on seeds of their own, judge on 1-50.) With `TEACHER` a net's
  file (`bot_teacher`), the brawl fights as that net says but for its
  rules' gun actions, and recordings take their labels so: a new net
  learns an old one's fighting and the rules' gun handling.
- **breed.py**: breeds a net by an evolution strategy — nudged variants
  fight the same fresh two-wave rounds, the weights move toward the better;
  the net is judged on fixed rounds every few generations and the best kept.
  Resumable (`--state DIR`). `nets/bred.txt` is the imitation net after 20
  generations (~1 h); `nets/bred2.txt` that bred on 20 more at 15 rounds a
  variant (~1 h): fewer rounds made noise the breeding chose.
- **grow.py**: gives a net new outputs (actions), each taken now and then
  (its bias set from recorded decisions), for `breed.py --rows` to breed a
  use for: only those rows nudged, a few hundred numbers.
  `nets/bred3.txt` is bred2 so grown and bred (~1 h): she ducks more and
  steps right now and then; running off was bred out. `nets/bred4.txt` is
  imitation2 (the rules as they judge blows now) bred whole for 60
  generations (~3 h): on fresh seeds +0.11 over bred3. Twenty more gained
  nothing to speak of, nor footwork grown on and bred
  (`results/2026-11-27-plateau.txt`). `nets/imitation3.txt` imitates the
  brawl as it shoots, stows, draws and drops (95 inputs, 35 actions): as
  good as the brawl; bred 60 generations it was no better than bred4
  (`results/2026-11-28-bred6.txt`). `nets/imitation4.txt` imitates bred4
  taught the brawl's gun actions (`TEACHER`): on fresh seeds +0.05 over
  bred4; bred 60 generations it gained nothing
  (`results/2026-11-28-bred7.txt`). On level 1 (`scripting/bot/01.lua`)
  it died 4 times in 10, shot by riflemen holding off on the walkways, a
  thing no arena had. `nets/imitation5.txt`, the net now, learnt those too
  (the rifle and walkway arenas, the brawl labelling): even in the arenas,
  on level 1 no deaths in 10 (`results/2026-11-29-imitation5.txt`).
- **watch.py**: films one round to watch — the game's camera (`--far`: from
  high up), her action, health and wave as subtitles; opens the video:

      python3 arena/watch.py hall_1v5 --seed 3            # the net (imitation5)
      python3 arena/watch.py yard_elites --fighter brawl --speed 0.5 --far

- **Reserve** arenas (`reserve = true`) are kept out of tuning and breeding:
  run them now and then to see whether what helps holds elsewhere.
- **Results** worth keeping go in `results/`, dated.

An arena needs open floor the level's paths cover (the level 8 roof has none:
nobody moves). Spots were found by casting rays out from the biggest rooms.
