pub(super) const LUST_PROP_RUNTIME: &str = r#"#[allow(dead_code)]
fn __lust_splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

#[allow(dead_code)]
fn __lust_prop_check<F: Fn(u64) -> bool>(name: &str, trials: u64, predicate: F) {
    let base_seed = std::env::var("LUST_PROP_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    let mut state = base_seed;
    for trial in 0..trials {
        state = __lust_splitmix64(state);
        if !predicate(state) {
            panic!("property '{}' failed at trial {} (seed={}, base={})", name, trial, state, base_seed);
        }
    }
}

#[allow(dead_code)]
fn __lust_prop_int(seed: u64, lo: i64, hi: i64) -> i64 {
    if lo > hi {
        panic!("prop-int: lower bound {} exceeds upper bound {}", lo, hi);
    }
    let span = (hi as i128 - lo as i128) as u128 + 1;
    let mixed = __lust_splitmix64(seed) as u128;
    let offset = if span == 0 { 0 } else { mixed % span };
    (lo as i128 + offset as i128) as i64
}

#[allow(dead_code)]
fn __lust_prop_bool(seed: u64) -> bool {
    (__lust_splitmix64(seed) >> 63) != 0
}

#[allow(dead_code)]
fn __lust_prop_string(seed: u64, max_len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut state = __lust_splitmix64(seed);
    let len = if max_len == 0 { 0 } else { (state as usize) % (max_len + 1) };
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        state = __lust_splitmix64(state);
        out.push(ALPHABET[(state as usize) % ALPHABET.len()] as char);
    }
    out
}
"#;

pub(super) const LUST_PLIST_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct LustPList<T> {
    head: Option<std::rc::Rc<LustPListNode<T>>>,
    len: usize,
}

#[allow(dead_code)]
#[derive(Debug)]
struct LustPListNode<T> {
    value: T,
    next: Option<std::rc::Rc<LustPListNode<T>>>,
}

#[allow(dead_code)]
impl<T> LustPList<T> {
    fn empty() -> Self {
        Self { head: None, len: 0 }
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn len(&self) -> usize {
        self.len
    }

    fn cons(value: T, tail: &Self) -> Self {
        Self {
            head: Some(std::rc::Rc::new(LustPListNode {
                value,
                next: tail.head.clone(),
            })),
            len: tail.len + 1,
        }
    }

    fn from_vec(items: Vec<T>) -> Self {
        let mut out = Self::empty();
        for item in items.into_iter().rev() {
            out = Self::cons(item, &out);
        }
        out
    }

    fn head(&self) -> crate::Maybe<T>
    where
        T: Clone,
    {
        match &self.head {
            Some(node) => crate::Maybe::Some(node.value.clone()),
            None => crate::Maybe::None,
        }
    }

    fn tail(&self) -> crate::Maybe<Self> {
        match &self.head {
            Some(node) => crate::Maybe::Some(Self {
                head: node.next.clone(),
                len: self.len - 1,
            }),
            None => crate::Maybe::None,
        }
    }

    fn to_vec(&self) -> Vec<T>
    where
        T: Clone,
    {
        let mut out = Vec::with_capacity(self.len);
        let mut cur = self.head.as_ref();
        while let Some(node) = cur {
            out.push(node.value.clone());
            cur = node.next.as_ref();
        }
        out
    }
}

impl<T: PartialEq> PartialEq for LustPList<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }
        let mut a = self.head.as_ref();
        let mut b = other.head.as_ref();
        while let (Some(na), Some(nb)) = (a, b) {
            if na.value != nb.value {
                return false;
            }
            a = na.next.as_ref();
            b = nb.next.as_ref();
        }
        true
    }
}

impl<T: Eq> Eq for LustPList<T> {}

impl<T: std::hash::Hash> std::hash::Hash for LustPList<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.len.hash(state);
        let mut cur = self.head.as_ref();
        while let Some(node) = cur {
            node.value.hash(state);
            cur = node.next.as_ref();
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct LustPVec<T> {
    root: Option<std::rc::Rc<LustPVecNode<T>>>,
    len: usize,
    shift: u32,
}

#[allow(dead_code)]
#[derive(Debug)]
enum LustPVecNode<T> {
    Branch(Vec<std::rc::Rc<LustPVecNode<T>>>),
    Leaf(Vec<T>),
}

#[allow(dead_code)]
impl<T> LustPVec<T> {
    const BITS: u32 = 5;
    const WIDTH: usize = 1 << Self::BITS;
    const MASK: usize = Self::WIDTH - 1;

    fn empty() -> Self {
        Self { root: None, len: 0, shift: 0 }
    }

    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn len(&self) -> usize {
        self.len
    }

    fn from_vec(items: Vec<T>) -> Self
    where
        T: Clone,
    {
        let mut out = Self::empty();
        for item in items {
            out = out.push(item);
        }
        out
    }

    fn get(&self, idx: usize) -> crate::Maybe<T>
    where
        T: Clone,
    {
        if idx >= self.len {
            return crate::Maybe::None;
        }
        let Some(mut cur) = self.root.as_ref() else {
            return crate::Maybe::None;
        };
        let mut s = self.shift;
        while s > 0 {
            match cur.as_ref() {
                LustPVecNode::Branch(children) => {
                    cur = &children[(idx >> s) & Self::MASK];
                    s -= Self::BITS;
                }
                LustPVecNode::Leaf(_) => unreachable!(),
            }
        }
        match cur.as_ref() {
            LustPVecNode::Leaf(items) => crate::Maybe::Some(items[idx & Self::MASK].clone()),
            LustPVecNode::Branch(_) => unreachable!(),
        }
    }

    fn set_node(
        node: &std::rc::Rc<LustPVecNode<T>>,
        idx: usize,
        val: T,
        shift: u32,
    ) -> std::rc::Rc<LustPVecNode<T>>
    where
        T: Clone,
    {
        match node.as_ref() {
            LustPVecNode::Leaf(items) => {
                let mut next = items.clone();
                next[idx & Self::MASK] = val;
                std::rc::Rc::new(LustPVecNode::Leaf(next))
            }
            LustPVecNode::Branch(children) => {
                let slot = (idx >> shift) & Self::MASK;
                let mut next = children.clone();
                next[slot] = Self::set_node(&children[slot], idx, val, shift - Self::BITS);
                std::rc::Rc::new(LustPVecNode::Branch(next))
            }
        }
    }

    fn set(&self, idx: usize, val: T) -> Self
    where
        T: Clone,
    {
        if idx >= self.len {
            panic!("pvec-set: index {} out of bounds for length {}", idx, self.len);
        }
        let root = Self::set_node(self.root.as_ref().unwrap(), idx, val, self.shift);
        Self { root: Some(root), len: self.len, shift: self.shift }
    }

    fn new_path(shift: u32, val: T) -> std::rc::Rc<LustPVecNode<T>> {
        if shift == 0 {
            std::rc::Rc::new(LustPVecNode::Leaf(vec![val]))
        } else {
            std::rc::Rc::new(LustPVecNode::Branch(vec![Self::new_path(shift - Self::BITS, val)]))
        }
    }

    fn push_node(
        node: &std::rc::Rc<LustPVecNode<T>>,
        idx: usize,
        val: T,
        shift: u32,
    ) -> std::rc::Rc<LustPVecNode<T>>
    where
        T: Clone,
    {
        match node.as_ref() {
            LustPVecNode::Leaf(items) => {
                let mut next = items.clone();
                next.push(val);
                std::rc::Rc::new(LustPVecNode::Leaf(next))
            }
            LustPVecNode::Branch(children) => {
                let slot = (idx >> shift) & Self::MASK;
                let mut next = children.clone();
                if slot < children.len() {
                    next[slot] = Self::push_node(&children[slot], idx, val, shift - Self::BITS);
                } else {
                    next.push(Self::new_path(shift - Self::BITS, val));
                }
                std::rc::Rc::new(LustPVecNode::Branch(next))
            }
        }
    }

    fn push(&self, val: T) -> Self
    where
        T: Clone,
    {
        let Some(root) = &self.root else {
            return Self {
                root: Some(std::rc::Rc::new(LustPVecNode::Leaf(vec![val]))),
                len: 1,
                shift: 0,
            };
        };
        let cap = 1usize << (self.shift + Self::BITS);
        if self.len >= cap {
            let new_shift = self.shift + Self::BITS;
            let new_root = std::rc::Rc::new(LustPVecNode::Branch(vec![
                root.clone(),
                Self::new_path(self.shift, val),
            ]));
            return Self { root: Some(new_root), len: self.len + 1, shift: new_shift };
        }
        Self {
            root: Some(Self::push_node(root, self.len, val, self.shift)),
            len: self.len + 1,
            shift: self.shift,
        }
    }

    fn pop_node(
        node: &std::rc::Rc<LustPVecNode<T>>,
        last_idx: usize,
        shift: u32,
    ) -> Option<std::rc::Rc<LustPVecNode<T>>>
    where
        T: Clone,
    {
        match node.as_ref() {
            LustPVecNode::Leaf(items) => {
                if items.len() <= 1 {
                    None
                } else {
                    let mut next = items.clone();
                    next.pop();
                    Some(std::rc::Rc::new(LustPVecNode::Leaf(next)))
                }
            }
            LustPVecNode::Branch(children) => {
                let slot = (last_idx >> shift) & Self::MASK;
                let mut next = children.clone();
                match Self::pop_node(&children[slot], last_idx, shift - Self::BITS) {
                    Some(updated) => next[slot] = updated,
                    None => {
                        next.pop();
                    }
                }
                if next.is_empty() {
                    None
                } else {
                    Some(std::rc::Rc::new(LustPVecNode::Branch(next)))
                }
            }
        }
    }

    fn pop(&self) -> crate::Maybe<Self>
    where
        T: Clone,
    {
        if self.len == 0 {
            return crate::Maybe::None;
        }
        if self.len == 1 {
            return crate::Maybe::Some(Self::empty());
        }
        let mut root = Self::pop_node(self.root.as_ref().unwrap(), self.len - 1, self.shift);
        let mut shift = self.shift;
        while shift > 0 {
            let single = match root.as_ref() {
                Some(node) => match node.as_ref() {
                    LustPVecNode::Branch(children) if children.len() == 1 => {
                        Some(children[0].clone())
                    }
                    _ => None,
                },
                None => None,
            };
            if let Some(child) = single {
                root = Some(child);
                shift -= Self::BITS;
            } else {
                break;
            }
        }
        crate::Maybe::Some(Self { root, len: self.len - 1, shift })
    }

    fn collect(node: &LustPVecNode<T>, out: &mut Vec<T>)
    where
        T: Clone,
    {
        match node {
            LustPVecNode::Leaf(items) => out.extend(items.iter().cloned()),
            LustPVecNode::Branch(children) => {
                for c in children {
                    Self::collect(c.as_ref(), out);
                }
            }
        }
    }

    fn to_vec(&self) -> Vec<T>
    where
        T: Clone,
    {
        let mut out = Vec::with_capacity(self.len);
        if let Some(root) = &self.root {
            Self::collect(root.as_ref(), &mut out);
        }
        out
    }
}

impl<T: PartialEq + Clone> PartialEq for LustPVec<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.to_vec() == other.to_vec()
    }
}

impl<T: Eq + Clone> Eq for LustPVec<T> {}

impl<T: std::hash::Hash + Clone> std::hash::Hash for LustPVec<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.to_vec().hash(state);
    }
}
"#;

pub(super) const LUST_PMAP_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct LustPMap<K, V> {
    root: std::rc::Rc<LustPMapNode<K, V>>,
    len: usize,
}

#[allow(dead_code)]
#[derive(Debug)]
enum LustPMapNode<K, V> {
    Empty,
    Leaf { hash: u64, key: K, val: V },
    Collision { hash: u64, entries: Vec<(K, V)> },
    Branch { bitmap: u32, children: Vec<std::rc::Rc<LustPMapNode<K, V>>> },
}

#[allow(dead_code)]
impl<K: Eq + std::hash::Hash + Clone, V: Clone> LustPMap<K, V> {
    const BITS: u32 = 5;
    const MASK: u64 = (1 << Self::BITS) - 1;

    fn hash_key(key: &K) -> u64 {
        use std::hash::Hasher;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut h);
        h.finish()
    }

    fn empty() -> Self {
        Self { root: std::rc::Rc::new(LustPMapNode::Empty), len: 0 }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn contains_key(&self, key: &K) -> bool {
        matches!(self.get(key), crate::Maybe::Some(_))
    }

    fn get(&self, key: &K) -> crate::Maybe<V> {
        let hash = Self::hash_key(key);
        let mut cur = self.root.as_ref();
        let mut shift = 0u32;
        loop {
            match cur {
                LustPMapNode::Empty => return crate::Maybe::None,
                LustPMapNode::Leaf { hash: lh, key: lk, val } => {
                    return if *lh == hash && lk == key {
                        crate::Maybe::Some(val.clone())
                    } else {
                        crate::Maybe::None
                    };
                }
                LustPMapNode::Collision { hash: ch, entries } => {
                    if *ch != hash {
                        return crate::Maybe::None;
                    }
                    return match entries.iter().find(|(ek, _)| ek == key) {
                        Some((_, v)) => crate::Maybe::Some(v.clone()),
                        None => crate::Maybe::None,
                    };
                }
                LustPMapNode::Branch { bitmap, children } => {
                    let bit = 1u32 << ((hash >> shift) & Self::MASK);
                    if bitmap & bit == 0 {
                        return crate::Maybe::None;
                    }
                    let idx = (bitmap & (bit - 1)).count_ones() as usize;
                    cur = children[idx].as_ref();
                    shift += Self::BITS;
                }
            }
        }
    }

    fn insert_node(
        node: &std::rc::Rc<LustPMapNode<K, V>>,
        hash: u64,
        key: K,
        val: V,
        shift: u32,
    ) -> (std::rc::Rc<LustPMapNode<K, V>>, bool) {
        match node.as_ref() {
            LustPMapNode::Empty => {
                (std::rc::Rc::new(LustPMapNode::Leaf { hash, key, val }), true)
            }
            LustPMapNode::Leaf { hash: lh, key: lk, val: lv } => {
                if *lh == hash && lk == &key {
                    return (
                        std::rc::Rc::new(LustPMapNode::Leaf { hash, key, val }),
                        false,
                    );
                }
                if *lh == hash {
                    return (
                        std::rc::Rc::new(LustPMapNode::Collision {
                            hash,
                            entries: vec![(lk.clone(), lv.clone()), (key, val)],
                        }),
                        true,
                    );
                }
                let mut branch = std::rc::Rc::new(LustPMapNode::Branch {
                    bitmap: 0,
                    children: Vec::new(),
                });
                let (b1, _) = Self::insert_node(&branch, *lh, lk.clone(), lv.clone(), shift);
                branch = b1;
                let (b2, added) = Self::insert_node(&branch, hash, key, val, shift);
                (b2, added)
            }
            LustPMapNode::Collision { hash: ch, entries } => {
                if *ch == hash {
                    let mut next = entries.clone();
                    if let Some(slot) = next.iter_mut().find(|(ek, _)| ek == &key) {
                        slot.1 = val;
                        return (
                            std::rc::Rc::new(LustPMapNode::Collision { hash, entries: next }),
                            false,
                        );
                    }
                    next.push((key, val));
                    return (
                        std::rc::Rc::new(LustPMapNode::Collision { hash, entries: next }),
                        true,
                    );
                }
                let bit_old = 1u32 << ((*ch >> shift) & Self::MASK);
                let branch = std::rc::Rc::new(LustPMapNode::Branch {
                    bitmap: bit_old,
                    children: vec![node.clone()],
                });
                Self::insert_node(&branch, hash, key, val, shift)
            }
            LustPMapNode::Branch { bitmap, children } => {
                let bit = 1u32 << ((hash >> shift) & Self::MASK);
                let idx = (bitmap & (bit - 1)).count_ones() as usize;
                if bitmap & bit == 0 {
                    let mut next_children = children.clone();
                    next_children.insert(
                        idx,
                        std::rc::Rc::new(LustPMapNode::Leaf { hash, key, val }),
                    );
                    (
                        std::rc::Rc::new(LustPMapNode::Branch {
                            bitmap: bitmap | bit,
                            children: next_children,
                        }),
                        true,
                    )
                } else {
                    let (updated, added) =
                        Self::insert_node(&children[idx], hash, key, val, shift + Self::BITS);
                    let mut next_children = children.clone();
                    next_children[idx] = updated;
                    (
                        std::rc::Rc::new(LustPMapNode::Branch {
                            bitmap: *bitmap,
                            children: next_children,
                        }),
                        added,
                    )
                }
            }
        }
    }

    fn insert(&self, key: K, val: V) -> Self {
        let hash = Self::hash_key(&key);
        let (root, added) = Self::insert_node(&self.root, hash, key, val, 0);
        Self { root, len: self.len + usize::from(added) }
    }

    fn remove_node(
        node: &std::rc::Rc<LustPMapNode<K, V>>,
        hash: u64,
        key: &K,
        shift: u32,
    ) -> (std::rc::Rc<LustPMapNode<K, V>>, bool) {
        match node.as_ref() {
            LustPMapNode::Empty => (node.clone(), false),
            LustPMapNode::Leaf { hash: lh, key: lk, .. } => {
                if *lh == hash && lk == key {
                    (std::rc::Rc::new(LustPMapNode::Empty), true)
                } else {
                    (node.clone(), false)
                }
            }
            LustPMapNode::Collision { hash: ch, entries } => {
                if *ch != hash {
                    return (node.clone(), false);
                }
                let Some(pos) = entries.iter().position(|(ek, _)| ek == key) else {
                    return (node.clone(), false);
                };
                let mut next = entries.clone();
                next.remove(pos);
                let rebuilt = if next.len() == 1 {
                    let (k, v) = next.pop().unwrap();
                    std::rc::Rc::new(LustPMapNode::Leaf { hash, key: k, val: v })
                } else {
                    std::rc::Rc::new(LustPMapNode::Collision { hash, entries: next })
                };
                (rebuilt, true)
            }
            LustPMapNode::Branch { bitmap, children } => {
                let bit = 1u32 << ((hash >> shift) & Self::MASK);
                if bitmap & bit == 0 {
                    return (node.clone(), false);
                }
                let idx = (bitmap & (bit - 1)).count_ones() as usize;
                let (updated, removed) =
                    Self::remove_node(&children[idx], hash, key, shift + Self::BITS);
                if !removed {
                    return (node.clone(), false);
                }
                if matches!(updated.as_ref(), LustPMapNode::Empty) {
                    let mut next_children = children.clone();
                    next_children.remove(idx);
                    let next_bitmap = bitmap & !bit;
                    if next_children.is_empty() {
                        return (std::rc::Rc::new(LustPMapNode::Empty), true);
                    }
                    if next_children.len() == 1
                        && matches!(
                            next_children[0].as_ref(),
                            LustPMapNode::Leaf { .. } | LustPMapNode::Collision { .. }
                        )
                    {
                        return (next_children.pop().unwrap(), true);
                    }
                    return (
                        std::rc::Rc::new(LustPMapNode::Branch {
                            bitmap: next_bitmap,
                            children: next_children,
                        }),
                        true,
                    );
                }
                let mut next_children = children.clone();
                next_children[idx] = updated;
                (
                    std::rc::Rc::new(LustPMapNode::Branch {
                        bitmap: *bitmap,
                        children: next_children,
                    }),
                    true,
                )
            }
        }
    }

    fn remove(&self, key: &K) -> Self {
        let hash = Self::hash_key(key);
        let (root, removed) = Self::remove_node(&self.root, hash, key, 0);
        Self { root, len: self.len - usize::from(removed) }
    }

    fn collect_entries(node: &LustPMapNode<K, V>, out: &mut Vec<(K, V)>) {
        match node {
            LustPMapNode::Empty => {}
            LustPMapNode::Leaf { key, val, .. } => out.push((key.clone(), val.clone())),
            LustPMapNode::Collision { entries, .. } => {
                for (k, v) in entries {
                    out.push((k.clone(), v.clone()));
                }
            }
            LustPMapNode::Branch { children, .. } => {
                for c in children {
                    Self::collect_entries(c.as_ref(), out);
                }
            }
        }
    }

    fn keys(&self) -> Vec<K> {
        let mut raw = Vec::with_capacity(self.len);
        Self::collect_entries(self.root.as_ref(), &mut raw);
        raw.into_iter().map(|(k, _)| k).collect()
    }

    fn entries(&self) -> Vec<crate::Pair<K, V>> {
        let mut raw = Vec::with_capacity(self.len);
        Self::collect_entries(self.root.as_ref(), &mut raw);
        raw.into_iter()
            .map(|(first, second)| crate::Pair { first, second })
            .collect()
    }
}

impl<K: Eq + std::hash::Hash + Clone, V: PartialEq + Clone> PartialEq for LustPMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len {
            return false;
        }
        let mut raw = Vec::with_capacity(self.len);
        Self::collect_entries(self.root.as_ref(), &mut raw);
        raw.iter().all(|(k, v)| match other.get(k) {
            crate::Maybe::Some(ov) => &ov == v,
            crate::Maybe::None => false,
        })
    }
}

impl<K: Eq + std::hash::Hash + Clone, V: Eq + Clone> Eq for LustPMap<K, V> {}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct LustPSet<T> {
    inner: LustPMap<T, ()>,
}

#[allow(dead_code)]
impl<T: Eq + std::hash::Hash + Clone> LustPSet<T> {
    fn empty() -> Self {
        Self { inner: LustPMap::empty() }
    }

    fn insert(&self, item: T) -> Self {
        Self { inner: self.inner.insert(item, ()) }
    }

    fn remove(&self, item: &T) -> Self {
        Self { inner: self.inner.remove(item) }
    }

    fn contains(&self, item: &T) -> bool {
        self.inner.contains_key(item)
    }

    fn len(&self) -> usize {
        self.inner.len()
    }

    fn to_vec(&self) -> Vec<T> {
        self.inner.keys()
    }
}

impl<T: Eq + std::hash::Hash + Clone> PartialEq for LustPSet<T> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl<T: Eq + std::hash::Hash + Clone> Eq for LustPSet<T> {}
"#;

pub(super) const LUST_SEXPR_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum LustSExpr {
    Sym(String),
    Int(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Char(char),
    List(Vec<LustSExpr>),
}

#[allow(dead_code)]
impl LustSExpr {
    fn tag(&self) -> String {
        match self {
            Self::Sym(_) => "sym",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Str(_) => "str",
            Self::Bool(_) => "bool",
            Self::Char(_) => "char",
            Self::List(_) => "list",
        }
        .to_owned()
    }

    fn items(&self) -> crate::Maybe<Vec<Self>> {
        match self {
            Self::List(items) => crate::Maybe::Some(items.clone()),
            _ => crate::Maybe::None,
        }
    }

    fn to_string(&self) -> String {
        format!("{}", self)
    }
}

impl std::fmt::Display for LustSExpr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sym(s) => f.write_str(s),
            Self::Int(n) => write!(f, "{}", n),
            Self::Float(v) => write!(f, "{}", v),
            Self::Bool(b) => write!(f, "{}", b),
            Self::Char(c) => write!(f, "{:?}", c),
            Self::Str(s) => write!(f, "{:?}", s),
            Self::List(items) => {
                f.write_str("(")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" ")?;
                    }
                    write!(f, "{}", item)?;
                }
                f.write_str(")")
            }
        }
    }
}
"#;

pub(super) const LUST_BIGINT_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct LustBigInt {
    neg: bool,
    limbs: Vec<u32>,
}

#[allow(dead_code)]
impl LustBigInt {
    const BASE: u64 = 1_000_000_000;

    fn zero() -> Self {
        Self { neg: false, limbs: Vec::new() }
    }

    fn one() -> Self {
        Self { neg: false, limbs: vec![1] }
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn normalize(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
        if self.limbs.is_empty() {
            self.neg = false;
        }
    }

    fn from_i128(value: i128) -> Self {
        if value == 0 {
            return Self::zero();
        }
        let neg = value < 0;
        let mut mag = value.unsigned_abs();
        let mut limbs = Vec::new();
        while mag > 0 {
            limbs.push((mag % (Self::BASE as u128)) as u32);
            mag /= Self::BASE as u128;
        }
        Self { neg, limbs }
    }

    fn parse(s: &str) -> crate::Result<Self, String> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return crate::Result::Err(format!("invalid bigint '{}': empty string", s));
        }
        let (neg, digits) = if let Some(rest) = trimmed.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = trimmed.strip_prefix('+') {
            (false, rest)
        } else {
            (false, trimmed)
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return crate::Result::Err(format!("invalid bigint '{}'", s));
        }
        let mut limbs = Vec::with_capacity(digits.len().div_ceil(9));
        let mut end = digits.len();
        while end > 0 {
            let start = end.saturating_sub(9);
            let chunk: u32 = digits[start..end].parse().unwrap();
            limbs.push(chunk);
            end = start;
        }
        let mut out = Self { neg, limbs };
        out.normalize();
        crate::Result::Ok(out)
    }

    fn cmp_mag(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
        match a.len().cmp(&b.len()) {
            std::cmp::Ordering::Equal => {
                for (da, db) in a.iter().rev().zip(b.iter().rev()) {
                    match da.cmp(db) {
                        std::cmp::Ordering::Equal => {}
                        ord => return ord,
                    }
                }
                std::cmp::Ordering::Equal
            }
            ord => ord,
        }
    }

    fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let n = a.len().max(b.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0u64;
        for i in 0..n {
            let sum = a.get(i).copied().unwrap_or(0) as u64
                + b.get(i).copied().unwrap_or(0) as u64
                + carry;
            if sum >= Self::BASE {
                out.push((sum - Self::BASE) as u32);
                carry = 1;
            } else {
                out.push(sum as u32);
                carry = 0;
            }
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        out
    }

    fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(a.len());
        let mut borrow = 0i64;
        for i in 0..a.len() {
            let mut diff = a[i] as i64 - b.get(i).copied().unwrap_or(0) as i64 - borrow;
            if diff < 0 {
                diff += Self::BASE as i64;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out.push(diff as u32);
        }
        while out.last() == Some(&0) {
            out.pop();
        }
        out
    }

    fn mul_u32(a: &[u32], k: u32) -> Vec<u32> {
        if k == 0 || a.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(a.len() + 1);
        let mut carry = 0u64;
        for &d in a {
            let prod = d as u64 * k as u64 + carry;
            out.push((prod % Self::BASE) as u32);
            carry = prod / Self::BASE;
        }
        if carry > 0 {
            out.push(carry as u32);
        }
        out
    }

    fn add(a: &Self, b: &Self) -> Self {
        let mut out = if a.neg == b.neg {
            Self { neg: a.neg, limbs: Self::add_mag(&a.limbs, &b.limbs) }
        } else {
            match Self::cmp_mag(&a.limbs, &b.limbs) {
                std::cmp::Ordering::Equal => Self::zero(),
                std::cmp::Ordering::Greater => {
                    Self { neg: a.neg, limbs: Self::sub_mag(&a.limbs, &b.limbs) }
                }
                std::cmp::Ordering::Less => {
                    Self { neg: b.neg, limbs: Self::sub_mag(&b.limbs, &a.limbs) }
                }
            }
        };
        out.normalize();
        out
    }

    fn neg(a: &Self) -> Self {
        if a.is_zero() {
            Self::zero()
        } else {
            Self { neg: !a.neg, limbs: a.limbs.clone() }
        }
    }

    fn abs(a: &Self) -> Self {
        Self { neg: false, limbs: a.limbs.clone() }
    }

    fn sub(a: &Self, b: &Self) -> Self {
        Self::add(a, &Self::neg(b))
    }

    fn mul(a: &Self, b: &Self) -> Self {
        if a.is_zero() || b.is_zero() {
            return Self::zero();
        }
        let mut limbs = vec![0u64; a.limbs.len() + b.limbs.len()];
        for (i, &da) in a.limbs.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &db) in b.limbs.iter().enumerate() {
                let cur = limbs[i + j] + da as u64 * db as u64 + carry;
                limbs[i + j] = cur % Self::BASE;
                carry = cur / Self::BASE;
            }
            if carry > 0 {
                limbs[i + b.limbs.len()] += carry;
            }
        }
        let mut out = Self {
            neg: a.neg != b.neg,
            limbs: limbs.into_iter().map(|d| d as u32).collect(),
        };
        out.normalize();
        out
    }

    fn div_rem_mag(a: &[u32], b: &[u32]) -> (Vec<u32>, Vec<u32>) {
        if b.is_empty() {
            panic!("bigint division by zero");
        }
        if Self::cmp_mag(a, b) == std::cmp::Ordering::Less {
            return (Vec::new(), a.to_vec());
        }
        let mut q = vec![0u32; a.len()];
        let mut rem: Vec<u32> = Vec::new();
        for i in (0..a.len()).rev() {
            if !rem.is_empty() || a[i] != 0 {
                rem.insert(0, a[i]);
            }
            let mut lo = 0u64;
            let mut hi = Self::BASE - 1;
            let mut best = 0u32;
            while lo <= hi {
                let mid = (lo + hi) / 2;
                let prod = Self::mul_u32(b, mid as u32);
                if Self::cmp_mag(&prod, &rem) != std::cmp::Ordering::Greater {
                    best = mid as u32;
                    lo = mid + 1;
                } else {
                    if mid == 0 {
                        break;
                    }
                    hi = mid - 1;
                }
            }
            if best > 0 {
                let prod = Self::mul_u32(b, best);
                rem = Self::sub_mag(&rem, &prod);
            }
            q[i] = best;
        }
        while q.last() == Some(&0) {
            q.pop();
        }
        while rem.last() == Some(&0) {
            rem.pop();
        }
        (q, rem)
    }

    fn div(a: &Self, b: &Self) -> Self {
        let (q, _) = Self::div_rem_mag(&a.limbs, &b.limbs);
        let mut out = Self { neg: a.neg != b.neg, limbs: q };
        out.normalize();
        out
    }

    fn rem(a: &Self, b: &Self) -> Self {
        let (_, r) = Self::div_rem_mag(&a.limbs, &b.limbs);
        let mut out = Self { neg: a.neg, limbs: r };
        out.normalize();
        out
    }

    fn pow(base: &Self, mut exp: u64) -> Self {
        let mut result = Self::one();
        let mut factor = base.clone();
        while exp > 0 {
            if exp & 1 == 1 {
                result = Self::mul(&result, &factor);
            }
            exp >>= 1;
            if exp > 0 {
                factor = Self::mul(&factor, &factor);
            }
        }
        result
    }

    fn gcd(a: &Self, b: &Self) -> Self {
        let mut x = a.limbs.clone();
        let mut y = b.limbs.clone();
        while !y.is_empty() {
            let (_, r) = Self::div_rem_mag(&x, &y);
            x = y;
            y = r;
        }
        let mut out = Self { neg: false, limbs: x };
        out.normalize();
        out
    }

    fn to_i64(a: &Self) -> crate::Result<i64, String> {
        let mut mag = 0u128;
        for &d in a.limbs.iter().rev() {
            match mag
                .checked_mul(Self::BASE as u128)
                .and_then(|v| v.checked_add(d as u128))
            {
                Some(next) => mag = next,
                None => return crate::Result::Err(format!("bigint {} overflows i64", a)),
            }
        }
        if a.neg {
            if mag > (i64::MAX as u128) + 1 {
                crate::Result::Err(format!("bigint {} overflows i64", a))
            } else if mag == (i64::MAX as u128) + 1 {
                crate::Result::Ok(i64::MIN)
            } else {
                crate::Result::Ok(-(mag as i64))
            }
        } else if mag > i64::MAX as u128 {
            crate::Result::Err(format!("bigint {} overflows i64", a))
        } else {
            crate::Result::Ok(mag as i64)
        }
    }

    fn to_f64(a: &Self) -> f64 {
        let mut acc = 0.0f64;
        for &d in a.limbs.iter().rev() {
            acc = acc * (Self::BASE as f64) + (d as f64);
        }
        if a.neg { -acc } else { acc }
    }

    fn to_string(a: &Self) -> String {
        format!("{}", a)
    }
}

impl std::cmp::Ord for LustBigInt {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        match (self.neg, other.neg) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            (false, false) => Self::cmp_mag(&self.limbs, &other.limbs),
            (true, true) => Self::cmp_mag(&other.limbs, &self.limbs),
        }
    }
}

impl std::cmp::PartialOrd for LustBigInt {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for LustBigInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.limbs.is_empty() {
            return f.write_str("0");
        }
        if self.neg {
            f.write_str("-")?;
        }
        let mut iter = self.limbs.iter().rev();
        if let Some(first) = iter.next() {
            write!(f, "{}", first)?;
        }
        for limb in iter {
            write!(f, "{:09}", limb)?;
        }
        Ok(())
    }
}

impl std::fmt::Debug for LustBigInt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
"#;

pub(super) const LUST_RATIONAL_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct LustRational {
    num: LustBigInt,
    den: LustBigInt,
}

#[allow(dead_code)]
impl LustRational {
    fn new(mut num: LustBigInt, mut den: LustBigInt) -> Self {
        if den.is_zero() {
            panic!("rational denominator cannot be zero");
        }
        if num.is_zero() {
            return Self { num: LustBigInt::zero(), den: LustBigInt::one() };
        }
        if den.neg {
            num = LustBigInt::neg(&num);
            den = LustBigInt::neg(&den);
        }
        let g = LustBigInt::gcd(&num, &den);
        if g != LustBigInt::one() {
            num = LustBigInt::div(&num, &g);
            den = LustBigInt::div(&den, &g);
        }
        Self { num, den }
    }

    fn add(a: &Self, b: &Self) -> Self {
        let num = LustBigInt::add(
            &LustBigInt::mul(&a.num, &b.den),
            &LustBigInt::mul(&b.num, &a.den),
        );
        let den = LustBigInt::mul(&a.den, &b.den);
        Self::new(num, den)
    }

    fn sub(a: &Self, b: &Self) -> Self {
        let num = LustBigInt::sub(
            &LustBigInt::mul(&a.num, &b.den),
            &LustBigInt::mul(&b.num, &a.den),
        );
        let den = LustBigInt::mul(&a.den, &b.den);
        Self::new(num, den)
    }

    fn mul(a: &Self, b: &Self) -> Self {
        Self::new(
            LustBigInt::mul(&a.num, &b.num),
            LustBigInt::mul(&a.den, &b.den),
        )
    }

    fn div(a: &Self, b: &Self) -> Self {
        if b.num.is_zero() {
            panic!("rational division by zero");
        }
        Self::new(
            LustBigInt::mul(&a.num, &b.den),
            LustBigInt::mul(&a.den, &b.num),
        )
    }

    fn neg(a: &Self) -> Self {
        Self { num: LustBigInt::neg(&a.num), den: a.den.clone() }
    }

    fn abs(a: &Self) -> Self {
        Self { num: LustBigInt::abs(&a.num), den: a.den.clone() }
    }

    fn to_f64(a: &Self) -> f64 {
        let (q, r) = LustBigInt::div_rem_mag(&a.num.limbs, &a.den.limbs);
        let q_big = LustBigInt { neg: false, limbs: q };
        let r_big = LustBigInt { neg: false, limbs: r };
        let mag = LustBigInt::to_f64(&q_big) + LustBigInt::to_f64(&r_big) / LustBigInt::to_f64(&a.den);
        if a.num.neg { -mag } else { mag }
    }

    fn to_string(a: &Self) -> String {
        format!("{}", a)
    }
}

impl std::cmp::Ord for LustRational {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let lhs = LustBigInt::mul(&self.num, &other.den);
        let rhs = LustBigInt::mul(&other.num, &self.den);
        lhs.cmp(&rhs)
    }
}

impl std::cmp::PartialOrd for LustRational {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for LustRational {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.den == LustBigInt::one() {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}

impl std::fmt::Debug for LustRational {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}
"#;

pub(super) const LUST_COMPLEX_RUNTIME: &str = r#"#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct LustComplex {
    re: f64,
    im: f64,
}

#[allow(dead_code)]
impl LustComplex {
    fn add(a: Self, b: Self) -> Self {
        Self { re: a.re + b.re, im: a.im + b.im }
    }

    fn sub(a: Self, b: Self) -> Self {
        Self { re: a.re - b.re, im: a.im - b.im }
    }

    fn mul(a: Self, b: Self) -> Self {
        Self {
            re: a.re * b.re - a.im * b.im,
            im: a.re * b.im + a.im * b.re,
        }
    }

    fn div(a: Self, b: Self) -> Self {
        if b.re.abs() >= b.im.abs() {
            let r = b.im / b.re;
            let d = b.re + b.im * r;
            Self {
                re: (a.re + a.im * r) / d,
                im: (a.im - a.re * r) / d,
            }
        } else {
            let r = b.re / b.im;
            let d = b.im + b.re * r;
            Self {
                re: (a.re * r + a.im) / d,
                im: (a.im * r - a.re) / d,
            }
        }
    }

    fn neg(a: Self) -> Self {
        Self { re: -a.re, im: -a.im }
    }

    fn conj(a: Self) -> Self {
        Self { re: a.re, im: -a.im }
    }

    fn abs(a: Self) -> f64 {
        a.re.hypot(a.im)
    }

    fn norm(a: Self) -> f64 {
        a.re * a.re + a.im * a.im
    }

    fn to_string(a: Self) -> String {
        format!("{}", a)
    }
}

impl std::fmt::Display for LustComplex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.im < 0.0 {
            write!(f, "{}{}i", self.re, self.im)
        } else {
            write!(f, "{}+{}i", self.re, self.im)
        }
    }
}
"#;
