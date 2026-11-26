"""Breeds the net fighter (arena/nets/) by an evolution strategy.

    python3 arena/breed.py --from arena/nets/imitation.txt --state /tmp/breed \\
        --generations 10          # again with the same --state goes on

Each generation nudges the net's weights at random in `--pairs` pairs of
opposite ways, has every variant fight the same fresh rounds (the training
arenas, `--seeds` each, `--waves` waves: health kept counts), and moves the
weights toward the nudges that did better (their ranks, not their scores:
the arenas are noisy). Every `--judge-every` generations the net is judged
on fixed rounds (seeds 1 on, `--judge-seeds` an arena), and the best judged
is kept (`best.txt` in the state directory, with `log.jsonl`).

`--rows 16,28,29` nudges only those outputs' numbers in the last layer (an
action's weights and bias): fewer numbers, the search is sharper — the way
to breed a use for actions a net is given (`grow.py`).
"""

import argparse
import itertools
import json
import math
import random
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import arena

# Seeds bred on start here (judged on 1 on, imitation trained on 1001 on).
BREED_SEEDS = 10_000


def read_net(path: Path) -> tuple[list[int], list[float]]:
    """A net file → its sizes and its numbers, flat."""
    lines = path.read_text().splitlines()
    sizes = [int(x) for x in lines[0].split()[1:]]
    flat = [float(x) for line in lines[1:] for x in line.split()]
    return sizes, flat


def write_net(path: Path, sizes: list[int], flat: list[float]) -> None:
    """A net's numbers back into its file (a line a layer)."""
    out = ["oni-net " + " ".join(map(str, sizes))]
    k = 0
    for a, b in itertools.pairwise(sizes):
        n = a * b + b
        out.append(" ".join(f"{v:.6g}" for v in flat[k : k + n]))
        k += n
    path.write_text("\n".join(out) + "\n")


def fight(
    nets: list[Path], seeds: range, waves: int, jobs: int, reserve: bool = False
) -> list[float]:
    """Each net's mean score over the training arenas' rounds of `seeds`."""
    chosen = arena.arenas(reserve, None)
    chosen = {n: a | {"waves": waves} for n, a in chosen.items()}
    work = [
        (i, n, a, s) for i in range(len(nets)) for n, a in chosen.items() for s in seeds
    ]
    data = arena.ROOT.parent / "generated" / "oni"

    def one(job):
        i, n, a, s = job
        r = arena.run(n, a, s, "net", data, None, env={"NET": str(nets[i])})
        return i, arena.score(r)

    totals = [0.0] * len(nets)
    counts = [0] * len(nets)
    with ThreadPoolExecutor(jobs) as pool:
        for i, sc in pool.map(one, work):
            totals[i] += sc
            counts[i] += 1
    return [t / max(c, 1) for t, c in zip(totals, counts)]


def free(sizes: list[int], rows: list[int] | None) -> list[int]:
    """The numbers bred: all, or those of the last layer's `rows`."""
    total = sum(a * b + b for a, b in itertools.pairwise(sizes))
    if not rows:
        return list(range(total))
    inp, out = sizes[-2], sizes[-1]
    last = total - (inp * out + out)
    picked = []
    for o in rows:
        picked.extend(range(last + o * inp, last + (o + 1) * inp))
        picked.append(last + inp * out + o)
    return picked


def ranks(xs: list[float]) -> list[float]:
    """Centred ranks: -0.5 (worst) to 0.5 (best)."""
    order = sorted(range(len(xs)), key=lambda i: xs[i])
    r = [0.0] * len(xs)
    for k, i in enumerate(order):
        r[i] = k / max(len(xs) - 1, 1) - 0.5
    return r


def generation(state: dict, args, work: Path) -> dict:
    """One generation: the nudged variants fight, the weights move."""
    sizes, theta = state["sizes"], state["theta"]
    g = state["generation"]
    rng = random.Random(f"breed/{g}")
    bred = free(sizes, args.rows)
    eps = [[rng.gauss(0.0, 1.0) for _ in bred] for _ in range(args.pairs)]
    sigma = args.sigma
    nets = []
    for k, e in enumerate(eps):
        for sign in (1, -1):
            p = work / f"g{g}-{k}{'+' if sign > 0 else '-'}.txt"
            nudged = list(theta)
            for j, x in zip(bred, e):
                nudged[j] += sign * sigma * x
            write_net(p, sizes, nudged)
            nets.append(p)
    center = work / f"g{g}-center.txt"
    write_net(center, sizes, theta)
    nets.append(center)
    first = args.first_seed + g * args.seeds
    scores = fight(nets, range(first, first + args.seeds), args.waves, args.jobs)
    r = ranks(scores[:-1])
    # (The step: the rank-weighted nudges, each pair's two ways.)
    grad = [0.0] * len(bred)
    for k, e in enumerate(eps):
        w = r[2 * k] - r[2 * k + 1]
        if w:
            for j, x in enumerate(e):
                grad[j] += w * x
    n = 2 * args.pairs
    rms = math.sqrt(sum(v * v for v in grad) / len(grad)) or 1.0
    step = args.lr * sigma
    theta = list(theta)
    for j, v in zip(bred, grad):
        theta[j] += step * v / rms
    state["theta"] = theta
    for p in nets:
        p.unlink(missing_ok=True)
    state["generation"] = g + 1
    return {
        "generation": g,
        "center": scores[-1],
        "variants": sum(scores[:-1]) / n,
        "best variant": max(scores[:-1]),
    }


def judge(state: dict, args, work: Path) -> float:
    """The net now on the fixed judging rounds."""
    p = work / "judge.txt"
    write_net(p, state["sizes"], state["theta"])
    (score,) = fight([p], range(1, 1 + args.judge_seeds), args.waves, args.jobs)
    return score


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--from", dest="start", type=Path, help="the net to start from")
    ap.add_argument("--state", type=Path, required=True)
    ap.add_argument("--generations", type=int, default=10)
    ap.add_argument("--pairs", type=int, default=8)
    ap.add_argument("--seeds", type=int, default=6, help="rounds an arena a variant")
    ap.add_argument("--waves", type=int, default=2)
    ap.add_argument("--sigma", type=float, default=0.02, help="nudge size")
    ap.add_argument("--lr", type=float, default=0.5, help="step, in nudges")
    ap.add_argument("--judge-every", type=int, default=5)
    ap.add_argument("--judge-seeds", type=int, default=30)
    ap.add_argument("--jobs", type=int, default=18)
    ap.add_argument(
        "--rows", type=lambda v: [int(x) for x in v.split(",")], help="outputs bred"
    )
    ap.add_argument("--first-seed", type=int, default=BREED_SEEDS)
    args = ap.parse_args()

    args.state.mkdir(parents=True, exist_ok=True)
    work = args.state / "work"
    work.mkdir(exist_ok=True)
    saved = args.state / "state.json"
    log = args.state / "log.jsonl"
    if saved.exists():
        state = json.loads(saved.read_text())
    else:
        sizes, theta = read_net(args.start)
        state = {"sizes": sizes, "theta": theta, "generation": 0, "best": None}
        start = judge(state, args, work)
        state["best"] = start
        write_net(args.state / "best.txt", sizes, theta)
        with log.open("a") as f:
            f.write(json.dumps({"generation": 0, "judged": start}) + "\n")
        print(f"start: judged {start:.3f}", flush=True)

    for _ in range(args.generations):
        row = generation(state, args, work)
        g = state["generation"]
        if g % args.judge_every == 0:
            row["judged"] = judge(state, args, work)
            if row["judged"] > state["best"]:
                state["best"] = row["judged"]
                write_net(args.state / "best.txt", state["sizes"], state["theta"])
        saved.write_text(json.dumps(state))
        with log.open("a") as f:
            f.write(json.dumps(row) + "\n")
        print(
            f"gen {row['generation']:>3}: center {row['center']:.3f}, variants "
            f"{row['variants']:.3f} (best {row['best variant']:.3f})"
            + (f", judged {row['judged']:.3f}" if "judged" in row else ""),
            flush=True,
        )


if __name__ == "__main__":
    main()
