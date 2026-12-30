//! Unified diff generation — pure std, no external crates.

use std::collections::HashMap;

/// Produce a `diff -u`-style string between `old` and `new` for `path`.
/// Returns an empty string when `old == new`.
pub fn unified_diff(old: &str, new: &str, path: &str) -> String {
    if old == new {
        return String::new();
    }

    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();

    let lcs = compute_lcs(&old_lines, &new_lines);
    let hunks = build_hunks(&old_lines, &new_lines, &lcs);

    if hunks.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    out.push_str(&format!("--- {path}\n"));
    out.push_str(&format!("+++ {path}\n"));
    for hunk in &hunks {
        out.push_str(hunk);
    }
    out
}

/// An edit operation on the diff output.
#[derive(Debug, PartialEq)]
enum Op {
    Keep(usize, usize), // old_idx, new_idx
    Delete(usize),      // old_idx
    Insert(usize),      // new_idx
}

/// Most cells the full comparison table may have; larger stretches are first cut at the lines that
/// occur once on both sides.
const MAX_TABLE_CELLS: usize = 1 << 20;

/// The lines both sides share, as (old_idx, new_idx) pairs in order. What is equal at the start and
/// at the end is paired without a table, so an edit costs as much as the lines it touches, not
/// the square of the file.
fn compute_lcs(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    pair_range(old, new, (0, 0), &mut pairs);
    pairs
}

fn pair_range(
    old: &[&str],
    new: &[&str],
    (old_at, new_at): (usize, usize),
    pairs: &mut Vec<(usize, usize)>,
) {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    pairs.extend((0..head).map(|i| (old_at + i, new_at + i)));
    let (old, new) = (&old[head..], &new[head..]);
    let (old_at, new_at) = (old_at + head, new_at + head);
    let tail = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old_end, new_end) = (old.len() - tail, new.len() - tail);
    let (old_mid, new_mid) = (&old[..old_end], &new[..new_end]);
    if (old_mid.len() + 1).saturating_mul(new_mid.len() + 1) <= MAX_TABLE_CELLS {
        let table = table_lcs(old_mid, new_mid);
        pairs.extend(table.into_iter().map(|(i, j)| (old_at + i, new_at + j)));
    } else {
        // Without a line to cut at, the stretch counts as replaced.
        let anchors = unique_common_lines(old_mid, new_mid);
        if !anchors.is_empty() {
            let (mut i, mut j) = (0, 0);
            for (ai, aj) in anchors {
                pair_range(
                    &old_mid[i..ai],
                    &new_mid[j..aj],
                    (old_at + i, new_at + j),
                    pairs,
                );
                pairs.push((old_at + ai, new_at + aj));
                (i, j) = (ai + 1, aj + 1);
            }
            pair_range(
                &old_mid[i..],
                &new_mid[j..],
                (old_at + i, new_at + j),
                pairs,
            );
        }
    }
    pairs.extend((0..tail).map(|i| (old_at + old_end + i, new_at + new_end + i)));
}

/// The longest run, in order on both sides, of lines that occur exactly once in each.
fn unique_common_lines(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    let mut seen: HashMap<&str, (u32, u32, usize, usize)> = HashMap::new();
    for (i, line) in old.iter().enumerate() {
        let entry = seen.entry(line).or_default();
        (entry.0, entry.2) = (entry.0 + 1, i);
    }
    for (j, line) in new.iter().enumerate() {
        if let Some(entry) = seen.get_mut(line) {
            (entry.1, entry.3) = (entry.1 + 1, j);
        }
    }
    let mut both: Vec<(usize, usize)> = seen
        .into_values()
        .filter(|entry| entry.0 == 1 && entry.1 == 1)
        .map(|entry| (entry.2, entry.3))
        .collect();
    both.sort_unstable();
    // `ends[n]`: the entry that ends the best run of n + 1 lines; `before[k]`: the one before k.
    let mut ends: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = vec![None; both.len()];
    for k in 0..both.len() {
        let n = ends.partition_point(|&end| both[end].1 < both[k].1);
        before[k] = n.checked_sub(1).map(|n| ends[n]);
        if n == ends.len() {
            ends.push(k);
        } else {
            ends[n] = k;
        }
    }
    let mut run = Vec::new();
    let mut at = ends.last().copied();
    while let Some(k) = at {
        run.push(both[k]);
        at = before[k];
    }
    run.reverse();
    run
}

/// The longest common subsequence by the full table.
fn table_lcs(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    let m = old.len();
    let n = new.len();

    // dp[i][j] = LCS length for old[..i], new[..j]
    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in 1..=m {
        for j in 1..=n {
            if old[i - 1] == new[j - 1] {
                dp[i][j] = dp[i - 1][j - 1] + 1;
            } else {
                dp[i][j] = dp[i - 1][j].max(dp[i][j - 1]);
            }
        }
    }

    // Backtrack to collect the pairs.
    let mut pairs = Vec::new();
    let (mut i, mut j) = (m, n);
    while i > 0 && j > 0 {
        if old[i - 1] == new[j - 1] {
            pairs.push((i - 1, j - 1));
            i -= 1;
            j -= 1;
        } else if dp[i - 1][j] >= dp[i][j - 1] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    pairs.reverse();
    pairs
}

const CONTEXT: usize = 3;

/// Build hunk strings from the edit script derived from the LCS.
fn build_hunks(old: &[&str], new: &[&str], lcs: &[(usize, usize)]) -> Vec<String> {
    // Build the full edit script as Ops.
    let mut ops: Vec<Op> = Vec::new();
    let mut lcs_iter = lcs.iter().peekable();
    let (mut oi, mut ni) = (0usize, 0usize);

    while oi < old.len() || ni < new.len() {
        if let Some(&&(li, lj)) = lcs_iter.peek() {
            // Emit deletions before the next keep.
            while oi < li {
                ops.push(Op::Delete(oi));
                oi += 1;
            }
            // Emit insertions before the next keep.
            while ni < lj {
                ops.push(Op::Insert(ni));
                ni += 1;
            }
            // Emit the keep.
            ops.push(Op::Keep(oi, ni));
            oi += 1;
            ni += 1;
            lcs_iter.next();
        } else {
            // Tail deletions / insertions.
            while oi < old.len() {
                ops.push(Op::Delete(oi));
                oi += 1;
            }
            while ni < new.len() {
                ops.push(Op::Insert(ni));
                ni += 1;
            }
            break;
        }
    }

    // Identify changed op indices (delete or insert).
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| !matches!(op, Op::Keep(_, _)))
        .map(|(i, _)| i)
        .collect();

    if changed.is_empty() {
        return Vec::new();
    }

    // Group changed ops into hunk ranges (with CONTEXT lines around each change).
    let mut ranges: Vec<(usize, usize)> = Vec::new(); // (start, end) in ops index, inclusive
    for &ci in &changed {
        let start = ci.saturating_sub(CONTEXT);
        let end = (ci + CONTEXT).min(ops.len() - 1);
        if let Some(last) = ranges.last_mut() {
            if start <= last.1 + 1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        ranges.push((start, end));
    }

    // Render each range as a unified hunk.
    let mut hunks = Vec::new();
    for (hstart, hend) in ranges {
        // Compute old/new line numbers for the hunk header.
        let mut old_start = 1usize;
        let mut old_count = 0usize;
        let mut new_start = 1usize;
        let mut new_count = 0usize;
        let mut first_old = true;
        let mut first_new = true;

        for op in &ops[hstart..=hend] {
            match op {
                Op::Keep(oi, ni) => {
                    if first_old {
                        old_start = oi + 1;
                        first_old = false;
                    }
                    if first_new {
                        new_start = ni + 1;
                        first_new = false;
                    }
                    old_count += 1;
                    new_count += 1;
                }
                Op::Delete(oi) => {
                    if first_old {
                        old_start = oi + 1;
                        first_old = false;
                    }
                    old_count += 1;
                }
                Op::Insert(ni) => {
                    if first_new {
                        new_start = ni + 1;
                        first_new = false;
                    }
                    new_count += 1;
                }
            }
        }

        let mut hunk = format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@\n");
        for op in &ops[hstart..=hend] {
            match op {
                Op::Keep(oi, _) => hunk.push_str(&format!(" {}\n", old[*oi])),
                Op::Delete(oi) => hunk.push_str(&format!("-{}\n", old[*oi])),
                Op::Insert(ni) => hunk.push_str(&format!("+{}\n", new[*ni])),
            }
        }
        hunks.push(hunk);
    }

    hunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_when_identical() {
        assert_eq!(unified_diff("hello\n", "hello\n", "f.txt"), "");
    }

    #[test]
    fn single_line_change() {
        let old = "fn main() {\n    let x = 1;\n}\n";
        let new = "fn main() {\n    let x = 42;\n}\n";
        let d = unified_diff(old, new, "src/main.rs");
        assert!(d.contains("--- src/main.rs"), "missing --- header");
        assert!(d.contains("+++ src/main.rs"), "missing +++ header");
        assert!(d.contains("-    let x = 1;"), "missing deletion");
        assert!(d.contains("+    let x = 42;"), "missing insertion");
        assert!(d.contains(" fn main() {"), "missing context");
    }

    #[test]
    fn addition_only() {
        let old = "line1\n";
        let new = "line1\nnew_line\n";
        let d = unified_diff(old, new, "f.txt");
        assert!(d.contains("+new_line"));
        assert!(!d.contains("-line1"));
    }

    #[test]
    fn deletion_only() {
        let old = "line1\nline2\n";
        let new = "line1\n";
        let d = unified_diff(old, new, "f.txt");
        assert!(d.contains("-line2"), "missing deletion: {d}");
        // No inserted lines (the +++ header is OK, but no +line content).
        assert!(!d.contains("+line"), "unexpected insertion in: {d}");
    }

    #[test]
    fn completely_different() {
        let old = "aaa\n";
        let new = "bbb\n";
        let d = unified_diff(old, new, "f.txt");
        assert!(d.contains("-aaa"));
        assert!(d.contains("+bbb"));
    }

    #[test]
    fn empty_old_is_pure_insert() {
        let d = unified_diff("", "hello\n", "f.txt");
        assert!(d.contains("+hello"));
    }

    #[test]
    fn empty_new_is_pure_delete() {
        let d = unified_diff("hello\n", "", "f.txt");
        assert!(d.contains("-hello"));
    }

    fn numbered(lines: usize) -> Vec<String> {
        (0..lines).map(|i| format!("line {i}")).collect()
    }

    #[test]
    fn one_edit_in_a_very_long_file_is_one_small_hunk() {
        let old = numbered(200_000);
        let mut new = old.clone();
        new[100_000] = "changed".into();
        let diff = unified_diff(&old.join("\n"), &new.join("\n"), "f.txt");
        assert_eq!(diff.lines().count(), 2 + 1 + 6 + 2, "{diff}");
        assert!(diff.contains("-line 100000\n+changed\n"));
    }

    #[test]
    fn two_far_edits_in_a_long_file_keep_what_is_between_them() {
        let old = numbered(50_000);
        let mut new = old.clone();
        new[10] = "first".into();
        new.remove(40_000);
        let diff = unified_diff(&old.join("\n"), &new.join("\n"), "f.txt");
        assert_eq!(diff.matches("@@ -").count(), 2);
        assert!(diff.contains("-line 10\n+first\n") && diff.contains("-line 40000\n"));
        assert!(!diff.contains("line 20000"));
    }

    #[test]
    fn the_shared_lines_are_as_many_as_the_full_table_finds() {
        let mut state = 7u32;
        let mut next = |below: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) % below
        };
        for _ in 0..300 {
            let old: Vec<String> = (0..next(30)).map(|_| next(6).to_string()).collect();
            let new: Vec<String> = (0..next(30)).map(|_| next(6).to_string()).collect();
            let old: Vec<&str> = old.iter().map(String::as_str).collect();
            let new: Vec<&str> = new.iter().map(String::as_str).collect();
            let pairs = compute_lcs(&old, &new);
            assert_eq!(pairs.len(), table_lcs(&old, &new).len());
            assert!(pairs.iter().all(|&(i, j)| old[i] == new[j]));
            assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
        }
    }
}
