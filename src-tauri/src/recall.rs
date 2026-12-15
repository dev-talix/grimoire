//! Rank visible notes by keyword and, when installed, Apple's offline sentence model.
const STOPWORDS: &[&str] = &[
    "a", "about", "after", "all", "also", "an", "and", "any", "are", "as", "at", "be", "been",
    "before", "being", "but", "by", "can", "could", "did", "do", "does", "each", "for", "from",
    "had", "has", "have", "he", "her", "here", "him", "his", "how", "i", "if", "in", "into", "is",
    "it", "its", "just", "me", "more", "most", "my", "no", "not", "of", "on", "or", "our", "out",
    "over", "she", "should", "so", "some", "still", "than", "that", "the", "their", "them", "then",
    "there", "these", "they", "this", "those", "to", "too", "up", "us", "very", "was", "we",
    "were", "what", "when", "where", "which", "who", "why", "will", "with", "would", "you",
    "your",
];

fn terms(query: &str) -> Vec<String> {
    let mut terms = Vec::new();
    for raw in query.split_whitespace() {
        let word = raw.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
        if !word.is_empty() && !STOPWORDS.contains(&word.as_str()) && !terms.contains(&word) {
            terms.push(word);
        }
        if terms.len() == 16 {
            break;
        }
    }
    terms
}

fn literal(text: &str, word: &str) -> bool {
    if !word.is_ascii() {
        return text.contains(word);
    }
    let part = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word).any(|(i, _)| {
        !text[..i].chars().next_back().is_some_and(part) && !text[i+word.len()..].chars().next().is_some_and(part)
    })
}

fn lexical(words: &[String], text: &str) -> f64 {
    let text = text.to_lowercase();
    let hits = words.iter().filter(|w| literal(&text, w)).count();
    if hits == 0 { return 0.0; }
    hits as f64 / words.len() as f64
}

/// Earlier entries win ties. Callers pass only entries the familiar can see, newest first.
pub fn ranked(query: &str, texts: &[String], limit: usize) -> Vec<usize> {
    let query = query.trim();
    if limit == 0 || texts.is_empty() || query.is_empty() {
        return Vec::new();
    }
    let words = terms(query);
    if words.is_empty() {
        return Vec::new();
    }
    let mut scores: Vec<_> = texts.iter().map(|text| lexical(&words, text)).collect();
    // Don't let the model turn an unknown ticket number or file path into a plausible match.
    #[cfg(target_os = "macos")]
    if words.iter().any(|w| w.chars().all(char::is_alphabetic)) {
        native::score(query, texts, &mut scores);
    }
    let mut hits: Vec<_> = (0..scores.len()).filter(|&i| scores[i] >= 0.15).collect();
    hits.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    hits.truncate(limit);
    hits
}

#[cfg(target_os = "macos")]
mod native {
    use sha2::{Digest, Sha256};
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send, sel};
    use objc2_foundation::NSString;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[link(name = "NaturalLanguage", kind = "framework")]
    extern "C" {}

    const MAX_EMBED_DIM: usize = 65_536;
    const MAX_SEGMENT_CHARS: usize = 320;
    const MAX_EMBED_CALLS: usize = 160;
    /// Synthetic nonsense probes used once per loaded model to estimate its out-of-vocabulary
    /// direction. Projecting this direction out prevents unrelated code/gibberish strings from
    /// collapsing to high cosine similarity in Apple's NLEmbedding space.
    const UNK_PROBES: [&str; 3] = [
        "zxqjv bnmkl pwrty",
        "vbnmq lkjhx zxcvb",
        "qwrty plkjh mnbvc",
    ];

    struct CachedModel {
        obj: Retained<AnyObject>,
        dim: usize,
        unk_dir: Option<Vec<f32>>,
        cache: HashMap<[u8; 32], Vec<f32>>,
    }

    // SAFETY: `CachedModel` is stored exclusively inside `MODEL`'s `Mutex`, so no `NLEmbedding`
    // instance is ever accessed concurrently from multiple threads.
    unsafe impl Send for CachedModel {}

    static MODEL: Mutex<Option<(String, CachedModel)>> = Mutex::new(None);

    impl CachedModel {
        fn load(language: &str) -> Option<Self> {
            let cls = class!(NLEmbedding);
            // SAFETY: Class method check on `NLEmbedding`; safe even on macOS 10.15 where
            // `sentenceEmbeddingForLanguage:` did not yet exist.
            let supported: Bool =
                unsafe { msg_send![cls, respondsToSelector: sel!(sentenceEmbeddingForLanguage:)] };
            if !supported.as_bool() {
                return None;
            }

            let ns_lang = NSString::from_str(language);
            // SAFETY: Synchronous lookup of an already-installed offline NLEmbedding model.
            // Returns nil when unavailable and does not request network downloads.
            let obj: Option<Retained<AnyObject>> =
                unsafe { msg_send![cls, sentenceEmbeddingForLanguage: &*ns_lang] };
            let obj = obj?;

            // SAFETY: `dimension` is a readonly NSUInteger property on NLEmbedding.
            let dim: usize = unsafe { msg_send![&*obj, dimension] };
            if dim == 0 || dim > MAX_EMBED_DIM {
                return None;
            }

            let mut model = Self {
                obj,
                dim,
                unk_dir: None,
                cache: HashMap::new(),
            };
            model.unk_dir = model.estimate_unk_direction();
            Some(model)
        }

        fn raw_unit_vector(&self, text: &str) -> Option<Vec<f32>> {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return None;
            }
            let ns_text = NSString::from_str(trimmed);
            let mut buf = vec![0.0f32; self.dim];
            // SAFETY: `buf` has length `self.dim`, matching `NLEmbedding.dimension`, and `ns_text`
            // is a valid non-null NSString.
            let ok: Bool = unsafe {
                msg_send![&*self.obj, getVector: buf.as_mut_ptr(), forString: &*ns_text]
            };
            if !ok.as_bool() {
                return None;
            }
            normalize_in_place(&mut buf).then_some(buf)
        }

        fn estimate_unk_direction(&self) -> Option<Vec<f32>> {
            let mut sum = vec![0.0f32; self.dim];
            let mut count = 0usize;
            for probe in UNK_PROBES {
                if let Some(vec) = self.raw_unit_vector(probe) {
                    for (acc, v) in sum.iter_mut().zip(&vec) {
                        *acc += *v;
                    }
                    count += 1;
                }
            }
            (count > 0 && normalize_in_place(&mut sum)).then_some(sum)
        }

        /// Returns a unit vector with the model's OOV direction projected out (not re-normalized,
        /// so mostly-OOV strings shrink smoothly toward zero rather than amplifying noise).
        fn embed(&self, text: &str) -> Option<Vec<f32>> {
            let mut vec = self.raw_unit_vector(text)?;
            if let Some(ref unk) = self.unk_dir {
                let proj = dot(&vec, unk) as f32;
                for (x, u) in vec.iter_mut().zip(unk) {
                    *x -= proj * *u;
                }
            }
            Some(vec)
        }
    }

    pub(super) fn score(query: &str, texts: &[String], scores: &mut [f64]) {
        autoreleasepool(|_| {
            let Some(lang) = detect_language(query, texts) else { return };
            let Ok(mut guard) = MODEL.lock() else { return };
            if guard.as_ref().is_none_or(|(name, _)| *name != lang) {
                let Some(model) = CachedModel::load(&lang) else { return };
                *guard = Some((lang, model));
            }
            let Some((_, model)) = guard.as_mut() else { return };
            let Some(query) = model.embed(clip_chars(query, MAX_SEGMENT_CHARS)) else { return };
            let mut remaining = MAX_EMBED_CALLS - 1;
            for (text, score) in texts.iter().zip(scores) {
                let mut best = 0.0_f64;
                let segments = if texts.len() <= 40 { 3 } else { 1 };
                for sentence in text.split_terminator(['\n', '!', '?']).map(str::trim).filter(|s| !s.is_empty()).take(segments) {
                    let sentence = clip_chars(sentence, MAX_SEGMENT_CHARS);
                    let key: [u8;32] = Sha256::digest(sentence.as_bytes()).into();
                    if !model.cache.contains_key(&key) {
                        if remaining == 0 { continue; }
                        remaining -= 1;
                        let Some(vector) = model.embed(sentence) else { continue };
                        if model.cache.len() >= 2048 {
                            model.cache.clear();
                        }
                        model.cache.insert(key, vector);
                    }
                    best = best.max(dot(&query, &model.cache[&key]));
                }
                // Ignore weak similarities. Keep exact terms ahead of paraphrases.
                let similarity = ((best - 0.25) / 0.55).clamp(0.0, 1.0);
                *score += (1.0 - *score) * 0.82 * similarity;
            }
        });
    }

    fn clip_chars(text: &str, max: usize) -> &str {
        text.char_indices().nth(max).map_or(text, |(i, _)| &text[..i])
    }

    /// Detects the dominant language using the query plus a small sample of candidates when the
    /// query is short, because `NLLanguageRecognizer` is unreliable below ~20-30 characters.
    fn detect_language(query: &str, texts: &[String]) -> Option<String> {
        let mut sample = clip_chars(query.trim(), 300).to_string();
        let mut alpha_count = sample.chars().filter(|c| c.is_alphabetic()).count();

        if alpha_count < 28 {
            for text in texts.iter().take(6) {
                let t = text.trim();
                if t.is_empty() {
                    continue;
                }
                if !sample.is_empty() {
                    sample.push(' ');
                }
                let take = clip_chars(t, 120);
                sample.push_str(take);
                alpha_count = sample.chars().filter(|c| c.is_alphabetic()).count();
                if sample.chars().count() >= 420 {
                    break;
                }
            }
        }

        if alpha_count == 0 {
            return None;
        }

        let ascii_alpha = sample.chars().filter(|c| c.is_ascii_alphabetic()).count();
        let mostly_ascii = ascii_alpha * 5 >= alpha_count * 4;

        // Below 20 letters, short Latin words often misclassify to unrelated languages.
        if alpha_count < 20 && mostly_ascii {
            return Some("en".to_string());
        }

        let cls = class!(NLLanguageRecognizer);
        let ns_sample = NSString::from_str(&sample);
        // SAFETY: Class method `+dominantLanguageForString:` returns a nullable NLLanguage
        // (NSString) or nil.
        let detected: Option<Retained<NSString>> =
            unsafe { msg_send![cls, dominantLanguageForString: &*ns_sample] };

        match detected.map(|s| s.to_string()) {
            Some(code) if !code.is_empty() && code != "und" => Some(code),
            _ if mostly_ascii => Some("en".to_string()),
            _ => None,
        }
    }

    fn normalize_in_place(vec: &mut [f32]) -> bool {
        let norm_sq: f64 = vec
            .iter()
            .map(|&x| {
                let v = x as f64;
                v * v
            })
            .sum();
        if !norm_sq.is_finite() || norm_sq <= 1e-12 {
            return false;
        }
        let inv = (1.0 / norm_sq.sqrt()) as f32;
        for x in vec.iter_mut() {
            *x *= inv;
        }
        true
    }

    fn dot(a: &[f32], b: &[f32]) -> f64 {
        a.iter()
            .zip(b)
            .map(|(&x, &y)| (x as f64) * (y as f64))
            .sum()
    }

    #[cfg(test)]
    pub(super) fn english_model_available() -> bool {
        autoreleasepool(|_| CachedModel::load("en").is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn empty_and_zero_limit_inputs_return_empty() {
        let items = texts(&["hello world", "book flights to Tokyo"]);
        assert!(ranked("", &items, 5).is_empty());
        assert!(ranked("   \n\t  ", &items, 5).is_empty());
        assert!(ranked("?? --- !!!", &items, 5).is_empty());
        assert!(ranked("Tokyo", &[], 5).is_empty());
        assert!(ranked("Tokyo", &items, 0).is_empty());
    }

    #[test]
    fn literal_identifiers_and_non_latin_text_need_no_model() {
        let docs = texts(&["GRIM-4021", "GRIM-402", "GRIM-402", "東京へ行くフライトを予約した。"]);
        assert_eq!(ranked("GRIM-402", &docs, 1), vec![1]);
        assert!(ranked("GRIM-403", &docs, 3).is_empty());
        assert_eq!(lexical(&terms("東京 フライト"), &docs[3]), 1.0);
        assert_eq!(lexical(&terms("northwind"), "Northwind switched to Paddle."), 1.0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_runtime_semantic_paraphrase_identifiers_and_unrelated() {
        let items = texts(&[
            "Fix ERR_CONNECTION_REFUSED in oauth_callback_v2.",
            "Water the indoor succulents.",
        ]);
        if !native::english_model_available() {
            // On macOS environments without an offline English NLEmbedding model installed,
            // lexical fallback must still work without panicking or requesting downloads.
            assert_eq!(ranked("oauth_callback_v2", &items, 3), vec![0]);
            return;
        }

        // 1. Pure zero-overlap semantic paraphrases: lexical fallback alone returns empty,
        //    while live NLEmbedding retrieves the intended paraphrase at rank 0.
        let paraphrase_cases: &[(&str, &str, &[&str])] = &[
            (
                "book flights to Tokyo",
                "reserve airline tickets to Japan",
                &[
                    "Water the indoor succulents once every two weeks.",
                    "Sourdough starter needs feeding at 75 degrees Fahrenheit.",
                    "Fix ERR_CONNECTION_REFUSED in oauth_callback_v2 when state expires.",
                ],
            ),
            (
                "reschedule our Friday standup call",
                "move the weekly team sync to Monday morning",
                &[
                    "Check src-tauri/Cargo.toml before bumping objc2 dependencies.",
                    "Heavy rain is in the forecast for tomorrow afternoon.",
                    "Prefer dark roast pour-over coffee in the morning.",
                ],
            ),
            (
                "send the invoice to the client",
                "email the bill to the customer",
                &[
                    "Water the indoor succulents once every two weeks.",
                    "Sourdough starter needs feeding at 75 degrees Fahrenheit.",
                    "The production Postgres database lives on us-east-1 RDS.",
                ],
            ),
        ];

        for &(query, target, distractors) in paraphrase_cases {
            let docs = texts(&[distractors[0], target, distractors[1], distractors[2]]);
            assert!(
                docs.iter().all(|doc| lexical(&terms(query), doc) == 0.0),
                "test precondition failed: lexical fallback unexpectedly matched {query:?}"
            );
            let hits = ranked(query, &docs, 3);
            assert_eq!(
                hits.first().copied(),
                Some(1),
                "expected semantic paraphrase match for {query:?}, got {hits:?}"
            );
        }

        // 2. Hybrid keyword + semantic beats keyword-only and semantic-only, omitting unrelated.
        let hybrid_docs = texts(&[
            "Remember to pick up dry cleaning before 5pm on Friday.",
            "Move the weekly team sync to Monday morning.",
            "Move our Friday weekly team sync to Monday morning.",
            "Sourdough starter needs feeding at 75 degrees Fahrenheit.",
        ]);
        let hits = ranked("reschedule our Friday standup call", &hybrid_docs, 4);
        assert_eq!(hits.first().copied(), Some(2), "hybrid match should rank #1: {hits:?}");
        assert!(hits.contains(&1), "semantic paraphrase should still be returned: {hits:?}");
        assert!(!hits.contains(&3), "unrelated sourdough note should be omitted: {hits:?}");

        // 3. Literal identifiers rank first and non-existent IDs omit unrelated docs.
        let corpus = texts(&[
            "Always reply concisely without bulleted lists unless asked.",
            "User is allergic to peanuts and shellfish.",
            "Fix ERR_CONNECTION_REFUSED in oauth_callback_v2 when state expires.",
            "Ticket GRIM-4021 tracks the dock window focus regression on macOS.",
            "Check src-tauri/Cargo.toml before bumping objc2 dependencies.",
            "Heavy rain is in the forecast for tomorrow afternoon.",
            "Water the indoor succulents once every two weeks.",
            "Sourdough starter needs feeding at 75 degrees Fahrenheit.",
            "Upgrade tauri-plugin-dialog to match Tauri 2.12.",
        ]);
        assert_eq!(ranked("oauth_callback_v2", &corpus, 3), vec![2]);
        assert_eq!(ranked("GRIM-4021", &corpus, 3), vec![3]);
        assert_eq!(ranked("Cargo.toml objc2", &corpus, 3), vec![4]);
        assert_eq!(ranked("tauri-plugin-dialog", &corpus, 3), vec![8]);
        assert!(ranked("GRIM-9999", &corpus, 3).is_empty());

        // 4. Unrelated queries and gibberish omit weak matches.
        for unrelated in [
            "completely unrelated quantum astrophysics telescope calibration",
            "knitting wool sweaters with bamboo needles",
            "ancient Roman aqueduct architecture",
            "piano sonata fingerings in C minor",
            "zxqjv bnmkl pwrty",
        ] {
            let hits = ranked(unrelated, &corpus, 5);
            assert!(
                hits.is_empty(),
                "expected no hits for unrelated query {unrelated:?}, got {hits:?}"
            );
        }

        // 5. Multi-sentence note where the relevant fact is in the middle sentence.
        let notes = texts(&[
            "We ordered new monitors for the studio. Also remember to email the bill to the customer before Friday. Finally, paint the hallway next month.",
            "Water the indoor succulents once every two weeks.",
            "Sourdough starter needs feeding at 75 degrees Fahrenheit.",
        ]);
        let hits = ranked("send the invoice to the client", &notes, 2);
        assert_eq!(hits.first().copied(), Some(0));

        // 6. Bounded candidate set of 100 messages/notes completes cleanly and finds target.
        let mut hundred: Vec<String> = (0..99)
            .map(|i| format!("Routine status entry #{i}: watered office plants and checked thermostat."))
            .collect();
        hundred.insert(73, "Reserve airline tickets to Japan for the spring conference.".to_string());
        let hits = ranked("book flights to Tokyo", &hundred, 5);
        assert_eq!(hits.first().copied(), Some(73));
        assert!(hits.len() <= 5);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_concurrent_calls_are_thread_safe() {
        let items = std::sync::Arc::new(texts(&[
            "Reserve airline tickets to Japan for the spring conference.",
            "Fix ERR_CONNECTION_REFUSED in oauth_callback_v2 when state expires.",
            "Water the indoor succulents once every two weeks.",
        ]));
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let items = std::sync::Arc::clone(&items);
                std::thread::spawn(move || {
                    if i % 2 == 0 {
                        let hits = ranked("oauth_callback_v2", &items, 2);
                        assert_eq!(hits, vec![1]);
                    } else {
                        let hits = ranked("book flights to Tokyo", &items, 2);
                        if native::english_model_available() {
                            assert_eq!(hits.first().copied(), Some(0));
                        }
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("worker thread panicked");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_missing_language_falls_back_to_lexical() {
        // Languages without an installed offline sentence model (or any fallback path) still rank
        // lexically without error or download.
        let docs = texts(&[
            "Comprar verduras frescas en el mercado local mañana.",
            "Revisar el archivo Cargo.toml antes de publicar la nueva versión.",
            "El pronóstico anuncia lluvia intensa durante toda la tarde.",
        ]);
        let hits = ranked("archivo Cargo.toml publicar", &docs, 3);
        assert_eq!(hits.first().copied(), Some(1));
    }
}
