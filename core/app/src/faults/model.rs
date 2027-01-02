//! What the player is told about a game that failed. The frontend writes the
//! sentences and offers the actions.

use crate::{content::model::CanonicalId, guard::Sign, instances::model::InstanceId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// What Axial does in the background, and what it found out.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
pub struct Activity {
    /// The instance whose next launch is prepared right now. Nothing prepares one yet.
    pub preparing: Option<InstanceId>,
    pub faults: Vec<Fault>,
}

/// A game with mods that failed or must not start, until the player has decided.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
pub struct Fault {
    pub instance_id: InstanceId,
    pub place: FaultPlace,
    pub mods: usize,
    pub state: FaultState,
    /// What the game wrote about it, for players who want to read it.
    pub evidence: Vec<String>,
    /// What is different since the game last ran well.
    pub changes: Vec<ModChange>,
    /// Seconds that a search takes at least and at most, if there can be one.
    pub search: Option<[u32; 2]>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FaultPlace {
    /// Before the title screen.
    Start,
    /// At the title screen, or in a menu that opens from there.
    Menu,
    World {
        name: String,
    },
    Server,
}

#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FaultState {
    /// These mods look dangerous, so nothing starts until the player decides.
    Dangerous {
        mods: Vec<FaultMod>,
        signs: Vec<Sign>,
        /// The site that they were downloaded from, if it is one and the browser noted it.
        site: Option<String>,
    },
    /// The files that the game left are read.
    Reading,
    /// Files of the game itself are not the ones that were installed.
    Damaged,
    /// Something that a mod needs is missing or does not fit.
    Needs {
        needs: Vec<MissingNeed>,
    },
    /// The game itself names these mods.
    Named {
        is_certain: bool,
        reason: FaultReason,
        mods: Vec<FaultMod>,
    },
    OutOfMemory,
    /// This file crashed. It belongs to the system or to another program.
    Outside {
        file: String,
        /// The game was drawing with it, so it is the graphics driver.
        is_graphics: bool,
    },
    /// A mod was made for a newer Java.
    OldJava {
        mods: Vec<FaultMod>,
    },
    Unclear,
    Searching {
        /// Files of the mods that can still be at fault.
        left: Vec<String>,
        /// What the failed game points at, tried out right now.
        suspect: Option<FaultMod>,
        seconds: u32,
        /// It waits for a game or an installation.
        is_paused: bool,
        step: SearchStep,
    },
    /// Each group fails on its own and only together.
    Found {
        groups: Vec<Vec<FaultMod>>,
        /// With these versions the whole pack started.
        fix: Vec<FixStep>,
        /// Whether something else helps is still tried out.
        is_checking: bool,
    },
    /// The mod works with fresh settings.
    Settings {
        culprit: FaultMod,
    },
    Fine {
        cause: FineCause,
    },
    /// It fails without any mod as well.
    NotMods {
        helps_fresh_settings: bool,
    },
    /// The search could not go on.
    Stopped,
}

impl FaultState {
    /// The game left nothing that proves a cause.
    pub(super) fn is_guess(&self) -> bool {
        match self {
            Self::Unclear => true,
            Self::Named { is_certain, .. } => !is_certain,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FaultReason {
    /// The mod cannot change this version of the game.
    Misfit,
    /// Two mods change the same place, so either works without the other.
    Clash,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SearchStep {
    Mods,
    /// Only the suspect and what it needs.
    Alone,
    Settings,
    Update,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FineCause {
    /// Axial had made this start faster. It does not do so again with these mods.
    FasterStart,
    NotAgain,
    WorldStays,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct FaultMod {
    pub file: String,
    pub name: String,
    /// How many other mods stop working without it.
    pub needed_by: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct MissingNeed {
    /// The mod that asks. Nothing if it is not one of the player's files.
    pub asker: Option<FaultMod>,
    pub asker_id: String,
    pub id: String,
    /// The file that is there but does not fit.
    pub present: Option<FaultMod>,
    pub present_version: Option<String>,
    /// The version it asks for, if that can be said in a few words.
    pub wanted: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct FixStep {
    pub canonical_id: CanonicalId,
    pub version_id: String,
    pub version: String,
    pub title: String,
    /// It joins the pack instead of replacing a file.
    pub is_new: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct ModChange {
    pub file: String,
    pub name: String,
    /// The version from before. Nothing if the mod is new.
    pub before: Option<ModVersion>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
pub struct ModVersion {
    pub canonical_id: CanonicalId,
    pub version_id: String,
    pub version: Option<String>,
}
