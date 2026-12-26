//! Pyfa's Market search syntax and publication-candidate selection.

use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, LazyLock, Mutex},
};

use regex::{Regex, RegexBuilder};
use regex_syntax::ast::{Ast, parse::ParserBuilder};
use serde::Deserialize;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::{
    Issue,
    catalog_browse::{CatalogItem, GameDataLanguage},
    market_jargon::{self, Dictionary},
    raw_search::EnglishSearch,
};

const CANDIDATE_LIMIT: usize = 100;
const CACHE_SIZE: usize = 8;
pub(super) const MAX_SUBSCRIBERS: usize = 8;
const REGEX_SIZE: usize = 256 * 1024;
const REGEX_CACHE_SIZE: usize = 128 * 1024;
const REGEX_NEST_LIMIT: u32 = 32;
const WORD: &str = r"[\p{L}\p{N}_]";

#[derive(Deserialize)]
struct StockSearch {
    category_ids: Vec<u32>,
    group_ids: Vec<u32>,
    jargon: std::collections::HashMap<String, Vec<String>>,
}

static STOCK: LazyLock<StockSearch> = LazyLock::new(|| {
    crate::catalog::packed_table(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/pyfa_market_search.zst"
    )))
});

pub(super) fn is_bundled_key(key: &str) -> bool {
    STOCK.jargon.contains_key(key)
}

type Matches = Arc<[usize]>;
type SearchResult = Result<Matches, Issue>;

#[derive(Clone, PartialEq)]
struct SearchKey {
    jargon_digest: Option<Arc<str>>,
    text: String,
    language: GameDataLanguage,
}

struct Scan {
    key: SearchKey,
    result: watch::Sender<Option<SearchResult>>,
    cancellation: CancellationToken,
}

#[derive(Default)]
struct SearchState {
    cached: VecDeque<(SearchKey, Matches)>,
    active: Option<(Arc<Scan>, usize)>,
}

struct Subscriber {
    state: Arc<Mutex<SearchState>>,
    scan: Arc<Scan>,
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        let mut state = self.state.lock().expect("Market search state lock");
        if let Some((active, count)) = &mut state.active
            && Arc::ptr_eq(active, &self.scan)
        {
            *count -= 1;
            if *count == 0 {
                active.cancellation.cancel();
            }
        }
    }
}

struct Job {
    state: Arc<Mutex<SearchState>>,
    scan: Arc<Scan>,
}

impl Job {
    fn finish(self, result: SearchResult) {
        let mut state = self.state.lock().expect("Market search state lock");
        if !self.scan.cancellation.is_cancelled() {
            if let Ok(matches) = &result {
                state
                    .cached
                    .push_front((self.scan.key.clone(), Arc::clone(matches)));
                state.cached.truncate(CACHE_SIZE);
            }
            self.scan.result.send_replace(Some(result));
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.state.lock().expect("Market search state lock").active = None;
    }
}

enum Admission {
    Cached(Matches),
    Read(Subscriber, Option<Job>),
}

// Each name in the pinned Market occupies one line. A required expression
// that cannot consume a newline can select matching rows in one pass.
// Verify all remaining AND terms on the original individual names.
struct MarketNames {
    language: GameDataLanguage,
    text: String,
    ends: Vec<u32>,
}

pub(super) struct MarketSearch {
    candidates: Vec<usize>,
    names: Mutex<Option<MarketNames>>,
    state: Arc<Mutex<SearchState>>,
}

impl MarketSearch {
    pub(super) fn new(items: &[CatalogItem]) -> Self {
        let candidates = items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                STOCK.category_ids.contains(&item.category_id)
                    || STOCK.group_ids.contains(&item.group_id)
            })
            .map(|(index, _)| index)
            .collect();
        Self {
            candidates,
            names: Mutex::default(),
            state: Arc::default(),
        }
    }

    fn admit(
        &self,
        key: SearchKey,
        cancellation: &CancellationToken,
        join: bool,
    ) -> Result<Admission, Issue> {
        check_cancelled(cancellation)?;
        let mut state = self.state.lock().expect("Market search state lock");
        if let Some(position) = state.cached.iter().position(|(stored, _)| *stored == key) {
            let entry = state.cached.remove(position).expect("cached Market result");
            let indices = Arc::clone(&entry.1);
            state.cached.push_front(entry);
            return Ok(Admission::Cached(indices));
        }
        if let Some((scan, subscribers)) = &mut state.active {
            if !join || scan.key != key || scan.cancellation.is_cancelled() {
                return Err(busy(
                    "A catalog scan is in progress. Retry the Market search after it completes.",
                ));
            }
            if *subscribers == MAX_SUBSCRIBERS {
                return Err(busy(
                    "Eight requests already share this Market scan. Retry after it completes.",
                ));
            }
            *subscribers += 1;
            return Ok(Admission::Read(
                Subscriber {
                    state: Arc::clone(&self.state),
                    scan: Arc::clone(scan),
                },
                None,
            ));
        }
        let scan = Arc::new(Scan {
            key,
            result: watch::channel(None).0,
            cancellation: CancellationToken::new(),
        });
        let subscriber = Subscriber {
            state: Arc::clone(&self.state),
            scan: Arc::clone(&scan),
        };
        let job = Job {
            state: Arc::clone(&self.state),
            scan: Arc::clone(&scan),
        };
        state.active = Some((scan, 1));
        Ok(Admission::Read(subscriber, Some(job)))
    }

    pub(super) fn read(
        &self,
        text: &str,
        language: GameDataLanguage,
        jargon: Option<&Dictionary>,
        work: impl FnOnce(&CancellationToken) -> SearchResult,
    ) -> SearchResult {
        let cancellation = CancellationToken::new();
        match self.admit(
            SearchKey {
                text: text.to_owned(),
                language,
                jargon_digest: jargon.map(|values| values.digest.clone()),
            },
            &cancellation,
            false,
        )? {
            Admission::Cached(matches) => Ok(matches),
            Admission::Read(_subscriber, Some(job)) => {
                let result = work(&job.scan.cancellation);
                job.finish(result.clone());
                result
            }
            Admission::Read(_, None) => unreachable!("Synchronous Market reads do not subscribe"),
        }
    }

    pub(super) async fn read_async(
        &self,
        text: &str,
        language: GameDataLanguage,
        jargon: Option<&Dictionary>,
        cancellation: &CancellationToken,
        work: impl FnOnce(&str, GameDataLanguage, &CancellationToken) -> SearchResult + Send + 'static,
    ) -> SearchResult {
        let (subscriber, job) = match self.admit(
            SearchKey {
                text: text.to_owned(),
                language,
                jargon_digest: jargon.map(|values| values.digest.clone()),
            },
            cancellation,
            true,
        )? {
            Admission::Cached(matches) => return Ok(matches),
            Admission::Read(subscriber, job) => (subscriber, job),
        };
        let mut receiver = subscriber.scan.result.subscribe();
        if let Some(job) = job {
            tokio::spawn(async move {
                let scan = Arc::clone(&job.scan);
                let result = tokio::task::spawn_blocking(move || {
                    work(&scan.key.text, scan.key.language, &scan.cancellation)
                })
                .await
                .unwrap_or_else(|_| Err(read_failed()));
                job.finish(result);
            });
        }
        // Subscribe can race with completion. Read the current value before waiting.
        loop {
            check_cancelled(cancellation)?;
            if let Some(result) = receiver.borrow_and_update().clone() {
                return result;
            }
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(cancelled()),
                result = receiver.changed() => result.map_err(|_| read_failed())?,
            }
        }
    }

    pub(super) fn scan<'a>(
        &self,
        language: GameDataLanguage,
        text: &str,
        jargon: Option<&Dictionary>,
        english: impl FnOnce() -> &'a EnglishSearch,
        name: impl Fn(usize) -> Option<&'a str>,
        cancellation: &CancellationToken,
    ) -> SearchResult {
        let mut matching = Vec::new();
        if let Some(query) = Query::parse(text, language, jargon, cancellation)? {
            // Stock SQLite scans the verified Market population in type ID order,
            // applies the 100-row limit and only then checks publication.
            let mut visit = |index: usize| {
                if name(index).is_some_and(|s| query.terms.iter().all(|t| t.matches(s))) {
                    matching.push(index);
                }
                matching.len() < CANDIDATE_LIMIT
            };
            if let Some((first, rest)) = query.english.split_first() {
                check_cancelled(cancellation)?;
                let raw = english();
                check_cancelled(cancellation)?;
                let indices = raw.find(first)?;
                for &index in indices.iter() {
                    check_cancelled(cancellation)?;
                    if self.candidates.binary_search(&index).is_err()
                        || rest.iter().any(|word| !raw.name(index).contains(word))
                    {
                        continue;
                    }
                    if !visit(index) {
                        break;
                    }
                }
            } else if let Some(first) = query.line_pattern {
                // Admission permits one active search. Keep just its last language,
                // separate from the shared scan state used by concurrent subscribers.
                let mut cache = self.names.lock().expect("Market language");
                if cache.as_ref().is_none_or(|n| n.language != language) {
                    let mut text = String::new();
                    let mut ends = Vec::with_capacity(self.candidates.len());
                    for &index in &self.candidates {
                        check_cancelled(cancellation)?;
                        text.push_str(name(index).unwrap_or_default());
                        text.push('\n');
                        ends.push(u32::try_from(text.len()).expect("pinned Market names"));
                    }
                    *cache = Some(MarketNames {
                        language,
                        text,
                        ends,
                    });
                }
                let names = cache.as_ref().unwrap();
                let mut offset = 0;
                while let Some(hit) = first.find_at(&names.text, offset) {
                    check_cancelled(cancellation)?;
                    let row = names
                        .ends
                        .partition_point(|&end| end as usize <= hit.start());
                    if !visit(self.candidates[row]) {
                        break;
                    }
                    offset = names.ends[row] as usize;
                }
            } else {
                for &index in &self.candidates {
                    check_cancelled(cancellation)?;
                    if !visit(index) {
                        break;
                    }
                }
            }
        }
        check_cancelled(cancellation)?;
        Ok(matching.into())
    }
}

fn busy(detail: &str) -> Issue {
    Issue::new("market_search_busy", "text", detail, true)
}

pub(super) fn read_failed() -> Issue {
    Issue::new("read_failed", "text", "Market search stopped.", true)
}

pub(super) fn cancelled() -> Issue {
    Issue::new("cancelled", "text", "Market search was cancelled.", true)
}

pub(super) fn check_cancelled(cancellation: &CancellationToken) -> Result<(), Issue> {
    if cancellation.is_cancelled() {
        return Err(cancelled());
    }
    Ok(())
}

struct Query {
    english: Vec<String>,
    terms: Vec<Pattern>,
    line_pattern: Option<Regex>,
}

impl Query {
    fn parse(
        text: &str,
        language: GameDataLanguage,
        dictionary: Option<&Dictionary>,
        cancellation: &CancellationToken,
    ) -> Result<Option<Self>, Issue> {
        // The stock search box reads the first line and reselects its group
        // instead of searching when removing the two wildcard characters leaves nothing.
        let text = text.split(['\r', '\n']).next().unwrap_or_default();
        if text.chars().all(|character| matches!(character, '*' | '?')) {
            return Ok(None);
        }
        let (tokens, custom_regex) = if text
            .trim_start_matches(whitespace)
            .get(..3)
            .is_some_and(|s| s.eq_ignore_ascii_case("re:"))
        {
            // Pyfa detects the prefix after trimming, then slices the original text.
            let body = &text[text
                .char_indices()
                .nth(3)
                .map_or(text.len(), |(pos, _)| pos)..];
            regex_tokens(body).map_or_else(|| (normal_tokens(body), false), |tokens| (tokens, true))
        } else {
            (normal_tokens(text), false)
        };
        let expanded = tokens
            .iter()
            .map(|token| {
                let key = token.to_lowercase();
                match dictionary.and_then(|file| file.terms.get(&key)) {
                    Some(values) => Some((values, true)),
                    None => STOCK.jargon.get(&key).map(|values| (values, false)),
                }
            })
            .collect::<Vec<_>>();
        let length = tokens
            .iter()
            .zip(&expanded)
            .map(|(token, jargon)| {
                jargon.map_or_else(
                    || token.chars().count(),
                    |(alts, _)| {
                        1 + alts
                            .iter()
                            .map(|alt| alt.chars().count() + 1)
                            .sum::<usize>()
                    },
                )
            })
            .sum::<usize>()
            + tokens.len().saturating_sub(1);
        if length < 3 && !tokens.iter().any(|token| token.chars().any(cjk)) {
            return Ok(None);
        }
        let mut seen = HashSet::new();
        let mut patterns = Vec::new();
        let mut first = None;
        let mut english = Vec::new();
        for (token, jargon) in tokens.iter().zip(expanded) {
            check_cancelled(cancellation)?;
            if seen.insert(token.as_str()) {
                if !custom_regex
                    && jargon.is_none()
                    && language == GameDataLanguage::En
                    && let Some(literal) = english_substring(token)
                {
                    english.push(literal.to_ascii_lowercase());
                    continue;
                }
                let pattern = match jargon {
                    Some((alternatives, false)) => Pattern::jargon(alternatives),
                    Some((alternatives, true)) => {
                        // Only pinned expressions may take the trusted jargon path.
                        let pattern = format!("({})", alternatives.join("|"));
                        Pattern::request(&pattern, true).map_err(|_| market_jargon::unsupported(
                            "A selected user_jargon.yaml replacement exceeds the supported Market regex syntax or size.",
                        ))?
                    }
                    None => Pattern::request(token, custom_regex)?,
                };
                // Only normal search-box terms and the fixed, unguarded stock
                // expressions are confined to one name. A user expression
                // may inspect the boundaries, span lines, or match no bytes.
                let rank = match jargon {
                    None if !custom_regex => Some(if token.contains('\\') { 1 } else { 2 }),
                    Some((_, false)) if pattern.guarded.is_empty() => Some(0),
                    _ => None,
                };
                if english.is_empty()
                    && let Some(rank) = rank
                {
                    let priority = (rank, token.len());
                    if first.is_none_or(|(prior, _)| priority > prior)
                        && pattern.regex.as_ref().is_some_and(|r| !r.is_match(""))
                    {
                        first = Some((priority, patterns.len()));
                    }
                }
                patterns.push(pattern);
            }
        }
        if let Some((longest, _)) = english
            .iter()
            .enumerate()
            .max_by_key(|(_, term)| term.len())
        {
            english.swap(0, longest);
            first = None;
        }
        let line_pattern = first.and_then(|(_, index)| patterns.swap_remove(index).regex);
        Ok(Some(Self {
            english,
            terms: patterns,
            line_pattern,
        }))
    }
}

// English raw and Market search agree on ASCII literals for the pinned
// names. On an unanchored search one optional wildcard at either edge
// can always consume zero characters. Keep escapes, interior wildcards
// and longer repetitions on the size-limited regex path.
fn english_substring(token: &str) -> Option<&str> {
    let core = token
        .strip_prefix(r"\w*")
        .or_else(|| token.strip_prefix(r"\w?"))
        .unwrap_or(token);
    let core = core
        .strip_suffix(r"\w*")
        .or_else(|| core.strip_suffix(r"\w?"))
        .unwrap_or(core);
    (!core.is_empty() && core.is_ascii() && !core.contains('\\')).then_some(core)
}

fn whitespace(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\u{1c}'..='\u{1f}')
}

fn cjk(character: char) -> bool {
    // Several bounds in pinned Pyfa use a four-digit Python Unicode escape
    // followed by a literal hex digit. A single-character string sorts before
    // the two-character lower bound and at or before the upper bound's first character.
    matches!(character,
        '\u{4e00}'..='\u{9fff}' | '\u{3400}'..='\u{4dbf}' | '\u{2001}'..='\u{2a6d}' |
        '\u{2a71}'..='\u{2b73}' | '\u{2b75}'..='\u{2b81}' | '\u{2b83}'..='\u{2cea}' |
        '\u{f900}'..='\u{faff}' | '\u{2f81}'..='\u{2fa1}' | '\u{ac00}'..='\u{d7af}')
}

fn normal_tokens(text: &str) -> Vec<String> {
    text.split(whitespace)
        .filter(|token| !token.is_empty())
        .map(|token| {
            let mut pattern = String::new();
            for character in token.chars() {
                match character {
                    '*' => pattern.push_str(r"\w*"),
                    '?' => pattern.push_str(r"\w?"),
                    _ => {
                        // Match the stock escaping before looking up a whole jargon token.
                        if r"()[]{}+-|^$\.&~#".contains(character) {
                            pattern.push('\\');
                        }
                        pattern.push(character);
                    }
                }
            }
            pattern
        })
        .collect()
}

// Split AND terms at whitespace outside groups and classes. An unmatched
// closing delimiter or nested square brackets take Pyfa's literal fallback.
fn regex_tokens(text: &str) -> Option<Vec<String>> {
    let mut groups = 0usize;
    let mut in_class = false;
    let mut escaped = false;
    let mut tokens = Vec::new();
    let mut start = 0;
    for (index, character) in text.char_indices() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match character {
            '\\' => escaped = true,
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '[' | ']' => return None,
            '(' if !in_class => groups += 1,
            ')' if !in_class => groups = groups.checked_sub(1)?,
            _ if !in_class && groups == 0 && whitespace(character) => {
                if index > start {
                    tokens.push(text[start..index].to_owned());
                }
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    if start < text.len() {
        tokens.push(text[start..].to_owned());
    }
    Some(tokens)
}

fn validate_user_regex(pattern: &str) -> Result<(), &'static str> {
    if pattern.contains(['İ', 'ı']) {
        return Err("Dotted or dotless I is unavailable in Market regex. Use i or omit re:.");
    }
    let mut characters = pattern.char_indices();
    let mut in_class = false;
    let mut global_flags_end = 0;
    while let Some((index, character)) = characters.next() {
        let remainder = &pattern[index..];
        match character {
            '\\' => {
                let Some((offset, escape)) = characters.next() else {
                    return Err("Finish the Market regex escape after the backslash.");
                };
                validate_escape(escape, &pattern[offset + escape.len_utf8()..], in_class)?;
            }
            '[' if !in_class => in_class = true,
            '[' => return Err("Nested Market regex character classes are unavailable."),
            ']' if in_class => in_class = false,
            '&' | '-' | '~'
                if in_class && remainder.as_bytes().get(1) == Some(&(character as u8)) =>
            {
                return Err(
                    "Double &, - and ~ inside Market regex character classes are unavailable.",
                );
            }
            '(' if !in_class => {
                let Some(group) = remainder.strip_prefix("(?") else {
                    continue;
                };
                if group.starts_with(':') {
                    continue;
                }
                let Some(end) = group.find([':', ')']) else {
                    return Err("Use a complete group in Market regex.");
                };
                let flags = &group[..end];
                let (set, unset) = flags.split_once('-').unwrap_or((flags, ""));
                if flags.is_empty()
                    || set.chars().any(|flag| !"imsu".contains(flag))
                    || unset.chars().any(|flag| !"ims".contains(flag))
                {
                    return Err(
                        "Market regex supports plain and noncapturing groups and the i, m, s and u flags. Lookarounds, named groups, and verbose x mode are unavailable.",
                    );
                }
                if group[end..].starts_with(')') {
                    if index != global_flags_end || !unset.is_empty() {
                        return Err(
                            "Use global Market regex flags at the start of a term or scope them with (?flags:...).",
                        );
                    }
                    global_flags_end = index + end + 3;
                }
            }
            '*' | '+' | '?' | '}' if !in_class && remainder.as_bytes().get(1) == Some(&b'+') => {
                return Err("Possessive quantifiers are unavailable in Market regex.");
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_escape(escape: char, trailing: &str, in_class: bool) -> Result<(), &'static str> {
    let digits = match escape {
        'x' => 2,
        'u' => 4,
        'U' => 8,
        'A' | 'Z' | 'b' | 'B' if in_class || trailing.starts_with('{') => {
            return Err(
                "Use Market regex anchors and word boundaries outside classes and repetitions.",
            );
        }
        'A' | 'Z' | 'b' | 'B' | 'd' | 'D' | 's' | 'S' | 'w' | 'W' | 'a' | 'f' | 'n' | 'r' | 't'
        | 'v' => return Ok(()),
        c if c.is_ascii_punctuation() || whitespace(c) => return Ok(()),
        _ => {
            return Err(
                "Use Python character classes, anchors and literal escapes in Market regex. Backreferences, octal escapes and other escapes are unavailable.",
            );
        }
    };
    let code = trailing
        .get(..digits)
        .filter(|code| code.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let Some(code) = code.and_then(|code| u32::from_str_radix(code, 16).ok()) else {
        return Err("Use a fixed-width Python hex escape in Market regex.");
    };
    if matches!(code, 0x130 | 0x131) {
        return Err("Dotted or dotless I is unavailable in Market regex. Use i or omit re:.");
    }
    Ok(())
}

fn translate_escapes(pattern: &str) -> String {
    let mut translated = String::new();
    let mut characters = pattern.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            translated.push(character);
            continue;
        }
        match characters.next() {
            Some('w') => translated.push_str(WORD),
            Some('W') => translated.push_str(r"[^\p{L}\p{N}_]"),
            Some('s') => translated.push_str(r"[\p{White_Space}\x1c-\x1f]"),
            Some('S') => translated.push_str(r"[^\p{White_Space}\x1c-\x1f]"),
            Some('Z') => translated.push_str(r"\z"),
            Some(' ') => translated.push(' '),
            Some(escaped) => {
                translated.push('\\');
                translated.push(escaped);
            }
            None => translated.push('\\'),
        }
    }
    translated
}

fn validate_repetitions(expression: &Ast, pattern: &str) -> Result<(), &'static str> {
    let children = match expression {
        Ast::Repetition(repetition) => {
            // Rust accepts spaces around counts. Pyfa treats those braces literally.
            let span = &repetition.op.span;
            if pattern[span.start.offset..span.end.offset].contains(whitespace) {
                return Err("Use repetition counts without spaces or escape literal braces.");
            }
            let target = repetition.ast.as_ref();
            if matches!(target, Ast::Assertion(_) | Ast::Repetition(_)) {
                return Err("Group an assertion or repetition before applying a regex quantifier.");
            }
            std::slice::from_ref(target)
        }
        Ast::Group(group) => std::slice::from_ref(group.ast.as_ref()),
        Ast::Alternation(alternation) => &alternation.asts,
        Ast::Concat(concat) => &concat.asts,
        _ => return Ok(()),
    };
    children
        .iter()
        .try_for_each(|child| validate_repetitions(child, pattern))
}

fn compile(pattern: &str) -> Result<Regex, regex::Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(REGEX_SIZE)
        .dfa_size_limit(REGEX_CACHE_SIZE)
        .nest_limit(REGEX_NEST_LIMIT)
        .build()
}

struct Pattern {
    regex: Option<Regex>,
    guarded: Vec<GuardedAlternative>,
}

impl Pattern {
    fn request(token: &str, custom_regex: bool) -> Result<Self, Issue> {
        let issue = |detail| Issue::new("invalid_market_regex", "text", detail, false);
        if custom_regex {
            validate_user_regex(token).map_err(|detail| issue(detail.to_owned()))?;
        }
        let mut pattern = translate_escapes(token);
        if custom_regex {
            // Validate the parsed structure before compilation. Rust permits
            // nested quantifiers on bare assertions and repetitions that Python rejects.
            let expression = ParserBuilder::new()
                .nest_limit(REGEX_NEST_LIMIT)
                .build()
                .parse(&pattern)
                .map_err(|error| issue(format!("Invalid Market regex. {error}")))?;
            validate_repetitions(&expression, &pattern)
                .map_err(|detail| issue(detail.to_owned()))?;
        } else if pattern.contains(['İ', 'ı']) {
            // Python IGNORECASE folds all four I forms. Neither non-ASCII form
            // occurs in the pinned name columns. Jargon lookup precedes this fold.
            pattern = pattern.replace(['İ', 'ı'], "i");
        }
        let regex = compile(&pattern).map_err(|error| {
            issue(match error {
                regex::Error::CompiledTooBig(_) => {
                    "Market regex exceeds the compiled size limit. Use a smaller repetition or a more specific pattern.".to_owned()
                }
                _ if custom_regex => {
                    format!("This Market regex is invalid or uses unsupported syntax. Use literals, classes, groups, alternation or repetition. Python lookarounds and backreferences are unavailable. {error}")
                }
                _ => format!("The Market wildcard pattern is too complex. {error}"),
            })
        })?;
        Ok(Self {
            regex: Some(regex),
            guarded: Vec::new(),
        })
    }

    fn jargon(alternatives: &[String]) -> Self {
        let mut regular = Vec::new();
        let mut guarded = Vec::new();
        for alternative in alternatives {
            if alternative.contains("(?<!") {
                guarded.push(GuardedAlternative::compile(alternative));
            } else {
                regular.push(alternative.as_str());
            }
        }
        Self {
            regex: (!regular.is_empty()).then(|| {
                compile(&format!("(?m){}", regular.join("|"))).expect("valid pinned Market jargon")
            }),
            guarded,
        }
    }

    fn matches(&self, name: &str) -> bool {
        self.regex
            .as_ref()
            .is_some_and(|regex| regex.is_match(name))
            || self.guarded.iter().any(|pattern| pattern.matches(name))
    }
}

// The bundled jargon has fixed literal negative lookbehinds. In a guarded
// alternative they precede the suffix and may also precede the first fragment.
// Keep those assertions outside the regular expression engine.
struct GuardedAlternative {
    prefix: Option<GuardedFragment>,
    suffix: GuardedFragment,
}

impl GuardedAlternative {
    fn compile(alternative: &str) -> Self {
        let mut fragments = Vec::new();
        let mut exclusions = Vec::new();
        let mut remaining = alternative;
        while let Some((preceding, assertion)) = remaining.split_once("(?<!") {
            if !preceding.is_empty() {
                let anchored = format!("(?:{preceding})\\z");
                fragments.push(GuardedFragment::compile(
                    &anchored,
                    std::mem::take(&mut exclusions),
                ));
            }
            let (excluded, rest) = assertion.split_once(')').expect("pinned jargon assertion");
            assert!(
                !excluded.is_empty()
                    && excluded
                        .bytes()
                        .all(|byte| { byte.is_ascii_alphabetic() || matches!(byte, b' ' | b'-') })
            );
            exclusions.push(excluded.to_owned());
            remaining = rest;
        }
        assert!(fragments.len() <= 1 && !remaining.is_empty());
        Self {
            prefix: fragments.pop(),
            suffix: GuardedFragment::compile(remaining, exclusions),
        }
    }

    fn matches(&self, name: &str) -> bool {
        self.suffix.find(name, |offset| {
            self.prefix
                .as_ref()
                .is_none_or(|prefix| prefix.find(&name[..offset], |_| true))
        })
    }
}

struct GuardedFragment {
    expression: Regex,
    exclusions: Vec<String>,
}

impl GuardedFragment {
    fn compile(expression: &str, exclusions: Vec<String>) -> Self {
        Self {
            expression: compile(expression).expect("valid pinned Market jargon fragment"),
            exclusions,
        }
    }

    fn find(&self, name: &str, accepts: impl Fn(usize) -> bool) -> bool {
        let mut next = 0;
        while let Some(matched) = self.expression.find_at(name, next) {
            let start = matched.start();
            if self.exclusions.iter().all(|excluded| {
                !start
                    .checked_sub(excluded.len())
                    .and_then(|before| name.get(before..start))
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(excluded))
            }) && accepts(start)
            {
                return true;
            }
            let Some(character) = name[start..].chars().next() else {
                break;
            };
            next = start + character.len_utf8();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_and_stock_terms_skip_unrelated_names_on_the_next_scan() {
        let mut search = MarketSearch::new(&[]);
        search.candidates = (0..10_000).collect();
        let visits = std::cell::Cell::new(0usize);
        let name = |row| {
            visits.set(visits.get() + 1);
            Some(match row {
                203 => "10MN Afterburner II",
                400 => "Navy",
                401 => "Missile",
                493 => "MWD",
                590 => "AB Amplifier",
                601 => "Navy Missile",
                605 => "Navy-Missile",
                _ => "Unrelated",
            })
        };
        let cancellation = CancellationToken::new();
        let raw = EnglishSearch::new(search.candidates.iter().map(|&i| name(i).unwrap()));
        let scan = |term| {
            search
                .scan(
                    GameDataLanguage::En,
                    term,
                    None,
                    || &raw,
                    name,
                    &cancellation,
                )
                .unwrap()
        };
        assert_eq!(
            &*scan("Unrel*ted"),
            &(0..CANDIDATE_LIMIT).collect::<Vec<_>>()
        );
        for (term, expected) in [
            ("N*vy", &[400, 601, 605][..]),
            ("navy*missile", &[]),
            ("Navy-M?ssile", &[605]),
            ("mwd", &[493]),
            ("ab", &[203, 590]),
            ("t2", &[203]),
        ] {
            visits.set(0);
            assert_eq!(&*scan(term), expected, "{term}");
            assert!(
                visits.get() <= expected.len(),
                "{term} visited {} names",
                visits.get()
            );
        }
    }

    #[test]
    fn a_cancelled_market_scan_stops_between_index_preparation_and_lookup() {
        let search = MarketSearch::new(&[]);
        let cancellation = CancellationToken::new();
        let english = EnglishSearch::new(["shield"].into_iter());
        let error = search
            .scan(
                GameDataLanguage::En,
                "shield",
                None,
                || {
                    cancellation.cancel();
                    &english
                },
                |_| panic!("visited a name after cancellation"),
                &cancellation,
            )
            .unwrap_err();
        assert_eq!(error.code, "cancelled");
        assert_eq!(english.query_count(), 0);
    }

    #[test]
    fn market_rejects_spaces_inside_repetition_counts() {
        assert!(Pattern::request("(Shield{1} Booster)", true).is_ok());
        assert!(Pattern::request("(Shield{ 1 } Booster)", true).is_err());
        assert!(Pattern::request(r"(Shield\{ 1 \} Booster)", true).is_ok());
    }

    #[test]
    fn shared_scan_survives_one_subscriber_and_retains_lane_until_all_cancelled_work_exits() {
        let search = MarketSearch::new(&[]);
        let caller = CancellationToken::new();
        let key = |text: &str| SearchKey {
            text: text.to_owned(),
            language: GameDataLanguage::En,
            jargon_digest: None,
        };
        let Admission::Read(first, Some(job)) = search.admit(key("shared"), &caller, true).unwrap()
        else {
            panic!("first subscriber must start the work");
        };
        let subscribers: Vec<_> = (1..MAX_SUBSCRIBERS)
            .map(|_| {
                let Admission::Read(subscriber, None) =
                    search.admit(key("shared"), &caller, true).unwrap()
                else {
                    panic!("identical requests must subscribe to one scan");
                };
                subscriber
            })
            .collect();
        assert!(
            matches!(search.admit(key("shared"), &caller, true), Err(issue) if issue.retryable)
        );
        drop(first);
        assert!(!job.scan.cancellation.is_cancelled());
        drop(subscribers);
        assert!(job.scan.cancellation.is_cancelled());
        assert!(matches!(search.admit(key("new"), &caller, true), Err(issue) if issue.retryable));
        job.finish(Ok(Arc::from([12])));
        assert!(matches!(
            search.admit(key("shared"), &caller, true),
            Ok(Admission::Read(_, Some(_)))
        ));
    }
}
