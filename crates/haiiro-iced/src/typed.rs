//! [`Typed`]: what a secret field gives the app.

use std::ops::Deref;

use zeroize::Zeroizing;

/// A password the app holds between a secret [`crate::TextInput`] and whoever needs it: wiped when
/// it is dropped, and never printed. It takes the field's own buffer, so nothing is copied:
///
/// ```ignore
/// TextInput::new(&self.password).secret().on_input(|text| Message::Password(text.into()))
/// ```
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Typed(Zeroizing<String>);

impl Typed {
    /// Wipes it and leaves it empty.
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

impl From<&str> for Typed {
    fn from(s: &str) -> Self {
        s.to_owned().into()
    }
}

impl From<String> for Typed {
    fn from(text: String) -> Self {
        Self(Zeroizing::new(text))
    }
}

impl Deref for Typed {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Typed(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::freed_with;

    #[test]
    fn it_is_wiped_and_never_printed() {
        let text = String::from("hunter2");
        let (copies, shown) = freed_with("hunt", || {
            let mut typed = Typed::from(text);
            let shown = format!("{typed:?}");
            let taken = std::mem::take(&mut typed);
            assert!(typed.is_empty());
            typed = taken.clone();
            typed.clear();
            shown
        });
        assert_eq!((copies, shown.as_str()), (0, "Typed(..)"));
    }
}
