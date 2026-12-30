//! The diff's items: what its list draws, one file's at a time.

/// One item of the diff's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// The file at this index of the listing: its header.
    Header(usize),
    /// Its patch is being read, or why it can't be shown.
    Note(usize),
    /// A row of its patch.
    Row(usize, usize),
    /// Over hunk `1` of its uncommitted changes, which can be discarded.
    Hunk(usize, usize),
    /// Its lines past what is shown.
    More(usize),
    /// Only its whitespace changed, and whitespace changes are hidden.
    Whitespace(usize),
    /// A row of side by side, by its index in the file's pairs.
    Pair(usize, usize),
    /// A saved comment, by its id, under its last line.
    Card(usize, u64),
    /// The comment being written, under its last line.
    Draft(usize),
    /// The card on the commit, range or turn shown, over its files.
    About,
    /// Under the card, why there are no files.
    Nothing,
    /// The step to the next commit, under the last file.
    Next,
}

impl Item {
    /// The same item of the file at `index`.
    pub fn of(self, index: usize) -> Item {
        match self {
            Item::Header(_) => Item::Header(index),
            Item::Note(_) => Item::Note(index),
            Item::Row(_, row) => Item::Row(index, row),
            Item::Hunk(_, k) => Item::Hunk(index, k),
            Item::More(_) => Item::More(index),
            Item::Whitespace(_) => Item::Whitespace(index),
            Item::Pair(_, k) => Item::Pair(index, k),
            Item::Card(_, id) => Item::Card(index, id),
            Item::Draft(_) => Item::Draft(index),
            Item::About | Item::Nothing | Item::Next => self,
        }
    }

    /// Its file's index in the listing; past any for what is of no file.
    pub fn file(self) -> usize {
        match self {
            Item::Header(f)
            | Item::Note(f)
            | Item::Row(f, _)
            | Item::Hunk(f, _)
            | Item::More(f)
            | Item::Whitespace(f)
            | Item::Pair(f, _)
            | Item::Card(f, _)
            | Item::Draft(f) => f,
            Item::About | Item::Nothing | Item::Next => usize::MAX,
        }
    }
}
