//! Line diff cut into hunks with a few lines of context, for the approve/reject view.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// ' ' same, '+' added, '-' removed, '@' start of a hunk
    pub kind: char,
    pub text: String,
    pub old: Option<usize>,
    pub new: Option<usize>,
}

fn split(s: &str) -> Vec<&str> {
    if s.is_empty() { vec![] } else { s.trim_end_matches(['\n', '\r']).split('\n').map(|l| l.trim_end_matches('\r')).collect() }
}

pub fn lines(old: &str, new: &str) -> Vec<Line> {
    const CONTEXT: usize = 3;
    let (a, b) = (split(old), split(new));
    // Cut the shared start and end first so the table stays small for ordinary edits.
    let first = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let last = a[first..].iter().rev().zip(b[first..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (n, m) = (a.len() - first - last, b.len() - first - last);

    let mut ops: Vec<(char, usize, usize)> = (0..first).map(|i| (' ', i, i)).collect();
    if n * m > 4_000_000 {
        ops.extend((0..n).map(|i| ('-', first + i, 0)));
        ops.extend((0..m).map(|j| ('+', 0, first + j)));
    } else {
        let w = m + 1;
        let mut t = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * w + j] = if a[first + i] == b[first + j] { t[(i + 1) * w + j + 1] + 1 } else { t[(i + 1) * w + j].max(t[i * w + j + 1]) };
            }
        }
        let (mut x, mut y) = (0, 0);
        while x < n || y < m {
            if x < n && y < m && a[first + x] == b[first + y] {
                ops.push((' ', first + x, first + y));
                x += 1;
                y += 1;
            } else if x < n && (y == m || t[(x + 1) * w + y] >= t[x * w + y + 1]) {
                ops.push(('-', first + x, 0));
                x += 1;
            } else {
                ops.push(('+', 0, first + y));
                y += 1;
            }
        }
    }
    ops.extend((0..last).map(|i| (' ', a.len() - last + i, b.len() - last + i)));

    let mut keep = vec![false; ops.len()];
    for i in 0..ops.len() {
        if ops[i].0 != ' ' {
            for k in &mut keep[i.saturating_sub(CONTEXT)..(i + CONTEXT + 1).min(ops.len())] {
                *k = true;
            }
        }
    }
    let mut out = vec![];
    let mut inside = false;
    for (&(k, i, j), &kept) in ops.iter().zip(&keep) {
        if !kept {
            inside = false;
            continue;
        }
        if !inside {
            let at = if k == '+' { j } else { i } + 1;
            out.push(Line { kind: '@', text: format!("line {at}"), old: None, new: None });
            inside = true;
        }
        out.push(match k {
            '-' => Line { kind: k, text: a[i].into(), old: Some(i + 1), new: None },
            '+' => Line { kind: k, text: b[j].into(), old: None, new: Some(j + 1) },
            _ => Line { kind: k, text: a[i].into(), old: Some(i + 1), new: Some(j + 1) },
        });
    }
    out
}

pub fn count(d: &[Line]) -> (usize, usize) {
    (d.iter().filter(|l| l.kind == '+').count(), d.iter().filter(|l| l.kind == '-').count())
}
