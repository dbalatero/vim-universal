//! Platform-neutral key identities, before Vim interpretation.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Character(char),
    Escape,
}
