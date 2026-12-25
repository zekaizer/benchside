//! Reads the text in a picture of a screen: Latin letters, Korean, digits and signs.
//! What it reads is a guess. The models are files beside the program ([`FILES`]).

mod find;
mod models;
mod page;
mod search;

pub use image::{Rgb, RgbImage};
pub use models::{Error, FILES, File, Models, Script};
pub use page::{ALIKE, Eyes, Letter, Looked, Page, Piece, Read, Steps, rows, text};
pub use search::{Found, Wanted};

/// Pixels, from the top left corner of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Area {
    pub fn right(&self) -> u32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> u32 {
        self.y + self.height
    }

    /// From one corner to the other, which is outside.
    fn between((left, top): (u32, u32), (right, bottom): (u32, u32)) -> Area {
        Area {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        }
    }

    pub fn touches(&self, other: &Area) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    /// Around both.
    fn with(&self, other: &Area) -> Area {
        Area::between(
            (self.x.min(other.x), self.y.min(other.y)),
            (
                self.right().max(other.right()),
                self.bottom().max(other.bottom()),
            ),
        )
    }

    pub fn middle(&self) -> (u32, u32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }

    pub fn holds(&self, (x, y): (u32, u32)) -> bool {
        (self.x..self.right()).contains(&x) && (self.y..self.bottom()).contains(&y)
    }
}
