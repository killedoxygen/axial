//! The light on a face.

use crate::catalog::{CLEAR, GLOWS, PLACE, SHADE, SOLID};
use crate::{Blend, Rules, STEP};

pub(crate) const LIGHT: u32 = 0xF0_00F0;

/// The four neighbours of a face that meet at its corners.
const AROUND: [[isize; 4]; 6] = {
    const D: isize = STEP[0];
    const U: isize = STEP[1];
    const N: isize = STEP[2];
    const S: isize = STEP[3];
    const W: isize = STEP[4];
    const E: isize = STEP[5];
    [
        [W, E, N, S],
        [E, W, N, S],
        [U, D, E, W],
        [W, E, D, U],
        [U, D, N, S],
        [D, U, N, S],
    ]
};

/// Brightness and light of the four corners of a face, in the order of its corners.
#[derive(Clone, Copy, Default)]
pub(crate) struct Corners {
    /// An index into [`crate::Catalog::corner`].
    pub shade: [u8; 4],
    pub light: [u32; 4],
    /// The same four before they are given to corners, for faces that fill only a part of a side.
    pub around_shade: [u8; 4],
    pub around_light: [u32; 4],
}

/// The middle of four lights when a dark one counts like the darkest of the others.
#[inline(always)]
fn least(tells: [u32; 4]) -> u32 {
    let mut lights = tells.map(|tell| tell & LIGHT);
    if lights.contains(&0) {
        let darkest = lights
            .iter()
            .copied()
            .filter(|&l| l != 0)
            .min()
            .unwrap_or(0);
        lights = lights.map(|l| l.max(darkest));
    }
    for (light, tell) in lights.iter_mut().zip(tells) {
        if tell & GLOWS != 0 {
            *light = LIGHT;
        }
    }
    lights.iter().sum::<u32>() >> 2 & 0xFF_00FF
}

/// The same when sky and blocks count apart.
#[inline(always)]
fn each(tells: [u32; 4]) -> u32 {
    let part = |mask: u32| {
        let lights = tells.map(|tell| tell & mask);
        let darkest = lights.iter().copied().filter(|&l| l != 0).min();
        lights.map(|l| l.max(darkest.unwrap_or(0)))
    };
    let (sky, mut block) = (part(LIGHT & 0xFF_0000), part(LIGHT & 0xFF));
    for (light, tell) in block.iter_mut().zip(tells) {
        if tell & GLOWS != 0 {
            *light = LIGHT & 0xFF;
        }
    }
    (sky.iter().sum::<u32>() + block.iter().sum::<u32>()) >> 2 & 0xFF_00FF
}

/// The middle of four lights, none of them darker than the darkest one that lets light through.
#[inline(always)]
fn open(tells: [u32; 4]) -> u32 {
    let lights = tells.map(|tell| match tell & GLOWS {
        0 => tell & LIGHT,
        _ => LIGHT,
    });
    let part = |mask: u32| {
        let clear = lights
            .iter()
            .zip(tells)
            .filter(|(_, tell)| tell & CLEAR != 0);
        let darkest = clear.map(|(light, _)| light & mask).min().unwrap_or(0);
        lights.iter().map(|l| (l & mask).max(darkest)).sum::<u32>()
    };
    (part(LIGHT & 0xFF_0000) + part(LIGHT & 0xFF)) >> 2 & 0xFF_00FF
}

#[inline(always)]
fn blend(rule: Blend, a: u32, b: u32, c: u32, middle: u32) -> u32 {
    if rule == Blend::Least {
        return least([a, b, c, middle]);
    }
    if rule == Blend::Each {
        return each([a, b, c, middle]);
    }
    if rule == Blend::Open {
        return open([a, b, c, middle]);
    }
    let [a, b, c, middle] = [a, b, c, middle].map(|tell| tell & LIGHT);
    let fill = |n: u32| match rule {
        Blend::Dark => {
            if n == 0 {
                middle
            } else {
                n
            }
        }
        Blend::Sky => {
            if n == 0 {
                middle
            } else if n & 0xF0_0000 == 0 {
                n | middle & 0xFF_0000
            } else {
                n
            }
        }
        Blend::Least | Blend::Each | Blend::Open => unreachable!(),
    };
    if rule == Blend::Sky && middle & 0xF0_0000 <= 0x20_0000 && middle & 0xF0 <= 0x20 {
        return (a + b + c + middle) >> 2 & 0xFF_00FF;
    }
    (fill(a) + fill(b) + fill(c) + middle) >> 2 & 0xFF_00FF
}

/// `walls` says that the face lies in the wall of its block, so its light comes from outside.
#[inline]
pub(crate) fn corners(
    tells: impl Fn(usize) -> u32,
    at: usize,
    side: usize,
    wall: bool,
    rules: &Rules,
) -> Corners {
    let ahead = STEP[side];
    let base = if wall {
        at.wrapping_add_signed(ahead)
    } else {
        at
    };
    let tell = |from: isize| tells(base.wrapping_add_signed(from));
    let d = &AROUND[side];
    let n = [tell(d[0]), tell(d[1]), tell(d[2]), tell(d[3])];
    let open = if rules.edge_beside {
        n.map(|tell| tell & CLEAR)
    } else {
        d.map(|from| tell(from + ahead) & CLEAR)
    };
    let far = if rules.first_corner { n[0] } else { n[1] };
    let c02 = if open[2] | open[0] != 0 {
        tell(d[0] + d[2])
    } else {
        n[0]
    };
    let c03 = if open[3] | open[0] != 0 {
        tell(d[0] + d[3])
    } else {
        n[0]
    };
    let c12 = if open[2] | open[1] != 0 {
        tell(d[1] + d[2])
    } else {
        far
    };
    let c13 = if open[3] | open[1] != 0 {
        tell(d[1] + d[3])
    } else {
        far
    };
    let next = tells(at.wrapping_add_signed(ahead));
    let middle = if rules.own_middle && (!wall || next & SOLID != 0) {
        tells(at)
    } else if wall || next & SOLID == 0 {
        next
    } else {
        tells(at)
    };
    let under = tells(base);

    let shade = |a: u32, b: u32, c: u32| {
        (a & SHADE | (b & SHADE) << 2 | (c & SHADE) << 4 | (under & SHADE) << 6) as u8
    };
    let light = |a: u32, b: u32, c: u32| blend(rules.blend, a, b, c, middle);
    let around_shade = [
        shade(n[3], n[0], c03),
        shade(n[2], n[0], c02),
        shade(n[2], n[1], c12),
        shade(n[3], n[1], c13),
    ];
    let around_light = [
        light(n[3], n[0], c03),
        light(n[2], n[0], c02),
        light(n[2], n[1], c12),
        light(n[3], n[1], c13),
    ];
    let mut result = Corners {
        around_shade,
        around_light,
        ..Corners::default()
    };
    for (i, &to) in PLACE[side].iter().enumerate() {
        result.shade[to] = around_shade[i];
        result.light[to] = around_light[i];
    }
    result
}

/// The light of four corners that lie somewhere on the side.
#[inline]
pub(crate) fn weighted(light: &[u32; 4], weights: &[[f32; 4]; 4]) -> [u32; 4] {
    let sky = light.map(|l| (l >> 16 & 0xFF) as f32);
    let block = light.map(|l| (l & 0xFF) as f32);
    weights.map(|w| {
        let sum = |l: &[f32; 4]| {
            (l[0] * w[0] + l[1] * w[1] + l[2] * w[2] + l[3] * w[3]) as i32 as u32 & 0xFF
        };
        sum(&sky) << 16 | sum(&block)
    })
}
