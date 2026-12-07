//! The interface language. Only one test here switches the global language, so the
//! tests running at the same time do not see each other's language.

use std::collections::BTreeSet;

use wardcode_cli::i18n::{Lang, keys, plural_in, set_lang, tr_in};

fn placeholders(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) if after[..j].chars().all(|c| c.is_ascii_lowercase() || c == '_') && j > 0 => {
                out.insert(after[..j].to_string());
                rest = &after[j + 1..];
            }
            _ => rest = after,
        }
    }
    out
}

#[test]
fn every_key_has_three_translations_with_the_same_placeholders() {
    let all = keys();
    let mut seen = BTreeSet::new();
    for key in &all {
        assert!(seen.insert(*key), "the key is twice in the table: {key}");
        for lang in [Lang::Uk, Lang::Ru, Lang::De] {
            let t = tr_in(lang, key);
            assert!(!t.trim().is_empty(), "{key} has no {lang:?} text");
            let plural = key.split('|').count() == 2 && key.chars().all(|c| c.is_ascii_lowercase() || c == '|');
            if plural {
                let forms = t.split('|').count();
                let want = if lang == Lang::De { 2 } else { 3 };
                assert_eq!(forms, want, "{key} in {lang:?}: {t}");
            } else {
                assert_eq!(placeholders(key), placeholders(t), "{key} in {lang:?}: {t}");
            }
        }
    }
    assert!(all.len() > 300, "{}", all.len());
}

/// Every `src/*.rs` of this crate, read at run time: a file added tomorrow is checked
/// the day it appears. The list of six files this used to carry had stopped covering
/// `mcp.rs`, `publish.rs` and `input.rs`, which together hold 50 keys.
fn sources() -> Vec<(String, String)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out: Vec<(String, String)> = std::fs::read_dir(&dir)
        .expect("the crate's own src/")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| {
            (p.file_name().unwrap().to_string_lossy().to_string(), std::fs::read_to_string(&p).unwrap())
        })
        .collect();
    out.sort();
    assert!(out.len() > 10, "every source of the crate: {:?}", out.iter().map(|(n, _)| n).collect::<Vec<_>>());
    out
}

/// The Rust string literal that begins at `i` (just after its opening quote): the text
/// it stands for, and where the code goes on after its closing quote.
fn literal_at(src: &str, i: usize) -> (String, usize) {
    let b = src.as_bytes();
    let mut out = String::new();
    let mut i = i;
    while i < b.len() {
        match b[i] {
            b'"' => return (out, i + 1),
            b'\\' => {
                match b[i + 1] {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    // A line continuation: the newline and the indentation vanish.
                    b'\n' | b'\r' => {
                        i += 2;
                        while i < b.len() && b[i].is_ascii_whitespace() {
                            i += 1;
                        }
                        continue;
                    }
                    c => out.push(c as char),
                }
                i += 2;
            }
            _ => {
                let c = src[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    (out, i)
}

/// Every string literal between the brackets of the call whose `(` is at `open`, and
/// the call's own text. Nested calls belong to it too: a hint inside `Some("…")` is
/// drawn by the same error block.
fn call_literals(src: &str, open: usize) -> (Vec<String>, String) {
    let b = src.as_bytes();
    let (mut i, mut depth, mut lits) = (open + 1, 1usize, vec![]);
    while i < b.len() && depth > 0 {
        match b[i] {
            b'"' => {
                let (lit, next) = literal_at(src, i + 1);
                lits.push(lit);
                i = next;
                continue;
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                i = src[i..].find('\n').map_or(b.len(), |j| i + j);
                continue;
            }
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    (lits, src[open..i].to_string())
}

/// A text written for a person to read, as opposed to a command name, an error code or
/// a placeholder name: two words of three letters or more.
fn sentence(s: &str) -> bool {
    let t = s.trim();
    t.contains(' ') && t.split_whitespace().filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() >= 3).count() >= 2
}

/// The English text inside every `tr("…")` and `trf("…"` of the sources.
fn keys_in_code() -> Vec<String> {
    let mut out = vec![];
    for (_, src) in sources() {
        for call in ["tr(\"", "trf(\""] {
            let mut from = 0;
            while let Some(i) = src[from..].find(call) {
                let at = from + i;
                from = at + call.len();
                // `str(`, `ptr(` and the like are not calls of ours.
                if src[..at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let (key, next) = literal_at(&src, from);
                from = next;
                out.push(key);
            }
        }
    }
    out
}

#[test]
fn every_text_the_code_translates_is_in_the_table() {
    let table: BTreeSet<&str> = keys().into_iter().collect();
    let found = keys_in_code();
    assert!(found.len() > 100, "{}", found.len());
    let missing: Vec<&String> = found.iter().filter(|k| !table.contains(k.as_str())).collect();
    assert!(missing.is_empty(), "not in the table: {missing:#?}");
}

/// The other half of the same guarantee: the screen also gets sentences that are not
/// written inside a `tr` call at all — an info line, a tick line, the title of an error
/// block, the title of a menu item — and every one of those is translated where it is
/// drawn, through `tr_dyn`. Translated, that is, if the table has it; otherwise it
/// quietly stays English, and nothing failed. This is what fails instead.
///
/// It also refuses a sentence built with `format!`: that text exists only at run time,
/// so it can never match a key. `trf` is how a value goes into a translated sentence.
#[test]
fn every_sentence_the_screen_is_handed_is_in_the_table() {
    let table: BTreeSet<&str> = keys().into_iter().collect();
    let src = sources().into_iter().find(|(n, _)| n == "app.rs").expect("app.rs").1;
    let (mut checked, mut missing) = (0, Vec::<String>::new());
    let line_of = |at: usize| src[..at].lines().count();
    for call in ["self.info(", "self.ok(", "self.error("] {
        let mut from = 0;
        while let Some(i) = src[from..].find(call) {
            let open = from + i + call.len() - 1;
            from = open + 1;
            let (lits, text) = call_literals(&src, open);
            assert!(
                !text.contains("format!"),
                "app.rs:{}: a sentence built with format! can never be a key; use trf: {}",
                line_of(open),
                &text[..text.len().min(120)]
            );
            for l in lits.into_iter().filter(|l| sentence(l)) {
                checked += 1;
                if !table.contains(l.as_str()) {
                    missing.push(format!("app.rs:{}: {l:?}", line_of(open)));
                }
            }
        }
    }
    // The menus: their title and the lines of their items are drawn the same way.
    for tag in ["title: \"", "detail: \""] {
        let mut from = 0;
        while let Some(i) = src[from..].find(tag) {
            let at = from + i + tag.len();
            let (text, next) = literal_at(&src, at);
            from = next;
            if !sentence(&text) {
                continue;
            }
            checked += 1;
            if !table.contains(text.as_str()) {
                missing.push(format!("app.rs:{}: {text:?}", line_of(at)));
            }
        }
    }
    assert!(checked > 40, "the scan found the calls: {checked}");
    assert!(missing.is_empty(), "the screen is handed text the table does not have: {missing:#?}");
}

#[test]
fn plurals_follow_each_language() {
    let w = |lang, n| plural_in(lang, n, "round", "rounds");
    assert_eq!([w(Lang::En, 1), w(Lang::En, 2)], ["round", "rounds"]);
    assert_eq!(
        [1, 2, 5, 11, 12, 21, 22, 25, 111].map(|n| w(Lang::Uk, n)),
        ["раунд", "раунди", "раундів", "раундів", "раундів", "раунд", "раунди", "раундів", "раундів"]
    );
    assert_eq!([1, 3, 7].map(|n| w(Lang::Ru, n)), ["раунд", "раунда", "раундов"]);
    assert_eq!([1, 2].map(|n| w(Lang::De, n)), ["Runde", "Runden"]);
    // A word without translations stays English.
    assert_eq!(plural_in(Lang::Ru, 2, "cat", "cats"), "cats");
}

#[test]
fn languages_are_named_by_code_or_by_name() {
    assert_eq!(Lang::parse("uk"), Some(Lang::Uk));
    assert_eq!(Lang::parse("UA"), Some(Lang::Uk));
    assert_eq!(Lang::parse("Українська"), Some(Lang::Uk));
    assert_eq!(Lang::parse("русский"), Some(Lang::Ru));
    assert_eq!(Lang::parse("Deutsch"), Some(Lang::De));
    assert_eq!(Lang::parse("немецкий"), Some(Lang::De));
    assert_eq!(Lang::parse("en"), Some(Lang::En));
    assert_eq!(Lang::parse("fr"), None);
    for l in Lang::ALL {
        assert_eq!(Lang::parse(l.code()), Some(l));
        assert_eq!(Lang::parse(l.name()), Some(l));
    }
}

#[test]
fn the_interface_speaks_the_chosen_language() {
    use wardcode_cli::view::{Style, format_event, help_text, input_box, report_box};
    use wardcode_core::{Event, Report, StopReason, TaskSummary};
    let st = Style { color: false, width: 80 };
    let report = Report {
        project: "p".into(),
        reason: StopReason::Completed,
        tasks: vec![TaskSummary { id: 1, title: "Core".into(), status: "accepted".into(), rounds: 2 }],
        open_findings: vec![],
        requests: 5,
        tokens: 1200,
        cost: 0.0,
        time: wardcode_core::Spent { model_secs: 540, tool_secs: 65, wait_secs: 12, total_secs: 640 },
    };
    set_lang(Lang::Ru);
    let r = report_box(&report, st);
    let help = help_text(st);
    let input = input_box("", 60, false);
    let tool = format_event(&Event::Tool { author: "worker".into(), name: "wrote".into(), detail: "calc.py · 3 lines".into() }, st);
    let you = format_event(&Event::Chat { author: "human".into(), text: "привет".into() }, st);
    set_lang(Lang::Uk);
    let uk = report_box(&report, st);
    set_lang(Lang::De);
    let de = report_box(&report, st);
    set_lang(Lang::En);
    let en = report_box(&report, st);

    assert!(r.contains("Отчёт WardCode") && r.contains("[ГОТОВО]"), "{r}");
    assert!(r.contains("Все задачи приняты. Проект готов."), "{r}");
    assert!(r.contains("2 раунда") && r.contains("5 запросов"), "{r}");
    // Cyrillic is counted by characters, so the frame still closes on every line.
    let widths: Vec<usize> = r.lines().map(|l| l.chars().count()).collect();
    assert!(widths.windows(2).all(|w| w[0] == w[1]), "{r}");
    assert!(help.contains("показать все команды") && help.contains("/language"), "{help}");
    assert!(input.contains("напишите сообщение, /stop — остановить") && input.contains("enter отправить"), "{input}");
    assert!(tool.contains("Worker записал calc.py"), "{tool}");
    assert!(you.contains("▶ Вы"), "{you}");
    assert!(uk.contains("Звіт WardCode") && uk.contains("2 раунди"), "{uk}");
    assert!(de.contains("WardCode-Bericht") && de.contains("[FERTIG]") && de.contains("2 Runden"), "{de}");
    assert!(en.contains("WardCode report") && en.contains("[DONE]"), "{en}");
}
