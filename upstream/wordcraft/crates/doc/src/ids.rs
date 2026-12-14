//! office overlay (wordcraft/0170): where new ids come from. Outside a co-editing room (the default) a new comment, part,
//! list or revision id is one past the largest in use, as before. In a room every member allocates from its own range
//! `space << 21 .. (space + 1) << 21` (`space` 1..=1023, so every id stays a positive 32-bit decimal, as OOXML `w:id`
//! needs), so two members adding a comment at the same time never pick the same id. The engine sets the space around each
//! command of a session in a room ([`with_space`]); it is per thread and never part of the document.
use std::cell::Cell;

/// Bits of an id below the member's space.
pub const SPACE_BITS: u32 = 21;
/// The largest space: `(MAX_SPACE + 1) << SPACE_BITS` is `2^31`.
pub const MAX_SPACE: u32 = (1 << (31 - SPACE_BITS)) - 1;

thread_local! {
    static SPACE: Cell<u32> = const { Cell::new(0) };
}

/// The current space (0 = none).
pub fn space() -> u32 {
    SPACE.with(Cell::get)
}

/// Run `f` with new ids taken from `space` (0 = none; above [`MAX_SPACE`] counts as none); the previous space comes back after.
pub fn with_space<T>(space: u32, f: impl FnOnce() -> T) -> T {
    let before = set_space(space);
    let out = f();
    set_space(before);
    out
}

/// Set the space (0 = none; above [`MAX_SPACE`] counts as none) and return the one before.
pub fn set_space(space: u32) -> u32 {
    SPACE.with(|c| c.replace(if space > MAX_SPACE { 0 } else { space }))
}

/// A free id at least `min` in `space`'s range: one past the largest used there, else the lowest free one in it.
pub(crate) fn free_in(space: u32, used: impl Iterator<Item = u32>, min: u32) -> Option<u32> {
    let lo = (space << SPACE_BITS).max(min);
    let hi = (space << SPACE_BITS) | ((1 << SPACE_BITS) - 1);
    if lo > hi {
        return None;
    }
    let mut ids: Vec<u32> = used.filter(|&i| i >= lo && i <= hi).collect();
    match ids.iter().max() {
        None => return Some(lo),
        Some(&m) if m < hi => return Some(m + 1),
        Some(_) => {}
    }
    ids.sort_unstable();
    ids.dedup();
    let mut want = lo;
    for i in ids {
        if i > want {
            break;
        }
        want = want.checked_add(1)?;
    }
    (want <= hi).then_some(want)
}

/// A name prefix for keys a room member makes (media names): empty outside a room.
pub fn key_prefix() -> String {
    match space() {
        0 => String::new(),
        s => format!("c{s}-"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_member_takes_ids_from_its_own_range() {
        assert_eq!(space(), 0);
        assert_eq!(crate::free_id(Some(7), [3, 7].into_iter(), 1), Some(8), "outside a room: one past the largest");
        with_space(2, || {
            assert_eq!(crate::free_id(Some(7), [3, 7].into_iter(), 1), Some(2 << SPACE_BITS));
            let mine = (2 << SPACE_BITS) + 4;
            assert_eq!(
                crate::free_id(Some((3 << SPACE_BITS) + 9), [7, mine, (3 << SPACE_BITS) + 9].into_iter(), 1),
                Some(mine + 1),
                "other members' ids are not in the way"
            );
            assert_eq!(key_prefix(), "c2-");
            with_space(MAX_SPACE + 1, || assert_eq!(space(), 0));
            assert_eq!(space(), 2);
        });
        assert_eq!(space(), 0);
        let top = (MAX_SPACE << SPACE_BITS) | ((1 << SPACE_BITS) - 1);
        assert!(top <= i32::MAX as u32, "every id is a positive 32-bit decimal");
        assert_eq!(free_in(MAX_SPACE, [top].into_iter(), 0), Some(MAX_SPACE << SPACE_BITS), "a full range reuses a gap");
        assert_eq!(free_in(1, 1 << SPACE_BITS..2 << SPACE_BITS, 0), None, "a range with no gap gives none");
    }
}
