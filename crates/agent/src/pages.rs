//! How a list call (`files`, `versions`, `review`) is cut into pages, one
//! way for all of them (ADR 0026, point 15; `fridrive_protocol::ListFiles`).

use fridrive_protocol::{MAX_LINE, PAGE_BYTES, PAGE_DEFAULT, PAGE_MOST, Reason, RpcError};
use serde::Serialize;

/// How much of a list one reply gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    /// All of it, for a client from before paging, which asked for no page.
    Whole,
    /// A page of at most this many entries.
    Page(usize),
    /// The first of it, at most this many entries and half a page's bytes,
    /// for a reply that holds more than this list.
    First(usize),
}

impl Take {
    /// What a call asked for: a page when it named any of the paging
    /// parameters (`paged`), with its `limit`.
    pub fn asked(paged: bool, limit: Option<u32>) -> Result<Take, RpcError> {
        if !paged && limit.is_none() {
            return Ok(Take::Whole);
        }
        match limit.unwrap_or(PAGE_DEFAULT) {
            0 => Err(
                RpcError::new(RpcError::INVALID_PARAMS, "a page holds one entry at least")
                    .because(Reason::BadParams),
            ),
            n => Ok(Take::Page(n.min(PAGE_MOST) as usize)),
        }
    }
}

/// What a page holds: its entries, and the cursor of the last one when
/// more follow.
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

impl Take {
    /// How many entries to read for this take: one past a page, to tell
    /// whether more follow.
    pub fn reading(self) -> usize {
        match self {
            Take::Whole => usize::MAX,
            Take::Page(most) | Take::First(most) => most + 1,
        }
    }
}

/// Takes from `items`, those up to the cursor already passed over, what
/// `take` asks, making each entry with `make` only once it is taken (or
/// weighed): a page ends at its limit, or before the entry that would take
/// its entries past `PAGE_BYTES` (`Take::First`: half); `cursor` names an entry's place in the
/// list's order. The whole list is refused when it would not fit in one
/// reply, as the client asking could not read it.
pub fn take<L, T: Serialize, E>(
    take: Take,
    items: impl IntoIterator<Item = L>,
    mut make: impl FnMut(L) -> Result<T, E>,
    cursor: impl Fn(&T) -> String,
) -> Result<Page<T>, E>
where
    E: From<RpcError>,
{
    let (most, bytes) = match take {
        Take::Whole => (usize::MAX, MAX_LINE - (64 << 10)),
        Take::Page(most) => (most, PAGE_BYTES),
        Take::First(most) => (most, PAGE_BYTES / 2),
    };
    let mut page = Vec::new();
    let mut used = 0;
    for item in items {
        if page.len() == most {
            let next = page.last().map(&cursor);
            return Ok(Page { items: page, next });
        }
        let item = make(item)?;
        let size = serde_json::to_vec(&item).map_or(0, |json| json.len() + 1);
        if !page.is_empty() && used + size > bytes {
            if take == Take::Whole {
                return Err(RpcError::new(
                    RpcError::INVALID_PARAMS,
                    "the list is too long for one reply; it is read a page at a time, \
                     as clients from after paging do",
                )
                .because(Reason::NeedsPaging)
                .into());
            }
            let next = page.last().map(&cursor);
            return Ok(Page { items: page, next });
        }
        used += size;
        page.push(item);
    }
    Ok(Page {
        items: page,
        next: None,
    })
}

/// A cursor that is a path or other bytes, as lower-case hex.
pub fn bytes_cursor(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes a `bytes_cursor` names.
pub fn bytes_of(cursor: &str) -> Result<Vec<u8>, RpcError> {
    let digits = cursor.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return Err(bad_cursor());
    }
    digits
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .ok_or_else(bad_cursor)
        })
        .collect()
}

pub fn bad_cursor() -> RpcError {
    RpcError::new(
        RpcError::INVALID_PARAMS,
        "that is no cursor this list gave; read it again from the start",
    )
    .because(Reason::BadCursor)
}
