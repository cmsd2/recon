//! Durable state, read and written synchronously.
//!
//! A write does not return until it would survive a crash. So a protocol that writes and then
//! sends cannot be seen to have made a promise it has no record of — there is no other point at
//! which a driver could synchronise with a synchronous protocol.
//!
//! Reads are synchronous too, which is honest while the record is mirrored in memory. For a log
//! larger than memory a read is a real disk read; that is a bound of this interface.

use core::convert::Infallible;
use std::collections::BTreeMap;

/// A position in the appended sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Position(pub u64);

impl Position {
    pub const START: Position = Position(0);
}

/// One value that is replaced, and a sequence that grows.
///
/// The split is the point: metadata is small and rewritten, entries accumulate. Rewriting
/// something that accumulates costs `O(n²)` over a run, so it must be appended instead.
///
/// A protocol that keeps nothing durably declares both types uninhabited, and then `set` and
/// `append` take an argument that cannot be constructed. Reads stay callable and return nothing.
pub trait Store<Meta, Entry> {
    fn get(&self) -> Option<&Meta>;
    fn set(&mut self, meta: Meta);
    fn append(&mut self, entry: Entry) -> Position;
    fn read_from(&self, from: Position) -> Vec<&Entry>;
    /// One past the last entry.
    fn end(&self) -> Position;
    /// How many writes — replacements and appends together — have returned through this store.
    ///
    /// Monotone within an incarnation, and it survives a restart with what was written, so it is
    /// what a process can say to a peer about its own storage: "this is how much I have kept". A
    /// peer that has seen a higher figure has seen a write this process no longer has. A property of
    /// the store rather than of any protocol, which is why it is here and not reconstructed by each
    /// protocol that needs it — that would be a counter in every metadata record and a rewrite per
    /// append.
    ///
    /// **Compactions are not counted here.** Losing one loses nothing a peer depended on, because
    /// the state before it is one the process held (see [`Store::compact`]). Counting it would let a
    /// lost compaction read as a lost promise, and a peer's witness would stop a process whose
    /// recovered state is valid. [`Store::compactions`] counts them instead.
    fn writes(&self) -> u64;

    /// Replace the metadata and keep only the entries `keep` accepts, in **one** write.
    ///
    /// An entry `keep` rejects is **retired**, not deleted: no read after this returns it, and it
    /// stays on disk until the driver collects it, a configured time later. A protocol has no way to
    /// collect. The reason is firmware that acknowledges what it has not kept: a disk can persist a
    /// deletion and lose the write that made the deleted records redundant. Deleting as the
    /// compaction is written turns that into lost state; retiring leaves the earlier state on disk
    /// until a collection issued long after the compaction's acknowledgement.
    ///
    /// Positions are stable. A surviving entry keeps the position it was appended at, [`Store::end`]
    /// does not move, and the next append takes the position it would have taken anyway.
    ///
    /// **A compaction must hold only what is safe to lose.** The state before it must remain one
    /// the protocol can recover from correctly, even after peers have seen effects emitted after the
    /// compaction. A promise, an accept, or anything else a peer depends on is a write, not part of
    /// a compaction.
    fn compact(&mut self, meta: Meta, keep: &dyn Fn(&Entry) -> bool);

    /// How many compactions have returned through this store. Counted apart from
    /// [`Store::writes`], by the same rules, so that a cost identity can still account for them.
    fn compactions(&self) -> u64;
}

/// What a child that keeps nothing durably is handed.
///
/// This is the default, and it is what [`Cx::with_child`](crate::Cx::with_child) and
/// [`Cx::with_child_consuming`](crate::Cx::with_child_consuming) supply. A child that *does* keep
/// something durably is composed through a [`Slot`] instead — see
/// [`Cx::with_durable_child_consuming`](crate::Cx::with_durable_child_consuming).
#[derive(Debug, Default)]
pub struct NoStore;

impl Store<Infallible, Infallible> for NoStore {
    fn get(&self) -> Option<&Infallible> {
        None
    }

    fn set(&mut self, meta: Infallible) {
        match meta {}
    }

    fn append(&mut self, entry: Infallible) -> Position {
        match entry {}
    }

    fn read_from(&self, _from: Position) -> Vec<&Infallible> {
        Vec::new()
    }

    fn end(&self) -> Position {
        Position::START
    }

    fn writes(&self) -> u64 {
        0
    }

    fn compact(&mut self, meta: Infallible, _keep: &dyn Fn(&Infallible) -> bool) {
        match meta {}
    }

    fn compactions(&self) -> u64 {
        0
    }
}

/// Where a child's durable record lives inside its parent's.
///
/// A parent and a child sharing one store would collide on the metadata: each `set` would
/// overwrite the other's. A `Slot` says which part of the parent's record belongs to the child, so
/// the child's `set` becomes a read-modify-write of the parent's — **one record, one write**, which
/// is what keeps durable-before-visible meaning what it says. Two writes could be interrupted
/// between them; one cannot.
///
/// Both halves are `fn` pointers rather than closures, for the same reason the composition mappers
/// are: a slot must not capture. It names a fixed place in a type, and a slot that could close over
/// state would be a different place on different calls.
///
/// `write` takes the parent's record as an `Option` because the child may write first: nothing is
/// stored until something is, and the child's own `Init` is often the first event of the run. The
/// implementation is then "start from the parent's default, put the child's part in it".
///
/// ```
/// # use recon_core::Slot;
/// #[derive(Clone, Default, PartialEq, Debug)]
/// struct Parent { mine: u64, childs: Option<u32> }
///
/// const CHILD: Slot<Parent, u32> = Slot {
///     read: |p| p.childs.as_ref(),
///     write: |p, c| Parent { childs: Some(c), ..p.cloned().unwrap_or_default() },
/// };
///
/// assert_eq!((CHILD.read)(&Parent { mine: 1, childs: Some(7) }), Some(&7));
/// assert_eq!((CHILD.write)(None, 7), Parent { mine: 0, childs: Some(7) });
/// ```
///
/// # The sequence half is [`SeqSlot`]
///
/// A `Slot` scopes the **metadata** only, so [`Cx::with_durable_child_consuming`] hands the child a
/// store whose `Entry` is uninhabited: such a child cannot append, and the signature says so rather
/// than a comment. That is still the right default, and most durable children want nothing else.
///
/// A child that *appends* is composed through [`SeqSlot`] as well, with
/// [`Cx::with_durable_child`](crate::Cx::with_durable_child). This paragraph used to say the shape
/// such a thing would take and that nothing needed it — "building it now would be the framework
/// before its second consumer". The second consumer arrived: the fail-recovery total-order
/// broadcast keeps a durable record of its own *and* composes
/// `logged_uniform_reliable_broadcast`, which is the one protocol here that appends. What was
/// built is what that paragraph described, unchanged.
///
/// [`Cx::with_durable_child_consuming`]: crate::Cx::with_durable_child_consuming
pub struct Slot<Parent, Child> {
    /// The child's record, as it sits inside the parent's.
    pub read: fn(&Parent) -> Option<&Child>,
    /// The parent's record with the child's part replaced.
    pub write: fn(Option<&Parent>, Child) -> Parent,
}

impl<Parent, Child> Clone for Slot<Parent, Child> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Parent, Child> Copy for Slot<Parent, Child> {}

impl<Parent, Child> core::fmt::Debug for Slot<Parent, Child> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Slot")
    }
}

/// A [`Slot`] for an `Option` field of a `Clone + Default` parent record — the common case.
///
/// `slot!(Parent, field)` writes the two projections every such slot writes the same way: read the
/// field, and write the parent with the field replaced, starting from the parent's default if there
/// is no parent record yet.
///
/// ```
/// # use recon_core::{Slot, slot};
/// #[derive(Clone, Default, PartialEq, Debug)]
/// struct Parent { mine: u64, childs: Option<u32> }
///
/// const CHILD: Slot<Parent, u32> = slot!(Parent, childs);
/// assert_eq!((CHILD.write)(None, 7), Parent { mine: 0, childs: Some(7) });
/// assert_eq!((CHILD.read)(&Parent { mine: 1, childs: Some(3) }), Some(&3));
/// ```
#[macro_export]
macro_rules! slot {
    ($parent:ty, $field:ident) => {
        $crate::Slot::<$parent, _> {
            read: |p| p.$field.as_ref(),
            write: |p, c| {
                let mut whole: $parent = p.cloned().unwrap_or_default();
                whole.$field = Some(c);
                whole
            },
        }
    };
}

/// A child's view of one slot of its parent's store.
///
/// Reads project; writes read the parent's record, replace the child's part, and write the whole
/// thing back. The parent's `Entry` type is carried only so this satisfies [`Store`] — nothing here
/// ever touches the sequence.
pub(crate) struct SlotStore<'p, Parent, Child, En> {
    pub(crate) parent: &'p mut dyn Store<Parent, En>,
    pub(crate) slot: Slot<Parent, Child>,
}

impl<Parent, Child, En> Store<Child, Infallible> for SlotStore<'_, Parent, Child, En> {
    fn get(&self) -> Option<&Child> {
        self.parent.get().and_then(self.slot.read)
    }

    fn set(&mut self, child: Child) {
        // One write, not two: the parent's record comes back with the child's part replaced, and
        // goes down as a whole. A protocol above this cannot be interrupted between two writes,
        // because there is only one.
        let whole = (self.slot.write)(self.parent.get(), child);
        self.parent.set(whole);
    }

    fn append(&mut self, entry: Infallible) -> Position {
        match entry {}
    }

    fn read_from(&self, _from: Position) -> Vec<&Infallible> {
        Vec::new()
    }

    fn end(&self) -> Position {
        Position::START
    }

    /// The parent's: there is one store beneath both, and the child's writes are its parent's.
    fn writes(&self) -> u64 {
        self.parent.writes()
    }

    /// One compaction of the parent's record with this child's part replaced. The child has no
    /// entries, so every parent entry is kept.
    fn compact(&mut self, child: Child, _keep: &dyn Fn(&Infallible) -> bool) {
        let whole = (self.slot.write)(self.parent.get(), child);
        self.parent.compact(whole, &|_| true);
    }

    fn compactions(&self) -> u64 {
        self.parent.compactions()
    }
}

/// Where a child's appended entries live inside its parent's sequence.
///
/// [`Slot`]'s counterpart, and the same idea one type along: the parent's `Entry` is a sum, the
/// child's entries are one of its variants, and both append into **one** sequence rather than two.
/// One sequence is what keeps the ordering between a parent's entry and its child's real — two
/// would have no order between them at all, and a recovery replaying them would be inventing one.
///
/// `wrap` puts a child's entry into the parent's vocabulary; `project` takes it back out and says
/// `None` for an entry that is not the child's.
///
/// # The positions the child sees are the parent's
///
/// The store handed to such a child filters the parent's sequence to the child's variant, so what the child
/// reads back is its own entries in order — but the [`Position`]s are the parent's, and therefore
/// **sparse**: a child's third entry may sit at position seven. That is deliberate and is all a
/// cursor needs, since positions are only ever compared and advanced, never counted. A child that
/// treated a position as an index into its own entries would be wrong, and would have been wrong
/// about a plain store too.
///
/// `fn` pointers rather than closures, for the reason [`Slot`] gives: a slot names a fixed place in
/// a type, and one that could close over state would name a different place on different calls.
pub struct SeqSlot<Entry, ChildEntry> {
    /// A child's entry, in the parent's vocabulary.
    pub wrap: fn(ChildEntry) -> Entry,
    /// The child's entry inside a parent's, or `None` if this entry is not the child's.
    pub project: fn(&Entry) -> Option<&ChildEntry>,
}

impl<Entry, ChildEntry> Clone for SeqSlot<Entry, ChildEntry> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Entry, ChildEntry> Copy for SeqSlot<Entry, ChildEntry> {}

impl<Entry, ChildEntry> core::fmt::Debug for SeqSlot<Entry, ChildEntry> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SeqSlot")
    }
}

/// Where one of a *family* of children keeps its record, inside its parent's.
///
/// [`Slot`] names a fixed place, which is right when a parent has one child of a kind. A parent
/// holding a family — one instance per round, per epoch, per slot of a log — needs a place *per
/// member*, and the member is not known when the slot is written.
///
/// The key is **data, not a capture**. `read` and `write` stay `fn` pointers and take the key as an
/// argument, so a keyed slot still names one fixed function; what varies is what it is applied to.
/// That is what [`Slot`]'s own note means by "a slot must not capture": a slot closing over state
/// would be a *different* function on different calls, and this is the same function every time.
///
/// The parent is responsible for the keyspace being a keyspace. Two children handed the same key
/// share a record, exactly as two `Slot`s naming one field would.
pub struct KeyedSlot<Parent, Child, K> {
    /// The child's record for `key`, as it sits inside the parent's.
    pub read: for<'a> fn(&'a Parent, &K) -> Option<&'a Child>,
    /// The parent's record with the child's part for `key` replaced.
    pub write: fn(Option<&Parent>, &K, Child) -> Parent,
}

impl<Parent, Child, K> Clone for KeyedSlot<Parent, Child, K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Parent, Child, K> Copy for KeyedSlot<Parent, Child, K> {}

impl<Parent, Child, K> core::fmt::Debug for KeyedSlot<Parent, Child, K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("KeyedSlot")
    }
}

/// Where one member of a *family* of appending children keeps its entries, inside its parent's
/// sequence.
///
/// [`SeqSlot`] for a family, as [`KeyedSlot`] is [`Slot`] for one: the key is passed as data rather
/// than captured, so the slot is still one fixed function. Every member appends into the parent's
/// **one** sequence, for the reason a single child does — two sequences have no order between
/// them, and a recovery replaying both would be inventing one — and `project` reads back only the
/// entries of the member whose key it is given.
pub struct KeyedSeqSlot<Entry, ChildEntry, K> {
    /// A member's entry, in the parent's vocabulary.
    pub wrap: fn(&K, ChildEntry) -> Entry,
    /// The member's entry inside a parent's, or `None` if this entry is not that member's.
    pub project: for<'a> fn(&'a Entry, &K) -> Option<&'a ChildEntry>,
}

impl<Entry, ChildEntry, K> Clone for KeyedSeqSlot<Entry, ChildEntry, K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Entry, ChildEntry, K> Copy for KeyedSeqSlot<Entry, ChildEntry, K> {}

impl<Entry, ChildEntry, K> core::fmt::Debug for KeyedSeqSlot<Entry, ChildEntry, K> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("KeyedSeqSlot")
    }
}

/// What one member of a family of children that keep metadata **and** append is handed: its keyed
/// part of the parent's record, and its keyed part of the parent's sequence.
pub(crate) struct KeyedFullSlotStore<'p, Parent, Child, En, CEn, K> {
    pub(crate) parent: &'p mut dyn Store<Parent, En>,
    pub(crate) slot: KeyedSlot<Parent, Child, K>,
    pub(crate) entries: KeyedSeqSlot<En, CEn, K>,
    pub(crate) key: K,
}

impl<Parent, Child, En, CEn, K> Store<Child, CEn>
    for KeyedFullSlotStore<'_, Parent, Child, En, CEn, K>
{
    fn get(&self) -> Option<&Child> {
        self.parent.get().and_then(|p| (self.slot.read)(p, &self.key))
    }

    fn set(&mut self, child: Child) {
        let whole = (self.slot.write)(self.parent.get(), &self.key, child);
        self.parent.set(whole);
    }

    fn append(&mut self, entry: CEn) -> Position {
        self.parent.append((self.entries.wrap)(&self.key, entry))
    }

    fn read_from(&self, from: Position) -> Vec<&CEn> {
        let (project, key) = (self.entries.project, &self.key);
        self.parent.read_from(from).into_iter().filter_map(|e| project(e, key)).collect()
    }

    fn end(&self) -> Position {
        self.parent.end()
    }

    fn writes(&self) -> u64 {
        self.parent.writes()
    }

    /// One compaction of the parent's store: its record with this member's part replaced, and every
    /// entry that is not this member's — the parent's own and every other member's — kept.
    fn compact(&mut self, child: Child, keep: &dyn Fn(&CEn) -> bool) {
        let whole = (self.slot.write)(self.parent.get(), &self.key, child);
        let (project, key) = (self.entries.project, &self.key);
        self.parent.compact(whole, &|e| project(e, key).is_none_or(keep));
    }

    fn compactions(&self) -> u64 {
        self.parent.compactions()
    }
}

/// What one member of a family of durable children is handed.
pub(crate) struct KeyedSlotStore<'p, Parent, Child, K, En> {
    pub(crate) parent: &'p mut dyn Store<Parent, En>,
    pub(crate) slot: KeyedSlot<Parent, Child, K>,
    pub(crate) key: K,
}

impl<Parent, Child, K, En> Store<Child, Infallible> for KeyedSlotStore<'_, Parent, Child, K, En> {
    fn get(&self) -> Option<&Child> {
        self.parent.get().and_then(|p| (self.slot.read)(p, &self.key))
    }

    fn set(&mut self, child: Child) {
        // One write, as with a plain slot: the parent's whole record comes back with this member's
        // part replaced.
        let whole = (self.slot.write)(self.parent.get(), &self.key, child);
        self.parent.set(whole);
    }

    fn append(&mut self, entry: Infallible) -> Position {
        match entry {}
    }

    fn read_from(&self, _from: Position) -> Vec<&Infallible> {
        Vec::new()
    }

    fn end(&self) -> Position {
        Position::START
    }

    fn writes(&self) -> u64 {
        self.parent.writes()
    }

    /// As for a plain slot: one compaction of the parent's record, every parent entry kept.
    fn compact(&mut self, child: Child, _keep: &dyn Fn(&Infallible) -> bool) {
        let whole = (self.slot.write)(self.parent.get(), &self.key, child);
        self.parent.compact(whole, &|_| true);
    }

    fn compactions(&self) -> u64 {
        self.parent.compactions()
    }
}

/// What a child that keeps metadata **and** appends is handed: both halves of its parent's record,
/// scoped.
pub(crate) struct FullSlotStore<'p, Parent, Child, En, CEn> {
    pub(crate) parent: &'p mut dyn Store<Parent, En>,
    pub(crate) slot: Slot<Parent, Child>,
    pub(crate) entries: SeqSlot<En, CEn>,
}

impl<Parent, Child, En, CEn> Store<Child, CEn> for FullSlotStore<'_, Parent, Child, En, CEn> {
    fn get(&self) -> Option<&Child> {
        self.parent.get().and_then(self.slot.read)
    }

    fn set(&mut self, child: Child) {
        let whole = (self.slot.write)(self.parent.get(), child);
        self.parent.set(whole);
    }

    fn append(&mut self, entry: CEn) -> Position {
        self.parent.append((self.entries.wrap)(entry))
    }

    fn read_from(&self, from: Position) -> Vec<&CEn> {
        self.parent.read_from(from).into_iter().filter_map(self.entries.project).collect()
    }

    fn end(&self) -> Position {
        self.parent.end()
    }

    fn writes(&self) -> u64 {
        self.parent.writes()
    }

    /// One compaction of the parent's store: its record with the child's part replaced, and every
    /// entry that is not the child's kept. The child cannot name a parent entry, so it cannot retire
    /// one; the signature enforces that rather than a comment.
    fn compact(&mut self, child: Child, keep: &dyn Fn(&CEn) -> bool) {
        let whole = (self.slot.write)(self.parent.get(), child);
        let project = self.entries.project;
        self.parent.compact(whole, &|e| project(e).is_none_or(keep));
    }

    fn compactions(&self) -> u64 {
        self.parent.compactions()
    }
}

/// A store held in memory: the simulator's, and a test's.
///
/// Every write is journaled as what it displaced, so that the last `n` records can be taken back in
/// order — [`MemStore::truncate`], which is how the simulator models a disk that acknowledged what
/// it had not kept. The journal is what a file's dead records are: the metadata values a later
/// write replaced. It grows with the writes a run makes and is the simulator's history rather than
/// a model of the disk's size; [`MemStore::held`] is the disk's size.
///
/// # Compaction, and the collection a protocol cannot do
///
/// [`Store::compact`] marks entries retired. They stay here, invisible to reads, until the driver
/// calls [`MemStore::collect`] with that compaction's number, which removes them. Until then a
/// truncation that takes the compaction back restores them, and the process recovers into the
/// state it held before compacting. After it, the truncation restores the metadata and cannot
/// restore the entries, which is a state the process never held, and [`Truncated`] says the
/// truncation reached past a collection. That second outcome is the firmware fault deferral exists
/// to prevent: a deletion persisted, the record that made it redundant lost.
#[derive(Debug, Clone)]
pub struct MemStore<Meta, Entry> {
    meta: Option<Meta>,
    /// Every entry still on disk, by the position it was appended at, live or retired. An ordered
    /// map so positions stay stable across a compaction and iteration order is the sequence's.
    entries: BTreeMap<u64, Held<Entry>>,
    /// One past the last position ever appended. Does not move on compaction or collection.
    end: u64,
    /// One record per write or compaction that returned, newest last: what undoing it restores.
    undo: Vec<Undo<Meta>>,
    /// Records in `undo` that are writes, and that are compactions: kept rather than counted,
    /// because a protocol reads the write count on every message it sends.
    writes: u64,
    compactions: u64,
    /// Compactions whose retired entries are still on disk, by compaction number.
    uncollected: BTreeMap<u64, Vec<u64>>,
    /// The number the next compaction takes.
    next_compaction: u64,
}

#[derive(Debug, Clone)]
struct Held<Entry> {
    entry: Entry,
    retired: bool,
}

/// What taking one record back restores.
#[derive(Debug, Clone)]
enum Undo<Meta> {
    /// A replacement: the value it replaced, `None` if there was none.
    Set(Option<Meta>),
    /// An append: the last entry goes.
    Append,
    /// A compaction: the metadata it replaced, and the positions it retired.
    Compact { meta: Option<Meta>, retired: Vec<u64>, number: u64 },
}

/// What [`MemStore::truncate`] took back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Truncated {
    /// Writes — replacements and appends — taken back.
    pub writes: u64,
    /// Compactions taken back.
    pub compactions: u64,
    /// Whether a compaction taken back had already had its retired entries collected, so that
    /// what it retired could not be restored.
    pub past_collection: bool,
}

impl<Meta, Entry> Default for MemStore<Meta, Entry> {
    fn default() -> Self {
        MemStore {
            meta: None,
            entries: BTreeMap::new(),
            end: 0,
            undo: Vec::new(),
            writes: 0,
            compactions: 0,
            uncollected: BTreeMap::new(),
            next_compaction: 0,
        }
    }
}

impl<Meta, Entry> MemStore<Meta, Entry> {
    /// Nothing on disk — what distinguishes a first start from a restart.
    pub fn is_empty(&self) -> bool {
        self.meta.is_none() && self.entries.is_empty()
    }

    /// Entries a read can see.
    pub fn len(&self) -> usize {
        self.entries.values().filter(|h| !h.retired).count()
    }

    /// Entries physically on disk, live and retired together: the disk's size, which is what a
    /// bound on disk is asserted against.
    pub fn held(&self) -> usize {
        self.entries.len()
    }

    /// The compactions whose retired entries are still on disk, by number. What a driver schedules
    /// collections from.
    pub fn uncollected(&self) -> impl Iterator<Item = u64> + '_ {
        self.uncollected.keys().copied()
    }

    /// Remove the entries compaction `number` retired. The driver's operation, never a protocol's.
    /// Returns how many were removed: none if the compaction was taken back or already collected.
    pub fn collect(&mut self, number: u64) -> u64 {
        let Some(retired) = self.uncollected.remove(&number) else { return 0 };
        let mut removed = 0;
        for p in retired {
            if self.entries.get(&p).is_some_and(|h| h.retired) {
                self.entries.remove(&p);
                removed += 1;
            }
        }
        removed
    }

    /// Take back the last `n` records, newest first, as a disk that acknowledged them and then lost
    /// them would. Writes and compactions are both records.
    ///
    /// What remains is a valid earlier state — whole values, a prefix of the sequence, and a count
    /// that says nothing was lost — unless a compaction taken back had been collected, in which
    /// case its metadata reverts without the entries it retired and [`Truncated::past_collection`]
    /// says so.
    pub fn truncate(&mut self, n: u64) -> Truncated {
        let mut taken = Truncated::default();
        while taken.writes + taken.compactions < n {
            match self.undo.pop() {
                Some(Undo::Set(previous)) => {
                    self.meta = previous;
                    self.writes -= 1;
                    taken.writes += 1;
                }
                Some(Undo::Append) => {
                    self.end -= 1;
                    self.entries.remove(&self.end);
                    self.writes -= 1;
                    taken.writes += 1;
                }
                Some(Undo::Compact { meta, retired, number }) => {
                    self.meta = meta;
                    self.uncollected.remove(&number);
                    for p in retired {
                        match self.entries.get_mut(&p) {
                            Some(h) => h.retired = false,
                            None => taken.past_collection = true,
                        }
                    }
                    self.compactions -= 1;
                    taken.compactions += 1;
                }
                None => break,
            }
        }
        taken
    }
}

impl<Meta, Entry> Store<Meta, Entry> for MemStore<Meta, Entry> {
    fn get(&self) -> Option<&Meta> {
        self.meta.as_ref()
    }

    fn set(&mut self, meta: Meta) {
        let previous = self.meta.replace(meta);
        self.undo.push(Undo::Set(previous));
        self.writes += 1;
    }

    fn append(&mut self, entry: Entry) -> Position {
        let at = self.end;
        self.entries.insert(at, Held { entry, retired: false });
        self.end += 1;
        self.undo.push(Undo::Append);
        self.writes += 1;
        Position(at)
    }

    fn read_from(&self, from: Position) -> Vec<&Entry> {
        self.entries.range(from.0..).filter(|(_, h)| !h.retired).map(|(_, h)| &h.entry).collect()
    }

    fn end(&self) -> Position {
        Position(self.end)
    }

    fn writes(&self) -> u64 {
        self.writes
    }

    fn compact(&mut self, meta: Meta, keep: &dyn Fn(&Entry) -> bool) {
        let previous = self.meta.replace(meta);
        let mut retired = Vec::new();
        for (p, h) in self.entries.iter_mut() {
            if !h.retired && !keep(&h.entry) {
                h.retired = true;
                retired.push(*p);
            }
        }
        let number = self.next_compaction;
        self.next_compaction += 1;
        if !retired.is_empty() {
            self.uncollected.insert(number, retired.clone());
        }
        self.undo.push(Undo::Compact { meta: previous, retired, number });
        self.compactions += 1;
    }

    fn compactions(&self) -> u64 {
        self.compactions
    }
}
