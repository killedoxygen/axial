#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TokenKind {
    Number,
    Word,
    Separator(char),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VersionToken {
    pub kind: TokenKind,
    pub raw: String,
    pub normalized: String,
}

pub(crate) fn tokenize_version_id(value: &str) -> Vec<VersionToken> {
    let mut tokens = Vec::<VersionToken>::new();
    for ch in value.chars() {
        let kind = if ch.is_ascii_digit() {
            TokenKind::Number
        } else if ch.is_ascii_alphabetic() {
            TokenKind::Word
        } else {
            TokenKind::Separator(ch)
        };
        match tokens.last_mut() {
            Some(last) if last.kind == kind && !matches!(kind, TokenKind::Separator(_)) => {
                last.raw.push(ch);
                last.normalized.push(ch.to_ascii_lowercase());
            }
            _ => tokens.push(VersionToken {
                kind,
                raw: ch.to_string(),
                normalized: ch.to_ascii_lowercase().to_string(),
            }),
        }
    }
    tokens
}
