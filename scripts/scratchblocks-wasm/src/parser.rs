use crate::model::{BlockSpec, DocumentSpec, ScriptSpec, SegmentSpec};
use crate::render::render_document;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

// TOML data files (embedded at compile time)
const BLOCKS_TOML: &str = include_str!("../data/blocks.toml");

// Locale data loaded from generated module (all 25+ languages)

// TOML deserialization structures
#[derive(Debug, Deserialize)]
struct BlocksToml {
    #[serde(rename = "blocks")]
    blocks: HashMap<String, BlockDef>,
    #[serde(default)]
    defaults: HashMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
struct BlockDef {
    #[serde(default)]
    shape: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    inputs: Vec<String>,
    /// Label Blockly draws on the arm beside a C-block's mouth ("mache").
    #[serde(default)]
    mouth: Option<String>,
    #[serde(default)]
    slots: Vec<String>,
    #[serde(default)]
    inline: Option<bool>,
    /// Icon in the first row: "mutator" or "warning".
    #[serde(default)]
    icon: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LocaleToml {
    specs: HashMap<String, String>,
    #[serde(default)]
    aliases: HashMap<String, String>,
    /// Writing direction of the language: "ltr" (default) or "rtl".
    /// Declared by the locale itself so a new right-to-left translation
    /// only has to add one line, with no engine change.
    #[serde(default)]
    dir: Option<String>,
    /// A dialect locale carries its own block catalog inline rather than
    /// relying on blocks.toml, and may name a base locale whose blocks it
    /// extends. Scratch locales leave all three empty.
    #[serde(default)]
    inherits: Option<String>,
    #[serde(default)]
    shapes: HashMap<String, String>,
    #[serde(default)]
    categories: HashMap<String, String>,
    #[serde(default)]
    mouths: HashMap<String, String>,
    #[serde(default)]
    slots: HashMap<String, String>,
    #[serde(default)]
    inline: HashMap<String, bool>,
    #[serde(default)]
    icons: HashMap<String, String>,
}

// Internal structures (same as before, loaded from TOML instead of JSON)

#[derive(Debug)]
struct LanguageRuntime {
    code: String,
    blocks_by_hash: HashMap<String, Vec<String>>,
    native_specs: HashMap<String, String>,
    else_spec: String,
    define_spec: String,
    call_spec: String,
    rtl: bool,
    /// Base locale to consult after this one, for dialects.
    inherits: Option<String>,
    /// The dialect's own block definitions. Blockly and MakeCode share ids
    /// (`controls_if`, `logic_negate`, …) with different mouths, slots and
    /// icons, so a definition is looked up in the block's locale first.
    defs: HashMap<String, BlockDef>,
}

#[derive(Debug)]
struct ParserData {
    commands_by_id: HashMap<String, BlockDef>,
    languages: HashMap<String, LanguageRuntime>,
    default_blocks: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct ParseRequest {
    code: String,
    #[serde(default = "default_language")]
    language: String,
    #[serde(default)]
    inline: bool,
    theme: Option<String>,
    scale: Option<f32>,
    #[serde(default)]
    line_numbers: Option<bool>,
    #[serde(default)]
    line_number_start: Option<u32>,
    #[serde(default)]
    line_number_first_block: Option<u32>,
    #[serde(default)]
    line_number_gutter: Option<f32>,
    #[serde(default)]
    inset_scale: Option<f32>,
    #[serde(default)]
    widths: Option<HashMap<String, f32>>,
    #[serde(default = "default_font")]
    font: String,
    /// Force the writing direction, overriding the locale's own `dir`.
    /// `None` (the usual case) means "ask the locale".
    #[serde(default)]
    rtl: Option<bool>,
    #[serde(default)]
    profile: Option<String>,
    /// Category colours the document overrides, `category -> "#rrggbb"`.
    #[serde(default)]
    colors: std::collections::BTreeMap<String, String>,
}

fn default_language() -> String {
    "en".to_string()
}

fn default_font() -> String {
    "Helvetica Neue, Helvetica, sans-serif".to_string()
}

#[derive(Debug, Clone)]
enum Child {
    Label(String),
    Icon(String),
    Input(InputNode),
}

#[derive(Debug, Clone)]
struct InputNode {
    shape: String,
    value: String,
    nested: Option<Box<ParsedBlock>>,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedBlock {
    id: String,
    selector: String,
    shape: String,
    category: String,
    language: String,
    children: Vec<Child>,
    body: Vec<ParsedBlock>,
    /// `else if` arms, each with its condition as children and its own body.
    else_ifs: Vec<ParsedBlock>,
    else_body: Vec<ParsedBlock>,
    has_else: bool,
    line_number: Option<u32>,
    /// Line of the source text this block was written on (1-based).
    source_line: Option<u32>,
    line_label: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PublicNode {
    pub id: String,
    pub selector: String,
    pub shape: String,
    pub category: String,
    pub parts: Vec<PublicPart>,
    #[serde(default, rename = "body")]
    pub body: Vec<PublicNode>,
    /// The `else if` arms, in order: `parts` hold the condition, `body` what it
    /// guards. They are no blocks of their own and carry no line number.
    #[serde(default, rename = "else-ifs", skip_serializing_if = "Vec::is_empty")]
    pub else_ifs: Vec<PublicNode>,
    #[serde(default, rename = "else-body")]
    pub else_body: Vec<PublicNode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Line of the source text the block was written on, 1-based. Differs
    /// from `line`, which counts blocks (blank lines, comments and `end`
    /// do not advance it).
    #[serde(skip_serializing_if = "Option::is_none", rename = "source-line")]
    pub source_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind")]
pub enum PublicPart {
    #[serde(rename = "label")]
    Label { value: String },
    #[serde(rename = "icon")]
    Icon { name: String },
    #[serde(rename = "input")]
    Input {
        shape: String,
        value: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        nested: Option<Box<PublicNode>>,
    },
}

static DATA: OnceLock<ParserData> = OnceLock::new();

/// Is this language written right-to-left? Unknown codes are left-to-right.
pub fn language_is_rtl(language: &str) -> bool {
    data()
        .languages
        .get(language)
        .map(|runtime| runtime.rtl)
        .unwrap_or(false)
}

/// The locale a request parses with. A Blockly profile reads its vocabulary
/// from the dialect locale of that profile and language — `jwinf` with `de`
/// is `jwinf-de` — while Scratch, the default, uses the language alone.
fn locale_key(profile: Option<&str>, language: &str) -> String {
    match profile {
        Some(p) if p.starts_with("jwinf") => format!("jwinf-{language}"),
        Some(p) if p.starts_with("blockly") => format!("blockly-{language}"),
        Some("makecode-calliope") => format!("makecode-calliope-{}", language.to_lowercase()),
        Some(p) if p.starts_with("makecode") => format!("makecode-{}", language.to_lowercase()),
        _ => language.to_string(),
    }
}

pub fn parse_request_json(input: &str) -> Result<String, String> {
    let request: ParseRequest = serde_json::from_str(input)
        .map_err(|err| format!("scratchblocks-wasm: invalid parse request: {err}"))?;
    let locale = locale_key(request.profile.as_deref(), &request.language);
    let nodes = parse_code(&request.code, &locale, request.inline)?;
    serde_json::to_string(&nodes)
        .map_err(|err| format!("scratchblocks-wasm: failed to encode parse result: {err}"))
}

pub fn render_request_json(input: &str) -> Result<String, String> {
    let request: ParseRequest = serde_json::from_str(input)
        .map_err(|err| format!("scratchblocks-wasm: invalid render request: {err}"))?;
    let locale = locale_key(request.profile.as_deref(), &request.language);
    let scripts = parse_internal(&request.code, &locale, request.inline)?;
    let document = DocumentSpec {
        scale: request.scale,
        theme: request.theme,
        line_numbers: request.line_numbers.unwrap_or(false),
        line_number_start: request.line_number_start.unwrap_or(1),
        line_number_first_block: request.line_number_first_block.unwrap_or(1),
        line_number_gutter: request.line_number_gutter.unwrap_or(24.0),
        inset_scale: request.inset_scale.unwrap_or(1.0),
        font: if request.font.is_empty() { default_font() } else { request.font },
        // The caller may force a direction; otherwise the locale decides.
        rtl: request.rtl.unwrap_or_else(|| language_is_rtl(&request.language)),
        profile: request.profile.clone(),
        colors: request.colors.clone(),
        scripts: scripts
            .into_iter()
            .map(|blocks| ScriptSpec {
                blocks: blocks.into_iter().map(to_render_block).collect(),
            })
            .collect(),
    };
    crate::measure::set_inset_scale(document.inset_scale);
    let result = if let Some(widths) = request.widths {
        if !widths.is_empty() {
            crate::measure::set_widths(widths);
            let rendered = Ok(render_document(&document));
            crate::measure::clear_widths();
            rendered
        } else {
            Ok(render_document(&document))
        }
    } else {
        Ok(render_document(&document))
    };
    crate::measure::clear_inset_scale();
    crate::measure::clear_rtl();
    crate::palette::clear_palette();
    crate::geometry::clear_geometry();
    result
}

/// Parse scratch code and return a JSON array of all unique text strings
/// that would appear in the rendered output. Used by Typst to pre-measure
/// text widths with the actual font.
pub fn extract_texts_json(input: &str) -> Result<String, String> {
    let request: ParseRequest = serde_json::from_str(input)
        .map_err(|err| format!("scratchblocks-wasm: invalid extract request: {err}"))?;
    let locale = locale_key(request.profile.as_deref(), &request.language);
    let scripts = parse_internal(&request.code, &locale, request.inline)?;
    let mut texts = std::collections::BTreeSet::new();
    for script in &scripts {
        collect_texts(script, &mut texts);
    }
    let result: Vec<String> = texts.into_iter().collect();
    serde_json::to_string(&result)
        .map_err(|err| format!("scratchblocks-wasm: failed to encode texts: {err}"))
}

fn collect_texts(blocks: &[ParsedBlock], texts: &mut std::collections::BTreeSet<String>) {
    for block in blocks {
        for child in &block.children {
            match child {
                Child::Label(value) => { texts.insert(value.clone()); }
                Child::Input(input) => {
                    if !input.value.is_empty() {
                        texts.insert(input.value.clone());
                    }
                    if let Some(ref nested) = input.nested {
                        collect_texts(&[nested.as_ref().clone()], texts);
                    }
                }
                _ => {}
            }
        }
        if let Some(label) = data().block_def(&block.language, &block.id).and_then(|def| def.mouth.clone()) {
            texts.insert(label);
        }
        // Blockly draws a run of words as one label, so its width has to be
        // measured as one string rather than summed from the words.
        let mut run: Vec<&str> = Vec::new();
        for child in block.children.iter().chain(std::iter::once(&Child::Icon(String::new()))) {
            match child {
                Child::Label(value) => run.push(value),
                _ => {
                    if run.len() > 1 {
                        texts.insert(run.join(" "));
                    }
                    run.clear();
                }
            }
        }
        collect_texts(&block.body, texts);
        collect_texts(&block.else_ifs, texts);
        collect_texts(&block.else_body, texts);
    }
}

fn data() -> &'static ParserData {
    DATA.get_or_init(|| {
        let blocks_file: BlocksToml = toml::from_str(BLOCKS_TOML).expect("blocks.toml");
        let mut commands_by_id = blocks_file.blocks;
        let default_blocks = blocks_file.defaults;

        let mut languages: HashMap<String, LanguageRuntime> = HashMap::new();
        let mut pending_mouths: Vec<(String, String, String)> = Vec::new();

        let all_locales = crate::generated::LOCALE_DATA
            .iter()
            .chain(crate::generated::DIALECT_LOCALE_DATA.iter())
            .chain(crate::generated::MAKECODE_LOCALE_DATA.iter())
            .chain(crate::generated::BLOCKLY_LOCALE_DATA.iter());
        for &(code, locale_toml) in all_locales {
            let locale: LocaleToml = toml::from_str(locale_toml)
                .unwrap_or_else(|e| panic!("locales/{code}.toml: {e}"));
            let mut native_specs: HashMap<String, String> = locale.specs;
            // A dialect locale brings its own catalog. Its ids never collide
            // with the Scratch ones (checked when the data is generated), and
            // an id that already exists keeps its Scratch definition.
            let mut defs: HashMap<String, BlockDef> = HashMap::new();
            for (block_id, shape) in &locale.shapes {
                let def = BlockDef {
                    shape: shape.clone(),
                    category: locale.categories.get(block_id).cloned().unwrap_or_default(),
                    inputs: Vec::new(),
                    mouth: locale.mouths.get(block_id).cloned().filter(|m| !m.is_empty()),
                    slots: locale
                        .slots
                        .get(block_id)
                        .map(|list| list.split(',').map(|k| k.trim().to_string()).collect())
                        .unwrap_or_default(),
                    inline: locale.inline.get(block_id).copied(),
                    icon: locale.icons.get(block_id).cloned(),
                };
                defs.insert(block_id.clone(), def.clone());
                commands_by_id.entry(block_id.clone()).or_insert(def);
            }
            // A locale is right-to-left when it says so. Falling back to a
            // hard-coded list of language codes would mean editing the engine
            // every time a new RTL translation is contributed.
            let is_rtl = locale
                .dir
                .as_deref()
                .map(|d| d.eq_ignore_ascii_case("rtl"))
                .unwrap_or(false);

            let else_spec = native_specs
                .get("control_else")
                .cloned()
                .unwrap_or_else(|| "else".to_string());

            // Both Blockly and MakeCode word the arm `else if` as their `else`
            // followed by their `if`: "sonst falls %1", "ansonsten wenn %1
            // dann". So the line needs no translation of its own.
            // A translation without shapes of its own takes them from the
            // locale it inherits, as it does for every other block.
            if let Some(if_spec) = native_specs.get("controls_if").cloned() {
                native_specs.insert("control_else_if".to_string(), format!("{else_spec} {if_spec}"));
            }
            if let Some(mut def) = defs.get("controls_if").cloned() {
                def.shape = "celseif".to_string();
                def.icon = None;
                defs.insert("control_else_if".to_string(), def.clone());
                commands_by_id.entry("control_else_if".to_string()).or_insert(def);
            }

            // Extract define/call keywords from locale templates
            // Template format: "define %1" → keyword = "define"
            let define_spec = native_specs
                .get("procedures_definition")
                .and_then(|s| s.split('%').next())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| "define".to_string());
            let call_spec = native_specs
                .get("procedures_call")
                .and_then(|s| s.split('%').next())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| "call".to_string());

            let mut blocks_by_hash: HashMap<String, Vec<String>> = HashMap::new();

            for (block_id, spec) in &native_specs {
                blocks_by_hash.entry(hash_spec(spec)).or_default().push(block_id.clone());
                if commands_by_id.contains_key(block_id) {
                    if let Some(icon) = extract_icon(spec) {
                        let icon_hash = hash_spec(spec).replace(&hash_spec(icon), unicode_icon(icon));
                        blocks_by_hash.entry(icon_hash).or_default().push(block_id.clone());
                    }
                    // Also register reverse: if spec contains unicode icons,
                    // register the @iconName version too
                    if let Some(at_name) = unicode_to_at_spec(spec) {
                        let at_hash = hash_spec(&at_name);
                        blocks_by_hash.entry(at_hash).or_default().push(block_id.clone());
                    }
                }
            }

            // Register aliases (e.g. Scratch 2 → Scratch 3 name mappings)
            for (alias_spec, block_id) in &locale.aliases {
                blocks_by_hash.entry(hash_spec(alias_spec)).or_default().push(block_id.clone());
                if commands_by_id.contains_key(block_id) {
                    if let Some(icon) = extract_icon(alias_spec) {
                        let icon_hash = hash_spec(alias_spec).replace(&hash_spec(icon), unicode_icon(icon));
                        blocks_by_hash.entry(icon_hash).or_default().push(block_id.clone());
                    }
                    if let Some(at_name) = unicode_to_at_spec(alias_spec) {
                        let at_hash = hash_spec(&at_name);
                        blocks_by_hash.entry(at_hash).or_default().push(block_id.clone());
                    }
                }
            }

            // Hash maps come in any order; which block wins a tie must not.
            for ids in blocks_by_hash.values_mut() {
                ids.sort();
                ids.dedup();
            }

            // A translated locale carries specs and mouth labels only; its
            // shapes live in the base. The mouths are grafted onto the base
            // definitions once every locale is known.
            let own_ids: std::collections::HashSet<String> = defs.keys().cloned().collect();
            for (block_id, label) in &locale.mouths {
                if !own_ids.contains(block_id) {
                    pending_mouths.push((code.to_string(), block_id.clone(), label.clone()));
                    if block_id == "controls_if" {
                        pending_mouths.push((code.to_string(), "control_else_if".to_string(), label.clone()));
                    }
                }
            }

            languages.insert(
                code.to_string(),
                LanguageRuntime {
                    code: code.to_string(),
                    blocks_by_hash,
                    native_specs,
                    else_spec,
                    define_spec,
                    call_spec,
                    rtl: is_rtl,
                    inherits: locale.inherits.clone(),
                    defs,
                },
            );
        }

        for (code, block_id, label) in pending_mouths {
            let mut base = languages.get(&code).and_then(|r| r.inherits.clone());
            let mut found = None;
            while let Some(name) = base {
                let runtime = match languages.get(&name) {
                    Some(r) => r,
                    None => break,
                };
                if let Some(def) = runtime.defs.get(&block_id) {
                    found = Some(def.clone());
                    break;
                }
                base = runtime.inherits.clone();
            }
            if let Some(mut def) = found.or_else(|| commands_by_id.get(&block_id).cloned()) {
                def.mouth = if label.is_empty() { None } else { Some(label) };
                if let Some(runtime) = languages.get_mut(&code) {
                    runtime.defs.insert(block_id, def);
                }
            }
        }

        ParserData { commands_by_id, languages, default_blocks }
    })
}

impl ParserData {
    /// A block's definition as its locale sees it: the dialect's own first,
    /// then the locales it inherits from, then the shared Scratch catalog.
    fn block_def(&self, locale: &str, id: &str) -> Option<&BlockDef> {
        let mut current = self.languages.get(locale);
        while let Some(runtime) = current {
            if let Some(def) = runtime.defs.get(id) {
                return Some(def);
            }
            current = runtime.inherits.as_deref().and_then(|base| self.languages.get(base));
        }
        self.commands_by_id.get(id)
    }
}

fn parse_code(code: &str, language: &str, inline: bool) -> Result<Vec<PublicNode>, String> {
    Ok(parse_internal(code, language, inline)?
        .into_iter()
        .flat_map(|blocks| blocks.into_iter().map(to_public_node))
        .collect())
}

/// A locale by name, or the first regional variant of it: `makecode-es`
/// resolves to `makecode-es-es`, `makecode-zh` to `makecode-zh-cn`.
fn resolve_locale(language: &str) -> Option<&'static str> {
    let languages = &data().languages;
    if let Some((name, _)) = languages.get_key_value(language) {
        return Some(name.as_str());
    }
    let prefix = format!("{language}-");
    let mut variants: Vec<&str> = languages.keys().filter(|k| k.starts_with(&prefix)).map(String::as_str).collect();
    variants.sort();
    variants.first().copied()
}

pub(crate) fn parse_internal(code: &str, language: &str, inline: bool) -> Result<Vec<Vec<ParsedBlock>>, String> {
    let language = resolve_locale(language).ok_or_else(|| format!("scratchblocks-wasm: unknown language '{language}'"))?;
    let requested = data()
        .languages
        .get(language)
        .ok_or_else(|| format!("scratchblocks-wasm: unknown language '{language}'"))?;
    // A Scratch locale is backed by English, so an English spec matches in
    // any document. A dialect locale is backed by the base it names instead:
    // a jwinf worksheet must not pick up Scratch's English vocabulary.
    let mut chain = vec![requested];
    let mut next = requested.inherits.as_deref();
    while let Some(base) = next {
        let runtime = data()
            .languages
            .get(base)
            .ok_or_else(|| format!("scratchblocks-wasm: locale '{language}' inherits unknown '{base}'"))?;
        chain.push(runtime);
        next = runtime.inherits.as_deref();
    }
    if requested.inherits.is_none() && language != "en" {
        chain.push(data().languages.get("en").expect("english"));
    }
    let mut parser = Parser::new(
        if inline { code.replace('\n', " ") } else { code.to_string() }
            .replace("&lt;", "<")
            .replace("&gt;", ">"),
        chain,
    );
    let mut scripts = parser.parse_file()?;
    let mut line = 1u32;
    for script in &mut scripts {
        assign_line_numbers(script, &mut line);
        color_parameters(script);
    }
    validate_unique_labels(&scripts)?;
    Ok(scripts)
}

fn assign_line_numbers(blocks: &mut [ParsedBlock], line: &mut u32) {
    for block in blocks {
        block.line_number = Some(*line);
        *line += 1;
        assign_line_numbers(&mut block.body, line);
        for arm in &mut block.else_ifs {
            assign_line_numbers(&mut arm.body, line);
        }
        assign_line_numbers(&mut block.else_body, line);
    }
}

fn validate_unique_labels(scripts: &[Vec<ParsedBlock>]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for script in scripts {
        collect_labels(script, &mut seen)?;
    }
    Ok(())
}

fn collect_labels(blocks: &[ParsedBlock], seen: &mut std::collections::BTreeSet<String>) -> Result<(), String> {
    for block in blocks {
        if let Some(label) = &block.line_label {
            if !seen.insert(label.clone()) {
                return Err(format!("scratchblocks-wasm: duplicate line label '#{label}'."));
            }
        }
        collect_labels(&block.body, seen)?;
        collect_labels(&block.else_ifs, seen)?;
        collect_labels(&block.else_body, seen)?;
    }
    Ok(())
}

fn effect_dropdown_value(children: &[Child]) -> Option<&str> {
    children.iter().find_map(|child| match child {
        Child::Input(input) if matches!(input.shape.as_str(), "dropdown" | "number-dropdown") => {
            Some(input.value.trim())
        }
        _ => None,
    })
}

fn is_sound_effect_value(value: &str) -> bool {
    let lower = value.trim().to_lowercase();
    lower == "pitch"
        || lower.contains("pan")
        || lower.contains("balance")
        || lower.contains("höhe")
        || lower.contains("hauteur")
}

fn is_looks_effect_value(value: &str) -> bool {
    let lower = value.trim().to_lowercase();
    lower == "color"
        || lower == "farbe"
        || lower == "couleur"
        || lower == "fisheye"
        || lower == "fischauge"
        || lower == "oeil de poisson"
        || lower == "whirl"
        || lower == "wirbel"
        || lower == "tourbillon"
        || lower == "pixelate"
        || lower == "pixeln"
        || lower == "pixelliser"
        || lower == "mosaic"
        || lower == "mosaik"
        || lower == "mosaïque"
        || lower == "brightness"
        || lower == "helligkeit"
        || lower == "luminosité"
        || lower == "ghost"
        || lower == "durchsichtigkeit"
        || lower == "fantôme"
        || lower == "fantome"
        || lower == "transparence"
}

fn prefer_effect_block_candidate<'a>(ids: &'a [String], children: &[Child]) -> Option<&'a str> {
    let dropdown = effect_dropdown_value(children)?;
    let preferred_prefix = if is_sound_effect_value(dropdown) {
        Some("SOUND_")
    } else if is_looks_effect_value(dropdown) {
        Some("LOOKS_")
    } else {
        None
    }?;

    ids.iter()
        .find(|id| id.starts_with(preferred_prefix))
        .map(|id| id.as_str())
}

fn to_public_node(block: ParsedBlock) -> PublicNode {
    PublicNode {
        id: block.id,
        selector: block.selector,
        shape: block.shape,
        category: normalize_category(&block.category).to_string(),
        parts: block
            .children
            .into_iter()
            .map(|child| match child {
                Child::Label(value) => PublicPart::Label { value },
                Child::Icon(name) => PublicPart::Icon { name },
                Child::Input(input) => PublicPart::Input {
                    shape: input.shape,
                    value: input.value,
                    nested: input.nested.map(|nested| Box::new(to_public_node(*nested))),
                },
            })
            .collect(),
        body: block.body.into_iter().map(to_public_node).collect(),
        else_ifs: block.else_ifs.into_iter().map(to_public_node).collect(),
        else_body: block.else_body.into_iter().map(to_public_node).collect(),
        line: block.line_number,
        source_line: block.source_line,
        label: block.line_label,
    }
}

fn to_render_block(block: ParsedBlock) -> BlockSpec {
    to_render_block_in(block, false)
}

/// `in_loop`: the block sits in the mouth of a loop, where a loop-control
/// block ("die Schleife abbrechen") is at home and gets no warning sign.
fn to_render_block_in(block: ParsedBlock, in_loop: bool) -> BlockSpec {
    let has_else_body = block.has_else;
    let mut slots = data().block_def(&block.language, &block.id).map(|def| def.slots.clone()).unwrap_or_default();
    // An input without a definition is a socket in MakeCode, so a number in it
    // is a white pill and not a field.
    let inputs = block.children.iter().filter(|child| matches!(child, Child::Input(_))).count();
    if block.language.starts_with("makecode") && slots.len() < inputs {
        slots.resize(inputs, "value".to_string());
    }
    let is_loop = matches!(block.id.as_str(), "controls_repeat_ext" | "controls_repeat" | "controls_whileUntil" | "controls_for" | "controls_forEach");
    let icon = data()
        .block_def(&block.language, &block.id)
        .and_then(|def| def.icon.clone())
        .filter(|icon| !(icon == "warning" && in_loop));
    let mut segments = Vec::new();
    let is_proc_def = block.id == "procedures_definition";
    let is_proc_call = block.id == "procedures_call";
    let call_keyword = data()
        .languages
        .get(block.language.as_str())
        .map(|l| l.call_spec.as_str())
        .unwrap_or("call");
    let mut skipped_proc_call_prefix = false;

    for child in block.children {
        match child {
            Child::Label(value) => {
                if is_proc_call && !skipped_proc_call_prefix && value.eq_ignore_ascii_case(call_keyword) {
                    skipped_proc_call_prefix = true;
                    continue;
                }
                skipped_proc_call_prefix = true;
                segments.push(SegmentSpec::Text { value })
            }
            Child::Icon(name) => segments.push(SegmentSpec::Icon { name }),
            Child::Input(input) => {
                // Reporter inputs with a nested block are rendered as inline blocks
                if input.shape == "reporter" || input.shape == "boolean" {
                    if let Some(nested) = input.nested {
                        // In procedure definitions, convert unrecognized reporter args
                        // to custom-arg blocks (pink outline)
                        let render_block = if is_proc_def && nested.id == "unrecognized" {
                            let mut custom_block = nested.as_ref().clone();
                            custom_block.category = "custom-arg".to_string();
                            custom_block.shape = input.shape.clone();
                            custom_block.id = "argument_reporter_string_number".to_string();
                            Box::new(to_render_block(custom_block))
                        } else {
                            Box::new(to_render_block(*nested))
                        };
                        segments.push(SegmentSpec::Block { block: render_block });
                        continue;
                    }
                }
                let is_dropdown_input = matches!(input.shape.as_str(), "dropdown" | "number-dropdown");
                // In procedure definitions, dropdown args become custom-arg reporters
                if is_proc_def && is_dropdown_input {
                    let custom_block = ParsedBlock {
                        id: "argument_reporter_string_number".to_string(),
                        selector: String::new(),
                        shape: "reporter".to_string(),
                        category: "custom-arg".to_string(),
                        language: block.language.clone(),
                        children: vec![Child::Label(input.value.clone())],
                        body: Vec::new(),
                        else_ifs: Vec::new(),
                        else_body: Vec::new(),
                        has_else: false,
                        line_number: None,
                        source_line: None,
                        line_label: None,
                    };
                    segments.push(SegmentSpec::Block { block: Box::new(to_render_block(custom_block)) });
                    continue;
                }
                // [XXX v] (shape "dropdown") → square field-dropdown
                // (XXX v) (shape "number-dropdown") → round input-value dropdown
                // This mirrors the scratchblocks text convention and works correctly for
                // @category-matched and unrecognized blocks alike.
                segments.push(SegmentSpec::Input {
                    input: match input.shape.as_str() {
                        "number" => "number",
                        "dropdown" => "dropdown-field",
                        "number-dropdown" => "dropdown",
                        "color" => "color",
                        "boolean" => "boolean",
                        _ => "string",
                    }
                    .to_string(),
                    value: input.value.clone(),
                    color: if input.shape == "color" { input.value } else { String::new() },
                    nested: input.nested.map(|b| Box::new(to_render_block(*b))),
                });
            }
        }
    }
    let else_segs: Vec<SegmentSpec> = if has_else_body {
        let else_label = data().languages
            .get(block.language.as_str())
            .map(|l| l.else_spec.as_str())
            .unwrap_or("else");
        vec![SegmentSpec::Text { value: else_label.to_string() }]
    } else {
        Vec::new()
    };
    BlockSpec {
        shape: normalize_shape(&block.shape).to_string(),
        category: normalize_category(&block.category).to_string(),
        line_number: block.line_number,
        source_line: block.source_line,
        mouth: data().block_def(&block.language, &block.id).and_then(|def| def.mouth.clone()),
        slots,
        inline: data().block_def(&block.language, &block.id).and_then(|def| def.inline),
        icon,
        segments,
        body: block.body.into_iter().map(|b| to_render_block_in(b, in_loop || is_loop)).collect(),
        else_ifs: block.else_ifs.into_iter().map(|b| to_render_block_in(b, in_loop)).collect(),
        else_body: block.else_body.into_iter().map(|b| to_render_block_in(b, in_loop || is_loop)).collect(),
        else_segments: else_segs,
    }
}

fn normalize_shape(shape: &str) -> &str {
    match shape {
        "c-block" | "c-block e-block" => "c-block",
        "c-block cap" => "c-block cap",
        // MakeCode's event blocks: a mouth, no notch above or below.
        "c-block hat" => "c-block hat",
        "hat" => "hat",
        "define-hat" => "define-hat",
        "cap" => "cap",
        "boolean" => "boolean",
        "reporter" | "ring" => "reporter",
        _ => "stack",
    }
}

fn normalize_category(category: &str) -> &str {
    match category {
        "event" => "events",
        "list" => "lists",
        "operator" => "operators",
        other => other,
    }
}

fn normalize_category_token(category: &str) -> &str {
    match category {
        "event" => "events",
        "list" => "lists",
        "operator" => "operators",
        "variable" => "variables",
        other => other,
    }
}

fn extract_line_label(children: &mut Vec<Child>) -> Result<Option<String>, String> {
    let Some(last) = children.last() else {
        return Ok(None);
    };
    let Child::Label(value) = last else {
        return Ok(None);
    };
    if !value.starts_with('#') {
        return Ok(None);
    }

    let raw = value.trim_start_matches('#').to_string();
    if raw.is_empty() {
        return Err("scratchblocks-wasm: empty line label '#'. Use '#name'.".to_string());
    }
    if !raw.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
        return Err(format!(
            "scratchblocks-wasm: invalid line label '#{raw}'. Allowed: a-z, A-Z, 0-9, _, -"
        ));
    }

    children.pop();
    Ok(Some(raw))
}

/// The shape word behind a category, for blocks whose words are not known here:
/// `::radio hat` opens an event block, `::loops c-block` a block with a mouth.
fn extract_shape_suffix(children: &mut Vec<Child>, makecode: bool) -> Option<&'static str> {
    let [.., Child::Label(category), Child::Label(shape)] = children.as_slice() else {
        return None;
    };
    if !category.starts_with("::") {
        return None;
    }
    let shape = match shape.as_str() {
        "hat" if makecode => "c-block hat",
        "hat" => "hat",
        "c-block" => "c-block",
        "cap" => "cap",
        _ => return None,
    };
    children.pop();
    Some(shape)
}

fn extract_category_suffix(children: &mut Vec<Child>) -> Result<Option<String>, String> {
    let Some(last) = children.last() else {
        return Ok(None);
    };
    let Child::Label(value) = last else {
        return Ok(None);
    };
    if !value.starts_with("::") {
        return Ok(None);
    }

    let raw = value.trim_start_matches("::").trim().to_string();
    if raw.is_empty() {
        return Err("scratchblocks-wasm: empty category suffix '::'. Use '::control' etc.".to_string());
    }
    if !raw.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
        return Err(format!(
            "scratchblocks-wasm: invalid category suffix '::{raw}'. Allowed: a-z, A-Z, 0-9, _, -"
        ));
    }

    children.pop();
    Ok(Some(normalize_category_token(raw.as_str()).to_string()))
}

struct Parser<'a> {
    chars: Vec<char>,
    index: usize,
    languages: Vec<&'a LanguageRuntime>,
}
/// How badly the slots of a typed block fit a definition; 0 is a perfect fit.
///
/// Many blocks share their words: "[floor v] of (2)" and "[x position v] of
/// [Cat v]", "[list v] contains (1)?" and "[abc] contains [b]?", "running time
/// (ms)" and "running time (micros)". What stands in the slots tells them apart.
fn slot_mismatch(spec: &str, def: &BlockDef, children: &[Child], wrapper: &str) -> u32 {
    let is_value = |shape: &str| shape.contains("reporter") || shape.contains("boolean");
    let mut cost = match wrapper {
        "boolean" if !def.shape.contains("boolean") => 4,
        "reporter" if !is_value(&def.shape) => 4,
        "stack" if is_value(&def.shape) => 4,
        _ => 0,
    };
    let slots: Vec<String> = tokenize_spec(spec).into_iter().filter(|t| is_placeholder(t) || is_literal_paren(t)).collect();
    let inputs: Vec<&InputNode> = children.iter().filter_map(|c| match c { Child::Input(input) => Some(input), _ => None }).collect();
    if slots.len() != inputs.len() {
        return cost;
    }
    for (slot, input) in slots.iter().zip(inputs) {
        if is_literal_paren(slot) {
            // "(ms)" arrives as a round block that holds nothing but a word.
            let typed: String = match &input.nested {
                Some(block) => block.children.iter().map(|c| match c { Child::Label(word) => word.as_str(), _ => "\u{0}" }).collect(),
                None => input.value.clone(),
            };
            let bare = |s: &str| s.chars().filter(|c| !matches!(c, ' ' | '(' | ')')).collect::<String>();
            cost += if bare(&typed) == bare(slot) { 0 } else { 3 };
            continue;
        }
        let kind = slot[1..].parse::<usize>().ok().and_then(|n| def.inputs.get(n.wrapping_sub(1))).map(|k| k.as_str()).unwrap_or("");
        let numeric = is_number_literal(input.value.trim());
        // A round menu holds a number in "note (60 v)" and a name in "(Cat v)".
        let menu = input.shape == "dropdown" || input.shape == "number-dropdown" && !numeric;
        let plain = input.nested.is_none();
        cost += if kind.starts_with("%m") {
            if menu { 0 } else if input.shape == "number-dropdown" { 1 } else { 2 }
        } else if kind.starts_with("%n") {
            if menu || matches!(input.shape.as_str(), "boolean" | "color") { 2 } else if plain && input.shape == "string" && !numeric { 1 } else { 0 }
        } else if kind.starts_with("%s") {
            if menu { 2 } else { 0 }
        } else if kind.starts_with("%b") {
            if input.shape == "boolean" { 0 } else { 2 }
        } else if kind.starts_with("%c") {
            if input.shape == "color" || !plain { 0 } else { 2 }
        } else {
            0
        };
    }
    cost
}

impl<'a> Parser<'a> {
    fn match_block_candidate(&self, children: &[Child], forced_category: Option<&str>, wrapper: &str) -> Option<(String, usize)> {
        let hash = minify_hash(&children_hash(children));
        let has_dropdown_input = children
            .iter()
            .any(|c| matches!(c, Child::Input(i) if i.shape == "dropdown"));

        const CATEGORY_PRIORITY: &[&str] = &[
            "grey", "obsolete", "music", "pen", "list", "variables", "operators", "sensing", "control", "events", "sound",
            "looks", "motion",
        ];

        fn category_rank(cat: &str) -> usize {
            CATEGORY_PRIORITY
                .iter()
                .position(|&c| c == cat)
                .map(|i| i + 1)
                .unwrap_or(0)
        }

        for (lang_idx, language) in self.languages.iter().enumerate() {
            let Some(ids) = language.blocks_by_hash.get(&hash) else {
                continue;
            };

            let candidate_ids: Vec<String> = ids
                .iter()
                .filter(|id| {
                    let Some(block_def) = data().block_def(&language.code, id) else {
                        return false;
                    };
                    if let Some(category) = forced_category {
                        normalize_category(&block_def.category) == category
                    } else {
                        true
                    }
                })
                .cloned()
                .collect();

            if candidate_ids.is_empty() {
                continue;
            }

            let cost = |id: &String| {
                match (language.native_specs.get(id), data().block_def(&language.code, id)) {
                    (Some(spec), Some(def)) => slot_mismatch(spec, def, children, wrapper),
                    _ => 0,
                }
            };
            let least = candidate_ids.iter().map(cost).min().unwrap_or(0);
            let candidate_ids: Vec<String> = candidate_ids.iter().filter(|id| cost(id) == least).cloned().collect();

            if let Some(preferred_id) = prefer_effect_block_candidate(&candidate_ids, children) {
                return Some((preferred_id.to_string(), lang_idx));
            }

            let mut best: Option<&str> = None;
            for id in &candidate_ids {
                if let Some(block_def) = data().block_def(&language.code, id) {
                    // In ambiguous locales (e.g. FR "ajouter ... à ..."), default to variables;
                    // list can still be forced explicitly via ::list.
                    if has_dropdown_input && block_def.category == "variables" {
                        best = Some(id);
                        break;
                    }
                    if let Some(current_best) = best {
                        let current_rank = data()
                            .block_def(&language.code, current_best)
                            .map(|b| category_rank(&b.category))
                            .unwrap_or(0);
                        if category_rank(&block_def.category) > current_rank {
                            best = Some(id);
                        }
                    } else {
                        best = Some(id);
                    }
                }
            }

            if let Some(best_id) = best {
                return Some((best_id.to_string(), lang_idx));
            }
        }

        None
    }

    fn new(code: String, languages: Vec<&'a LanguageRuntime>) -> Self {
        Self { chars: code.chars().collect(), index: 0, languages }
    }

    fn parse_file(&mut self) -> Result<Vec<Vec<ParsedBlock>>, String> {
        let mut lines = Vec::new();
        while self.peek().is_some() {
            if self.peek() == Some('\n') {
                self.next();
                continue;
            }
            let source_line = 1 + self.chars[..self.index].iter().filter(|c| **c == '\n').count() as u32;
            if let Some(mut line) = self.parse_line()? {
                line.block.source_line = Some(source_line);
                lines.push(line);
            }
            if self.peek() == Some('\n') {
                self.next();
            }
        }

        let mut index = 0;
        let mut scripts = Vec::new();
        while index < lines.len() {
            let mut blocks = Vec::new();
            while index < lines.len() {
                if is_hat_shape(&lines[index].shape) && !blocks.is_empty() {
                    break;
                }
                let block = self.attach_bodies(&lines, &mut index)?;
                let is_command = block.shape.contains("stack") || block.shape.contains("hat") || block.shape.contains("cap") || block.shape.contains("block");
                let is_hat = is_hat_shape(&block.shape);
                // "c-block cap" (like forever) has a rounded bottom — it terminates a script
                let is_terminal_cap = block.shape == "cap" || block.shape == "c-block cap";
                blocks.push(block);
                if !is_command {
                    break;
                }
                if index >= lines.len() || (is_hat_shape(&lines[index].shape) && !is_hat) || is_terminal_cap {
                    break;
                }
            }
            if !blocks.is_empty() {
                scripts.push(blocks);
            }
        }
        Ok(scripts)
    }

    fn attach_bodies(&self, lines: &[LineBlock], index: &mut usize) -> Result<ParsedBlock, String> {
        let mut block = lines[*index].block.clone();
        *index += 1;
        if !block.shape.contains("block") {
            return Ok(block);
        }
        block.body = self.parse_mouth(lines, index)?;
        while block.id == "controls_if" && *index < lines.len() && lines[*index].shape == "celseif" {
            let mut arm = lines[*index].block.clone();
            *index += 1;
            arm.body = self.parse_mouth(lines, index)?;
            block.else_ifs.push(arm);
        }
        if *index < lines.len() && lines[*index].shape == "celse" {
            *index += 1;
            block.else_body = self.parse_mouth(lines, index)?;
            block.has_else = true;
        }
        if *index < lines.len() && lines[*index].shape == "cend" {
            *index += 1;
        }
        Ok(block)
    }

    fn parse_mouth(&self, lines: &[LineBlock], index: &mut usize) -> Result<Vec<ParsedBlock>, String> {
        let mut blocks = Vec::new();
        while *index < lines.len() {
            let shape = lines[*index].shape.as_str();
            if matches!(shape, "celseif" | "celse" | "cend" | "hat" | "define-hat") {
                break;
            }
            blocks.push(self.attach_bodies(lines, index)?);
        }
        Ok(blocks)
    }

    fn parse_line(&mut self) -> Result<Option<LineBlock>, String> {
        let mut children = self.parse_parts(None)?;
        if children.is_empty() {
            return Ok(None);
        }
        let line_label = extract_line_label(&mut children)?;
        let forced_shape = extract_shape_suffix(&mut children, self.is_makecode());
        let forced_category = extract_category_suffix(&mut children)?;
        if children.is_empty() {
            if let Some(category) = forced_category {
                let mut block = self.paint_category_default(&category)?;
                block.line_label = line_label;
                let shape = block.shape.clone();
                return Ok(Some(LineBlock { shape, block }));
            }
            return Ok(None);
        }
        if let Some(category) = forced_category {
            let mut block = self.paint_forced_category(children, &category, "stack")?;
            if let Some(shape) = forced_shape {
                block.shape = shape.to_string();
            }
            block.line_label = line_label;
            let shape = block.shape.clone();
            return Ok(Some(LineBlock { shape, block }));
        }
        // If the line is a single boolean/reporter input with a nested block, unwrap it directly.
        // This handles standalone lines like '<mouse down?>' or '(x position)'.
        if children.len() == 1 {
            if let Child::Input(ref input) = children[0] {
                if let Some(ref nested) = input.nested {
                    let mut block = *nested.clone();
                    block.line_label = line_label;
                    let shape = block.shape.clone();
                    return Ok(Some(LineBlock { shape, block }));
                }
            }
        }
        
        // Check for procedure definition or call using language-specific keywords
        let first_label = children.first().and_then(|c| {
            if let Child::Label(v) = c { Some(v.as_str()) } else { None }
        });
        
        if let Some(label) = first_label {
            for lang in &self.languages {
                if label.eq_ignore_ascii_case(&lang.define_spec) {
                    return Ok(Some(LineBlock {
                        shape: "define-hat".to_string(),
                        block: ParsedBlock {
                            id: "procedures_definition".to_string(),
                            selector: String::new(),
                            shape: "define-hat".to_string(),
                            category: "custom".to_string(),
                            language: self.languages[0].code.clone(),
                            children,
                            body: Vec::new(),
                            else_ifs: Vec::new(),
                            else_body: Vec::new(),
                            has_else: false,
                            line_number: None,
                            source_line: None,
                            line_label,
                        },
                    }));
                }
                if label.eq_ignore_ascii_case(&lang.call_spec) {
                    return Ok(Some(LineBlock {
                        shape: "stack".to_string(),
                        block: ParsedBlock {
                            id: "procedures_call".to_string(),
                            selector: String::new(),
                            shape: "stack".to_string(),
                            category: "custom".to_string(),
                            language: self.languages[0].code.clone(),
                            children,
                            body: Vec::new(),
                            else_ifs: Vec::new(),
                            else_body: Vec::new(),
                            has_else: false,
                            line_number: None,
                            source_line: None,
                            line_label,
                        },
                    }));
                }
            }
        }
        
        let mut block = self.paint_block("stack", children)?;
        block.line_label = line_label;
        let shape = block.shape.clone();
        Ok(Some(LineBlock { shape, block }))
    }

    fn paint_category_default(&self, normalized: &str) -> Result<ParsedBlock, String> {
        let Some(default_id) = data().default_blocks.get(normalized) else {
            return Err(format!("scratchblocks-wasm: unknown category '{normalized}' in ::category suffix"));
        };

        let language = self.languages[0];
        let block_def = data()
            .block_def(&language.code, default_id)
            .ok_or_else(|| format!("scratchblocks-wasm: unknown default block id '{default_id}' for category '{normalized}'"))?;
        let spec = language
            .native_specs
            .get(default_id)
            .map(|s| s.as_str())
            .ok_or_else(|| format!("scratchblocks-wasm: missing locale spec for default block '{default_id}' in language '{}'", language.code))?;

        Ok(ParsedBlock {
            id: default_id.clone(),
            selector: String::new(),
            shape: block_def.shape.clone(),
            category: block_def.category.clone(),
            language: language.code.clone(),
            children: canonical_children(spec, false, Vec::new()),
            body: Vec::new(),
            else_ifs: Vec::new(),
            else_body: Vec::new(),
            has_else: false,
            line_number: None,
            source_line: None,
            line_label: None,
        })
    }

    fn paint_forced_category(&self, content_children: Vec<Child>, normalized: &str, fallback_shape: &str) -> Result<ParsedBlock, String> {
        if content_children.is_empty() {
            return self.paint_category_default(normalized);
        }

        if let Some((matched_id, lang_idx)) = self.match_block_candidate(&content_children, Some(normalized), fallback_shape) {
            let language = self.languages[lang_idx];
            let block_def = data().block_def(&language.code, &matched_id).expect("matched block has a definition");
            let spec = language
                .native_specs
                .get(&matched_id)
                .map(|s| s.as_str())
                .unwrap_or("");
            return Ok(ParsedBlock {
                id: matched_id,
                selector: String::new(),
                shape: block_def.shape.clone(),
                category: block_def.category.clone(),
                language: language.code.clone(),
                children: canonical_children(spec, false, content_children),
                body: Vec::new(),
                else_ifs: Vec::new(),
                else_body: Vec::new(),
                has_else: false,
                line_number: None,
                source_line: None,
                line_label: None,
            });
        }

        Ok(ParsedBlock {
            id: "unrecognized".to_string(),
            selector: String::new(),
            shape: fallback_shape.to_string(),
            category: normalized.to_string(),
            language: self.languages[0].code.clone(),
            children: content_children,
            body: Vec::new(),
            else_ifs: Vec::new(),
            else_body: Vec::new(),
            has_else: false,
            line_number: None,
            source_line: None,
            line_label: None,
        })
    }

    fn parse_parts(&mut self, end: Option<char>) -> Result<Vec<Child>, String> {
        let mut children = Vec::new();
        let mut label = String::new();
        while let Some(tok) = self.peek() {
            // Infix > operator: only possible when there's already content
            // in the current parse scope (at least one child or non-empty label).
            if tok == '>' && end == Some('>')
                && (!children.is_empty() || !label.trim().is_empty())
                && self.is_infix_greater_than()
            {
                self.flush_label(&mut label, &mut children);
                label.push(tok);
                self.next();
                continue;
            }
            if Some(tok) == end || tok == '\n' {
                break;
            }
            match tok {
                '[' => {
                    self.flush_label(&mut label, &mut children);
                    children.push(Child::Input(self.parse_string()?));
                }
                '(' => {
                    self.flush_label(&mut label, &mut children);
                    children.push(self.parse_reporter()?);
                }
                '<' => {
                    if end == Some('>') && self.is_infix_less_than() {
                        label.push(tok);
                        self.next();
                    } else {
                        self.flush_label(&mut label, &mut children);
                        children.push(self.parse_predicate()?);
                    }
                }
                ' ' | '\t' => {
                    self.next();
                    self.flush_label(&mut label, &mut children);
                }
                '@' => {
                    self.flush_label(&mut label, &mut children);
                    children.push(Child::Icon(self.parse_icon_name()));
                }
                _ => {
                    label.push(tok);
                    self.next();
                }
            }
        }
        self.flush_label(&mut label, &mut children);
        Ok(children)
    }

    fn parse_string(&mut self) -> Result<InputNode, String> {
        self.expect('[')?;
        let mut value = String::new();
        while let Some(tok) = self.peek() {
            if tok == ']' || tok == '\n' {
                break;
            }
            if tok == '\\' {
                self.next();
                if let Some(next) = self.peek() {
                    value.push(next);
                    self.next();
                }
            } else {
                value.push(tok);
                self.next();
            }
        }
        if self.peek() == Some(']') {
            self.next();
        }
        let mut is_dropdown = false;
        if value.ends_with(" v") {
            value.truncate(value.len() - 2);
            is_dropdown = true;
        }
        let shape = if is_hex_color(&value) {
            "color"
        } else if is_dropdown {
            "dropdown"
        } else {
            "string"
        };
        Ok(InputNode { shape: shape.to_string(), value, nested: None })
    }

    fn parse_reporter(&mut self) -> Result<Child, String> {
        self.expect('(')?;
        let mut inner = self.parse_parts(Some(')'))?;
        if self.peek() == Some(')') {
            self.next();
        }
        if inner.len() > 1 {
            if let Some(category) = extract_category_suffix(&mut inner)? {
                let block = self.paint_forced_category(inner, &category, "reporter")?;
                return Ok(Child::Input(InputNode { shape: "reporter".to_string(), value: String::new(), nested: Some(Box::new(block)) }));
            }
        }
        if inner.is_empty() {
            return Ok(Child::Input(InputNode { shape: "number".to_string(), value: String::new(), nested: None }));
        }

        let mut all_labels = true;
        let mut text = String::new();
        for child in &inner {
            if let Child::Label(value) = child {
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(value);
            } else {
                all_labels = false;
                break;
            }
        }

        if all_labels {
            if text.ends_with(" v") {
                let mut val = text.clone();
                val.truncate(val.len() - 2);
                return Ok(Child::Input(InputNode { shape: "number-dropdown".to_string(), value: val, nested: None }));
            }
            if inner.len() == 1 {
                if let Child::Label(value) = &inner[0] {
                    if is_number_literal(value) {
                        return Ok(Child::Input(InputNode { shape: "number".to_string(), value: value.clone(), nested: None }));
                    }
                }
            }
        }
        
        // Custom-arg reporter: (var [name]) pattern from SB3 import
        // Construct a proper ParsedBlock with custom-arg category so it renders correctly.
        if inner.len() == 2 {
            if let (Child::Label(label_first), Child::Input(input)) = (&inner[0], &inner[1]) {
                if label_first == "var" && input.nested.is_none() {
                    let child_block = ParsedBlock {
                        id: "argument_reporter_string_number".to_string(),
                        selector: String::new(),
                        shape: "reporter".to_string(),
                        category: "custom-arg".to_string(),
                        language: self.languages[0].code.clone(),
                        children: vec![
                            Child::Label(input.value.clone()),
                        ],
                        body: Vec::new(),
                        else_ifs: Vec::new(),
                        else_body: Vec::new(),
                        has_else: false,
                        line_number: None,
                        source_line: None,
                        line_label: None,
                    };
                    return Ok(Child::Input(InputNode {
                        shape: "reporter".to_string(),
                        value: String::new(),
                        nested: Some(Box::new(child_block)),
                    }));
                }
            }
        }

        // Try to paint as a reporter/ring block (e.g. '(x position)', '(() + ())')
        let nested_block = self.paint_block("reporter", inner)?;
        Ok(Child::Input(InputNode { shape: "reporter".to_string(), value: String::new(), nested: Some(Box::new(nested_block)) }))
    }

    fn parse_predicate(&mut self) -> Result<Child, String> {
        self.expect('<')?;
        let inner = self.parse_parts(Some('>'))?;
        if self.peek() == Some('>') {
            self.next();
        }
        if inner.is_empty() {
            return Ok(Child::Input(InputNode { shape: "boolean".to_string(), value: String::new(), nested: None }));
        }

        // Custom-arg boolean: <var [name]>, the boolean counterpart of the
        // (var [name]) pattern in parse_reporter. A plain <name> stays an
        // unknown predicate, so existing documents render as before.
        if inner.len() == 2 {
            if let (Child::Label(label_first), Child::Input(input)) = (&inner[0], &inner[1]) {
                if label_first == "var" && input.nested.is_none() {
                    let child_block = ParsedBlock {
                        id: "argument_reporter_boolean".to_string(),
                        selector: String::new(),
                        shape: "boolean".to_string(),
                        category: "custom-arg".to_string(),
                        language: self.languages[0].code.clone(),
                        children: vec![Child::Label(input.value.clone())],
                        body: Vec::new(),
                        else_ifs: Vec::new(),
                        else_body: Vec::new(),
                        has_else: false,
                        line_number: None,
                        source_line: None,
                        line_label: None,
                    };
                    return Ok(Child::Input(InputNode {
                        shape: "boolean".to_string(),
                        value: String::new(),
                        nested: Some(Box::new(child_block)),
                    }));
                }
            }
        }

        let nested_block = self.paint_block("boolean", inner)?;
        Ok(Child::Input(InputNode { shape: "boolean".to_string(), value: String::new(), nested: Some(Box::new(nested_block)) }))
    }

    fn is_makecode(&self) -> bool {
        self.languages[0].code.starts_with("makecode")
    }

    /// MakeCode's blocks that carry names or any number of parts, which no
    /// fixed wording covers: a function, its call, an array, a longer join.
    fn makecode_grammar(&self, shape: &str, children: &[Child]) -> Option<(&'static str, &'static str, &'static str)> {
        if !self.is_makecode() {
            return None;
        }
        let word = |n: usize| match children.get(n) {
            Some(Child::Label(word)) => word.to_lowercase(),
            _ => String::new(),
        };
        let spec = |id: &str| wording(&self.languages[0].code, id).map_or(String::new(), |(spec, _)| spec.split('%').next().unwrap_or("").trim().to_lowercase());
        let (first, second) = (word(0), word(1));
        let slots = children.iter().filter(|child| matches!(child, Child::Input(_))).count();
        if second.is_empty() && first != spec("text_join") {
            return None;
        }
        if shape == "stack" && (first == "function" || first == spec("procedures_defnoreturn")) {
            Some(("function_definition", "c-block hat", "functions"))
        } else if matches!(first.as_str(), "aufruf" | "call") {
            Some(if shape == "stack" { ("function_call", "stack", "functions") } else { ("function_call_output", "reporter", "functions") })
        } else if shape == "reporter" && matches!((first.as_str(), second.as_str()), ("array", "von" | "of")) {
            Some(("lists_create_with", "reporter", "arrays"))
        } else if shape == "reporter" && first == spec("text_join") && slots > 2 {
            Some(("text_join", "reporter", "text"))
        } else {
            None
        }
    }

    fn paint_block(&self, fallback_shape: &str, children: Vec<Child>) -> Result<ParsedBlock, String> {
        if let Some((matched_id, lang_idx)) = self.match_block_candidate(&children, None, fallback_shape) {
            let language = self.languages[lang_idx];
            let block_def = data().block_def(&language.code, &matched_id).expect("matched block has a definition");
            let spec = language.native_specs.get(&matched_id).map(|s| s.as_str()).unwrap_or("");
            return Ok(ParsedBlock {
                id: matched_id,
                selector: String::new(),
                shape: block_def.shape.clone(),
                category: block_def.category.clone(),
                language: language.code.clone(),
                children: canonical_children(
                    spec,
                    false,  // has_loop_arrow (not used by canonical_children)
                    children,
                ),
                body: Vec::new(),
                else_ifs: Vec::new(),
                else_body: Vec::new(),
                has_else: false,
                line_number: None,
                source_line: None,
                line_label: None,
            });
        }
        if let Some((id, shape, category)) = self.makecode_grammar(fallback_shape, &children) {
            return Ok(ParsedBlock {
                id: id.to_string(),
                selector: String::new(),
                shape: shape.to_string(),
                category: category.to_string(),
                language: self.languages[0].code.clone(),
                children,
                body: Vec::new(),
                else_ifs: Vec::new(),
                else_body: Vec::new(),
                has_else: false,
                line_number: None,
                source_line: None,
                line_label: None,
            });
        }
        Ok(ParsedBlock {
            id: "unrecognized".to_string(),
            selector: String::new(),
            shape: fallback_shape.to_string(),
            category: if fallback_shape == "reporter" { "variables".to_string() } else { "obsolete".to_string() },
            language: self.languages[0].code.clone(),
            children,
            body: Vec::new(),
            else_ifs: Vec::new(),
            else_body: Vec::new(),
            has_else: false,
            line_number: None,
            source_line: None,
            line_label: None,
        })
    }

    fn flush_label(&self, label: &mut String, children: &mut Vec<Child>) {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            children.push(Child::Label(trimmed.to_string()));
        }
        label.clear();
    }

    fn parse_icon_name(&mut self) -> String {
        self.next();
        let mut name = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphabetic() {
                name.push(ch);
                self.next();
            } else {
                break;
            }
        }
        name
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        match self.next() {
            Some(actual) if actual == expected => Ok(()),
            Some(actual) => Err(format!("scratchblocks-wasm: expected '{expected}', found '{actual}'")),
            None => Err(format!("scratchblocks-wasm: expected '{expected}', found end of input")),
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.index).copied()
    }

    fn next(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.index += 1;
        Some(ch)
    }

    fn is_infix_greater_than(&self) -> bool {
        // `>=` is the operator, never the predicate's close.
        if self.chars.get(self.index + 1) == Some(&'=') {
            return true;
        }
        // Inside a predicate: '>' followed by whitespace + an input-like
        // token (reporter '(', string '[', or predicate '<') is infix.
        // If followed by a label character (text), it's the predicate close.
        if !self.chars.get(self.index + 1).is_some_and(|c| c.is_whitespace()) {
            return false;
        }
        match self.chars.get(self.index + 2..) {
            Some(rest) => {
                let first_non_ws = rest.iter().skip_while(|c| c.is_whitespace()).next();
                matches!(first_non_ws, Some('(' | '[' | '<' | '"' | '\''))
            }
            None => false,
        }
    }

    fn is_infix_less_than(&self) -> bool {
        // `<=` is the operator, never a predicate's start.
        if self.chars.get(self.index + 1) == Some(&'=') {
            return true;
        }
        // Need a whitespace character right after '<'
        if !self.chars.get(self.index + 1).is_some_and(|c| c.is_whitespace()) {
            return false;
        }
        // Check what the first non-whitespace char after that is.
        // If it's '>', this '<' starts a predicate like '< >', not infix.
        match self.chars.get(self.index + 2..) {
            Some(rest) => {
                let first_non_ws = rest.iter().skip_while(|c| c.is_whitespace()).next();
                match first_non_ws {
                    Some('>') => false,   // '< >' → predicate start
                    Some(_) => true,      // '< x...' → infix operator
                    None => false,        // only whitespace remains → predicate
                }
            }
            None => false,                // nothing after whitespace → predicate
        }
    }
}

#[derive(Debug, Clone)]
struct LineBlock {
    shape: String,
    block: ParsedBlock,
}


fn tokenize_spec(spec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = spec.chars().peekable();
    
    while let Some(ch) = chars.next() {
        if ch == ' ' {
            if !current.is_empty() {
                tokens.push(current.clone());
                current.clear();
            }
        } else if ch == '%' {
            if chars.peek().map_or(false, |c| c.is_ascii_alphanumeric()) {
                if !current.is_empty() {
                    tokens.push(current.clone());
                    current.clear();
                }
                current.push('%');
                // "%1gedurende%2": some translations leave no space after the slot.
                let numbered = chars.peek().map_or(false, |c| c.is_ascii_digit());
                while let Some(&next) = chars.peek() {
                    if if numbered { next.is_ascii_digit() } else { next.is_ascii_alphanumeric() || next == '.' } {
                        current.push(next);
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(current.clone());
                current.clear();
            } else {
                current.push(ch);
            }
        } else if ch == '(' && {
            // "(ms)", "(milli g)", also glued to a word: "a(z)"
            let inner: String = chars.clone().take_while(|c| *c != ')').collect();
            !inner.trim().is_empty() && !inner.contains(['(', '%']) && chars.clone().any(|c| c == ')')
        } {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            current.push(ch);
            for next in chars.by_ref() {
                current.push(next);
                if next == ')' { break; }
            }
            tokens.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// `%1` or `%m.sprite`, but not a lone percent sign or Japanese "%にする".
/// The ids of all blocks in a text, for tests that compare it with its source.
#[cfg(test)]
pub(crate) fn block_ids(code: &str, language: &str) -> Result<Vec<String>, String> {
    fn walk(block: &ParsedBlock, out: &mut Vec<String>) {
        out.push(block.id.clone());
        for child in &block.children {
            if let Child::Input(InputNode { nested: Some(inner), .. }) = child { walk(inner, out); }
        }
        let arms = block.else_ifs.iter().flat_map(|arm| arm.body.iter());
        for inner in block.body.iter().chain(arms).chain(&block.else_body) { walk(inner, out); }
        for arm in &block.else_ifs {
            for child in &arm.children {
                if let Child::Input(InputNode { nested: Some(inner), .. }) = child { walk(inner, out); }
            }
        }
    }
    let mut out = Vec::new();
    for script in parse_internal(code, language, false)? {
        for block in &script { walk(block, &mut out); }
    }
    Ok(out)
}

/// The wording and the shape of a block in a locale or the ones it inherits from.
pub(crate) fn wording(locale: &str, id: &str) -> Option<(&'static str, &'static str)> {
    lookup(locale, id).map(|(spec, def)| (spec, def.map_or("", |def| def.shape.as_str())))
}

pub(crate) fn category(locale: &str, id: &str) -> Option<&'static str> {
    lookup(locale, id)?.1.map(|def| def.category.as_str())
}

fn lookup(locale: &str, id: &str) -> Option<(&'static str, Option<&'static BlockDef>)> {
    let mut code = locale;
    loop {
        let runtime = data().languages.get(code)?;
        if let Some(spec) = runtime.native_specs.get(id) {
            return Some((spec, data().block_def(code, id)));
        }
        code = runtime.inherits.as_deref()?;
    }
}

fn is_placeholder(token: &str) -> bool {
    token.strip_prefix('%').map_or(false, |rest| rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
}

fn canonical_children(spec: &str, _has_loop_arrow: bool, parsed_children: Vec<Child>) -> Vec<Child> {
    let mut parsed_inputs = parsed_children.into_iter().filter_map(|child| match child {
        Child::Input(input) => Some(input),
        _ => None,
    });
    let mut children = Vec::new();

    for token in tokenize_spec(spec).iter() {
        if is_literal_paren(token) {
            // the typed `(ms)` stands in for the unit label
            let _ = parsed_inputs.next();
            children.push(Child::Label(token.to_string()));
        } else if is_placeholder(token) {
            let mut input = parsed_inputs.next().unwrap_or_else(|| InputNode {
                shape: placeholder_shape(token).to_string(),
                value: String::new(),
                nested: None,
            });
            // Convert inputs to the shape required by the spec token.
            // e.g. (1 v) is parsed as "number" but %d.listItem requires "dropdown".
            // If the parsed input is already a dropdown, preserve it (e.g. %1 should accept dropdowns).
            // Only override when the spec explicitly demands a different shape.
            if input.nested.is_none() && input.shape != "boolean" && input.shape != "dropdown" && input.shape != "number-dropdown" {
                let spec_shape = placeholder_shape(token);
                if input.shape == "string"
                    || spec_shape == "dropdown"
                    || spec_shape == "number-dropdown"
                {
                    input.shape = spec_shape.to_string();
                }
            }
            children.push(Child::Input(input));
        } else if token.starts_with('@') {
            children.push(Child::Icon(token.trim_start_matches('@').to_string()));
        } else {
            children.push(Child::Label(token.to_string()));
        }
    }
    children
}

fn children_hash(children: &[Child]) -> String {
    let mut words = Vec::new();
    for child in children {
        match child {
            Child::Label(value) => words.extend(value.split(' ').filter(|w| !matches!(*w, "," | "?" | ":" | ".")).map(str::to_string)),
            Child::Icon(name) => words.push(format!("@{name}")),
            Child::Input(input) => {
                if input.shape == "dropdown" && input.value.contains('⚑') {
                    words.push("@greenFlag".to_string())
                } else {
                    words.push("_".to_string())
                }
            }
        }
    }
    words.join(" ")
}

/// A spec token that is a parenthesised unit — MakeCode's "pausiere (ms)
/// %1", "Temperatur (°C)". The notation has no way to type a literal
/// parenthesis, so the author writes `(ms)` as if it were a value; it
/// matches like one and is drawn as the label the block shows.
fn is_literal_paren(token: &str) -> bool {
    token.len() > 2 && token.starts_with('(') && token.ends_with(')') && !token[1..token.len() - 1].contains(['(', ')'])
}

fn hash_spec(spec: &str) -> String {
    let mut out = String::new();
    let tokens = tokenize_spec(spec);
    for token in tokens {
        if is_placeholder(&token) || is_literal_paren(&token) {
            out.push_str(" _ ");
        } else if !matches!(token.as_str(), "," | "?" | ":" | ".") {
            out.push_str(&token);
            out.push(' ');
        }
    }
    minify_hash(&out)
}

/// Strip Arabic short vowels and normalise letter variants for matching.
///
/// Two problems make raw string comparison useless for Arabic:
///
///   * short vowels (fatha, kasra, shadda, sukun, ...) are optional, and a
///     teacher will rarely type them — `كرِّر` in the locale must still match
///     a typed `كرر`;
///   * when they ARE typed, their order is not canonical: shadda+kasra and
///     kasra+shadda render identically but are different strings. This is
///     exactly what made the Arabic repeat block fail while Hebrew, which
///     has no such marks in these specs, worked.
///
/// Folding both away is safe here because the result is only ever used as a
/// lookup key, never displayed.
fn fold_arabic(value: &str) -> String {
    value
        .chars()
        .filter(|c| {
            // combining marks: harakat, tatweel, and the superscript alef
            !matches!(*c as u32,
                0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x0640
                | 0x06D6..=0x06DC | 0x06DF..=0x06E8 | 0x06EA..=0x06ED)
        })
        .map(|c| match c {
            // alef with any hamza/madda, and the dotless/te-marbuta variants
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            'ﷲ' => 'ا',
            c => c,
        })
        .collect()
}

fn minify_hash(value: &str) -> String {
    // Replace hyphens only between word characters (e.g. 'mouse-pointer' -> 'mouse pointer')
    // Standalone '-' operators (e.g. '_ - _') must be preserved for OPERATORS_SUBTRACT matching
    let mut result = value.replace('_', " _ ");
    // Iterate over CHARS, not bytes. `b as char` reinterprets each byte of a
    // multi-byte sequence as its own character, which turns every non-Latin
    // script into mojibake: the Arabic spec then hashes to something no user
    // input can ever match and the block falls back to the grey "unknown"
    // shape. Hebrew happened to survive only because the following
    // `split_whitespace` rejoined its mangled pieces the same way on both
    // sides of the comparison.
    let chars: Vec<char> = result.chars().collect();
    let mut out = String::with_capacity(result.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == '-' {
            let prev_word = i > 0 && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_');
            let next_word = i + 1 < chars.len() && (chars[i + 1].is_alphanumeric() || chars[i + 1] == '_');
            if prev_word && next_word {
                out.push(' ');
            } else {
                out.push('-');
            }
        } else {
            out.push(c);
        }
    }
    result = out;
    let result = result
        .replace([',', '%', '?', ':'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('ß', "ss")
        .replace('ä', "a")
        .replace('ö', "o")
        .replace('ü', "u")
        .replace(". . .", "...")
        .replace('…', "...")
        .trim()
        .to_lowercase();
    // Fold Arabic vowel marks last, so every hash — locale spec and user
    // input alike — is compared in the same normalised form.
    fold_arabic(&result)
}

fn extract_icon(spec: &str) -> Option<&str> {
    spec.split_whitespace().find(|part| part.starts_with('@'))
}

fn placeholder_shape(token: &str) -> &'static str {
    if token.starts_with("%b") {
        "boolean"
    } else if token.starts_with("%n") {
        "number"
    } else if token.starts_with("%c") {
        "color"
    } else if token.starts_with("%m") || token.starts_with("%d") {
        "dropdown"
    } else {
        "string"
    }
}

fn unicode_icon(icon: &str) -> &'static str {
    match icon {
        "@greenFlag" => "⚑",
        "@turnRight" => "↻",
        "@turnLeft" => "↺",
        "@addInput" => "▸",
        "@delInput" => "◂",
        _ => "",
    }
}

/// Reverse map: if a spec contains a unicode icon, return a version with @iconName.
/// This ensures user input with @ notation also matches specs with unicode icons.
fn unicode_to_at_spec(spec: &str) -> Option<String> {
    let unicode_to_at: &[(&str, &str)] = &[
        ("⚑", "@greenFlag"),
        ("↻", "@turnRight"),
        ("↺", "@turnLeft"),
        ("▸", "@addInput"),
        ("◂", "@delInput"),
    ];
    for (uni, at) in unicode_to_at {
        if spec.contains(uni) {
            return Some(spec.replace(uni, at));
        }
    }
    None
}

fn is_number_literal(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|ch| ch.is_ascii_digit() || matches!(ch, 'e' | 'E' | '.' | '-'))
}

fn is_hex_color(value: &str) -> bool {
    let bytes = value.as_bytes();
    if !(bytes.len() == 4 || bytes.len() == 7) || bytes.first() != Some(&b'#') {
        return false;
    }
    bytes[1..].iter().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sonst_shape() {
        // Parse a single line "sonst" in German
        let result = parse_internal("sonst", "de", false).expect("parse failed");
        // Should produce one script with one block
        assert_eq!(result.len(), 1);
        let script = &result[0];
        assert_eq!(script.len(), 1);
        let block = &script[0];
        assert_eq!(block.shape, "celse");
        assert_eq!(block.id, "CONTROL_ELSE");
    }

    #[test]
    fn test_if_else_parsing() {
        let code = r#"falls <> dann
  sage [Hallo]
sonst
  sage [Tschüss]
ende"#;
        let result = parse_internal(code, "de", false).expect("parse failed");
        assert_eq!(result.len(), 1);
        let script = &result[0];
        // Should have if block with else_body
        let if_block = &script[0];
        assert_eq!(if_block.id, "CONTROL_IF");
        assert!(!if_block.else_body.is_empty(), "else_body should not be empty");
        let else_block = &if_block.else_body[0];
        assert_eq!(else_block.id, "LOOKS_SAY");
    }

    #[test]
    fn test_sound_effect_pitch_prefers_sound_category() {
        let result = parse_internal("change [pitch v] effect by (10)", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "SOUND_CHANGEEFFECTBY");
        assert_eq!(block.category, "sound");
    }

    #[test]
    fn test_looks_effect_color_prefers_looks_category() {
        let result = parse_internal("change [color v] effect by (10)", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "LOOKS_CHANGEEFFECTBY");
        assert_eq!(block.category, "looks");
    }

    #[test]
    fn test_math_function_of_a_nested_reporter_is_an_operator() {
        for (code, language) in [
            ("[floor v] of (2.4)", "en"),
            ("[floor v] of ((5) / (2))", "en"),
            ("[floor v] of (score)", "en"),
            ("[abrunden v] von ((5) / (2))", "de"),
        ] {
            let result = parse_internal(&format!("({code})"), language, false).expect("parse failed");
            assert_eq!(result[0][0].id, "OPERATORS_MATHOP", "{code}");
        }
        for (code, language) in [("[x position v] of [Cat v]", "en"), ("[x position v] of (Cat v)", "en"), ("[x-Position v] von [Katze v]", "de")] {
            let result = parse_internal(&format!("({code})"), language, false).expect("parse failed");
            assert_eq!(result[0][0].id, "SENSING_OF", "{code}");
        }
    }

    #[test]
    fn test_units_and_menus_tell_blocks_apart() {
        for (code, language, id) in [
            ("(running time (ms))", "makecode-en", "device_get_running_time"),
            ("(running time (micros))", "makecode-en", "device_get_running_time_micros"),
            ("<[scores v] contains (x)?>", "en", "DATA_LISTCONTAINSITEM"),
            ("<[scores] contains [x]?>", "en", "OPERATORS_CONTAINS"),
            ("speel drum (5) gedurende (0.25) maten", "nl", "music.playDrumForBeats"),
        ] {
            let result = parse_internal(code, language, false).expect("parse failed");
            assert_eq!(result[0][0].id, id, "{code}");
        }
    }

    #[test]
    fn test_category_default_motion_suffix() {
        let result = parse_internal("::motion", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "MOTION_MOVESTEPS");
        assert_eq!(block.category, "motion");
    }

    #[test]
    fn test_category_suffix_with_free_text_forces_category() {
        let result = parse_internal("you are great ::motion", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "unrecognized");
        assert_eq!(block.category, "motion");
        assert_eq!(block.shape, "stack");
        assert!(matches!(&block.children[0], Child::Label(v) if v == "you"));
    }

    #[test]
    fn test_category_suffix_with_free_text_and_label_suffix() {
        let result = parse_internal("you are great ::motion #m1", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.category, "motion");
        assert_eq!(block.line_label.as_deref(), Some("m1"));
    }

    #[test]
    fn test_category_suffix_matches_list_block_when_text_fits() {
        let result = parse_internal("add (12) to [my list v] ::list", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "DATA_ADDTOLIST");
        assert_eq!(block.category, "list");
    }

    #[test]
    fn test_category_suffix_matches_variable_block_when_text_fits() {
        let result = parse_internal("change [score v] by (1) ::variable", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "DATA_CHANGEVARIABLEBY");
        assert_eq!(block.category, "variables");
    }

    #[test]
    fn test_french_ajouter_defaults_to_variable() {
        let result = parse_internal("ajouter (test) à [list v]", "fr", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "DATA_CHANGEVARIABLEBY");
        assert_eq!(block.category, "variables");
    }

    #[test]
    fn test_french_ajouter_forced_list_with_category_suffix() {
        let result = parse_internal("ajouter (test) à [list v] ::list", "fr", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "DATA_ADDTOLIST");
        assert_eq!(block.category, "list");
    }

    #[test]
    fn test_french_turn_right_alias_keeps_turn_icon() {
        let result = parse_internal("tourner droite de (90) degrés", "fr", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "MOTION_TURNRIGHT");
        assert!(matches!(block.children.get(1), Some(Child::Icon(name)) if name == "turnRight"));
    }

    #[test]
    fn test_french_control_stop_has_dropdown_input() {
        let result = parse_internal("arrêter [tout v]", "fr", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "CONTROL_STOP");
        assert!(matches!(block.children.get(1), Some(Child::Input(input)) if input.shape == "dropdown"));
    }

    #[test]
    fn test_at_category_no_longer_forces_category() {
        let result = parse_internal("@motion", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "unrecognized");
        assert_eq!(block.category, "obsolete");
    }

    #[test]
    fn test_line_label_suffix_and_line_numbers() {
        let result = parse_internal("repeat (2) #loop\nmove (10) steps #step\nend", "en", false).expect("parse failed");
        let block = &result[0][0];
        assert_eq!(block.id, "CONTROL_REPEAT");
        assert_eq!(block.line_label.as_deref(), Some("loop"));
        assert_eq!(block.line_number, Some(1));
        assert_eq!(block.body[0].line_label.as_deref(), Some("step"));
        assert_eq!(block.body[0].line_number, Some(2));
    }

    #[test]
    fn test_duplicate_line_label_fails() {
        let err = parse_internal("move (10) steps #dup\nturn cw (15) degrees #dup", "en", false)
            .expect_err("duplicate label should fail");
        assert!(err.contains("duplicate line label"));
    }
}

/// A hat block starts a script: the event hats and the `define` hat. A
/// definition cannot hang under another block in Scratch, so it must never be
/// glued to the script above it.
fn is_hat_shape(shape: &str) -> bool {
    shape == "hat" || shape == "define-hat"
}


/// The name an `unrecognized` reporter / boolean or an argument reporter
/// carries: its one label.
fn argument_name(block: &ParsedBlock) -> Option<&str> {
    if block.id != "unrecognized" && !block.id.starts_with("argument_reporter") {
        return None;
    }
    match block.children.as_slice() {
        [Child::Label(name)] => Some(name.as_str()),
        _ => None,
    }
}

/// Parameters of a custom block are pink in Scratch wherever they are used.
/// In a script that starts with a `define`, a bare `(name)` / `<name>` that
/// matches one of the definition's parameters becomes a custom-arg
/// reporter / boolean, like the one in the define hat itself.
fn color_parameters(script: &mut [ParsedBlock]) {
    let Some(first) = script.first() else { return };
    if first.id != "procedures_definition" {
        return;
    }
    let mut params: Vec<String> = Vec::new();
    for child in &first.children {
        if let Child::Input(input) = child {
            if let Some(nested) = &input.nested {
                if let Some(name) = argument_name(nested) {
                    params.push(name.to_string());
                }
            }
        }
    }
    if params.is_empty() {
        return;
    }
    for block in script.iter_mut().skip(1) {
        color_parameters_in(block, &params);
    }
}

fn color_parameters_in(block: &mut ParsedBlock, params: &[String]) {
    for child in &mut block.children {
        if let Child::Input(input) = child {
            if let Some(nested) = input.nested.as_mut() {
                let is_arg = nested.id == "unrecognized"
                    && argument_name(nested).map_or(false, |n| params.iter().any(|p| p == n));
                if is_arg {
                    nested.id = if nested.shape == "boolean" {
                        "argument_reporter_boolean".to_string()
                    } else {
                        "argument_reporter_string_number".to_string()
                    };
                    nested.category = "custom-arg".to_string();
                } else {
                    color_parameters_in(nested, params);
                }
            }
        }
    }
    for inner in block.body.iter_mut().chain(block.else_ifs.iter_mut()).chain(block.else_body.iter_mut()) {
        color_parameters_in(inner, params);
    }
}

/// Writes down every block of every language, reads it back and expects the same
/// block, once with plain slots and once with a block in each of them.
#[cfg(test)]
mod every_block {
    use super::*;

    /// Cannot be read back from the bare words, for a reason of their own.
    const KNOWN: &[(&str, &str)] = &[
        ("*", "control_else"),                    // the word alone, as CONTROL_ELSE
        ("*", "text_join"),                       // has no words
        ("*", "function_call"),                   // a call of a custom block
        ("*", "procedures_callnoreturn"),
        ("fr", "DATA_ADDTOLIST"),                 // "ajouter (…) à […]" means a variable unless "::list" says so
        ("fa", "EVENT_WHENGREATERTHAN"),          // "<" opens a condition
        ("fa", "videoSensing.whenMotionGreaterThan"),
        ("*", "ev3.whenBrightnessLessThan"),
        ("*", "ev3.whenDistanceLessThan"),
        ("tr", "ev3.motorTurnCounterClockwise"),
        ("*", "wedo2.playNoteFor"),               // same words as ev3.beepNote
        ("jwinf-de", "colourRGB"),                // "( %1, %2, %3 )"
        ("makecode-ko", "math_op2"),
        ("makecode-pt-pt", "radio_set_group"),    // starts with the word for "define"
    ];

    fn fill(spec: &str, inputs: &[String], nested: bool) -> String {
        let mut out = String::new();
        let mut chars = spec.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '%' && chars.peek().map_or(false, |d| d.is_ascii_digit()) {
                let mut n = String::new();
                while let Some(d) = chars.peek().filter(|d| d.is_ascii_digit()) { n.push(*d); chars.next(); }
                let i: usize = n.parse().unwrap();
                let kind = inputs.get(i - 1).map(|s| s.as_str()).unwrap_or("%s");
                out.push_str(if kind.starts_with("%b") { if nested { "<(1) = (2)>" } else { "<>" } }
                    else if kind.starts_with("%m") { "[abc v]" }
                    else if kind.starts_with("%d") { if nested { "((1) + (2))" } else { "(5 v)" } }
                    else if kind.starts_with("%c") { "[#ff0000]" }
                    else if kind.starts_with("%n") { if nested { "((1) + (2))" } else { "(10)" } }
                    else if nested { "((1) + (2))" } else { "[abc]" });
            } else { out.push(c); }
        }
        out
    }

    #[test]
    fn reads_back_as_itself() {
        let d = data();
        let mut wrong = Vec::new();
        for (code, rt) in &d.languages {
            for (id, spec) in &rt.native_specs {
                let Some(def) = d.block_def(code, id) else { continue };
                if KNOWN.iter().any(|(c, k)| k == id && (*c == "*" || c == code)) { continue; }
                for nested in [false, true] {
                    let text = fill(spec, &def.inputs, nested);
                    let text = if def.shape.contains("reporter") { format!("({text})") } else if def.shape.contains("boolean") { format!("<{text}>") } else { text };
                    let blocks = parse_internal(&text, code, false).expect("parse failed");
                    let got = &blocks[0][0].id;
                    // Two blocks with the very same words and slots cannot be told apart.
                    let twin = rt.native_specs.get(got).map_or(false, |other| hash_spec(other) == hash_spec(spec))
                        && d.block_def(code, got).map_or(false, |o| {
                            let kinds = |inputs: &[String]| inputs.iter().map(|k| k.chars().take(2).collect::<String>()).collect::<Vec<_>>();
                            o.shape.contains("reporter") == def.shape.contains("reporter") && (kinds(&o.inputs) == kinds(&def.inputs) || nested)
                        });
                    if got != id && !twin { wrong.push(format!("{code} {id} -> {got}: {text}")); }
                }
            }
        }
        wrong.sort();
        assert!(wrong.is_empty(), "{} blocks read as another one:\n{}", wrong.len(), wrong.join("\n"));
    }
}
