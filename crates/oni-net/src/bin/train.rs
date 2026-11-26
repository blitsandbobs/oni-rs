//! Fits a net to recorded fights (`arena.py --record DIR`): what she saw,
//! the action she took. A tenth of the rounds is held back to judge it; the
//! net that judges best is saved.
//!
//!   cargo run --release -p oni-net --bin train -- DIR OUT \
//!     [--hidden 64,64] [--epochs 20] [--lr 0.001] [--batch 256] [--seed 1]

use std::path::PathBuf;

use oni_net::train::{accuracy, fit, Config, Data};
use oni_net::Net;

struct Args {
    data: PathBuf,
    out: PathBuf,
    hidden: Vec<usize>,
    cfg: Config,
}

fn args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let data = it.next().ok_or("DIR OUT [options]")?.into();
    let out = it.next().ok_or("DIR OUT [options]")?.into();
    let mut a = Args {
        data,
        out,
        hidden: vec![64, 64],
        cfg: Config {
            epochs: 20,
            batch: 256,
            lr: 0.001,
            seed: 1,
        },
    };
    while let Some(flag) = it.next() {
        let v = it.next().ok_or(format!("{flag}: a value"))?;
        let bad = |e: &dyn std::fmt::Display| format!("{flag} {v}: {e}");
        match flag.as_str() {
            "--hidden" => {
                a.hidden = v
                    .split(',')
                    .map(|n| n.parse().map_err(|e| bad(&e)))
                    .collect::<Result<_, _>>()?;
            }
            "--epochs" => a.cfg.epochs = v.parse().map_err(|e| bad(&e))?,
            "--lr" => a.cfg.lr = v.parse().map_err(|e| bad(&e))?,
            "--batch" => a.cfg.batch = v.parse().map_err(|e| bad(&e))?,
            "--seed" => a.cfg.seed = v.parse().map_err(|e| bad(&e))?,
            _ => return Err(format!("{flag}?")),
        }
    }
    Ok(a)
}

/// The recordings, every tenth round held back.
fn read(dir: &PathBuf) -> Result<(Data, Data), String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "txt"))
        .collect();
    files.sort();
    let (mut train, mut held) = (Data::default(), Data::default());
    for (i, f) in files.iter().enumerate() {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?;
        if i % 10 == 9 {
            held.add_text(&text);
        } else {
            train.add_text(&text);
        }
    }
    Ok((train, held))
}

fn main() {
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("train: {e}");
            std::process::exit(2);
        }
    };
    let (train, held) = match read(&a.data) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("train: {e}");
            std::process::exit(1);
        }
    };
    let actions = train.y.iter().chain(&held.y).max().map_or(1, |m| m + 1);
    let mut sizes = vec![train.dim];
    sizes.extend(&a.hidden);
    sizes.push(actions.max(28));
    println!(
        "{} examples ({} held back), {} numbers each; net {sizes:?}",
        train.len(),
        held.len(),
        train.dim
    );
    let mut net = Net::new(&sizes, a.cfg.seed);
    let mut best = (0.0, net.clone());
    fit(&mut net, &train, a.cfg, |epoch, loss, net| {
        let acc = accuracy(net, &held);
        println!(
            "epoch {epoch:>3}: loss {loss:.4}, held back {:.1}% right",
            acc * 100.0
        );
        if acc > best.0 {
            best = (acc, net.clone());
        }
    });
    report(&best.1, &held);
    if let Err(e) = best.1.save(&a.out) {
        eprintln!("train: {}: {e}", a.out.display());
        std::process::exit(1);
    }
    println!("saved {} ({:.1}% right)", a.out.display(), best.0 * 100.0);
}

/// Per action: how often it was taken (held back), and how often the net
/// took it then.
fn report(net: &Net, held: &Data) {
    let n = net.sizes().last().copied().unwrap_or(0);
    let mut taken = vec![0usize; n];
    let mut right = vec![0usize; n];
    for i in 0..held.len() {
        let y = held.y[i];
        taken[y] += 1;
        if net.choose(held.row(i), |_| true) == Some(y) {
            right[y] += 1;
        }
    }
    println!("action: taken, net agrees");
    for k in (0..n).filter(|&k| taken[k] > 0) {
        println!(
            "  {k:>2}: {:>6}  {:>5.1}%",
            taken[k],
            100.0 * right[k] as f32 / taken[k] as f32
        );
    }
}
