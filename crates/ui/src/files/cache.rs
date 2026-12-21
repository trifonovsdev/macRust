//! A cost-bounded map that drops the oldest entries first. Used for icons and
//! thumbnails, which would otherwise grow for as long as the process lives.

use std::collections::{HashMap, VecDeque};

pub struct Bounded<V> {
    map: HashMap<String, (V, usize)>,
    /// Keys in insertion order; each key is here exactly once.
    order: VecDeque<String>,
    total: usize,
    budget: usize,
}

impl<V> Bounded<V> {
    pub fn new(budget: usize) -> Self {
        Self { map: HashMap::new(), order: VecDeque::new(), total: 0, budget }
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.map.get(key).map(|e| &e.0)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn total(&self) -> usize {
        self.total
    }

    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.map.keys()
    }

    pub fn remove(&mut self, key: &str) -> Option<V> {
        let (v, cost) = self.map.remove(key)?;
        self.total -= cost;
        self.order.retain(|k| k != key);
        Some(v)
    }

    /// Stores `value`, evicting older entries over the budget. Entries `keep`
    /// names (what is on screen) stay even then.
    pub fn insert(&mut self, key: String, value: V, cost: usize, keep: impl Fn(&str) -> bool) {
        match self.map.insert(key.clone(), (value, cost)) {
            Some((_, old)) => self.total -= old,
            None => self.order.push_back(key),
        }
        self.total += cost;
        let mut left = self.order.len();
        while self.total > self.budget && left > 0 {
            left -= 1;
            let Some(k) = self.order.pop_front() else { break };
            if keep(&k) {
                self.order.push_back(k);
            } else if let Some((_, c)) = self.map.remove(&k) {
                self.total -= c;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_within_budget_and_keeps_what_is_on_screen() {
        let mut c: Bounded<u32> = Bounded::new(10);
        c.insert("seen".into(), 0, 4, |_| false);
        for i in 0..100 {
            c.insert(format!("k{i}"), i, 3, |k| k == "seen");
        }
        assert!(c.total() <= 10);
        assert_eq!(c.get("seen"), Some(&0));
        assert_eq!(c.get("k99"), Some(&99));
        assert!(!c.contains_key("k0"));
        // Re-inserting replaces the cost instead of adding it.
        c.insert("k99".into(), 1, 6, |_| false);
        assert!(c.total() <= 10);
        assert_eq!(c.remove("k99"), Some(1));
        assert_eq!(c.len(), c.order.len());
    }
}
