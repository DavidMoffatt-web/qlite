//! What a window's procedure keeps between messages.
//!
//! Windows can call a window procedure again from inside itself: any call that sends a
//! message, asks another process or shows a dialog lets messages in. With a plain `RefCell`
//! the inner call's borrow then panics, and a panic ends the process. That crashed the Viewer
//! twice (a file handed over while it waited on the Helper, and while it closed).
//! A [`UiCell`] that is already in use reads as empty instead, which every handler must cope
//! with anyway: it is empty before the window opens and after it closes.
//! `tests/guardrails.rs` keeps plain `RefCell`s out of the window procedures' state.

use std::cell::{Ref, RefCell, RefMut};
use std::ops::{Deref, DerefMut};

pub struct UiCell<T>(RefCell<Option<T>>);

impl<T> UiCell<T> {
    pub const fn empty() -> Self {
        UiCell(RefCell::new(None))
    }

    /// The state, or `None` while an outer call is changing it.
    pub fn borrow(&self) -> Shared<'_, T> {
        Shared(self.0.try_borrow().ok(), None)
    }

    /// The state to change, or `None` while an outer call is using it. What is put into that
    /// `None` is dropped.
    pub fn borrow_mut(&self) -> Unique<'_, T> {
        Unique(self.0.try_borrow_mut().ok(), None)
    }
}

pub struct Shared<'a, T>(Option<Ref<'a, Option<T>>>, Option<T>);

pub struct Unique<'a, T>(Option<RefMut<'a, Option<T>>>, Option<T>);

impl<T> Deref for Shared<'_, T> {
    type Target = Option<T>;
    fn deref(&self) -> &Option<T> {
        self.0.as_deref().unwrap_or(&self.1)
    }
}

impl<T> Deref for Unique<'_, T> {
    type Target = Option<T>;
    fn deref(&self) -> &Option<T> {
        self.0.as_deref().unwrap_or(&self.1)
    }
}

impl<T> DerefMut for Unique<'_, T> {
    fn deref_mut(&mut self) -> &mut Option<T> {
        self.0.as_deref_mut().unwrap_or(&mut self.1)
    }
}

#[cfg(test)]
mod tests {
    use super::UiCell;

    #[test]
    fn a_message_that_arrives_inside_another_finds_no_state_and_changes_none() {
        let cell = UiCell::empty();
        assert!(cell.borrow().is_none());
        *cell.borrow_mut() = Some(1);
        {
            let mut outer = cell.borrow_mut();
            assert!(cell.borrow().is_none());
            assert!(cell.borrow_mut().take().is_none());
            *cell.borrow_mut() = Some(9);
            *outer = Some(2);
        }
        {
            let _reading = cell.borrow();
            assert!(cell.borrow().is_some());
            assert!(cell.borrow_mut().is_none());
        }
        assert_eq!(*cell.borrow(), Some(2));
    }
}
