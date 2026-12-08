//! Secret scrubber that redacts accidental secret echoes from buffered and streaming output.

use base64::Engine;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};

pub const REDACTED: &str = "[REDACTED]";
const MIN_SCRUB_LEN: usize = 4;

/// Replaces raw, URL-encoded, and Base64-encoded secret occurrences with `[REDACTED]`.
#[derive(Debug, Clone, Default)]
pub struct Scrubber {
    needles: Vec<String>,
}

impl Scrubber {
    /// Build a scrubber for the given secret strings (ignoring entries shorter than 4 chars).
    pub fn new(secrets: impl IntoIterator<Item = String>) -> Self {
        let std_b64 = base64::engine::general_purpose::STANDARD;
        let url_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let mut needles: Vec<String> = Vec::new();

        for secret in secrets {
            if secret.len() < MIN_SCRUB_LEN {
                continue;
            }
            push_unique(&mut needles, secret.clone());

            let form_enc: String = form_urlencoded::byte_serialize(secret.as_bytes()).collect();
            push_unique(&mut needles, form_enc);

            let pct_enc = utf8_percent_encode(&secret, NON_ALPHANUMERIC).to_string();
            push_unique(&mut needles, pct_enc);

            push_unique(&mut needles, std_b64.encode(secret.as_bytes()));
            push_unique(&mut needles, url_b64.encode(secret.as_bytes()));
        }

        // Longest needles first so encoded forms match before any accidental substring.
        needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        Self { needles }
    }

    pub fn is_empty(&self) -> bool {
        self.needles.is_empty()
    }

    pub fn max_needle_len(&self) -> usize {
        self.needles.first().map(|s| s.len()).unwrap_or(0)
    }

    /// Scrub all secret variants in a UTF-8 string.
    pub fn scrub_str(&self, input: &str) -> String {
        if self.needles.is_empty() || input.is_empty() {
            return input.to_string();
        }
        let mut out = input.to_string();
        for needle in &self.needles {
            if out.contains(needle.as_str()) {
                out = out.replace(needle.as_str(), REDACTED);
            }
        }
        out
    }

    /// Scrub secret variants from arbitrary bytes.
    pub fn scrub_bytes(&self, input: &[u8]) -> Vec<u8> {
        if self.needles.is_empty() || input.is_empty() {
            return input.to_vec();
        }
        if let Ok(s) = std::str::from_utf8(input) {
            return self.scrub_str(s).into_bytes();
        }
        let mut out = input.to_vec();
        for needle in &self.needles {
            out = replace_subslice(&out, needle.as_bytes(), REDACTED.as_bytes());
        }
        out
    }
}

/// Sliding-window streaming scrubber for SSE / chunked responses.
///
/// Retains at most `max_needle_len - 1` trailing bytes between chunks so a secret split
/// across chunk boundaries is still completely redacted without buffering the whole stream.
pub struct StreamScrubber {
    scrubber: Scrubber,
    tail: Vec<u8>,
}

impl StreamScrubber {
    pub fn new(scrubber: Scrubber) -> Self {
        Self {
            scrubber,
            tail: Vec::new(),
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        if self.scrubber.is_empty() {
            return chunk.to_vec();
        }
        if chunk.is_empty() {
            return Vec::new();
        }
        self.tail.extend_from_slice(chunk);
        let mut scrubbed = scrub_raw_bytes(&self.scrubber, &self.tail);
        let keep = self.scrubber.max_needle_len().saturating_sub(1);
        if scrubbed.len() <= keep {
            self.tail = scrubbed;
            return Vec::new();
        }
        let split_at = scrubbed.len() - keep;
        self.tail = scrubbed.split_off(split_at);
        scrubbed
    }

    pub fn finish(&mut self) -> Vec<u8> {
        if self.tail.is_empty() {
            return Vec::new();
        }
        let remaining = std::mem::take(&mut self.tail);
        scrub_raw_bytes(&self.scrubber, &remaining)
    }
}

fn scrub_raw_bytes(scrubber: &Scrubber, input: &[u8]) -> Vec<u8> {
    let mut out = input.to_vec();
    for needle in &scrubber.needles {
        out = replace_subslice(&out, needle.as_bytes(), REDACTED.as_bytes());
    }
    out
}

fn push_unique(list: &mut Vec<String>, candidate: String) {
    if candidate.len() >= MIN_SCRUB_LEN && !list.contains(&candidate) {
        list.push(candidate);
    }
}

fn replace_subslice(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return haystack.to_vec();
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i <= haystack.len() - needle.len() {
        if &haystack[i..i + needle.len()] == needle {
            out.extend_from_slice(replacement);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out.extend_from_slice(&haystack[i..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_raw_url_encoded_and_base64_variants() {
        let secret = "ghp_a1b2/c3+d4=e5";
        let scrubber = Scrubber::new([secret.to_string()]);

        let std_b64 = base64::engine::general_purpose::STANDARD.encode(secret.as_bytes());
        let url_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret.as_bytes());
        let pct = utf8_percent_encode(secret, NON_ALPHANUMERIC).to_string();

        let echo = format!("raw={secret} pct={pct} b64={std_b64} ub64={url_b64}");
        let scrubbed = scrubber.scrub_str(&echo);
        assert_eq!(scrubbed, "raw=[REDACTED] pct=[REDACTED] b64=[REDACTED] ub64=[REDACTED]");
    }

    #[test]
    fn ignores_short_strings_and_handles_binary_bytes() {
        let scrubber = Scrubber::new(["abc".to_string(), "STEAM_SECRET_KEY".to_string()]);
        assert_eq!(scrubber.scrub_str("abc stays"), "abc stays");

        let mut raw = vec![0xff, 0x00];
        raw.extend_from_slice(b"key=STEAM_SECRET_KEY&ok=1");
        raw.push(0xfe);
        let scrubbed = scrubber.scrub_bytes(&raw);
        let expected: Vec<u8> = [0xff, 0x00]
            .into_iter()
            .chain(b"key=[REDACTED]&ok=1".iter().copied())
            .chain([0xfe])
            .collect();
        assert_eq!(scrubbed, expected);
    }

    #[test]
    fn stream_scrubber_catches_secret_split_across_chunks() {
        let scrubber = Scrubber::new(["ghp_split_secret_999".to_string()]);
        let mut ss = StreamScrubber::new(scrubber);

        let mut out = Vec::new();
        out.extend_from_slice(&ss.push(b"data: {\"tok\":\"ghp_split"));
        out.extend_from_slice(&ss.push(b"_secret_999\",\"ok\":true}\n\n"));
        out.extend_from_slice(&ss.finish());

        let txt = String::from_utf8(out).unwrap();
        assert_eq!(txt, "data: {\"tok\":\"[REDACTED]\",\"ok\":true}\n\n");
    }
}
