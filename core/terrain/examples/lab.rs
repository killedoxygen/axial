//! Makes land of a world that the lab wrote down: how long it takes, and a sum of its blocks.
use axial_terrain::{Structures, Workshop, World};
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let bytes = std::fs::read(args.next().expect("a world")).expect("its file");
    let across: i32 = args.next().and_then(|n| n.parse().ok()).unwrap_or(20);
    let world = World::take(&bytes);
    if across == 0 {
        print!("{}", world.show());
        return;
    }
    let mut shop = Workshop::default();
    let mut sum = 0u64;
    let ground = Structures::default();
    let mut times = Vec::new();
    for place in [[0, 0], [3000, -2000], [-9000, 12000], [40000, 8000]] {
        for x in 0..across {
            for z in 0..across {
                let begun = Instant::now();
                world.make(
                    &mut shop,
                    [(place[0] + x) * 16, (place[1] + z) * 16],
                    &ground,
                );
                times.push(begun.elapsed().as_micros() as u64);
                for block in &shop.blocks {
                    sum = sum.wrapping_mul(31).wrapping_add(u64::from(*block));
                }
                sum = sum.wrapping_mul(31).wrapping_add(shop.flowing.len() as u64);
            }
        }
    }
    let all: u64 = times.iter().sum();
    times.sort_unstable();
    println!(
        "{sum:016x} {} chunks, mean {} us, half {}, one in ten {}",
        times.len(),
        all / times.len() as u64,
        times[times.len() / 2],
        times[times.len() * 9 / 10]
    );
}
