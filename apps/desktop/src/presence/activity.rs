//! What friends see on Discord. An activity is made from nothing but these games,
//! so names of instances, accounts and servers can't get into it.
use serde_json::{Value, json};

pub struct Game {
    /// Whether it runs, and doesn't only prepare to.
    pub running: bool,
    pub loader: &'static str,
    pub minecraft: String,
    pub started_at_ms: Option<u64>,
}

/// Without a game there is nothing to show.
pub fn activity(games: &[Game]) -> Option<Value> {
    let running = games.iter().any(|game| game.running);
    let (picture, state) = match games {
        [] => return None,
        [game] if running => ("axial_minecraft", game.version()),
        [game] => ("axial_launching", game.version()),
        _ => ("axial_multi", format!("{} instances", games.len())),
    };
    let mut activity = json!({
        "details": if running { "Playing Minecraft" } else { "Starting Minecraft" },
        "state": state,
        "assets": { "large_image": "axial", "large_text": "Axial Launcher", "small_image": picture },
    });
    if let Some(start) = games.iter().filter_map(|game| game.started_at_ms).min() {
        activity["timestamps"] = json!({ "start": start / 1000 });
    }
    Some(activity)
}

impl Game {
    fn version(&self) -> String {
        if named_by_mojang(&self.minecraft) {
            format!("{} {}", self.loader, self.minecraft)
        } else {
            self.loader.into()
        }
    }
}

/// A version from another launcher can carry a name that the player gave it.
/// Mojang's names have numbers, single letters and these few words, and fewer
/// dots than an address.
fn named_by_mojang(version: &str) -> bool {
    version
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b" .-_".contains(&byte))
        && version.matches('.').count() < 3
        && version
            .split(|letter: char| !letter.is_ascii_alphabetic())
            .all(|word| {
                word.len() < 2
                    || ["pre", "Pre", "Release", "rc", "rd", "inf", "snapshot"].contains(&word)
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(running: bool, started_at_ms: u64) -> Game {
        Game {
            running,
            loader: "Fabric",
            minecraft: "1.21.1".into(),
            started_at_ms: Some(started_at_ms),
        }
    }

    #[test]
    fn a_game_shows_its_loader_version_and_start() {
        let shown = |details, picture| {
            Some(json!({
                "details": details,
                "state": "Fabric 1.21.1",
                "assets": { "large_image": "axial", "large_text": "Axial Launcher", "small_image": picture },
                "timestamps": { "start": 1_781_350_000 },
            }))
        };
        assert_eq!(
            activity(&[game(false, 1_781_350_000_000)]),
            shown("Starting Minecraft", "axial_launching")
        );
        assert_eq!(
            activity(&[game(true, 1_781_350_000_000)]),
            shown("Playing Minecraft", "axial_minecraft")
        );
        assert_eq!(activity(&[]), None);
    }

    #[test]
    fn several_games_show_their_number_and_the_earliest_start() {
        let shown = activity(&[game(true, 2_000), game(false, 1_000)]).unwrap();
        assert_eq!(shown["details"], "Playing Minecraft");
        assert_eq!(shown["state"], "2 instances");
        assert_eq!(shown["timestamps"]["start"], 1);
    }

    #[test]
    fn only_names_from_mojang_are_shown() {
        for public in [
            "26.4.1",
            "26.4-snapshot-10",
            "26.4-rc-2",
            "1.21.11-rc3",
            "1.14.2 Pre-Release 4",
            "24w14a",
            "b1.8.1",
            "a1.0.4_01",
            "rd-132211",
            "inf-20100618",
        ] {
            assert!(named_by_mojang(public), "{public}");
        }
        for private in [
            "Private Modpack 1.21.1",
            "1.21 alice@example.com",
            "b1.8_alice",
            "1.21\nsecret",
            "/1.21",
            "1.21.1-192.0.2.42",
        ] {
            assert!(!named_by_mojang(private), "{private}");
        }
    }
}
