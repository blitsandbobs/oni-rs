"""Films one arena round to watch: a video through the game's camera, her
action, health and the wave as subtitles.

    python3 arena/watch.py hall_1v5 --seed 3 --net arena/nets/imitation4.txt
    python3 arena/watch.py yard_elites --fighter brawl --waves 2 --speed 0.5 --far

The round is the one `arena.py` runs for that arena and seed (the same foes,
the same fight). Needs ffmpeg; the video opens when done (`--no-open`: not).
"""

import argparse
import itertools
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import arena

FPS = 30


def stamp(seconds: float) -> str:
    """A subtitle time: 00:01:02,500."""
    ms = round(seconds * 1000)
    h, ms = divmod(ms, 3_600_000)
    m, ms = divmod(ms, 60_000)
    s, ms = divmod(ms, 1000)
    return f"{h:02}:{m:02}:{s:02},{ms:03}"


def subtitles(frames: Path, speed: float) -> str:
    """The frames' lines (frame, tick, action, health, wave) → SRT: a
    subtitle for each run of frames showing the same."""
    rows = [line.split() for line in frames.read_text().splitlines()]
    shown = [(int(f), f"{act}   hp {hp}   wave {wave}") for f, _, act, hp, wave in rows]
    out = []
    for text, run in itertools.groupby(shown, key=lambda x: x[1]):
        run = list(run)
        start = (run[0][0] - 1) / FPS / speed
        end = run[-1][0] / FPS / speed
        out.append(f"{len(out) + 1}\n{stamp(start)} --> {stamp(end)}\n{text}\n")
    return "\n".join(out)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("arena", help="an arena's name (arena/arenas.toml)")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--fighter", default="net", help="as arena.py's (default net)")
    ap.add_argument("--net", type=Path, default=Path("arena/nets/imitation4.txt"))
    ap.add_argument("--waves", type=int)
    ap.add_argument("--speed", type=float, default=1.0, help="0.5: half speed")
    ap.add_argument("--out", type=Path, help="the video (default: the temp folder)")
    ap.add_argument("--far", action="store_true", help="from high up")
    ap.add_argument("--no-open", action="store_true")
    ap.add_argument(
        "--data", type=Path, default=arena.ROOT.parent / "generated" / "oni"
    )
    args = ap.parse_args()

    if not shutil.which("ffmpeg"):
        sys.exit("watch: needs ffmpeg")
    chosen = arena.arenas(True, [args.arena])
    if not chosen:
        sys.exit(f"watch: no arena {args.arena!r}")
    a = chosen[args.arena]
    if args.waves:
        a = a | {"waves": args.waves}
    name = f"{args.arena}-{args.seed}-{args.fighter.split('+')[0]}"
    out = args.out or Path(tempfile.gettempdir()) / f"oni-watch-{name}.mp4"
    with tempfile.TemporaryDirectory(prefix="oni-watch-") as d:
        env = {"WATCH": d, "NET": str(args.net.resolve())}
        if args.far:
            env["WATCH_FAR"] = "1"
        print(f"filming {name}...", flush=True)
        r = arena.run(args.arena, a, args.seed, args.fighter, args.data, None, env)
        print(
            f"{r['outcome']}: hp {r.get('hp', 0)}/{r.get('hp0', 0)}, "
            f"score {arena.score(r):.2f}"
        )
        frames = Path(d) / "frames.txt"
        if not frames.exists() or not frames.read_text():
            sys.exit(f"watch: nothing filmed ({r.get('why', '')})")
        srt = Path(d) / "subs.srt"
        srt.write_text(subtitles(frames, args.speed))
        cmd = ["ffmpeg", "-y", "-loglevel", "error"]
        cmd += ["-framerate", f"{FPS * args.speed:g}", "-i", f"{d}/%05d.png"]
        cmd += ["-i", str(srt), "-c:v", "libx264", "-pix_fmt", "yuv420p"]
        cmd += ["-r", str(FPS), "-c:s", "mov_text", "-metadata:s:s:0", "language=eng"]
        cmd += ["-disposition:s:0", "default"]
        cmd += [str(out)]
        subprocess.run(cmd, check=True)
    print(out)
    if not args.no_open and sys.platform == "darwin":
        subprocess.run(["open", str(out)], check=False)


if __name__ == "__main__":
    main()
