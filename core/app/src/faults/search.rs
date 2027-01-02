//! Finds the mods that break a game by starting it with some of them at a time.
//! It is a pure function of what the starts so far have shown: an answer that is
//! missing is the next question. With an assumed answer it tells which question
//! would follow, so a fast computer can already look for that one as well.

use super::pack::{Pack, Set};
use crate::launch::bench::Stage;
use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
};

/// More separate faults than this are rare, and each one costs a whole search.
const MAX_FAULTS: usize = 3;
const MAX_GROUP: usize = 3;
/// How often it splits the same rest in another way before it follows a new failure.
const MAX_SPLITS: u64 = 4;
/// A start with this many mods fewer takes about half the time.
const MANY: usize = 50;
/// Answers this unlikely are not worth a start before their question comes up.
const MIN_CHANCE: f64 = 0.02;

/// Something that one start can try out.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(super) enum Trial {
    With(Set),
    /// All mods, and nothing that Axial prepared for them.
    Plain,
    /// All mods, but this one finds no settings.
    Fresh(usize),
    /// No mods and no settings at all.
    Bare,
    /// All mods, with newer versions of those at fault.
    Updated(Vec<Set>),
}

/// How a game failed.
#[derive(Clone, Debug, Default)]
pub(super) struct Failure {
    /// It started with code that Axial rewrote. If only such starts fail like this, no mod is at fault.
    pub(super) is_helped: bool,
    /// How far it came before.
    pub(super) stage: Stage,
    /// Two starts with the same one failed in the same way.
    pub(super) signature: String,
    /// The mods that the evidence names, the likeliest first.
    pub(super) named: Vec<usize>,
    /// Those of them that could not change the game, whatever their settings are.
    pub(super) misfits: Set,
    /// Two mods that the evidence says cannot be together.
    pub(super) rivals: Option<(usize, usize)>,
    /// Mods that lack another one without saying so.
    pub(super) undeclared: Vec<(Option<usize>, usize)>,
}

impl Failure {
    fn rival(&self, one: usize) -> Option<usize> {
        let (a, b) = self.rivals?;
        [(a, b), (b, a)]
            .into_iter()
            .find_map(|(a, b)| (a == one).then_some(b))
    }
}

/// What a start has shown so far. It can still run.
#[derive(Clone, Debug, Default)]
pub(super) struct Answer {
    pub(super) stage: Stage,
    pub(super) failure: Option<Arc<Failure>>,
}

pub(super) type Known = HashMap<Trial, Answer>;

pub(super) struct Case {
    pub(super) pack: Arc<Pack>,
    /// How the game failed for the player.
    pub(super) fault: Arc<Failure>,
    /// Where the game works: at its title screen or in the world.
    pub(super) goal: Stage,
    /// Mods that came or changed since the game last ran well.
    pub(super) changed: Set,
    /// It ran with something that Axial had prepared.
    pub(super) was_faster: bool,
}

impl Case {
    /// The one mod that is new since the game ran well, if the evidence names nobody.
    fn newcomer(&self) -> Option<usize> {
        let is_lead = self.fault.named.is_empty() && self.changed.len() == 1;
        self.changed.first().copied().filter(|_| is_lead)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum End {
    /// The same mods start now.
    Fine,
    /// They start without what Axial prepares.
    Ours,
    /// The game fails without any mod as well.
    NotMods { helps_fresh_settings: bool },
    /// Each group fails on its own, and only together.
    Found {
        groups: Vec<Set>,
        help: Option<Trial>,
    },
}

#[derive(Clone, Debug)]
pub(super) struct Question {
    pub(super) trial: Trial,
    /// The mods that can still be at fault.
    pub(super) left: Set,
    /// The likeliest one. This start does without it, or with little else.
    pub(super) suspect: Option<usize>,
    /// It has to show this without the rewritten code.
    pub(super) is_plain: bool,
    past: Stage,
    fault: Arc<Failure>,
    /// How likely it is that this start is good.
    hope: f64,
}

/// What is known by now, and the starts that would help most, the first one the most.
pub(super) fn wishes(case: &Case, known: &Known, most: usize) -> (Option<End>, Vec<Question>) {
    let (end, first) = decide(case, known);
    let mut wishes: Vec<Question> = Vec::new();
    let first = first.map(|next| (1.0, known.clone(), next));
    let mut open: Vec<(f64, Known, Question)> = first.into_iter().collect();
    while wishes.len() < most
        && let Some(at) = (0..open.len()).max_by(|a, b| open[*a].0.total_cmp(&open[*b].0))
    {
        let (chance, known, question) = open.swap_remove(at);
        for is_good in [true, false] {
            let chance = chance
                * if is_good {
                    question.hope
                } else {
                    1.0 - question.hope
                };
            if chance < MIN_CHANCE || most == 1 {
                continue;
            }
            let answer = Answer {
                stage: if is_good { question.past } else { Stage::Begun },
                failure: (!is_good).then(|| question.fault.clone()),
            };
            let mut known = known.clone();
            known.insert(question.trial.clone(), answer);
            if let Some(next) = decide(case, &known).1 {
                open.push((chance, known, next));
            }
        }
        if wishes.iter().all(|wish| wish.trial != question.trial) {
            wishes.push(question);
        }
    }
    (end, wishes)
}

/// The answer as far as it is known, and what has to be known to go on.
fn decide(case: &Case, known: &Known) -> (Option<End>, Option<Question>) {
    let mut search = Search {
        case,
        known,
        learned: HashMap::new(),
        groups: Vec::new(),
        end: None,
    };
    let next = search.run().err();
    (search.end, next)
}

struct Search<'a> {
    case: &'a Case,
    known: &'a Known,
    /// Needs that only a failed start revealed.
    learned: HashMap<usize, Set>,
    groups: Vec<Set>,
    end: Option<End>,
}

/// How a start failed, or nothing if it was good. Without an answer the search ends here.
type Outcome = Result<Option<Arc<Failure>>, Question>;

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

impl Search<'_> {
    fn close(&self, some: &Set) -> Set {
        let mut out = self.case.pack.close(some);
        loop {
            let learned = out.iter().filter_map(|i| self.learned.get(i)).flatten();
            let more = self
                .case
                .pack
                .close(&out.iter().chain(learned).copied().collect());
            if more == out {
                return out;
            }
            out = more;
        }
    }

    fn dependents(&self, some: &Set) -> Set {
        let mut out = self.case.pack.dependents(some);
        loop {
            let askers = self.learned.iter();
            let askers = askers.filter(|(_, needs)| !needs.is_disjoint(&out));
            let more: Set = out
                .iter()
                .chain(askers.map(|(who, _)| who))
                .copied()
                .collect();
            let more = self.case.pack.dependents(&more);
            if more == out {
                return out;
            }
            out = more;
        }
    }

    fn without(&self, base: &Set, some: Set) -> Set {
        minus(base, &self.dependents(&some))
    }

    /// Whether the game comes past this point in another way than `fault` went.
    fn ask(
        &self,
        trial: Trial,
        past: Stage,
        fault: &Arc<Failure>,
        left: &Set,
        hope: f64,
    ) -> Outcome {
        if let Some(answer) = self.known.get(&trial) {
            match &answer.failure {
                // The same failure can also come a little later.
                Some(failure) if failure.signature == fault.signature => {
                    return Ok(Some(failure.clone()));
                }
                _ if answer.stage >= past => return Ok(None),
                Some(failure) => {
                    let failure = failure.clone();
                    return match self.proof(&trial, &failure) {
                        Some(question) => Err(question),
                        None => Ok(Some(failure)),
                    };
                }
                None => (),
            }
        }
        if let Trial::With(set) = &trial {
            let has_these = |more: &Trial| matches!(more, Trial::With(more) if set.is_subset(more));
            let is_good = |answer: &Answer| answer.stage >= past && answer.failure.is_none();
            if self
                .known
                .iter()
                .any(|(more, answer)| has_these(more) && is_good(answer))
            {
                return Ok(None);
            }
        }
        Err(Question {
            trial,
            left: left.clone(),
            suspect: None,
            is_plain: false,
            past,
            fault: fault.clone(),
            hope,
        })
    }

    /// Whether a start without rewritten code failed like this.
    fn is_proven(&self, fault: &Failure) -> bool {
        let mut failures = self.known.values().filter_map(|it| it.failure.as_ref());
        failures.any(|it| !it.is_helped && it.signature == fault.signature)
    }

    /// The start that shows whether a new failure has to do with the rewritten code: a small one
    /// if the failure names somebody, or else the same one again.
    fn proof(&self, trial: &Trial, failure: &Failure) -> Option<Question> {
        let own = &self.case.fault;
        let all = self.case.pack.all();
        let is_real = !failure.is_helped
            || failure.signature == own.signature
            || self.is_proven(failure)
            // The game ended there without a word. Here it had to say why.
            || own.named.is_empty()
                && failure.stage == own.stage
                && *trial == Trial::With(all.clone());
        if is_real {
            return None;
        }
        let past = failure.stage.next();
        let suspect = failure.named.first().copied();
        let few = suspect.and_then(|one| self.few(&Set::from([one]), &all));
        let few = few.map(Trial::With).filter(|few| {
            let answer = self.known.get(few);
            answer.is_none_or(|it| it.failure.is_none() && it.stage < past)
        });
        Some(Question {
            suspect: suspect.filter(|_| few.is_some()),
            trial: few.unwrap_or_else(|| trial.clone()),
            left: all,
            is_plain: true,
            past,
            fault: Arc::new(Failure {
                is_helped: false,
                ..failure.clone()
            }),
            hope: 0.1,
        })
    }

    /// These mods and what they need, if that is much less than `base`.
    fn few(&self, some: &Set, base: &Set) -> Option<Set> {
        Some(self.close(some)).filter(|few| few.len() + MANY <= base.len())
    }

    /// The start that the player saw. Whether it fails here as well settles what `fault` is.
    fn again(&self, fault: &Arc<Failure>) -> Outcome {
        let all = self.case.pack.all();
        self.ask(Trial::With(all.clone()), self.case.goal, fault, &all, 0.15)
    }

    /// Whether the game fails like this with only these mods.
    fn start(&self, set: &Set, fault: &Arc<Failure>, left: &Set, hope: f64) -> Outcome {
        let past = match self.case.goal {
            Stage::World => Stage::World,
            _ => fault.stage.next(),
        };
        self.ask(Trial::With(set.clone()), past, fault, left, hope)
    }

    /// A mod asked for something that it never declared. From now on they stay together.
    fn learn(&mut self, failure: &Failure, among: &Set) -> bool {
        let mut is_new = false;
        for (who, what) in &failure.undeclared {
            if !among.contains(what) {
                continue;
            }
            let askers: Vec<_> = match who {
                Some(who) => vec![*who],
                None => (0..self.case.pack.mods.len()).collect(),
            };
            for who in askers.into_iter().filter(|who| who != what) {
                is_new |= self.learned.entry(who).or_default().insert(*what);
            }
        }
        is_new
    }

    fn run(&mut self) -> Result<(), Question> {
        let goal = self.case.goal;
        let mut base = self.case.pack.all();
        let mut fault = self.case.fault.clone();
        // With a lead, the first start is the one without the mod in question.
        if let Some(one) = self.case.newcomer()
            && (self.fails_alone(&Set::from([one]), Some(one), &base, &fault)?
                || self.without_one(one, &base, &fault)?.is_none())
        {
            self.found(Set::from([one]));
        }
        let has_ended = |answer: &Answer| answer.failure.is_some() || answer.stage >= goal;
        let same = self.known.get(&Trial::With(base.clone()));
        if fault.named.is_empty() || same.is_some_and(has_ended) {
            match self.again(&fault)? {
                Some(failure) => fault = failure,
                None => {
                    self.end = Some(End::Fine);
                    return Ok(());
                }
            }
        }
        let mut misfits = fault.misfits.clone();
        let mut is_bare_good = goal == Stage::World;
        while self.groups.len() < MAX_FAULTS {
            let group = match self.accused(&base, &fault)? {
                Some(group) => group,
                None => {
                    self.again(&fault)?;
                    let (low, high) = self.narrow(&base, &fault)?;
                    if low.is_empty() && !is_bare_good {
                        if self.start(&low, &fault, &high, 0.9)?.is_some() {
                            return self.not_mods(&fault, false);
                        }
                        is_bare_good = true;
                    }
                    self.group(low, high, &fault)?
                }
            };
            let Some(first) = group.first().copied() else {
                break;
            };
            self.found(group.clone());
            self.groups.push(group);
            // The player has an answer. The rest of the pack can hold another fault.
            base = self.without(&base, Set::from([first]));
            let left = Set::from([first]);
            match self.ask(Trial::With(base.clone()), goal, &fault, &left, 0.9)? {
                Some(failure) => fault = failure,
                None => break,
            }
            misfits.extend(&fault.misfits);
        }
        self.improve(&misfits)
    }

    /// The answer as long as no other start says something else.
    fn found(&mut self, group: Set) {
        let groups = self.groups.iter().cloned().chain([group]).collect();
        self.end = Some(End::Found { groups, help: None });
    }

    fn not_mods(
        &mut self,
        fault: &Arc<Failure>,
        helps_fresh_settings: bool,
    ) -> Result<(), Question> {
        self.end = Some(End::NotMods {
            helps_fresh_settings,
        });
        let goal = self.case.goal;
        if !helps_fresh_settings
            && self
                .ask(Trial::Bare, goal, fault, &Set::new(), 0.4)?
                .is_none()
        {
            return self.not_mods(fault, true);
        }
        Ok(())
    }

    /// The culprits are known. Some more starts can tell what helps besides leaving them out.
    fn improve(&mut self, misfits: &Set) -> Result<(), Question> {
        let groups = self.groups.clone();
        let culprits: Set = groups.iter().flatten().copied().collect();
        let fault = self.case.fault.clone();
        let helps = |trial: &Trial, hope| {
            let outcome = self.ask(trial.clone(), self.case.goal, &fault, &culprits, hope);
            outcome.map(|failure| failure.is_none())
        };
        if self.case.was_faster && !self.is_proven(&fault) && helps(&Trial::Plain, 0.1)? {
            self.end = Some(End::Ours);
            return Ok(());
        }
        let one = culprits.first().filter(|_| culprits.len() == 1);
        let one = one.filter(|one| !misfits.contains(one));
        let fresh = one.map(|one| (Trial::Fresh(*one), 0.2));
        let updated = Trial::Updated(groups.clone());
        for (trial, hope) in fresh.into_iter().chain([(updated, 0.5)]) {
            if helps(&trial, hope)? {
                self.end = Some(End::Found {
                    groups,
                    help: Some(trial),
                });
                return Ok(());
            }
        }
        Ok(())
    }

    /// The first mod that the evidence names and whose absence ends this failure.
    fn accused(&mut self, base: &Set, fault: &Arc<Failure>) -> Result<Option<Set>, Question> {
        let new = self.case.newcomer();
        let named = fault.named.iter().copied().filter(|i| Some(*i) != new);
        let leads = new.into_iter().chain(named).filter(|i| base.contains(i));
        for one in leads.take(2).collect::<Vec<_>>() {
            let before = self.end.clone();
            let suspects = fault.rival(one).into_iter().chain([one]).collect();
            if self.fails_alone(&suspects, Some(one), base, fault)? {
                self.found(suspects);
            }
            loop {
                let Some(failure) = self.without_one(one, base, fault)? else {
                    return Ok(Some(self.with_rival(one, base, fault)?));
                };
                if failure.signature == fault.signature {
                    self.end = before;
                    break;
                }
                // Another failure can mean that somebody needed this mod silently.
                if self.learn(&failure, base) {
                    continue;
                }
                // The copy can also fail in another way than the game did for the player.
                self.again(fault)?;
                return Ok(Some(Set::from([one])));
            }
        }
        Ok(None)
    }

    /// Whether these mods and what they need show the same failure without the rest of a large
    /// pack. Such a start is so much shorter that it comes first.
    fn fails_alone(
        &self,
        some: &Set,
        suspect: Option<usize>,
        base: &Set,
        fault: &Arc<Failure>,
    ) -> Result<bool, Question> {
        let Some(few) = self.few(some, base) else {
            return Ok(false);
        };
        match self.start(&few, fault, base, 0.5) {
            Ok(failure) => Ok(failure.is_some_and(|it| it.signature == fault.signature)),
            Err(question) => Err(Question {
                suspect,
                is_plain: true,
                ..question
            }),
        }
    }

    fn without_one(&self, one: usize, base: &Set, fault: &Arc<Failure>) -> Outcome {
        let rest = self.without(base, Set::from([one]));
        let outcome = self.start(&rest, fault, base, 0.85);
        outcome.map_err(|question| Question {
            suspect: Some(one),
            ..question
        })
    }

    /// The game starts without this mod. Without the one it clashes with, it has to start as well.
    fn with_rival(
        &mut self,
        one: usize,
        base: &Set,
        fault: &Arc<Failure>,
    ) -> Result<Set, Question> {
        let Some(other) = fault.rival(one) else {
            return Ok(Set::from([one]));
        };
        let rest = self.without(base, Set::from([other]));
        let both = Set::from([one, other]);
        self.found(both.clone());
        let is_pair = self.start(&rest, fault, &both, 0.8)?.is_none();
        Ok(if is_pair { both } else { Set::from([one]) })
    }

    /// What changed since the game ran well is the likeliest cause, and one start tells.
    fn narrow(&self, base: &Set, fault: &Arc<Failure>) -> Result<(Set, Set), Question> {
        let changed: Set = self.case.changed.intersection(base).copied().collect();
        if !changed.is_empty() && changed != *base {
            if self.fails_alone(&changed, None, base, fault)? {
                return Ok((Set::new(), self.close(&changed)));
            }
            let rest = self.without(base, changed);
            match self.start(&rest, fault, base, 0.8)? {
                None => return Ok((rest, base.clone())),
                Some(failure) if failure.signature == fault.signature => {
                    return Ok((Set::new(), rest));
                }
                Some(_) => (),
            }
        }
        Ok((Set::new(), base.clone()))
    }

    /// The mods that fail together. `low` starts and `high` fails.
    fn group(&mut self, low: Set, high: Set, fault: &Arc<Failure>) -> Result<Set, Question> {
        let (culprit, low) = self.halve(low, high, fault)?;
        let mut group = match culprit {
            Culprit::One(one) => Set::from([one]),
            Culprit::Bound(some) => return Ok(some),
        };
        while group.len() < MAX_GROUP {
            let alone = self.close(&group);
            if self.start(&alone, fault, &group, 0.3)?.is_some() {
                break;
            }
            let high = union(&low, &alone);
            let (partner, _) = self.halve(alone, high, fault)?;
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
        Ok(group)
    }

    /// Narrows down to the one mod whose arrival breaks the game.
    fn halve(
        &mut self,
        mut low: Set,
        mut high: Set,
        fault: &Arc<Failure>,
    ) -> Result<(Culprit, Set), Question> {
        let mut fault = fault.clone();
        let mut split = 0;
        loop {
            if !low.is_subset(&high) {
                low = low.intersection(&high).copied().collect();
            }
            let left = minus(&high, &low);
            if left.len() == 1
                && let Some(one) = left.first()
            {
                return Ok((Culprit::One(*one), low));
            }
            let Some(half) = self.half(&low, &left, &fault, split) else {
                return Ok((Culprit::Bound(left), low));
            };
            let middle = union(&low, &half);
            let Some(failure) = self.start(&middle, &fault, &left, 0.5)? else {
                low = middle;
                continue;
            };
            if failure.signature == fault.signature {
                high = middle;
                continue;
            }
            // This part fails in its own way, so it lacks something outside it.
            if self.learn(&failure, &high) {
                continue;
            }
            let rest = union(&self.close(&minus(&high, &half)), &low);
            if rest.len() < high.len() && rest.is_subset(&high) {
                let Some(other) = self.start(&rest, &fault, &left, 0.5)? else {
                    low = rest;
                    continue;
                };
                if other.signature == fault.signature {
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
            fault = failure;
        }
    }

    /// About half of `left` that can be there without the other half.
    fn half(&self, low: &Set, left: &Set, fault: &Failure, split: u64) -> Option<Set> {
        let weight = |i: &usize| match i {
            i if fault.named.contains(i) => 6,
            i if self.case.changed.contains(i) => 4,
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

/// About how many starts follow each other when these many mods can be at fault.
pub(super) fn starts_left(left: usize) -> u32 {
    left.max(1).next_power_of_two().ilog2() + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::zip as jar;

    /// A game that fails with any of these sets of mods in it.
    #[derive(Default)]
    struct Game {
        faults: Vec<Vec<usize>>,
        /// Someone who needs another one and does not say so.
        silent: Vec<(usize, usize)>,
        /// Whether the evidence names those at fault.
        names: bool,
        changed: Set,
        was_faster: bool,
        /// It only fails with what Axial prepared.
        needs_help: bool,
    }

    impl Game {
        fn failure(&self, set: &Set) -> Option<Failure> {
            let lacks = |(who, what): &&(usize, usize)| set.contains(who) && !set.contains(what);
            if let Some((who, what)) = self.silent.iter().find(lacks) {
                return Some(Failure {
                    signature: format!("lacks {what}"),
                    undeclared: vec![(Some(*who), *what)],
                    ..Failure::default()
                });
            }
            let is_there = |fault: &&Vec<usize>| fault.iter().all(|i| set.contains(i));
            let fault = self.faults.iter().find(is_there)?;
            Some(Failure {
                stage: Stage::Created,
                signature: format!("{fault:?}"),
                named: fault.iter().copied().filter(|_| self.names).collect(),
                rivals: match fault[..] {
                    [one, other] if self.names => Some((one, other)),
                    _ => None,
                },
                ..Failure::default()
            })
        }

        /// The answer, how many starts it took and how many of them came one after the other.
        fn search(self, size: usize, slots: usize) -> (End, usize, usize) {
            let pack = Arc::new(pack(size));
            let case = Case {
                fault: Arc::new(self.failure(&pack.all()).unwrap_or_default()),
                pack,
                goal: Stage::Title,
                changed: self.changed.clone(),
                was_faster: self.was_faster,
            };
            let (mut known, mut rounds) = (Known::new(), 0);
            loop {
                let (end, wishes) = wishes(&case, &known, slots);
                if wishes.is_empty() {
                    return (end.unwrap(), known.len(), rounds);
                }
                assert!(wishes.len() <= slots && rounds < 60);
                rounds += 1;
                for wish in wishes {
                    let failure = match &wish.trial {
                        Trial::With(set) => {
                            assert_eq!(*set, case.pack.close(set), "a start without its needs");
                            self.failure(set)
                        }
                        Trial::Plain if self.needs_help => None,
                        _ => Some(self.failure(&case.pack.all()).unwrap_or_default()),
                    };
                    let answer = Answer {
                        stage: failure
                            .as_ref()
                            .map_or(Stage::Title, |failure| failure.stage),
                        failure: failure.map(Arc::new),
                    };
                    known.insert(wish.trial, answer);
                }
            }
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

    fn blind(faults: Vec<Vec<usize>>) -> Game {
        Game {
            faults,
            ..Game::default()
        }
    }

    fn found<const N: usize>(groups: [&[usize]; N]) -> End {
        End::Found {
            groups: groups.map(|group| group.iter().copied().collect()).into(),
            help: None,
        }
    }

    #[test]
    fn it_finds_one_mod_without_any_lead() {
        for culprit in [0, 7, 63, 199] {
            let (end, starts, _) = blind(vec![vec![culprit]]).search(200, 1);
            assert_eq!(end, found([&[culprit]]));
            assert!(starts <= 16, "{starts} starts for {culprit}");
        }
    }

    #[test]
    fn more_starts_at_the_same_time_need_fewer_rounds() {
        let rounds = |slots| blind(vec![vec![63]]).search(200, slots).2;
        let (one, two, four) = (rounds(1), rounds(2), rounds(4));
        assert!(two < one && four < two, "{one} {two} {four}");
        assert_eq!(blind(vec![vec![63]]).search(200, 4).0, found([&[63]]));
    }

    #[test]
    fn it_finds_mods_that_only_fail_together() {
        for slots in [1, 3] {
            assert_eq!(
                blind(vec![vec![13, 47]]).search(60, slots).0,
                found([&[13, 47]])
            );
        }
    }

    #[test]
    fn it_finds_two_separate_faults() {
        let (end, _, _) = blind(vec![vec![13], vec![47]]).search(60, 2);
        let End::Found { groups, .. } = end else {
            panic!("{end:?}")
        };
        let all: Set = groups.into_iter().flatten().collect();
        assert_eq!(all, Set::from([13, 47]));
    }

    #[test]
    fn a_named_mod_needs_few_starts() {
        let game = |faults, was_faster| Game {
            names: true,
            was_faster,
            ..blind(faults)
        };
        // One without it. Two more tell whether other settings or another version would help.
        assert_eq!(
            game(vec![vec![13]], false).search(40, 1),
            (found([&[13]]), 3, 3)
        );
        assert_eq!(
            game(vec![vec![13]], true).search(40, 1),
            (found([&[13]]), 4, 4)
        );
        assert_eq!(
            game(vec![vec![13, 27]], false).search(40, 1),
            (found([&[13, 27]]), 3, 3)
        );
        // In a large pack the first one has almost no other mods.
        assert_eq!(
            game(vec![vec![63]], false).search(200, 1),
            (found([&[63]]), 4, 4)
        );
        assert_eq!(
            game(vec![vec![13, 47]], false).search(200, 1),
            (found([&[13, 47]]), 4, 4)
        );
    }

    #[test]
    fn a_large_pack_has_its_first_answer_from_a_small_start() {
        let game = Game {
            names: true,
            ..blind(vec![vec![63]])
        };
        let pack = Arc::new(pack(200));
        let case = Case {
            fault: Arc::new(game.failure(&pack.all()).unwrap()),
            pack,
            goal: Stage::Title,
            changed: Set::new(),
            was_faster: false,
        };
        let mut known = Known::new();
        let (end, first) = wishes(&case, &known, 1);
        assert_eq!(first[0].trial, Trial::With(Set::from([60, 63])));
        assert!(end.is_none());
        let failure = Some(case.fault.clone());
        let stage = Stage::Created;
        known.insert(first[0].trial.clone(), Answer { stage, failure });
        assert_eq!(wishes(&case, &known, 1).0, Some(found([&[63]])));
        // The rest fails as well, so it was not only this mod.
        let without = wishes(&case, &known, 1).1.remove(0).trial;
        let failure = Some(case.fault.clone());
        known.insert(without, Answer { stage, failure });
        assert_eq!(wishes(&case, &known, 1).0, None);
    }

    #[test]
    fn a_failure_with_rewritten_code_needs_a_proof() {
        let pack = Arc::new(pack(200));
        let failure = |one: usize, is_helped| {
            Arc::new(Failure {
                is_helped,
                // The second one comes later.
                stage: if one == 63 {
                    Stage::Begun
                } else {
                    Stage::Created
                },
                signature: one.to_string(),
                named: vec![one],
                ..Failure::default()
            })
        };
        let case = Case {
            fault: failure(63, true),
            goal: Stage::Title,
            changed: Set::new(),
            was_faster: true,
            pack,
        };
        let mut known = Known::new();
        let mut answer = |trial: Trial, failure| {
            let stage = Stage::Created;
            known.insert(trial, Answer { stage, failure });
            wishes(&case, &known, 1)
        };
        let small = |some: [usize; 2]| Trial::With(Set::from(some));
        let without = answer(small([60, 63]), Some(failure(63, false)));
        let without = without.1[0].trial.clone();
        // The small start of the mod that it names says whether the failure is real.
        let (_, next) = answer(without.clone(), Some(failure(13, true)));
        assert_eq!((&next[0].trial, next[0].is_plain), (&small([10, 13]), true));
        // It goes on until that one ends.
        let (_, next) = answer(small([10, 13]), None);
        assert_eq!((&next[0].trial, next[0].is_plain), (&small([10, 13]), true));
        // It fails in another way. Then the same start has to show it.
        let (_, next) = answer(small([10, 13]), Some(failure(27, false)));
        assert_eq!((&next[0].trial, next[0].is_plain), (&without, true));
        // If it is, the search goes on to the start without both.
        let (_, next) = answer(small([10, 13]), Some(failure(13, false)));
        assert!(matches!(&next[0].trial, Trial::With(set) if !set.contains(&13)));
        let (end, _) = answer(next[0].trial.clone(), None);
        assert_eq!(end, Some(found([&[63], &[13]])));
    }

    #[test]
    fn a_silent_need_accuses_nobody() {
        let game = Game {
            silent: vec![(15, 38), (52, 38), (4, 27)],
            ..blind(vec![vec![44]])
        };
        assert_eq!(game.search(60, 1).0, found([&[44]]));
    }

    #[test]
    fn a_recent_change_comes_first() {
        let game = Game {
            changed: Set::from([31, 63]),
            ..blind(vec![vec![63]])
        };
        let (end, starts, _) = game.search(200, 1);
        assert_eq!(end, found([&[63]]));
        // Most of them have almost no other mods.
        assert!(starts <= 9, "{starts}");
        // One start with little more than the only new mod, one without it, and one that shows
        // that it is needed for this.
        let only = |faults| Game {
            changed: Set::from([63]),
            ..blind(faults)
        };
        assert_eq!(only(vec![vec![63]]).search(200, 1), (found([&[63]]), 5, 5));
        assert_eq!(only(vec![vec![44]]).search(200, 1).0, found([&[44]]));
        assert_eq!(only(vec![]).search(200, 1), (End::Fine, 3, 3));
    }

    #[test]
    fn a_game_can_fail_without_mods_or_not_at_all() {
        let end = End::NotMods {
            helps_fresh_settings: false,
        };
        assert_eq!(blind(vec![vec![]]).search(20, 1).0, end);
        assert_eq!(blind(vec![]).search(20, 1), (End::Fine, 1, 1));
        let game = Game {
            names: true,
            was_faster: true,
            needs_help: true,
            ..blind(vec![vec![7]])
        };
        assert_eq!(game.search(20, 1).0, End::Ours);
    }
}
