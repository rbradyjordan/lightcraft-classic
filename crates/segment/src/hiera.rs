//! SAM 2's image encoder: the Hiera backbone (a hierarchical ViT with windowed attention and
//! query pooling between stages) and its feature pyramid, for the click decoder ([`crate::tracker`]).
//!
//! Modified work (Apache License 2.0, §4(b)): ported by the LightCraft Classic contributors in 2026 from
//! the Python/PyTorch SAM 2 code of Hugging Face Transformers (`models/sam2/modeling_sam2.py`), Copyright The HuggingFace
//! Team and Meta Platforms, Inc.; translated to Rust on candle and restructured. See NOTICE.

use candle_core::{Device, Module, Tensor};
use candle_nn::{Conv2d, Conv2dConfig, LayerNorm, Linear, VarBuilder};

use crate::nn::{linear, ln, sdpa, to_vec};
use crate::{Error, Result};

/// The model's square input.
pub const IMAGE: usize = 1024;
/// The side of the coarsest map the click decoder reads (stride 16).
pub const GRID: usize = 64;
/// FPN channels.
const FPN: usize = 256;
/// Blocks per stage, channels per stage, heads per stage, window per stage (the base-plus model).
struct Shape {
    blocks: Vec<usize>,
    dims: Vec<usize>,
    heads: Vec<usize>,
    windows: Vec<usize>,
    global: Vec<usize>,
}

struct Block {
    ln1: LayerNorm,
    ln2: LayerNorm,
    qkv: Linear,
    out: Linear,
    heads: usize,
    /// The projection of the residual where the channels grow (with 2 × 2 pooling of the queries).
    grow: Option<Linear>,
    window: usize,
    mlp_in: Linear,
    mlp_out: Linear,
}

/// 2 × 2 max pooling of `[B, H, W, C]`.
fn pool(x: &Tensor) -> Result<Tensor> {
    Ok(x.permute((0, 3, 1, 2))?.contiguous()?.max_pool2d(2)?.permute((0, 2, 3, 1))?.contiguous()?)
}

/// `[B, H, W, C]` cut into `window`-sided tiles `[B · n, window, window, C]` (zero-padded right and
/// below), with the padded size.
fn partition(x: &Tensor, window: usize) -> Result<(Tensor, (usize, usize))> {
    let (b, h, w, c) = x.dims4()?;
    let (ph, pw) = ((window - h % window) % window, (window - w % window) % window);
    let x = if ph > 0 { x.pad_with_zeros(1, 0, ph)? } else { x.clone() };
    let x = if pw > 0 { x.pad_with_zeros(2, 0, pw)? } else { x };
    let (hp, wp) = (h + ph, w + pw);
    let x = x.reshape(vec![b, hp / window, window, wp / window, window, c])?;
    let x = x.permute([0usize, 1, 3, 2, 4, 5])?.contiguous()?.reshape((b * (hp / window) * (wp / window), window, window, c))?;
    Ok((x, (hp, wp)))
}

/// The tiles of [`partition`] put back: `[B, h, w, C]`.
fn unpartition(x: &Tensor, window: usize, padded: (usize, usize), size: (usize, usize)) -> Result<Tensor> {
    let (n, _, _, c) = x.dims4()?;
    let (hp, wp) = padded;
    let b = n / ((hp / window) * (wp / window)).max(1);
    let x = x.reshape(vec![b, hp / window, wp / window, window, window, c])?;
    let x = x.permute([0usize, 1, 3, 2, 4, 5])?.contiguous()?.reshape((b, hp, wp, c))?;
    Ok(x.narrow(1, 0, size.0)?.narrow(2, 0, size.1)?.contiguous()?)
}

impl Block {
    fn attention(&self, x: &Tensor) -> Result<Tensor> {
        let (b, h, w, _) = x.dims4()?;
        let qkv = self.qkv.forward(x)?;
        let c = qkv.dim(3)? / 3;
        let hd = c / self.heads;
        let qkv = qkv.reshape(vec![b, h * w, 3, self.heads, hd])?;
        let part = |i: usize| -> Result<Tensor> { Ok(qkv.narrow(2, i, 1)?.squeeze(2)?) };
        let (mut q, k, v) = (part(0)?, part(1)?, part(2)?);
        let (mut oh, mut ow) = (h, w);
        if self.grow.is_some() {
            q = pool(&q.contiguous()?.reshape((b, h, w, c))?)?;
            (oh, ow) = (h / 2, w / 2);
            q = q.reshape((b, oh * ow, self.heads, hd))?;
        }
        let t = |x: &Tensor| -> Result<Tensor> { Ok(x.transpose(1, 2)?.contiguous()?) };
        let o = sdpa(&t(&q)?, &t(&k)?, &t(&v)?, None, (hd as f64).powf(-0.5))?;
        let o = o.transpose(1, 2)?.contiguous()?.reshape((b, oh, ow, c))?;
        Ok(self.out.forward(&o)?)
    }

    fn forward(&self, x: &Tensor) -> Result<Tensor> {
        let normed = self.ln1.forward(x)?;
        let residual = match &self.grow {
            Some(p) => pool(&p.forward(&normed)?)?,
            None => x.clone(),
        };
        let (_, h, w, _) = normed.dims4()?;
        let x = if self.window > 0 {
            let (tiles, padded) = partition(&normed, self.window)?;
            let a = self.attention(&tiles)?;
            if self.grow.is_some() {
                let window = self.window / 2;
                let (_, rh, rw, _) = residual.dims4()?;
                let padded = (rh + (window - rh % window) % window, rw + (window - rw % window) % window);
                unpartition(&a, window, padded, (rh, rw))?
            } else {
                unpartition(&a, self.window, padded, (h, w))?
            }
        } else {
            self.attention(&normed)?
        };
        let x = (residual + x)?;
        let m = self.mlp_out.forward(&self.mlp_in.forward(&self.ln2.forward(&x)?)?.gelu_erf()?)?;
        Ok((x + m)?)
    }
}

/// PyTorch's bicubic resampling (`align_corners=False`, A = −0.75) of one `[c, s, s]` map to `[c, d, d]`.
fn bicubic(src: &[f32], c: usize, s: usize, d: usize) -> Vec<f32> {
    const A: f64 = -0.75;
    let taps: Vec<([usize; 4], [f64; 4])> = (0..d)
        .map(|o| {
            let x = (o as f64 + 0.5) * s as f64 / d as f64 - 0.5;
            let x0 = x.floor();
            let t = x - x0;
            let w = [
                ((A * (t + 1.0) - 5.0 * A) * (t + 1.0) + 8.0 * A) * (t + 1.0) - 4.0 * A,
                ((A + 2.0) * t - (A + 3.0)) * t * t + 1.0,
                ((A + 2.0) * (1.0 - t) - (A + 3.0)) * (1.0 - t) * (1.0 - t) + 1.0,
                ((A * (2.0 - t) - 5.0 * A) * (2.0 - t) + 8.0 * A) * (2.0 - t) - 4.0 * A,
            ];
            let at = |k: i64| (x0 as i64 + k).clamp(0, s as i64 - 1) as usize;
            ([at(-1), at(0), at(1), at(2)], w)
        })
        .collect();
    let mut out = vec![0f32; c * d * d];
    for ch in 0..c {
        // rows first, then columns
        let mut rows = vec![0f64; s * d];
        for y in 0..s {
            for (ox, (ix, w)) in taps.iter().enumerate() {
                let mut acc = 0.0;
                for k in 0..4 {
                    acc += w[k] * f64::from(src.get((ch * s + y) * s + ix[k]).copied().unwrap_or(0.0));
                }
                if let Some(r) = rows.get_mut(y * d + ox) {
                    *r = acc;
                }
            }
        }
        for (oy, (iy, w)) in taps.iter().enumerate() {
            for ox in 0..d {
                let mut acc = 0.0;
                for k in 0..4 {
                    acc += w[k] * rows.get(iy[k] * d + ox).copied().unwrap_or(0.0);
                }
                if let Some(o) = out.get_mut((ch * d + oy) * d + ox) {
                    *o = acc as f32;
                }
            }
        }
    }
    out
}

pub struct Hiera {
    device: Device,
    patch: Conv2d,
    /// The position embedding for the 256 × 256 patch grid, `[1, 256, 256, C]`.
    pos: Tensor,
    blocks: Vec<Block>,
    /// The index of each stage's last block.
    ends: Vec<usize>,
    /// The pyramid's 1 × 1 convolutions, coarsest stage first.
    laterals: Vec<Conv2d>,
    /// What SAM 2 adds to the coarsest map for a single image (no memory of other frames).
    no_memory: Tensor,
}

impl Hiera {
    /// `vb` at the checkpoint's root (`vision_encoder.…`, `no_memory_embedding`).
    pub fn new(vb: VarBuilder) -> Result<Self> {
        let device = vb.device().clone();
        let bb = vb.pp("vision_encoder").pp("backbone");
        // the shape is read from the tensors: the tiny, small, base-plus and large checkpoints all load
        let dim0 = bb.pp("patch_embed").get_unchecked("projection.bias").map(|t| t.dims().first().copied().unwrap_or(0)).unwrap_or(0);
        let shape = match dim0 {
            96 if bb.contains_tensor("blocks.15.attn.qkv.weight") => Shape { blocks: vec![1, 2, 11, 2], dims: vec![96, 192, 384, 768], heads: vec![1, 2, 4, 8], windows: vec![8, 4, 14, 7], global: vec![7, 10, 13] },
            96 => Shape { blocks: vec![1, 2, 7, 2], dims: vec![96, 192, 384, 768], heads: vec![1, 2, 4, 8], windows: vec![8, 4, 14, 7], global: vec![5, 7, 9] },
            112 => Shape { blocks: vec![2, 3, 16, 3], dims: vec![112, 224, 448, 896], heads: vec![2, 4, 8, 16], windows: vec![8, 4, 14, 7], global: vec![12, 16, 20] },
            144 => Shape { blocks: vec![2, 6, 36, 4], dims: vec![144, 288, 576, 1152], heads: vec![2, 4, 8, 16], windows: vec![8, 4, 16, 8], global: vec![23, 33, 43] },
            other => return Err(Error::Model(format!("an unknown SAM 2 backbone ({other} channels)"))),
        };
        let c0 = *shape.dims.first().ok_or_else(|| Error::Model("SAM 2 shape".into()))?;
        let patch = candle_nn::conv2d(3, c0, 7, Conv2dConfig { stride: 4, padding: 3, ..Default::default() }, bb.pp("patch_embed").pp("projection"))?;
        // position: the background embedding stretched to the patch grid, plus the window embedding tiled over it
        let bg = bb.get_unchecked("pos_embed")?;
        let win = bb.get_unchecked("pos_embed_window")?;
        let (bs, ws) = (bg.dim(2)?, win.dim(2)?);
        let side = IMAGE / 4;
        let mut pos = bicubic(&to_vec(&bg)?, c0, bs, side);
        let win = to_vec(&win)?;
        for ch in 0..c0 {
            for y in 0..side {
                for x in 0..side {
                    if let (Some(p), Some(w)) = (pos.get_mut((ch * side + y) * side + x), win.get((ch * ws + y % ws) * ws + x % ws)) {
                        *p += *w;
                    }
                }
            }
        }
        let pos = Tensor::from_vec(pos, (1, c0, side, side), &device)?.permute((0, 2, 3, 1))?.contiguous()?;
        let mut ends = Vec::new();
        let mut total = 0;
        for n in &shape.blocks {
            total += n;
            ends.push(total - 1);
        }
        let mut blocks = Vec::with_capacity(total);
        let mut stage = 0usize;
        for i in 0..total {
            // the window lags a block: a stage's first block still uses the stage before's window
            let window = if shape.global.contains(&i) { 0 } else { shape.windows.get(stage).copied().unwrap_or(0) };
            let dim = shape.dims.get(stage).copied().unwrap_or(c0);
            let grows = i > 0 && ends.contains(&(i - 1));
            if grows {
                stage += 1;
            }
            let out = shape.dims.get(stage).copied().unwrap_or(dim);
            let b = bb.pp(format!("blocks.{i}"));
            blocks.push(Block {
                ln1: ln(dim, 1e-6, b.pp("layer_norm1"))?,
                ln2: ln(out, 1e-6, b.pp("layer_norm2"))?,
                qkv: linear(dim, out * 3, b.pp("attn").pp("qkv"))?,
                out: linear(out, out, b.pp("attn").pp("proj"))?,
                heads: shape.heads.get(stage).copied().unwrap_or(1),
                grow: if grows { Some(linear(dim, out, b.pp("proj"))?) } else { None },
                window,
                mlp_in: linear(out, out * 4, b.pp("mlp").pp("proj_in"))?,
                mlp_out: linear(out * 4, out, b.pp("mlp").pp("proj_out"))?,
            });
        }
        let neck = vb.pp("vision_encoder").pp("neck");
        let laterals = shape
            .dims
            .iter()
            .rev()
            .enumerate()
            .map(|(i, d)| Ok(candle_nn::conv2d(*d, FPN, 1, Conv2dConfig::default(), neck.pp(format!("convs.{i}")))?))
            .collect::<Result<Vec<_>>>()?;
        let no_memory = vb.get_unchecked("no_memory_embedding")?.reshape((1, FPN, 1, 1))?;
        Ok(Self { device, patch, pos, blocks, ends, laterals, no_memory })
    }

    /// The click decoder's three feature levels for `pixels` (`[1, 3, 1024, 1024]`, ImageNet-normalized):
    /// 256, 128 and 64 per side, 256 channels each.
    pub fn forward(&self, pixels: &Tensor) -> Result<Vec<Tensor>> {
        let x = self.patch.forward(&pixels.to_device(&self.device)?)?.permute((0, 2, 3, 1))?.contiguous()?;
        let mut x = (x + &self.pos)?;
        let mut stages = Vec::with_capacity(4);
        for (i, b) in self.blocks.iter().enumerate() {
            x = b.forward(&x)?;
            if self.ends.contains(&i) {
                stages.push(x.permute((0, 3, 1, 2))?.contiguous()?);
            }
        }
        let [s0, s1, s2, s3] = stages.as_slice() else { return Err(Error::Model("SAM 2 backbone stages".into())) };
        let [c3, c2, c1, c0] = self.laterals.as_slice() else { return Err(Error::Model("SAM 2 neck".into())) };
        let top = c3.forward(s3)?;
        let (_, _, h, w) = s2.dims4()?;
        let l2 = (c2.forward(s2)? + top.upsample_nearest2d(h, w)?)?;
        Ok(vec![c0.forward(s0)?, c1.forward(s1)?, l2.broadcast_add(&self.no_memory)?])
    }
}

/// SAM 2's input from the −1..1 pixels [`crate::mask::preprocess`] makes: ImageNet mean and deviation.
pub fn normalize(px: &mut [f32]) {
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const STD: [f32; 3] = [0.229, 0.224, 0.225];
    let plane = px.len() / 3;
    for (i, v) in px.iter_mut().enumerate() {
        let c = (i / plane.max(1)).min(2);
        *v = ((*v + 1.0) * 0.5 - MEAN[c]) / STD[c];
    }
}

/// Bilinear resampling of a square map of logits (`align_corners=False`).
pub fn resize_logits(src: &[f32], s: usize, d: usize) -> Vec<f32> {
    let mut out = vec![0f32; d * d];
    let at = |o: usize| {
        let x = ((o as f32 + 0.5) * s as f32 / d as f32 - 0.5).max(0.0);
        let x0 = (x.floor() as usize).min(s - 1);
        (x0, (x0 + 1).min(s - 1), x - x0 as f32)
    };
    for oy in 0..d {
        let (y0, y1, ty) = at(oy);
        for ox in 0..d {
            let (x0, x1, tx) = at(ox);
            let g = |y: usize, x: usize| src.get(y * s + x).copied().unwrap_or(0.0);
            let top = g(y0, x0) * (1.0 - tx) + g(y0, x1) * tx;
            let bot = g(y1, x0) * (1.0 - tx) + g(y1, x1) * tx;
            if let Some(o) = out.get_mut(oy * d + ox) {
                *o = top * (1.0 - ty) + bot * ty;
            }
        }
    }
    out
}
