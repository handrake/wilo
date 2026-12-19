use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::ops::{Deref, DerefMut, Index};

/// Abstraction over the backing map used by [`ScopeMap`].
///
/// Production code uses [`HashMap<K, V>`]; Kani proofs substitute a fixed-size
/// array map so CBMC verifies the exact undo-log and RAII rollback logic
/// without `hashbrown` SIMD/allocation state explosion.
pub(crate) trait ScopeMapBacking<K, V> {
    fn map_insert(&mut self, key: K, value: V) -> Option<V>;
    fn map_remove(&mut self, key: &K);
    fn map_get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash;
    fn map_contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash;
}

impl<K: Eq + Hash, V> ScopeMapBacking<K, V> for HashMap<K, V> {
    fn map_insert(&mut self, key: K, value: V) -> Option<V> {
        HashMap::insert(self, key, value)
    }

    fn map_remove(&mut self, key: &K) {
        HashMap::remove(self, key);
    }

    fn map_get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash,
    {
        HashMap::get(self, key)
    }

    fn map_contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash,
    {
        HashMap::contains_key(self, key)
    }
}

/// Abstraction over the backing set used by [`ScopeSet`].
pub(crate) trait ScopeSetBacking<K> {
    fn set_insert(&mut self, value: K) -> bool;
    fn set_remove(&mut self, value: &K);
    fn set_contains<Q>(&self, value: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash;
}

impl<K: Eq + Hash> ScopeSetBacking<K> for HashSet<K> {
    fn set_insert(&mut self, value: K) -> bool {
        HashSet::insert(self, value)
    }

    fn set_remove(&mut self, value: &K) {
        HashSet::remove(self, value);
    }

    fn set_contains<Q>(&self, value: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash,
    {
        HashSet::contains(self, value)
    }
}

/// Abstraction over the undo log stack used by [`ScopeMap`] and [`ScopeSet`].
///
/// Production code uses [`Vec<T>`]; Kani proofs use a bounded stack array to
/// avoid dynamic `RawVec` reallocation branches in CBMC.
pub(crate) trait UndoStack<T> {
    fn undo_len(&self) -> usize;
    fn undo_push(&mut self, item: T);
    fn undo_pop(&mut self) -> Option<T>;
}

impl<T> UndoStack<T> for Vec<T> {
    fn undo_len(&self) -> usize {
        Vec::len(self)
    }

    fn undo_push(&mut self, item: T) {
        Vec::push(self, item);
    }

    fn undo_pop(&mut self) -> Option<T> {
        Vec::pop(self)
    }
}

/// A lexically scoped map backed by a single [`HashMap`] and an undo log.
///
/// Entering a nested scope via [`ScopeMap::enter`] returns an RAII guard that
/// rolls back all insertions and shadowed entries on drop (including early
/// returns and unwinds), avoiding full-map clones on every scope boundary.
#[derive(Debug, Clone)]
pub(crate) struct ScopeMap<K, V, M = HashMap<K, V>, U = Vec<(K, Option<V>)>> {
    map: M,
    undo: U,
    depth: usize,
    _marker: std::marker::PhantomData<(K, V)>,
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
            _marker: std::marker::PhantomData,
        }
    }
}

impl<K, V, M, U> ScopeMap<K, V, M, U>
where
    M: ScopeMapBacking<K, V>,
    U: UndoStack<(K, Option<V>)>,
{
    #[cfg(kani)]
    fn from_parts(map: M, undo: U) -> Self {
        Self {
            map,
            undo,
            depth: 0,
            _marker: std::marker::PhantomData,
        }
    }

    pub(crate) fn enter(&mut self) -> ScopeMapGuard<'_, K, V, M, U> {
        let mark = self.undo.undo_len();
        self.depth += 1;
        ScopeMapGuard { scope: self, mark }
    }

    pub(crate) fn insert(&mut self, key: K, value: V)
    where
        K: Clone,
    {
        if self.depth == 0 {
            self.map.map_insert(key, value);
            return;
        }
        let undo_key = key.clone();
        let prev = self.map.map_insert(key, value);
        self.undo.undo_push((undo_key, prev));
    }

    pub(crate) fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash,
    {
        self.map.map_get(key)
    }

    pub(crate) fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash,
    {
        self.map.map_contains_key(key)
    }

    fn rollback(&mut self, mark: usize) {
        while self.undo.undo_len() > mark {
            if let Some((key, prev)) = self.undo.undo_pop() {
                match prev {
                    Some(val) => {
                        self.map.map_insert(key, val);
                    }
                    None => {
                        self.map.map_remove(&key);
                    }
                }
            }
        }
    }
}

impl<K, Q, V, M, U> Index<&Q> for ScopeMap<K, V, M, U>
where
    M: ScopeMapBacking<K, V>,
    U: UndoStack<(K, Option<V>)>,
    K: Borrow<Q>,
    Q: ?Sized + Eq + Hash,
{
    type Output = V;

    fn index(&self, key: &Q) -> &V {
        self.get(key).expect("no entry found for key")
    }
}

pub(crate) struct ScopeMapGuard<'a, K, V, M = HashMap<K, V>, U = Vec<(K, Option<V>)>>
where
    M: ScopeMapBacking<K, V>,
    U: UndoStack<(K, Option<V>)>,
{
    scope: &'a mut ScopeMap<K, V, M, U>,
    mark: usize,
}

impl<K, V, M, U> Deref for ScopeMapGuard<'_, K, V, M, U>
where
    M: ScopeMapBacking<K, V>,
    U: UndoStack<(K, Option<V>)>,
{
    type Target = ScopeMap<K, V, M, U>;

    fn deref(&self) -> &Self::Target {
        self.scope
    }
}

impl<K, V, M, U> DerefMut for ScopeMapGuard<'_, K, V, M, U>
where
    M: ScopeMapBacking<K, V>,
    U: UndoStack<(K, Option<V>)>,
{
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.scope
    }
}

impl<K, V, M, U> Drop for ScopeMapGuard<'_, K, V, M, U>
where
    M: ScopeMapBacking<K, V>,
    U: UndoStack<(K, Option<V>)>,
{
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
pub(crate) struct ScopeSet<K, S = HashSet<K>, U = Vec<K>> {
    set: S,
    undo: U,
    depth: usize,
    _marker: std::marker::PhantomData<K>,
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
            _marker: std::marker::PhantomData,
        }
    }
}

impl<K, S, U> ScopeSet<K, S, U>
where
    S: ScopeSetBacking<K>,
    U: UndoStack<K>,
{
    #[cfg(kani)]
    fn from_parts(set: S, undo: U) -> Self {
        Self {
            set,
            undo,
            depth: 0,
            _marker: std::marker::PhantomData,
        }
    }

    pub(crate) fn enter(&mut self) -> ScopeSetGuard<'_, K, S, U> {
        let mark = self.undo.undo_len();
        self.depth += 1;
        ScopeSetGuard { scope: self, mark }
    }

    pub(crate) fn insert(&mut self, value: K) -> bool
    where
        K: Clone + Eq + Hash,
    {
        if self.depth == 0 {
            return self.set.set_insert(value);
        }
        if self.set.set_contains(&value) {
            return false;
        }
        self.undo.undo_push(value.clone());
        self.set.set_insert(value)
    }

    pub(crate) fn contains<Q>(&self, value: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: ?Sized + Eq + Hash,
    {
        self.set.set_contains(value)
    }

    fn rollback(&mut self, mark: usize) {
        while self.undo.undo_len() > mark {
            if let Some(key) = self.undo.undo_pop() {
                self.set.set_remove(&key);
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
            _marker: std::marker::PhantomData,
        }
    }
}

pub(crate) struct ScopeSetGuard<'a, K, S = HashSet<K>, U = Vec<K>>
where
    S: ScopeSetBacking<K>,
    U: UndoStack<K>,
{
    scope: &'a mut ScopeSet<K, S, U>,
    mark: usize,
}

impl<K, S, U> Deref for ScopeSetGuard<'_, K, S, U>
where
    S: ScopeSetBacking<K>,
    U: UndoStack<K>,
{
    type Target = ScopeSet<K, S, U>;

    fn deref(&self) -> &Self::Target {
        self.scope
    }
}

impl<K, S, U> DerefMut for ScopeSetGuard<'_, K, S, U>
where
    S: ScopeSetBacking<K>,
    U: UndoStack<K>,
{
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.scope
    }
}

impl<K, S, U> Drop for ScopeSetGuard<'_, K, S, U>
where
    S: ScopeSetBacking<K>,
    U: UndoStack<K>,
{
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

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    const KEYS: usize = 4;
    const UNDO_CAP: usize = 10;

    /// Small fixed-capacity map over keys `0..KEYS` for tractable CBMC verification.
    struct ArrayMap<const N: usize>([Option<u8>; N]);

    impl<const N: usize> ArrayMap<N> {
        fn new() -> Self {
            Self([None; N])
        }
    }

    impl<const N: usize> ScopeMapBacking<usize, u8> for ArrayMap<N> {
        fn map_insert(&mut self, key: usize, value: u8) -> Option<u8> {
            std::mem::replace(&mut self.0[key], Some(value))
        }

        fn map_remove(&mut self, key: &usize) {
            self.0[*key] = None;
        }

        fn map_get<Q>(&self, key: &Q) -> Option<&u8>
        where
            usize: Borrow<Q>,
            Q: ?Sized + Eq + Hash,
        {
            // Find matching index in 0..N via Borrow equality.
            let mut i = 0;
            while i < N {
                if i.borrow() == key {
                    return self.0[i].as_ref();
                }
                i += 1;
            }
            None
        }

        fn map_contains_key<Q>(&self, key: &Q) -> bool
        where
            usize: Borrow<Q>,
            Q: ?Sized + Eq + Hash,
        {
            self.map_get(key).is_some()
        }
    }

    /// Small fixed-capacity set over keys `0..KEYS` for tractable CBMC verification.
    struct ArraySet<const N: usize>([bool; N]);

    impl<const N: usize> ArraySet<N> {
        fn new() -> Self {
            Self([false; N])
        }
    }

    impl<const N: usize> ScopeSetBacking<usize> for ArraySet<N> {
        fn set_insert(&mut self, value: usize) -> bool {
            let was = self.0[value];
            self.0[value] = true;
            !was
        }

        fn set_remove(&mut self, value: &usize) {
            self.0[*value] = false;
        }

        fn set_contains<Q>(&self, value: &Q) -> bool
        where
            usize: Borrow<Q>,
            Q: ?Sized + Eq + Hash,
        {
            let mut i = 0;
            while i < N {
                if i.borrow() == value {
                    return self.0[i];
                }
                i += 1;
            }
            false
        }
    }

    /// Fixed-capacity stack implementing [`UndoStack`] without heap allocation.
    struct ArrayUndo<T: Copy, const N: usize> {
        buf: [Option<T>; N],
        len: usize,
    }

    impl<T: Copy, const N: usize> ArrayUndo<T, N> {
        fn new() -> Self {
            Self {
                buf: [None; N],
                len: 0,
            }
        }
    }

    impl<T: Copy, const N: usize> UndoStack<T> for ArrayUndo<T, N> {
        fn undo_len(&self) -> usize {
            self.len
        }

        fn undo_push(&mut self, item: T) {
            assert!(self.len < N);
            self.buf[self.len] = Some(item);
            self.len += 1;
        }

        fn undo_pop(&mut self) -> Option<T> {
            if self.len == 0 {
                return None;
            }
            self.len -= 1;
            self.buf[self.len].take()
        }
    }

    type TestScopeMap =
        ScopeMap<usize, u8, ArrayMap<KEYS>, ArrayUndo<(usize, Option<u8>), UNDO_CAP>>;
    type TestScopeSet = ScopeSet<usize, ArraySet<KEYS>, ArrayUndo<usize, UNDO_CAP>>;

    fn any_key() -> usize {
        let k: usize = kani::any();
        kani::assume(k < KEYS);
        k
    }

    fn assert_map_matches(map: &TestScopeMap, expected: &[Option<u8>; KEYS]) {
        let mut k = 0;
        while k < KEYS {
            assert_eq!(map.get(&k).copied(), expected[k]);
            assert_eq!(map.contains_key(&k), expected[k].is_some());
            k += 1;
        }
    }

    fn assert_set_matches(set: &TestScopeSet, expected: &[bool; KEYS]) {
        let mut k = 0;
        while k < KEYS {
            assert_eq!(set.contains(&k), expected[k]);
            k += 1;
        }
    }

    fn early_return_scope(
        map: &mut TestScopeMap,
        k1: usize,
        v1: u8,
        k2: usize,
        v2: u8,
    ) -> Result<(), ()> {
        let mut g = map.enter();
        g.insert(k1, v1);
        g.insert(k2, v2);
        Err(())
    }

    #[kani::proof]
    #[kani::unwind(12)]
    fn verify_scope_map_refines_snapshot_stack() {
        let mut map = ScopeMap::from_parts(ArrayMap::new(), ArrayUndo::new());
        let mut root = [None; KEYS];

        // Up to 2 root-level inserts (depth 0 must not grow undo log).
        let mut r = 0u8;
        while r < 2 {
            if kani::any::<bool>() {
                let k = any_key();
                let v: u8 = kani::any();
                map.insert(k, v);
                root[k] = Some(v);
            }
            r += 1;
        }
        assert_eq!(map.depth, 0);
        assert_eq!(map.undo.undo_len(), 0);
        assert_map_matches(&map, &root);

        // Depth 1 -> Depth 2 -> Depth 3 nested scopes with shadowing, re-shadowing, and early return.
        {
            let mut s1 = map.enter();
            let mut snap1 = root;
            assert_eq!(s1.depth, 1);

            let mut i = 0u8;
            while i < 2 {
                if kani::any::<bool>() {
                    let k = any_key();
                    let v: u8 = kani::any();
                    s1.insert(k, v);
                    snap1[k] = Some(v);
                    assert_map_matches(&s1, &snap1);
                }
                i += 1;
            }

            {
                let mut s2 = s1.enter();
                let mut snap2 = snap1;
                assert_eq!(s2.depth, 2);

                let mut j = 0u8;
                while j < 2 {
                    let k = any_key();
                    let v: u8 = kani::any();
                    let was_present = snap2[k].is_some();
                    s2.insert(k, v);
                    snap2[k] = Some(v);
                    assert_map_matches(&s2, &snap2);
                    kani::cover!(was_present, "shadowing existing binding at depth 2");
                    kani::cover!(!was_present, "fresh binding at depth 2");
                    j += 1;
                }

                // Depth 3 early-return rollback must restore snap2 verbatim.
                let ek1 = any_key();
                let ev1: u8 = kani::any();
                let ek2 = any_key();
                let ev2: u8 = kani::any();
                assert!(early_return_scope(&mut s2, ek1, ev1, ek2, ev2).is_err());
                assert_eq!(s2.depth, 2);
                assert_map_matches(&s2, &snap2);
            }

            assert_eq!(s1.depth, 1);
            assert_map_matches(&s1, &snap1);
        }

        assert_eq!(map.depth, 0);
        assert_eq!(map.undo.undo_len(), 0);
        assert_map_matches(&map, &root);
    }

    #[kani::proof]
    #[kani::unwind(12)]
    fn verify_scope_map_root_clean() {
        let mut map = ScopeMap::from_parts(ArrayMap::new(), ArrayUndo::new());
        let mut root = [None; KEYS];

        let mut i = 0u8;
        while i < 3 {
            let k = any_key();
            let v: u8 = kani::any();
            map.insert(k, v);
            root[k] = Some(v);
            assert_eq!(map.depth, 0);
            assert_eq!(map.undo.undo_len(), 0);
            i += 1;
        }
        assert_map_matches(&map, &root);

        {
            let mut g = map.enter();
            g.insert(any_key(), kani::any());
            g.insert(any_key(), kani::any());
            assert_eq!(g.undo.undo_len(), 2);
        }

        assert_eq!(map.depth, 0);
        assert_eq!(map.undo.undo_len(), 0);
        assert_map_matches(&map, &root);
    }

    #[kani::proof]
    #[kani::unwind(12)]
    fn verify_scope_set_refines_snapshot_stack() {
        let mut set = ScopeSet::from_parts(ArraySet::new(), ArrayUndo::new());
        let mut root = [false; KEYS];

        let mut r = 0u8;
        while r < 2 {
            if kani::any::<bool>() {
                let k = any_key();
                let inserted = set.insert(k);
                assert_eq!(inserted, !root[k]);
                root[k] = true;
            }
            r += 1;
        }
        assert_eq!(set.depth, 0);
        assert_eq!(set.undo.undo_len(), 0);
        assert_set_matches(&set, &root);

        {
            let mut s1 = set.enter();
            let mut snap1 = root;
            assert_eq!(s1.depth, 1);

            let mut i = 0u8;
            while i < 2 {
                if kani::any::<bool>() {
                    let k = any_key();
                    let inserted = s1.insert(k);
                    assert_eq!(inserted, !snap1[k]);
                    snap1[k] = true;
                    assert_set_matches(&s1, &snap1);
                }
                i += 1;
            }

            {
                let mut s2 = s1.enter();
                let mut snap2 = snap1;
                assert_eq!(s2.depth, 2);

                let mut j = 0u8;
                while j < 3 {
                    let k = any_key();
                    let was_present = snap2[k];
                    let inserted = s2.insert(k);
                    assert_eq!(inserted, !was_present);
                    snap2[k] = true;
                    assert_set_matches(&s2, &snap2);
                    kani::cover!(was_present, "duplicate insert inside nested scope");
                    kani::cover!(!was_present, "fresh insert inside nested scope");
                    j += 1;
                }
            }

            assert_eq!(s1.depth, 1);
            assert_set_matches(&s1, &snap1);
        }

        assert_eq!(set.depth, 0);
        assert_eq!(set.undo.undo_len(), 0);
        assert_set_matches(&set, &root);
    }
}
