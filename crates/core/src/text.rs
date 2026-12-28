use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use aho_corasick::AhoCorasick;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::error::NsfwError;
use crate::hash::sha256_text_hex;

const MAX_CHUNK_CHARS: usize = 1000;
const CHUNK_OVERLAP_CHARS: usize = 200;
const MAX_CHUNKS: usize = 260; // covers > 200k chars
const MAX_INPUT_CHARS: usize = 200_000;
const MAX_HITS: usize = 200;
const MAX_SUPPRESSED_HITS: usize = 100;
const MAX_REGEX_PER_CHUNK: usize = 20;

const FLAG_LEFT_BOUNDARY: u8 = 1;
const FLAG_RIGHT_BOUNDARY: u8 = 2;

static RE_CN_MOBILE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?:^|[^\d])(1[3-9]\d[\s\-._*/+，,]{0,4}\d{4}[\s\-._*/+，,]{0,4}\d{4})(?:[^\d]|$)")
        .unwrap()
});
static RE_CONTACT_SOLICIT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(加|联系|私聊|私信|看主页|看简介|搜).{0,8}(微信|微x|wx|vx|v信|v:|qq|tg|telegram|电报|飞机|纸飞机)").unwrap()
});
static RE_URL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(https?://[^\s<>]+|\b(?:t\.cn|bit\.ly|dwz\.cn|tinyurl\.com|url\.cn)/[a-z0-9_-]+)").unwrap()
});

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextHit {
    pub kind: String,       // "block" | "review" | "white" | "regex_contact" | "regex_phone" | "regex_url" | "spam_repeat"
    pub rule: String,       // matched term or regex name
    pub pack: String,       // pack name or "regex" / "spam"
    pub snippet: String,    // matched text fragment
    pub start: usize,       // char start in compact or normalized
    pub end: usize,         // char end
    pub suppressed: bool,   // true if covered by whitelist phrase
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextModerationResult {
    pub decision: String, // "pass" | "review" | "block"
    pub risk_score: f64,
    pub deterministic: bool,
    pub normalized_text: String,
    pub normalized_hash: String,
    pub chunks_checked: usize,
    pub hits: Vec<TextHit>,
    pub suppressed_hits: Vec<TextHit>,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone)]
pub struct NormalizedText {
    /// Human-readable normalized text (full->half, lowercased, trad->simp, zero-width stripped).
    pub readable: String,
    /// Separator-stripped form for evasion matching (e.g. "微*信" -> "微信").
    pub compact: String,
    /// Per-byte boundary flags aligned to `compact` (tracks original separator/word edges).
    compact_flags: Vec<u8>,
}

/// Normalize text in a single pass to resist homoglyph, full-width, zero-width, and separator bypasses.
pub fn normalize_text(raw: &str) -> NormalizedText {
    let cap = raw.len().min(MAX_INPUT_CHARS * 4);
    let mut readable = String::with_capacity(cap);
    let mut compact = String::with_capacity(cap);
    let mut compact_flags: Vec<u8> = Vec::with_capacity(cap);

    let mut prev_ws = true; // trim leading whitespace naturally
    let mut prev_sep = true; // start of string is a word boundary
    let mut prev_compact_end: Option<(usize, usize, bool)> = None; // (byte_start, byte_end, is_alnum)
    let mut chars_seen = 0usize;

    for ch in raw.chars() {
        if chars_seen >= MAX_INPUT_CHARS {
            break;
        }
        chars_seen += 1;
        if is_invisible(ch) {
            continue;
        }
        // Full-width ASCII -> half-width.
        let half = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        };
        let mapped = fold_homoglyph_and_trad(half);
        for lower in mapped.to_lowercase() {
            if lower.is_whitespace() {
                if !prev_ws {
                    readable.push(' ');
                }
                prev_ws = true;
            } else {
                readable.push(lower);
                prev_ws = false;
            }

            if is_separator(lower) {
                if let Some((ps, pe, _)) = prev_compact_end {
                    for f in &mut compact_flags[ps..pe] {
                        *f |= FLAG_RIGHT_BOUNDARY;
                    }
                }
                prev_sep = true;
            } else {
                let is_alnum = lower.is_ascii_alphanumeric();
                let start = compact.len();
                compact.push(lower);
                let end = compact.len();
                let mut flag = 0u8;
                if prev_sep {
                    flag |= FLAG_LEFT_BOUNDARY;
                } else if let Some((ps, pe, prev_alnum)) = prev_compact_end {
                    if !prev_alnum {
                        flag |= FLAG_LEFT_BOUNDARY;
                    }
                    if !is_alnum {
                        for f in &mut compact_flags[ps..pe] {
                            *f |= FLAG_RIGHT_BOUNDARY;
                        }
                    }
                }
                compact_flags.resize(end, flag);
                prev_compact_end = Some((start, end, is_alnum));
                prev_sep = false;
            }
        }
    }
    if readable.ends_with(' ') {
        readable.pop();
    }
    if let Some((ps, pe, _)) = prev_compact_end {
        for f in &mut compact_flags[ps..pe] {
            *f |= FLAG_RIGHT_BOUNDARY;
        }
    }

    NormalizedText {
        readable,
        compact,
        compact_flags,
    }
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
    )
}

fn is_separator(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '*' | '_' | '-' | '.' | ',' | '/' | '\\' | '|' | '·' | '—' | '–' | '~' | '`' | '^'
                | '+' | '=' | '!' | '?' | ';' | ':' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}'
                | '<' | '>' | '@' | '#' | '$' | '%' | '&' | '。' | '，' | '、' | '！' | '？' | '；'
                | '：' | '（' | '）' | '【' | '】' | '《' | '》' | '“' | '”' | '‘' | '’'
        )
}

/// Compact homoglyph + common Traditional->Simplified substitution map for moderation normalization.
fn fold_homoglyph_and_trad(c: char) -> char {
    match c {
        // Common Cyrillic/Greek visual lookalikes -> ASCII Latin.
        'а' | 'А' => 'a',
        'е' | 'Е' => 'e',
        'о' | 'О' | 'ο' | 'Ο' => 'o',
        'р' | 'Р' => 'p',
        'с' | 'С' => 'c',
        'х' | 'Х' => 'x',
        'у' | 'У' => 'y',
        'і' | 'І' => 'i',
        // Circled digits.
        '⓪' => '0',
        '①' => '1',
        '②' => '2',
        '③' => '3',
        '④' => '4',
        '⑤' => '5',
        '⑥' => '6',
        '⑦' => '7',
        '⑧' => '8',
        '⑨' => '9',
        // Common Traditional -> Simplified characters used in moderation evasion.
        '廣' => '广',
        '告' => '告',
        '賣' => '卖',
        '買' => '买',
        '網' => '网',
        '絡' => '络',
        '賭' => '赌',
        '黃' => '黄',
        '體' => '体',
        '砲' => '炮',
        '轉' => '转',
        '賬' => '账',
        '聯' => '联',
        '繫' => '系',
        '電' => '电',
        '話' => '话',
        '騙' => '骗',
        '騷' => '骚',
        '擾' => '扰',
        '發' => '发',
        '鏈' => '链',
        '接' => '接',
        '號' => '号',
        '碼' => '码',
        '開' => '开',
        '戶' => '户',
        '辦' => '办',
        '證' => '证',
        '槍' => '枪',
        '詐' => '诈',
        '殺' => '杀',
        '色' => '色',
        '情' => '情',
        '約' => '约',
        '錢' => '钱',
        '銀' => '银',
        '行' => '行',
        '信' => '信',
        '寶' => '宝',
        '貝' => '贝',
        '價' => '价',
        '優' => '优',
        '惠' => '惠',
        '賺' => '赚',
        '兼' => '兼',
        '職' => '职',
        '刷' => '刷',
        '單' => '单',
        '線' => '线',
        '無' => '无',
        '費' => '费',
        '免' => '免',
        '檢' => '检',
        '測' => '测',
        '圖' => '图',
        '視' => '视',
        '頻' => '频',
        '聲' => '声',
        '音' => '音',
        '點' => '点',
        '擊' => '击',
        '進' => '进',
        '群' => '群',
        '裡' => '里',
        '給' => '给',
        '還' => '还',
        '這' => '这',
        '個' => '个',
        '來' => '来',
        '為' => '为',
        '與' => '与',
        '實' => '实',
        '時' => '时',
        '裸' => '裸',
        '露' => '露',
        '愛' => '爱',
        '藥' => '药',
        '處' => '处',
        '醫' => '医',
        '療' => '疗',
        _ => c,
    }
}

struct CompiledMatcher {
    words: Vec<String>,
    ac: Option<AhoCorasick>,
}

impl CompiledMatcher {
    fn from_words(raw_words: Vec<String>) -> Self {
        let mut seen_set = std::collections::HashSet::with_capacity(raw_words.len());
        let mut seen = Vec::with_capacity(raw_words.len());
        for w in raw_words {
            let norm = normalize_text(&w).compact;
            if !norm.is_empty() && seen_set.insert(norm.clone()) {
                seen.push(norm);
            }
        }
        let ac = if seen.is_empty() {
            None
        } else {
            AhoCorasick::new(&seen).ok()
        };
        Self { words: seen, ac }
    }
}

struct CompiledPack {
    name: String,
    block: CompiledMatcher,
    review: CompiledMatcher,
    white: CompiledMatcher,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WordlistPackInfo {
    pub name: String,
    pub block: Vec<String>,
    pub review: Vec<String>,
    pub white: Vec<String>,
}

fn parse_wordlist_lines(content: &str) -> Vec<String> {
    content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

fn builtin_wordlists() -> HashMap<String, (Vec<String>, Vec<String>, Vec<String>)> {
    let mut m = HashMap::new();
    // Safe, generic sample lists only — real production/compliance wordlists should be mounted via NSFWRS_WORDLIST_DIR.
    m.insert(
        "common".into(),
        (
            vec![
                "裸聊".into(),
                "约炮".into(),
                "刷单兼职".into(),
                "高薪代刷".into(),
                "包养".into(),
                "黄色视频".into(),
                "成人影片".into(),
                "下注赢钱".into(),
            ],
            vec![
                "加微信".into(),
                "加vx".into(),
                "加wx".into(),
                "私聊领福利".into(),
                "看主页有惊喜".into(),
                "兼职日结".into(),
                "性感美女".into(),
            ],
            vec![
                "别信加微信".into(),
                "小心加微信".into(),
                "不要加微信".into(),
                "反诈骗".into(),
                "防诈骗".into(),
                "警惕刷单兼职".into(),
                "举报黄色视频".into(),
                "抵制赌博".into(),
            ],
        ),
    );
    m.insert(
        "ecommerce".into(),
        (
            vec![],
            vec!["脱离平台交易".into(), "私下转账".into()],
            vec!["支持七天无理由".into(), "比基尼泳衣".into(), "运动内衣".into(), "官方旗舰店".into()],
        ),
    );
    m.insert(
        "gaming".into(),
        (
            vec!["卖外挂".into(), "包过代练".into()],
            vec![],
            vec!["笑死了".into(), "杀疯了".into(), "爆头".into(), "团灭".into(), "打死boss".into()],
        ),
    );
    m.insert(
        "medical".into(),
        (
            vec![],
            vec![],
            vec!["解剖图".into(), "临床诊断".into(), "皮肤病问诊".into(), "母乳喂养".into(), "生殖健康科普".into()],
        ),
    );
    m
}

fn requires_ascii_word_boundary(w: &str) -> bool {
    w.is_ascii() && !w.is_empty()
}

fn has_original_ascii_word_boundary(norm: &NormalizedText, start: usize, end: usize) -> bool {
    if start >= end || end > norm.compact_flags.len() {
        return false;
    }
    let left_ok = (norm.compact_flags[start] & FLAG_LEFT_BOUNDARY) != 0;
    let right_ok = (norm.compact_flags[end - 1] & FLAG_RIGHT_BOUNDARY) != 0;
    left_ok && right_ok
}

fn sliding_chunks(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return vec![text];
    }
    let step = MAX_CHUNK_CHARS - CHUNK_OVERLAP_CHARS;
    let mut chunks = Vec::new();
    let mut cur = text.char_indices();
    let mut start_byte = 0usize;
    let mut window_starts: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    let mut count = 0usize;

    while let Some((byte_idx, _)) = cur.next() {
        if count == 0 {
            start_byte = byte_idx;
        }
        if count % step == 0 && count > 0 {
            window_starts.push_back(byte_idx);
        }
        count += 1;
        if count - (if chunks.is_empty() { 0 } else { chunks.len() * step }) >= MAX_CHUNK_CHARS {
            chunks.push(&text[start_byte..byte_idx + text[byte_idx..].chars().next().map_or(0, char::len_utf8)]);
            if chunks.len() >= MAX_CHUNKS {
                return chunks;
            }
            if let Some(next_start) = window_starts.pop_front() {
                start_byte = next_start;
            } else {
                start_byte = byte_idx;
            }
        }
    }
    let expected_start = chunks.len() * step;
    if chunks.is_empty() || count > expected_start {
        if start_byte <= text.len() {
            chunks.push(&text[start_byte..]);
        }
    }
    chunks
}

fn merge_spans(spans: &mut Vec<(usize, usize)>) {
    if spans.len() <= 1 {
        return;
    }
    spans.sort_unstable_by_key(|&(s, e)| (s, e));
    let mut out_len = 0usize;
    for i in 0..spans.len() {
        let (s, e) = spans[i];
        if out_len == 0 || s > spans[out_len - 1].1 {
            spans[out_len] = (s, e);
            out_len += 1;
        } else if e > spans[out_len - 1].1 {
            spans[out_len - 1].1 = e;
        }
    }
    spans.truncate(out_len);
}

fn span_covered(merged: &[(usize, usize)], s: usize, e: usize) -> bool {
    let idx = merged.partition_point(|&(ws, _)| ws <= s);
    idx > 0 && merged[idx - 1].1 >= e
}

pub struct TextModerator {
    dir: Option<PathBuf>,
    write_lock: Mutex<()>,
    packs: RwLock<HashMap<String, CompiledPack>>,
    raw_lists: RwLock<HashMap<String, (Vec<String>, Vec<String>, Vec<String>)>>,
}

impl TextModerator {
    pub fn load(dir: Option<PathBuf>) -> Result<Self, NsfwError> {
        let m = Self {
            dir,
            write_lock: Mutex::new(()),
            packs: RwLock::new(HashMap::new()),
            raw_lists: RwLock::new(HashMap::new()),
        };
        m.reload()?;
        Ok(m)
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    pub fn reload(&self) -> Result<usize, NsfwError> {
        let mut raw = builtin_wordlists();

        if let Some(ref dir) = self.dir {
            if dir.exists() && dir.is_dir() {
                let mut overrides: HashMap<String, (Option<Vec<String>>, Option<Vec<String>>, Option<Vec<String>>)> =
                    HashMap::new();
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    let path = entry.path();
                    if path.extension().and_then(|s| s.to_str()) != Some("txt") {
                        continue;
                    }
                    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    let (pack, tier) = if let Some(p) = stem.strip_suffix("_block") {
                        (p, "block")
                    } else if let Some(p) = stem.strip_suffix("_review") {
                        (p, "review")
                    } else if let Some(p) = stem.strip_suffix("_white") {
                        (p, "white")
                    } else {
                        continue;
                    };
                    if !valid_pack_name(pack) {
                        continue;
                    }
                    let content = std::fs::read_to_string(&path)?;
                    let lines = parse_wordlist_lines(&content);
                    let slot = overrides.entry(pack.to_string()).or_insert((None, None, None));
                    match tier {
                        "block" => slot.0 = Some(lines),
                        "review" => slot.1 = Some(lines),
                        "white" => slot.2 = Some(lines),
                        _ => {}
                    }
                }
                for (pack, (b, r, w)) in overrides {
                    let entry = raw
                        .entry(pack)
                        .or_insert_with(|| (Vec::new(), Vec::new(), Vec::new()));
                    if let Some(v) = b {
                        entry.0 = v;
                    }
                    if let Some(v) = r {
                        entry.1 = v;
                    }
                    if let Some(v) = w {
                        entry.2 = v;
                    }
                }
            }
        }

        let mut compiled = HashMap::new();
        for (name, (b, r, w)) in &raw {
            compiled.insert(
                name.clone(),
                CompiledPack {
                    name: name.clone(),
                    block: CompiledMatcher::from_words(b.clone()),
                    review: CompiledMatcher::from_words(r.clone()),
                    white: CompiledMatcher::from_words(w.clone()),
                },
            );
        }

        let count = compiled.len();
        *self.raw_lists.write().unwrap_or_else(|e| e.into_inner()) = raw;
        *self.packs.write().unwrap_or_else(|e| e.into_inner()) = compiled;
        Ok(count)
    }

    pub fn list_packs(&self) -> Vec<WordlistPackInfo> {
        let guard = self.raw_lists.read().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<WordlistPackInfo> = guard
            .iter()
            .map(|(name, (b, r, w))| WordlistPackInfo {
                name: name.clone(),
                block: b.clone(),
                review: r.clone(),
                white: w.clone(),
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn save_pack(
        &self,
        pack: &str,
        block: &[String],
        review: &[String],
        white: &[String],
    ) -> Result<(), NsfwError> {
        if !valid_pack_name(pack) {
            return Err(NsfwError::ConfigError(format!(
                "Invalid wordlist pack name '{}'",
                pack
            )));
        }
        let dir = self.dir.as_ref().ok_or_else(|| {
            NsfwError::ConfigError("NSFWRS_WORDLIST_DIR is not configured".into())
        })?;
        let _wguard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(dir)?;
        for (suffix, lines) in [("block", block), ("review", review), ("white", white)] {
            let dest = dir.join(format!("{}_{}.txt", pack, suffix));
            let tmp = dir.join(format!(".{}_{}.txt.tmp.{}", pack, suffix, std::process::id()));
            std::fs::write(&tmp, lines.join("\n") + "\n")?;
            std::fs::rename(&tmp, &dest)?;
        }
        self.reload()?;
        Ok(())
    }

    pub fn delete_pack(&self, pack: &str) -> Result<bool, NsfwError> {
        if !valid_pack_name(pack) {
            return Err(NsfwError::ConfigError(format!(
                "Invalid wordlist pack name '{}'",
                pack
            )));
        }
        if pack == "common" {
            return Err(NsfwError::ConfigError("基础词库包 common 不允许删除".into()));
        }
        let dir = self.dir.as_ref().ok_or_else(|| {
            NsfwError::ConfigError("NSFWRS_WORDLIST_DIR is not configured".into())
        })?;
        let existed = self
            .packs
            .read()
            .map(|g| g.contains_key(pack))
            .unwrap_or(false);
        let mut removed_file = false;
        for suffix in ["block", "review", "white"] {
            let path = dir.join(format!("{}_{}.txt", pack, suffix));
            if path.exists() {
                std::fs::remove_file(&path)?;
                removed_file = true;
            }
        }
        self.reload()?;
        Ok(existed || removed_file)
    }

    pub fn len(&self) -> usize {
        self.packs.read().map(|g| g.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Export raw `(block, review, white)` word lists for DB seeding.
    pub fn export_all_raw(&self) -> HashMap<String, (Vec<String>, Vec<String>, Vec<String>)> {
        self.raw_lists
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Atomically compile and swap in-memory packs from DB/cluster storage.
    pub fn replace_all_raw(
        &self,
        raw: HashMap<String, (Vec<String>, Vec<String>, Vec<String>)>,
    ) -> Result<usize, NsfwError> {
        let mut compiled = HashMap::new();
        for (name, (b, r, w)) in &raw {
            compiled.insert(
                name.clone(),
                CompiledPack {
                    name: name.clone(),
                    block: CompiledMatcher::from_words(b.clone()),
                    review: CompiledMatcher::from_words(r.clone()),
                    white: CompiledMatcher::from_words(w.clone()),
                },
            );
        }
        let count = compiled.len();
        *self
            .raw_lists
            .write()
            .map_err(|_| NsfwError::Other("TextModerator raw lock poisoned".into()))? = raw;
        *self
            .packs
            .write()
            .map_err(|_| NsfwError::Other("TextModerator lock poisoned".into()))? = compiled;
        Ok(count)
    }

    pub fn classify(
        &self,
        raw_text: &str,
        pack_names: &[String],
        enable_regex: bool,
        block_contact_info: bool,
        recent_dup_count: u64,
        spam_repeat_threshold: u64,
    ) -> TextModerationResult {
        self.classify_with_allowlists(
            raw_text,
            pack_names,
            pack_names,
            enable_regex,
            block_contact_info,
            recent_dup_count,
            spam_repeat_threshold,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn classify_with_allowlists(
        &self,
        raw_text: &str,
        block_review_packs: &[String],
        allowlist_packs: &[String],
        enable_regex: bool,
        block_contact_info: bool,
        recent_dup_count: u64,
        spam_repeat_threshold: u64,
    ) -> TextModerationResult {
        let start = Instant::now();
        let norm = normalize_text(raw_text);
        let norm_hash = sha256_text_hex(&norm.compact);
        let chunks = sliding_chunks(&norm.readable);

        let guard = self.packs.read().unwrap_or_else(|e| e.into_inner());
        let resolve_packs = |names: &[String]| -> Vec<&CompiledPack> {
            if names.iter().any(|n| n == "*" || n.eq_ignore_ascii_case("all")) {
                let mut all: Vec<&CompiledPack> = guard.values().collect();
                all.sort_by(|a, b| a.name.cmp(&b.name));
                all
            } else {
                names.iter().filter_map(|name| guard.get(name)).collect()
            }
        };
        let active_br_packs = resolve_packs(block_review_packs);
        let active_white_packs = resolve_packs(allowlist_packs);

        let mut hits: Vec<TextHit> = Vec::new();
        let mut seen_hits: HashSet<(String, String, String)> = HashSet::new();
        let mut suppressed_hits: Vec<TextHit> = Vec::new();
        let mut seen_suppressed: HashSet<(String, String, String)> = HashSet::new();

        // Collect whitelist spans ONLY from `allowlist_packs`, then sort & merge for O(log W) lookup.
        let mut white_spans: Vec<(usize, usize)> = Vec::new();
        for pack in &active_white_packs {
            if let Some(ref ac) = pack.white.ac {
                for m in ac.find_overlapping_iter(&norm.compact) {
                    white_spans.push((m.start(), m.end()));
                    if suppressed_hits.len() < MAX_SUPPRESSED_HITS {
                        let word = &pack.white.words[m.pattern().as_usize()];
                        let snippet = &norm.compact[m.start()..m.end()];
                        if seen_suppressed.insert(("white".into(), word.clone(), snippet.to_string())) {
                            suppressed_hits.push(TextHit {
                                kind: "white".into(),
                                rule: word.clone(),
                                pack: pack.name.clone(),
                                snippet: snippet.to_string(),
                                start: m.start(),
                                end: m.end(),
                                suppressed: false,
                            });
                        }
                    }
                }
            }
        }
        merge_spans(&mut white_spans);

        let is_whitelisted = |s: usize, e: usize| -> bool { span_covered(&white_spans, s, e) };

        let push_hit = |list: &mut Vec<TextHit>, seen: &mut HashSet<(String, String, String)>, cap: usize, hit: TextHit| {
            if list.len() < cap && seen.insert((hit.kind.clone(), hit.rule.clone(), hit.snippet.clone())) {
                list.push(hit);
            }
        };

        // Match block & review wordlists against full compact string in O(N + matches).
        let mut has_block = false;
        let mut has_review = false;
        let mut deterministic = false;

        for pack in &active_br_packs {
            for (tier, matcher) in [("block", &pack.block), ("review", &pack.review)] {
                let Some(ref ac) = matcher.ac else { continue };
                for m in ac.find_overlapping_iter(&norm.compact) {
                    let word = &matcher.words[m.pattern().as_usize()];
                    if requires_ascii_word_boundary(word)
                        && !has_original_ascii_word_boundary(&norm, m.start(), m.end())
                    {
                        continue;
                    }
                    let suppressed = is_whitelisted(m.start(), m.end());
                    let snippet = &norm.compact[m.start()..m.end()];
                    let hit = TextHit {
                        kind: tier.into(),
                        rule: word.clone(),
                        pack: pack.name.clone(),
                        snippet: snippet.to_string(),
                        start: m.start(),
                        end: m.end(),
                        suppressed,
                    };
                    if suppressed {
                        push_hit(&mut suppressed_hits, &mut seen_suppressed, MAX_SUPPRESSED_HITS, hit);
                    } else {
                        if tier == "block" {
                            has_block = true;
                            deterministic = true;
                        } else {
                            has_review = true;
                        }
                        push_hit(&mut hits, &mut seen_hits, MAX_HITS, hit);
                    }
                }
            }
        }

        // Regex rules scan all matches per chunk (capped per chunk) with accurate local whitelist checks.
        if enable_regex {
            let mut search_cursor = 0usize;
            for chunk in &chunks {
                for m in RE_CN_MOBILE.find_iter(chunk).take(MAX_REGEX_PER_CHUNK) {
                    let frag = m.as_str().trim();
                    let kind = if block_contact_info { "block" } else { "review" };
                    if block_contact_info {
                        has_block = true;
                    } else {
                        has_review = true;
                    }
                    push_hit(
                        &mut hits,
                        &mut seen_hits,
                        MAX_HITS,
                        TextHit {
                            kind: kind.into(),
                            rule: "cn_mobile".into(),
                            pack: "regex".into(),
                            snippet: frag.to_string(),
                            start: 0,
                            end: frag.chars().count(),
                            suppressed: false,
                        },
                    );
                }
                for m in RE_CONTACT_SOLICIT.find_iter(chunk).take(MAX_REGEX_PER_CHUNK) {
                    let frag = m.as_str();
                    let frag_compact = normalize_text(frag).compact;
                    let (suppressed, next_pos) = if !frag_compact.is_empty() {
                        let rel = norm.compact[search_cursor..].find(&frag_compact)
                            .map(|off| search_cursor + off)
                            .or_else(|| norm.compact.find(&frag_compact));
                        match rel {
                            Some(s) => (is_whitelisted(s, s + frag_compact.len()), (s + frag_compact.len()).min(norm.compact.len())),
                            None => (false, search_cursor),
                        }
                    } else {
                        (false, search_cursor)
                    };
                    search_cursor = next_pos;
                    let kind = if block_contact_info { "block" } else { "review" };
                    let hit = TextHit {
                        kind: kind.into(),
                        rule: "contact_solicitation".into(),
                        pack: "regex".into(),
                        snippet: frag.to_string(),
                        start: 0,
                        end: frag.chars().count(),
                        suppressed,
                    };
                    if suppressed {
                        push_hit(&mut suppressed_hits, &mut seen_suppressed, MAX_SUPPRESSED_HITS, hit);
                    } else {
                        if block_contact_info {
                            has_block = true;
                        } else {
                            has_review = true;
                        }
                        push_hit(&mut hits, &mut seen_hits, MAX_HITS, hit);
                    }
                }
                for m in RE_URL.find_iter(chunk).take(MAX_REGEX_PER_CHUNK) {
                    let frag = m.as_str();
                    has_review = true;
                    push_hit(
                        &mut hits,
                        &mut seen_hits,
                        MAX_HITS,
                        TextHit {
                            kind: "review".into(),
                            rule: "external_url".into(),
                            pack: "regex".into(),
                            snippet: frag.to_string(),
                            start: 0,
                            end: frag.chars().count(),
                            suppressed: false,
                        },
                    );
                }
            }
        }

        // Duplicate/spam flood check via normalized SHA-256 history.
        if spam_repeat_threshold > 0
            && !norm.compact.is_empty()
            && recent_dup_count >= spam_repeat_threshold
        {
            has_review = true;
            push_hit(
                &mut hits,
                &mut seen_hits,
                MAX_HITS,
                TextHit {
                    kind: "review".into(),
                    rule: "spam_repeat".into(),
                    pack: "spam".into(),
                    snippet: format!("重复出现 {} 次", recent_dup_count),
                    start: 0,
                    end: 0,
                    suppressed: false,
                },
            );
        }

        let (decision, risk_score) = if has_block {
            ("block".to_string(), 0.92)
        } else if has_review {
            ("review".to_string(), 0.55)
        } else {
            ("pass".to_string(), 0.02)
        };

        let elapsed_ms = (start.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
        TextModerationResult {
            decision,
            risk_score,
            deterministic,
            normalized_text: norm.readable.chars().take(500).collect(),
            normalized_hash: norm_hash,
            chunks_checked: chunks.len(),
            hits,
            suppressed_hits,
            elapsed_ms,
        }
    }
}

pub fn valid_pack_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalization_and_whitelist_suppression_work() {
        let norm = normalize_text("加\u{200B}Ｖ*Ｘ １３８-００１３-８０００ 聯繫");
        assert!(norm.compact.contains("加vx"));
        assert!(norm.compact.contains("13800138000"));
        assert!(norm.compact.contains("联系"));

        let modr = TextModerator::load(None).unwrap();
        let packs = vec!["common".into()];

        // Evasion hit.
        let r1 = modr.classify("想赚快钱？加*微*信 138-0013-8000", &packs, true, true, 0, 5);
        assert_eq!(r1.decision, "block");
        assert!(r1.hits.iter().any(|h| h.rule == "cn_mobile"));

        // Whitelist phrase suppresses false positive warning message.
        let r2 = modr.classify("大家注意反诈骗，别信加微信的骗子！", &packs, true, false, 0, 5);
        assert_eq!(r2.decision, "pass");
        assert!(!r2.suppressed_hits.is_empty());

        // Gaming slang passes cleanly.
        let gp = vec!["common".into(), "gaming".into()];
        let r3 = modr.classify("这把杀疯了，爆头太爽我笑死了", &gp, true, false, 0, 5);
        assert_eq!(r3.decision, "pass");

        // Spam repeat elevates to review.
        let r4 = modr.classify("正常评论", &packs, true, false, 5, 5);
        assert_eq!(r4.decision, "review");
        assert!(r4.hits.iter().any(|h| h.rule == "spam_repeat"));
    }

    #[test]
    fn long_text_uses_sliding_windows() {
        let mut s = "普通正常文本。".repeat(250);
        s.push_str("裸聊");
        let modr = TextModerator::load(None).unwrap();
        let r = modr.classify(&s, &["common".into()], true, false, 0, 5);
        assert!(r.chunks_checked > 1);
        assert_eq!(r.decision, "block");
    }

    #[test]
    fn wildcard_merges_block_without_leaking_other_whitelists() {
        let modr = TextModerator::load(None).unwrap();
        // Wildcard block/review catches `gaming`'s "卖外挂" and `common`'s "裸聊".
        let r = modr.classify_with_allowlists(
            "卖外挂联系我",
            &["*".into()],
            &["common".into()],
            true,
            false,
            0,
            5,
        );
        assert_eq!(r.decision, "block");
        assert!(r.hits.iter().any(|h| h.pack == "gaming" && h.rule == "卖外挂"));

        // `gaming` whitelist word "杀疯了" is NOT loaded when allowlists=["common"].
        let r2 = modr.classify_with_allowlists(
            "杀疯了",
            &["*".into()],
            &["common".into()],
            true,
            false,
            0,
            5,
        );
        assert!(r2.suppressed_hits.iter().all(|h| h.pack == "common"));
    }

    #[test]
    fn short_ascii_boundary_long_regex_and_local_whitelist() {
        let tmp_dir = std::env::temp_dir().join(format!("nsfwrs_text_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let modr = TextModerator::load(Some(tmp_dir.clone())).unwrap();
        modr.save_pack("shorttest", &[], &["vx".into()], &[]).unwrap();
        let packs = vec!["common".into(), "shorttest".into()];

        // Short ASCII tokens match on word boundaries (including obfuscated separators),
        // not inside words like "convex".
        let r_hit = modr.classify("add vx now", &packs, true, true, 0, 5);
        assert!(
            r_hit.hits.iter().any(|h| h.pack == "shorttest" && h.rule == "vx"),
            "expected 'add vx now' to match short ASCII token: {:?}",
            r_hit.hits
        );
        let r_obf = modr.classify("add v*x now", &packs, true, true, 0, 5);
        assert!(
            r_obf.hits.iter().any(|h| h.pack == "shorttest" && h.rule == "vx"),
            "expected 'add v*x now' to match short ASCII token: {:?}",
            r_obf.hits
        );
        let r_miss = modr.classify("convex hull optimization", &packs, true, false, 0, 5);
        assert_eq!(r_miss.decision, "pass");
        assert!(r_miss.hits.is_empty(), "unexpected hits in 'convex': {:?}", r_miss.hits);

        // Regex still runs past 60k characters (up to MAX_INPUT_CHARS).
        let mut long = "普通安全内容。".repeat(9_000); // >60k chars
        long.push_str(" 加微13800138000");
        let r_long = modr.classify(&long, &packs, true, true, 0, 5);
        assert_eq!(r_long.decision, "block");
        assert!(r_long.hits.iter().any(|h| h.rule == "cn_mobile"));

        // Whitelist phrase near an earlier occurrence does not suppress a later unwhitelisted hit.
        let text = format!(
            "反诈骗提醒：别信加微信。{}想赚快钱加微信13800138000",
            "正常讨论。".repeat(40)
        );
        let r_local = modr.classify(&text, &packs, true, true, 0, 5);
        assert_eq!(r_local.decision, "block");
        assert!(r_local.hits.iter().any(|h| h.rule == "contact_solicitation"));
        assert!(!r_local.suppressed_hits.is_empty());

        // Long ASCII terms also honor word boundaries (avoid matching inside ordinary words),
        // while still catching standalone and separator-obfuscated forms.
        modr.save_pack(
            "asciitest",
            &["raping".into(), "coons".into()],
            &["heroin".into(), "cialis".into(), "rimming".into(), "twink".into()],
            &[],
        )
        .unwrap();
        let apacks = vec!["asciitest".into()];
        let clean_en = modr.classify(
            "claws scraping sparks; baby raccoons; main heroine; commercialised figurine; brimming blossoms; twinkling stars",
            &apacks,
            false,
            false,
            0,
            5,
        );
        assert_eq!(clean_en.decision, "pass", "unexpected hits: {:?}", clean_en.hits);
        assert!(clean_en.hits.is_empty());

        let bad_en = modr.classify("buy h.e.r.o.i.n now", &apacks, false, false, 0, 5);
        assert!(bad_en.hits.iter().any(|h| h.rule == "heroin"), "{:?}", bad_en.hits);
        let bad_blk = modr.classify("stop raping people", &apacks, false, false, 0, 5);
        assert_eq!(bad_blk.decision, "block");
        assert!(bad_blk.hits.iter().any(|h| h.rule == "raping"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
