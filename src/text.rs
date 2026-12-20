use crate::store::Sound;
use anyhow::{bail, Result};

pub const PUNCTUATION: &str = "?!？！.,¡()[]¿…‥،;:—。，、：\n";

pub struct TextProcessor {
    url: regex::Regex,
    mention: regex::Regex,
    tone: regex::Regex,
    abbreviations: regex::Regex,
    word_sub: regex::Regex,
}

impl TextProcessor {
    pub fn new() -> Result<Self> {
        Ok(Self {
            url: regex::Regex::new(r"https?://\S+")?,
            mention: regex::Regex::new(r"<(@!?|@&|#)([0-9]+)>")?,
            tone: regex::Regex::new(r"[?!？！]")?,
            abbreviations: regex::Regex::new(r"(?i)(dr|jr|mr|mrs|ms|msgr|prof|sr|st)\.")?,
            word_sub: regex::Regex::new(r"(?i)Esq\.")?,
        })
    }

    pub fn clean_content(
        &self,
        text: &str,
        mut resolve: impl FnMut(&str, u64) -> Option<String>,
    ) -> String {
        let resolved = if text.contains('<') {
            self.mention.replace_all(text, |capture: &regex::Captures<'_>| {
                let name = capture[2]
                    .parse()
                    .ok()
                    .filter(|id| *id != 0)
                    .and_then(|id| resolve(&capture[1], id));
                name.unwrap_or_else(|| capture[0].into())
            })
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        resolved
            .replace("@everyone", "@\u{200b}everyone")
            .replace("@here", "@\u{200b}here")
    }

    pub fn sanitize(&self, text: &str, attachments: bool) -> String {
        let text = self.url.replace_all(text, "URL省略");
        if text.starts_with(['<', '!']) {
            return String::new();
        }
        if text.matches('\n').count() > 4 {
            return "改行が多数検出されたため、省略します".into();
        }
        if text.chars().count() > 100 {
            return "文字数が多いため省略します".into();
        }
        if text.trim().is_empty() && attachments {
            "画像が添付されました".into()
        } else {
            text.trim().into()
        }
    }

    // gTTS 2.5.4と同じ前処理・句読点分割・100 Unicode code point上限。
    pub fn gtts_tokens(&self, text: &str) -> Vec<String> {
        let text = self.tone.replace_all(text.trim(), "$0 ");
        let text = text.replace("-\n", "");
        let text = self.abbreviations.replace_all(&text, "$1");
        let text = self.word_sub.replace_all(&text, "Esquire");
        let clean = |part: &str| {
            !part
                .chars()
                .all(|c| PUNCTUATION.contains(c) || " \t\n\r\x0b\x0c".contains(c))
        };
        if text.chars().count() <= 100 {
            return if clean(&text) {
                vec![text.trim().into()]
            } else {
                vec![]
            };
        }
        let mut parts = Vec::new();
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut start = 0;
        let mut i = 0;
        while i < chars.len() {
            let (byte_pos, c) = chars[i];
            let sep = if i > 0
                && matches!(chars[i - 1].1, '?' | '!' | '？' | '！')
                && c != '\n'
            {
                Some((byte_pos + c.len_utf8(), i + 1))
            } else if matches!(c, '.' | ',')
                && chars.get(i + 1).is_some_and(|(_, next)| *next == ' ')
                && !(i >= 2 && chars[i - 2].1 == '.' && chars[i - 1].1.is_ascii_alphabetic())
            {
                Some((chars[i + 1].0 + 1, i + 2))
            } else if c == ':'
                && !(i > 0
                    && (chars[i - 1].1.is_ascii_digit()
                        || ('０'..='９').contains(&chars[i - 1].1)))
            {
                Some((byte_pos + 1, i + 1))
            } else if matches!(
                c,
                '¡' | '(' | ')' | '[' | ']' | '¿' | '…' | '‥' | '،' | ';' | '—' | '。' | '，' | '、' | '：' | '\n'
            ) {
                Some((byte_pos + c.len_utf8(), i + 1))
            } else {
                None
            };
            if let Some((end_pos, next_i)) = sep {
                let part = &text[start..byte_pos];
                if clean(part) {
                    parts.push(part.trim().to_owned());
                }
                start = end_pos;
                i = next_i;
            } else {
                i += 1;
            }
        }
        if clean(&text[start..]) {
            parts.push(text[start..].trim().into());
        }
        let mut result = Vec::new();
        for part in parts {
            let mut rest = part.as_str();
            loop {
                rest = rest.strip_prefix(' ').unwrap_or(rest);
                let Some((end, _)) = rest.char_indices().nth(100) else {
                    if !rest.is_empty() {
                        result.push(rest.into());
                    }
                    break;
                };
                let split = rest[..end].rfind(' ').unwrap_or(end);
                result.push(rest[..split].into());
                rest = &rest[split..];
            }
        }
        result
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Rule {
    pub word: String,
    pub reading: String,
    pub priority: i64,
}

pub fn normalize(rows: Vec<Vec<String>>) -> Vec<Rule> {
    let mut rules = Vec::new();
    for row in rows {
        if row.len() < 2
            || row[0].trim().is_empty()
            || ["word", "単語", "変換前"].contains(&row[0].trim().to_lowercase().as_str())
        {
            continue;
        }
        let priority = match row.get(2).map(|v| v.trim()).filter(|v| !v.is_empty()) {
            None => 1,
            Some(value) => match value.parse() {
                Ok(value) => value,
                Err(_) => continue,
            },
        };
        rules.push(Rule {
            word: row[0].clone(),
            reading: row[1].clone(),
            priority,
        });
    }
    rules.sort_by_key(|rule| rule.priority);
    rules
}

pub fn replace(text: &str, rules: &[Rule], limit: usize) -> Result<String> {
    let mut result = text.to_owned();
    for rule in rules {
        // 連鎖置換で指数的に膨張する辞書も、大きな中間文字列を確保する前に拒否する。
        let count = result.matches(&rule.word).count();
        if count == 0 {
            continue;
        }
        let bytes = result
            .len()
            .saturating_sub(count.saturating_mul(rule.word.len()))
            .saturating_add(count.saturating_mul(rule.reading.len()));
        if bytes > limit.saturating_mul(4) {
            bail!("辞書置換後の文章が上限を超えました");
        }
        result = result.replace(&rule.word, &rule.reading);
        if result.chars().count() > limit {
            bail!("辞書置換後の文章が上限を超えました");
        }
    }
    Ok(result)
}

pub enum Part<'a> {
    Text(&'a str),
    Sound(&'a Sound),
}

pub fn split_sounds<'a>(mut text: &'a str, sounds: &'a [Sound]) -> Vec<Part<'a>> {
    let mut parts = Vec::new();
    while !text.is_empty() {
        let first = sounds
            .iter()
            .enumerate()
            .filter(|(_, sound)| sound.short == 1 && !sound.word.is_empty())
            .filter_map(|(order, sound)| text.find(&sound.word).map(|index| (index, order, sound)))
            .min_by_key(|(index, order, _)| (*index, *order));
        if let Some((index, _, sound)) = first {
            if index > 0 {
                parts.push(Part::Text(&text[..index]));
            }
            parts.push(Part::Sound(sound));
            text = &text[index + sound.word.len()..];
        } else {
            parts.push(Part::Text(text));
            break;
        }
    }
    parts
}
