//! At most one folder listing runs and at most one refresh waits behind it.
//! Without this a busy slow folder cancels every listing before it finishes,
//! and F5 during the first load replaces it with a refresh.

#[derive(Default, Debug)]
pub struct Gate {
    busy: bool,
    queued: bool,
}

impl Gate {
    /// A new folder: whatever ran before is obsolete.
    pub fn navigate(&mut self) {
        self.busy = true;
        self.queued = false;
    }

    /// Asks for a refresh; true when it may start now.
    pub fn refresh(&mut self) -> bool {
        if self.busy {
            self.queued = true;
            false
        } else {
            self.busy = true;
            true
        }
    }

    /// The running listing ended; true when another refresh is due.
    pub fn finished(&mut self) -> bool {
        self.busy = false;
        std::mem::take(&mut self.queued)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_running_one_queued() {
        let mut g = Gate::default();
        g.navigate();
        assert!(!g.refresh());
        assert!(!g.refresh());
        assert!(g.finished());
        assert!(g.refresh());
        assert!(!g.finished());
        assert!(g.refresh());
        g.refresh();
        g.navigate();
        assert!(!g.finished());
    }
}
