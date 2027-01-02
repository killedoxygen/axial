//! What the running game calls its parts. The engines know them by the names of Mojang, and in
//! games before 1.14 by those of their community.

use crate::class::NUMBER;
use std::collections::HashMap;

/// A member of a class: its name in the game, what it takes and what it is or gives.
#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    /// `None` for a field, whose type the table doesn't tell.
    pub takes: Option<Vec<String>>,
    pub gives: String,
}

#[derive(Default)]
pub struct Names {
    classes: HashMap<String, String>,
    members: HashMap<String, Vec<Member>>,
}

impl Names {
    /// Reads the table: a line for every class, and under it one for each of its members.
    pub fn read(table: &str) -> Self {
        let mut names = Self::default();
        for &(class, method, takes, gives) in crate::parts::JAVA {
            let takes = takes.split(',').filter(|t| !t.is_empty());
            let takes = takes.map(str::to_owned).collect();
            names.add(class, method, method, Some(takes), gives);
        }
        let mut own = String::new();
        for line in table.lines() {
            let row: Vec<&str> = line.split('\t').collect();
            match row[..] {
                ["C", class, called] => {
                    own = class.rsplit('.').next().unwrap_or(class).to_owned();
                    names.classes.insert(own.clone(), called.to_owned());
                }
                ["F", field, called] => names.add(&own, field, called, None, ""),
                ["M", method, takes, gives, called] => {
                    let takes = takes.split(',').filter(|t| !t.is_empty());
                    let takes = takes.map(str::to_owned).collect();
                    names.add(&own, method, called, Some(takes), gives);
                }
                _ => {}
            }
        }
        // The field that `class` adds.
        for class in ["BlockState", "Biome"] {
            names.add(class, NUMBER, NUMBER, None, "");
        }
        names
    }

    fn add(
        &mut self,
        own: &str,
        member: &str,
        name: &str,
        takes: Option<Vec<String>>,
        gives: &str,
    ) {
        let all = self.members.entry(format!("{own}.{member}")).or_default();
        all.push(Member {
            name: name.to_owned(),
            takes,
            gives: gives.to_owned(),
        });
    }

    pub fn has(&self, name: &str) -> bool {
        self.classes.contains_key(name) || self.members.contains_key(name)
    }

    /// The name of a class with slashes, as class files write it.
    pub fn class(&self, name: &str) -> Option<String> {
        self.classes
            .get(name)
            .map(|called| called.replace('.', "/"))
    }

    pub fn field(&self, member: &str) -> Option<&Member> {
        let all = self.members.get(member)?;
        all.iter().find(|m| m.takes.is_none())
    }

    /// A method by what it takes, in the names of the table. Of classes that the table doesn't
    /// have, the last part is enough.
    pub fn method(&self, member: &str, takes: &[&str]) -> Option<&Member> {
        let all = self.members.get(member)?;
        all.iter().find(|m| {
            m.takes.as_ref().is_some_and(|found| {
                found.len() == takes.len()
                    && found.iter().zip(takes).all(|(found, wanted)| {
                        let called = self.classes.get(*wanted);
                        called.is_some_and(|called| called == found)
                            || found.rsplit('.').next() == Some(wanted)
                    })
            })
        })
    }

    /// All methods of this name.
    pub fn methods(&self, member: &str) -> impl Iterator<Item = &Member> + use<'_> {
        let all = self.members.get(member).into_iter().flatten();
        all.filter(|m| m.takes.is_some())
    }

    /// The only method of this name that takes so many things.
    pub fn method_of(&self, member: &str, count: usize) -> Option<&Member> {
        let all = self.members.get(member)?;
        let fits = |m: &&Member| m.takes.as_ref().is_some_and(|takes| takes.len() == count);
        all.iter().find(fits)
    }
}

/// A type as class files write it.
pub fn form(kind: &str) -> String {
    let base = kind.trim_end_matches("[]");
    let depth = (kind.len() - base.len()) / 2;
    let text = match base {
        "void" => "V",
        "boolean" => "Z",
        "byte" => "B",
        "char" => "C",
        "short" => "S",
        "int" => "I",
        "long" => "J",
        "float" => "F",
        "double" => "D",
        class => return format!("{}L{};", "[".repeat(depth), class.replace('.', "/")),
    };
    "[".repeat(depth) + text
}

impl Member {
    pub fn form(&self) -> String {
        let takes: String = self.takes.iter().flatten().map(|t| form(t)).collect();
        format!("({takes}){}", form(&self.gives))
    }
}
