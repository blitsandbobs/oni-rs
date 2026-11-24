//! Textures: loading PNGs (with their mips), samplers, the animated
//! textures' frames, the overlay's textures and the movie's picture.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::path::Path;

use super::texanim::TexAnim;
use super::{Gpu, Renderer};

/// The world's sampler: repeating, smoothed and mipmapped. (Anisotropic,
/// #97: floors and walls at a slant stay sharp at today's resolutions.)
pub(super) fn level_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        anisotropy_clamp: 16,
        ..Default::default()
    })
}

/// The overlay's sampler: unfiltered, clamped (as the original draws the
/// HUD).
pub(super) fn nearest_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    })
}

/// A texture file's bind group (missing or unreadable: magenta).
pub(super) fn load_texture(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    path: &Path,
) -> wgpu::BindGroup {
    let (w, h, rgba) = load_png(path).unwrap_or_else(|_| (1, 1, vec![255, 0, 255, 255]));
    make_texture_bg(gpu, layout, sampler, w, h, &rgba)
}

pub(super) fn make_texture_bg(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    w: u32,
    h: u32,
    rgba: &[u8],
) -> wgpu::BindGroup {
    // Full mip chain (CPU box-filter) — kills distant-texture shimmer.
    let mips = generate_mips(w, h, rgba.to_vec());
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tex"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, (lw, lh, data)) in mips.iter().enumerate() {
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * lw),
                rows_per_image: Some(*lh),
            },
            wgpu::Extent3d {
                width: *lw,
                height: *lh,
                depth_or_array_layers: 1,
            },
        );
    }
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tex"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Builds a full mip chain by 2×2 box filtering, averaging RGB in **linear**
/// space (sRGB-correct) and alpha directly, down to 1×1.
fn generate_mips(w: u32, h: u32, base: Vec<u8>) -> Vec<(u32, u32, Vec<u8>)> {
    let lut: [f32; 256] = std::array::from_fn(|i| {
        let x = i as f32 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    let to_srgb = |x: f32| -> u8 {
        let v = if x <= 0.0031308 {
            x * 12.92
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        };
        (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    };

    let mut chain = vec![(w, h, base)];
    loop {
        let (pw, ph, prev) = {
            let last = chain.last().unwrap();
            if last.0 == 1 && last.1 == 1 {
                break;
            }
            (last.0, last.1, last.2.clone())
        };
        let (nw, nh) = ((pw / 2).max(1), (ph / 2).max(1));
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let mut acc = [0f32; 4];
                for dy in 0..2 {
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(pw - 1);
                        let sy = (y * 2 + dy).min(ph - 1);
                        let o = ((sy * pw + sx) * 4) as usize;
                        acc[0] += lut[prev[o] as usize];
                        acc[1] += lut[prev[o + 1] as usize];
                        acc[2] += lut[prev[o + 2] as usize];
                        acc[3] += prev[o + 3] as f32 / 255.0;
                    }
                }
                let o = ((y * nw + x) * 4) as usize;
                out[o] = to_srgb(acc[0] / 4.0);
                out[o + 1] = to_srgb(acc[1] / 4.0);
                out[o + 2] = to_srgb(acc[2] / 4.0);
                out[o + 3] = (acc[3] / 4.0 * 255.0 + 0.5) as u8;
            }
        }
        chain.push((nw, nh, out));
    }
    chain
}

/// Loads a PNG as RGBA8.
pub(crate) fn load_png(path: &Path) -> io::Result<(u32, u32, Vec<u8>)> {
    let file = File::open(path)?;
    let decoder = png::Decoder::new(file);
    let mut reader = decoder.read_info().map_err(io::Error::other)?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(io::Error::other)?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => return Err(io::Error::other("unsupported PNG color type")),
    };
    Ok((info.width, info.height, rgba))
}

/// The movie playing's picture: its texture (rewritten each frame), its
/// place in the texture table, its size.
pub(super) struct Movie {
    texture: wgpu::Texture,
    pub(super) index: usize,
    size: (u32, u32),
}

/// An animated texture loaded: its animation, and its frames' indices in
/// the texture table (the first: the texture itself).
pub(super) struct Animated {
    anim: TexAnim,
    frames: Vec<usize>,
}

impl Renderer {
    /// Takes the animated textures (`common/texture_animations.json`) and
    /// loads the frames of those among the scene's and models' textures;
    /// models added later get theirs as they load.
    pub fn attach_texture_anims(&mut self, gpu: &Gpu, anims: &HashMap<String, TexAnim>) {
        self.tex_anims = anims.clone();
        let loaded: Vec<usize> = self.tex_paths.keys().copied().collect();
        for i in loaded {
            self.animate_texture(gpu, i);
        }
    }

    /// The animated textures loaded, by file stem, with the frame each
    /// shows now (sorted by name).
    pub fn animated_textures(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = self
            .animated
            .iter()
            .filter_map(|(i, a)| {
                let stem = self
                    .tex_paths
                    .get(i)?
                    .file_stem()?
                    .to_string_lossy()
                    .into_owned();
                Some((stem, a.anim.frame(self.scene.anim_time, 0)))
            })
            .collect();
        out.sort();
        out.dedup_by(|a, b| a.0 == b.0);
        out
    }

    /// Loads texture `i`'s frames if it animates.
    pub(super) fn animate_texture(&mut self, gpu: &Gpu, i: usize) {
        if self.animated.contains_key(&i) {
            return;
        }
        let Some(stem) = self
            .tex_paths
            .get(&i)
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
        else {
            return;
        };
        let Some(anim) = self.tex_anims.get(&stem).cloned() else {
            return;
        };
        let mut frames = vec![i];
        for f in anim.frames.iter().skip(1) {
            frames.push(self.texture_index(gpu, f));
        }
        self.animated.insert(i, Animated { anim, frames });
    }

    /// The texture showing for texture `i` now: an animated one's frame at
    /// the game time (`M3iResolveTexture`; the level's draws carry no random
    /// index of their own: 0).
    pub(super) fn shown(&self, i: usize) -> usize {
        match self.animated.get(&i) {
            Some(a) => {
                a.frames[a
                    .anim
                    .frame(self.scene.anim_time, 0)
                    .min(a.frames.len() - 1)]
            }
            None => i,
        }
    }

    /// An overlay texture made in memory (`name`: how draws refer to it;
    /// given again, replaced), drawn smoothed or pixel for pixel.
    pub fn overlay_texture(
        &mut self,
        gpu: &Gpu,
        name: &Path,
        w: u32,
        h: u32,
        rgba: &[u8],
        smooth: bool,
    ) {
        let sampler = if smooth { &self.sampler } else { &self.nearest };
        self.tex_bgs
            .push(make_texture_bg(gpu, &self.tex_bgl, sampler, w, h, rgba));
        let i = self.tex_bgs.len() - 1;
        self.overlay_textures.insert(name.to_path_buf(), i);
    }

    /// Whether an overlay texture `name` is there (made or loaded).
    pub fn has_overlay_texture(&self, name: &Path) -> bool {
        self.overlay_textures.contains_key(name)
    }

    /// A texture from a PNG file, loaded once.
    pub(super) fn texture_index(&mut self, gpu: &Gpu, path: &Path) -> usize {
        if let Some(&i) = self.textures_by_path.get(path) {
            return i;
        }
        let (w, h, rgba) = load_png(path).unwrap_or_else(|_| (1, 1, vec![255, 255, 255, 255]));
        self.tex_bgs.push(make_texture_bg(
            gpu,
            &self.tex_bgl,
            &self.sampler,
            w,
            h,
            &rgba,
        ));
        let i = self.tex_bgs.len() - 1;
        self.textures_by_path.insert(path.to_path_buf(), i);
        i
    }

    /// The movie's picture this frame (`w` × `h` RGBA, display values): its
    /// texture made the first time (or at a new size), then rewritten.
    pub fn movie_frame(&mut self, gpu: &Gpu, w: u32, h: u32, rgba: &[u8]) {
        if self.movie.as_ref().is_none_or(|m| m.size != (w, h)) {
            let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("movie"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            // (Smoothed as it is scaled to the window.)
            let bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("movie"),
                layout: &self.tex_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.tex_bgs.push(bg);
            self.movie = Some(Movie {
                texture: tex,
                index: self.tex_bgs.len() - 1,
                size: (w, h),
            });
        }
        let Some(Movie { texture: tex, .. }) = &self.movie else {
            return;
        };
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * w),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
}
