//! Minimal `#![no_std]` compatibility layer for `maxos-browser-lumen`.
#![allow(dead_code)]

use alloc::vec::Vec;
use core::borrow::Borrow;
use core::cell::UnsafeCell;
use core::hash::{Hash, Hasher};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub mod collections {
    use super::*;
    pub use alloc::collections::{BTreeMap, BTreeSet, VecDeque};

    #[derive(Clone, Copy)]
    struct FnvHasher(u64);
    impl Hasher for FnvHasher {
        fn finish(&self) -> u64 {
            self.0
        }
        fn write(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.0 ^= b as u64;
                self.0 = self.0.wrapping_mul(0x100000001b3);
            }
        }
    }

    fn hash_key<Q: Hash + ?Sized>(k: &Q) -> u64 {
        let mut h = FnvHasher(0xcbf29ce484222325);
        k.hash(&mut h);
        h.finish()
    }

    #[derive(Clone, Debug)]
    pub struct HashMap<K, V> {
        buckets: Vec<Vec<(u64, K, V)>>,
        len: usize,
    }

    impl<K, V> Default for HashMap<K, V> {
        fn default() -> Self {
            Self {
                buckets: Vec::new(),
                len: 0,
            }
        }
    }

    impl<K, V> HashMap<K, V> {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn with_capacity(cap: usize) -> Self {
            let mut b = Vec::new();
            if cap > 0 {
                let n = cap.next_power_of_two().max(8);
                b.resize_with(n, Vec::new);
            }
            Self { buckets: b, len: 0 }
        }

        pub fn len(&self) -> usize {
            self.len
        }

        pub fn is_empty(&self) -> bool {
            self.len == 0
        }

        pub fn clear(&mut self) {
            for b in &mut self.buckets {
                b.clear();
            }
            self.len = 0;
        }

        pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
            self.buckets.iter().flat_map(|b| b.iter().map(|(_, k, v)| (k, v)))
        }

        pub fn iter_mut(&mut self) -> impl Iterator<Item = (&K, &mut V)> {
            self.buckets.iter_mut().flat_map(|b| b.iter_mut().map(|(_, k, v)| (&*k, v)))
        }

        pub fn keys(&self) -> impl Iterator<Item = &K> {
            self.iter().map(|(k, _)| k)
        }

        pub fn values(&self) -> impl Iterator<Item = &V> {
            self.iter().map(|(_, v)| v)
        }
    }

    impl<K: Eq + Hash, V> HashMap<K, V> {
        fn rehash(&mut self, new_cap: usize) {
            let mut nb: Vec<Vec<(u64, K, V)>> = Vec::with_capacity(new_cap);
            nb.resize_with(new_cap, Vec::new);
            for b in self.buckets.drain(..) {
                for (h, k, v) in b {
                    let idx = (h as usize) & (new_cap - 1);
                    nb[idx].push((h, k, v));
                }
            }
            self.buckets = nb;
        }

        pub fn insert(&mut self, k: K, v: V) -> Option<V> {
            if self.buckets.is_empty() {
                self.rehash(8);
            } else if self.len * 4 >= self.buckets.len() * 3 {
                self.rehash(self.buckets.len() * 2);
            }
            let h = hash_key(&k);
            let idx = (h as usize) & (self.buckets.len() - 1);
            for (eh, ek, ev) in &mut self.buckets[idx] {
                if *eh == h && *ek == k {
                    return Some(core::mem::replace(ev, v));
                }
            }
            self.buckets[idx].push((h, k, v));
            self.len += 1;
            None
        }

        pub fn get<Q: Hash + Eq + ?Sized>(&self, k: &Q) -> Option<&V>
        where
            K: Borrow<Q>,
        {
            if self.buckets.is_empty() {
                return None;
            }
            let h = hash_key(k);
            let idx = (h as usize) & (self.buckets.len() - 1);
            for (eh, ek, ev) in &self.buckets[idx] {
                if *eh == h && ek.borrow() == k {
                    return Some(ev);
                }
            }
            None
        }

        pub fn get_mut<Q: Hash + Eq + ?Sized>(&mut self, k: &Q) -> Option<&mut V>
        where
            K: Borrow<Q>,
        {
            if self.buckets.is_empty() {
                return None;
            }
            let h = hash_key(k);
            let idx = (h as usize) & (self.buckets.len() - 1);
            for (eh, ek, ev) in &mut self.buckets[idx] {
                if *eh == h && <K as Borrow<Q>>::borrow(ek) == k {
                    return Some(ev);
                }
            }
            None
        }

        pub fn contains_key<Q: Hash + Eq + ?Sized>(&self, k: &Q) -> bool
        where
            K: Borrow<Q>,
        {
            self.get(k).is_some()
        }

        pub fn remove<Q: Hash + Eq + ?Sized>(&mut self, k: &Q) -> Option<V>
        where
            K: Borrow<Q>,
        {
            if self.buckets.is_empty() {
                return None;
            }
            let h = hash_key(k);
            let idx = (h as usize) & (self.buckets.len() - 1);
            let b = &mut self.buckets[idx];
            if let Some(pos) = b.iter().position(|(eh, ek, _)| *eh == h && ek.borrow() == k) {
                self.len -= 1;
                return Some(b.swap_remove(pos).2);
            }
            None
        }

        pub fn with_capacity_and_hasher<S>(cap: usize, _hasher: S) -> Self {
            Self::with_capacity(cap)
        }

        pub fn entry(&mut self, k: K) -> Entry<'_, K, V> {
            if self.buckets.is_empty() {
                self.rehash(8);
            } else if self.len * 4 >= self.buckets.len() * 3 {
                self.rehash(self.buckets.len() * 2);
            }
            let h = hash_key(&k);
            let idx = (h as usize) & (self.buckets.len() - 1);
            if let Some(pos) = self.buckets[idx].iter().position(|(eh, ek, _)| *eh == h && *ek == k) {
                Entry::Occupied(OccupiedEntry { map: self, idx, pos })
            } else {
                Entry::Vacant(VacantEntry { map: self, idx, h, key: k })
            }
        }
    }

    pub enum Entry<'a, K, V> {
        Occupied(OccupiedEntry<'a, K, V>),
        Vacant(VacantEntry<'a, K, V>),
    }

    pub struct OccupiedEntry<'a, K, V> {
        map: &'a mut HashMap<K, V>,
        idx: usize,
        pos: usize,
    }

    pub struct VacantEntry<'a, K, V> {
        map: &'a mut HashMap<K, V>,
        idx: usize,
        h: u64,
        key: K,
    }

    impl<'a, K, V> Entry<'a, K, V> {
        pub fn or_insert(self, default: V) -> &'a mut V {
            self.or_insert_with(|| default)
        }

        pub fn or_insert_with<F: FnOnce() -> V>(self, default: F) -> &'a mut V {
            match self {
                Entry::Occupied(e) => &mut e.map.buckets[e.idx][e.pos].2,
                Entry::Vacant(e) => {
                    let v = default();
                    e.map.buckets[e.idx].push((e.h, e.key, v));
                    e.map.len += 1;
                    &mut e.map.buckets[e.idx].last_mut().unwrap().2
                }
            }
        }

        pub fn and_modify<F: FnOnce(&mut V)>(mut self, f: F) -> Self {
            if let Entry::Occupied(ref mut e) = self {
                f(&mut e.map.buckets[e.idx][e.pos].2);
            }
            self
        }
    }

    #[derive(Clone, Debug)]
    pub mod hash_map {
        pub use super::{Entry, HashMap};
    }

    pub struct HashSet<K> {
        inner: HashMap<K, ()>,
    }

    impl<K> Default for HashSet<K> {
        fn default() -> Self {
            Self { inner: HashMap::new() }
        }
    }

    impl<K: Eq + Hash> HashSet<K> {
        pub fn new() -> Self {
            Self::default()
        }
        pub fn with_capacity(cap: usize) -> Self {
            Self { inner: HashMap::with_capacity(cap) }
        }
        pub fn with_capacity_and_hasher<S>(cap: usize, _hasher: S) -> Self {
            Self::with_capacity(cap)
        }
        pub fn clear(&mut self) {
            self.inner.clear();
        }
        pub fn insert(&mut self, k: K) -> bool {
            self.inner.insert(k, ()).is_none()
        }
        pub fn contains<Q: Hash + Eq + ?Sized>(&self, k: &Q) -> bool
        where
            K: Borrow<Q>,
        {
            self.inner.contains_key(k)
        }
        pub fn remove<Q: Hash + Eq + ?Sized>(&mut self, k: &Q) -> bool
        where
            K: Borrow<Q>,
        {
            self.inner.remove(k).is_some()
        }
        pub fn len(&self) -> usize {
            self.inner.len()
        }
        pub fn is_empty(&self) -> bool {
            self.inner.is_empty()
        }
        pub fn iter(&self) -> impl Iterator<Item = &K> {
            self.inner.keys()
        }
    }

    impl<K, V> IntoIterator for HashMap<K, V> {
        type Item = (K, V);
        type IntoIter = alloc::vec::IntoIter<(K, V)>;
        fn into_iter(self) -> Self::IntoIter {
            let mut v = Vec::with_capacity(self.len);
            for b in self.buckets {
                for (_, k, val) in b {
                    v.push((k, val));
                }
            }
            v.into_iter()
        }
    }

    impl<K> IntoIterator for HashSet<K> {
        type Item = K;
        type IntoIter = alloc::vec::IntoIter<K>;
        fn into_iter(self) -> Self::IntoIter {
            let mut v = Vec::with_capacity(self.inner.len);
            for b in self.inner.buckets {
                for (_, k, ()) in b {
                    v.push(k);
                }
            }
            v.into_iter()
        }
    }

    impl<K: Eq + Hash> Extend<K> for HashSet<K> {
        fn extend<T: IntoIterator<Item = K>>(&mut self, iter: T) {
            for k in iter {
                self.insert(k);
            }
        }
    }

    impl<K: Eq + Hash, V> Extend<(K, V)> for HashMap<K, V> {
        fn extend<T: IntoIterator<Item = (K, V)>>(&mut self, iter: T) {
            for (k, v) in iter {
                self.insert(k, v);
            }
        }
    }
}

pub mod sync {
    use super::*;
    pub use alloc::sync::{Arc, Weak};
    pub use core::sync::atomic;

    pub struct SyncBox<T>(pub T);
    unsafe impl<T> Send for SyncBox<T> {}
    unsafe impl<T> Sync for SyncBox<T> {}

    pub struct Mutex<T> {
        locked: AtomicBool,
        val: UnsafeCell<T>,
    }
    unsafe impl<T: Send> Send for Mutex<T> {}
    unsafe impl<T: Send> Sync for Mutex<T> {}

    impl<T> Mutex<T> {
        pub const fn new(val: T) -> Self {
            Self {
                locked: AtomicBool::new(false),
                val: UnsafeCell::new(val),
            }
        }
        pub fn lock(&self) -> MutexGuard<'_, T> {
            while self.locked.swap(true, Ordering::Acquire) {
                core::hint::spin_loop();
            }
            MutexGuard(self)
        }
    }

    pub struct MutexGuard<'a, T>(&'a Mutex<T>);
    impl<T> core::ops::Deref for MutexGuard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            unsafe { &*self.0.val.get() }
        }
    }
    impl<T> core::ops::DerefMut for MutexGuard<'_, T> {
        fn deref_mut(&mut self) -> &mut T {
            unsafe { &mut *self.0.val.get() }
        }
    }
    impl<T> Drop for MutexGuard<'_, T> {
        fn drop(&mut self) {
            self.0.locked.store(false, Ordering::Release);
        }
    }

    pub struct OnceLock<T> {
        state: AtomicU8,
        val: UnsafeCell<Option<T>>,
    }
    unsafe impl<T: Send + Sync> Sync for OnceLock<T> {}
    unsafe impl<T: Send> Send for OnceLock<T> {}

    impl<T> OnceLock<T> {
        pub const fn new() -> Self {
            Self {
                state: AtomicU8::new(0),
                val: UnsafeCell::new(None),
            }
        }
        pub fn get(&self) -> Option<&T> {
            if self.state.load(Ordering::Acquire) == 2 {
                unsafe { (*self.val.get()).as_ref() }
            } else {
                None
            }
        }
        pub fn set(&self, v: T) -> Result<(), T> {
            if self
                .state
                .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                unsafe {
                    *self.val.get() = Some(v);
                }
                self.state.store(2, Ordering::Release);
                Ok(())
            } else {
                Err(v)
            }
        }
        pub fn get_or_init(&self, f: impl FnOnce() -> T) -> &T {
            if let Some(v) = self.get() {
                return v;
            }
            let _ = self.set(f());
            while self.state.load(Ordering::Acquire) != 2 {
                core::hint::spin_loop();
            }
            self.get().unwrap()
        }
    }

    pub mod mpsc {
        use super::super::collections::VecDeque;
        use super::{Arc, Mutex};

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum TryRecvError {
            Empty,
            Disconnected,
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum RecvTimeoutError {
            Timeout,
            Disconnected,
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct SendError<T>(pub T);

        pub struct Sender<T> {
            q: Arc<Mutex<VecDeque<T>>>,
        }
        impl<T> Clone for Sender<T> {
            fn clone(&self) -> Self {
                Self { q: self.q.clone() }
            }
        }
        impl<T> Sender<T> {
            pub fn send(&self, val: T) -> Result<(), SendError<T>> {
                self.q.lock().push_back(val);
                Ok(())
            }
        }

        pub struct Receiver<T> {
            q: Arc<Mutex<VecDeque<T>>>,
        }
        impl<T> Receiver<T> {
            pub fn try_recv(&self) -> Result<T, TryRecvError> {
                self.q.lock().pop_front().ok_or(TryRecvError::Empty)
            }
            pub fn recv(&self) -> Result<T, ()> {
                self.q.lock().pop_front().ok_or(())
            }
            pub fn recv_timeout(&self, _dur: super::super::time::Duration) -> Result<T, RecvTimeoutError> {
                self.q.lock().pop_front().ok_or(RecvTimeoutError::Timeout)
            }
        }

        pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
            let q = Arc::new(Mutex::new(VecDeque::new()));
            (Sender { q: q.clone() }, Receiver { q })
        }
    }

    pub struct Condvar;
    impl Condvar {
        pub const fn new() -> Self {
            Self
        }
        pub fn notify_one(&self) {}
        pub fn notify_all(&self) {}
        pub fn wait<'a, T>(&self, guard: MutexGuard<'a, T>) -> Result<MutexGuard<'a, T>, ()> {
            Ok(guard)
        }
        pub fn wait_timeout<'a, T>(
            &self,
            guard: MutexGuard<'a, T>,
            _dur: super::time::Duration,
        ) -> Result<(MutexGuard<'a, T>, WaitTimeoutResult), ()> {
            Ok((guard, WaitTimeoutResult(true)))
        }
    }
    pub struct WaitTimeoutResult(bool);
    impl WaitTimeoutResult {
        pub fn timed_out(&self) -> bool {
            self.0
        }
    }
}

#[macro_export]
macro_rules! lumen_eprintln {
    ($($t:tt)*) => {};
}

pub mod time {
    pub use core::time::Duration;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub struct Instant(pub u64);

    impl Instant {
        pub fn now() -> Self {
            Self(crate::host_now_ms().unwrap_or(0.0) as u64)
        }
        pub fn elapsed(&self) -> Duration {
            let now = Self::now().0;
            Duration::from_millis(now.saturating_sub(self.0))
        }
        pub fn checked_add(&self, dur: Duration) -> Option<Self> {
            self.0.checked_add(dur.as_millis() as u64).map(Self)
        }
        pub fn saturating_duration_since(&self, earlier: Instant) -> Duration {
            Duration::from_millis(self.0.saturating_sub(earlier.0))
        }
    }

    impl core::ops::Add<Duration> for Instant {
        type Output = Instant;
        fn add(self, rhs: Duration) -> Instant {
            Instant(self.0.saturating_add(rhs.as_millis() as u64))
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct SystemTime(pub u64);
    pub const UNIX_EPOCH: SystemTime = SystemTime(0);

    impl SystemTime {
        pub fn now() -> Self {
            Self(crate::host_now_ms().unwrap_or(0.0) as u64)
        }
        pub fn duration_since(&self, earlier: SystemTime) -> Result<Duration, ()> {
            if self.0 >= earlier.0 {
                Ok(Duration::from_millis(self.0 - earlier.0))
            } else {
                Err(())
            }
        }
    }
}

pub mod io {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ErrorKind {
        Unsupported,
        NotFound,
        Other,
    }
    #[derive(Debug, Clone)]
    pub struct Error {
        kind: ErrorKind,
        msg: alloc::string::String,
    }
    impl Error {
        pub fn new(kind: ErrorKind, msg: impl alloc::string::ToString) -> Self {
            Self { kind, msg: msg.to_string() }
        }
        pub fn other(msg: impl alloc::string::ToString) -> Self {
            Self::new(ErrorKind::Other, msg)
        }
        pub fn kind(&self) -> ErrorKind {
            self.kind
        }
    }
    impl core::fmt::Display for Error {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str(&self.msg)
        }
    }
    pub type Result<T> = core::result::Result<T, Error>;
}

pub mod path {
    use alloc::string::String;
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PathBuf(String);
    #[repr(transparent)]
    #[derive(Debug, PartialEq, Eq)]
    pub struct Path(str);
    impl Path {
        pub fn new<S: AsRef<str> + ?Sized>(s: &S) -> &Path {
            unsafe { &*(s.as_ref() as *const str as *const Path) }
        }
        pub fn to_owned(&self) -> PathBuf {
            PathBuf(String::from(&self.0))
        }
    }
    impl core::ops::Deref for PathBuf {
        type Target = Path;
        fn deref(&self) -> &Path {
            Path::new(&self.0)
        }
    }
    impl AsRef<Path> for PathBuf {
        fn as_ref(&self) -> &Path {
            self
        }
    }
    impl AsRef<Path> for str {
        fn as_ref(&self) -> &Path {
            Path::new(self)
        }
    }
}

pub mod env {
    pub fn var(_k: &str) -> Result<alloc::string::String, ()> {
        Err(())
    }
    pub fn var_os(_k: &str) -> Option<alloc::string::String> {
        None
    }
}
