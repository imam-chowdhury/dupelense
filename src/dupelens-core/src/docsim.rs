//! Matching documents by their words: "the same document, saved or edited differently".
//!
//! A document's text is cut into words (letters and digits of any script, case ignored), the words into overlapping groups of
//! `SHINGLE` words, and those groups are summarised by a MinHash signature of `SIG_LEN` numbers. Two signatures agree in about the
//! same fraction of positions as the two documents share word groups, so comparing signatures estimates how much of the text is
//! the same (the estimate is within a few percent). Candidate pairs come from banding the signatures (locality-sensitive hashing),
//! so thousands of documents are compared without looking at every pair.
//!
//! Documents with fewer than `MIN_WORDS` words are not matched: too little text to tell similar from merely short.

use crate::{CancelToken, Error, Result};
use std::collections::{HashMap, HashSet};

/// Version of the fingerprinting; changing anything below must change this so stored fingerprints are recomputed.
pub const ANALYSIS_VERSION: &str = "doc1";
pub const SIG_LEN: usize = 128;
pub const MIN_WORDS: usize = 30;
pub const SHINGLE: usize = 3;
const BAND_ROWS: usize = 4;
/// Buckets bigger than this (boilerplate shared by very many documents) are only compared inside slices of this size.
const BUCKET_CAP: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocPrint {
    pub words: u32,
    pub sig: Vec<u32>,
    /// Fingerprint of the normalised word sequence: equal means the text is the same word for word.
    pub text_hash: [u8; 16],
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn params() -> &'static [(u64, u64); SIG_LEN] {
    use std::sync::OnceLock;
    static P: OnceLock<[(u64, u64); SIG_LEN]> = OnceLock::new();
    P.get_or_init(|| {
        let mut a = [(0u64, 0u64); SIG_LEN];
        for (i, p) in a.iter_mut().enumerate() {
            *p = (splitmix(i as u64 * 2 + 1), splitmix(i as u64 * 2 + 2) | 1);
        }
        a
    })
}

/// Words of a text: runs of letters/digits, lower-cased, as 64-bit hashes (plus a hash of the whole normalised sequence).
fn word_hashes(text: &str) -> (Vec<u64>, [u8; 16]) {
    let mut words: Vec<u64> = vec![];
    let mut seq = blake3::Hasher::new();
    let mut cur: Vec<u8> = Vec::with_capacity(32);
    let flush = |cur: &mut Vec<u8>, words: &mut Vec<u64>, seq: &mut blake3::Hasher| {
        if cur.is_empty() {
            return;
        }
        let mut h = 0xcbf2_9ce4_8422_2325u64; // FNV-1a
        for &b in cur.iter() {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01B3);
        }
        words.push(h);
        seq.update(cur);
        seq.update(b" ");
        cur.clear();
    };
    let mut buf = [0u8; 4];
    for c in text.chars() {
        if c.is_alphanumeric() {
            for l in c.to_lowercase() {
                cur.extend_from_slice(l.encode_utf8(&mut buf).as_bytes());
            }
        } else {
            flush(&mut cur, &mut words, &mut seq);
        }
    }
    flush(&mut cur, &mut words, &mut seq);
    let full = seq.finalize();
    let mut th = [0u8; 16];
    th.copy_from_slice(&full.as_bytes()[..16]);
    (words, th)
}

/// Fingerprint of a text, or `None` when it has too few words to be matched.
pub fn fingerprint(text: &str) -> Option<DocPrint> {
    let (words, text_hash) = word_hashes(text);
    if words.len() < MIN_WORDS {
        return None;
    }
    let p = params();
    let mut sig = vec![u32::MAX; SIG_LEN];
    for w in words.windows(SHINGLE) {
        let mut h = 0u64;
        for &x in w {
            h = (h ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            h ^= h >> 32;
        }
        for (s, &(seed, odd)) in sig.iter_mut().zip(p.iter()) {
            let v = ((h ^ seed).wrapping_mul(odd) >> 32) as u32;
            if v < *s {
                *s = v;
            }
        }
    }
    Some(DocPrint { words: words.len() as u32, sig, text_hash })
}

/// Estimated share of word groups the two documents have in common, 0.0 - 1.0.
pub fn similarity(a: &DocPrint, b: &DocPrint) -> f32 {
    if a.text_hash == b.text_hash {
        return 1.0;
    }
    let same = a.sig.iter().zip(&b.sig).filter(|(x, y)| x == y).count();
    same as f32 / SIG_LEN as f32
}

pub struct DocItem {
    pub id: i64,
    pub print: DocPrint,
}

#[derive(Debug)]
pub struct DocGroup {
    /// Indexes into the input slice.
    pub members: Vec<usize>,
    /// The weakest link inside the group, in percent (members are joined through neighbours that are at least this similar).
    pub min_percent: u8,
}

struct Dsu {
    parent: Vec<usize>,
}

impl Dsu {
    fn find(&mut self, x: usize) -> usize {
        let mut r = x;
        while self.parent[r] != r {
            r = self.parent[r];
        }
        let mut c = x;
        while self.parent[c] != r {
            let n = self.parent[c];
            self.parent[c] = r;
            c = n;
        }
        r
    }
    fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[rb.max(ra)] = ra.min(rb);
        }
    }
}

/// Groups of documents that are at least `min_percent` similar (through chains of such pairs).
pub fn find_groups(items: &[DocItem], min_percent: u8, cancel: &CancelToken) -> Result<Vec<DocGroup>> {
    let n = items.len();
    let threshold = min_percent as f32 / 100.0;
    let mut dsu = Dsu { parent: (0..n).collect() };
    let mut edges: Vec<(usize, usize, f32)> = vec![];
    let mut seen: HashSet<u64> = HashSet::new();
    let mut check = |a: usize, b: usize, dsu: &mut Dsu, edges: &mut Vec<(usize, usize, f32)>| {
        let key = (a.min(b) as u64) << 32 | a.max(b) as u64;
        if !seen.insert(key) {
            return;
        }
        let s = similarity(&items[a].print, &items[b].print);
        if s >= threshold {
            dsu.union(a, b);
            edges.push((a, b, s));
        }
    };
    // identical text first (cheap, exact)
    let mut by_text: HashMap<[u8; 16], usize> = HashMap::new();
    for (i, it) in items.iter().enumerate() {
        match by_text.get(&it.print.text_hash) {
            Some(&j) => check(j, i, &mut dsu, &mut edges),
            None => {
                by_text.insert(it.print.text_hash, i);
            }
        }
    }
    // locality-sensitive hashing: documents sharing a band of the signature are candidates
    let bands = SIG_LEN / BAND_ROWS;
    for band in 0..bands {
        cancel.check()?;
        let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
        for (i, it) in items.iter().enumerate() {
            let mut h = band as u64 + 1;
            for &v in &it.print.sig[band * BAND_ROWS..(band + 1) * BAND_ROWS] {
                h = splitmix(h ^ v as u64);
            }
            buckets.entry(h).or_default().push(i);
        }
        for (_, b) in buckets {
            if b.len() < 2 {
                continue;
            }
            for chunk in b.chunks(BUCKET_CAP) {
                for x in 0..chunk.len() {
                    for y in x + 1..chunk.len() {
                        check(chunk[x], chunk[y], &mut dsu, &mut edges);
                    }
                }
            }
        }
    }
    let mut comps: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = dsu.find(i);
        comps.entry(r).or_default().push(i);
    }
    let mut weakest: HashMap<usize, f32> = HashMap::new();
    for (a, b, s) in edges {
        let r = dsu.find(a.min(b));
        let w = weakest.entry(r).or_insert(1.0);
        if s < *w {
            *w = s;
        }
        let _ = b;
    }
    let mut out: Vec<DocGroup> = comps
        .into_iter()
        .filter(|(_, m)| m.len() > 1)
        .map(|(r, mut m)| {
            m.sort_unstable();
            DocGroup { members: m, min_percent: ((weakest.get(&r).copied().unwrap_or(1.0) * 100.0).floor() as u8).min(100) }
        })
        .collect();
    out.sort_by(|a, b| b.members.len().cmp(&a.members.len()).then_with(|| a.members[0].cmp(&b.members[0])));
    let _ = Error::Cancelled;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic pseudo text of `n` words from a vocabulary seeded by `seed`.
    fn text(seed: u64, n: usize) -> String {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                format!("w{}", x % 5000)
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn fp(t: &str) -> DocPrint {
        fingerprint(t).expect("enough words")
    }

    #[test]
    fn same_words_in_any_layout_are_identical() {
        let t = text(1, 400);
        let a = fp(&t);
        let b = fp(&t.replace(' ', "\n\n  ").to_uppercase()); // different spacing and case
        let c = fp(&t.replace(' ', ", ")); // punctuation
        assert_eq!(similarity(&a, &b), 1.0);
        assert_eq!(similarity(&a, &c), 1.0);
        assert_eq!(a.text_hash, b.text_hash);
    }

    #[test]
    fn edits_lower_the_similarity_in_proportion() {
        let words: Vec<String> = text(2, 600).split(' ').map(|s| s.to_string()).collect();
        let a = fp(&words.join(" "));
        let mut few = words.clone();
        for i in (0..few.len()).step_by(60) {
            few[i] = "changed".into(); // 10 words of 600
        }
        let mut many = words.clone();
        for i in (0..many.len()).step_by(4) {
            many[i] = format!("other{i}"); // a quarter of the words
        }
        let s_few = similarity(&a, &fp(&few.join(" ")));
        let s_many = similarity(&a, &fp(&many.join(" ")));
        assert!(s_few > 0.8, "{s_few}");
        assert!(s_many < 0.3, "{s_many}");
        assert!(similarity(&a, &fp(&text(99, 600))) < 0.05, "unrelated documents");
    }

    #[test]
    fn short_texts_are_not_fingerprinted_and_scripts_other_than_latin_work() {
        assert!(fingerprint("just a few words here").is_none());
        let bangla = "আমি বাংলায় গান গাই ".repeat(12);
        let a = fingerprint(&bangla).expect("Bangla words count");
        assert_eq!(a.words, 48);
        assert_eq!(similarity(&a, &fingerprint(&bangla.to_uppercase()).unwrap()), 1.0);
    }

    fn items(texts: &[String]) -> Vec<DocItem> {
        texts.iter().enumerate().map(|(i, t)| DocItem { id: i as i64, print: fp(t) }).collect()
    }

    #[test]
    fn groups_collect_versions_of_one_document_and_leave_others_alone() {
        let a = text(10, 500);
        let mut a2: Vec<String> = a.split(' ').map(|s| s.to_string()).collect();
        for i in (0..a2.len()).step_by(50) {
            a2[i] = "edited".into();
        }
        let b = text(20, 500);
        let c = text(30, 500);
        let docs = vec![a.clone(), b.clone(), a2.join(" "), c, a.to_uppercase(), b.replace(' ', "\n")];
        let g = find_groups(&items(&docs), 80, &CancelToken::new()).unwrap();
        let mut sets: Vec<Vec<usize>> = g.iter().map(|g| g.members.clone()).collect();
        sets.sort();
        assert_eq!(sets, vec![vec![0, 2, 4], vec![1, 5]]);
        let ga = g.iter().find(|g| g.members.contains(&0)).unwrap();
        assert!(ga.min_percent >= 80 && ga.min_percent < 100, "{}", ga.min_percent);
        assert_eq!(g.iter().find(|g| g.members.contains(&1)).unwrap().min_percent, 100);
    }

    #[test]
    fn a_stricter_threshold_splits_what_a_looser_one_joins() {
        let words: Vec<String> = text(5, 600).split(' ').map(|s| s.to_string()).collect();
        let mut edited = words.clone();
        for i in (0..edited.len()).step_by(20) {
            edited[i] = format!("new{i}"); // one word in twenty
        }
        let docs = vec![words.join(" "), edited.join(" ")];
        assert_eq!(find_groups(&items(&docs), 95, &CancelToken::new()).unwrap().len(), 0);
        assert_eq!(find_groups(&items(&docs), 60, &CancelToken::new()).unwrap().len(), 1);
    }

    #[test]
    fn many_documents_are_grouped_correctly_and_cancelling_stops() {
        let mut docs = vec![];
        for k in 0..60u64 {
            let t = text(1000 + k, 300);
            docs.push(t.clone());
            docs.push(t.to_uppercase());
        }
        let g = find_groups(&items(&docs), 90, &CancelToken::new()).unwrap();
        assert_eq!(g.len(), 60);
        assert!(g.iter().all(|g| g.members.len() == 2 && g.min_percent == 100));
        let c = CancelToken::new();
        c.cancel();
        assert!(find_groups(&items(&docs), 90, &c).is_err());
    }
}
