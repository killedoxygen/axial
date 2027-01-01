use super::tokenize::{TokenKind, VersionToken, tokenize_version_id};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedVersionId {
    pub base_id: String,
    pub variant_kind: String,
    pub shape: VersionShape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VersionShape {
    OldBeta {
        raw: String,
    },
    OldAlpha {
        raw: String,
    },
    Release {
        components: Vec<u32>,
    },
    PreRelease {
        release: String,
        label: String,
    },
    ReleaseCandidate {
        release: String,
        label: String,
    },
    ReleaseSnapshot {
        release: String,
        label: String,
    },
    WeeklySnapshot {
        year: u32,
        week: u32,
        channel: String,
        is_potato: bool,
    },
    CombatTest {
        release: String,
        label: String,
    },
    ExperimentalSnapshot {
        release: String,
        label: String,
    },
    DeepDarkExperimentalSnapshot {
        release: String,
        label: String,
    },
    Unknown,
}

impl VersionShape {
    pub(crate) fn base_release(&self) -> Option<&str> {
        match self {
            Self::PreRelease { release, .. }
            | Self::ReleaseCandidate { release, .. }
            | Self::ReleaseSnapshot { release, .. }
            | Self::CombatTest { release, .. }
            | Self::ExperimentalSnapshot { release, .. }
            | Self::DeepDarkExperimentalSnapshot { release, .. } => Some(release.as_str()),
            _ => None,
        }
    }

    pub(crate) fn stage_label(&self) -> &str {
        match self {
            Self::PreRelease { label, .. }
            | Self::ReleaseCandidate { label, .. }
            | Self::ReleaseSnapshot { label, .. }
            | Self::CombatTest { label, .. }
            | Self::ExperimentalSnapshot { label, .. }
            | Self::DeepDarkExperimentalSnapshot { label, .. } => label.as_str(),
            Self::WeeklySnapshot { channel, .. } => channel.as_str(),
            _ => "",
        }
    }
}

pub(crate) fn parse_version_id(raw_id: &str) -> ParsedVersionId {
    let (base_id, variant_kind) = strip_variant_suffix(raw_id);
    let shape = parse_shape(&base_id);
    ParsedVersionId {
        base_id,
        variant_kind,
        shape,
    }
}

fn parse_shape(base_id: &str) -> VersionShape {
    if let Some(shape) = parse_old_channel(base_id) {
        return shape;
    }
    let tokens = tokenize_version_id(base_id);
    parse_release_stage(&tokens)
        .or_else(|| parse_special_snapshot_family(&tokens))
        .or_else(|| parse_weekly_snapshot(&tokens))
        .or_else(|| parse_release(&tokens))
        .unwrap_or(VersionShape::Unknown)
}

fn parse_old_channel(base_id: &str) -> Option<VersionShape> {
    if base_id.len() > 1 && base_id.starts_with('b') {
        return Some(VersionShape::OldBeta {
            raw: base_id.to_string(),
        });
    }
    if base_id.len() > 1 && base_id.starts_with('a') {
        return Some(VersionShape::OldAlpha {
            raw: base_id.to_string(),
        });
    }
    None
}

fn parse_release_stage(tokens: &[VersionToken]) -> Option<VersionShape> {
    let separator_index = tokens
        .iter()
        .position(|token| matches!(token.kind, TokenKind::Separator('-' | '_')))?;
    let release = reconstruct_release(&tokens[..separator_index])?;
    let (stage, rest) = tokens[separator_index + 1..].split_first()?;
    let stage = stage.normalized.as_str();
    let (label, shape): (_, fn(String, String) -> VersionShape) =
        if let Some(label) = stage.strip_prefix("pre") {
            (label, |release, label| VersionShape::PreRelease {
                release,
                label,
            })
        } else if let Some(label) = stage.strip_prefix("rc") {
            (label, |release, label| VersionShape::ReleaseCandidate {
                release,
                label,
            })
        } else if stage == "snapshot" {
            ("", |release, label| VersionShape::ReleaseSnapshot {
                release,
                label,
            })
        } else {
            return None;
        };
    let label = if label.is_empty() {
        collect_compact_label(rest)
    } else {
        label.to_string()
    };
    (!label.is_empty()).then(|| shape(release, label))
}

fn parse_special_snapshot_family(tokens: &[VersionToken]) -> Option<VersionShape> {
    let underscore_index = tokens
        .iter()
        .position(|token| token.kind == TokenKind::Separator('_'))?;
    let release = reconstruct_release(&tokens[..underscore_index])?;
    let rest = &tokens[underscore_index + 1..];
    let words: Vec<_> = rest.iter().map(|token| token.normalized.as_str()).collect();
    let shape = match words[..] {
        ["combat", "-", ..] => VersionShape::CombatTest {
            release,
            label: collect_compact_label(&rest[2..]),
        },
        // Mojang spelled one of them with a capital I.
        ["experimental" | "experimentai", "-", "snapshot", "-", ..] => {
            VersionShape::ExperimentalSnapshot {
                release,
                label: collect_compact_label(&rest[4..]),
            }
        }
        [
            "deep",
            "_",
            "dark",
            "_",
            "experimental",
            "_",
            "snapshot",
            ref label @ ..,
        ] => {
            let label = match label {
                ["-", ..] => collect_compact_label(&rest[8..]),
                _ => String::new(),
            };
            return Some(VersionShape::DeepDarkExperimentalSnapshot { release, label });
        }
        _ => return None,
    };
    (!shape.stage_label().is_empty()).then_some(shape)
}

fn parse_weekly_snapshot(tokens: &[VersionToken]) -> Option<VersionShape> {
    if tokens.len() < 4 {
        return None;
    }
    let year = parse_fixed_number(tokens.first()?, 2)?;
    if !matches_word(tokens.get(1)?, "w") {
        return None;
    }
    let week = parse_fixed_number(tokens.get(2)?, 2)?;
    let channel = collect_compact_label(&tokens[3..]);
    if channel.is_empty() {
        return None;
    }
    let is_potato = channel.to_ascii_lowercase().contains("potato");
    Some(VersionShape::WeeklySnapshot {
        year,
        week,
        channel,
        is_potato,
    })
}

fn parse_release(tokens: &[VersionToken]) -> Option<VersionShape> {
    let components = super::parse_release_components(&reconstruct_release(tokens)?)?;
    Some(VersionShape::Release { components })
}

fn strip_variant_suffix(raw_id: &str) -> (String, String) {
    for suffix in ["_unobfuscated", "_original"] {
        if let Some(stripped) = raw_id.strip_suffix(suffix) {
            return (
                stripped.to_string(),
                suffix.trim_start_matches('_').to_string(),
            );
        }
    }
    (raw_id.to_string(), String::new())
}

fn reconstruct_release(tokens: &[VersionToken]) -> Option<String> {
    if tokens.is_empty() {
        return None;
    }
    let mut release = String::new();
    let mut expect_number = true;
    for token in tokens {
        match (&token.kind, expect_number) {
            (TokenKind::Number, true) => {
                release.push_str(&token.raw);
                expect_number = false;
            }
            (TokenKind::Separator('.'), false) => {
                release.push('.');
                expect_number = true;
            }
            _ => return None,
        }
    }
    if expect_number { None } else { Some(release) }
}

fn collect_compact_label(tokens: &[VersionToken]) -> String {
    tokens
        .iter()
        .filter(|token| !matches!(token.kind, TokenKind::Separator(_)))
        .map(|token| token.raw.as_str())
        .collect::<String>()
}

fn parse_fixed_number(token: &VersionToken, width: usize) -> Option<u32> {
    if !matches!(token.kind, TokenKind::Number) || token.raw.len() != width {
        return None;
    }
    token.raw.parse::<u32>().ok()
}

fn matches_word(token: &VersionToken, expected: &str) -> bool {
    matches!(token.kind, TokenKind::Word) && token.normalized == expected
}
