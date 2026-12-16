//! Platform-neutral key identities, before Vim interpretation.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Character(char),
    Escape,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

impl Modifiers {
    pub fn has_non_shift_modifiers(&self) -> bool {
        self.control || self.alt || self.meta
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput {
    pub key: Key,
    pub modifiers: Modifiers,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VimModifiers {
    Plain,
    Ctrl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VimKey(pub Key, pub VimModifiers);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UnsupportedKeyInput;

impl TryFrom<KeyInput> for VimKey {
    type Error = UnsupportedKeyInput;

    fn try_from(input: KeyInput) -> Result<Self, Self::Error> {
        match (
            input.modifiers.control,
            input.modifiers.alt,
            input.modifiers.meta,
        ) {
            (false, false, false) => Ok(Self(input.key, VimModifiers::Plain)),
            (true, false, false) => Ok(Self(input.key, VimModifiers::Ctrl)),
            (_, _, _) => Err(UnsupportedKeyInput),
        }
    }
}
