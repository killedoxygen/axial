//! JSON files of other launchers.

use super::{
    Found, Loader, Note, moment, played,
    settings::{java_arguments, joined, memory, window},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

/// A value is decoded when it is asked for. One odd value does not hide the
/// others, and long lists that nobody asks for cost nothing.
#[derive(Default, Deserialize)]
#[serde(transparent)]
pub(super) struct Notes(BTreeMap<String, Box<RawValue>>);

impl Notes {
    pub(super) fn get<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_str(self.0.get(name)?.get()).ok()
    }

    /// Text that is not empty.
    pub(super) fn text(&self, name: &str) -> Option<String> {
        self.get(name)
            .filter(|text: &String| !text.trim().is_empty())
    }

    pub(super) fn number(&self, name: &str) -> Option<i64> {
        self.get(name)
    }

    /// The notes inside these notes, or none.
    pub(super) fn below(&self, name: &str) -> Self {
        self.get(name).unwrap_or_default()
    }

    pub(super) fn only(mut self, names: &[String]) -> Self {
        self.0.retain(|name, _| names.contains(name));
        self
    }

    /// Arguments, written as one line or as a list.
    pub(super) fn arguments(&self, name: &str) -> String {
        let list = self.get::<Vec<String>>(name);
        list.map(|words| joined(&words))
            .or_else(|| self.text(name))
            .unwrap_or_default()
    }

    /// A loader's name and version, under these names.
    pub(super) fn loader(&self, name: &str, version: &str) -> Option<Loader> {
        Some((self.text(name)?, self.text(version).unwrap_or_default()))
    }

    /// A date as text, in seconds or in milliseconds.
    pub(super) fn date(&self, name: &str) -> Option<String> {
        match self.number(name) {
            Some(milliseconds) if milliseconds > 100_000_000_000 => moment(milliseconds / 1000),
            Some(seconds) => moment(seconds),
            None => played(&self.text(name)?),
        }
    }
}

/// Each takes something over from a launcher's notes, under its names for it.
impl Found {
    pub(super) fn java(&mut self, notes: &Notes, name: &str) {
        java_arguments(&mut self.settings, &notes.arguments(name));
    }

    pub(super) fn memory(&mut self, notes: &Notes, max: &str, min: &str) {
        memory(&mut self.settings, notes.number(max), notes.number(min));
    }

    pub(super) fn window(&mut self, notes: &Notes, width: &str, height: &str) {
        let (width, height) = (notes.number(width), notes.number(height));
        window(&mut self.settings, width, height);
    }

    pub(super) fn commands(&mut self, notes: &Notes, names: &str) {
        let mut names = names.split(' ');
        if names.any(|name| notes.text(name).is_some()) {
            self.notes.push(Note::StartCommands);
        }
    }
}
