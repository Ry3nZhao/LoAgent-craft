//! How much an action matters (stage four S4-1): five levels, the higher the more explicit the
//! user's word must be. An app declares the levels of its own tools and effects in its manifest
//! (`[actions.<tool or effect kind>]`, host interface 4), so the levels of a mailbox's or a
//! calendar's actions come with the app that carries them out, not from LoAgent's core.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The five levels. In the manifest a level is its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum ActionLevel {
    /// 0: reads only (a web page, mail, memory).
    ReadOnly,
    /// 1: changes the user's own things (files, agenda, memory; marking mail read, archiving;
    /// their own external calendar without attendees).
    Own,
    /// 2: speaks for the user (a group message, a PR comment; declining an invitation).
    Speak,
    /// 3: asked every time: spends money, or reaches others enough that the user decides each
    /// time (sending mail, a calendar change that sends invitations: Q4-13).
    EachTime,
    /// 4: cannot be undone (deleting, a commit that cannot be taken back).
    Irreversible,
}

impl ActionLevel {
    pub const ALL: [ActionLevel; 5] = [
        ActionLevel::ReadOnly,
        ActionLevel::Own,
        ActionLevel::Speak,
        ActionLevel::EachTime,
        ActionLevel::Irreversible,
    ];

    pub fn number(self) -> u8 {
        self as u8
    }

    /// The level's name, as the user reads it.
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "只读",
            Self::Own => "改你自己的东西",
            Self::Speak => "替你发话",
            Self::EachTime => "每次都问你",
            Self::Irreversible => "不可逆",
        }
    }
}

impl TryFrom<u8> for ActionLevel {
    type Error = String;

    fn try_from(n: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .get(usize::from(n))
            .copied()
            .ok_or_else(|| format!("action level {n}: give 0 to 4"))
    }
}

impl From<ActionLevel> for u8 {
    fn from(l: ActionLevel) -> u8 {
        l.number()
    }
}

impl fmt::Display for ActionLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} 级（{}）", self.number(), self.label())
    }
}

/// The level of one tool or effect kind: `level`, raised by `raise` when a field of the call's
/// arguments (or the effect's payload) has a value: `raise = { attendees = 3 }` makes a calendar
/// change that sends invitations level 3 and one without level 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRule {
    pub level: ActionLevel,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub raise: BTreeMap<String, ActionLevel>,
}

impl ActionRule {
    pub fn new(level: ActionLevel) -> Self {
        Self {
            level,
            raise: BTreeMap::new(),
        }
    }

    /// The level for a call with these arguments (an effect's payload): never below `level`.
    pub fn level_for(&self, args: &Value) -> ActionLevel {
        self.raise
            .iter()
            .filter(|(field, _)| args.get(field.as_str()).is_some_and(has_value))
            .map(|(_, l)| *l)
            .fold(self.level, Ord::max)
    }
}

/// Whether a field counts as given: not null, not empty, not `false`.
fn has_value(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Number(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn levels_are_numbers() {
        assert_eq!(
            serde_json::to_value(ActionLevel::EachTime).unwrap(),
            json!(3)
        );
        let l: ActionLevel = serde_json::from_value(json!(4)).unwrap();
        assert_eq!(l, ActionLevel::Irreversible);
        assert!(serde_json::from_value::<ActionLevel>(json!(5)).is_err());
        assert!(ActionLevel::Speak > ActionLevel::Own);
        assert_eq!(ActionLevel::Irreversible.to_string(), "4 级（不可逆）");
    }

    #[test]
    fn a_field_with_a_value_raises_the_level() {
        let rule = ActionRule {
            level: ActionLevel::Own,
            raise: [("attendees".to_owned(), ActionLevel::EachTime)].into(),
        };
        assert_eq!(rule.level_for(&json!({"title": "x"})), ActionLevel::Own);
        assert_eq!(rule.level_for(&json!({"attendees": []})), ActionLevel::Own);
        assert_eq!(rule.level_for(&json!({"attendees": ""})), ActionLevel::Own);
        assert_eq!(
            rule.level_for(&json!({"attendees": null})),
            ActionLevel::Own
        );
        assert_eq!(
            rule.level_for(&json!({"attendees": ["a@example.com"]})),
            ActionLevel::EachTime
        );
        // A raise never lowers.
        let rule = ActionRule {
            level: ActionLevel::Irreversible,
            raise: [("x".to_owned(), ActionLevel::Own)].into(),
        };
        assert_eq!(rule.level_for(&json!({"x": 1})), ActionLevel::Irreversible);
    }
}
