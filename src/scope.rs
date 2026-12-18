use std::borrow::Borrow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::ops::{Deref, DerefMut, Index};

/// A lexically scoped map backed by a single [`HashMap`] and an undo log.
///
/// Entering a nested scope via [`ScopeMap::enter`] returns an RAII guard that
/// rolls back all insertions and shadowed entries on drop (including early
/// returns and unwinds), avoiding full-map clones on every scope boundary.
#[derive(Debug, Clone)]
pub(crate) struct ScopeMap<K, V> {
    map: HashMap<K, V>,
    undo: Vec<(K, Option<V>)>,
    depth: usize,
}

impl<K, V> Default for ScopeMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> ScopeMap<K, V> {
    pub(crate) fn new() -> Self {
        Self {
            map: HashMap::new(),
            undo: Vec::new(),
            depth: 0,
        }
    }

    pub(crate) fn enter(&mut self) -> ScopeMapGuard<'_, K, V>
    where
        K: Eq + Hash,
    {
        let mark = self.undo.len();
        self.depth += 1;
        ScopeMapGuard { scope: self, mark }
    }

    pub(crate) fn insert(&mut self, key: K, value: V)
    where
        K: Eq + Hash + Clone,
    {
        if self.depth == 0 {
            self.map.insert(key, value);
            return;
        }
        match self.map.entry(key) {
            Entry::Occupied(mut entry) => {
                let prev = std::mem::replace(entry.get_mut(), value);
                self.undo.push((entry.key().clone(), Some(prev)));
            }
            Entry::Vacant(entry) => {
                self.undo.push((entry.key().clone(), None));
                entry.insert(value);
            }
        }
    }

    pub(crate) fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q> + Eq + Hash,
        Q: ?Sized + Eq + Hash,
    {
        self.map.get(key)
    }

    pub(crate) fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q> + Eq + Hash,
        Q: ?Sized + Eq + Hash,
    {
        self.map.contains_key(key)
    }

    fn rollback(&mut self, mark: usize)
    where
        K: Eq + Hash,
    {
        while self.undo.len() > mark {
            if let Some((key, prev)) = self.undo.pop() {
                match prev {
                    Some(val) => {
                        self.map.insert(key, val);
                    }
                    None => {
                        self.map.remove(&key);
                    }
                }
            }
        }
    }
}

impl<K, Q, V> Index<&Q> for ScopeMap<K, V>
where
    K: Borrow<Q> + Eq + Hash,
    Q: ?Sized + Eq + Hash,
{
    type Output = V;

    fn index(&self, key: &Q) -> &V {
        self.get(key).expect("no entry found for key")
    }
}

pub(crate) struct ScopeMapGuard<'a, K: Eq + Hash, V> {
    scope: &'a mut ScopeMap<K, V>,
    mark: usize,
}

impl<K: Eq + Hash, V> Deref for ScopeMapGuard<'_, K, V> {
    type Target = ScopeMap<K, V>;

    fn deref(&self) -> &Self::Target {
        self.scope
    }
}

impl<K: Eq + Hash, V> DerefMut for ScopeMapGuard<'_, K, V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.scope
    }
}

impl<K: Eq + Hash, V> Drop for ScopeMapGuard<'_, K, V> {
    fn drop(&mut self) {
        self.scope.depth -= 1;
        self.scope.rollback(self.mark);
    }
}

/// A lexically scoped set backed by a single [`HashSet`] and an undo log.
///
/// Entering a nested scope via [`ScopeSet::enter`] returns an RAII guard that
/// removes only entries newly added within that scope on drop.
#[derive(Debug, Clone)]
pub(crate) struct ScopeSet<K> {
    set: HashSet<K>,
    undo: Vec<K>,
    depth: usize,
}

impl<K> Default for ScopeSet<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> ScopeSet<K> {
    pub(crate) fn new() -> Self {
        Self {
            set: HashSet::new(),
            undo: Vec::new(),
            depth: 0,
        }
    }

    pub(crate) fn enter(&mut self) -> ScopeSetGuard<'_, K>
    where
        K: Eq + Hash,
    {
        let mark = self.undo.len();
        self.depth += 1;
        ScopeSetGuard { scope: self, mark }
    }

    pub(crate) fn insert(&mut self, value: K) -> bool
    where
        K: Eq + Hash + Clone,
    {
        if self.depth == 0 {
            return self.set.insert(value);
        }
        if self.set.contains(&value) {
            return false;
        }
        self.undo.push(value.clone());
        self.set.insert(value)
    }

    pub(crate) fn contains<Q>(&self, value: &Q) -> bool
    where
        K: Borrow<Q> + Eq + Hash,
        Q: ?Sized + Eq + Hash,
    {
        self.set.contains(value)
    }

    fn rollback(&mut self, mark: usize)
    where
        K: Eq + Hash,
    {
        while self.undo.len() > mark {
            if let Some(key) = self.undo.pop() {
                self.set.remove(&key);
            }
        }
    }
}

impl<K: Eq + Hash> FromIterator<K> for ScopeSet<K> {
    fn from_iter<T: IntoIterator<Item = K>>(iter: T) -> Self {
        Self {
            set: iter.into_iter().collect(),
            undo: Vec::new(),
            depth: 0,
        }
    }
}

pub(crate) struct ScopeSetGuard<'a, K: Eq + Hash> {
    scope: &'a mut ScopeSet<K>,
    mark: usize,
}

impl<K: Eq + Hash> Deref for ScopeSetGuard<'_, K> {
    type Target = ScopeSet<K>;

    fn deref(&self) -> &Self::Target {
        self.scope
    }
}

impl<K: Eq + Hash> DerefMut for ScopeSetGuard<'_, K> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.scope
    }
}

impl<K: Eq + Hash> Drop for ScopeSetGuard<'_, K> {
    fn drop(&mut self) {
        self.scope.depth -= 1;
        self.scope.rollback(self.mark);
    }
}

#[cfg(test)]
mod tests {
    use super::{ScopeMap, ScopeSet};

    #[test]
    fn scope_map_shadowing_and_rollback() {
        let mut map = ScopeMap::new();
        map.insert("a".to_string(), 1);
        assert!(map.undo.is_empty());

        {
            let mut inner = map.enter();
            inner.insert("a".to_string(), 2);
            inner.insert("b".to_string(), 3);
            assert_eq!(inner.get("a"), Some(&2));
            assert_eq!(inner["b"], 3);

            {
                let mut nested = inner.enter();
                nested.insert("a".to_string(), 4);
                nested.insert("a".to_string(), 5);
                nested.insert("c".to_string(), 6);
                assert_eq!(nested.get("a"), Some(&5));
                assert_eq!(nested.get("c"), Some(&6));
            }

            assert_eq!(inner.get("a"), Some(&2));
            assert_eq!(inner.get("b"), Some(&3));
            assert_eq!(inner.get("c"), None);
        }

        assert_eq!(map.get("a"), Some(&1));
        assert_eq!(map.get("b"), None);
        assert!(map.undo.is_empty());
        assert_eq!(map.depth, 0);
    }

    #[test]
    fn scope_map_rolls_back_on_early_return() {
        fn inner_fn(map: &mut ScopeMap<String, i32>) -> Result<(), ()> {
            let mut guard = map.enter();
            guard.insert("x".to_string(), 99);
            Err(())
        }

        let mut map = ScopeMap::new();
        map.insert("x".to_string(), 1);
        assert!(inner_fn(&mut map).is_err());
        assert_eq!(map.get("x"), Some(&1));
        assert_eq!(map.depth, 0);
    }

    #[test]
    fn scope_set_keeps_existing_entries_on_rollback() {
        let mut set: ScopeSet<&str> = ["a", "b"].into_iter().collect();
        assert!(set.undo.is_empty());

        {
            let mut inner = set.enter();
            assert!(!inner.insert("a"));
            assert!(inner.insert("c"));
            assert!(!inner.insert("c"));
            assert!(inner.contains("a"));
            assert!(inner.contains("c"));
        }

        assert!(set.contains("a"));
        assert!(set.contains("b"));
        assert!(!set.contains("c"));
        assert!(set.undo.is_empty());
        assert_eq!(set.depth, 0);
    }
}
