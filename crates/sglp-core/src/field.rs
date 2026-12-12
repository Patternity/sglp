use std::f64::consts::{FRAC_PI_2, PI, TAU};

use crate::Error;

pub type Rgb8 = [u8; 3];
pub type Direction = [f64; 3];

pub const RIGHT: Direction = [1.0, 0.0, 0.0];
pub const LEFT: Direction = [-1.0, 0.0, 0.0];
pub const FORWARD: Direction = [0.0, 1.0, 0.0];
pub const BEHIND: Direction = [0.0, -1.0, 0.0];
pub const UP: Direction = [0.0, 0.0, 1.0];
pub const DOWN: Direction = [0.0, 0.0, -1.0];

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FieldFormat {
    #[serde(rename = "rgb8-srgb")]
    Rgb8Srgb,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dimensions {
    width: u16,
    height: u16,
}

impl Dimensions {
    pub const SUPPORTED: [Self; 4] = [
        Self {
            width: 16,
            height: 8,
        },
        Self {
            width: 32,
            height: 16,
        },
        Self {
            width: 64,
            height: 32,
        },
        Self {
            width: 128,
            height: 64,
        },
    ];

    pub fn new(width: u16, height: u16) -> Result<Self, Error> {
        Self::SUPPORTED
            .into_iter()
            .find(|size| size.width == width && size.height == height)
            .ok_or(Error::InvalidValue("field dimensions"))
    }

    pub const fn width(self) -> usize {
        self.width as usize
    }

    pub const fn height(self) -> usize {
        self.height as usize
    }

    pub const fn payload_len(self) -> usize {
        self.width() * self.height() * 3
    }

    /// Convert a canonical direction into continuous grid coordinates.
    pub fn coordinates(self, direction: Direction) -> Result<[f64; 2], Error> {
        let [x, y, z] = scaled(direction)?;
        let horizontal = x.hypot(y);
        let last_row = (self.height() - 1) as f64;
        if horizontal == 0.0 {
            return Ok([0.0, if z > 0.0 { 0.0 } else { last_row }]);
        }
        let width = self.width() as f64;
        let u = ((x.atan2(y) + PI) * width / TAU).rem_euclid(width);
        let v = ((FRAC_PI_2 - z.atan2(horizontal)) * last_row / PI).clamp(0.0, last_row);
        Ok([u, v])
    }

    /// Return the canonical unit direction at a discrete sample.
    pub fn direction(self, column: usize, row: usize) -> Option<Direction> {
        if column >= self.width() || row >= self.height() {
            return None;
        }
        if row == 0 {
            return Some(UP);
        }
        if row == self.height() - 1 {
            return Some(DOWN);
        }
        let azimuth = -PI + TAU * column as f64 / self.width() as f64;
        let elevation = FRAC_PI_2 - PI * row as f64 / (self.height() - 1) as f64;
        Some([
            elevation.cos() * azimuth.sin(),
            elevation.cos() * azimuth.cos(),
            elevation.sin(),
        ])
    }
}

fn scaled(direction: Direction) -> Result<Direction, Error> {
    let scale = direction.into_iter().map(f64::abs).fold(0.0, f64::max);
    if scale == 0.0 || !direction.into_iter().all(f64::is_finite) {
        return Err(Error::InvalidValue("direction"));
    }
    Ok(direction.map(|component| component / scale))
}

pub fn normalize(direction: Direction) -> Result<Direction, Error> {
    let [x, y, z] = scaled(direction)?;
    let length = x.hypot(y).hypot(z);
    Ok([x / length, y / length, z / length])
}

/// A borrowed, length-checked interleaved RGB8 field.
#[derive(Clone, Copy, Debug)]
pub struct RgbField<'a> {
    dimensions: Dimensions,
    bytes: &'a [u8],
}

impl<'a> RgbField<'a> {
    pub fn new(dimensions: Dimensions, bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() != dimensions.payload_len() {
            return Err(Error::InvalidLength);
        }
        Ok(Self { dimensions, bytes })
    }

    pub fn uniform(dimensions: Dimensions, color: Rgb8) -> Vec<u8> {
        color.repeat(dimensions.width() * dimensions.height())
    }

    pub fn as_bytes(self) -> &'a [u8] {
        self.bytes
    }

    pub fn dimensions(self) -> Dimensions {
        self.dimensions
    }

    /// Check the producer requirement that each pole row has one uniform color.
    pub fn has_uniform_poles(self) -> bool {
        [0, self.dimensions.height() - 1].into_iter().all(|row| {
            let start = row * self.dimensions.width() * 3;
            let end = start + self.dimensions.width() * 3;
            self.bytes[start..end]
                .chunks_exact(3)
                .all(|rgb| rgb == &self.bytes[start..start + 3])
        })
    }

    fn tap(self, column: usize, row: usize) -> Rgb8 {
        let column = if row == 0 || row == self.dimensions.height() - 1 {
            0
        } else {
            column
        };
        let start = (row * self.dimensions.width() + column) * 3;
        self.bytes[start..start + 3].try_into().unwrap()
    }

    /// Bilinear interpolation in normalized encoded sRGB. Pole taps always use column zero.
    pub fn sample(self, direction: Direction) -> Result<[f64; 3], Error> {
        let [u, v] = self.dimensions.coordinates(direction)?;
        let width = self.dimensions.width();
        let left = u.floor() as usize % width;
        let right = (left + 1) % width;
        let top = v.floor() as usize;
        let bottom = (top + 1).min(self.dimensions.height() - 1);
        let taps = [
            (self.tap(left, top), (1.0 - u.fract()) * (1.0 - v.fract())),
            (self.tap(right, top), u.fract() * (1.0 - v.fract())),
            (self.tap(left, bottom), (1.0 - u.fract()) * v.fract()),
            (self.tap(right, bottom), u.fract() * v.fract()),
        ];
        Ok(std::array::from_fn(|channel| {
            taps.iter()
                .map(|(color, weight)| f64::from(color[channel]) * weight / 255.0)
                .sum()
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lattice_round_trip_across_all_supported_grids() {
        for size in Dimensions::SUPPORTED {
            for row in 0..size.height() {
                for column in 0..size.width() {
                    let [u, v] = size
                        .coordinates(size.direction(column, row).unwrap())
                        .unwrap();
                    let expected_column = if row == 0 || row == size.height() - 1 {
                        0
                    } else {
                        column
                    };
                    let delta = (u - expected_column as f64).abs();
                    assert!(delta.min((size.width() as f64 - delta).abs()) < 1e-10);
                    assert!((v - row as f64).abs() < 1e-10);
                }
            }
        }
    }
}
