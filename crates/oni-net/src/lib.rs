//! A small feed-forward net — layers of weights, ReLU between, the last
//! layer's outputs as scores — for the playthrough bot's fighter: it reads
//! what she sees (`oni::bot::brawl::observe`) and scores her actions
//! (`oni::bot::brawl::actions`). Trained by imitation (`train`), bred later.
//!
//! Saved as text: a line `oni-net <sizes…>`, then a line a layer of its
//! weights (row by row, an output's row of inputs) and biases.

use std::fmt::Write as _;
use std::path::Path;

pub mod train;

/// One layer: `out` rows of `inp` weights, and `out` biases.
#[derive(Clone, Debug)]
pub struct Layer {
    pub inp: usize,
    pub out: usize,
    pub w: Vec<f32>,
    pub b: Vec<f32>,
}

impl Layer {
    /// Its outputs for `x` (before any ReLU).
    fn apply(&self, x: &[f32], y: &mut Vec<f32>) {
        y.clear();
        for o in 0..self.out {
            let row = &self.w[o * self.inp..(o + 1) * self.inp];
            let s: f32 = row.iter().zip(x).map(|(w, x)| w * x).sum();
            y.push(s + self.b[o]);
        }
    }
}

/// The net.
#[derive(Clone, Debug)]
pub struct Net {
    pub layers: Vec<Layer>,
}

impl Net {
    /// A net of these layer sizes (inputs first), its weights small and
    /// random from `seed` (He-scaled).
    pub fn new(sizes: &[usize], seed: u64) -> Net {
        let mut rng = Rng(seed.max(1));
        let layers = sizes
            .windows(2)
            .map(|s| {
                let (inp, out) = (s[0], s[1]);
                let scale = (2.0 / inp as f32).sqrt();
                Layer {
                    inp,
                    out,
                    w: (0..inp * out).map(|_| rng.normal() * scale).collect(),
                    b: vec![0.0; out],
                }
            })
            .collect();
        Net { layers }
    }

    /// Its layer sizes, inputs first.
    pub fn sizes(&self) -> Vec<usize> {
        let mut s = vec![self.layers.first().map_or(0, |l| l.inp)];
        s.extend(self.layers.iter().map(|l| l.out));
        s
    }

    /// Its scores for input `x`.
    pub fn forward(&self, x: &[f32]) -> Vec<f32> {
        let (mut a, mut b) = (x.to_vec(), Vec::new());
        for (i, l) in self.layers.iter().enumerate() {
            l.apply(&a, &mut b);
            if i + 1 < self.layers.len() {
                b.iter_mut().for_each(|v| *v = v.max(0.0));
            }
            std::mem::swap(&mut a, &mut b);
        }
        a
    }

    /// The best-scored output among those `allowed`.
    pub fn choose(&self, x: &[f32], allowed: impl Fn(usize) -> bool) -> Option<usize> {
        self.forward(x)
            .into_iter()
            .enumerate()
            .filter(|&(i, _)| allowed(i))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    pub fn to_text(&self) -> String {
        let mut s = String::from("oni-net");
        for n in self.sizes() {
            let _ = write!(s, " {n}");
        }
        s.push('\n');
        for l in &self.layers {
            let mut line = String::new();
            for v in l.w.iter().chain(&l.b) {
                let _ = write!(line, "{v} ");
            }
            s.push_str(line.trim_end());
            s.push('\n');
        }
        s
    }

    pub fn from_text(text: &str) -> Result<Net, String> {
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().unwrap_or("").split_whitespace().collect();
        if head.first() != Some(&"oni-net") {
            return Err("not an oni-net file".into());
        }
        let sizes: Vec<usize> = head[1..]
            .iter()
            .map(|s| s.parse().map_err(|e| format!("size {s}: {e}")))
            .collect::<Result<_, _>>()?;
        let mut layers = Vec::new();
        for s in sizes.windows(2) {
            let (inp, out) = (s[0], s[1]);
            let vals: Vec<f32> = lines
                .next()
                .ok_or("a layer short")?
                .split_whitespace()
                .map(|v| v.parse().map_err(|e| format!("{v}: {e}")))
                .collect::<Result<_, _>>()?;
            if vals.len() != inp * out + out {
                return Err(format!("layer {inp}→{out}: {} numbers", vals.len()));
            }
            let (w, b) = vals.split_at(inp * out);
            layers.push(Layer {
                inp,
                out,
                w: w.to_vec(),
                b: b.to_vec(),
            });
        }
        Ok(Net { layers })
    }

    pub fn load(path: &Path) -> Result<Net, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Net::from_text(&text)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.to_text())
    }
}

/// A small seeded generator (xorshift64*).
#[derive(Clone, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Standard normal (Box–Muller).
    pub fn normal(&mut self) -> f32 {
        let u = self.unit().max(1e-7);
        let v = self.unit();
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }

    /// Uniform in 0..n.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_and_loaded_it_scores_the_same() {
        let net = Net::new(&[5, 4, 3], 7);
        let back = Net::from_text(&net.to_text()).unwrap();
        let x = [0.5, -0.2, 1.0, 0.0, 0.3];
        assert_eq!(net.forward(&x), back.forward(&x));
        assert_eq!(back.sizes(), vec![5, 4, 3]);
    }

    #[test]
    fn choose_takes_the_best_allowed() {
        let mut net = Net::new(&[1, 3], 1);
        net.layers[0].w = vec![1.0, 3.0, 2.0];
        assert_eq!(net.choose(&[1.0], |_| true), Some(1));
        assert_eq!(net.choose(&[1.0], |i| i != 1), Some(2));
    }
}
