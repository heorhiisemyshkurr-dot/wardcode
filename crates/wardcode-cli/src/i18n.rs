//! The interface language (owner, 2026-11-24): English, Ukrainian, Russian or German.
//! Only WardCode's own text is translated; the agents keep writing in the language of
//! the idea. The English text is the key: [`tr`] returns its translation, or the English
//! text itself when there is none. Placeholders are `{name}`, filled by [`trf`].

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// The setting that keeps the chosen language (`wardcode settings set language uk`).
pub const LANGUAGE_SETTING: &str = "language";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Uk,
    Ru,
    De,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::En, Lang::Uk, Lang::Ru, Lang::De];

    /// The short code saved in the settings.
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Uk => "uk",
            Lang::Ru => "ru",
            Lang::De => "de",
        }
    }

    /// The language's own name, as its speakers write it.
    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Uk => "Українська",
            Lang::Ru => "Русский",
            Lang::De => "Deutsch",
        }
    }

    /// A code or a name, in any case: "uk", "UA", "ukrainian", "українська", "de", "Deutsch".
    pub fn parse(text: &str) -> Option<Lang> {
        let t = text.trim().to_lowercase();
        Some(match t.as_str() {
            "en" | "eng" | "english" | "английский" | "англійська" | "englisch" => Lang::En,
            "uk" | "ua" | "ukr" | "ukrainian" | "українська" | "украинский" | "ukrainisch" => Lang::Uk,
            "ru" | "rus" | "russian" | "русский" | "російська" | "russisch" => Lang::Ru,
            "de" | "ger" | "german" | "deutsch" | "немецкий" | "німецька" => Lang::De,
            _ => return None,
        })
    }

    fn index(self) -> u8 {
        match self {
            Lang::En => 0,
            Lang::Uk => 1,
            Lang::Ru => 2,
            Lang::De => 3,
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Switch the interface language for everything drawn from now on.
pub fn set_lang(lang: Lang) {
    CURRENT.store(lang.index(), Ordering::Relaxed);
}

pub fn lang() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::Uk,
        2 => Lang::Ru,
        3 => Lang::De,
        _ => Lang::En,
    }
}

fn table() -> &'static HashMap<&'static str, [&'static str; 3]> {
    static MAP: OnceLock<HashMap<&'static str, [&'static str; 3]>> = OnceLock::new();
    MAP.get_or_init(|| crate::i18n_table::TABLE.iter().map(|[en, uk, ru, de]| (*en, [*uk, *ru, *de])).collect())
}

/// `en` in the current language; `en` itself in English or when it has no translation.
pub fn tr(en: &'static str) -> &'static str {
    tr_in(lang(), en)
}

/// `en` in `lang`.
pub fn tr_in(lang: Lang, en: &'static str) -> &'static str {
    match lang.index() {
        0 => en,
        i => table().get(en).map_or(en, |t| t[i as usize - 1]),
    }
}

/// [`tr`], then each `{name}` replaced by its value.
pub fn trf(en: &'static str, values: &[(&str, &str)]) -> String {
    let mut s = tr(en).to_string();
    for (k, v) in values {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// A text that only exists at run time (a verb from the core, a command description),
/// translated when the table has it.
pub fn tr_dyn(en: &str) -> String {
    match lang().index() {
        0 => en.to_string(),
        i => table().get(en).map_or_else(|| en.to_string(), |t| t[i as usize - 1].to_string()),
    }
}

/// The word for `n` things in `lang`: "round" / "rounds" in English; the table keeps
/// the other forms under the key "round|rounds" — Ukrainian and Russian have three
/// ("раунд|раунди|раундів": 1, 2–4, 5 and more), German two ("Runde|Runden").
pub fn plural_in(lang: Lang, n: u64, one: &str, many: &str) -> String {
    let forms: Vec<String> = match lang.index() {
        0 => vec![one.to_string(), many.to_string()],
        i => match table().get(format!("{one}|{many}").as_str()) {
            Some(t) => t[i as usize - 1].split('|').map(str::to_string).collect(),
            None => vec![one.to_string(), many.to_string()],
        },
    };
    let pick = match (lang, forms.len()) {
        (Lang::Uk | Lang::Ru, 3) => {
            let (d, h) = (n % 10, n % 100);
            if d == 1 && h != 11 {
                0
            } else if (2..=4).contains(&d) && !(12..=14).contains(&h) {
                1
            } else {
                2
            }
        }
        _ => usize::from(n != 1),
    };
    forms.get(pick).or(forms.last()).cloned().unwrap_or_default()
}

/// A task's status word ("accepted", "submitted", "pending") in the interface language.
/// Its own keys: the same English words are also tool verbs ("accepted" a task).
pub fn task_status(status: &str) -> String {
    let key = format!("status {status}");
    match table().get(key.as_str()) {
        Some(t) if lang() != Lang::En => t[lang().index() as usize - 1].to_string(),
        _ => status.to_string(),
    }
}

/// Every English key, for the tests.
pub fn keys() -> Vec<&'static str> {
    crate::i18n_table::TABLE.iter().map(|e| e[0]).collect()
}
