//! Reads a saved MakeCode project and writes its blocks in Blockst's notation.
//!
//! A project comes as `.hex` (the source sits between the program's records),
//! as `.mkcd` (LZMA over JSON), as the JSON inside, or as the bare Blockly XML
//! of `main.blocks`. The XML names blocks, fields and menu entries by id;
//! `data/dialects/makecode-fields.json`, read out of the running editors, knows
//! the reading order of the fields and the label of every menu entry, and the
//! locales know the wording.

use crate::parser::{category, wording};
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Fields {
    blocks: HashMap<String, Vec<String>>,
    calliope: HashMap<String, Vec<String>>,
    /// German, English and category of blocks the locales do not have.
    words: HashMap<String, [String; 3]>,
    menus: HashMap<String, HashMap<String, [String; 2]>>,
}

fn fields() -> &'static Fields {
    static FIELDS: OnceLock<Fields> = OnceLock::new();
    FIELDS.get_or_init(|| serde_json::from_str(include_str!("../data/dialects/makecode-fields.json")).expect("makecode-fields.json"))
}

#[derive(Deserialize)]
struct Options {
    #[serde(default)]
    language: String,
    /// "makecode", "makecode-calliope", or empty to take it from the project.
    #[serde(default)]
    target: String,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(Deserialize))]
struct Project {
    name: String,
    /// The profile that draws it, "makecode" or "makecode-calliope".
    profile: String,
    /// One text per stack of blocks, in the order of the workspace.
    scripts: Vec<String>,
    /// Ids of blocks without a wording here, usually from an extension.
    unknown: Vec<String>,
}

pub fn read(options: &[u8], file: &[u8]) -> Result<String, String> {
    let options: Options = serde_json::from_slice(options).map_err(|e| format!("invalid options: {e}"))?;
    let source = unpack(file)?;
    let calliope = match options.target.as_str() {
        "" => source.calliope,
        target => target == "makecode-calliope",
    };
    let profile = if calliope { "makecode-calliope" } else { "makecode" };
    let locale = [format!("{profile}-{}", options.language), format!("makecode-{}", options.language)]
        .into_iter()
        .find(|code| wording(code, "device_forever").is_some())
        .ok_or_else(|| format!("no MakeCode texts for the language '{}'", options.language))?;
    let xml = Document::parse(&source.blocks).map_err(|e| format!("the project's blocks are not valid XML: {e}"))?;
    let mut writer = Writer { german: options.language == "de", locale, calliope, unknown: BTreeSet::new() };
    let mut scripts = Vec::new();
    for block in xml.root_element().children().filter(|n| n.has_tag_name_local("block")) {
        let mut lines = Vec::new();
        if writer.is_value(block) {
            lines.push(writer.value(block, false));
        } else {
            writer.stack(block, 0, &mut lines);
        }
        scripts.push(lines.join("\n"));
    }
    serde_json::to_string(&Project { name: source.name, profile: profile.to_string(), scripts, unknown: writer.unknown.into_iter().collect() })
        .map_err(|e| e.to_string())
}

// ── The file ────────────────────────────────────────────────────────────────

struct Source {
    name: String,
    calliope: bool,
    blocks: String,
}

fn unpack(file: &[u8]) -> Result<Source, String> {
    let file = file.strip_prefix(b"\xef\xbb\xbf").unwrap_or(file);
    let start = file.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(0);
    match &file[start..] {
        [b'<', ..] => {
            let blocks = text(file)?;
            Ok(Source { name: String::new(), calliope: looks_like_calliope(&blocks), blocks })
        }
        [b'{', ..] => from_json(file, false),
        [b':', ..] => from_hex(&text(file)?),
        [0x5d, ..] => from_json(&unlzma(file)?, false),
        [0x89, b'P', b'N', b'G', ..] => Err("a MakeCode picture (.png) cannot be read; save the project as .hex or .mkcd instead".into()),
        _ => Err("not a MakeCode project; expected a .hex or .mkcd file, or the XML of main.blocks".into()),
    }
}

fn text(bytes: &[u8]) -> Result<String, String> {
    String::from_utf8(bytes.to_vec()).map_err(|_| "the file is not valid UTF-8".to_string())
}

fn unlzma(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    lzma_rs::lzma_decompress(&mut &bytes[..], &mut out).map_err(|e| format!("the packed project cannot be read: {e:?}"))?;
    Ok(out)
}

/// `{"main.blocks": …, "pxt.json": …}`, or that as text under "source".
fn from_json(bytes: &[u8], calliope: bool) -> Result<Source, String> {
    let json: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| format!("the project is not valid JSON: {e}"))?;
    let target = json.pointer("/meta/targetVersions/targetId").or_else(|| json.pointer("/meta/target")).and_then(|t| t.as_str()).unwrap_or("");
    let calliope = calliope || target.contains("calliope");
    if let Some(source) = json.get("source").and_then(|s| s.as_str()) {
        return from_json(source.as_bytes(), calliope);
    }
    let blocks = json.get("main.blocks").and_then(|b| b.as_str()).unwrap_or("").to_string();
    if blocks.trim().is_empty() {
        return Err("the project holds no blocks, it was written in JavaScript or Python".into());
    }
    let config = json.get("pxt.json").and_then(|c| c.as_str()).unwrap_or("{}");
    let config: serde_json::Value = serde_json::from_str(config).unwrap_or_default();
    let version = config.pointer("/targetVersions/targetId").and_then(|t| t.as_str()).unwrap_or("");
    Ok(Source {
        name: config.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
        calliope: calliope || version.contains("calliope") || looks_like_calliope(&blocks),
        blocks,
    })
}

/// Only the Calliope mini has these blocks.
fn looks_like_calliope(blocks: &str) -> bool {
    ["device_set_led_color", "block_dual_motor", "block_single_motor", "basic_show_compass", "device_turn_rgb_led_off"].iter().any(|id| blocks.contains(id))
}

/// MakeCode hides the source in data records behind a magic number: the length
/// of a JSON header and of the text, then both.
fn from_hex(hex: &str) -> Result<Source, String> {
    const MAGIC: &str = "41140E2FB82FA2BB";
    let missing = || "this .hex file holds no project source; it was not saved by MakeCode".to_string();
    // A 16-byte record of plain data: ":10", address, type 00 or 0E, data, checksum.
    let record = |line: &str| -> Option<Vec<u8>> {
        let line = line.trim_end();
        if !line.is_ascii() || !line.starts_with(":10") || line.len() != 43 || !matches!(line.get(7..9), Some("00" | "0E" | "0e")) {
            return None;
        }
        (9..41).step_by(2).map(|i| u8::from_str_radix(&line[i..i + 2], 16).ok()).collect()
    };
    let mut lines = hex.lines();
    let head = lines
        .by_ref()
        .find(|line| line.get(9..25).is_some_and(|data| data.eq_ignore_ascii_case(MAGIC)))
        .and_then(|line| record(line))
        .ok_or_else(missing)?;
    let meta_len = u16::from_le_bytes([head[8], head[9]]) as usize;
    let text_len = u32::from_le_bytes([head[10], head[11], head[12], head[13]]) as usize;
    let data: Vec<u8> = lines.filter_map(record).flatten().take(meta_len + text_len).collect();
    if data.len() < meta_len + text_len {
        return Err("the project source in this .hex file is cut off".into());
    }
    let meta: serde_json::Value = serde_json::from_slice(&data[..meta_len]).map_err(|_| missing())?;
    let calliope = ["target", "pxtTarget"].iter().any(|k| meta.get(*k).and_then(|t| t.as_str()).unwrap_or("").contains("calliope"));
    let packed = &data[meta_len..];
    match meta.get("compression").and_then(|c| c.as_str()).unwrap_or("") {
        "LZMA" => {
            let plain = unlzma(packed)?;
            let head = ["headerSize", "metaSize"].iter().find_map(|k| meta.get(*k).and_then(|n| n.as_u64())).unwrap_or(0) as usize;
            // The editor counts characters as JavaScript does, not bytes.
            let head = bytes_of(&plain, head);
            let inner: serde_json::Value = plain.get(..head).and_then(|h| serde_json::from_slice(h).ok()).unwrap_or_default();
            let calliope = calliope || inner.pointer("/targetVersions/targetId").and_then(|t| t.as_str()).unwrap_or("").contains("calliope");
            from_json(plain.get(head..).unwrap_or(&[]), calliope)
        }
        "" => from_json(packed, calliope),
        other => Err(format!("the project source is packed with '{other}', which cannot be read")),
    }
}

/// How many bytes the first `units` UTF-16 units of a text take.
fn bytes_of(text: &[u8], units: usize) -> usize {
    let mut left = units;
    let text = String::from_utf8_lossy(text);
    text.chars().take_while(|c| { let fits = left > 0; left = left.saturating_sub(c.len_utf16()); fits }).map(char::len_utf8).sum()
}

/// Pictures saved before 2018 hold one field per LED, "LED<column><row>".
fn old_leds(block: Node) -> Option<String> {
    field(block, "LED00")?;
    let row = |y: usize| -> String {
        (0..).map_while(|x| field(block, &format!("LED{x}{y}"))).map(|on| if on == "TRUE" { '#' } else { '.' }).collect()
    };
    Some(format!("[{}]", (0..5).map(row).collect::<Vec<_>>().join("|")))
}

// ── The blocks ──────────────────────────────────────────────────────────────

trait Local {
    fn has_tag_name_local(&self, name: &str) -> bool;
}
impl Local for Node<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}

struct Writer {
    german: bool,
    locale: String,
    calliope: bool,
    unknown: BTreeSet<String>,
}

fn kind<'a>(block: Node<'a, '_>) -> &'a str {
    block.attribute("type").unwrap_or("")
}

fn field<'a>(block: Node<'a, '_>, name: &str) -> Option<&'a str> {
    block.children().find(|n| n.has_tag_name_local("field") && n.attribute("name") == Some(name)).map(|n| n.text().unwrap_or(""))
}

/// The block in an input, or the grey one that stands there until it gets one.
fn plugged<'a, 'b>(input: Node<'a, 'b>) -> Option<Node<'a, 'b>> {
    input.children().find(|n| n.has_tag_name_local("block")).or_else(|| input.children().find(|n| n.has_tag_name_local("shadow")))
}

fn input<'a, 'b>(block: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    block
        .children()
        .find(|n| (n.has_tag_name_local("value") || n.has_tag_name_local("statement")) && n.attribute("name") == Some(name))
        .and_then(plugged)
}

fn mutation(block: Node, name: &str) -> usize {
    block.children().find(|n| n.has_tag_name_local("mutation")).and_then(|m| m.attribute(name)).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// Typed text, so that the brackets around it stay the only ones.
fn literal(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\\' | '[' | ']' | '(' | ')' | '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' => out.push_str("\\\\n"),
            '\r' => {}
            _ => out.push(ch),
        }
    }
    out
}

impl Writer {
    fn say(&self, de: &str, en: &str) -> String {
        if self.german { de } else { en }.to_string()
    }

    /// Fields and inputs in the order the block shows them.
    fn names(&self, block: Node) -> Vec<String> {
        let id = kind(block);
        let table = fields();
        if let Some(names) = table.calliope.get(id).filter(|_| self.calliope).or_else(|| table.blocks.get(id)) {
            return names.clone();
        }
        block
            .children()
            .filter_map(|n| {
                let name = n.attribute("name")?;
                Some(match n.tag_name().name() {
                    "field" => format!("d:{name}"),
                    "value" => format!("i:{name}"),
                    "statement" => format!("s:{name}"),
                    _ => return None,
                })
            })
            .collect()
    }

    fn menu(&self, block: Node, name: &str) -> String {
        let value = field(block, name).unwrap_or("");
        let menus = &fields().menus;
        let label = menus
            .get(&format!("{}.{name}", kind(block)))
            .and_then(|menu| menu.get(value))
            // The same entry in another block's menu: "Button.A" is "A" everywhere.
            .or_else(|| value.contains('.').then(|| menus.values().find_map(|menu| menu.get(value))).flatten());
        match label {
            Some([de, en]) => self.say(de, en),
            // Arcade pictures: the name, or nothing of the pixels.
            None if value.contains(['`', '\n']) => match value.split('`').nth(1) {
                Some(name) if !name.contains(['\n', '\\']) => name.to_string(),
                _ => "…".to_string(),
            },
            // An entry without a label shows the last part of its name.
            None => value.rsplit('.').next().unwrap_or(value).to_string(),
        }
    }

    /// The locale's id for a block; some have one per operator.
    fn spec_id(&self, block: Node) -> String {
        let id = kind(block);
        let by = |name: &str, pairs: &[(&str, &str)]| {
            let value = field(block, name).unwrap_or("");
            pairs.iter().find(|(v, _)| *v == value).map(|(_, suffix)| format!("{id}_{suffix}"))
        };
        match id {
            "logic_compare" => by("OP", &[("EQ", "eq"), ("NEQ", "ne"), ("LT", "lt"), ("LTE", "le"), ("GT", "gt"), ("GTE", "ge")]),
            "logic_operation" => by("OP", &[("AND", "and"), ("OR", "or")]),
            "math_arithmetic" => by("OP", &[("ADD", "add"), ("MINUS", "sub"), ("MULTIPLY", "mul"), ("DIVIDE", "div"), ("POWER", "pow")]),
            "logic_boolean" => Some(if field(block, "BOOL") == Some("FALSE") { "logic_boolean_false" } else { "logic_boolean_true" }.to_string()),
            _ => None,
        }
        .unwrap_or_else(|| id.to_string())
    }

    fn is_value(&self, block: Node) -> bool {
        let id = kind(block);
        if ["variables_get", "variables_get_reporter", "text", "math_js_op", "math_js_round", "lists_create_with", "function_call_output", "typescript_expression"].contains(&id)
            || id.starts_with("argument_reporter") || id.starts_with("math_") {
            return true;
        }
        match wording(&self.locale, &self.spec_id(block)) {
            Some((_, shape)) => shape.contains("reporter") || shape.contains("boolean"),
            None => false,
        }
    }

    fn stack(&mut self, first: Node, depth: usize, lines: &mut Vec<String>) {
        let mut next = Some(first);
        while let Some(block) = next {
            self.statement(block, depth, lines);
            next = block.children().find(|n| n.has_tag_name_local("next")).and_then(plugged);
        }
    }

    fn body(&mut self, block: Node, name: &str, depth: usize, lines: &mut Vec<String>) {
        if let Some(first) = input(block, name) {
            self.stack(first, depth + 1, lines);
        }
    }

    fn statement(&mut self, block: Node, depth: usize, lines: &mut Vec<String>) {
        let pad = "  ".repeat(depth);
        let end = wording(&self.locale, "scratchblocks:end").map_or("end", |(spec, _)| spec);
        match kind(block) {
            "controls_if" => {
                let otherwise = wording(&self.locale, "control_else").map_or("else", |(spec, _)| spec);
                let head = wording(&self.locale, "controls_if").map_or("if %1 then", |(spec, _)| spec);
                for i in 0..=mutation(block, "elseif") {
                    let line = head.replace("%1", &self.slot(block, &format!("IF{i}"), true));
                    lines.push(if i == 0 { format!("{pad}{line}") } else { format!("{pad}{otherwise} {line}") });
                    self.body(block, &format!("DO{i}"), depth, lines);
                }
                if mutation(block, "else") > 0 {
                    lines.push(format!("{pad}{otherwise}"));
                    self.body(block, "ELSE", depth, lines);
                }
                lines.push(format!("{pad}{end}"));
            }
            "function_definition" | "procedures_defnoreturn" => {
                let word = self.say("Funktion", "function");
                let mut line = format!("{word} {}", literal(field(block, "function_name").or_else(|| field(block, "NAME")).unwrap_or("")));
                for argument in arguments(block) {
                    line.push_str(&format!(" ({})", literal(argument.attribute("name").unwrap_or(""))));
                }
                lines.push(format!("{pad}{line}"));
                self.body(block, "STACK", depth, lines);
                lines.push(format!("{pad}{end}"));
            }
            "typescript_statement" => {
                // JavaScript that has no blocks, shown as a grey block with its lines.
                let source = block.children().find(|n| n.has_tag_name_local("mutation"));
                for i in 0.. {
                    let Some(line) = source.and_then(|m| m.attribute(format!("line{i}").as_str())) else { break };
                    if !line.trim().is_empty() {
                        lines.push(format!("{pad}{} ::extension", literal(line.trim_end())));
                    }
                }
            }
            _ => {
                let mut line = self.line(block);
                let mouths: Vec<String> = self.names(block).iter().filter_map(|n| n.strip_prefix("s:").map(str::to_string)).collect();
                let has_mouth = !mouths.is_empty() || block.children().any(|n| n.has_tag_name_local("statement"));
                // Words of its own do not tell Blockst that there is a mouth.
                if has_mouth && line.rsplit_once(' ').is_some_and(|(_, last)| last.starts_with("::") && !last.ends_with([')', '>'])) {
                    let first = !block.ancestors().skip(1).any(|n| n.has_tag_name_local("block"));
                    line.push_str(if first { " hat" } else { " c-block" });
                }
                lines.push(format!("{pad}{line}"));
                if has_mouth {
                    for name in mouths.iter().map(String::as_str).chain(mouths.is_empty().then_some("HANDLER")) {
                        self.body(block, name, depth, lines);
                    }
                    lines.push(format!("{pad}{end}"));
                }
            }
        }
    }

    /// The words of a block with everything that is plugged into it.
    fn line(&mut self, block: Node) -> String {
        let id = kind(block);
        let count = mutation(block, "items");
        match id {
            "function_call" | "function_call_output" | "procedures_callnoreturn" => {
                let mutated = block.children().find(|n| n.has_tag_name_local("mutation"));
                let name = mutated.and_then(|m| m.attribute("name")).or_else(|| field(block, "function_name")).unwrap_or("");
                let mut line = format!("{} {}", self.say("Aufruf", "call"), literal(name));
                for argument in arguments(block) {
                    let slot = self.slot(block, argument.attribute("id").unwrap_or(""), argument.attribute("type") == Some("boolean"));
                    line.push_str(&format!(" {slot}"));
                }
                return line;
            }
            "lists_create_with" if count > 0 => {
                let slots: Vec<String> = (0..count).map(|i| self.slot(block, &format!("ADD{i}"), false)).collect();
                return format!("{} {}", self.say("Array von", "array of"), slots.join(" "));
            }
            "lists_create_with" => return self.words("lists_create_empty", &[]).unwrap_or_default(),
            "text_join" if count > 2 => {
                let slots: Vec<String> = (0..count).map(|i| self.slot(block, &format!("ADD{i}"), false)).collect();
                let word = wording(&self.locale, "text_join").map_or("join", |(spec, _)| spec).replace("%1", "").replace("%2", "");
                return format!("{} {}", word.trim(), slots.join(" "));
            }
            "math_js_op" | "math_js_round" => {
                let op = self.menu(block, "OP");
                // "atan2 of … and …" and the whole-number operators take two.
                return match (field(block, "OP"), input(block, "ARG1").is_some()) {
                    (Some("idiv" | "imul"), _) => format!("{} [{op} v] {} ::math", self.slot(block, "ARG0", false), self.slot(block, "ARG1", false)),
                    (_, true) => format!("[{op} v] {} {} ::math", self.slot(block, "ARG0", false), self.slot(block, "ARG1", false)),
                    _ => format!("[{op} v] {} ::math", self.slot(block, "ARG0", false)),
                };
            }
            _ => {}
        }
        let slots: Vec<String> = self
            .names(block)
            .iter()
            .filter(|n| !n.starts_with("s:"))
            // The operator is part of the wording.
            .filter(|n| !(n.as_str() == "d:OP" && ["logic_compare", "logic_operation", "math_arithmetic"].contains(&id)))
            .map(|name| self.part(block, name))
            .collect();
        let spec_id = self.spec_id(block);
        // The optional end of a block, folded away until its plus is clicked.
        let shown = self.names(block).iter().take_while(|n| n.starts_with("s:") || !n.starts_with("i:") || input(block, &n[2..]).is_some()).count();
        let cut = wording(&self.locale, &spec_id).is_some_and(|(spec, _)| spec.contains(&format!("%{}", shown + 1)));
        if cut && shown < slots.len() && mutation(block, "_expanded") == 0 {
            // The micro:bit's editor words these blocks without the end.
            let base = format!("makecode-{}", self.locale.rsplit_once("calliope-").map_or("", |(_, language)| language));
            if let Some((spec, _)) = wording(&base, &spec_id).filter(|(spec, _)| spec.contains(&format!("%{shown}")) && !spec.contains(&format!("%{}", shown + 1))) {
                return fill(spec, &slots);
            }
            let folded = block.children().any(|n| n.has_tag_name_local("mutation") && n.attribute("_expanded").is_some());
            if let (true, Some((spec, _)), Some(category)) = (folded, wording(&self.locale, &spec_id), category(&self.locale, &spec_id)) {
                if let Some(at) = spec.find(&format!("%{shown}")).filter(|_| shown > 0) {
                    return format!("{} ::{category}", fill(&spec[..at + 2], &slots));
                }
            }
        }
        if let Some(line) = self.words(&spec_id, &slots) {
            return line;
        }
        if let Some([de, en, category]) = fields().words.get(id) {
            return format!("{} ::{category}", fill(&self.say(de, en), &slots));
        }
        self.unknown.insert(id.to_string());
        let slots = slots.iter().map(|s| format!(" {s}")).collect::<String>();
        format!("{}{slots} ::extension", literal(&id.replace('_', " ")))
    }

    fn words(&self, id: &str, slots: &[String]) -> Option<String> {
        wording(&self.locale, id).map(|(spec, _)| fill(spec, slots))
    }

    fn part(&mut self, block: Node, name: &str) -> String {
        let (sort, name) = name.split_at(2);
        match sort {
            "i:" => self.slot(block, name, false),
            "v:" => format!("[{} v]", literal(field(block, name).unwrap_or(""))),
            "d:" => format!("[{} v]", literal(&self.menu(block, name))),
            _ => old_leds(block).unwrap_or_else(|| self.plain(field(block, name).unwrap_or(""))),
        }
    }

    /// A field with an editor of its own: LEDs, a melody, a colour, a number.
    fn plain(&self, value: &str) -> String {
        let value = value.trim();
        let inner = value.trim_matches(|c| c == '`' || c == '"').trim();
        let rows: Vec<String> = inner.lines().map(|l| l.chars().filter(|c| !c.is_whitespace()).collect::<String>()).filter(|l| !l.is_empty()).collect();
        if rows.len() == 5 && rows.iter().all(|r| r.chars().all(|c| c == '.' || c == '#')) {
            return format!("[{}]", rows.join("|"));
        }
        let hex = value.strip_prefix('#').or_else(|| value.strip_prefix("0x")).filter(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
        if let Some(hex) = hex {
            return format!("[#{}]", hex.to_ascii_lowercase());
        }
        if value.parse::<f64>().is_ok() {
            return format!("({value})");
        }
        if value.contains('.') && !value.contains(' ') {
            return format!("[{} v]", value.rsplit('.').next().unwrap_or(value));
        }
        format!("[{}]", literal(inner))
    }

    fn slot(&mut self, block: Node, name: &str, condition: bool) -> String {
        match input(block, name) {
            Some(inner) => self.value(inner, condition),
            None if condition => "<>".to_string(),
            // Older projects know only the upper limit of a random number.
            None if name == "min" && kind(block) == "device_random" => "(0)".to_string(),
            None => "()".to_string(),
        }
    }

    fn value(&mut self, block: Node, condition: bool) -> String {
        let id = kind(block);
        match id {
            "text" => return format!("[{}]", literal(field(block, "TEXT").unwrap_or(""))),
            "math_number" | "math_whole_number" | "math_integer" | "math_number_minmax" => {
                let value = block.children().find(|n| n.has_tag_name_local("field")).and_then(|n| n.text()).unwrap_or("0");
                return format!("({value})");
            }
            "variables_get" | "variables_get_reporter" => return format!("({})", literal(field(block, "VAR").unwrap_or(""))),
            "device_note" => return format!("[{}]", note(field(block, "name").or_else(|| field(block, "note")).unwrap_or("262"), self.german)),
            "toggleOnOff" | "toggleHighLow" | "toggleUpDown" | "toggleYesNo" | "toggleWinLose" | "toggleDownUp" => {
                let on = block.children().find(|n| n.has_tag_name_local("field")).and_then(|n| n.text()).unwrap_or("true").eq_ignore_ascii_case("true");
                return format!("<{}>", wording(&self.locale, if on { "logic_boolean_true" } else { "logic_boolean_false" }).map_or("true", |(s, _)| s));
            }
            _ if id.starts_with("argument_reporter") => return format!("({})", literal(field(block, "VALUE").unwrap_or(""))),
            _ => {}
        }
        // A grey block that is nothing but one field shows just that field.
        let names = self.names(block);
        if wording(&self.locale, &self.spec_id(block)).is_none() {
            if let [only] = names.as_slice() {
                match only.split_at(2) {
                    ("d:", name) => return format!("({} v)", literal(&self.menu(block, name))),
                    ("f:", name) => return self.plain(field(block, name).unwrap_or("")),
                    _ => {}
                }
            }
        }
        let boolean = wording(&self.locale, &self.spec_id(block)).map_or(condition, |(_, shape)| shape.contains("boolean"));
        let line = self.line(block);
        if boolean { format!("<{line}>") } else { format!("({line})") }
    }
}

/// Puts the slots into "wait %1 ms". Goes through the wording once, for typed
/// text may hold a "%1" as well.
fn fill(spec: &str, slots: &[String]) -> String {
    let mut out = String::new();
    let mut rest = spec;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match rest.chars().next().and_then(|c| c.to_digit(10)).filter(|n| *n > 0) {
            Some(n) => {
                out.push_str(slots.get(n as usize - 1).map_or("()", String::as_str));
                rest = &rest[1..];
            }
            None => out.push('%'),
        }
    }
    out + rest
}

fn arguments<'a, 'b>(block: Node<'a, 'b>) -> Vec<Node<'a, 'b>> {
    block.children().filter(|n| n.has_tag_name_local("mutation")).flat_map(|m| m.children()).filter(|n| n.has_tag_name_local("arg")).collect()
}

/// A tone is stored by its frequency and shown by its name.
fn note(frequency: &str, german: bool) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    const OCTAVES: [(&str, &str); 3] = [("Tiefes", "Low"), ("Mittleres", "Middle"), ("Hohes", "High")];
    let Ok(hertz) = frequency.trim().parse::<f64>() else { return frequency.to_string() };
    if hertz <= 0.0 {
        return frequency.to_string();
    }
    let key = (12.0 * (hertz / 440.0).log2()).round() as i32 + 57;
    let exact = 440.0 * 2f64.powf((key - 57) as f64 / 12.0);
    match (key.div_euclid(12) - 3, NAMES[key.rem_euclid(12) as usize]) {
        (octave @ 0..=2, name) if (exact - hertz).abs() < 1.5 => {
            let (de, en) = OCTAVES[octave as usize];
            format!("{} {}", if german { de } else { en }, if german && name == "B" { "H" } else { name })
        }
        _ => frequency.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(file: &[u8], language: &str) -> serde_json::Value {
        let options = format!("{{\"language\":\"{language}\"}}");
        serde_json::from_str(&read(options.as_bytes(), file).unwrap()).unwrap()
    }

    const HEX: &[u8] = include_bytes!("../tests/makecode/punkte.hex");
    const MKCD: &[u8] = include_bytes!("../tests/makecode/punkte.mkcd");
    const BLOCKS: &[u8] = include_bytes!("../tests/makecode/punkte.blocks");

    #[test]
    fn reads_a_hex_file() {
        let project = project(HEX, "de");
        assert_eq!(project["name"], "Punkte sammeln");
        assert_eq!(project["profile"], "makecode-calliope");
        assert_eq!(project["unknown"].as_array().unwrap().len(), 0);
        assert_eq!(project["scripts"][0], "beim Start\n  setze [Punkte v] auf (0)\n  zeige Symbol [Herz v]\n  zeige LEDs [#...#|.#.#.|..#..|.#.#.|#...#]\nende");
        assert_eq!(
            project["scripts"][1],
            "wenn Knopf [A v] geklickt\n  wenn <(Punkte) > (10)> dann\n    zeige Text [50 %1 \\[gut\\] \\<3]\n  ansonsten wenn <falsch> dann\n  ansonsten\n    ändere [Punkte v] um (1)\n  ende\nende"
        );
        assert_eq!(project["scripts"][2], "Funktion tuWas (zahl)\n  zeige Zahl (zahl)\nende");
    }

    #[test]
    fn every_way_to_save_holds_the_same_blocks() {
        let (mkcd, blocks) = (project(MKCD, "en"), project(BLOCKS, "en"));
        assert_eq!(mkcd["name"], "Punkte sammeln");
        assert_eq!(mkcd["profile"], "makecode");
        assert_eq!(mkcd["scripts"], blocks["scripts"]);
        assert!(mkcd["scripts"][1].as_str().unwrap().starts_with("on button [A v] pressed\n  if <(Punkte) > (10)> then"));
        // A language the menus are not known in still gets its own wording.
        assert!(project(BLOCKS, "fr")["scripts"][0].as_str().unwrap().contains("[heart v]"));
    }

    #[test]
    fn says_what_is_wrong_with_a_file() {
        let error = |file: &[u8]| read(b"{\"language\":\"de\"}", file).unwrap_err();
        assert!(error(b"hello").contains("not a MakeCode project"));
        assert!(error(b":10000000000102030405060708090A0B0C0D0E0F78\n:00000001FF\n").contains("no project source"));
        assert!(error(b"{\"main.ts\":\"x\"}").contains("no blocks"));
        let cut = HEX.split(|b| *b == b'\n').take(8).collect::<Vec<_>>().join(&b'\n');
        assert!(error(&cut).contains("cut off"));
        assert!(read(b"{\"language\":\"xx\"}", BLOCKS).unwrap_err().contains("language 'xx'"));
    }

    #[test]
    fn functions_arrays_and_foreign_events_are_blocks() {
        let ids = |text: &str| crate::parser::block_ids(text, "makecode-de").unwrap();
        assert_eq!(ids("Funktion tuWas (zahl)\n  zeige Zahl (1)\nende"), ["function_definition", "unrecognized", "device_show_number"]);
        assert_eq!(ids("Aufruf tuWas (1)"), ["function_call"]);
        assert_eq!(ids("setze [Liste v] auf (Array von (1) (2) (3))")[1], "lists_create_with");
        // One script with a mouth, not three loose lines.
        assert_eq!(crate::parser::parse_internal("wenn Alarm (1) ::extension hat\n  zeige Zahl (1)\nende", "makecode-de", false).unwrap()[0].len(), 1);
    }

    #[test]
    fn projects_of_the_first_editors() {
        let leds: String = (0..5).flat_map(|y| (0..5).map(move |x| format!("<field name=\"LED{x}{y}\">{}</field>", if x == y { "TRUE" } else { "FALSE" }))).collect();
        let xml = format!("<xml><block type=\"procedures_defnoreturn\"><field name=\"NAME\">bild</field><statement name=\"STACK\"><block type=\"device_show_leds\">{leds}</block></statement></block><block type=\"pxt-on-start\"><statement name=\"HANDLER\"><block type=\"procedures_callnoreturn\"><mutation name=\"bild\"/><field name=\"NAME\">bild</field></block></statement></block></xml>");
        let project = project(xml.as_bytes(), "de");
        assert_eq!(project["scripts"][0], "Funktion bild\n  zeige LEDs [#....|.#...|..#..|...#.|....#]\nende");
        assert_eq!(project["scripts"][1], "beim Start\n  Aufruf bild\nende");
        assert_eq!(bytes_of("Höhle{".as_bytes(), 5), 6);
    }

    /// Every file of a folder of projects has to come back block for block:
    /// BLOCKST_MAKECODE_CORPUS=/path cargo test corpus -- --nocapture
    #[test]
    fn corpus() {
        let Ok(folder) = std::env::var("BLOCKST_MAKECODE_CORPUS") else { return };
        let (mut files, mut blocks, mut wrong, mut unknown) = (0, 0, Vec::new(), HashMap::<String, usize>::new());
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            for language in ["de", "en"] {
                let answer = read(format!("{{\"language\":\"{language}\"}}").as_bytes(), &bytes);
                let Ok(answer) = answer else {
                    if language == "de" { println!("{}: {}", path.display(), answer.unwrap_err()); }
                    continue;
                };
                files += 1;
                let project: Project = serde_json::from_str(&answer).unwrap();
                for id in &project.unknown { *unknown.entry(id.clone()).or_default() += 1; }
                let source = unpack(&bytes).unwrap();
                let xml = Document::parse(&source.blocks).unwrap();
                let locale = format!("{}-{language}", project.profile);
                let writer = Writer { german: true, locale: locale.clone(), calliope: source.calliope, unknown: BTreeSet::new() };
                for (script, block) in project.scripts.iter().zip(xml.root_element().children().filter(|n| n.has_tag_name_local("block"))) {
                    let mut expected = HashMap::<String, i32>::new();
                    // A grey block counts only where nothing covers it.
                    let covered = |n: Node| n.has_tag_name_local("shadow") && n.parent().is_some_and(|p| p.children().any(|c| c.has_tag_name_local("block")));
                    for n in block.descendants().filter(|n| n.has_tag_name_local("block") || n.has_tag_name_local("shadow")) {
                        if n.ancestors().any(covered) { continue; }
                        let id = writer.spec_id(n);
                        if wording(&locale, &id).is_some() { *expected.entry(id).or_default() += 1; }
                    }
                    let mut found = HashMap::<String, i32>::new();
                    match crate::parser::block_ids(script, &locale) {
                        Ok(ids) => for id in ids { *found.entry(id).or_default() += 1; },
                        Err(e) => wrong.push(format!("{language} {}: {e}\n{script}", path.display())),
                    }
                    blocks += expected.values().sum::<i32>();
                    for (id, n) in &expected {
                        // Those with more than two parts, and the word pairs MakeCode writes alike.
                        if ["text_join", "lists_create_with", "toggleOnOff", "device_plot_bar_graph"].contains(&id.as_str()) || id.starts_with("logic_boolean") { continue; }
                        let got = found.get(id).copied().unwrap_or(0);
                        if got != *n {
                            let words = wording(&locale, id).unwrap().0;
                            let word = words.split('%').map(str::trim).max_by_key(|w| w.len()).unwrap_or("").trim_start_matches(char::is_numeric).trim();
                            let line = script.lines().find(|l| l.contains(word)).unwrap_or("");
                            wrong.push(format!("{language} {id}: {got} of {n}   {}   in {}", line.trim(), path.file_name().unwrap().to_string_lossy()));
                        }
                    }
                }
            }
        }
        println!("{files} files, {blocks} blocks, {} wrong", wrong.len());
        let mut unknown: Vec<_> = unknown.into_iter().collect();
        unknown.sort_by_key(|(id, n)| (std::cmp::Reverse(*n), id.clone()));
        println!("without a wording: {:?}", &unknown[..unknown.len().min(60)]);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
