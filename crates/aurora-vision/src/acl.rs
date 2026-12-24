//! Conservative DACL policy for pinned machine-wide files and directories.
//! A full AccessCheck for just the caller would miss a *different* low-privilege
//! account, and a hosted administrator would always have write access. Instead
//! require a trusted owner and reject any applicable non-admin allow ACE that
//! confers potentially mutating rights, even if a deny ACE might limit it.
const READ_EXECUTE: u32 =
    0x80000000 | 0x20000000 | 0x00100000 | 0x00020000 | 0x01 | 0x08 | 0x20 | 0x80;
fn u16at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize)
}
fn u32at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn sid(s: &[u8]) -> Option<&[u8]> {
    if s.first() != Some(&1) {
        return None;
    }
    let count = *s.get(1)? as usize;
    if count > 15 {
        return None;
    }
    s.get(..8 + 4 * count)
}
fn trusted(s: &[u8]) -> bool {
    if s.get(2..8) != Some(&[0, 0, 0, 0, 0, 5][..]) {
        return false;
    }
    let Some(s) = sid(s) else { return false };
    let exact = |ids: &[u32]| {
        s.len() == 8 + ids.len() * 4
            && ids
                .iter()
                .enumerate()
                .all(|(i, id)| u32at(s, 8 + 4 * i) == Some(*id))
    };
    exact(&[18])
        || exact(&[32, 544])
        || exact(&[
            80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464,
        ])
}
/// Input is an OS-validated self-relative SECURITY_DESCRIPTOR; also bounds-check
/// offsets/ACEs independently. The volume root alone may allow unrelated sibling
/// creation; fixed existing components are pinned, and DELETE_CHILD is forbidden.
pub(crate) fn secure(sd: &[u8], volume: bool) -> bool {
    check(sd, volume).unwrap_or(false)
}
fn check(sd: &[u8], volume: bool) -> Option<bool> {
    if sd.len() < 20 || sd[0] != 1 || u16at(sd, 2)? & 0x8004 != 0x8004 {
        return Some(false);
    }
    let owner = u32at(sd, 4)? as usize;
    let dacl = u32at(sd, 16)? as usize;
    if owner < 20 || dacl < 20 || !trusted(sid(sd.get(owner..)?)?) {
        return Some(false);
    }
    let a = sd.get(dacl..)?;
    let a = a.get(..u16at(a, 2)?)?;
    if a.len() < 8 || !matches!(a[0], 2 | 4) {
        return Some(false);
    }
    let n = u16at(a, 4)?;
    let mut pos = 8;
    for _ in 0..n {
        let tail = a.get(pos..)?;
        let size = u16at(tail, 2)?;
        if size < 4 || size % 4 != 0 {
            return Some(false);
        }
        let e = tail.get(..size)?;
        pos += size;
        if e[1] & 8 != 0 {
            continue;
        } // inherit-only does not apply to this object
        if !matches!(e[0], 0 | 1) {
            return Some(false);
        } // unknown/callback/object ACE: no inference
        let mask = u32at(e, 4)?;
        let who = sid(e.get(8..)?)?;
        if 8 + who.len() != size {
            return Some(false);
        }
        if e[0] == 1 {
            continue;
        } // ignores restrictions; cannot incorrectly grant access
        let safe = READ_EXECUTE | if volume { 0x02 | 0x04 } else { 0 };
        if mask & !safe != 0 && !trusted(who) {
            return Some(false);
        }
    }
    Some(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn s(auth: u8, ids: &[u32]) -> Vec<u8> {
        let mut b = vec![1, ids.len() as u8, 0, 0, 0, 0, 0, auth];
        for v in ids {
            b.extend(v.to_le_bytes())
        }
        b
    }
    fn ace(ty: u8, flags: u8, m: u32, s: &[u8]) -> Vec<u8> {
        let mut b = vec![ty, flags];
        b.extend(((8 + s.len()) as u16).to_le_bytes());
        b.extend(m.to_le_bytes());
        b.extend(s);
        b
    }
    fn desc(owner: &[u8], ac: &[Vec<u8>]) -> Vec<u8> {
        let mut b = vec![1, 0, 4, 128];
        b.extend(20u32.to_le_bytes());
        b.extend([0; 8]);
        b.extend(((20 + owner.len()) as u32).to_le_bytes());
        b.extend(owner);
        b.extend([2, 0]);
        b.extend(((8 + ac.iter().map(Vec::len).sum::<usize>()) as u16).to_le_bytes());
        b.extend((ac.len() as u16).to_le_bytes());
        b.extend([0; 2]);
        for a in ac {
            b.extend(a)
        }
        b
    }
    #[test]
    fn correct_trusted_owner_and_grants() {
        let a = s(5, &[32, 544]);
        let everyone = s(1, &[0]);
        let ti = s(
            5,
            &[
                80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464,
            ],
        );
        for owner in [&a, &s(5, &[18]), &ti] {
            assert!(secure(
                &desc(
                    owner,
                    &[ace(0, 0, 0x1f01ff, &a), ace(0, 0, READ_EXECUTE, &everyone)]
                ),
                false
            ))
        }
        assert!(!secure(&desc(&s(5, &[21, 1001]), &[]), false));
        assert!(secure(&desc(&a, &[ace(0, 8, 0x1f01ff, &everyone)]), false));
    }
    #[test]
    fn reject_mutable_object_even_when_caller_is_admin() {
        let a = s(5, &[32, 544]);
        let u = s(5, &[11]);
        for m in [
            2, 4, 16, 64, 256, 0x10000, 0x40000, 0x80000, 0x40000000, 0x10000000,
        ] {
            assert!(!secure(&desc(&a, &[ace(0, 0, m, &u)]), false), "{m:x}")
        }
        assert!(secure(&desc(&a, &[ace(0, 0, 4, &u)]), true));
        assert!(!secure(&desc(&a, &[ace(0, 0, 64, &u)]), true));
        assert!(!secure(
            &desc(&a, &[ace(1, 0, 2, &u), ace(0, 0, 2, &u)]),
            false
        ));
    }
    #[test]
    fn malformed_or_unsupported_policy_is_denied() {
        let a = s(5, &[32, 544]);
        let good = desc(&a, &[ace(0, 0, 1, &a)]);
        for n in 0..good.len() {
            assert!(!secure(&good[..n], false))
        }
        for offset in [2, 4, 16] {
            let mut d = good.clone();
            d[offset] = 0;
            assert!(!secure(&d, false))
        }
        assert!(!secure(&desc(&a, &[ace(5, 0, 1, &a)]), false));
    }
}
