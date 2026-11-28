"""Runs arena rounds (arena/run.lua) in parallel and scores the fighters.

    python3 arena/arena.py                         # stock, 20 seeds a training arena
    python3 arena/arena.py --fighter tactics --seeds 50
    python3 arena/arena.py --compare stock tactics # the same seeds, side by side
    python3 arena/arena.py --reserve               # the reserve arenas too

Each round is one engine process. A round's score is the share of the foes'
health she took (0-1), plus 1 for a win and her share of health left (0-1):
0 to 3. With --waves N the foes come again N times, her health carried
over: the share is of all the waves, the health what the last leaves.
"""

import argparse
import json
import math
import os
import random
import subprocess
import sys
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HERE = ROOT / "arena"


def arenas(reserve: bool, only: list[str] | None) -> dict[str, dict]:
    """The arenas to run, defaults filled in."""
    doc = tomllib.loads((HERE / "arenas.toml").read_text())
    base = doc.pop("defaults")
    out = {}
    for name, a in doc.items():
        if only and name not in only:
            continue
        if not only and a.get("reserve", False) and not reserve:
            continue
        out[name] = base | a
    return out


def lua(v) -> str:
    """A value as a Lua literal."""
    if isinstance(v, dict):
        return "{" + ", ".join(f"{k} = {lua(x)}" for k, x in v.items()) + "}"
    if isinstance(v, list):
        return "{" + ", ".join(lua(x) for x in v) + "}"
    if isinstance(v, str):
        return json.dumps(v)
    return str(v)


def round_of(name: str, a: dict, seed: int) -> tuple[list[float], dict]:
    """Her start and the round run.lua reads, both shifted by the seed."""
    rng = random.Random(f"{name}/{seed}")
    j = a["jitter"]

    def shift() -> float:
        return rng.uniform(-j, j)

    x, y, z = a["at"]
    me = [x + shift(), y, z + shift()]
    foes = []
    for f in a["foes"]:
        fx, fz = x + f["at"][0] + shift(), z + f["at"][1] + shift()
        facing = math.degrees(math.atan2(me[0] - fx, me[2] - fz)) % 360
        foe = {"class": f["class"], "at": [round(fx, 1), round(fz, 1)]}
        foe["facing"] = round(facing, 1)
        if "gun" in f:
            foe["gun"] = f["gun"]
        # (Where it stands in the later waves, if not where it first did.)
        if "again" in f:
            ax, az = x + f["again"][0] + shift(), z + f["again"][1] + shift()
            foe["again"] = [round(ax, 1), round(az, 1)]
        foes.append(foe)
    r = {"seed": seed, "ticks": a["ticks"], "reach": a["reach"], "foes": foes}
    # (Her own gun, and the clips and cells she carries for it.)
    for k in ("gun", "clips", "cells"):
        if k in a:
            r[k] = a[k]
    r["waves"] = a.get("waves", 1)
    return me, r


def run(
    name: str,
    a: dict,
    seed: int,
    fighter: str,
    data: Path,
    record: Path | None,
    env: dict | None = None,
) -> dict:
    """One round → its outcome (run.lua's ARENA line), named; with `record`
    a directory, her brawl's choices written there (`bot_record`); `env`
    added to the engine's environment (NET: the net fighter's file)."""
    me, r = round_of(name, a, seed)
    level = data / "levels" / a["level"] / "environment.glb"
    chars = data / "common" / "characters"
    cmd = [
        str(ROOT / "target" / "release" / "oni"),
        str(level),
        "--character",
        str(chars / "konoko_body_high" / "model.glb"),
        "--anim",
        str(data / "common" / "animations" / "KONOKOrun_lt.glb"),
        "--char-pos",
        f"{me[0]:.1f},{me[1] + 8:.1f},{me[2]:.1f}",
        "--script",
        str(HERE / "run.lua"),
    ]
    env = os.environ | (env or {}) | {"ARENA": "return " + lua(r), "FIGHTER": fighter}
    if record:
        env["RECORD"] = str(record / f"{name}-{seed}-{fighter}.txt")
    p = subprocess.run(
        cmd, env=env, cwd=ROOT, capture_output=True, text=True, timeout=600, check=False
    )
    line = next((x for x in p.stdout.splitlines() if x.startswith("ARENA ")), None)
    if line is None:
        tail = (p.stderr or p.stdout).strip().splitlines()[-3:]
        out = {"outcome": "error", "why": " / ".join(tail)}
    else:
        out = json.loads(line[6:])
    return {"arena": name, "seed": seed, "fighter": fighter} | out


def score(r: dict) -> float:
    """A round's score: 0 (nothing done) to 3 (won untouched)."""
    if r["outcome"] == "error":
        return 0.0
    # (Waves: the share of all of them taken.)
    waves, cleared = r.get("waves", 1), r.get("cleared", 0)
    if r["outcome"] == "won":
        s = 1.0
    else:
        s = (cleared + 1.0 - r["foe_hp_left"] / max(r["foe_hp"], 1)) / waves
    if r["outcome"] == "won":
        s += 1.0 + r["hp"] / max(r["hp0"], 1)
    return s


def summary(rounds: list[dict]) -> dict:
    """An arena's rounds summed up."""
    n = len(rounds)
    won = [r for r in rounds if r["outcome"] == "won"]
    count = {k: sum(r["outcome"] == k for r in rounds) for k in ("won", "lost")}
    return {
        "rounds": n,
        "won": count["won"] / n,
        "lost": count["lost"] / n,
        "errors": sum(r["outcome"] == "error" for r in rounds),
        "hp_left": sum(r.get("hp", 0) / max(r.get("hp0", 1), 1) for r in won) / n,
        "win_secs": sum(r["ticks"] for r in won) / max(len(won), 1) / 60,
        "floored": sum(r.get("floored", 0) for r in rounds) / n,
        "armed": sum(r.get("armed", 0) for r in rounds) / n / 60,
        "disarms": sum(r.get("disarms", 0) for r in rounds) / n,
        "score": sum(map(score, rounds)) / n,
    }


def table(results: dict[str, dict[str, dict]]) -> str:
    """Per arena and fighter: win and loss rates, health left, time, score."""
    head = f"{'arena':<20}{'fighter':<10}{'won':>6}{'lost':>6}{'hp':>6}"
    rows = [head + f"{'secs':>6}{'floor':>6}{'gun s':>6}{'disarm':>7}{'score':>7}"]
    for name, by in results.items():
        for fighter, s in by.items():
            rows.append(
                f"{name:<20}{fighter:<10}{s['won']:>6.0%}{s['lost']:>6.0%}"
                f"{s['hp_left']:>6.0%}{s['win_secs']:>6.1f}{s['floored']:>6.1f}"
                f"{s['armed']:>6.1f}{s['disarms']:>7.2f}"
                f"{s['score']:>7.2f}"
                + (f"  ({s['errors']} errors)" if s["errors"] else "")
            )
    return "\n".join(rows)


HOW = ["blow", "shot", "throw", "fall"]
SIDES = ["front", "flank", "back"]
DOING = ["standing", "running", "striking", "reeling", "throwing", "air", "floored"]
WHY = ["busy", "stunned", "facing", "height", "unblockable"]


def wounds(rounds: list[dict]) -> str:
    """Where her damage came from, per arena: shares of all she took — how,
    from which side, what she was doing, and (blows) why she didn't block."""
    tables = [
        ("how / side", [f"how:{k}" for k in HOW] + [f"side:{k}" for k in SIDES]),
        ("doing when hit", [f"doing:{k}" for k in DOING]),
        ("blows unblocked, why", [f"why:{k}" for k in WHY]),
    ]
    totals = {}
    for name in dict.fromkeys(r["arena"] for r in rounds):
        mine = [r for r in rounds if r["arena"] == name]
        tot: dict[str, int] = {}
        for r in mine:
            for k, v in r.get("hurt", {}).items():
                tot[k] = tot.get(k, 0) + v
        totals[name] = (len(mine), tot)
    out = ["(shares of the damage she took; taken: hp a round; blocks a round)"]
    for title, cols in tables:
        names = [c.split(":")[1][:7] for c in cols]
        out += ["", f"{title:<20}{'taken':>6}" + "".join(f"{n:>8}" for n in names)]
        for name, (n, tot) in totals.items():
            taken = sum(tot.get(f"how:{k}", 0) for k in HOW)
            row = f"{name:<20}{taken / n:>6.0f}"
            row += "".join(f"{tot.get(c, 0) / max(taken, 1):>8.0%}" for c in cols)
            if title.startswith("how"):
                row += f"  blocks {tot.get('n:blocked', 0) / n:.1f}"
            out.append(row)
    out += [
        "",
        (
            f"{'her blows':<20}{'landed':>8}{'blocked':>8}{'dmg/hit':>8}{'throws':>8}"
            f"{'swings':>8}{'missed':>8}{'cut':>8}"
        ),
    ]
    for name, (n, tot) in totals.items():
        hits = tot.get("dealt:n:blow", 0)
        blocked = tot.get("dealt:blocked", 0)
        out.append(
            f"{name:<20}{hits / n:>8.1f}{blocked / n:>8.1f}"
            f"{tot.get('dealt:blow', 0) / max(hits, 1):>8.1f}"
            f"{tot.get('dealt:n:throw', 0) / n:>8.1f}"
            f"{tot.get('swing:n', 0) / n:>8.1f}"
            f"{tot.get('whiff:missed', 0) / max(tot.get('swing:n', 0), 1):>8.0%}"
            f"{tot.get('whiff:cut', 0) / max(tot.get('swing:n', 0), 1):>8.0%}"
        )
    out += ["", "by foe (0: none; as in arenas.toml):"]
    for name, (_, tot) in totals.items():
        taken = sum(tot.get(f"how:{k}", 0) for k in HOW)
        foes = sorted({k.split(":")[1] for k in tot if k.startswith("foe:")})
        part = []
        for f in foes:
            hurt = {
                k.split(":")[2]: v for k, v in tot.items() if k.startswith(f"foe:{f}:")
            }
            what = ", ".join(f"{k} {v / max(taken, 1):.0%}" for k, v in hurt.items())
            part.append(f"foe {f}: {what}")
        out.append(f"{name:<20}" + "; ".join(part))
    return "\n".join(out)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--fighter", default="stock")
    ap.add_argument("--compare", nargs="+", metavar="FIGHTER")
    ap.add_argument("--seeds", type=int, default=20)
    ap.add_argument("--first-seed", type=int, default=1)
    ap.add_argument("--arena", action="append", help="only these (repeatable)")
    ap.add_argument("--reserve", action="store_true", help="the reserve arenas too")
    ap.add_argument("--jobs", type=int, default=os.cpu_count())
    ap.add_argument("--data", type=Path, default=ROOT.parent / "generated" / "oni")
    ap.add_argument("--out", type=Path, help="write every round here (JSON lines)")
    ap.add_argument("--wounds", action="store_true", help="where her damage came from")
    ap.add_argument("--waves", type=int, help="the foes come again this many times")
    ap.add_argument("--ticks", type=int, help="a wave's time limit (60 a second)")
    ap.add_argument(
        "--record", type=Path, help="write her choices here, a file a round"
    )
    args = ap.parse_args()

    fighters = args.compare or [args.fighter]
    chosen = arenas(args.reserve, args.arena)
    if args.waves:
        chosen = {n: a | {"waves": args.waves} for n, a in chosen.items()}
    if args.ticks:
        chosen = {n: a | {"ticks": args.ticks} for n, a in chosen.items()}
    seeds = range(args.first_seed, args.first_seed + args.seeds)
    jobs = [(n, a, s, f) for n, a in chosen.items() for f in fighters for s in seeds]
    with ThreadPoolExecutor(args.jobs) as pool:
        if args.record:
            args.record.mkdir(parents=True, exist_ok=True)
        rounds = list(pool.map(lambda j: run(*j, args.data, args.record), jobs))

    if args.out:
        args.out.write_text("".join(json.dumps(r) + "\n" for r in rounds))
    results = {
        n: {
            f: summary([r for r in rounds if r["arena"] == n and r["fighter"] == f])
            for f in fighters
        }
        for n in chosen
    }
    print(table(results))
    if args.wounds:
        print()
        print(wounds(rounds))
    for f in fighters:
        mine = [r for r in rounds if r["fighter"] == f]
        print(f"{f}: mean score {sum(map(score, mine)) / len(mine):.3f}")
    errors = [r for r in rounds if r["outcome"] == "error"]
    for r in errors[:5]:
        print(f"error {r['arena']} seed {r['seed']}: {r['why']}", file=sys.stderr)


if __name__ == "__main__":
    main()
