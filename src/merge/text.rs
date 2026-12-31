const MAX_LCS_CELLS: usize = 250_000;

/// None means byte content cannot be safely merged as text. Keep the
/// original bytes in the caller's provisional index in that case.
pub(crate) fn merge(
    base: &[u8],
    ours: &[u8],
    theirs: &[u8],
    left: &str,
    right: &str,
) -> Option<(String, bool)> {
    if [base, ours, theirs].iter().any(|v| v.contains(&0)) {
        return None;
    }
    Some(merge_three_way_text(
        std::str::from_utf8(base).ok()?,
        std::str::from_utf8(ours).ok()?,
        std::str::from_utf8(theirs).ok()?,
        left,
        right,
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiffEdit {
    base_start: usize,
    base_end: usize,
    replacement: Vec<String>,
}

/// Three-way line-level merge using LCS hunks relative to `base`.
/// Non-overlapping changes merge cleanly; overlapping/conflicting hunks emit
/// `<<<<<<<` / `=======` / `>>>>>>>` conflict markers.
fn merge_three_way_text(
    base: &str,
    ours: &str,
    theirs: &str,
    ours_label: &str,
    theirs_label: &str,
) -> (String, bool) {
    let base_lines = split_lines(base);
    let ours_lines = split_lines(ours);
    let theirs_lines = split_lines(theirs);

    let ours_edits = diff_edits(&base_lines, &ours_lines);
    let theirs_edits = diff_edits(&base_lines, &theirs_lines);

    let mut out: Vec<String> = Vec::new();
    let mut has_conflict = false;
    let mut base_pos = 0usize;
    let (mut i, mut j) = (0usize, 0usize);

    while i < ours_edits.len() || j < theirs_edits.len() {
        let take_ours_only = match (ours_edits.get(i), theirs_edits.get(j)) {
            (Some(oe), Some(te)) => {
                oe.base_end <= te.base_start && !edits_overlap(oe.base_start, oe.base_end, te)
            }
            (Some(_), None) => true,
            _ => false,
        };
        if take_ours_only {
            let oe = &ours_edits[i];
            out.extend(base_lines[base_pos..oe.base_start].iter().cloned());
            out.extend(oe.replacement.iter().cloned());
            base_pos = oe.base_end;
            i += 1;
            continue;
        }

        let take_theirs_only = match (ours_edits.get(i), theirs_edits.get(j)) {
            (Some(oe), Some(te)) => {
                te.base_end <= oe.base_start && !edits_overlap(te.base_start, te.base_end, oe)
            }
            (None, Some(_)) => true,
            _ => false,
        };
        if take_theirs_only {
            let te = &theirs_edits[j];
            out.extend(base_lines[base_pos..te.base_start].iter().cloned());
            out.extend(te.replacement.iter().cloned());
            base_pos = te.base_end;
            j += 1;
            continue;
        }

        let mut cluster_start = usize::MAX;
        let mut cluster_end = 0usize;
        if let Some(oe) = ours_edits.get(i) {
            cluster_start = cluster_start.min(oe.base_start);
            cluster_end = cluster_end.max(oe.base_end);
        }
        if let Some(te) = theirs_edits.get(j) {
            cluster_start = cluster_start.min(te.base_start);
            cluster_end = cluster_end.max(te.base_end);
        }

        let i_start = i;
        let j_start = j;
        loop {
            let mut grew = false;
            while i < ours_edits.len() && edits_overlap(cluster_start, cluster_end, &ours_edits[i])
            {
                cluster_start = cluster_start.min(ours_edits[i].base_start);
                cluster_end = cluster_end.max(ours_edits[i].base_end);
                i += 1;
                grew = true;
            }
            while j < theirs_edits.len()
                && edits_overlap(cluster_start, cluster_end, &theirs_edits[j])
            {
                cluster_start = cluster_start.min(theirs_edits[j].base_start);
                cluster_end = cluster_end.max(theirs_edits[j].base_end);
                j += 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }

        out.extend(base_lines[base_pos..cluster_start].iter().cloned());

        let ours_chunk = render_cluster(
            &base_lines,
            cluster_start,
            cluster_end,
            &ours_edits[i_start..i],
        );
        let theirs_chunk = render_cluster(
            &base_lines,
            cluster_start,
            cluster_end,
            &theirs_edits[j_start..j],
        );

        if ours_chunk == theirs_chunk {
            out.extend(ours_chunk);
        } else {
            has_conflict = true;
            out.push(format!("<<<<<<< {ours_label}\n"));
            out.extend(ours_chunk);
            if out.last().is_some_and(|s| !s.ends_with('\n')) {
                out.push("\n".into());
            }
            out.push("=======\n".to_string());
            out.extend(theirs_chunk);
            if out.last().is_some_and(|s| !s.ends_with('\n')) {
                out.push("\n".into());
            }
            out.push(format!(">>>>>>> {theirs_label}\n"));
        }

        base_pos = cluster_end;
    }

    out.extend(base_lines[base_pos..].iter().cloned());

    (out.concat(), has_conflict)
}

fn edits_overlap(cluster_start: usize, cluster_end: usize, edit: &DiffEdit) -> bool {
    // Replacement intervals are half-open. Treat insertions at a shared
    // boundary conservatively because their relative order is ambiguous.
    if cluster_start == cluster_end || edit.base_start == edit.base_end {
        return edit.base_start <= cluster_end && edit.base_end >= cluster_start;
    }
    edit.base_start < cluster_end && edit.base_end > cluster_start
}

fn render_cluster(
    base_lines: &[String],
    cluster_start: usize,
    cluster_end: usize,
    edits: &[DiffEdit],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = cluster_start;
    for edit in edits {
        if edit.base_start > pos {
            out.extend(base_lines[pos..edit.base_start].iter().cloned());
        }
        out.extend(edit.replacement.iter().cloned());
        pos = edit.base_end;
    }
    if pos < cluster_end {
        out.extend(base_lines[pos..cluster_end].iter().cloned());
    }
    out
}

fn split_lines(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_string).collect()
}

fn diff_edits(base: &[String], target: &[String]) -> Vec<DiffEdit> {
    let matches = align_lines(base, target);
    let mut edits = Vec::new();
    let (mut b_pos, mut t_pos) = (0usize, 0usize);

    for (mb, mt) in matches {
        if b_pos < mb || t_pos < mt {
            edits.push(DiffEdit {
                base_start: b_pos,
                base_end: mb,
                replacement: target[t_pos..mt].to_vec(),
            });
        }
        b_pos = mb + 1;
        t_pos = mt + 1;
    }

    if b_pos < base.len() || t_pos < target.len() {
        edits.push(DiffEdit {
            base_start: b_pos,
            base_end: base.len(),
            replacement: target[t_pos..].to_vec(),
        });
    }

    edits
}

fn align_lines(old_lines: &[String], new_lines: &[String]) -> Vec<(usize, usize)> {
    let old_len = old_lines.len();
    let new_len = new_lines.len();

    let mut prefix = 0usize;
    while prefix < old_len && prefix < new_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while prefix + suffix < old_len
        && prefix + suffix < new_len
        && old_lines[old_len - 1 - suffix] == new_lines[new_len - 1 - suffix]
    {
        suffix += 1;
    }

    let mut matches = Vec::with_capacity(prefix + suffix);
    for i in 0..prefix {
        matches.push((i, i));
    }

    let old_mid_end = old_len - suffix;
    let new_mid_end = new_len - suffix;
    let old_mid = &old_lines[prefix..old_mid_end];
    let new_mid = &new_lines[prefix..new_mid_end];

    if !old_mid.is_empty() && !new_mid.is_empty() {
        if old_mid.len().saturating_mul(new_mid.len()) <= MAX_LCS_CELLS {
            let n = old_mid.len();
            let m = new_mid.len();
            let mut dp = vec![vec![0usize; m + 1]; n + 1];
            for i in (0..n).rev() {
                for j in (0..m).rev() {
                    dp[i][j] = if old_mid[i] == new_mid[j] {
                        1 + dp[i + 1][j + 1]
                    } else {
                        dp[i + 1][j].max(dp[i][j + 1])
                    };
                }
            }

            let (mut i, mut j) = (0usize, 0usize);
            while i < n && j < m {
                if old_mid[i] == new_mid[j] {
                    matches.push((prefix + i, prefix + j));
                    i += 1;
                    j += 1;
                } else if dp[i + 1][j] >= dp[i][j + 1] {
                    i += 1;
                } else {
                    j += 1;
                }
            }
        } else {
            let mut old_cursor = 0usize;
            for (j, new_line) in new_mid.iter().enumerate() {
                if let Some(rel_i) = old_mid[old_cursor..].iter().position(|l| l == new_line) {
                    let i = old_cursor + rel_i;
                    matches.push((prefix + i, prefix + j));
                    old_cursor = i + 1;
                }
            }
        }
    }

    for k in 0..suffix {
        matches.push((old_mid_end + k, new_mid_end + k));
    }

    matches
}
