//! Finds the mods that break a game by starting it with some of them at a time.
//! It decides which set comes next and leaves the start itself to its caller.

use super::pack::{Pack, Set};
use std::collections::{HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};

/// More separate faults than this are rare, and each one costs a whole search.
const MAX_FAULTS: usize = 3;
const MAX_GROUP: usize = 3;
/// How often it splits the same rest in another way before it follows a new failure.
const MAX_SPLITS: u64 = 4;

/// How one start ended.
#[derive(Clone, Debug, Default)]
pub(super) struct Start {
    pub(super) is_good: bool,
    /// Two starts with the same one failed in the same way.
    pub(super) signature: String,
    /// The mods that the evidence names, the likeliest first.
    pub(super) named: Vec<usize>,
    /// Two mods that the evidence says cannot be together.
    pub(super) rivals: Option<(usize, usize)>,
    /// Mods that lack another one without saying so.
    pub(super) undeclared: Vec<(Option<usize>, usize)>,
}

pub(super) trait Starts {
    /// Nothing when the search has to end. `left` are the mods that can still be at fault.
    async fn start(&mut self, set: &Set, left: &Set) -> Option<Start>;
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum End {
    /// The same mods start now.
    Fine,
    /// The game fails without any mod as well.
    NotMods,
    /// Each group fails on its own, and only together.
    Found(Vec<Set>),
}

pub(super) struct Search<'a, S> {
    pub(super) pack: &'a Pack,
    pub(super) starts: &'a mut S,
    /// Mods that came or changed since the game last ran well.
    pub(super) changed: Set,
    /// Whether the game can be asked to do the same without its mods.
    pub(super) has_bare: bool,
    known: HashMap<Set, Start>,
    good: Vec<Set>,
    /// Needs that only a failed start revealed.
    learned: HashMap<usize, Set>,
}

enum Culprit {
    One(usize),
    /// They need each other, so none of them starts alone.
    Bound(Set),
}

fn minus(a: &Set, b: &Set) -> Set {
    a.difference(b).copied().collect()
}

fn union(a: &Set, b: &Set) -> Set {
    a.union(b).copied().collect()
}

impl<'a, S: Starts> Search<'a, S> {
    pub(super) fn new(pack: &'a Pack, starts: &'a mut S, changed: Set, has_bare: bool) -> Self {
        Self {
            pack,
            starts,
            changed,
            has_bare,
            known: HashMap::new(),
            good: Vec::new(),
            learned: HashMap::new(),
        }
    }

    fn close(&self, some: &Set) -> Set {
        let mut out = self.pack.close(some);
        loop {
            let learned = out.iter().filter_map(|i| self.learned.get(i)).flatten();
            let more = self
                .pack
                .close(&out.iter().chain(learned).copied().collect());
            if more == out {
                return out;
            }
            out = more;
        }
    }

    fn dependents(&self, some: &Set) -> Set {
        let mut out = self.pack.dependents(some);
        loop {
            let askers = self.learned.iter();
            let askers = askers.filter(|(_, needs)| !needs.is_disjoint(&out));
            let more: Set = out
                .iter()
                .chain(askers.map(|(who, _)| who))
                .copied()
                .collect();
            let more = self.pack.dependents(&more);
            if more == out {
                return out;
            }
            out = more;
        }
    }

    async fn start(&mut self, set: &Set, left: &Set) -> Option<Start> {
        if let Some(start) = self.known.get(set) {
            return Some(start.clone());
        }
        if self.good.iter().any(|good| set.is_subset(good)) {
            return Some(Start {
                is_good: true,
                ..Start::default()
            });
        }
        let start = self.starts.start(set, left).await?;
        if start.is_good {
            self.good.push(set.clone());
        }
        self.known.insert(set.clone(), start.clone());
        Some(start)
    }

    /// A mod asked for something that it never declared. From now on they stay together.
    fn learn(&mut self, start: &Start, among: &Set) -> bool {
        let mut is_new = false;
        for (who, what) in &start.undeclared {
            if !among.contains(what) {
                continue;
            }
            let askers: Vec<_> = match who {
                Some(who) => vec![*who],
                None => (0..self.pack.mods.len()).collect(),
            };
            for who in askers.into_iter().filter(|who| who != what) {
                is_new |= self.learned.entry(who).or_default().insert(*what);
            }
        }
        is_new
    }

    /// The whole search. Nothing when the caller ended it.
    pub(super) async fn run(mut self) -> Option<End> {
        let mut base = self.pack.all();
        let mut fault = self.start(&base.clone(), &base).await?;
        if fault.is_good {
            return Some(End::Fine);
        }
        let mut found: Vec<Set> = Vec::new();
        let mut is_bare_good = !self.has_bare;
        while found.len() < MAX_FAULTS {
            let group = match self.accused(&base, &fault).await? {
                Some(group) => group,
                None => {
                    let mut low = Set::new();
                    let mut high = base.clone();
                    self.narrow(&mut low, &mut high, &fault).await?;
                    if low.is_empty() && !is_bare_good {
                        if !self.start(&low, &high).await?.is_good {
                            return Some(End::NotMods);
                        }
                        is_bare_good = true;
                    }
                    self.group(low, high, &fault).await?
                }
            };
            let Some(first) = group.first().copied() else {
                break;
            };
            found.push(group);
            base = minus(&base, &self.dependents(&Set::from([first])));
            fault = self.start(&base.clone(), &Set::from([first])).await?;
            if fault.is_good {
                break;
            }
        }
        Some(End::Found(found))
    }

    /// The first mod that the evidence names and whose absence ends this failure.
    async fn accused(&mut self, base: &Set, fault: &Start) -> Option<Option<Set>> {
        let named = fault.named.iter().copied().filter(|i| base.contains(i));
        for one in named.take(2).collect::<Vec<_>>() {
            loop {
                let rest = minus(base, &self.dependents(&Set::from([one])));
                let start = self.start(&rest, base).await?;
                if start.is_good {
                    return Some(Some(self.with_rival(one, base, fault).await?));
                }
                if start.signature == fault.signature {
                    break;
                }
                // Another failure can mean that somebody needed this mod silently.
                if !self.learn(&start, base) {
                    return Some(Some(Set::from([one])));
                }
            }
        }
        Some(None)
    }

    /// The game starts without this mod. Without the one it clashes with, it has to start as well.
    async fn with_rival(&mut self, one: usize, base: &Set, fault: &Start) -> Option<Set> {
        let other = match fault.rivals {
            Some((a, b)) if a == one => b,
            Some((a, b)) if b == one => a,
            _ => return Some(Set::from([one])),
        };
        let rest = minus(base, &self.dependents(&Set::from([other])));
        let is_pair = self.start(&rest, &Set::from([one, other])).await?.is_good;
        Some(if is_pair {
            Set::from([one, other])
        } else {
            Set::from([one])
        })
    }

    /// What changed since the game ran well is the likeliest cause, and one start tells.
    async fn narrow(&mut self, low: &mut Set, high: &mut Set, fault: &Start) -> Option<()> {
        let changed: Set = self.changed.intersection(high).copied().collect();
        if changed.is_empty() || changed == *high {
            return Some(());
        }
        let rest = minus(high, &self.dependents(&changed));
        let start = self.start(&rest, high).await?;
        if start.is_good {
            *low = rest;
        } else if start.signature == fault.signature {
            *high = rest;
        }
        Some(())
    }

    /// The mods that fail together. `low` starts and `high` fails.
    async fn group(&mut self, low: Set, high: Set, fault: &Start) -> Option<Set> {
        let (culprit, low) = self.halve(low, high, fault).await?;
        let mut group = match culprit {
            Culprit::One(one) => Set::from([one]),
            Culprit::Bound(some) => return Some(some),
        };
        while group.len() < MAX_GROUP {
            let alone = self.close(&group);
            if !self.start(&alone, &group).await?.is_good {
                break;
            }
            let high = union(&low, &alone);
            let (partner, _) = self.halve(alone, high, fault).await?;
            match partner {
                Culprit::One(one) => {
                    if !group.insert(one) {
                        break;
                    }
                }
                Culprit::Bound(some) => {
                    group.extend(some);
                    break;
                }
            }
        }
        Some(group)
    }

    /// Narrows down to the one mod whose arrival breaks the game.
    async fn halve(
        &mut self,
        mut low: Set,
        mut high: Set,
        fault: &Start,
    ) -> Option<(Culprit, Set)> {
        let mut signature = fault.signature.clone();
        let mut split = 0;
        loop {
            if !low.is_subset(&high) {
                low = low.intersection(&high).copied().collect();
            }
            let left = minus(&high, &low);
            if left.len() == 1 {
                return Some((Culprit::One(left.first().copied()?), low));
            }
            let Some(half) = self.half(&low, &left, fault, split) else {
                return Some((Culprit::Bound(left), low));
            };
            let middle = union(&low, &half);
            let start = self.start(&middle, &left).await?;
            if start.is_good {
                low = middle;
                continue;
            }
            if start.signature == signature {
                high = middle;
                continue;
            }
            // This part fails in its own way, so it lacks something outside it.
            if self.learn(&start, &high) {
                continue;
            }
            let rest = union(&self.close(&minus(&high, &half)), &low);
            if rest.len() < high.len() && rest.is_subset(&high) {
                let other = self.start(&rest, &left).await?;
                if other.is_good {
                    low = rest;
                    continue;
                }
                if other.signature == signature {
                    high = rest;
                    continue;
                }
                if self.learn(&other, &high) {
                    continue;
                }
            }
            if left.len() > 3 && split < MAX_SPLITS {
                split += 1;
                continue;
            }
            high = middle;
            signature = start.signature;
        }
    }

    /// About half of `left` that can be there without the other half.
    fn half(&self, low: &Set, left: &Set, fault: &Start, split: u64) -> Option<Set> {
        let weight = |i: &usize| match i {
            i if fault.named.contains(i) => 6,
            i if self.changed.contains(i) => 4,
            _ => 1,
        };
        let weigh = |set: &Set| set.iter().map(weight).sum::<usize>();
        let total = weigh(left);
        let mut order: Vec<_> = left
            .iter()
            .map(|i| {
                let brings = minus(&self.close(&Set::from([*i])), low).len();
                // Another split of the same mods needs only another order.
                let mut hasher = DefaultHasher::new();
                (split, *i).hash(&mut hasher);
                let mix = if split == 0 { 0 } else { hasher.finish() };
                (mix, usize::MAX - weight(i), brings, *i)
            })
            .collect();
        order.sort_unstable();
        let mut half = Set::new();
        for (_, _, _, i) in order {
            let mut grown = half.clone();
            grown.insert(i);
            let grown: Set = self.close(&grown).intersection(left).copied().collect();
            if grown == *left || !half.is_empty() && weigh(&grown) * 5 > total * 3 {
                continue;
            }
            half = grown;
            if weigh(&half) * 20 >= total * 9 {
                break;
            }
        }
        (!half.is_empty()).then_some(half)
    }
}

/// About how many starts are left when these many mods can be at fault.
pub(super) fn starts_left(left: usize) -> u32 {
    left.max(1).next_power_of_two().ilog2() + 2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::faults::pack::tests::jar;

    /// A game that fails with any of these sets of mods in it.
    struct Game<'a> {
        pack: &'a Pack,
        faults: Vec<Vec<usize>>,
        /// Someone who needs another one and does not say so.
        silent: Vec<(usize, usize)>,
        names: bool,
        starts: usize,
    }

    impl Starts for Game<'_> {
        async fn start(&mut self, set: &Set, _: &Set) -> Option<Start> {
            assert_eq!(*set, self.pack.close(set), "a start without its needs");
            self.starts += 1;
            let lacks = self
                .silent
                .iter()
                .find(|(who, what)| set.contains(who) && !set.contains(what));
            if let Some((who, what)) = lacks {
                return Some(Start {
                    signature: format!("lacks {what}"),
                    undeclared: vec![(Some(*who), *what)],
                    ..Start::default()
                });
            }
            let fault = self
                .faults
                .iter()
                .find(|fault| fault.iter().all(|i| set.contains(i)));
            Some(match fault {
                None => Start {
                    is_good: true,
                    ..Start::default()
                },
                Some(fault) => Start {
                    signature: format!("{fault:?}"),
                    named: match self.names {
                        true => fault.clone(),
                        false => Vec::new(),
                    },
                    rivals: match fault[..] {
                        [one, other] if self.names => Some((one, other)),
                        _ => None,
                    },
                    ..Start::default()
                },
            })
        }
    }

    /// Every tenth mod is a library of the nine after it.
    fn pack(size: usize) -> Pack {
        Pack::read(
            "fabric",
            (0..size).map(|i| {
                let base = i / 10 * 10;
                let needs = if i == base {
                    String::new()
                } else {
                    format!(r#""m{base}":"*""#)
                };
                let meta = format!(r#"{{"id":"m{i}","depends":{{{needs}}}}}"#);
                (
                    format!("m{i}.jar"),
                    jar(&[("fabric.mod.json", meta.as_bytes())]),
                )
            }),
        )
    }

    struct Case {
        faults: Vec<Vec<usize>>,
        silent: Vec<(usize, usize)>,
        names: bool,
        changed: Set,
    }

    async fn search(size: usize, case: Case) -> (End, usize) {
        let pack = pack(size);
        let mut game = Game {
            pack: &pack,
            faults: case.faults,
            silent: case.silent,
            names: case.names,
            starts: 0,
        };
        let end = Search::new(&pack, &mut game, case.changed, true)
            .run()
            .await;
        (end.unwrap(), game.starts)
    }

    fn blind(faults: Vec<Vec<usize>>) -> Case {
        Case {
            faults,
            silent: Vec::new(),
            names: false,
            changed: Set::new(),
        }
    }

    #[tokio::test]
    async fn it_finds_one_mod_without_any_lead() {
        for culprit in [0, 7, 63, 199] {
            let (end, starts) = search(200, blind(vec![vec![culprit]])).await;
            assert_eq!(end, End::Found(vec![Set::from([culprit])]));
            assert!(starts <= 14, "{starts} starts for {culprit}");
        }
    }

    #[tokio::test]
    async fn it_finds_mods_that_only_fail_together() {
        let (end, _) = search(60, blind(vec![vec![13, 47]])).await;
        assert_eq!(end, End::Found(vec![Set::from([13, 47])]));
    }

    #[tokio::test]
    async fn it_finds_two_separate_faults() {
        let (end, _) = search(60, blind(vec![vec![13], vec![47]])).await;
        let End::Found(found) = end else {
            panic!("{end:?}")
        };
        let found: Set = found.into_iter().flatten().collect();
        assert_eq!(found, Set::from([13, 47]));
    }

    #[tokio::test]
    async fn a_named_mod_needs_two_starts() {
        let case = Case {
            names: true,
            ..blind(vec![vec![63]])
        };
        assert_eq!(
            search(200, case).await,
            (End::Found(vec![Set::from([63])]), 2)
        );
        let clash = Case {
            names: true,
            ..blind(vec![vec![13, 47]])
        };
        assert_eq!(
            search(200, clash).await,
            (End::Found(vec![Set::from([13, 47])]), 3)
        );
    }

    #[tokio::test]
    async fn a_silent_need_accuses_nobody() {
        let case = Case {
            silent: vec![(15, 38), (52, 38), (4, 27)],
            ..blind(vec![vec![44]])
        };
        assert_eq!(search(60, case).await.0, End::Found(vec![Set::from([44])]));
    }

    #[tokio::test]
    async fn a_recent_change_comes_first() {
        let case = Case {
            changed: Set::from([31, 63]),
            ..blind(vec![vec![63]])
        };
        let (end, starts) = search(200, case).await;
        assert_eq!(end, End::Found(vec![Set::from([63])]));
        assert!(starts <= 5, "{starts}");
    }

    #[tokio::test]
    async fn a_game_can_fail_without_mods_or_not_at_all() {
        assert_eq!(search(20, blind(vec![vec![]])).await.0, End::NotMods);
        assert_eq!(search(20, blind(vec![])).await, (End::Fine, 1));
    }
}
