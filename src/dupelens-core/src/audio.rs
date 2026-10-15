//! Audio: recognising the same recording in different files (another format, bitrate, sample rate, volume, a different encoder).
//!
//! A track's first `MAX_SECONDS` are decoded (Symphonia: MP3, FLAC, AAC/M4A, ALAC, Vorbis/OGG, WAV, AIFF, ...) and turned into a
//! Chromaprint-style fingerprint: one 32-bit value for every 0.12 s that describes how the pitch classes of the sound change. Two
//! encodings of the same recording give fingerprints that differ in a small share of their bits; unrelated music differs in about half.
//!
//! Comparing every pair of tracks would be far too slow, so a short sketch of each fingerprint (how often each bit is set, hashed to
//! 64 bits) and the track length pick candidate pairs; only those are compared properly with Chromaprint's segment matcher. Tracks
//! whose lengths differ by more than a few percent are not matched (an edit or a different version is not "the same recording").

use crate::{CancelToken, Error, Result};
use rusty_chromaprint::{match_fingerprints, Configuration, Fingerprinter};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};
use symphonia::core::audio::sample::Sample;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// Version of the fingerprinting; stored fingerprints of another version are recomputed.
pub const ANALYSIS_VERSION: &str = "aud1";
/// Seconds of audio fingerprinted per track.
pub const MAX_SECONDS: f64 = 90.0;
/// Tracks shorter than this are not matched (ringtones, sound effects).
pub const MIN_SECONDS: f64 = 15.0;
/// Longest time spent decoding one file.
const DECODE_BUDGET: Duration = Duration::from_secs(60);
const SKETCH_BANDS: usize = 8;
const BUCKET_CAP: usize = 300;
/// Up to this many length-compatible pairs every pair is compared (nothing can be missed); beyond it the sketch picks the pairs.
const ALL_PAIRS_LIMIT: usize = 3_000_000;
/// Segments with a score above this are not counted as "the same sound" (Chromaprint scores run from 0 = identical to 32).
const MAX_SEGMENT_SCORE: f64 = 10.0;

pub const AUDIO_EXT: &[&str] = &["mp3", "flac", "m4a", "m4b", "aac", "ogg", "oga", "wav", "aiff", "aif", "mka", "caf"];

pub fn supports(path: &Path) -> bool {
    AUDIO_EXT.contains(&crate::kinds::ext_of(path).as_str())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioPrint {
    /// Length of the track in milliseconds (from the file's header when it has one, else what was decoded).
    pub duration_ms: u32,
    pub fp: Vec<u32>,
}

#[derive(Debug)]
pub enum AudioError {
    /// A format or codec this build cannot decode (WMA, APE, Opus, ...).
    Unsupported,
    /// Less than `MIN_SECONDS` of sound.
    TooShort,
    Unreadable(String),
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AudioError::Unsupported => f.write_str("this audio format cannot be read"),
            AudioError::TooShort => f.write_str("too short to be matched"),
            AudioError::Unreadable(m) => write!(f, "audio could not be read: {m}"),
        }
    }
}

fn open(path: &Path) -> std::result::Result<Box<dyn symphonia::core::formats::FormatReader>, AudioError> {
    let file = File::open(path).map_err(|e| AudioError::Unreadable(e.to_string()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    let ext = crate::kinds::ext_of(path);
    if !ext.is_empty() {
        hint.with_extension(&ext);
    }
    symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).map_err(|e| match e {
        SymError::Unsupported(_) => AudioError::Unsupported,
        other => AudioError::Unreadable(other.to_string()),
    })
}

/// What the file's header says (no decoding): length in seconds, sample rate, channels.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioInfo {
    pub seconds: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<usize>,
}

impl AudioInfo {
    /// "3:45 · 44.1 kHz · stereo"
    pub fn describe(&self) -> String {
        let mut parts = vec![];
        if let Some(s) = self.seconds {
            let t = s.round() as u64;
            parts.push(if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) });
        }
        if let Some(r) = self.sample_rate {
            parts.push(format!("{} kHz", (r as f64 / 100.0).round() / 10.0));
        }
        match self.channels {
            Some(1) => parts.push("mono".into()),
            Some(2) => parts.push("stereo".into()),
            Some(n) => parts.push(format!("{n} channels")),
            None => {}
        }
        parts.join(" · ")
    }
}

pub fn info(path: &Path) -> std::result::Result<AudioInfo, AudioError> {
    let format = open(path)?;
    let track = format.default_track(TrackType::Audio).ok_or(AudioError::Unsupported)?;
    let params = track.codec_params.as_ref().and_then(|c| c.audio()).ok_or(AudioError::Unsupported)?;
    let seconds = match (track.num_frames, params.sample_rate) {
        (Some(n), Some(r)) if r > 0 => Some(n as f64 / r as f64),
        _ => None,
    };
    Ok(AudioInfo { seconds, sample_rate: params.sample_rate, channels: params.channels.as_ref().map(|c| c.count()) })
}

fn fingerprint_inner(path: &Path) -> std::result::Result<AudioPrint, AudioError> {
    let mut format = open(path)?;
    let track = format.default_track(TrackType::Audio).ok_or(AudioError::Unsupported)?;
    let params = track.codec_params.as_ref().and_then(|c| c.audio()).ok_or(AudioError::Unsupported)?.clone();
    let track_id = track.id;
    let header_seconds = match (track.num_frames, params.sample_rate) {
        (Some(n), Some(r)) if r > 0 => Some(n as f64 / r as f64),
        _ => None,
    };
    let mut decoder = symphonia::default::get_codecs().make_audio_decoder(&params, &AudioDecoderOptions::default()).map_err(|_| AudioError::Unsupported)?;
    let mut printer = Fingerprinter::new(&Configuration::preset_test2());
    let mut started = false;
    let mut samples: Vec<i16> = vec![];
    let mut decoded_seconds = 0f64;
    let start = Instant::now();
    loop {
        if decoded_seconds >= MAX_SECONDS || start.elapsed() > DECODE_BUDGET {
            break;
        }
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::IoError(_)) => break, // end of a truncated file: use what was decoded
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(AudioError::Unreadable(e.to_string())),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = buf.spec();
                let (rate, channels) = (spec.rate(), spec.channels().count() as u32);
                if rate == 0 || channels == 0 {
                    continue;
                }
                if !started {
                    printer.start(rate, channels).map_err(|_| AudioError::Unsupported)?;
                    started = true;
                }
                samples.resize(buf.samples_interleaved(), i16::MID);
                buf.copy_to_slice_interleaved(&mut samples);
                printer.consume(&samples);
                decoded_seconds += buf.frames() as f64 / rate as f64;
            }
            Err(SymError::DecodeError(_)) => continue,
            Err(SymError::IoError(_)) => break,
            Err(SymError::Unsupported(_)) => return Err(AudioError::Unsupported),
            Err(e) => return Err(AudioError::Unreadable(e.to_string())),
        }
    }
    if !started {
        return Err(AudioError::Unreadable("no sound could be decoded".into()));
    }
    printer.finish();
    let length = header_seconds.unwrap_or(decoded_seconds).max(decoded_seconds);
    if length < MIN_SECONDS {
        return Err(AudioError::TooShort);
    }
    let fp = printer.fingerprint().to_vec();
    if fp.len() < 30 {
        return Err(AudioError::TooShort);
    }
    Ok(AudioPrint { duration_ms: (length * 1000.0).min(u32::MAX as f64) as u32, fp })
}

/// Fingerprint one file. A decoder that panics on a damaged file is contained here (the release build unwinds instead of aborting).
pub fn fingerprint_file(path: &Path) -> std::result::Result<AudioPrint, AudioError> {
    if !supports(path) {
        return Err(AudioError::Unsupported);
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fingerprint_inner(path))) {
        Ok(r) => r,
        Err(_) => Err(AudioError::Unreadable("the decoder failed on this file".into())),
    }
}

// ------------------------------------------------------------------ matching

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 64-bit sketch of a fingerprint: how often each of the 32 bits is set across the track, hashed with random hyperplanes.
/// Two encodings of one recording have nearly the same bit frequencies, hence nearly the same sketch.
pub fn sketch(fp: &[u32]) -> u64 {
    if fp.is_empty() {
        return 0;
    }
    let mut ones = [0u32; 32];
    for &v in fp {
        for (b, o) in ones.iter_mut().enumerate() {
            *o += (v >> b) & 1;
        }
    }
    let v: Vec<f64> = ones.iter().map(|&o| o as f64 / fp.len() as f64 - 0.5).collect();
    let mut out = 0u64;
    for k in 0..64u64 {
        let mut dot = 0f64;
        for (b, x) in v.iter().enumerate() {
            let h = splitmix(k * 64 + b as u64);
            dot += if h & 1 == 1 { *x } else { -*x };
        }
        if dot > 0.0 {
            out |= 1 << k;
        }
    }
    out
}

/// Whether two track lengths are close enough for the same recording (within 6 %, and at least 3 seconds of slack).
pub fn lengths_compatible(a_ms: u32, b_ms: u32) -> bool {
    let (a, b) = (a_ms as f64, b_ms as f64);
    (a - b).abs() <= (a.max(b) * 0.06).max(3000.0)
}

/// How much of the sound two fingerprints share, in percent of the shorter one (0 when they do not match).
pub fn similarity_percent(a: &AudioPrint, b: &AudioPrint) -> u8 {
    let cfg = Configuration::preset_test2();
    let Ok(segments) = match_fingerprints(&a.fp, &b.fp, &cfg) else { return 0 };
    let item = cfg.item_duration_in_seconds() as f64;
    let shorter = a.fp.len().min(b.fp.len()) as f64 * item;
    if shorter <= 0.0 {
        return 0;
    }
    let matched: f64 = segments.iter().filter(|s| s.score <= MAX_SEGMENT_SCORE).map(|s| s.duration(&cfg) as f64).sum();
    ((matched / shorter) * 100.0).round().clamp(0.0, 100.0) as u8
}

pub struct AudioItem {
    pub id: i64,
    pub print: AudioPrint,
}

#[derive(Debug)]
pub struct AudioGroup {
    /// Indexes into the input slice.
    pub members: Vec<usize>,
    /// The weakest link inside the group, in percent.
    pub min_percent: u8,
}

pub(crate) struct Dsu {
    parent: Vec<usize>,
}

impl Dsu {
    pub(crate) fn new(n: usize) -> Self {
        Dsu { parent: (0..n).collect() }
    }
    pub(crate) fn find(&mut self, x: usize) -> usize {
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
    pub(crate) fn union(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[ra.max(rb)] = ra.min(rb);
        }
    }
}

/// Candidate pairs for a big library: tracks that share a band of the sketch and have compatible lengths.
fn sketch_pairs(items: &[AudioItem], cancel: &CancelToken) -> Result<Vec<(usize, usize)>> {
    let sketches: Vec<u64> = items.iter().map(|i| sketch(&i.print.fp)).collect();
    let mut seen: HashSet<u64> = HashSet::new();
    let band_bits = 64 / SKETCH_BANDS;
    let mut pairs: Vec<(usize, usize)> = vec![];
    for band in 0..SKETCH_BANDS {
        cancel.check()?;
        let mut buckets: HashMap<u64, Vec<usize>> = HashMap::new();
        for (i, s) in sketches.iter().enumerate() {
            buckets.entry((s >> (band * band_bits)) & ((1u64 << band_bits) - 1)).or_default().push(i);
        }
        for (_, b) in buckets {
            for chunk in b.chunks(BUCKET_CAP) {
                for x in 0..chunk.len() {
                    for y in x + 1..chunk.len() {
                        let (a, c) = (chunk[x], chunk[y]);
                        if lengths_compatible(items[a].print.duration_ms, items[c].print.duration_ms) && seen.insert((a.min(c) as u64) << 32 | a.max(c) as u64) {
                            pairs.push((a, c));
                        }
                    }
                }
            }
        }
    }
    Ok(pairs)
}

/// Groups of tracks that are the same recording (at least `min_percent` of the shorter one matches).
pub fn find_groups(items: &[AudioItem], min_percent: u8, cancel: &CancelToken) -> Result<Vec<AudioGroup>> {
    find_groups_limit(items, min_percent, cancel, ALL_PAIRS_LIMIT)
}

/// Pairs of tracks whose lengths are compatible, by sliding a window over the tracks sorted by length; `None` when there are more
/// than `limit` of them.
fn length_pairs(items: &[AudioItem], limit: usize) -> Option<Vec<(usize, usize)>> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| items[i].print.duration_ms);
    let mut pairs = vec![];
    for (oi, &a) in order.iter().enumerate() {
        let da = items[a].print.duration_ms as f64;
        let max_b = (da / 0.94).max(da + 3000.0);
        for &b in &order[oi + 1..] {
            if items[b].print.duration_ms as f64 > max_b {
                break;
            }
            if pairs.len() >= limit {
                return None;
            }
            pairs.push((a, b));
        }
    }
    Some(pairs)
}

fn find_groups_limit(items: &[AudioItem], min_percent: u8, cancel: &CancelToken, all_pairs_limit: usize) -> Result<Vec<AudioGroup>> {
    let n = items.len();
    let mut dsu = Dsu { parent: (0..n).collect() };
    let mut edges: Vec<(usize, usize, u8)> = vec![];
    cancel.check()?;
    let pairs: Vec<(usize, usize)> = match length_pairs(items, all_pairs_limit) {
        Some(p) => p,
        None => sketch_pairs(items, cancel)?,
    };
    // exact matching of the candidates (in parallel)
    use rayon::prelude::*;
    let results: Vec<Option<(usize, usize, u8)>> = pairs
        .par_iter()
        .map(|&(a, b)| {
            if cancel.is_cancelled() {
                return None;
            }
            let p = similarity_percent(&items[a].print, &items[b].print);
            (p >= min_percent).then_some((a, b, p))
        })
        .collect();
    cancel.check()?;
    for (a, b, p) in results.into_iter().flatten() {
        dsu.union(a, b);
        edges.push((a, b, p));
    }
    let mut comps: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = dsu.find(i);
        comps.entry(r).or_default().push(i);
    }
    let mut weakest: HashMap<usize, u8> = HashMap::new();
    for (a, _, p) in edges {
        let r = dsu.find(a);
        let w = weakest.entry(r).or_insert(100);
        *w = (*w).min(p);
    }
    let mut out: Vec<AudioGroup> = comps
        .into_iter()
        .filter(|(_, m)| m.len() > 1)
        .map(|(r, mut m)| {
            m.sort_unstable();
            AudioGroup { members: m, min_percent: weakest.get(&r).copied().unwrap_or(100) }
        })
        .collect();
    out.sort_by(|a, b| b.members.len().cmp(&a.members.len()).then_with(|| a.members[0].cmp(&b.members[0])));
    let _ = Error::Cancelled;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A synthetic "song": a melody of notes with overtones, a bass line and a little noise, as 44.1 kHz stereo i16 samples.
    pub fn song(seed: u64, seconds: f64, rate: u32) -> Vec<i16> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rnd = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let scale = [0i32, 2, 4, 5, 7, 9, 11, 12, 14, 16];
        let n = (seconds * rate as f64) as usize;
        let mut mono = vec![0f64; n];
        let mut t = 0usize;
        while t < n {
            let len = ((0.18 + (rnd() % 30) as f64 / 100.0) * rate as f64) as usize;
            let note = 57 + scale[(rnd() % 10) as usize] + if rnd() % 5 == 0 { 12 } else { 0 };
            let f = 440.0 * 2f64.powf((note as f64 - 69.0) / 12.0);
            let bass = f / 4.0;
            for i in 0..len.min(n - t) {
                let tt = i as f64 / rate as f64;
                let env = (-3.0 * tt).exp() * (1.0 - (-60.0 * tt).exp());
                let mut v = 0.0;
                for (k, a) in [(1.0, 1.0), (2.0, 0.5), (3.0, 0.3), (4.0, 0.15)] {
                    v += a * (2.0 * std::f64::consts::PI * f * k * tt).sin();
                }
                v = v * env * 0.5 + 0.25 * (2.0 * std::f64::consts::PI * bass * tt).sin();
                mono[t + i] += v;
            }
            t += len;
        }
        let mut out = Vec::with_capacity(n * 2);
        for (i, v) in mono.iter().enumerate() {
            let noise = ((rnd() % 2000) as f64 / 2000.0 - 0.5) * 0.01;
            let s = ((v * 0.35 + noise) * 32767.0).clamp(-32768.0, 32767.0) as i16;
            out.push(s);
            out.push(((s as f64) * (0.9 + 0.1 * ((i as f64) / n as f64).sin())) as i16);
        }
        out
    }

    pub fn wav(samples: &[i16], rate: u32, channels: u16) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + data_len).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&channels.to_le_bytes());
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        v.extend_from_slice(&(channels * 2).to_le_bytes());
        v.extend_from_slice(&16u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            v.extend_from_slice(&s.to_le_bytes());
        }
        v
    }

    /// The same sound at another sample rate (simple averaging resampler), channels mixed down, volume and noise changed.
    fn variant(samples: &[i16], from: u32, to: u32, gain: f64, noise: f64, mono: bool) -> (Vec<i16>, u16) {
        let frames = samples.len() / 2;
        let n_out = (frames as f64 * to as f64 / from as f64) as usize;
        let mut out = Vec::new();
        let mut x = 12345u64;
        for i in 0..n_out {
            let pos = i as f64 * from as f64 / to as f64;
            let (l, r) = (samples[(pos as usize).min(frames - 1) * 2] as f64, samples[(pos as usize).min(frames - 1) * 2 + 1] as f64);
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let nz = ((x % 2000) as f64 / 1000.0 - 1.0) * noise * 32767.0;
            if mono {
                out.push(((l + r) / 2.0 * gain + nz).clamp(-32768.0, 32767.0) as i16);
            } else {
                out.push((l * gain + nz).clamp(-32768.0, 32767.0) as i16);
                out.push((r * gain + nz).clamp(-32768.0, 32767.0) as i16);
            }
        }
        (out, if mono { 1 } else { 2 })
    }

    fn print_of(bytes: &[u8], ext: &str) -> AudioPrint {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(format!("t.{ext}"));
        std::fs::File::create(&p).unwrap().write_all(bytes).unwrap();
        fingerprint_file(&p).expect("fingerprint")
    }

    #[test]
    fn the_same_sound_in_other_forms_matches_and_other_music_does_not() {
        let a = song(1, 40.0, 44100);
        let orig = print_of(&wav(&a, 44100, 2), "wav");
        assert!(orig.fp.len() > 250 && (orig.duration_ms as i64 - 40_000).abs() < 100, "{} items, {} ms", orig.fp.len(), orig.duration_ms);
        let (low, ch) = variant(&a, 44100, 22050, 1.0, 0.0, true);
        let half_rate_mono = print_of(&wav(&low, 22050, ch), "wav");
        let (quiet, ch) = variant(&a, 44100, 44100, 0.4, 0.0, false);
        let quieter = print_of(&wav(&quiet, 44100, ch), "wav");
        let (noisy, ch) = variant(&a, 44100, 48000, 1.0, 0.02, false);
        let noisy48 = print_of(&wav(&noisy, 48000, ch), "wav");
        for (name, p) in [("22 kHz mono", &half_rate_mono), ("quieter", &quieter), ("48 kHz with noise", &noisy48)] {
            let s = similarity_percent(&orig, p);
            assert!(s >= 85, "{name}: only {s}% matched");
            assert!(lengths_compatible(orig.duration_ms, p.duration_ms), "{name}");
        }
        let other = print_of(&wav(&song(2, 40.0, 44100), 44100, 2), "wav");
        assert!(similarity_percent(&orig, &other) < 20, "unrelated music matched {}%", similarity_percent(&orig, &other));
    }

    #[test]
    fn groups_collect_copies_of_a_recording() {
        let songs: Vec<Vec<i16>> = (1..=4).map(|s| song(s, 30.0, 44100)).collect();
        let mut items = vec![];
        let mut id = 0;
        for (k, s) in songs.iter().enumerate() {
            items.push(AudioItem { id, print: print_of(&wav(s, 44100, 2), "wav") });
            id += 1;
            if k % 2 == 0 {
                let (v, ch) = variant(s, 44100, 32000, 0.7, 0.01, k == 0);
                items.push(AudioItem { id, print: print_of(&wav(&v, 32000, ch), "wav") });
                id += 1;
            }
        }
        let g = find_groups(&items, 75, &CancelToken::new()).unwrap();
        let sets: Vec<Vec<i64>> = g.iter().map(|g| g.members.iter().map(|&m| items[m].id).collect()).collect();
        assert_eq!(sets.len(), 2, "{sets:?}");
        for s in &sets {
            assert_eq!(s.len(), 2);
        }
        assert!(g.iter().all(|g| g.min_percent >= 75));
        let c = CancelToken::new();
        c.cancel();
        assert!(find_groups(&items, 75, &c).is_err());
    }

    #[test]
    fn the_sketch_path_for_huge_libraries_finds_the_same_groups() {
        let songs: Vec<Vec<i16>> = (1..=6).map(|s| song(s + 40, 30.0, 44100)).collect();
        let mut items = vec![];
        for (k, s) in songs.iter().enumerate() {
            items.push(AudioItem { id: items.len() as i64, print: print_of(&wav(s, 44100, 2), "wav") });
            let (v, ch) = variant(s, 44100, if k % 2 == 0 { 22050 } else { 48000 }, 0.5, 0.01, k % 3 == 0);
            let rate = if k % 2 == 0 { 22050 } else { 48000 };
            items.push(AudioItem { id: items.len() as i64, print: print_of(&wav(&v, rate, ch), "wav") });
        }
        let all = find_groups_limit(&items, 75, &CancelToken::new(), usize::MAX).unwrap();
        let by_sketch = find_groups_limit(&items, 75, &CancelToken::new(), 0).unwrap();
        let sets = |g: &[AudioGroup]| -> Vec<Vec<usize>> { g.iter().map(|g| g.members.clone()).collect() };
        assert_eq!(sets(&all).len(), 6);
        assert_eq!(sets(&all), sets(&by_sketch), "the sketch must not lose pairs that the full comparison finds");
        assert!(length_pairs(&items, 2).is_none() && length_pairs(&items, 1000).is_some());
    }

    #[test]
    fn short_damaged_and_unsupported_files() {
        let d = tempfile::tempdir().unwrap();
        let short = d.path().join("short.wav");
        std::fs::write(&short, wav(&song(3, 5.0, 44100), 44100, 2)).unwrap();
        assert!(matches!(fingerprint_file(&short), Err(AudioError::TooShort)));
        let junk = d.path().join("junk.mp3");
        std::fs::write(&junk, vec![0x13u8; 5000]).unwrap();
        assert!(fingerprint_file(&junk).is_err());
        let wma = d.path().join("x.wma");
        std::fs::write(&wma, b"xx").unwrap();
        assert!(matches!(fingerprint_file(&wma), Err(AudioError::Unsupported)));
        assert!(!supports(&wma) && supports(Path::new("A.FLAC")));
        // a WAV cut off in the middle uses what is there
        let full = wav(&song(4, 40.0, 44100), 44100, 2);
        let cut = d.path().join("cut.wav");
        std::fs::write(&cut, &full[..full.len() / 2]).unwrap();
        let p = fingerprint_file(&cut).expect("a truncated file still gives a fingerprint");
        assert!(p.duration_ms >= 15_000);
    }

    #[test]
    fn info_and_length_rules() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.wav");
        std::fs::write(&p, wav(&song(5, 20.0, 44100), 44100, 2)).unwrap();
        let i = info(&p).unwrap();
        assert_eq!((i.sample_rate, i.channels), (Some(44100), Some(2)));
        assert_eq!(i.describe(), "0:20 · 44.1 kHz · stereo");
        assert!(lengths_compatible(240_000, 244_000) && !lengths_compatible(240_000, 270_000) && lengths_compatible(20_000, 22_500));
    }
}
