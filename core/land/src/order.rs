//! What shines through is drawn from far to near.

use crate::{Layout, Mesh, Rules};

/// Which place of a face counts for its distance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Middle {
    /// The middle of all four corners, and the faces themselves change places.
    Corners,
    /// The middle between two opposite corners, and a list of numbers tells the order.
    Across,
}

impl Mesh {
    /// Sorts a layer as seen from a place inside the coordinates of its section. Faces that are
    /// equally far away keep their order.
    pub fn sort(&mut self, rules: &Rules, layer: usize, eye: [f32; 3]) {
        let count = self.faces.get(layer).map_or(0, |&faces| faces as usize);
        self.keys.clear();
        if count == 0 {
            return;
        }
        let words = &mut self.layers[layer];
        let (stride, size) = match rules.layout {
            Layout::Plain => (7, 28),
            Layout::Directed => (8, 32),
            Layout::Shared { .. } => (8, 8),
            // These are sorted by the game.
            Layout::Packed { .. } => return,
        };
        let float = |at: usize| f32::from_bits(words[at]);
        self.keys.extend((0..count).map(|face| {
            let from = face * size;
            let away: [f32; 3] = std::array::from_fn(|axis| {
                let middle = match (rules.middle, rules.layout) {
                    (Middle::Corners, _) => {
                        let corner = |i: usize| float(from + i * stride + axis);
                        (corner(0) + corner(1) + corner(2) + corner(3)) * 0.25
                    }
                    (Middle::Across, Layout::Shared { .. }) => {
                        let shape = count * size + words[from + 5] as usize * 32 + axis;
                        let packed = words[from] >> (axis * 8) & 0xFF;
                        let place = (packed as i32 - 7) as f32 / 15.0;
                        ((float(shape) + place) + (float(shape + 16) + place)) / 2.0
                    }
                    (Middle::Across, _) => {
                        (float(from + axis) + float(from + 2 * stride + axis)) / 2.0
                    }
                };
                middle - eye[axis]
            });
            let [x, y, z] = away.map(|d| d * d);
            let distance = match rules.middle {
                Middle::Corners => x + y + z,
                Middle::Across => x + (y + z),
            };
            // No distance is below zero, so its bits grow with it. The far ones come first.
            u64::from(!distance.to_bits()) << 32 | face as u64
        }));
        self.keys.sort_unstable();
        if rules.middle == Middle::Corners {
            self.spare.clear();
            for &key in &self.keys {
                let from = key as u32 as usize * size;
                self.spare.extend_from_slice(&words[from..from + size]);
            }
            std::mem::swap(words, &mut self.spare);
        }
    }

    /// The faces of the layer that was sorted last, from far to near.
    pub fn order(&self) -> impl ExactSizeIterator<Item = u32> + '_ {
        self.keys.iter().map(|&key| key as u32)
    }
}
