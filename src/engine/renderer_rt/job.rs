//! Progressive rendering job state: tiles, SPP batches and cancellation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::sampling::SampleSequence;

#[derive(Clone, Default)]
pub struct CancellationToken {
    flag: Arc<AtomicBool>,
}

impl CancellationToken {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug)]
pub struct TilePlan {
    pub tile_size: u32,
    pub tiles: Vec<Tile>,
}

impl TilePlan {
    pub fn new(width: u32, height: u32, tile_size: u32) -> Self {
        let tile_size = tile_size.max(1);
        let mut tiles = Vec::new();
        let mut y = 0u32;
        while y < height {
            let mut x = 0u32;
            while x < width {
                tiles.push(Tile {
                    x,
                    y,
                    width: tile_size.min(width - x),
                    height: tile_size.min(height - y),
                });
                x += tile_size;
            }
            y += tile_size;
        }
        Self { tile_size, tiles }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RenderOptions {
    pub max_spp: u32,
    pub samples_per_dispatch: u32,
    pub tile_size: u32,
    pub sample_sequence: SampleSequence,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            max_spp: 64,
            samples_per_dispatch: 1,
            tile_size: 256,
            sample_sequence: SampleSequence::Sobol,
        }
    }
}

impl RenderOptions {
    pub fn validated(self) -> Self {
        Self {
            max_spp: self.max_spp.max(1),
            samples_per_dispatch: self.samples_per_dispatch.clamp(1, 4),
            tile_size: self.tile_size.clamp(16, 1024),
            sample_sequence: self.sample_sequence,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RenderProgress {
    pub spp_done: u32,
    pub samples_per_dispatch: u32,
    pub max_spp: u32,
    pub tile_index: usize,
    pub tile_total: usize,
    pub cancelled: bool,
}

impl RenderProgress {
    pub fn finished(&self) -> bool {
        self.spp_done >= self.max_spp
    }

    pub fn fraction(&self) -> f32 {
        if self.max_spp == 0 {
            return 1.0;
        }
        let span = self.max_spp as f32;
        let within =
            (self.spp_done as f32 + self.tile_index as f32 / self.tile_total.max(1) as f32) / span;
        within.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_plan_covers_the_frame_without_gaps() {
        let plan = TilePlan::new(640, 360, 256);
        assert_eq!(plan.tiles.len(), 6);
        let mut covered = 0usize;
        for tile in &plan.tiles {
            covered += (tile.width * tile.height) as usize;
        }
        assert_eq!(covered, 640 * 360);
        assert_eq!(
            plan.tiles[0],
            Tile {
                x: 0,
                y: 0,
                width: 256,
                height: 256
            }
        );
        assert_eq!(
            plan.tiles[5],
            Tile {
                x: 512,
                y: 256,
                width: 128,
                height: 104
            }
        );
    }

    #[test]
    fn cancellation_token_can_be_cancelled() {
        let token = CancellationToken::default();
        assert!(!token.is_cancelled());
        let clone = token.clone();
        clone.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn options_are_clamped_to_safe_ranges() {
        let options = RenderOptions {
            max_spp: 0,
            samples_per_dispatch: 99,
            tile_size: 0,
            ..RenderOptions::default()
        }
        .validated();
        assert_eq!(options.max_spp, 1);
        assert_eq!(options.samples_per_dispatch, 4);
        assert_eq!(options.tile_size, 16);
    }
}
