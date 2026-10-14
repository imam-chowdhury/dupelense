//! Visual similarity grouping. Never produces "exact" results.
//!
//! Candidate search: BK-tree over 64-bit difference hashes (exact within the Hamming radius, so the only
//! recall loss is the hash itself), queried once per rotation. Each candidate pair is then verified by
//! correlation of 16x16 gray signatures to cut hash false positives. Groups are connected components
//! of verified pairs, so chains (A~B, B~C) can merge; `max_distance` is reported per group.

use crate::imaging::{correlation, rotate_square, SIG_SIDE};
use crate::{CancelToken, Result, SimilarityConfig};
use rayon::prelude::*;
use std::collections::HashMap;

pub const MIN_CORRELATION: f32 = 0.80;

#[derive(Clone)]
pub struct Item {
    pub id: i64,
    pub dhash: [u64; 4],
    pub sig: Vec<u8>,
}

struct Node {
    hash: u64,
    members: Vec<u32>,
    children: Vec<(u8, u32)>,
}

pub struct BkTree {
    nodes: Vec<Node>,
}

#[inline]
pub fn hamming(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

impl BkTree {
    pub fn build(items: &[Item]) -> Self {
        let mut t = BkTree { nodes: Vec::with_capacity(items.len() / 2 + 1) };
        for (i, it) in items.iter().enumerate() {
            t.insert(it.dhash[0], i as u32);
        }
        t
    }

    fn insert(&mut self, hash: u64, member: u32) {
        if self.nodes.is_empty() {
            self.nodes.push(Node { hash, members: vec![member], children: vec![] });
            return;
        }
        let mut cur = 0usize;
        loop {
            let d = hamming(self.nodes[cur].hash, hash) as u8;
            if d == 0 {
                self.nodes[cur].members.push(member);
                return;
            }
            if let Some(&(_, child)) = self.nodes[cur].children.iter().find(|(cd, _)| *cd == d) {
                cur = child as usize;
            } else {
                let idx = self.nodes.len() as u32;
                self.nodes.push(Node { hash, members: vec![member], children: vec![] });
                self.nodes[cur].children.push((d, idx));
                return;
            }
        }
    }

    pub fn query(&self, hash: u64, radius: u32, mut hit: impl FnMut(u32, u32)) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = vec![0usize];
        while let Some(n) = stack.pop() {
            let node = &self.nodes[n];
            let d = hamming(node.hash, hash);
            if d <= radius {
                for &m in &node.members {
                    hit(m, d);
                }
            }
            let lo = d.saturating_sub(radius);
            let hi = d + radius;
            for &(cd, child) in &node.children {
                let cd = cd as u32;
                if cd >= lo && cd <= hi {
                    stack.push(child as usize);
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub a: u32,
    pub b: u32,
    pub distance: u32,
}

struct Dsu(Vec<u32>);
impl Dsu {
    fn new(n: usize) -> Self {
        Dsu((0..n as u32).collect())
    }
    fn find(&mut self, x: u32) -> u32 {
        let mut r = x;
        while self.0[r as usize] != r {
            r = self.0[r as usize];
        }
        let mut c = x;
        while self.0[c as usize] != r {
            let n = self.0[c as usize];
            self.0[c as usize] = r;
            c = n;
        }
        r
    }
    fn union(&mut self, a: u32, b: u32) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.0[rb as usize] = ra;
        }
    }
}

#[derive(Debug, Clone)]
pub struct Group {
    pub members: Vec<u32>,
    pub max_distance: u32,
    /// Distance of each member to `members[0]` (min over allowed rotations); `None` if not directly measured.
    pub distance_to_leader: Vec<u32>,
}

pub fn edges_for(items: &[Item], tree: &BkTree, cfg: &SimilarityConfig, range: std::ops::Range<usize>) -> Vec<Edge> {
    let rotations = if cfg.rotation_invariant { 4 } else { 1 };
    let mut edges = vec![];
    for i in range {
        let it = &items[i];
        for r in 0..rotations {
            // rot_r(i) should resemble j  <=>  dhash[r] of i is near dhash[0] of j
            let rotated_sig = rotate_square(&it.sig, SIG_SIDE, r);
            tree.query(it.dhash[r], cfg.threshold, |j, d| {
                let j_us = j as usize;
                if j_us == i || (r == 0 && j_us < i) {
                    return;
                }
                let other = &items[j_us];
                if correlation(&rotated_sig, &other.sig) >= MIN_CORRELATION {
                    edges.push(Edge { a: i as u32, b: j, distance: d });
                }
            });
        }
    }
    edges
}

pub fn find_groups(items: &[Item], cfg: &SimilarityConfig, cancel: &CancelToken, mut progress: impl FnMut(u64, u64)) -> Result<Vec<Group>> {
    let tree = BkTree::build(items);
    let n = items.len();
    let chunk = 512usize;
    let mut all_edges: Vec<Edge> = vec![];
    let mut start = 0usize;
    while start < n {
        cancel.check()?;
        let end = (start + chunk * rayon::current_num_threads()).min(n);
        let ranges: Vec<_> = (start..end).step_by(chunk).map(|s| s..(s + chunk).min(end)).collect();
        let mut part: Vec<Vec<Edge>> = ranges.into_par_iter().map(|r| edges_for(items, &tree, cfg, r)).collect();
        for p in part.drain(..) {
            all_edges.extend(p);
        }
        start = end;
        progress(start as u64, n as u64);
    }
    let mut dsu = Dsu::new(n);
    for e in &all_edges {
        dsu.union(e.a, e.b);
    }
    let mut by_root: HashMap<u32, Vec<u32>> = HashMap::new();
    for i in 0..n as u32 {
        if all_edges.is_empty() {
            break;
        }
        let r = dsu.find(i);
        by_root.entry(r).or_default().push(i);
    }
    let mut max_edge: HashMap<u32, u32> = HashMap::new();
    for e in &all_edges {
        let r = dsu.find(e.a);
        let m = max_edge.entry(r).or_insert(0);
        *m = (*m).max(e.distance);
    }
    let mut groups: Vec<Group> = by_root
        .into_iter()
        .filter(|(_, m)| m.len() > 1)
        .map(|(root, members)| {
            let leader = members[0] as usize;
            let dist = members
                .iter()
                .map(|&m| {
                    let o = &items[m as usize];
                    (0..4).map(|r| hamming(items[leader].dhash[r], o.dhash[0])).min().unwrap_or(0)
                })
                .collect();
            Group { members, max_distance: *max_edge.get(&root).unwrap_or(&0), distance_to_leader: dist }
        })
        .collect();
    groups.sort_by(|a, b| b.members.len().cmp(&a.members.len()).then(a.members[0].cmp(&b.members[0])));
    Ok(groups)
}
