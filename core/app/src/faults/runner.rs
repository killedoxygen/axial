//! The starts of one search, and what they show the player meanwhile.

use super::{
    evidence::{self, How, Left},
    finder::{Finder, mods_of},
    fix, folder,
    model::{FaultPlace, FaultState, FineCause, SearchStep},
    pack::{Pack, Set},
    search::{End, Search, Start, Starts, starts_left},
};
use crate::{
    instances::model::InstanceId,
    launch::{
        mods::ModSet,
        tool::{Stop, blocking},
        trial::{Contents, End as TrialEnd, Ended, NoStart},
    },
    tasks::CancellationToken,
};
use std::{collections::BTreeSet, io, sync::Arc, time::Duration};

const WAITS: Duration = Duration::from_millis(500);

pub(super) struct Runner {
    pub(super) finder: Finder,
    pub(super) id: InstanceId,
    pub(super) pack: Arc<Pack>,
    pub(super) mods: ModSet,
    pub(super) world: Option<String>,
    pub(super) cancel: CancellationToken,
    pub(super) took: Vec<Duration>,
    /// Mods that could not change the game while it started.
    pub(super) misfits: Set,
}

impl Runner {
    pub(super) async fn search(&mut self, changed: Set, was_faster: bool) -> Option<FaultState> {
        let pack = self.pack.clone();
        let has_bare = self.world.is_none();
        let end = Search::new(&pack, self, changed, has_bare).run().await?;
        Some(match end {
            End::Fine if self.world.is_some() => FaultState::Fine {
                cause: FineCause::WorldStays,
            },
            End::Fine if was_faster => FaultState::Fine {
                cause: FineCause::FasterStart,
            },
            End::Fine => FaultState::Fine {
                cause: FineCause::NotAgain,
            },
            End::NotMods => {
                self.show(&Set::new(), SearchStep::Settings);
                let without = folder::GAME_SETTINGS.map(str::to_owned).into();
                let contents = Contents {
                    without,
                    ..self.contents(&Set::new())
                };
                FaultState::NotMods {
                    helps_fresh_settings: self.helps(contents).await,
                }
            }
            End::Found(groups) => self.settle(&groups).await,
        })
    }

    /// The culprits are known. Two more starts can tell what helps.
    async fn settle(&mut self, groups: &[Set]) -> FaultState {
        let pack = self.pack.clone();
        let culprits: Set = groups.iter().flatten().copied().collect();
        if let ([one], false) = (
            &culprits.iter().copied().collect::<Vec<_>>()[..],
            culprits.is_subset(&self.misfits),
        ) {
            let (finder, id, pack, one) =
                (self.finder.clone(), self.id.clone(), pack.clone(), *one);
            let culprit = mods_of(&pack, [one]).pop();
            let files = blocking(move || {
                let admitted = finder.instances.admit_read(&id);
                let admitted = admitted.map_err(io::Error::other)?;
                Ok(folder::settings_of(admitted.game_directory(), &pack, one))
            });
            let without: BTreeSet<_> = files.await.unwrap_or_default().into_iter().collect();
            if let (Some(culprit), false) = (culprit, without.is_empty()) {
                self.show(&culprits, SearchStep::Settings);
                let contents = Contents {
                    without,
                    ..self.contents(&self.pack.all())
                };
                if self.helps(contents).await {
                    return FaultState::Settings { culprit };
                }
            }
        }
        self.show(&culprits, SearchStep::Update);
        let mut fix = Vec::new();
        if let Some(plan) = fix::plan(&self.finder, &self.id, &pack, groups, &self.cancel).await {
            let mut contents = self.contents(&pack.all());
            contents.mods.retain(|file| !plan.replaced.contains(file));
            contents.extra = plan.files;
            if self.helps(contents).await {
                fix = plan.steps;
            }
        }
        FaultState::Found {
            groups: groups
                .iter()
                .map(|group| mods_of(&pack, group.iter().copied()))
                .collect(),
            fix,
        }
    }

    async fn helps(&mut self, contents: Contents) -> bool {
        let ended = self.once(contents).await;
        ended.is_some_and(|ended| ended.end == TrialEnd::Good)
    }

    fn contents(&self, set: &Set) -> Contents {
        Contents {
            mods: set
                .iter()
                .map(|i| self.pack.mods[*i].file.clone())
                .collect(),
            world: self.world.clone(),
            ..Contents::default()
        }
    }

    fn show(&self, left: &Set, step: SearchStep) {
        let each = match &self.took[..] {
            [] => each_start(self.pack.mods.len(), self.world.is_some()),
            took => took.iter().sum::<Duration>() / took.len() as u32,
        };
        let starts = match step {
            SearchStep::Mods => starts_left(left.len()),
            SearchStep::Settings | SearchStep::Update => 1,
        };
        let state = FaultState::Searching {
            left: left
                .iter()
                .map(|i| self.pack.mods[*i].file.clone())
                .collect(),
            seconds: (each * starts).as_secs() as u32,
            is_paused: false,
            step,
        };
        self.finder
            .publish(&self.id, |record| record.view.state = state);
    }

    fn pause(&self, pauses: bool) {
        self.finder.publish(&self.id, |record| {
            if let FaultState::Searching { is_paused, .. } = &mut record.view.state {
                *is_paused = pauses;
            }
        });
    }

    /// Waits for games and installations. False when the search has to end.
    async fn is_free(&self) -> bool {
        if self.finder.launch.is_needed_elsewhere() {
            self.pause(true);
            while self.finder.launch.is_needed_elsewhere() {
                tokio::select! {
                    () = self.cancel.cancelled() => return false,
                    () = tokio::time::sleep(WAITS) => (),
                }
            }
            self.pause(false);
        }
        let mods = self.mods.clone();
        !self.cancel.is_cancelled() && blocking(move || Ok(mods.valid())).await.unwrap_or(false)
    }

    /// One start, again if something more important came between.
    async fn once(&mut self, contents: Contents) -> Option<Ended> {
        let (launch, cancel) = (self.finder.launch.clone(), self.cancel.clone());
        let stop: Stop = Arc::new(move || cancel.is_cancelled() || launch.is_needed_elsewhere());
        while self.is_free().await {
            let launch = &self.finder.launch;
            let start = launch.try_start(&self.id, contents.clone(), &self.cancel, stop.clone());
            match Box::pin(start).await {
                Ok(ended) => {
                    self.took.push(ended.took);
                    return Some(ended);
                }
                Err(NoStart::Stopped) => (),
                Err(NoStart::Impossible) => return None,
            }
        }
        None
    }
}

impl Starts for Runner {
    async fn start(&mut self, set: &Set, left: &Set) -> Option<Start> {
        self.show(left, SearchStep::Mods);
        let ended = self.once(self.contents(set)).await?;
        if ended.end == TrialEnd::Good {
            return Some(Start {
                is_good: true,
                ..Start::default()
            });
        }
        // Only what was there can be at fault.
        let there: Vec<_> = set.iter().copied().collect();
        let part = there.iter().map(|i| self.pack.mods[*i].clone()).collect();
        let part = Pack::of(part);
        let left = Left {
            log: ended.log,
            report: ended.report,
        };
        let reading = evidence::read(&left, &part);
        let named = reading.named();
        let misfits = named.iter().filter(|point| point.how == How::Mixin);
        self.misfits.extend(misfits.map(|point| there[point.who]));
        Some(Start {
            is_good: false,
            signature: match ended.end {
                TrialEnd::Silent if reading.kind.is_none() => "silent".into(),
                _ => reading.signature.clone(),
            },
            rivals: reading.rivals.map(|(a, b)| (there[a], there[b])),
            named: named.iter().map(|point| there[point.who]).collect(),
            undeclared: reading.undeclared(&self.pack, &there),
        })
    }
}

/// About how long one start of a game with this many mods takes.
fn each_start(mods: usize, has_world: bool) -> Duration {
    let world = if has_world { 20.0 } else { 0.0 };
    Duration::from_secs_f64(6.0 + 0.05 * mods as f64 + world)
}

pub(super) fn estimate(mods: usize, place: &FaultPlace) -> [u32; 2] {
    let has_world = matches!(place, FaultPlace::World { .. });
    let all = each_start(mods, has_world) * starts_left(mods);
    [0.6, 1.7].map(|part| all.mul_f64(part).as_secs() as u32)
}
