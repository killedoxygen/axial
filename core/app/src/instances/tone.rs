//! The colours of instances. Each has one of 21 tones for life, and the theme's hue turns them all.

/// As `frontend/src/ui/art.css` draws them: seven turns of the hue on grounds of three depths.
const TURNS: [f32; 7] = [0.0, 45.0, -45.0, 22.0, -65.0, 65.0, -22.0];
const GROUNDS: [(f32, f32); 3] = [(0.29, 0.032), (0.40, 0.045), (0.55, 0.052)];
const TONES: usize = 21;

/// Its place in Oklab, where far apart means easy to tell apart.
fn place(tone: usize) -> [f32; 3] {
    let (lightness, chroma) = GROUNDS[tone % 3];
    let hue = TURNS[tone * 2 % 7].to_radians();
    [lightness, chroma * hue.cos(), chroma * hue.sin()]
}

fn apart(a: usize, b: usize) -> f32 {
    let (a, b) = (place(a), place(b));
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

/// The tones that the next instances get beside those with `used`: always one that isn't in
/// use yet, and of these the one furthest from the rest. Past 21 they begin again.
pub(super) fn upcoming(used: impl IntoIterator<Item = u8>) -> Vec<u8> {
    let mut uses = [0; TONES];
    for tone in used {
        uses[usize::from(tone) % TONES] += 1;
    }
    (0..TONES)
        .map(|_| {
            let least = uses.iter().copied().min().unwrap_or_default();
            let room = |tone: &usize| {
                let others = (0..TONES).filter(|&other| uses[other] > least);
                others.fold(f32::MAX, |room, other| room.min(apart(*tone, other)))
            };
            let free = (0..TONES).filter(|&tone| uses[tone] == least);
            let next = free
                .rev()
                .max_by(|a, b| room(a).total_cmp(&room(b)))
                .unwrap_or_default();
            uses[next] += 1;
            next as u8
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::upcoming;

    #[test]
    fn every_tone_is_used_once_before_one_comes_again() {
        let mut used = vec![7, 7, 3];
        for _ in 0..19 {
            used.push(upcoming(used.clone())[0]);
        }
        used.sort();
        assert_eq!(
            used,
            [
                0, 1, 2, 3, 4, 5, 6, 7, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20
            ]
        );
        assert_eq!(upcoming([])[..3], [0, 2, 13]);
    }
}
