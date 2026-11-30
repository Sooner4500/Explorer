use crate::state::canonical_key;
use std::path::{Path, PathBuf};

/// Browser-style session view history stack.
/// `Up` walks backward (`older`), `Down` walks forward (`newer`), and visiting
/// a new path while in the middle truncates the forward branch.
#[derive(Debug, Default, Clone)]
pub struct ViewHistory {
    entries: Vec<PathBuf>,
    cursor: Option<usize>,
}

impl ViewHistory {
    pub fn visit(&mut self, path: PathBuf) {
        if let Some(current) = self.current()
            && canonical_key(current) == canonical_key(&path)
        {
            return;
        }

        if let Some(c) = self.cursor {
            self.entries.truncate(c + 1);
        } else {
            self.entries.clear();
        }
        self.entries.push(path);
        self.cursor = Some(self.entries.len() - 1);
    }

    pub fn current(&self) -> Option<&Path> {
        self.cursor
            .and_then(|c| self.entries.get(c))
            .map(PathBuf::as_path)
    }

    #[cfg(test)]
    pub fn back(&mut self) -> Option<PathBuf> {
        self.back_if(|_| true)
    }

    #[cfg(test)]
    pub fn forward(&mut self) -> Option<PathBuf> {
        self.forward_if(|_| true)
    }

    pub fn back_existing(&mut self) -> Option<PathBuf> {
        self.back_if(|p| p.exists())
    }

    pub fn forward_existing(&mut self) -> Option<PathBuf> {
        self.forward_if(|p| p.exists())
    }

    fn back_if<F: Fn(&Path) -> bool>(&mut self, predicate: F) -> Option<PathBuf> {
        let mut c = self.cursor?;
        while c > 0 {
            c -= 1;
            if predicate(&self.entries[c]) {
                self.cursor = Some(c);
                return Some(self.entries[c].clone());
            }
        }
        None
    }

    fn forward_if<F: Fn(&Path) -> bool>(&mut self, predicate: F) -> Option<PathBuf> {
        let mut c = self.cursor?;
        while c + 1 < self.entries.len() {
            c += 1;
            if predicate(&self.entries[c]) {
                self.cursor = Some(c);
                return Some(self.entries[c].clone());
            }
        }
        None
    }

    pub fn position(&self) -> (usize, usize) {
        match self.cursor {
            Some(c) => (c + 1, self.entries.len()),
            None => (0, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_back_and_forward_and_truncates_on_branch() {
        let mut h = ViewHistory::default();
        h.visit(PathBuf::from("/a.png"));
        h.visit(PathBuf::from("/b.png"));
        h.visit(PathBuf::from("/c.png"));
        assert_eq!(h.position(), (3, 3));

        // Duplicate consecutive visit is a no-op
        h.visit(PathBuf::from("/c.png"));
        assert_eq!(h.position(), (3, 3));

        assert_eq!(h.back(), Some(PathBuf::from("/b.png")));
        assert_eq!(h.back(), Some(PathBuf::from("/a.png")));
        assert_eq!(h.back(), None);
        assert_eq!(h.position(), (1, 3));

        assert_eq!(h.forward(), Some(PathBuf::from("/b.png")));
        assert_eq!(h.position(), (2, 3));

        // Branching from middle discards `/c.png`
        h.visit(PathBuf::from("/x.png"));
        assert_eq!(h.position(), (3, 3));
        assert_eq!(h.forward(), None);
        assert_eq!(h.back(), Some(PathBuf::from("/b.png")));
        assert_eq!(h.forward(), Some(PathBuf::from("/x.png")));
    }
}
