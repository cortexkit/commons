//! Tables and indexes as they lie in the file: trees of pages.
//!
//! [`Survey`] walks every tree once and notes for each page who claims it. Only
//! then can a [`Cursor`] read a tree: a page that two trees claim, or a tree and
//! the list of free pages, belongs to one of them at most, and nothing in the
//! file says to which. A page counts only where its kind, its numbers and its
//! place in the order all fit.

use std::{cmp::Ordering, collections::HashSet, ops::Range, rc::Rc};

use rusqlite::types::ValueRef;

use super::{
    pages::{u16_at, u32_at, Pages},
    record::{compare_keys, varint, KeyPart, Record, Types},
};

/// SQLite's own limit for the depth of a tree.
const DEEPEST: usize = 20;
/// SQLite's limit for a row, which it doesn't let a program raise.
const LARGEST_ROW: u64 = 0x7fff_fffe;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeKind {
    TableLeaf,
    TableInner,
    IndexLeaf,
    IndexInner,
}

impl NodeKind {
    fn is_leaf(self) -> bool {
        matches!(self, Self::TableLeaf | Self::IndexLeaf)
    }
}

/// One entry of a page.
#[derive(Debug, Clone)]
pub(super) struct Cell {
    at: usize,
    size: usize,
    child: u32,
    pub(super) row: i64,
    length: u64,
    local: Range<usize>,
    overflow: u32,
}

#[derive(Debug)]
pub(super) struct Node {
    pub(super) kind: NodeKind,
    pub(super) cells: Vec<Cell>,
    right: u32,
    /// Some entries of this page are lost, and nothing says how many or where.
    broken: bool,
}

impl Node {
    fn children(&self) -> usize {
        if self.kind.is_leaf() {
            0
        } else {
            self.cells.len() + 1
        }
    }

    fn child(&self, nth: usize) -> u32 {
        self.cells.get(nth).map_or(self.right, |cell| cell.child)
    }
}

/// Read one entry. `None` when it doesn't fit into the page.
fn read_cell(page: &[u8], usable: usize, kind: NodeKind, at: usize) -> Option<Cell> {
    let mut pos = at;
    let mut child = 0;
    if !kind.is_leaf() {
        child = u32_at(page, pos);
        pos += 4;
    }
    let next = |pos: &mut usize| {
        let (value, size) = varint(page.get(*pos..usable)?)?;
        *pos += size;
        Some(value)
    };
    let mut cell = Cell {
        at,
        size: 0,
        child,
        row: 0,
        length: 0,
        local: 0..0,
        overflow: 0,
    };
    if kind == NodeKind::TableInner {
        cell.row = next(&mut pos)? as i64;
        cell.size = (pos - at).max(4);
        return Some(cell);
    }
    cell.length = next(&mut pos)?;
    if cell.length > LARGEST_ROW {
        return None;
    }
    if kind == NodeKind::TableLeaf {
        cell.row = next(&mut pos)? as i64;
    }
    // How much of a long value stays on the page is part of the file format.
    let length = cell.length as usize;
    let most = if kind == NodeKind::TableLeaf {
        usable - 35
    } else {
        (usable - 12) * 64 / 255 - 23
    };
    let here = if length <= most {
        length
    } else {
        let least = (usable - 12) * 32 / 255 - 23;
        let wanted = least + (length - least) % (usable - 4);
        if wanted <= most {
            wanted
        } else {
            least
        }
    };
    cell.local = pos..pos + here;
    pos += here;
    if here < length {
        cell.overflow = u32_at(page, pos);
        pos += 4;
    }
    cell.size = (pos - at).max(4);
    (at + cell.size <= usable).then_some(cell)
}

/// Read a page as part of a tree. `None` when it isn't one, or when it is too
/// broken to be believed.
///
/// A leaf of a table is worth more effort than the others, because each of its
/// entries can be a row that exists nowhere else. When only some of its entries
/// make sense, these are returned and the page is marked as broken.
/// `fits` says whether the table could have such a row.
pub(super) fn read_node(
    page: &[u8],
    number: u32,
    usable: usize,
    fits: impl Fn(&Cell, &Types) -> bool,
) -> Option<Node> {
    let start = if number == 1 { 100 } else { 0 };
    let kind = match page.get(start)? {
        2 => NodeKind::IndexInner,
        5 => NodeKind::TableInner,
        10 => NodeKind::IndexLeaf,
        13 => NodeKind::TableLeaf,
        _ => return None,
    };
    let pointers = start + if kind.is_leaf() { 8 } else { 12 };
    let count = u16_at(page, start + 3);
    let content = match u16_at(page, start + 5) {
        0 => 65536,
        content => content,
    };
    if pointers + 2 * count > content || content > usable {
        return None;
    }
    let mut cells: Vec<Option<Cell>> = (0..count)
        .map(|nth| u16_at(page, pointers + 2 * nth))
        .map(|at| {
            (at >= content && at + 4 <= usable)
                .then(|| read_cell(page, usable, kind, at))
                .flatten()
        })
        .collect();
    // Every byte behind `content` belongs to exactly one entry or free block,
    // or is counted as a fragment. That accounting finds a pointer that leads
    // elsewhere and an entry that nothing leads to.
    let blocks = free_blocks(page, start, content, usable);
    let broken = cells.iter().any(Option::is_none)
        || match &blocks {
            Some(blocks) => {
                unused(&cells, blocks, content, usable).0 != Some(usize::from(page[start + 7]))
            }
            None => true,
        };

    if broken {
        if kind != NodeKind::TableLeaf {
            return None;
        }
        // A pointer that leads into the middle of an entry rarely finds a row of
        // this table there. Such an entry must go first, before it is held
        // against the whole ones that it seems to overlap.
        for cell in &mut cells {
            let whole = cell.as_ref().is_some_and(|cell| {
                Types::read(&page[cell.local.clone()], cell.length)
                    .is_some_and(|types| fits(cell, &types))
            });
            if !whole {
                *cell = None;
            }
        }
        let (_, overlapping) = unused(&cells, &blocks.unwrap_or_default(), content, usable);
        for nth in overlapping {
            cells[nth] = None;
        }
        // Noise can look like an entry here and there. A page that is mostly
        // unreadable isn't believed at all.
        let good = cells.iter().flatten().count();
        if good == 0 || good * 2 < count {
            return None;
        }
    }
    Some(Node {
        kind,
        cells: cells.into_iter().flatten().collect(),
        right: if kind.is_leaf() {
            0
        } else {
            u32_at(page, start + 8)
        },
        broken,
    })
}

/// How many bytes behind `content` belong to no entry and no free block; `None`
/// when two of them overlap. With it the entries that do: nothing tells which of
/// two is whole. Of two pointers to one entry, only the second is among them.
fn unused(
    cells: &[Option<Cell>],
    blocks: &[(usize, usize)],
    content: usize,
    usable: usize,
) -> (Option<usize>, Vec<usize>) {
    let mut used: Vec<(usize, usize, Option<usize>)> = cells
        .iter()
        .enumerate()
        .filter_map(|(nth, cell)| {
            let cell = cell.as_ref()?;
            Some((cell.at, cell.at + cell.size, Some(nth)))
        })
        .collect();
    used.extend(blocks.iter().map(|(from, to)| (*from, *to, None)));
    used.sort_unstable();
    let mut end = content;
    let mut last: Option<(usize, usize)> = None;
    let mut unused = 0;
    let mut overlapping = Vec::new();
    let mut overlaps = false;
    for (from, to, nth) in used {
        if from >= end {
            unused += from - end;
            last = nth.map(|nth| (nth, from));
        } else {
            overlaps = true;
            overlapping.extend(nth);
            match last {
                Some((_, at)) if at == from && nth.is_some() => {}
                Some((last, _)) => overlapping.push(last),
                None => {}
            }
        }
        end = end.max(to);
    }
    let unused = unused + usable.saturating_sub(end);
    ((!overlaps).then_some(unused), overlapping)
}

/// The free blocks of a page, or `None` when their list is damaged.
fn free_blocks(
    page: &[u8],
    start: usize,
    content: usize,
    usable: usize,
) -> Option<Vec<(usize, usize)>> {
    let mut blocks = Vec::new();
    let mut at = u16_at(page, start + 1);
    let mut end = content;
    while at != 0 {
        if at < end || at + 4 > usable {
            return None;
        }
        let size = u16_at(page, at + 2);
        if size < 4 || at + size > usable {
            return None;
        }
        end = at + size;
        blocks.push((at, end));
        at = u16_at(page, at);
    }
    Some(blocks)
}

/// How SQLite treats a value that is written into a column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Affinity {
    Blob,
    Text,
    Numeric,
    Integer,
    Real,
}

/// A column that is stored in a table's rows.
#[derive(Debug, Clone)]
pub(super) struct Column {
    pub(super) name: String,
    pub(super) affinity: Affinity,
    pub(super) not_null: bool,
    /// The column is another name for the row number (`INTEGER PRIMARY KEY`).
    /// SQLite stores NULL for it.
    pub(super) row_number: bool,
    /// In a STRICT table: the declared type.
    pub(super) strict: Option<String>,
}

impl Column {
    fn takes(&self, kind: u64) -> bool {
        let number = matches!(kind, 1..=9);
        let integer = number && kind != 7;
        let text = kind >= 13 && kind % 2 == 1;
        let blob = kind >= 12 && kind.is_multiple_of(2);
        if self.row_number {
            return kind == 0;
        }
        if kind == 0 {
            return !self.not_null;
        }
        match self.strict.as_deref() {
            Some("INT" | "INTEGER") => integer,
            Some("REAL") => number,
            Some("TEXT") => text,
            Some("BLOB") => blob,
            Some(_) => true,
            // SQLite writes a number as text into a column for text.
            None => !(self.affinity == Affinity::Text && number),
        }
    }
}

/// What a tree holds.
#[derive(Debug, Clone)]
pub(super) enum Shape {
    /// Rows by row number.
    Rows(Vec<Column>),
    /// The rows of a `WITHOUT ROWID` table, in the order of their key.
    KeyedRows {
        columns: Vec<Column>,
        key: Vec<KeyPart>,
    },
    /// The entries of an index: its columns and, at the end, the row number or
    /// key of the row. `columns` says what may stand in each; `None` for an
    /// expression.
    Index {
        key: Vec<KeyPart>,
        columns: Vec<Option<Column>>,
    },
}

impl Shape {
    /// Whether SQLite could have written a row like this into the table. A row
    /// from before `ALTER TABLE ADD COLUMN` has fewer values than columns.
    pub(super) fn takes(&self, types: &Types) -> bool {
        match self {
            Self::Rows(columns) | Self::KeyedRows { columns, .. } => {
                types.types.len() <= columns.len()
                    && types
                        .types
                        .iter()
                        .zip(columns)
                        .all(|(kind, column)| column.takes(*kind))
            }
            // An entry whose row number isn't a number proves nothing about any
            // row, so the page is as good as damaged.
            Self::Index { columns, .. } => {
                types.types.len() == columns.len()
                    && types.types.iter().zip(columns).all(|(kind, column)| {
                        column.as_ref().is_none_or(|column| column.takes(*kind))
                    })
            }
        }
    }

    fn key(&self) -> &[KeyPart] {
        match self {
            Self::Rows(_) => &[],
            Self::KeyedRows { key, .. } | Self::Index { key, .. } => key,
        }
    }
}

/// One side of the range that a page's entries must lie in.
#[derive(Debug, Clone, Default)]
enum Bound {
    #[default]
    Open,
    Row(i64),
    Key(Rc<Record>),
}

/// The range of a page: behind `after`, up to `upto`.
#[derive(Debug, Clone, Default)]
struct Bounds {
    after: Bound,
    upto: Bound,
}

impl Bounds {
    fn holds_row(&self, row: i64) -> bool {
        !matches!(self.after, Bound::Row(after) if row <= after)
            && !matches!(self.upto, Bound::Row(upto) if row > upto)
    }
}

/// How many misplaced pages of a tree are looked for elsewhere. A write that
/// went to the wrong place misplaces two; where many pages are wrong, the disk
/// has done something else.
const MISFITS: usize = 8;

const TREE: u16 = 1;
const OVERFLOW: u16 = 1 << 2;
const FREE: u16 = 1 << 4;
const CONDEMNED: u16 = 1 << 6;
const REFERRED: u16 = 1 << 7;
const HEIGHT: u32 = 8;
/// All claims, and the mark of a page that was found to be wrong.
const CLAIMED: u16 = (3 * TREE) | (3 * OVERFLOW) | (3 * FREE) | CONDEMNED;
const IN_TREE: u16 = (3 * TREE) | (3 * OVERFLOW);

/// Who claims each page: up to three claims by trees, by long values and by the
/// list of free pages.
struct Claims(Vec<u16>);

impl Claims {
    fn get(&self, page: u32) -> u16 {
        self.0.get(page as usize).copied().unwrap_or(0)
    }

    fn add(&mut self, page: u32, claim: u16) {
        if let Some(flags) = self.0.get_mut(page as usize) {
            *flags |= REFERRED;
            if (*flags / claim) & 3 < 3 {
                *flags += claim;
            }
        }
    }

    fn set(&mut self, page: u32, flag: u16) {
        if let Some(flags) = self.0.get_mut(page as usize) {
            *flags |= flag;
        }
    }

    fn count(&self, page: u32, claim: u16) -> u16 {
        (self.get(page) / claim) & 3
    }

    /// Whether only this one kind of claim, and only once, is made.
    fn only(&self, page: u32, claim: u16) -> bool {
        let flags = self.get(page);
        flags & CLAIMED == claim
    }
}

/// What the survey of one tree found.
#[derive(Debug, Default)]
pub(super) struct TreeFacts {
    /// Pages that aren't what the tree says they are.
    pub(super) bad_pages: HashSet<u32>,
    /// Some of the pages that don't belong where the tree has them, for
    /// [`Survey::condemn_swapped`].
    misfits: Vec<(u32, Bounds)>,
}

/// All trees of a database file and who claims its pages.
pub(super) struct Survey {
    pub(super) pages: Pages,
    claims: Claims,
    /// The list of free pages is cut or leads astray.
    pub(super) free_list_damaged: bool,
}

/// A page that no tree and no list refers to and that isn't empty.
#[derive(Debug)]
pub(super) enum Orphan {
    /// A leaf of a table with row numbers.
    Rows(Vec<OrphanRow>),
    /// An inner page of such a table, with the first and the last number on it.
    /// It holds no row.
    Inner {
        first: i64,
        last: i64,
        /// Every page below it is a readable page of a table. Such a page either
        /// has its place in a tree or is an orphan itself.
        children_speak: bool,
    },
    /// A page of an index or of a `WITHOUT ROWID` table.
    Keys(Vec<OrphanRow>),
    /// Anything else, such as a part of a long value.
    Other,
}

/// A row on a leaf: its number, or 0 in a `WITHOUT ROWID` table, and its values.
pub(super) type LeafRow = (i64, Record);

#[derive(Debug)]
pub(super) struct OrphanRow {
    pub(super) number: i64,
    /// `None` when its header doesn't fit on the page.
    types: Option<Types>,
    /// `None` when a part of it is on another page that can't be read.
    pub(super) record: Option<Record>,
}

impl OrphanRow {
    /// A row of a page whose rows have no numbers.
    fn keyed(record: Option<Record>) -> Self {
        Self {
            number: 0,
            types: None,
            record,
        }
    }
}

impl Orphan {
    /// Whether the rows on this page could be rows of `shape`.
    pub(super) fn is_like(&self, shape: &Shape) -> bool {
        match (self, shape) {
            (Self::Rows(rows), Shape::Rows(_)) => rows
                .iter()
                .all(|row| row.types.as_ref().is_none_or(|types| shape.takes(types))),
            (Self::Inner { .. }, Shape::Rows(_)) => true,
            (Self::Keys(rows), Shape::KeyedRows { .. } | Shape::Index { .. }) => rows
                .iter()
                .filter_map(|row| row.record.as_ref())
                .all(|record| shape.takes(&record.types)),
            _ => false,
        }
    }
}

impl Survey {
    pub(super) fn new(pages: Pages) -> Self {
        let claims = Claims(vec![0; pages.held() as usize + 1]);
        let mut survey = Self {
            pages,
            claims,
            free_list_damaged: false,
        };
        survey.free_list();
        survey
    }

    /// Claim the pages in the list of free pages. A number in it that leads nowhere
    /// says nothing against the others: a page that both the list and a tree claim
    /// can hold rows that were deleted.
    fn free_list(&mut self) {
        let mut trunk = self.pages.header.freelist;
        let mut found = 0u32;
        let mut wrong = false;
        let mut buf = Vec::new();
        while trunk != 0 {
            let usual = !self.pages.is_reserved(trunk)
                && trunk > 1
                && self.claims.count(trunk, FREE) == 0
                && self.pages.read(trunk, &mut buf).is_ok();
            let listed = u32_at(&buf, 4) as usize;
            if !usual || listed > self.pages.usable / 4 - 2 {
                self.free_list_damaged = true;
                return;
            }
            self.claims.add(trunk, FREE);
            found = found.saturating_add(1);
            for nth in 0..listed {
                let page = u32_at(&buf, 8 + 4 * nth);
                if page < 2 || page > self.pages.count || self.pages.is_reserved(page) {
                    wrong = true;
                    continue;
                }
                self.claims.add(page, FREE);
                found = found.saturating_add(1);
            }
            trunk = u32_at(&buf, 0);
        }
        self.free_list_damaged = wrong || found != self.pages.header.freelist_pages;
    }

    /// Walk a tree and claim its pages. All trees are walked before any of them
    /// is read with a [`Cursor`].
    pub(super) fn walk(&mut self, root: u32, shape: &Shape) -> TreeFacts {
        self.walk_with(root, shape, &mut || {})
    }

    /// Also tell the caller each time a previously unseen page is claimed by a tree.
    pub(super) fn walk_with(
        &mut self,
        root: u32,
        shape: &Shape,
        page_counted: &mut impl FnMut(),
    ) -> TreeFacts {
        let mut facts = TreeFacts::default();
        self.walk_page(root, shape, &Bounds::default(), 1, &mut facts, page_counted);
        facts
    }

    /// Returns the height of the subtree: 1 for a leaf, 0 when no child of an
    /// inner page tells it. `None` when the page doesn't belong here.
    fn walk_page(
        &mut self,
        page: u32,
        shape: &Shape,
        bounds: &Bounds,
        depth: usize,
        facts: &mut TreeFacts,
        page_counted: &mut impl FnMut(),
    ) -> Option<u16> {
        self.claims.set(page, REFERRED);
        let mut buf = Vec::new();
        let checked = (depth <= DEEPEST)
            .then(|| self.check(page, shape, bounds, &mut buf, false))
            .flatten();
        let Some(checked) = checked else {
            facts.bad_pages.insert(page);
            if facts.misfits.len() < MISFITS {
                facts.misfits.push((page, bounds.clone()));
            }
            return None;
        };
        let known = self.claims.count(page, TREE) > 0;
        if self.claims.get(page) & IN_TREE == 0 {
            page_counted();
        }
        self.claims.add(page, TREE);
        if known {
            // Two parents, or a parent below its own child. Once is enough to
            // know the children; the second claim makes the page doubtful.
            return Some(self.claims.get(page) >> HEIGHT);
        }
        let node = &checked.node;
        if node.broken {
            facts.bad_pages.insert(page);
        }
        for cell in &node.cells {
            self.claim_overflow(cell, page_counted);
        }
        let mut height = 1;
        if node.children() > 0 {
            let mut heights = Vec::with_capacity(node.children());
            for nth in 0..node.children() {
                let bounds = checked.child_bounds(nth, bounds);
                let found = self.walk_page(
                    node.child(nth),
                    shape,
                    &bounds,
                    depth + 1,
                    facts,
                    page_counted,
                );
                heights.push(found.filter(|height| *height > 0));
            }
            // All leaves of a tree are equally deep. A pointer to a page further
            // down in the same tree passes every other check.
            let usual = most_common(&heights);
            for (nth, found) in heights.iter().enumerate() {
                if found.is_some() && *found != usual {
                    self.claims.set(node.child(nth), CONDEMNED);
                    facts.bad_pages.insert(node.child(nth));
                }
            }
            height = usual.map_or(0, |usual| usual + 1);
        }
        self.claims.set(page, height << HEIGHT);
        Some(height)
    }

    fn claim_overflow(&mut self, cell: &Cell, page_counted: &mut impl FnMut()) {
        let claims = &mut self.claims;
        overflow_chain(&self.pages, cell, |page| {
            if claims.get(page) & IN_TREE == 0 {
                page_counted();
            }
            claims.add(page, OVERFLOW);
        });
    }

    /// Read a page and check that it belongs where the tree has it. With
    /// `claimed`, long values must be on pages that nobody else claims.
    fn check(
        &self,
        page: u32,
        shape: &Shape,
        bounds: &Bounds,
        buf: &mut Vec<u8>,
        claimed: bool,
    ) -> Option<Checked> {
        if self.pages.is_reserved(page) {
            return None;
        }
        self.pages.read(page, buf).ok()?;
        self.check_content(page, shape, bounds, buf, claimed)
    }

    fn check_content(
        &self,
        page: u32,
        shape: &Shape,
        bounds: &Bounds,
        buf: &[u8],
        claimed: bool,
    ) -> Option<Checked> {
        let mut node = read_node(buf, page, self.pages.usable, |cell, types| {
            bounds.holds_row(cell.row) && shape.takes(types)
        })?;
        let mut records = Vec::new();
        match (shape, node.kind) {
            (Shape::Rows(_), NodeKind::TableInner) => {
                let mut bounds = bounds.clone();
                for cell in &node.cells {
                    if !bounds.holds_row(cell.row) {
                        return None;
                    }
                    bounds.after = Bound::Row(cell.row);
                }
            }
            (Shape::Rows(_), NodeKind::TableLeaf) => {
                let before = node.cells.len();
                node.cells.retain(|cell| bounds.holds_row(cell.row));
                keep_ascending(&mut node.cells);
                let after = node.cells.len();
                if after * 2 < before {
                    return None;
                }
                node.broken |= after < before;
                // A page of another table can have the right row numbers. Its
                // rows rarely have the right columns.
                let like = node
                    .cells
                    .iter()
                    .filter(|cell| {
                        let start = &buf[cell.local.clone()];
                        match Types::read(start, cell.length) {
                            Some(types) => shape.takes(&types),
                            None => Types::needs_more(start),
                        }
                    })
                    .count();
                if like * 2 < after {
                    return None;
                }
            }
            (
                Shape::KeyedRows { .. } | Shape::Index { .. },
                NodeKind::IndexInner | NodeKind::IndexLeaf,
            ) => {
                let key = shape.key();
                let mut before = match &bounds.after {
                    Bound::Key(record) => Some(Rc::clone(record)),
                    _ => None,
                };
                for cell in &node.cells {
                    let record = Rc::new(Record::read(self.content(cell, buf, claimed)?)?);
                    let in_order = before
                        .as_ref()
                        .is_none_or(|before| compare_keys(before, &record, key) == Ordering::Less);
                    if !in_order || !shape.takes(&record.types) || record.len() < key.len() {
                        return None;
                    }
                    before = Some(Rc::clone(&record));
                    records.push(record);
                }
                if let (Some(last), Bound::Key(upto)) = (records.last(), &bounds.upto) {
                    if compare_keys(last, upto, key) != Ordering::Less {
                        return None;
                    }
                }
            }
            _ => return None,
        }
        Some(Checked { node, records })
    }

    /// Look for pages that have changed places. One of the two shows it: it
    /// doesn't belong where it is. The other can pass, above all as the only page
    /// of a small table with similar columns, whose rows would then be somebody
    /// else's. A page that would fit in the misplaced one's place, while the
    /// misplaced one would fit in its own, is doubtful, too.
    pub(super) fn condemn_swapped(&mut self, trees: &[(u32, &Shape, TreeFacts)]) {
        let mut misplaced = Vec::new();
        for (_, shape, facts) in trees {
            for (page, bounds) in &facts.misfits {
                let mut content = Vec::new();
                // A page that has its right place elsewhere was only pointed to
                // by mistake.
                if self.claims.count(*page, TREE) == 0
                    && *page > 1
                    && self.pages.read(*page, &mut content).is_ok()
                {
                    misplaced.push((*shape, bounds, content));
                }
            }
        }
        if misplaced.is_empty() {
            return;
        }
        let mut condemned = Vec::new();
        for (root, shape, _) in trees {
            self.compare_places(
                *root,
                shape,
                &Bounds::default(),
                1,
                &misplaced,
                &mut condemned,
            );
        }
        for page in condemned {
            self.claims.set(page, CONDEMNED);
        }
    }

    fn compare_places(
        &self,
        page: u32,
        shape: &Shape,
        bounds: &Bounds,
        depth: usize,
        misplaced: &[(&Shape, &Bounds, Vec<u8>)],
        condemned: &mut Vec<u32>,
    ) {
        let mut buf = Vec::new();
        if depth > DEEPEST || !self.claims.only(page, TREE) {
            return;
        }
        let Some(checked) = self.check(page, shape, bounds, &mut buf, false) else {
            return;
        };
        let swapped = misplaced
            .iter()
            .any(|(other_shape, other_bounds, content)| {
                page > 1
                    && self
                        .check_content(page, other_shape, other_bounds, &buf, false)
                        .is_some()
                    && self
                        .check_content(page, shape, bounds, content, false)
                        .is_some()
            });
        if swapped {
            condemned.push(page);
        }
        for nth in 0..checked.node.children() {
            let bounds = checked.child_bounds(nth, bounds);
            let child = checked.node.child(nth);
            self.compare_places(child, shape, &bounds, depth + 1, misplaced, condemned);
        }
    }

    /// The bytes of an entry's record, with the part that lies on other pages.
    fn content(&self, cell: &Cell, page: &[u8], claimed: bool) -> Option<Vec<u8>> {
        let mut bytes = page.get(cell.local.clone())?.to_vec();
        let mut left = overflow_pages(&self.pages, cell);
        if left > self.pages.held() as usize {
            return None;
        }
        let length = cell.length as usize;
        let mut next = cell.overflow;
        let mut buf = Vec::new();
        while left > 0 {
            if self.pages.is_reserved(next) || (claimed && !self.claims.only(next, OVERFLOW)) {
                return None;
            }
            // Memory grows only with pages that are really there, whatever
            // length the entry claims.
            self.pages.read(next, &mut buf).ok()?;
            let take = (length - bytes.len()).min(self.pages.usable - 4);
            bytes.extend_from_slice(&buf[4..4 + take]);
            next = u32_at(&buf, 0);
            left -= 1;
        }
        // The last page of a long value leads nowhere.
        (next == 0 || cell.overflow == 0).then_some(bytes)
    }

    /// Read a tree from its beginning. `shape` is the one it was walked with.
    pub(super) fn read<'a>(&'a self, root: u32, shape: &'a Shape) -> Cursor<'a> {
        Cursor {
            survey: self,
            shape,
            root: Some(root),
            levels: Vec::new(),
        }
    }

    /// The pages that nothing refers to and that aren't empty. A page of zeros
    /// is a free page: SQLite makes such pages when it extends a file.
    ///
    /// Only their numbers: when an inner page is lost, everything below it is
    /// among them. [`Survey::orphan`] reads one.
    pub(super) fn orphans(&self) -> Vec<u32> {
        let mut found = Vec::new();
        let mut rest = Vec::new();
        let mut explained = HashSet::new();
        let mut buf = Vec::new();
        for page in 2..=self.pages.held() {
            if self.claims.get(page) != 0 || self.pages.is_reserved(page) {
                continue;
            }
            if self.pages.read(page, &mut buf).is_err() {
                rest.push(page);
                continue;
            }
            if buf.iter().all(|byte| *byte == 0) {
                continue;
            }
            match self.readable(page, &buf) {
                Some(node) => {
                    for cell in &node.cells {
                        overflow_chain(&self.pages, cell, |page| {
                            explained.insert(page);
                        });
                    }
                    found.push(page);
                }
                None => rest.push(page),
            }
        }
        // What belongs to the long values of the pages above is explained by
        // them.
        rest.retain(|page| !explained.contains(page));
        found.extend(rest);
        found
    }

    fn readable(&self, page: u32, content: &[u8]) -> Option<Node> {
        read_node(content, page, self.pages.usable, |_, _| true)
            .filter(|node| !node.broken && !node.cells.is_empty())
    }

    /// What one of [`Survey::orphans`] holds.
    pub(super) fn orphan(&self, page: u32) -> Orphan {
        let mut content = Vec::new();
        if self.pages.read(page, &mut content).is_err() {
            return Orphan::Other;
        }
        match self.readable(page, &content) {
            Some(node) => self.classify(node, content),
            None => Orphan::Other,
        }
    }

    /// The rows on one of [`Survey::orphans`] that is whole, with the pages on which
    /// their long values go on. `None` when it isn't a leaf with rows, or when a value
    /// of it can't be read or lies on pages that something else claims.
    pub(super) fn leaf(&self, page: u32) -> Option<(Vec<LeafRow>, Vec<u32>)> {
        let mut content = Vec::new();
        self.pages.read(page, &mut content).ok()?;
        let node = self
            .readable(page, &content)
            .filter(|node| node.kind.is_leaf())?;
        let mut others = Vec::new();
        let mut rows = Vec::with_capacity(node.cells.len());
        for cell in &node.cells {
            overflow_chain(&self.pages, cell, |page| others.push(page));
            rows.push((
                cell.row,
                Record::read(self.content(cell, &content, false)?)?,
            ));
        }
        let free = others
            .iter()
            .all(|page| self.claims.get(*page) & CLAIMED == 0);
        free.then_some((rows, others))
    }

    /// Whatever can be read of such a leaf, when [`Survey::leaf`] can't read all of it.
    pub(super) fn torn_leaf(&self, page: u32) -> Option<Orphan> {
        let mut content = Vec::new();
        self.pages.read(page, &mut content).ok()?;
        let node = self
            .readable(page, &content)
            .filter(|node| node.kind.is_leaf())?;
        Some(self.classify(node, content))
    }

    /// The pages on which the long values of such a page go on, each as often as a
    /// value leads to it.
    pub(super) fn long_values(&self, page: u32) -> Vec<u32> {
        let mut content = Vec::new();
        let mut parts = Vec::new();
        if self.pages.read(page, &mut content).is_ok() {
            let node = self.readable(page, &content);
            for cell in node.iter().flat_map(|node| &node.cells) {
                overflow_chain(&self.pages, cell, |part| parts.push(part));
            }
        }
        parts
    }

    fn is_table_page(&self, page: u32) -> bool {
        let mut content = Vec::new();
        !self.pages.is_reserved(page)
            && self.pages.read(page, &mut content).is_ok()
            && self
                .readable(page, &content)
                .is_some_and(|node| matches!(node.kind, NodeKind::TableLeaf | NodeKind::TableInner))
    }

    fn classify(&self, node: Node, content: Vec<u8>) -> Orphan {
        match node.kind {
            NodeKind::TableLeaf => Orphan::Rows(
                node.cells
                    .iter()
                    .map(|cell| OrphanRow {
                        number: cell.row,
                        types: content
                            .get(cell.local.clone())
                            .and_then(|start| Types::read(start, cell.length)),
                        record: self.content(cell, &content, false).and_then(Record::read),
                    })
                    .collect(),
            ),
            NodeKind::TableInner => match (node.cells.first(), node.cells.last()) {
                (Some(first), Some(last)) => Orphan::Inner {
                    first: first.row,
                    last: last.row,
                    children_speak: (0..node.children())
                        .all(|nth| self.is_table_page(node.child(nth))),
                },
                _ => Orphan::Other,
            },
            NodeKind::IndexLeaf | NodeKind::IndexInner => Orphan::Keys(
                node.cells
                    .iter()
                    .map(|cell| self.content(cell, &content, false).and_then(Record::read))
                    .map(OrphanRow::keyed)
                    .collect(),
            ),
        }
    }
}

/// How many pages the part of an entry's record takes that isn't on its own.
fn overflow_pages(pages: &Pages, cell: &Cell) -> usize {
    (cell.length as usize - cell.local.len()).div_ceil(pages.usable - 4)
}

/// Visit the pages of a long value, as far as they lead to each other. A chain
/// that runs in a circle visits its pages again and ends after as many as the
/// value's length asks for.
fn overflow_chain(pages: &Pages, cell: &Cell, mut visit: impl FnMut(u32)) {
    let mut left = overflow_pages(pages, cell);
    if left > pages.held() as usize {
        return;
    }
    let mut page = cell.overflow;
    let mut next = [0; 4];
    while left > 0 && page > 1 && page <= pages.held() && !pages.is_reserved(page) {
        visit(page);
        if pages.read_start(page, &mut next).is_err() {
            return;
        }
        page = u32::from_be_bytes(next);
        left -= 1;
    }
}

/// A page that belongs where it is, with its records when it has keys.
struct Checked {
    node: Node,
    records: Vec<Rc<Record>>,
}

impl Checked {
    fn child_bounds(&self, nth: usize, own: &Bounds) -> Bounds {
        let bound = |nth: usize| match self.records.get(nth) {
            Some(record) => Bound::Key(Rc::clone(record)),
            None => self
                .node
                .cells
                .get(nth)
                .map_or(Bound::Open, |cell| Bound::Row(cell.row)),
        };
        Bounds {
            after: if nth == 0 {
                own.after.clone()
            } else {
                bound(nth - 1)
            },
            upto: if nth == self.node.cells.len() {
                own.upto.clone()
            } else {
                bound(nth)
            },
        }
    }
}

/// The height that most children have; `None` when no height is in front.
fn most_common(heights: &[Option<u16>]) -> Option<u16> {
    let mut counts = [0usize; DEEPEST + 2];
    for height in heights.iter().flatten() {
        if let Some(count) = counts.get_mut(usize::from(*height)) {
            *count += 1;
        }
    }
    let most = *counts.iter().max()?;
    let mut leaders = counts.iter().enumerate().filter(|(_, n)| **n == most);
    match (most, leaders.next(), leaders.next()) {
        (1.., Some((height, _)), None) => u16::try_from(height).ok(),
        _ => None,
    }
}

/// Keep the entries whose row numbers certainly ascend.
///
/// One damaged number among many makes the order wrong at one place only. The
/// longest ascending series leaves it out. When there are several longest
/// series, nothing says which of their members are right, so only those are
/// kept that are in all of them.
fn keep_ascending(cells: &mut Vec<Cell>) {
    if cells.windows(2).all(|two| two[0].row < two[1].row) {
        return;
    }
    // For each entry, the length of the longest series that ends with it.
    fn lengths(rows: impl Iterator<Item = i64>) -> Vec<usize> {
        let mut ends: Vec<i64> = Vec::new();
        rows.map(|row| {
            let at = ends.partition_point(|end| *end < row);
            if at == ends.len() {
                ends.push(row);
            } else {
                ends[at] = row;
            }
            at + 1
        })
        .collect()
    }
    let up = lengths(cells.iter().map(|cell| cell.row));
    // From the other end, with the order reversed. `!row` reverses it without
    // the overflow that a negation of the smallest number has.
    let mut down = lengths(cells.iter().rev().map(|cell| !cell.row));
    down.reverse();
    let longest = up.iter().copied().max().unwrap_or(0);
    let mut at_place = vec![0usize; longest + 1];
    for (up, down) in up.iter().zip(&down) {
        if up + down - 1 == longest {
            at_place[*up] += 1;
        }
    }
    let mut nth = 0;
    cells.retain(|_| {
        let keep = up[nth] + down[nth] - 1 == longest && at_place[up[nth]] == 1;
        nth += 1;
        keep
    });
}

/// What a [`Cursor`] comes across.
#[derive(Debug)]
pub(super) enum Step {
    /// Something of the tree is missing here. How much isn't known.
    Gap {
        /// Some of the rows of a leaf, whose others can be read. Otherwise it is a
        /// whole page with everything below it.
        in_leaf: bool,
    },
    Row {
        /// The row number, in a tree of rows.
        number: i64,
        record: Rc<Record>,
        /// It is on a page that is damaged elsewhere.
        on_damaged_page: bool,
    },
}

struct Level {
    content: Vec<u8>,
    checked: Checked,
    bounds: Bounds,
    /// Children and entries in the order of the tree: child 0, entry 0, child 1
    /// and so on. A leaf has only entries.
    next: usize,
    /// For a broken page: the gap before the next entry has been told.
    gap_told: bool,
}

/// Reads a tree in order, with a [`Step::Gap`] for everything that isn't there.
pub(super) struct Cursor<'a> {
    survey: &'a Survey,
    shape: &'a Shape,
    root: Option<u32>,
    levels: Vec<Level>,
}

impl Cursor<'_> {
    fn enter(&mut self, page: u32, bounds: Bounds) -> Option<Step> {
        let mut content = Vec::new();
        let checked = (self.levels.len() < DEEPEST && self.survey.claims.only(page, TREE))
            .then(|| {
                self.survey
                    .check(page, self.shape, &bounds, &mut content, true)
            })
            .flatten();
        let Some(checked) = checked else {
            return Some(Step::Gap { in_leaf: false });
        };
        self.levels.push(Level {
            content,
            checked,
            bounds,
            next: 0,
            gap_told: false,
        });
        None
    }
}

impl Iterator for Cursor<'_> {
    type Item = Step;

    fn next(&mut self) -> Option<Step> {
        if let Some(root) = self.root.take() {
            if let Some(gap) = self.enter(root, Bounds::default()) {
                return Some(gap);
            }
        }
        loop {
            let level = self.levels.last_mut()?;
            let node = &level.checked.node;
            let children = node.children();
            if children > 0 {
                let at = level.next;
                if at > 2 * node.cells.len() {
                    self.levels.pop();
                    continue;
                }
                level.next += 1;
                let nth = at / 2;
                if at.is_multiple_of(2) {
                    let page = node.child(nth);
                    let bounds = level.checked.child_bounds(nth, &level.bounds);
                    if let Some(gap) = self.enter(page, bounds) {
                        return Some(gap);
                    }
                } else if let Some(record) = level.checked.records.get(nth) {
                    return Some(Step::Row {
                        number: 0,
                        record: Rc::clone(record),
                        on_damaged_page: false,
                    });
                }
                continue;
            }
            if node.broken && !level.gap_told {
                level.gap_told = true;
                return Some(Step::Gap { in_leaf: true });
            }
            let on_damaged_page = node.broken;
            let Some(cell) = node.cells.get(level.next) else {
                self.levels.pop();
                continue;
            };
            level.gap_told = false;
            let nth = level.next;
            level.next += 1;
            if let Some(record) = level.checked.records.get(nth) {
                return Some(Step::Row {
                    number: 0,
                    record: Rc::clone(record),
                    on_damaged_page: false,
                });
            }
            let record = self
                .survey
                .content(cell, &level.content, true)
                .and_then(Record::read)
                .filter(|record| self.shape.takes(&record.types));
            return Some(match record {
                Some(record) => Step::Row {
                    number: cell.row,
                    record: Rc::new(record),
                    on_damaged_page,
                },
                None => Step::Gap { in_leaf: true },
            });
        }
    }
}

/// The row number at the end of an index entry.
pub(super) fn row_of(record: &Record) -> Option<i64> {
    match record.value(record.len().checked_sub(1)?)? {
        ValueRef::Integer(row) => Some(row),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cells(rows: &[i64]) -> Vec<Cell> {
        rows.iter()
            .map(|row| Cell {
                at: 0,
                size: 0,
                child: 0,
                row: *row,
                length: 0,
                local: 0..0,
                overflow: 0,
            })
            .collect()
    }

    fn kept(rows: &[i64]) -> Vec<i64> {
        let mut cells = cells(rows);
        keep_ascending(&mut cells);
        cells.iter().map(|cell| cell.row).collect()
    }

    #[test]
    fn only_rows_that_are_certainly_in_order_are_kept() {
        assert_eq!(kept(&[1, 2, 3]), [1, 2, 3]);
        assert_eq!(kept(&[1, 2, 900, 4, 5]), [1, 2, 4, 5]);
        assert_eq!(kept(&[1, 2, -900, 4, 5]), [1, 2, 4, 5]);
        // Either 6 or 4 is the damaged one.
        assert_eq!(kept(&[1, 6, 4]), [1]);
        assert_eq!(kept(&[i64::MAX, i64::MIN]), [0i64; 0]);
    }
}
