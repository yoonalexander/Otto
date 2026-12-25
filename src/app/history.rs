#![forbid(unsafe_code)]
//! Bounded undo/redo snapshot history for profile action editing.

use std::collections::VecDeque;

/// Default maximum number of undo snapshots retained in memory.
pub const DEFAULT_MAX_HISTORY: usize = 50;

/// Pure, bounded undo/redo stack storing full snapshots of type `T`.
#[derive(Debug, Clone)]
pub struct EditHistory<T> {
    undo_stack: VecDeque<T>,
    redo_stack: VecDeque<T>,
    max_depth: usize,
}

impl<T> EditHistory<T> {
    /// Creates an empty history with the specified maximum undo depth.
    pub fn new(max_depth: usize) -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            max_depth,
        }
    }

    /// Creates an empty history using [`DEFAULT_MAX_HISTORY`].
    pub fn default_bounded() -> Self {
        Self::new(DEFAULT_MAX_HISTORY)
    }

    /// Records a pre-edit snapshot onto the undo stack and clears the redo stack.
    pub fn push_undo(&mut self, snapshot: T) {
        if self.max_depth == 0 {
            self.redo_stack.clear();
            return;
        }
        if self.undo_stack.len() >= self.max_depth {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(snapshot);
        self.redo_stack.clear();
    }

    /// Moves `current` to the redo stack and returns the previous snapshot, if any.
    pub fn undo(&mut self, current: T) -> Option<T> {
        let prev = self.undo_stack.pop_back()?;
        if self.max_depth > 0 {
            if self.redo_stack.len() >= self.max_depth {
                self.redo_stack.pop_front();
            }
            self.redo_stack.push_back(current);
        }
        Some(prev)
    }

    /// Moves `current` to the undo stack and returns the next snapshot, if any.
    pub fn redo(&mut self, current: T) -> Option<T> {
        let next = self.redo_stack.pop_back()?;
        if self.max_depth > 0 {
            if self.undo_stack.len() >= self.max_depth {
                self.undo_stack.pop_front();
            }
            self.undo_stack.push_back(current);
        }
        Some(next)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }
}

impl<T> Default for EditHistory<T> {
    fn default() -> Self {
        Self::default_bounded()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_undo_redo_round_trip_and_new_edit_clears_redo() {
        let mut h = EditHistory::new(10);
        assert!(!h.can_undo());
        assert!(!h.can_redo());

        h.push_undo(0);
        h.push_undo(1);
        assert!(h.can_undo());
        assert!(!h.can_redo());

        assert_eq!(h.undo(2), Some(1));
        assert!(h.can_undo());
        assert!(h.can_redo());
        assert_eq!(h.undo(1), Some(0));
        assert!(!h.can_undo());
        assert_eq!(h.undo(0), None);

        assert_eq!(h.redo(0), Some(1));
        // A new edit discards remaining redo history.
        h.push_undo(1);
        assert!(!h.can_redo());
        assert_eq!(h.redo(99), None);
        assert_eq!(h.undo(99), Some(1));
    }

    #[test]
    fn bounded_capacity_evicts_oldest_snapshots() {
        let mut h = EditHistory::new(3);
        h.push_undo(1);
        h.push_undo(2);
        h.push_undo(3);
        h.push_undo(4); // evicts 1

        assert_eq!(h.undo(5), Some(4));
        assert_eq!(h.undo(4), Some(3));
        assert_eq!(h.undo(3), Some(2));
        assert_eq!(h.undo(2), None);
    }
}
