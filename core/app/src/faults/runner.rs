//! Runs the starts that a search wishes for, as many at a time as this computer
//! can take, and shows the player what they tell.

use super::{
    evidence::{self, How, Left, Reading},
    finder::{Finder, mods_of},
    fix, folder,
    model::{FaultState, FineCause, FixStep, SearchStep},
    pack::{Mod, Pack, Set},
    search::{Case, End, Failure, Known, Question, Trial, starts_left, wishes},
};
use crate::{
    instances::model::InstanceId,
    launch::{
        bench::{Bench, Contents, Failed, NoStart, Stage, slots},
        mods::ModSet,
        tool::blocking,
    },
    tasks::CancellationToken,
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use std::{
    collections::{BTreeSet, HashMap},
    io,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

const WAITS: Duration = Duration::from_millis(500);

pub(super) struct Runner {
    pub(super) finder: Finder,
    pub(super) id: InstanceId,
    pub(super) case: Case,
    pub(super) mods: ModSet,
    /// The world to open, and how long to stay there.
    pub(super) world: Option<(String, Duration)>,
    /// About how long a whole start takes here.
    pub(super) pace: Duration,
    pub(super) cancel: CancellationToken,
}

/// What the starts so far have shown.
#[derive(Default)]
struct Progress {
    known: Known,
    end: Option<End>,
    took: Vec<Duration>,
    /// The new versions that helped.
    steps: Vec<FixStep>,
    trust: Trust,
}

/// Starts with linked classes are fast. A failure that only they show is not one of the mods.
#[derive(Default)]
struct Trust {
    /// Failures that have nothing to do with them.
    real: BTreeSet<String>,
    /// Starts that failed in a new way and have to do so again without them.
    doubted: HashMap<Trial, String>,
    is_gone: bool,
}

enum Attempt {
    Good(Vec<FixStep>),
    Failed {
        failure: Failure,
        is_helped: bool,
    },
    /// There is nothing to try out.
    Nothing,
}

enum Halt {
    /// Every question has its answer.
    Done,
    /// A game or an installation needs the computer.
    Pause,
    Over,
}

/// How this game failed. `there` are the mods of the whole pack that it had.
pub(super) fn failure(reading: &Reading, stage: Stage, pack: &Pack, there: &[usize]) -> Failure {
    let named = reading.named();
    let misfits = named.iter().filter(|point| point.how == How::Mixin);
    Failure {
        stage,
        signature: reading.signature.clone(),
        misfits: misfits.map(|point| there[point.who]).collect(),
        named: named.iter().map(|point| there[point.who]).collect(),
        rivals: reading.rivals.map(|(a, b)| (there[a], there[b])),
        undeclared: reading.undeclared(pack, there),
    }
}

impl Runner {
    /// Nothing if the search ended before it had an answer.
    pub(super) async fn run(self) -> Option<FaultState> {
        let mut progress = Progress::default();
        self.show(&progress, &wishes(&self.case, &progress.known, 1).1);
        while self.is_free().await {
            let launch = &self.finder.launch;
            let mods = self.files(&self.case.pack.all()).into_iter().collect();
            let bench = launch.bench(&self.id, mods, self.world.clone(), &self.cancel);
            let Some(bench) = Box::pin(bench).await else {
                break;
            };
            let halt = self.work(&bench, &mut progress).await;
            bench.close().await;
            if !matches!(halt, Halt::Pause) {
                break;
            }
        }
        let end = progress.end.take();
        end.map(|end| self.view(&end, &progress, false))
    }

    /// Waits for games and installations. False when the search has to end.
    async fn is_free(&self) -> bool {
        let launch = &self.finder.launch;
        while launch.is_needed_elsewhere() && !self.cancel.is_cancelled() {
            self.finder.publish(&self.id, |state| {
                if let FaultState::Searching { is_paused, .. } = state {
                    *is_paused = true;
                }
            });
            tokio::time::sleep(WAITS).await;
        }
        self.has_same_mods().await
    }

    async fn has_same_mods(&self) -> bool {
        let mods = self.mods.clone();
        !self.cancel.is_cancelled() && blocking(move || Ok(mods.valid())).await.unwrap_or(false)
    }

    /// Keeps the wished starts running until there is nothing left to ask.
    async fn work(&self, bench: &Bench<'_>, progress: &mut Progress) -> Halt {
        let slots = slots(self.case.pack.mods.len());
        let (sender, mut reached) = mpsc::unbounded_channel();
        let mut running = FuturesUnordered::new();
        let mut stops: HashMap<Trial, CancellationToken> = HashMap::new();
        let mut looks = tokio::time::interval(WAITS);
        let mut halt = None;
        loop {
            if halt.is_none() {
                let (end, wishes) = wishes(&self.case, &progress.known, slots);
                progress.end = end;
                self.show(progress, &wishes);
                for (_, stop) in stops
                    .iter()
                    .filter(|(trial, _)| wishes.iter().all(|wish| wish.trial != **trial))
                {
                    stop.cancel();
                }
                if wishes.is_empty() {
                    halt = Some(Halt::Done);
                }
                for Question { trial, .. } in wishes {
                    if stops.len() < slots && !stops.contains_key(&trial) {
                        let stop = CancellationToken::new();
                        stops.insert(trial.clone(), stop.clone());
                        let is_plain =
                            progress.trust.is_gone || progress.trust.doubted.contains_key(&trial);
                        let sender = sender.clone();
                        running.push(async move {
                            let began = Instant::now();
                            let tell = |stage| drop(sender.send((trial.clone(), stage)));
                            let attempt = self.attempt(bench, &trial, is_plain, &stop, tell);
                            let attempt = Box::pin(attempt).await;
                            (trial, attempt, began.elapsed())
                        });
                    }
                }
            }
            if halt.is_some() {
                for stop in stops.values() {
                    stop.cancel();
                }
                if running.is_empty() {
                    return halt.unwrap_or(Halt::Over);
                }
            }
            tokio::select! {
                biased;
                Some((trial, stage)) = reached.recv() => {
                    let answer = progress.known.entry(trial).or_default();
                    answer.stage = answer.stage.max(stage);
                }
                Some((trial, attempt, took)) = running.next() => {
                    stops.remove(&trial);
                    match attempt {
                        Ok(attempt) => {
                            if !matches!(attempt, Attempt::Nothing) {
                                progress.took.push(took);
                            }
                            self.learn(progress, trial, attempt);
                        }
                        Err(NoStart::Stopped) => (),
                        Err(NoStart::Impossible) => halt = Some(Halt::Over),
                    }
                }
                _ = looks.tick(), if halt.is_none() => {
                    if !self.has_same_mods().await {
                        halt = Some(Halt::Over);
                    } else if self.finder.launch.is_needed_elsewhere() {
                        halt = Some(Halt::Pause);
                    }
                }
            }
        }
    }

    fn learn(&self, progress: &mut Progress, trial: Trial, attempt: Attempt) {
        let failure = match attempt {
            Attempt::Good(steps) => {
                progress.steps.extend(steps);
                progress.known.entry(trial).or_default().stage = self.case.goal;
                return;
            }
            Attempt::Nothing => Failure::default(),
            Attempt::Failed { failure, is_helped } => {
                let trust = &mut progress.trust;
                let fault = &self.case.fault;
                let is_real = failure.signature == fault.signature
                    || trust.real.contains(&failure.signature)
                    // The game ended there without a word. Here it had to say why.
                    || fault.named.is_empty()
                        && failure.stage == fault.stage
                        && trial == Trial::With(self.case.pack.all());
                if is_helped && !is_real {
                    // It fails in a new way. Without the linked classes it has to do the same.
                    // How far it came still counts.
                    trust.doubted.insert(trial, failure.signature);
                    return;
                }
                if let Some(doubted) = trust.doubted.remove(&trial) {
                    trust.is_gone |= doubted != failure.signature;
                }
                trust.real.insert(failure.signature.clone());
                failure
            }
        };
        progress.known.entry(trial).or_default().failure = Some(Arc::new(failure));
    }

    fn files(&self, set: &Set) -> BTreeSet<String> {
        let mods = set.iter().map(|i| self.case.pack.mods[*i].file.clone());
        mods.collect()
    }

    /// The classes of every mod that differs from the linked ones, or nothing if no table can help.
    fn others(&self, bench: &Bench<'_>, contents: &Contents) -> Option<Vec<Arc<str>>> {
        let pack = &self.case.pack;
        let differing = bench.linked_mods()?.symmetric_difference(&contents.mods);
        let differing = differing.map(|file| pack.by_file(file).map(|i| pack.mods[i].clone()));
        let extra = contents.extra.iter();
        let extra = extra.map(|(file, bytes)| Some(Mod::read(&pack.loader, file.clone(), bytes)));
        differing
            .chain(extra)
            .map(|found| {
                found
                    .filter(|found| !found.is_deep)
                    .map(|found| found.classes)
            })
            .collect()
    }

    async fn attempt(
        &self,
        bench: &Bench<'_>,
        trial: &Trial,
        is_plain: bool,
        stop: &CancellationToken,
        reached: impl Fn(Stage),
    ) -> Result<Attempt, NoStart> {
        let pack = &self.case.pack;
        let mut contents = Contents::default();
        let mut set = pack.all();
        let mut steps = Vec::new();
        match trial {
            Trial::Plain => (),
            Trial::With(some) => set.clone_from(some),
            Trial::Bare => {
                set.clear();
                contents.without = folder::GAME_SETTINGS.map(str::to_owned).into();
            }
            Trial::Fresh(one) => {
                let (finder, id, pack, one) =
                    (self.finder.clone(), self.id.clone(), pack.clone(), *one);
                let files = blocking(move || {
                    let admitted = finder.instances.admit_read(&id);
                    let admitted = admitted.map_err(io::Error::other)?;
                    Ok(folder::settings_of(admitted.game_directory(), &pack, one))
                });
                contents.without = files.await?.into_iter().collect();
                if contents.without.is_empty() {
                    return Ok(Attempt::Nothing);
                }
            }
            Trial::Updated(groups) => {
                let plan = fix::plan(&self.finder, &self.id, pack, groups, stop).await;
                let Some(plan) = plan else {
                    return Ok(Attempt::Nothing);
                };
                set.retain(|i| !plan.replaced.contains(&pack.mods[*i].file));
                (contents.extra, steps) = (plan.files, plan.steps);
            }
        }
        contents.mods = self.files(&set);
        if !is_plain && *trial != Trial::Plain {
            contents.others = self.others(bench, &contents);
        }
        let is_helped = contents.others.is_some();
        let Some(failed) = bench.start(contents, stop, reached).await? else {
            return Ok(Attempt::Good(steps));
        };
        Ok(Attempt::Failed {
            failure: self.read(failed, set),
            is_helped,
        })
    }

    fn read(&self, failed: Failed, set: Set) -> Failure {
        let pack = &self.case.pack;
        // Only what was there can be at fault.
        let there: Vec<_> = set.into_iter().collect();
        let mods = there.iter().map(|i| pack.mods[*i].clone());
        let part = Pack::of(&pack.loader, mods.collect());
        let left = Left {
            log: failed.log,
            report: failed.report,
            last: failed.last,
        };
        let reading = evidence::read(&left, &part);
        let mut failure = failure(&reading, Stage::of(&left.log), pack, &there);
        if failed.is_silent && failure.signature.is_empty() {
            failure.signature = "silent".into();
        }
        failure
    }

    fn show(&self, progress: &Progress, wishes: &[Question]) {
        let state = match (&progress.end, wishes.first()) {
            (Some(end), next) => self.view(end, progress, next.is_some()),
            (None, Some(next)) => FaultState::Searching {
                left: self.files(&next.left).into_iter().collect(),
                suspect: next
                    .suspect
                    .map(|one| mods_of(&self.case.pack, [one]).remove(0)),
                seconds: self.seconds(progress, next),
                is_paused: false,
                step: match &next.trial {
                    Trial::With(set) if next.suspect.is_some_and(|one| set.contains(&one)) => {
                        SearchStep::Alone
                    }
                    Trial::Fresh(_) | Trial::Bare => SearchStep::Settings,
                    Trial::Updated(_) => SearchStep::Update,
                    Trial::With(_) | Trial::Plain => SearchStep::Mods,
                },
            },
            (None, None) => return,
        };
        self.finder.publish(&self.id, |shown| *shown = state);
    }

    fn seconds(&self, progress: &Progress, next: &Question) -> u32 {
        let took = &progress.took;
        let each = match took.len() as u32 {
            0 => self.pace.mul_f64(0.6),
            count => took.iter().sum::<Duration>() / count,
        };
        let starts = match next.suspect {
            Some(_) => 1,
            None => starts_left(next.left.len()),
        };
        (each * starts).as_secs() as u32
    }

    fn view(&self, end: &End, progress: &Progress, is_checking: bool) -> FaultState {
        let pack = &self.case.pack;
        match end {
            End::Ours => FaultState::Fine {
                cause: FineCause::FasterStart,
            },
            End::Fine => FaultState::Fine {
                cause: match self.case.goal {
                    Stage::World => FineCause::WorldStays,
                    _ => FineCause::NotAgain,
                },
            },
            End::NotMods {
                helps_fresh_settings,
            } => FaultState::NotMods {
                helps_fresh_settings: *helps_fresh_settings,
            },
            End::Found {
                help: Some(Trial::Fresh(one)),
                ..
            } => FaultState::Settings {
                culprit: mods_of(pack, [*one]).remove(0),
            },
            End::Found { groups, help } => FaultState::Found {
                groups: groups
                    .iter()
                    .map(|group| mods_of(pack, group.iter().copied()))
                    .collect(),
                fix: match help {
                    Some(_) => progress.steps.clone(),
                    None => Vec::new(),
                },
                is_checking,
            },
        }
    }
}

/// The seconds that a search takes at least and at most. Test starts are faster than the one
/// that failed, and many of them end early.
pub(super) fn estimate(mods: usize, pace: Duration, has_lead: bool) -> [u32; 2] {
    let starts = if has_lead {
        [1, 2]
    } else {
        [2, 1 + starts_left(mods)]
    };
    let part = [0.5, 0.8];
    [0, 1].map(|i| (pace * starts[i]).mul_f64(part[i]).as_secs() as u32)
}
