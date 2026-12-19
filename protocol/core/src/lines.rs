//! Lines inside a key: which lines of a symbol a body edit changed, so two
//! edits to different lines of one function commute (SPEC §5.3).
//!
//! An edit's `public.hunks` is `[[start, end, len], ...]`: in its base, the
//! symbol's lines `start..end` (0-based, end exclusive, from the symbol's
//! first line) became `len` lines. Sorted, none touching another. Names and
//! counts only: the server still never sees a line of code.
//!
//! Two edits are apart when no hunk of one touches a hunk of the other.
//! Touching includes adjacency (one ends where the other starts): a
//! three-way merge (git's) cannot keep both sides of adjacent changes, so
//! neither can the server.

use serde_json::{Map, Value};

use crate::store::KeyState;

/// `(start, end, len)`: base lines `start..end` became `len` lines.
pub type Hunk = (u64, u64, u64);

/// Edits with more hunks than this say nothing about lines: the server
/// treats them as whole-body edits.
pub const MAX_HUNKS: usize = 64;

/// The hunks an op's `public` names, if they are well formed.
pub fn hunks_of(public: &Map<String, Value>) -> Option<Vec<Hunk>> {
    let list = public.get("hunks")?.as_array()?;
    if list.is_empty() || list.len() > MAX_HUNKS {
        return None;
    }
    let mut out: Vec<Hunk> = Vec::with_capacity(list.len());
    for h in list {
        let h = h.as_array()?;
        let (start, end, len) = (h.first()?.as_u64()?, h.get(1)?.as_u64()?, h.get(2)?.as_u64()?);
        if end < start || out.last().is_some_and(|p| p.1 >= start) {
            return None;
        }
        out.push((start, end, len));
    }
    Some(out)
}

pub fn to_value(hunks: &[Hunk]) -> Value {
    Value::Array(hunks.iter().map(|h| serde_json::json!([h.0, h.1, h.2])).collect())
}

fn touch(a: &Hunk, b: &Hunk) -> bool {
    a.0 <= b.1 && b.0 <= a.1
}

/// Whether any hunk of `a` touches any of `b` (both on one version).
pub fn touching(a: &[Hunk], b: &[Hunk]) -> bool {
    a.iter().any(|x| b.iter().any(|y| touch(x, y)))
}

/// `mine`, written on the version `theirs` was written on, moved onto the
/// version after `theirs`: shifted by the lines `theirs` added or took away
/// above each hunk. `None` when they touch.
pub fn over(mine: &[Hunk], theirs: &[Hunk]) -> Option<Vec<Hunk>> {
    if touching(mine, theirs) {
        return None;
    }
    Some(
        mine.iter()
            .map(|m| {
                let shift: i64 = theirs.iter().filter(|t| t.1 <= m.0).map(|t| t.2 as i64 - (t.1 - t.0) as i64).sum();
                let at = |x: u64| (x as i64 + shift).max(0) as u64;
                (at(m.0), at(m.1), m.2)
            })
            .collect(),
    )
}

/// The lines an edit wrote, on the version it made: each hunk as the
/// `len` lines it became.
pub fn written(hunks: &[Hunk]) -> Vec<Hunk> {
    let mut shift: i64 = 0;
    hunks
        .iter()
        .map(|h| {
            let start = (h.0 as i64 + shift).max(0) as u64;
            shift += h.2 as i64 - (h.1 - h.0) as i64;
            (start, start + h.2, h.2)
        })
        .collect()
}

/// `mine`, on version `from` of `st`, moved onto version `to` through every
/// op between. `None` when an op between touches them or says nothing about
/// its lines; a rename or move keeps every line where it was.
pub fn carry(st: &KeyState, mine: &[Hunk], from: u64, to: u64) -> Option<Vec<Hunk>> {
    let mut mine = mine.to_vec();
    for e in st.history.iter().filter(|e| e.version > from && e.version <= to) {
        if e.moved_to.is_some() || e.arrived_from.is_some() {
            continue;
        }
        mine = over(&mine, &hunks_of(&e.public)?)?;
    }
    Some(mine)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hunks_are_read_only_when_well_formed() {
        let p = |v: Value| json!({"hunks": v}).as_object().cloned().unwrap();
        assert_eq!(hunks_of(&p(json!([[1, 2, 1], [5, 5, 2]]))), Some(vec![(1, 2, 1), (5, 5, 2)]));
        for bad in [json!([]), json!([[2, 1, 0]]), json!([[1, 3, 1], [3, 4, 1]]), json!([[1, 2]]), json!("x")] {
            assert_eq!(hunks_of(&p(bad.clone())), None, "{bad}");
        }
    }

    #[test]
    fn edits_apart_move_past_each_other_and_adjacent_ones_touch() {
        // theirs: line 1 became 3 lines; mine: line 6
        assert_eq!(over(&[(6, 7, 1)], &[(1, 2, 3)]), Some(vec![(8, 9, 1)]));
        // below mine, theirs moves nothing
        assert_eq!(over(&[(1, 2, 1)], &[(6, 7, 0)]), Some(vec![(1, 2, 1)]));
        assert_eq!(over(&[(2, 3, 1)], &[(3, 4, 1)]), None, "adjacent");
        assert_eq!(over(&[(2, 2, 1)], &[(2, 3, 1)]), None, "an insert at their line");
        assert_eq!(written(&[(1, 2, 3), (6, 7, 0)]), vec![(1, 4, 3), (8, 8, 0)]);
    }
}
