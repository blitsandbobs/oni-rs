"""Gives a net new actions (outputs) to breed a use for.

    python3 arena/grow.py arena/nets/bred2.txt /tmp/grown.txt --outputs 31 \\
        --recorded DIR [--share 0.03]

Each new output gets small random weights, and a bias that has it taken in
about `--share` of the decisions recorded in DIR (`arena.py --record`):
none taken, breeding could never tell whether it helps. Also prints a nudge
size (`breed.py --sigma`) that moves an output's score by about a third of
how much the best score varies.
"""

import argparse
import itertools
import math
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from breed import read_net, write_net


def layers(sizes: list[int], flat: list[float]) -> list[tuple[list, list]]:
    """The flat numbers as (weights by output row, biases) a layer."""
    out, k = [], 0
    for a, b in itertools.pairwise(sizes):
        w = [flat[k + o * a : k + (o + 1) * a] for o in range(b)]
        k += a * b
        out.append((w, flat[k : k + b]))
        k += b
    return out


def forward(net: list[tuple[list, list]], x: list[float]) -> tuple[list, list]:
    """The last hidden layer's values and the scores."""
    a = x
    for i, (w, b) in enumerate(net):
        z = [sum(wi * ai for wi, ai in zip(row, a)) + bi for row, bi in zip(w, b)]
        if i + 1 == len(net):
            return a, z
        a = [max(v, 0.0) for v in z]
    raise ValueError("no layers")


def recorded(d: Path, dim: int, n: int, rng: random.Random) -> list[list[float]]:
    """`n` decisions from DIR's recordings, at random."""
    rows = []
    for p in sorted(d.glob("*.txt")):
        for line in p.read_text().splitlines():
            v = line.split()[1:]
            if len(v) == dim:
                rows.append([float(x) for x in v])
    return rng.sample(rows, min(n, len(rows)))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("net", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--outputs", type=int, required=True)
    ap.add_argument("--recorded", type=Path, required=True)
    ap.add_argument("--share", type=float, default=0.03)
    ap.add_argument("--sample", type=int, default=1500)
    args = ap.parse_args()

    rng = random.Random(7)
    sizes, flat = read_net(args.net)
    net = layers(sizes, flat)
    w, b = net[-1]
    hidden = sizes[-2]
    new = args.outputs - sizes[-1]
    rows = recorded(args.recorded, sizes[0], args.sample, rng)
    seen = [forward(net, x) for x in rows]
    best = sorted(max(z) for _, z in seen)
    mean = sum(best) / len(best)
    spread = math.sqrt(sum((v - mean) ** 2 for v in best) / len(best))
    norm = sum(math.sqrt(sum(h * h for h in a) + 1.0) for a, _ in seen) / len(seen)
    # (Small weights: a new score is about its bias, a little apart a decision.)
    scale = 0.1 * spread / norm
    for _ in range(new):
        row = [rng.gauss(0.0, scale) for _ in range(hidden)]
        tops = sorted(sum(r * h for r, h in zip(row, a)) - max(z) for a, z in seen)
        # (Taken when its score beats the best: in `share` of decisions.)
        w.append(row)
        b.append(-tops[int(len(tops) * (1.0 - args.share))])
    sizes[-1] = args.outputs
    flat = [v for lw, lb in net for v in [x for r in lw for x in r] + lb]
    write_net(args.out, sizes, flat)
    print(f"{args.out}: {sizes}; best score varies {spread:.2f}")
    print(f"--sigma {spread / 3 / norm:.4f} for its last layer's rows")


if __name__ == "__main__":
    main()
