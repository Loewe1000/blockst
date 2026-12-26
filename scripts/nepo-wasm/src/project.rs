//! Reads a program exported from the Open Roberta Lab (`.xml`) and writes it
//! in the notation `nepo()` takes.
//!
//! The file names blocks, fields and menu entries by their ids, and so does
//! the catalog: the pattern of a block says in which order its fields appear,
//! `values` says which label an entry has. A block without a pattern becomes a
//! grey block with its id, so that a gap in a program shows.

use crate::catalog::{self, FieldDef, Language, Token};
use crate::procedures;
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Deserialize)]
struct Options {
    language: String,
    /// "calliope", "calliopev3", "microbit", or empty to take it from the file.
    #[serde(default)]
    platform: String,
}

#[derive(Serialize)]
pub struct Project {
    pub platform: String,
    /// One text per group of blocks, in the order of the file.
    pub scripts: Vec<String>,
    /// Ids of the blocks the catalog does not have.
    pub unknown: Vec<String>,
    /// The catalog ids of everything written, for the round trip in `tests/`.
    #[serde(skip)]
    pub written: Vec<String>,
}

pub fn read(options: &[u8], file: &[u8]) -> Result<String, String> {
    let options: Options = serde_json::from_slice(options).map_err(|e| format!("nepo: invalid options: {e}"))?;
    let project = read_xml(file, &options.language, &options.platform)?;
    serde_json::to_string(&project).map_err(|e| e.to_string())
}

pub fn read_xml(file: &[u8], language: &str, platform: &str) -> Result<Project, String> {
    let text = std::str::from_utf8(file).map_err(|_| "nepo: the project is not valid UTF-8.".to_string())?;
    let xml = Document::parse(text.trim_start_matches('\u{feff}').trim_start())
        .map_err(|e| format!("nepo: not an Open Roberta program, expected the .xml the lab exports: {e}"))?;
    let language = catalog::catalog()
        .languages
        .get(language)
        .ok_or_else(|| format!("nepo: unknown language '{language}'"))?;
    // An export holds the program and, behind it, the robot configuration.
    let program = xml.descendants().find(|n| named(*n, "program")).unwrap_or(xml.root_element());
    let set = program
        .descendants()
        .find(|n| named(*n, "block_set"))
        .ok_or("nepo: not an Open Roberta program, there is no <block_set> in it.")?;
    let robot = set.attribute("robottype").unwrap_or("calliope").to_lowercase();
    let platform = match platform {
        "" if robot.starts_with("microbit") => "microbit",
        "" if matches!(robot.as_str(), "calliope" | "calliopev3") => &robot,
        "" => return Err(format!("nepo: the program is for '{robot}'; Blockst draws calliope, calliopev3 and microbit. Name one as `platform` to draw what they share.")),
        wanted => wanted,
    };
    let mut writer = Writer { language, platform: platform.to_string(), unknown: BTreeSet::new(), written: Vec::new() };
    let mut scripts = Vec::new();
    for instance in set.children().filter(|n| named(*n, "instance")) {
        let mut lines = Vec::new();
        let blocks = sequence(instance);
        // Under Start everything is indented: the declarations sit in its mouth
        // and the rest follows it.
        let start = blocks.first().is_some_and(|b| kind(*b).ends_with("Controls_start"));
        for (index, block) in blocks.iter().enumerate() {
            if writer.reports(*block) {
                // On a line of its own a value needs no brackets.
                let value = writer.value(*block);
                let bare = value.strip_prefix('(').and_then(|v| v.strip_suffix(')'));
                lines.push(bare.unwrap_or(&value).to_string());
            } else {
                writer.statement(*block, usize::from(start && index > 0), &mut lines);
            }
        }
        if !lines.is_empty() {
            scripts.push(lines.join("\n"));
        }
    }
    Ok(Project { platform: platform.to_string(), scripts, unknown: writer.unknown.into_iter().collect(), written: writer.written })
}

fn named(node: Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}

fn kind<'a>(block: Node<'a, '_>) -> &'a str {
    block.attribute("type").unwrap_or("")
}

/// The blocks of a stack: side by side in the lab's own files, chained by
/// `<next>` in plain Blockly.
fn sequence<'a, 'b>(parent: Node<'a, 'b>) -> Vec<Node<'a, 'b>> {
    let mut out = Vec::new();
    for block in parent.children().filter(|n| named(*n, "block")) {
        let mut next = Some(block);
        while let Some(block) = next {
            out.push(block);
            next = block.children().find(|n| named(*n, "next")).and_then(|n| n.children().find(|c| named(*c, "block")));
        }
    }
    out
}

/// Fields, values and mouths; a block that can grow keeps the grown ones in
/// `<repetitions>`.
fn parts<'a, 'b>(block: Node<'a, 'b>, tag: &str, name: &str) -> Option<Node<'a, 'b>> {
    block
        .children()
        .flat_map(|n| if named(n, "repetitions") { n.children().collect() } else { vec![n] })
        .find(|n| named(*n, tag) && n.attribute("name") == Some(name))
}

fn field<'a>(block: Node<'a, '_>, name: &str) -> Option<&'a str> {
    parts(block, "field", name).map(|n| n.text().unwrap_or(""))
}

/// The id under which the catalog has this block.
fn catalog_id(block: Node) -> String {
    let id = kind(block);
    match id {
        "controls_if" => "robControls_if",
        "mbedControls_start" | "robControls_start_ardu" => "robControls_start",
        "robControls_wait" => "robControls_wait_for",
        "controls_repeat" => "controls_repeat_ext",
        // "gib gedrückt Taste A": the sensor is picked from a menu, the block
        // means the same as the one the sensor has to itself.
        "robSensors_getSample" => {
            let sensor = field(block, "SENSORTYPE").unwrap_or("KEY_PRESSED").split('_').next().unwrap_or("").to_lowercase();
            return format!("robSensors_{sensor}_getSample");
        }
        _ => id,
    }
    .to_string()
}

struct Writer<'l> {
    language: &'l Language,
    platform: String,
    unknown: BTreeSet<String>,
    written: Vec<String>,
}

impl Writer<'_> {
    fn known(&self, id: &str) -> bool {
        catalog::supports(id, &self.platform) && self.language.specs.contains_key(id)
    }

    fn reports(&self, block: Node) -> bool {
        let id = catalog_id(block);
        catalog::catalog().blocks.get(&id).is_some_and(|def| def.shape == "value") && !self.is_command(&id, block)
    }

    /// "remove" from a list is a statement, "get" is a value.
    fn is_command(&self, id: &str, block: Node) -> bool {
        id == "robLists_getIndex" && field(block, "MODE") == Some("REMOVE")
    }

    /// The word in front of a mouth: "mache", "sonst".
    fn keyword(&self, id: &str, mouth: &str) -> String {
        let rows = self.language.specs.get(id).map(|p| p.rows.as_slice()).unwrap_or(&[]);
        rows.iter()
            .find(|row| row.iter().any(|t| matches!(t, Token::Field(name) if name == mouth)))
            .and_then(|row| row.iter().find_map(|t| match t { Token::Literal(text) => Some(text.clone()), _ => None }))
            .unwrap_or_default()
    }

    fn foreign(&mut self, id: &str, name: &str) -> String {
        self.unknown.insert(name.to_string());
        self.written.push(id.to_string());
        let rows = &self.language.specs[id].rows;
        let word = rows.first().and_then(|row| match row.first() { Some(Token::Literal(text)) => Some(text.as_str()), _ => None });
        format!("{} \"{name}\"", word.unwrap_or_default())
    }

    fn body(&mut self, block: Node, mouth: &str, depth: usize, lines: &mut Vec<String>) {
        if let Some(mouth) = parts(block, "statement", mouth) {
            for inner in sequence(mouth) {
                self.statement(inner, depth + 1, lines);
            }
        }
    }

    fn statement(&mut self, block: Node, depth: usize, lines: &mut Vec<String>) {
        let pad = "  ".repeat(depth);
        let id = catalog_id(block);
        if !self.known(&id) || (id == "robControls_wait_for" && parts(block, "value", "WAIT1").is_some()) {
            let line = self.foreign("foreign_statement", kind(block));
            lines.push(format!("{pad}{line}"));
            let inside: Vec<_> = block
                .children()
                .flat_map(|n| if named(n, "repetitions") { n.children().collect() } else { vec![n] })
                .filter(|n| named(*n, "statement"))
                .collect();
            for mouth in inside {
                for inner in sequence(mouth) {
                    self.statement(inner, depth + 1, lines);
                }
            }
            return;
        }
        if matches!(id.as_str(), "robControls_if" | "robControls_ifElse") {
            let otherwise = self.keyword("robControls_ifElse", "ELSE");
            for arm in 0.. {
                let mouth = format!("DO{arm}");
                if arm > 0 && parts(block, "value", &format!("IF{arm}")).is_none() && parts(block, "statement", &mouth).is_none() {
                    break;
                }
                // The wording knows the first condition only.
                let line = self.words("robControls_if", block, arm);
                lines.push(if arm == 0 { format!("{pad}{line}") } else { format!("{pad}{otherwise} {line}") });
                self.body(block, &mouth, depth, lines);
            }
            if id == "robControls_ifElse" || parts(block, "statement", "ELSE").is_some() {
                lines.push(format!("{pad}{otherwise}"));
                self.body(block, "ELSE", depth, lines);
            }
            return;
        }
        if matches!(id.as_str(), procedures::DEFINE | procedures::DEFINE_RETURN) {
            self.written.push(id.clone());
            let name = field(block, "NAME").unwrap_or_default();
            lines.push(format!("{pad}{} {name}", procedures::keyword(self.language)));
            for mouth in ["ST", "STACK"] {
                self.body(block, mouth, depth, lines);
            }
            if id == procedures::DEFINE_RETURN {
                let row = procedures::return_row(self.language).cloned().unwrap_or_default();
                let line = self.row(&id, block, row, 0);
                lines.push(format!("{pad}{line}"));
            }
            return;
        }
        let line = if id == procedures::CALL { self.call(&id, block) } else { self.words(&id, block, 0) };
        lines.push(format!("{pad}{line}"));
        for mouth in ["ST", "DO"] {
            self.body(block, mouth, depth, lines);
        }
    }

    /// `name(parameter: value)`. The parameters are named, because a call may
    /// end up on a page without its definition.
    fn call(&mut self, id: &str, block: Node) -> String {
        self.written.push(id.to_string());
        let mutation = block.children().find(|n| named(*n, "mutation"));
        let name = mutation.and_then(|n| n.attribute("name")).or_else(|| field(block, "NAME")).unwrap_or_default();
        let parameters = mutation.into_iter().flat_map(|n| n.children()).filter(|n| named(*n, "arg"));
        let mut arguments = Vec::new();
        for (index, parameter) in parameters.enumerate() {
            let inner = parts(block, "value", &format!("ARG{index}")).and_then(|n| n.children().find(|c| named(*c, "block")));
            let value = inner.map_or("()".to_string(), |inner| self.value(inner));
            arguments.push(format!("{}: {value}", parameter.attribute("name").unwrap_or_default()));
        }
        format!("{name}({})", arguments.join(", "))
    }

    fn value(&mut self, block: Node) -> String {
        let id = catalog_id(block);
        if id == procedures::CALL_VALUE && self.known(&id) {
            return self.call(&id, block);
        }
        if !self.known(&id) || self.unlabelled(&id, block) {
            return format!("({})", self.foreign("foreign_value", kind(block)));
        }
        let words = self.words(&id, block, 0);
        let plain = matches!(id.as_str(), "text" | "variables_get" | "logic_boolean")
            || id == "math_number" && !words.starts_with(['-', '+']);
        if plain { words } else { format!("({words})") }
    }

    /// An entry this catalog has no label for, like the constant `e`.
    fn unlabelled(&self, id: &str, block: Node) -> bool {
        let fields = &catalog::catalog().blocks[id].fields;
        fields.iter().any(|(name, def)| {
            matches!(def.kind.as_str(), "dropdown" | "image")
                && !def.values.is_empty()
                && selected(block, name).is_some_and(|value| !def.values.iter().any(|v| v == value))
        })
    }

    /// The rows without a mouth, with the block's own entries in place.
    fn words(&mut self, id: &str, block: Node, arm: usize) -> String {
        if arm == 0 {
            self.written.push(id.to_string());
        }
        let def = &catalog::catalog().blocks[id];
        let mouth = |t: &Token| matches!(t, Token::Field(name) if def.fields.get(name).is_some_and(|f| f.kind == "statement"));
        let rows = self.language.specs[id].rows.iter().filter(|row| !row.iter().any(mouth));
        self.row(id, block, rows.flatten().cloned().collect(), arm)
    }

    fn row(&mut self, id: &str, block: Node, row: Vec<Token>, arm: usize) -> String {
        let def = &catalog::catalog().blocks[id];
        let mut out: Vec<String> = Vec::new();
        for token in row {
            match token {
                Token::Literal(text) => out.push(text),
                Token::Field(name) => {
                    let Some(field) = def.fields.get(&name) else { continue };
                    let part = self.part(id, block, &name, field, arm);
                    if !part.trim().is_empty() {
                        out.push(part.trim().to_string());
                    }
                }
            }
        }
        out.join(" ")
    }

    fn part(&mut self, id: &str, block: Node, name: &str, def: &FieldDef, arm: usize) -> String {
        let options = self.language.dropdown_options(id, name);
        match def.kind.as_str() {
            "value" | "inline_value" => {
                let name = if name == "IF0" { format!("IF{arm}") } else { name.to_string() };
                let inner = parts(block, "value", &name).and_then(|n| n.children().find(|c| named(*c, "block")));
                let absent = def.absent_from.as_deref().is_some_and(|source| {
                    let values = &catalog::catalog().blocks[id].fields[source].values;
                    selected(block, source).and_then(|value| values.iter().position(|v| v == value)).is_some_and(|index| def.absent_for.contains(&index))
                });
                match inner {
                    Some(inner) => self.value(inner),
                    None if def.optional || absent => String::new(),
                    // In a function without a result there is nothing to fill.
                    None if id == procedures::LEAVE && name == "VALUE" => String::new(),
                    None => "()".to_string(),
                }
            }
            "dropdown" | "mode" | "image" => {
                let value = selected(block, name);
                let index = value.and_then(|value| def.values.iter().position(|v| v == value));
                index
                    .and_then(|index| options.get(index))
                    // The fields without ids store what they show.
                    .or_else(|| options.iter().find(|label| Some(label.as_str()) == value))
                    .or_else(|| def.default.as_ref().and_then(|d| options.iter().find(|label| *label == d)))
                    .or_else(|| options.first())
                    .cloned()
                    .unwrap_or_default()
            }
            "label" => {
                let source = def.label_from.as_deref();
                let index = source.and_then(|source| {
                    let value = selected(block, source)?;
                    catalog::catalog().blocks[id].fields.get(source)?.values.iter().position(|v| v == value)
                });
                // The colour sensor's `values` are its types, in the menu's order.
                let index = index.or_else(|| match selected(block, source?)? {
                    "LIGHT" => Some(1),
                    "RGB" => Some(2),
                    _ => None,
                });
                options.get(index.unwrap_or(0)).cloned().unwrap_or_default()
            }
            "config_port" => selected(block, name).unwrap_or("").to_string(),
            "variable" | "variable_name" => field(block, name).unwrap_or(def.default.as_deref().unwrap_or("")).to_string(),
            "number" => field(block, name).filter(|n| n.trim().parse::<f64>().is_ok()).unwrap_or("0").trim().to_string(),
            "colour" => field(block, name).unwrap_or("#ff0000").to_lowercase(),
            "matrix" => {
                let cell = |x: usize, y: usize| match field(block, &format!("P{x}{y}")).unwrap_or("").trim().chars().next() {
                    Some('0') | None => '.',
                    Some(level) => level,
                };
                let rows: Vec<String> = (0..5).map(|y| (0..5).map(|x| cell(x, y)).collect()).collect();
                rows.join("|")
            }
            "text" => quoted(field(block, name).unwrap_or("")),
            _ => String::new(),
        }
    }
}

/// What a menu of the block holds; the ports of a sensor go by another name.
fn selected<'a>(block: Node<'a, '_>, name: &str) -> Option<&'a str> {
    let generic = || field(block, "SENSORTYPE").and_then(|t| t.split_once('_')).map(|(_, mode)| mode);
    match name {
        "PORT" => field(block, "PORT").or_else(|| field(block, "SENSORPORT")),
        "NOTE" => field(block, "NOTE").or_else(|| field(block, "FREQUENCE")),
        "MODE" => field(block, "MODE").or_else(generic),
        _ => field(block, name),
    }
    .map(str::trim)
    .filter(|value| !value.is_empty())
}

/// Between the quotes the text does not hold itself.
fn quoted(text: &str) -> String {
    let text = text.replace(['\n', '\r'], " ");
    if !text.contains('"') {
        format!("\"{text}\"")
    } else if !text.contains('\'') {
        format!("'{text}'")
    } else if !text.contains(']') {
        format!("[{text}]")
    } else {
        format!("\"{}\"", text.replace('"', "”"))
    }
}
