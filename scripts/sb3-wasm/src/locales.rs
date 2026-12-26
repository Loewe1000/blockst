// Locale database for sb3-wasm — loads all 26 language templates at init.
use std::collections::HashMap;
use std::sync::OnceLock;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct LocaleToml {
    specs: HashMap<String, String>,
}

static LOCALE_DB: OnceLock<HashMap<String, HashMap<String, String>>> = OnceLock::new();

/// Initialize locale database from embedded TOML data.
/// Must be called once before any locale lookup.
pub(crate) fn init() {
    if LOCALE_DB.get().is_some() { return; }
    let mut db: HashMap<String, HashMap<String, String>> = HashMap::new();
    for &(code, locale_toml) in crate::generated::LOCALE_DATA {
        let locale: LocaleToml = toml::from_str(locale_toml)
            .unwrap_or_else(|e| panic!("locales/{code}.toml: {e}"));
        db.insert(code.to_string(), locale.specs);
    }
    let _ = LOCALE_DB.set(db);
}

/// Get locale template for a block ID in the given language.
/// Returns None if the language or block ID is not found.
pub(crate) fn get_template(block_id: &str, lang: &str) -> Option<String> {
    if lang.is_empty() { return None; }
    let db = LOCALE_DB.get()?;
    // Try requested language
    if let Some(specs) = db.get(lang) {
        if let Some(tmpl) = specs.get(block_id) {
            return Some(tmpl.clone());
        }
    }
    // Fall back to English
    if lang != "en" {
        if let Some(specs) = db.get("en") {
            return specs.get(block_id).cloned();
        }
    }
    None
}

/// Fill a locale template by replacing %1, %2, ... with the given input strings.
/// One pass, so an input that itself contains "%2" stays as it is.
pub(crate) fn fill_template(template: &str, inputs: &[String]) -> String {
    let mut result = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(pos) = rest.find('%') {
        result.push_str(&rest[..pos]);
        let tail = &rest[pos + 1..];
        let digits = tail.chars().take_while(|c| c.is_ascii_digit()).count();
        match tail[..digits].parse::<usize>().ok().and_then(|n| inputs.get(n.wrapping_sub(1))) {
            Some(input) => { result.push_str(input); rest = &tail[digits..]; }
            None => { result.push('%'); rest = tail; }
        }
    }
    result.push_str(rest);
    result
}

/// The choices of Scratch's own menus, as project.json spells them, in other
/// languages. A choice or language missing here stays English, which the
/// parser reads as well.
const MENU_WORDS: &[(&str, &[(&str, &str)])] = &[("de", &[
    ("mouse-pointer", "Mauszeiger"), ("random position", "Zufallsposition"), ("edge", "Rand"), ("myself", "mir selbst"), ("stage", "Bühne"),
    ("all", "alles"), ("this script", "dieses Skript"), ("other scripts in sprite", "andere Skripte der Figur"),
    ("all around", "rundherum"), ("left-right", "links-rechts"), ("don't rotate", "nicht drehen"),
    ("space", "Leertaste"), ("up arrow", "Pfeil nach oben"), ("down arrow", "Pfeil nach unten"),
    ("right arrow", "Pfeil nach rechts"), ("left arrow", "Pfeil nach links"), ("any", "beliebige"), ("enter", "Eingabe"),
    ("front", "vorderster"), ("back", "hinterster"), ("forward", "nach vorne"), ("backward", "nach hinten"),
    ("color", "Farbe"), ("fisheye", "Fischauge"), ("whirl", "Wirbel"), ("pixelate", "Pixel"), ("mosaic", "Mosaik"),
    ("brightness", "Helligkeit"), ("ghost", "Durchsichtigkeit"), ("saturation", "Sättigung"), ("transparency", "Transparenz"),
    ("pitch", "Höhe"), ("pan left/right", "Schwenk links/rechts"),
    ("next backdrop", "nächstes Bühnenbild"), ("previous backdrop", "vorheriges Bühnenbild"), ("random backdrop", "zufälliges Bühnenbild"),
    ("number", "Nummer"), ("name", "Name"), ("draggable", "ziehbar"), ("not draggable", "nicht ziehbar"),
    ("x position", "x-Position"), ("y position", "y-Position"), ("direction", "Richtung"), ("size", "Größe"), ("volume", "Lautstärke"),
    ("costume #", "Kostümnummer"), ("costume name", "Kostümname"), ("backdrop #", "Bühnenbildnummer"), ("backdrop name", "Bühnenbildname"),
    ("loudness", "Lautstärke"), ("timer", "Stoppuhr"),
    ("abs", "Betrag"), ("floor", "abrunden"), ("ceiling", "aufrunden"), ("sqrt", "Wurzel"),
    ("year", "Jahr"), ("month", "Monat"), ("date", "Datum"), ("dayofweek", "Wochentag"), ("hour", "Stunde"), ("minute", "Minute"), ("second", "Sekunde"),
    ("on", "an"), ("off", "aus"), ("on-flipped", "gespiegelt an"), ("motion", "Bewegung"), ("this sprite", "dieser Figur"),
])];

/// The word a menu shows for one of its choices in the given language.
pub(crate) fn menu_word(lang: &str, value: &str) -> String {
    MENU_WORDS.iter().find(|(l, _)| *l == lang)
        .and_then(|(_, words)| words.iter().find(|(en, _)| en.eq_ignore_ascii_case(value.trim())))
        .map(|(_, word)| word.to_string())
        .unwrap_or_else(|| value.to_string())
}

/// Render a block using the locale template. Falls back to English fallback template.
pub(crate) fn fmt_locale(lang: &str, block_id: &str, inputs: &[String], en_fallback: &str) -> String {
    if let Some(tmpl) = get_template(block_id, lang) {
        fill_template(&tmpl, inputs)
    } else {
        // No locale found — use the English fallback template
        fill_template(en_fallback, inputs)
    }
}

/// Parse a block ID from opcode (e.g. "motion_movesteps" → "MOTION_MOVESTEPS")
pub(crate) fn opcode_to_block_id(opcode: &str) -> String {
    opcode.to_ascii_uppercase()
}
