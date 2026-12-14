//! LightCraft Classic: SegFormer (MiT encoder, all-MLP decode head) for scene parsing, the model behind Select
//! Sky and the Landscape masks. It reads Hugging Face's `SegformerForSemanticSegmentation` checkpoint
//! (`pytorch_model.bin` + `config.json`, e.g. `nvidia/segformer-b2-finetuned-ade-512-512`) and runs on the CPU.
//!
//! Modified work (Apache License 2.0, §4(b)): ported by the LightCraft Classic contributors in 2026 from the
//! Python/PyTorch SegFormer code of Hugging Face Transformers (`models/segformer/modeling_segformer.py`), Copyright
//! The HuggingFace Team and NVIDIA; translated to Rust on candle. The weights are not part of this repository: the app
//! fetches them when asked to, under their own licence.

use std::path::Path;

use candle_core::{DType, Device, Module, ModuleT, Tensor};
use candle_nn::{BatchNorm, Conv2d, Conv2dConfig, LayerNorm, Linear, VarBuilder};

use crate::nn::{linear, ln};
use crate::{Error, Result};

/// The files a scene model folder holds.
pub const FILES: [&str; 2] = ["pytorch_model.bin", "config.json"];
/// Long edge of the picture the model looks at (a multiple of 32).
pub const INPUT_EDGE: usize = 1024;

struct Attention {
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
    /// Spatial reduction of the keys and values (a strided convolution and its norm).
    reduce: Option<(Conv2d, LayerNorm)>,
    heads: usize,
}

impl Attention {
    fn forward(&self, x: &Tensor, h: usize, w: usize) -> Result<Tensor> {
        let (b, n, c) = x.dims3()?;
        let d = c / self.heads;
        let split = |t: Tensor| -> Result<Tensor> {
            let m = t.dim(1)?;
            Ok(t.reshape((b, m, self.heads, d))?.transpose(1, 2)?.contiguous()?)
        };
        let q = split(self.query.forward(x)?)?;
        let kv = match &self.reduce {
            Some((conv, norm)) => {
                let y = x.transpose(1, 2)?.reshape((b, c, h, w))?;
                let y = conv.forward(&y)?.flatten_from(2)?.transpose(1, 2)?.contiguous()?;
                norm.forward(&y)?
            }
            None => x.clone(),
        };
        let k = split(self.key.forward(&kv)?)?;
        let v = split(self.value.forward(&kv)?)?;
        let att = (q.matmul(&k.transpose(2, 3)?.contiguous()?)? / (d as f64).sqrt())?;
        let att = candle_nn::ops::softmax_last_dim(&att)?;
        let y = att.matmul(&v)?.transpose(1, 2)?.contiguous()?.reshape((b, n, c))?;
        Ok(self.out.forward(&y)?)
    }
}

struct Block {
    ln1: LayerNorm,
    att: Attention,
    ln2: LayerNorm,
    dense1: Linear,
    depthwise: Conv2d,
    dense2: Linear,
}

impl Block {
    fn forward(&self, x: &Tensor, h: usize, w: usize) -> Result<Tensor> {
        let x = (x + self.att.forward(&self.ln1.forward(x)?, h, w)?)?;
        let (b, _, _) = x.dims3()?;
        let y = self.dense1.forward(&self.ln2.forward(&x)?)?;
        let c = y.dim(2)?;
        let y = y.transpose(1, 2)?.reshape((b, c, h, w))?;
        let y = self.depthwise.forward(&y)?.flatten_from(2)?.transpose(1, 2)?.contiguous()?;
        let y = self.dense2.forward(&y.gelu_erf()?)?;
        Ok((x + y)?)
    }
}

struct Stage {
    embed: Conv2d,
    embed_norm: LayerNorm,
    blocks: Vec<Block>,
    norm: LayerNorm,
}

/// A loaded scene model.
pub struct SegFormer {
    stages: Vec<Stage>,
    project: Vec<Linear>,
    fuse: Conv2d,
    fuse_norm: BatchNorm,
    classify: Conv2d,
    /// The class names, by index.
    pub labels: Vec<String>,
}

fn list(v: &serde_json::Value, key: &str) -> Result<Vec<usize>> {
    v[key]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_u64().map(|x| x as usize)).collect::<Vec<_>>())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| Error::Model(format!("the scene model's config.json has no {key}")))
}

impl SegFormer {
    /// Whether `dir` holds a scene model's files.
    pub fn installed(dir: &Path) -> bool {
        FILES.iter().all(|f| dir.join(f).is_file())
    }

    pub fn load(dir: &Path) -> Result<Self> {
        if !Self::installed(dir) {
            return Err(Error::Missing(dir.to_path_buf()));
        }
        let text = std::fs::read_to_string(dir.join("config.json")).map_err(|e| Error::Model(e.to_string()))?;
        let cfg: serde_json::Value = serde_json::from_str(&text).map_err(|e| Error::Model(e.to_string()))?;
        let (depths, dims, heads) = (list(&cfg, "depths")?, list(&cfg, "hidden_sizes")?, list(&cfg, "num_attention_heads")?);
        let (sr, patch, stride) = (list(&cfg, "sr_ratios")?, list(&cfg, "patch_sizes")?, list(&cfg, "strides")?);
        let n = depths.len();
        if [dims.len(), heads.len(), sr.len(), patch.len(), stride.len()].iter().any(|l| *l != n) {
            return Err(Error::Model("the scene model's config.json lists don't agree".into()));
        }
        let decoder = cfg["decoder_hidden_size"].as_u64().unwrap_or(256) as usize;
        let mut labels: Vec<(usize, String)> = cfg["id2label"]
            .as_object()
            .map(|m| m.iter().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.trim().to_ascii_lowercase()))).collect())
            .unwrap_or_default();
        labels.sort();
        let labels: Vec<String> = labels.into_iter().map(|(_, l)| l).collect();
        if labels.is_empty() {
            return Err(Error::Model("the scene model's config.json names no classes".into()));
        }
        let vb = VarBuilder::from_pth(dir.join("pytorch_model.bin"), DType::F32, &Device::Cpu)?;
        let enc = vb.pp("segformer").pp("encoder");
        let mut stages = Vec::with_capacity(n);
        for i in 0..n {
            let input = if i == 0 { 3 } else { dims[i - 1] };
            let e = enc.pp("patch_embeddings").pp(i);
            let embed =
                candle_nn::conv2d(input, dims[i], patch[i], Conv2dConfig { stride: stride[i], padding: patch[i] / 2, ..Default::default() }, e.pp("proj"))?;
            let embed_norm = ln(dims[i], 1e-5, e.pp("layer_norm"))?;
            let mut blocks = Vec::with_capacity(depths[i]);
            for j in 0..depths[i] {
                let b = enc.pp("block").pp(i).pp(j);
                let a = b.pp("attention").pp("self");
                let reduce = if sr[i] > 1 {
                    let conv = candle_nn::conv2d(dims[i], dims[i], sr[i], Conv2dConfig { stride: sr[i], ..Default::default() }, a.pp("sr"))?;
                    Some((conv, ln(dims[i], 1e-5, a.pp("layer_norm"))?))
                } else {
                    None
                };
                let att = Attention {
                    query: linear(dims[i], dims[i], a.pp("query"))?,
                    key: linear(dims[i], dims[i], a.pp("key"))?,
                    value: linear(dims[i], dims[i], a.pp("value"))?,
                    out: linear(dims[i], dims[i], b.pp("attention").pp("output").pp("dense"))?,
                    reduce,
                    heads: heads[i],
                };
                let wide = dims[i] * 4;
                blocks.push(Block {
                    ln1: ln(dims[i], 1e-5, b.pp("layer_norm_1"))?,
                    att,
                    ln2: ln(dims[i], 1e-5, b.pp("layer_norm_2"))?,
                    dense1: linear(dims[i], wide, b.pp("mlp").pp("dense1"))?,
                    depthwise: candle_nn::conv2d(wide, wide, 3, Conv2dConfig { padding: 1, groups: wide, ..Default::default() }, b.pp("mlp").pp("dwconv").pp("dwconv"))?,
                    dense2: linear(wide, dims[i], b.pp("mlp").pp("dense2"))?,
                });
            }
            stages.push(Stage { embed, embed_norm, blocks, norm: ln(dims[i], 1e-5, enc.pp("layer_norm").pp(i))? });
        }
        let head = vb.pp("decode_head");
        let project = (0..n).map(|i| linear(dims[i], decoder, head.pp("linear_c").pp(i).pp("proj"))).collect::<Result<Vec<_>>>()?;
        let fuse = candle_nn::conv2d_no_bias(decoder * n, decoder, 1, Conv2dConfig::default(), head.pp("linear_fuse"))?;
        let fuse_norm = candle_nn::batch_norm(decoder, 1e-5, head.pp("batch_norm"))?;
        let classify = candle_nn::conv2d(decoder, labels.len(), 1, Conv2dConfig::default(), head.pp("classifier"))?;
        Ok(SegFormer { stages, project, fuse, fuse_norm, classify, labels })
    }

    /// The class probabilities of an `rgb` picture (`w × h`, 8-bit sRGB), as `(classes, gw, gh, data)`: `data` holds
    /// one `gw × gh` plane per class, a quarter of the size the model looked at.
    pub fn classes(&self, rgb: &[u8], w: usize, h: usize) -> Result<(usize, usize, usize, Vec<f32>)> {
        if w == 0 || h == 0 || rgb.len() != w * h * 3 {
            return Err(Error::Model("empty picture".into()));
        }
        // the model's size: the long edge at INPUT_EDGE, both sides multiples of 32
        let scale = INPUT_EDGE as f64 / w.max(h) as f64;
        let side = |v: usize| (((v as f64 * scale) / 32.0).round() as usize).max(2) * 32;
        let (mw, mh) = (side(w), side(h));
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        let mut px = vec![0f32; 3 * mw * mh];
        for y in 0..mh {
            let fy = ((y as f32 + 0.5) * h as f32 / mh as f32 - 0.5).clamp(0.0, (h - 1) as f32);
            let (y0, ty) = (fy as usize, fy - (fy as usize) as f32);
            let y1 = (y0 + 1).min(h - 1);
            for x in 0..mw {
                let fx = ((x as f32 + 0.5) * w as f32 / mw as f32 - 0.5).clamp(0.0, (w - 1) as f32);
                let (x0, tx) = (fx as usize, fx - (fx as usize) as f32);
                let x1 = (x0 + 1).min(w - 1);
                for c in 0..3 {
                    let at = |xx: usize, yy: usize| f32::from(rgb[(yy * w + xx) * 3 + c]);
                    let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
                    let bot = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx;
                    px[c * mw * mh + y * mw + x] = ((top + (bot - top) * ty) / 255.0 - MEAN[c]) / STD[c];
                }
            }
        }
        let mut x = Tensor::from_vec(px, (1, 3, mh, mw), &Device::Cpu)?;
        let mut feats: Vec<Tensor> = Vec::with_capacity(self.stages.len());
        for s in &self.stages {
            let y = s.embed.forward(&x)?;
            let (b, c, fh, fw) = y.dims4()?;
            let mut t = s.embed_norm.forward(&y.flatten_from(2)?.transpose(1, 2)?.contiguous()?)?;
            for blk in &s.blocks {
                t = blk.forward(&t, fh, fw)?;
            }
            let t = s.norm.forward(&t)?;
            x = t.transpose(1, 2)?.reshape((b, c, fh, fw))?.contiguous()?;
            feats.push(x.clone());
        }
        let (_, _, gh, gw) = feats[0].dims4()?;
        let mut ups = Vec::with_capacity(feats.len());
        for (f, p) in feats.iter().zip(&self.project) {
            let (b, _, fh, fw) = f.dims4()?;
            let y = p.forward(&f.flatten_from(2)?.transpose(1, 2)?.contiguous()?)?;
            let d = y.dim(2)?;
            let y = y.transpose(1, 2)?.reshape((b, d, fh, fw))?.contiguous()?;
            ups.push(if (fh, fw) == (gh, gw) { y } else { y.upsample_bilinear2d(gh, gw, false)? });
        }
        ups.reverse();
        let y = self.fuse.forward(&Tensor::cat(&ups, 1)?)?;
        let y = self.fuse_norm.forward_t(&y, false)?.relu()?;
        let logits = self.classify.forward(&y)?;
        let prob = candle_nn::ops::softmax(&logits, 1)?;
        let n = prob.dim(1)?;
        Ok((n, gw, gh, prob.flatten_all()?.to_vec1::<f32>()?))
    }
}

/// What Select Sky and the Landscape masks select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Sky,
    Mountains,
    Architecture,
    Vegetation,
    Water,
    NaturalGround,
    ArtificialGround,
}

impl Scene {
    pub const ALL: [Scene; 7] =
        [Scene::Sky, Scene::Mountains, Scene::Architecture, Scene::Vegetation, Scene::Water, Scene::NaturalGround, Scene::ArtificialGround];

    /// The model's classes this takes in (ADE20K names).
    pub fn classes(self) -> &'static [&'static str] {
        match self {
            Scene::Sky => &["sky"],
            Scene::Mountains => &["mountain", "hill", "rock"],
            Scene::Architecture => {
                &["building", "house", "skyscraper", "tower", "bridge", "hovel", "wall", "fence", "column", "awning", "pier", "railing", "windowpane", "door"]
            }
            Scene::Vegetation => &["tree", "grass", "plant", "palm", "flower", "field"],
            Scene::Water => &["water", "sea", "river", "lake", "waterfall", "swimming pool", "fountain"],
            Scene::NaturalGround => &["earth", "sand", "land", "dirt track", "path"],
            Scene::ArtificialGround => &["road", "sidewalk", "floor", "runway", "stairs", "stairway", "step"],
        }
    }
}

/// The mean of `v` (`w × h`) over a (2r+1)-sided box around each cell (edges: the cells there are).
///
/// From a summed-area table in `f64`, built and read on every core with the very additions, in the very order, of the
/// one-thread table (`box_mean_one_thread` in the tests): each row's running sum from its first cell, each column's
/// running sum of those from the top. The table is kept in column stripes ([`Stripes`]) so the stripes are summed down
/// side by side; a stripe starts its rows from their running sum at its first column, found first.
fn box_mean(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    use rayon::prelude::*;
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let t = Stripes::new(w, h);
    // each row's running sum where each stripe starts
    let mut starts = vec![0f64; h * t.count];
    starts.par_chunks_mut(t.count).enumerate().for_each(|(y, s)| {
        let mut row = 0f64;
        for (k, x) in v[y * w..(y + 1) * w].iter().enumerate() {
            if k % STRIPE == 0 {
                s[k / STRIPE] = row;
            }
            row += f64::from(*x);
        }
    });
    // the table, stripe by stripe: (h + 1) rows of the stripe's columns, the first row 0
    let mut table = vec![0f64; (h + 1) * w];
    table.par_chunks_mut((h + 1) * STRIPE).enumerate().for_each(|(k, block)| {
        let (x0, sw) = (k * STRIPE, t.width(k));
        for y in 0..h {
            let mut row = starts[y * t.count + k];
            let (above, here) = block[y * sw..(y + 2) * sw].split_at_mut(sw);
            for (j, x) in v[y * w + x0..y * w + x0 + sw].iter().enumerate() {
                row += f64::from(*x);
                here[j] = above[j] + row;
            }
        }
    });
    let sum = |y: usize, x: usize| t.at(&table, y, x);
    let mut out = vec![0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, o)| {
        let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
        for (x, o) in o.iter_mut().enumerate() {
            let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
            let s = sum(y1, x1) - sum(y0, x1) - sum(y1, x0) + sum(y0, x0);
            *o = (s / ((y1 - y0) * (x1 - x0)) as f64) as f32;
        }
    });
    out
}

/// Columns per stripe of [`box_mean`]'s table.
const STRIPE: usize = 64;

/// Where [`box_mean`]'s summed-area table keeps each value: the `w` columns in stripes of [`STRIPE`] (the last one
/// narrower), each stripe's `h + 1` rows one after the other. Column 0 of the table (nothing summed yet) is not kept.
struct Stripes {
    w: usize,
    h: usize,
    count: usize,
}

impl Stripes {
    fn new(w: usize, h: usize) -> Stripes {
        Stripes { w, h, count: w.div_ceil(STRIPE) }
    }

    /// Columns of stripe `k`.
    fn width(&self, k: usize) -> usize {
        STRIPE.min(self.w - k * STRIPE)
    }

    /// The table's value at row `y` (0..=h) and column `x` (0..=w): the sum of the cells above and left of it.
    fn at(&self, table: &[f64], y: usize, x: usize) -> f64 {
        if x == 0 {
            return 0.0;
        }
        let (k, j) = ((x - 1) / STRIPE, (x - 1) % STRIPE);
        table[k * STRIPE * (self.h + 1) + y * self.width(k) + j]
    }
}

/// A guided filter with a colour guide: `p` smoothed so its edges fall where the picture's do (He, Sun and Tang
/// 2010). `guide`: three `w × h` planes (0..1). Every cell on every core, each worked out as the one-thread filter
/// does (`guided_one_thread` in the tests), so the result is the same to the bit.
fn guided(guide: &[Vec<f32>; 3], p: &[f32], w: usize, h: usize, r: usize, eps: f32) -> Vec<f32> {
    use rayon::prelude::*;
    let n = w * h;
    // (rows of cells per task in the per-cell passes)
    let chunk = w.max(1) * 16;
    let bm = |v: &[f32]| box_mean(v, w, h, r);
    let mean: Vec<Vec<f32>> = guide.iter().map(|g| bm(g)).collect();
    let mean_p = bm(p);
    let prod = |a: &[f32], b: &[f32]| -> Vec<f32> { a.par_iter().zip(b).map(|(x, y)| x * y).collect() };
    let cov_p: Vec<Vec<f32>> = (0..3).map(|c| bm(&prod(&guide[c], p))).collect();
    // the guide's covariance in each window: rr rg rb gg gb bb
    let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
    let var: Vec<Vec<f32>> = pairs.iter().map(|(a, b)| bm(&prod(&guide[*a], &guide[*b]))).collect();
    let [mut a0, mut a1, mut a2] = [vec![0f32; n], vec![0f32; n], vec![0f32; n]];
    let mut b = vec![0f32; n];
    a0.par_chunks_mut(chunk).zip(a1.par_chunks_mut(chunk)).zip(a2.par_chunks_mut(chunk)).zip(b.par_chunks_mut(chunk)).enumerate().for_each(
        |(ci, (((a0, a1), a2), b))| {
            for j in 0..b.len() {
                let i = ci * chunk + j;
                let m = [mean[0][i], mean[1][i], mean[2][i]];
                let s = |k: usize| var[k][i] - m[pairs[k].0] * m[pairs[k].1];
                let (rr, rg, rb, gg, gb, bb) = (s(0) + eps, s(1), s(2), s(3) + eps, s(4), s(5) + eps);
                let c = [cov_p[0][i] - m[0] * mean_p[i], cov_p[1][i] - m[1] * mean_p[i], cov_p[2][i] - m[2] * mean_p[i]];
                // the inverse of the symmetric 3 × 3
                let (i00, i01, i02) = (gg * bb - gb * gb, rb * gb - rg * bb, rg * gb - rb * gg);
                let (i11, i12, i22) = (rr * bb - rb * rb, rb * rg - rr * gb, rr * gg - rg * rg);
                let det = rr * i00 + rg * i01 + rb * i02;
                let d = if det.abs() > 1e-20 { 1.0 / det } else { 0.0 };
                let v = [(i00 * c[0] + i01 * c[1] + i02 * c[2]) * d, (i01 * c[0] + i11 * c[1] + i12 * c[2]) * d, (i02 * c[0] + i12 * c[1] + i22 * c[2]) * d];
                b[j] = mean_p[i] - v[0] * m[0] - v[1] * m[1] - v[2] * m[2];
                (a0[j], a1[j], a2[j]) = (v[0], v[1], v[2]);
            }
        },
    );
    drop((mean_p, cov_p, var));
    let ma: Vec<Vec<f32>> = [a0, a1, a2].iter().map(|v| bm(v)).collect();
    let mb = bm(&b);
    (0..n).into_par_iter().map(|i| (ma[0][i] * guide[0][i] + ma[1][i] * guide[1][i] + ma[2][i] * guide[2][i] + mb[i]).clamp(0.0, 1.0)).collect()
}

/// A model's soft coverage (`side × side`, 0..1, over the picture stretched to a square) with its edge fitted to the
/// edges of the `rgb` picture (`w × h`, 8-bit sRGB) it was made from and then made `steep` times as sharp: a matte
/// that fades over many cells becomes one that turns where the picture's colours turn (LightCraft Classic). The
/// window is `side / 170` cells, as for the scene model's selections.
pub fn fit_edges(rgb: &[u8], w: usize, h: usize, cov: &[f32], side: usize, steep: f32) -> Vec<f32> {
    if w == 0 || h == 0 || side == 0 || rgb.len() != w * h * 3 || cov.len() != side * side {
        return cov.to_vec();
    }
    let guide = guide_of(rgb, w, h, side);
    let fitted = guided(&guide, cov, side, side, (side / 170).max(2), 1e-4);
    use rayon::prelude::*;
    fitted.par_iter().map(|v| ((v - 0.5) * steep + 0.5).clamp(0.0, 1.0)).collect()
}

/// [`fit_edges`] for a person's matte, which is weak where they are in shadow: give it a gentle `steep` (1.25) and a
/// plateau of 0.45 (a shaded arm Vision is unsure of) stays about 0.45 instead of being pushed out, and nothing the
/// model surely selects (0.5 and up) comes out less selected than the model had it.
pub fn fit_person_edges(rgb: &[u8], w: usize, h: usize, cov: &[f32], side: usize, steep: f32) -> Vec<f32> {
    if w == 0 || h == 0 || side == 0 || rgb.len() != w * h * 3 || cov.len() != side * side {
        return cov.to_vec();
    }
    let guide = guide_of(rgb, w, h, side);
    let fitted = guided(&guide, cov, side, side, (side / 170).max(2), 1e-4);
    use rayon::prelude::*;
    fitted
        .par_iter()
        .zip(cov)
        .map(|(v, c)| {
            let v = ((v - 0.5) * steep + 0.5).clamp(0.0, 1.0);
            if *c >= 0.5 { v.max(*c) } else { v }
        })
        .collect()
}

/// The picture's colours on a `side × side` grid: what edges are fitted to.
fn guide_of(rgb: &[u8], w: usize, h: usize, side: usize) -> [Vec<f32>; 3] {
    use rayon::prelude::*;
    let plane = |c: usize| -> Vec<f32> {
        let mut out = vec![0f32; side * side];
        out.par_chunks_mut(side.max(1)).enumerate().for_each(|(y, row)| {
            let sy = ((y as f32 + 0.5) * h as f32 / side as f32) as usize;
            for (x, o) in row.iter_mut().enumerate() {
                let sx = ((x as f32 + 0.5) * w as f32 / side as f32) as usize;
                *o = f32::from(rgb[(sy.min(h - 1) * w + sx.min(w - 1)) * 3 + c]) / 255.0;
            }
        });
        out
    };
    [plane(0), plane(1), plane(2)]
}

impl SegFormer {
    /// The coverage (0..1, `side × side` over the picture stretched to a square) of each of `wanted` in an `rgb`
    /// picture (`w × h`, 8-bit sRGB); `None` for one the picture has none of. The model runs once for all of them,
    /// and each selection's edge is then fitted to the picture's own edges.
    pub fn select(&self, rgb: &[u8], w: usize, h: usize, wanted: &[Scene], side: usize) -> Result<Vec<Option<Vec<f32>>>> {
        let (n, gw, gh, prob) = self.classes(rgb, w, h)?;
        if side == 0 || prob.len() != n * gw * gh {
            return Err(Error::Model("the scene model gave no classes".into()));
        }
        // the picture's brightness on the stored grid: what the edges are fitted to
        let guide = guide_of(rgb, w, h, side);
        let mut out = Vec::with_capacity(wanted.len());
        for scene in wanted {
            let ids: Vec<usize> = self.labels.iter().enumerate().filter(|(_, l)| scene.classes().contains(&l.as_str())).map(|(i, _)| i).collect();
            let mut p = vec![0f32; gw * gh];
            for id in &ids {
                p.iter_mut().zip(&prob[id * gw * gh..(id + 1) * gw * gh]).for_each(|(a, b)| *a += b);
            }
            // enough of the picture, surely enough, to be worth a mask
            let sure = p.iter().filter(|v| **v > 0.5).count();
            if ids.is_empty() || sure * 400 < gw * gh {
                out.push(None);
                continue;
            }
            let mut up = vec![0f32; side * side];
            for y in 0..side {
                let fy = ((y as f32 + 0.5) * gh as f32 / side as f32 - 0.5).clamp(0.0, (gh - 1) as f32);
                let (y0, ty) = (fy as usize, fy - (fy as usize) as f32);
                let y1 = (y0 + 1).min(gh - 1);
                for x in 0..side {
                    let fx = ((x as f32 + 0.5) * gw as f32 / side as f32 - 0.5).clamp(0.0, (gw - 1) as f32);
                    let (x0, tx) = (fx as usize, fx - (fx as usize) as f32);
                    let x1 = (x0 + 1).min(gw - 1);
                    let top = p[y0 * gw + x0] + (p[y0 * gw + x1] - p[y0 * gw + x0]) * tx;
                    let bot = p[y1 * gw + x0] + (p[y1 * gw + x1] - p[y1 * gw + x0]) * tx;
                    up[y * side + x] = top + (bot - top) * ty;
                }
            }
            // the model's edge is a quarter of its input's resolution: fit it to the picture's, then make the sure parts sure
            let r = (side / 170).max(2);
            let fitted = guided(&guide, &up, side, side, r, 1e-4);
            out.push(Some(fitted.iter().map(|v| ((v - 0.5) * 2.0 + 0.5).clamp(0.0, 1.0)).collect()));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod person_edge_tests {
    /// A dark, flat picture (a person in shadow: nothing for the fit to follow) under a matte with a sure middle and a
    /// plateau of 0.45 around it, as Vision gives for a shaded arm.
    fn shaded(side: usize) -> (Vec<u8>, Vec<f32>) {
        let rgb = vec![18u8; side * side * 3];
        let cov = (0..side * side)
            .map(|i| {
                let (x, y) = (i % side, i / side);
                if (24..40).contains(&x) && (24..40).contains(&y) {
                    0.9
                } else if (8..56).contains(&x) && (8..56).contains(&y) {
                    0.45
                } else {
                    0.0
                }
            })
            .collect();
        (rgb, cov)
    }

    #[test]
    fn a_person_s_unsure_plateau_is_kept() {
        let side = 64;
        let (rgb, cov) = shaded(side);
        let at = |v: &[f32], x: usize, y: usize| v[y * side + x];
        let gentle = super::fit_person_edges(&rgb, side, side, &cov, side, 1.25);
        // the 0.45 plateau stays about 0.45 (the subject fit pushes it to under 0.4)
        assert!(at(&gentle, 14, 14) >= 0.43, "plateau: {}", at(&gentle, 14, 14));
        assert!(at(&super::fit_edges(&rgb, side, side, &cov, side, 2.5), 14, 14) < 0.4);
        // the sure middle is never made less sure than the model had it, and outside stays out
        assert!(at(&gentle, 32, 32) >= 0.9, "middle: {}", at(&gentle, 32, 32));
        assert!(at(&gentle, 1, 1) < 0.05, "outside: {}", at(&gentle, 1, 1));
    }
}

#[cfg(test)]
mod parallel_tests {
    use super::*;

    /// The summed-area box mean as it was before it ran on every core: the reference the parallel one must equal.
    fn box_mean_one_thread(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
        let mut sum = vec![0f64; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0f64;
            for x in 0..w {
                row += f64::from(v[y * w + x]);
                sum[(y + 1) * (w + 1) + x + 1] = sum[y * (w + 1) + x + 1] + row;
            }
        }
        let mut out = vec![0f32; w * h];
        for y in 0..h {
            let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
                let s = sum[y1 * (w + 1) + x1] - sum[y0 * (w + 1) + x1] - sum[y1 * (w + 1) + x0] + sum[y0 * (w + 1) + x0];
                out[y * w + x] = (s / ((y1 - y0) * (x1 - x0)) as f64) as f32;
            }
        }
        out
    }

    /// The guided filter as it was before it ran on every core (on [`box_mean_one_thread`]).
    fn guided_one_thread(guide: &[Vec<f32>; 3], p: &[f32], w: usize, h: usize, r: usize, eps: f32) -> Vec<f32> {
        let n = w * h;
        let bm = |v: &[f32]| box_mean_one_thread(v, w, h, r);
        let mean: Vec<Vec<f32>> = guide.iter().map(|g| bm(g)).collect();
        let mean_p = bm(p);
        let prod = |a: &[f32], b: &[f32]| -> Vec<f32> { a.iter().zip(b).map(|(x, y)| x * y).collect() };
        let cov_p: Vec<Vec<f32>> = (0..3).map(|c| bm(&prod(&guide[c], p))).collect();
        let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
        let var: Vec<Vec<f32>> = pairs.iter().map(|(a, b)| bm(&prod(&guide[*a], &guide[*b]))).collect();
        let mut a = [vec![0f32; n], vec![0f32; n], vec![0f32; n]];
        let mut b = vec![0f32; n];
        for i in 0..n {
            let m = [mean[0][i], mean[1][i], mean[2][i]];
            let s = |k: usize| var[k][i] - m[pairs[k].0] * m[pairs[k].1];
            let (rr, rg, rb, gg, gb, bb) = (s(0) + eps, s(1), s(2), s(3) + eps, s(4), s(5) + eps);
            let c = [cov_p[0][i] - m[0] * mean_p[i], cov_p[1][i] - m[1] * mean_p[i], cov_p[2][i] - m[2] * mean_p[i]];
            let (i00, i01, i02) = (gg * bb - gb * gb, rb * gb - rg * bb, rg * gb - rb * gg);
            let (i11, i12, i22) = (rr * bb - rb * rb, rb * rg - rr * gb, rr * gg - rg * rg);
            let det = rr * i00 + rg * i01 + rb * i02;
            let d = if det.abs() > 1e-20 { 1.0 / det } else { 0.0 };
            let v = [(i00 * c[0] + i01 * c[1] + i02 * c[2]) * d, (i01 * c[0] + i11 * c[1] + i12 * c[2]) * d, (i02 * c[0] + i12 * c[1] + i22 * c[2]) * d];
            b[i] = mean_p[i] - v[0] * m[0] - v[1] * m[1] - v[2] * m[2];
            for k in 0..3 {
                a[k][i] = v[k];
            }
        }
        let ma: Vec<Vec<f32>> = a.iter().map(|v| bm(v)).collect();
        let mb = bm(&b);
        (0..n).map(|i| (ma[0][i] * guide[0][i] + ma[1][i] * guide[1][i] + ma[2][i] * guide[2][i] + mb[i]).clamp(0.0, 1.0)).collect()
    }

    /// The guide as it was sampled before ([`guide_of`] on one thread).
    fn guide_of_one_thread(rgb: &[u8], w: usize, h: usize, side: usize) -> [Vec<f32>; 3] {
        let mut guide = [vec![0f32; side * side], vec![0f32; side * side], vec![0f32; side * side]];
        for y in 0..side {
            let sy = ((y as f32 + 0.5) * h as f32 / side as f32) as usize;
            for x in 0..side {
                let sx = ((x as f32 + 0.5) * w as f32 / side as f32) as usize;
                let i = (sy.min(h - 1) * w + sx.min(w - 1)) * 3;
                for c in 0..3 {
                    guide[c][y * side + x] = f32::from(rgb[i + c]) / 255.0;
                }
            }
        }
        guide
    }

    /// A small deterministic noise source (xorshift).
    fn noise(seed: u64) -> impl FnMut() -> f32 {
        let mut s = seed | 1;
        move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 40) as f32 / (1u64 << 24) as f32
        }
    }

    fn bits(v: &[f32]) -> Vec<u32> {
        v.iter().map(|x| x.to_bits()).collect()
    }

    #[test]
    fn the_box_mean_on_every_core_is_the_one_thread_s_to_the_bit() {
        // widths on, under and over a stripe's, a stripe and a bit, several stripes and a ragged last one; tall and
        // flat; boxes wider than the picture; values of both signs, large and tiny (the sums' rounding shows)
        for (w, h) in [(1, 1), (3, 2), (63, 5), (64, 7), (65, 9), (130, 3), (200, 41), (257, 64), (12, 300)] {
            for r in [0, 1, 2, 12, 400] {
                let mut n = noise((w * 1000 + h * 7 + r) as u64);
                let v: Vec<f32> = (0..w * h).map(|i| (n() - 0.4) * if i % 7 == 0 { 3.0e4 } else { 1.0e-3 }).collect();
                assert_eq!(bits(&box_mean(&v, w, h, r)), bits(&box_mean_one_thread(&v, w, h, r)), "{w}x{h} r {r}");
            }
        }
        assert!(box_mean(&[], 0, 5, 2).is_empty());
    }

    #[test]
    fn the_edge_fit_on_every_core_is_the_one_thread_s_to_the_bit() {
        // pictures of other sizes than the grid (a portrait and a landscape one) under a soft matte with a hard edge
        for (w, h, side) in [(90, 135, 150), (211, 140, 130), (64, 64, 64)] {
            let mut n = noise((w * h + side) as u64);
            let rgb: Vec<u8> = (0..w * h * 3).map(|i| if (i / 3) % w < w / 2 { (n() * 255.0) as u8 } else { 200 + (n() * 40.0) as u8 }).collect();
            let cov: Vec<f32> = (0..side * side)
                .map(|i| {
                    let (x, y) = (i % side, i / side);
                    let d = ((x as f32 - side as f32 / 2.0).powi(2) + (y as f32 - side as f32 / 2.0).powi(2)).sqrt() / side as f32;
                    ((0.35 - d) * 6.0 + 0.5 + (n() - 0.5) * 0.1).clamp(0.0, 1.0)
                })
                .collect();
            let guide = guide_of(&rgb, w, h, side);
            let one = guide_of_one_thread(&rgb, w, h, side);
            for c in 0..3 {
                assert_eq!(bits(&guide[c]), bits(&one[c]), "guide {c} of {w}x{h}");
            }
            let r = (side / 170).max(2);
            let fitted = guided(&guide, &cov, side, side, r, 1e-4);
            assert_eq!(bits(&fitted), bits(&guided_one_thread(&one, &cov, side, side, r, 1e-4)), "{w}x{h} on {side}");
            let subject: Vec<f32> = guided_one_thread(&one, &cov, side, side, r, 1e-4).iter().map(|v| ((v - 0.5) * 2.5 + 0.5).clamp(0.0, 1.0)).collect();
            assert_eq!(bits(&fit_edges(&rgb, w, h, &cov, side, 2.5)), bits(&subject));
            let person: Vec<f32> = guided_one_thread(&one, &cov, side, side, r, 1e-4)
                .iter()
                .zip(&cov)
                .map(|(v, c)| {
                    let v = ((v - 0.5) * 1.25 + 0.5).clamp(0.0, 1.0);
                    if *c >= 0.5 { v.max(*c) } else { v }
                })
                .collect();
            assert_eq!(bits(&fit_person_edges(&rgb, w, h, &cov, side, 1.25)), bits(&person));
        }
    }
}
