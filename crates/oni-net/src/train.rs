//! Training by imitation: fit a net's scores to the actions taken in
//! recorded examples (softmax cross-entropy, Adam, minibatches).

use crate::{Net, Rng};

/// Examples: `dim` numbers each, and the action taken.
#[derive(Clone, Debug, Default)]
pub struct Data {
    pub dim: usize,
    pub x: Vec<f32>,
    pub y: Vec<usize>,
}

impl Data {
    pub fn len(&self) -> usize {
        self.y.len()
    }

    pub fn is_empty(&self) -> bool {
        self.y.is_empty()
    }

    pub fn row(&self, i: usize) -> &[f32] {
        &self.x[i * self.dim..(i + 1) * self.dim]
    }

    /// Adds a recording's lines (`bot_record`: the action, then what she
    /// saw); a line of another width is skipped.
    pub fn add_text(&mut self, text: &str) {
        for line in text.lines() {
            let mut it = line.split_whitespace();
            let Some(Ok(y)) = it.next().map(str::parse::<usize>) else {
                continue;
            };
            let row: Vec<f32> = it.filter_map(|v| v.parse().ok()).collect();
            if self.dim == 0 {
                self.dim = row.len();
            }
            if row.len() == self.dim {
                self.x.extend(row);
                self.y.push(y);
            }
        }
    }
}

/// How to train.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub epochs: usize,
    pub batch: usize,
    pub lr: f32,
    pub seed: u64,
}

/// The share of examples whose action is the net's best score.
pub fn accuracy(net: &Net, data: &Data) -> f32 {
    let hits = (0..data.len())
        .filter(|&i| net.choose(data.row(i), |_| true) == Some(data.y[i]))
        .count();
    hits as f32 / data.len().max(1) as f32
}

/// Adam's running moments for every parameter, layer by layer (weights then
/// biases, as `grads` holds them).
struct Adam {
    m: Vec<Vec<f32>>,
    v: Vec<Vec<f32>>,
    t: i32,
}

/// Fits `net` to `data`; after each epoch, `report(epoch, mean loss, net)`.
pub fn fit(net: &mut Net, data: &Data, cfg: Config, mut report: impl FnMut(usize, f32, &Net)) {
    let sizes: Vec<usize> = net.layers.iter().map(|l| l.w.len() + l.b.len()).collect();
    let mut adam = Adam {
        m: sizes.iter().map(|&n| vec![0.0; n]).collect(),
        v: sizes.iter().map(|&n| vec![0.0; n]).collect(),
        t: 0,
    };
    let mut rng = Rng(cfg.seed.max(1));
    let mut order: Vec<usize> = (0..data.len()).collect();
    for epoch in 1..=cfg.epochs {
        // (Shuffled afresh each epoch.)
        for i in (1..order.len()).rev() {
            order.swap(i, rng.below(i + 1));
        }
        let mut total = 0.0;
        for chunk in order.chunks(cfg.batch) {
            let mut grads: Vec<Vec<f32>> = sizes.iter().map(|&n| vec![0.0; n]).collect();
            for &i in chunk {
                total += backprop(net, data.row(i), data.y[i], &mut grads);
            }
            step(net, &mut adam, &grads, chunk.len(), cfg.lr);
        }
        report(epoch, total / data.len().max(1) as f32, net);
    }
}

/// Adds one example's gradients to `grads`; its loss.
fn backprop(net: &Net, x: &[f32], y: usize, grads: &mut [Vec<f32>]) -> f32 {
    // (Forward, keeping each layer's input and pre-ReLU sums.)
    let n = net.layers.len();
    let mut inputs: Vec<Vec<f32>> = Vec::with_capacity(n);
    let mut sums: Vec<Vec<f32>> = Vec::with_capacity(n);
    let mut a = x.to_vec();
    for (k, l) in net.layers.iter().enumerate() {
        let mut z = Vec::with_capacity(l.out);
        l.apply(&a, &mut z);
        inputs.push(a);
        a = if k + 1 < n {
            z.iter().map(|v| v.max(0.0)).collect()
        } else {
            z.clone()
        };
        sums.push(z);
    }
    // (Softmax of the scores; the loss and its gradient.)
    let top = a.iter().copied().fold(f32::MIN, f32::max);
    let exps: Vec<f32> = a.iter().map(|v| (v - top).exp()).collect();
    let sum: f32 = exps.iter().sum();
    let mut delta: Vec<f32> = exps.iter().map(|e| e / sum).collect();
    let loss = -(delta[y].max(1e-9)).ln();
    delta[y] -= 1.0;
    for k in (0..n).rev() {
        let l = &net.layers[k];
        let g = &mut grads[k];
        let input = &inputs[k];
        for o in 0..l.out {
            let d = delta[o];
            if d != 0.0 {
                let row = &mut g[o * l.inp..(o + 1) * l.inp];
                row.iter_mut().zip(input).for_each(|(gw, x)| *gw += d * x);
            }
            g[l.w.len() + o] += d;
        }
        if k > 0 {
            let below = &sums[k - 1];
            let mut back = vec![0.0; l.inp];
            for (o, &d) in delta.iter().enumerate() {
                if d != 0.0 {
                    let row = &l.w[o * l.inp..(o + 1) * l.inp];
                    back.iter_mut().zip(row).for_each(|(b, w)| *b += d * w);
                }
            }
            for (b, z) in back.iter_mut().zip(below) {
                if *z <= 0.0 {
                    *b = 0.0;
                }
            }
            delta = back;
        }
    }
    loss
}

/// One Adam step with the batch's summed gradients.
fn step(net: &mut Net, adam: &mut Adam, grads: &[Vec<f32>], batch: usize, lr: f32) {
    const B1: f32 = 0.9;
    const B2: f32 = 0.999;
    const EPS: f32 = 1e-8;
    adam.t += 1;
    let (c1, c2) = (1.0 - B1.powi(adam.t), 1.0 - B2.powi(adam.t));
    let scale = 1.0 / batch.max(1) as f32;
    for (k, l) in net.layers.iter_mut().enumerate() {
        let nw = l.w.len();
        for (j, &g) in grads[k].iter().enumerate() {
            let g = g * scale;
            let m = &mut adam.m[k][j];
            let v = &mut adam.v[k][j];
            *m = B1 * *m + (1.0 - B1) * g;
            *v = B2 * *v + (1.0 - B2) * g * g;
            let upd = lr * (*m / c1) / ((*v / c2).sqrt() + EPS);
            if j < nw {
                l.w[j] -= upd;
            } else {
                l.b[j - nw] -= upd;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_learns_a_separable_rule() {
        // (Action 1 when the first number is positive, else 0.)
        let mut data = Data::default();
        let mut rng = Rng(3);
        let mut text = String::new();
        for _ in 0..400 {
            let (a, b) = (rng.unit() * 2.0 - 1.0, rng.unit() * 2.0 - 1.0);
            text.push_str(&format!("{} {a} {b}\n", usize::from(a > 0.0)));
        }
        data.add_text(&text);
        let mut net = Net::new(&[2, 8, 2], 5);
        let cfg = Config {
            epochs: 30,
            batch: 16,
            lr: 0.01,
            seed: 9,
        };
        fit(&mut net, &data, cfg, |_, _, _| {});
        assert!(accuracy(&net, &data) > 0.95);
    }
}
