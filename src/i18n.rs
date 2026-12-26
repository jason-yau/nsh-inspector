//! UI language helpers. Background work returns encoded keys; the UI
//! translates them with [`localize`].

use nsh_core::platform::Locale;

const MARK: char = '\u{1e}';

/// Encode a translation key and its arguments for a later [`localize`].
pub fn encode(key: &str, args: &[(&str, String)]) -> String {
    let mut out = format!("{MARK}i18n{MARK}{key}");
    for (name, value) in args {
        out.push(MARK);
        out.push_str(name);
        out.push('=');
        out.push_str(value);
    }
    out
}

/// Translate an encoded message, or return `raw` unchanged.
pub fn localize(raw: &str) -> String {
    // Subscribe so status text re-translates after a language switch.
    let _ = nsh_core::element::locale();
    let Some(rest) = raw.strip_prefix(&format!("{MARK}i18n{MARK}")) else {
        return raw.to_owned();
    };
    let mut parts = rest.split(MARK);
    let Some(key) = parts.next() else {
        return raw.to_owned();
    };
    let args: Vec<(&str, &str)> = parts.filter_map(|part| part.split_once('=')).collect();
    translate(key, &args)
}

pub fn is_chinese() -> bool {
    nsh_core::element::locale().language() == "zh"
}

pub fn use_english() {
    nsh_core::i18n::set_locale(Locale::parse("en"));
}

pub fn use_chinese() {
    nsh_core::i18n::set_locale(Locale::parse("zh-CN"));
}

fn translate(key: &str, args: &[(&str, &str)]) -> String {
    let mut text = nsh_core::i18n::translate(key, None, &[]);
    for (name, value) in args {
        text = text.replace(&format!("%{{{name}}}"), value);
    }
    text
}
