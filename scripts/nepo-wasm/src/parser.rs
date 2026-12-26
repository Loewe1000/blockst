//! Text -> NEPO blocks.
//!
//! The surface syntax is indentation-based, as in the prototype brief:
//!
//! ```text
//! Start
//!   Zeige Text "Hallo"
//!   Wiederhole unendlich oft
//!     Schalte RGB LED an (#ff0000)
//!   Ende
//! ```
//!
//! A line is matched against the localised pattern of every block the selected
//! platform offers. `Ende` is optional — the indentation already says where a
//! mouth closes — but accepted, because teaching material tends to write it.

use crate::catalog::{self, Binding, Language, Pattern, Token};
use crate::model::{BlockSpec, DocumentSpec, RowSpec, ScriptSpec, SegmentSpec};
use crate::procedures;
use crate::render::render_document;
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Debug, Deserialize)]
pub struct Request {
    pub code: String,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    pub theme: Option<String>,
    pub scale: Option<f32>,
    #[serde(default)]
    pub font: String,
    #[serde(default)]
    pub widths: Option<HashMap<String, f32>>,
}

fn default_language() -> String {
    "de".to_string()
}

fn default_platform() -> String {
    "calliope".to_string()
}

struct Line {
    indent: usize,
    text: String,
    number: usize,
}

/// Where a `//` comment begins, which is not inside a quoted text.
fn comment_start(line: &str) -> usize {
    let mut quote = None;
    for (at, ch) in line.char_indices() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => {}
            None if matches!(ch, '"' | '\'') => quote = Some(ch),
            None if line[at..].starts_with("//") => return at,
            None => {}
        }
    }
    // A lone apostrophe opens no text.
    if quote.is_some() { line.find("//").unwrap_or(line.len()) } else { line.len() }
}

fn scan(code: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for (index, raw) in code.lines().enumerate() {
        let without_comment = &raw[..comment_start(raw)];
        if without_comment.trim().is_empty() {
            continue;
        }
        // A tab counts as two columns, which is enough to keep relative depth
        // consistent for any file that does not mix tabs and spaces mid-line.
        let indent = without_comment
            .chars()
            .take_while(|ch| ch.is_whitespace())
            .map(|ch| if ch == '\t' { 2 } else { 1 })
            .sum();
        lines.push(Line {
            indent,
            text: without_comment.trim().to_string(),
            number: index + 1,
        });
    }
    lines
}

fn is_closer(text: &str) -> bool {
    matches!(
        text.trim().to_lowercase().as_str(),
        "ende" | "end" | "}" | "einde" | "fin"
    )
}

pub fn parse(
    code: &str,
    language_code: &str,
    platform: &str,
) -> Result<Vec<Vec<BlockSpec>>, String> {
    let catalog = catalog::catalog();
    let language = catalog
        .languages
        .get(language_code)
        .ok_or_else(|| format!("nepo: unknown language '{language_code}'"))?;

    let lines = scan(code);
    let mut index = 0usize;
    let blocks = parse_stack(&lines, &mut index, 0, language, platform)?;

    if let Some(line) = lines.get(index).filter(|line| is_return(&line.text, language)) {
        return Err(misplaced_return(line));
    }
    if index < lines.len() {
        return Err(format!(
            "nepo: line {}: '{}' is indented less than the block it follows.",
            lines[index].number, lines[index].text
        ));
    }

    // Every top-level stack is one script. A Start block always begins a new
    // one; anything before it is a loose stack, which teaching material uses
    // to show a single block on its own.
    let mut scripts: Vec<Vec<BlockSpec>> = Vec::new();
    for block in blocks {
        let alone = |block: &BlockSpec| block.shape == "definition";
        let starts_script = block.shape == "start"
            || alone(&block)
            || scripts.last().is_none_or(|script| script.last().is_some_and(alone));
        if starts_script {
            scripts.push(vec![block]);
        } else {
            scripts.last_mut().expect("script").push(block);
        }
    }

    procedures::connect(&mut scripts)?;
    crate::variables::apply_types(&mut scripts);

    Ok(scripts)
}

fn parse_stack(
    lines: &[Line],
    index: &mut usize,
    indent: usize,
    language: &Language,
    platform: &str,
) -> Result<Vec<BlockSpec>, String> {
    let mut blocks = Vec::new();

    while *index < lines.len() {
        let line = &lines[*index];
        if line.indent < indent {
            break;
        }
        if is_closer(&line.text) {
            *index += 1;
            if line.indent < indent {
                break;
            }
            continue;
        }

        // The result belongs to the function around this stack.
        if is_return(&line.text, language) {
            break;
        }

        *index += 1;
        let Some((mut id, mut bindings)) = match_line(&line.text, language, platform) else {
            let call = match_call(&line.text, 0, procedures::CALL, language, platform)
                .filter(|(_, end)| line.text[*end..].trim().is_empty())
                .ok_or_else(|| unknown_line_error(line, language, platform))?;
            blocks.push(call.0);
            // An indent under it reads as "these follow me", as below.
            if let Some(inner) = indented_after(lines, *index, line.indent) {
                blocks.extend(parse_stack(lines, index, inner, language, platform)?);
            }
            continue;
        };
        if id == procedures::DEFINE {
            blocks.push(parse_definition(lines, index, line.indent, bindings, language, platform)?);
            continue;
        }

        // Anything indented further belongs in this block's mouth.
        let child_indent = indented_after(lines, *index, line.indent);
        let mut mouths = statement_fields_of(&id, language);
        let mut continuation = Vec::new();
        let mut filled = 0usize;

        if let Some(child_indent) = child_indent {
            let mut nested = parse_stack(lines, index, child_indent, language, platform)?;
            match mouths.first() {
                // A block with a mouth swallows what is indented under it —
                // but a mouth with a named connection only accepts the blocks
                // whose notch carries that name. The Start block's `ST` is the
                // one that does: it takes the leading variable declarations
                // and lets the program itself follow below, which is exactly
                // how Open Roberta draws it.
                Some((name, _)) => {
                    if let Some(accepted) = mouth_check(&id, name) {
                        let taken = nested
                            .iter()
                            .position(|block| !connects_as(&block.id, &accepted))
                            .unwrap_or(nested.len());
                        continuation = nested.split_off(taken);
                    }
                    bindings.insert(name.clone(), Binding::Statement(nested));
                    filled = 1;
                }
                // Everything else reads the indent as "these follow me", which
                // is how a bare stack is written in teaching material.
                None => continuation = nested,
            }
        } else if !mouths.is_empty() {
            filled = 1;
        }

        // `sonst wenn` adds a condition and a mouth above the else mouth.
        let arms = if id == "robControls_if" {
            else_if_arms(lines, index, line.indent, language, platform)?
        } else {
            Vec::new()
        };

        // `robControls_if` and `robControls_ifElse` share the same header
        // (`wenn %IF0`). The otherwise optional `sonst` line disambiguates
        // them only after the first mouth has been read. Upgrade the base if
        // block at that point, retaining its already-parsed DO0 body.
        if id == "robControls_if" {
            let if_else_mouths = statement_fields_of("robControls_ifElse", language);
            let has_else = if_else_mouths
                .get(1)
                .and_then(|(_, label)| label.as_deref())
                .and_then(|label| lines.get(*index).map(|next| (label, next)))
                .map(|(label, next)| {
                    next.indent == line.indent && next.text.eq_ignore_ascii_case(label)
                })
                .unwrap_or(false);
            if has_else {
                id = "robControls_ifElse".to_string();
                mouths = if_else_mouths;
            }
        }

        // A second mouth is introduced by its own label, at the header's
        // indent — "sonst" for robControls_ifElse. The keyword is not
        // hard-coded: it is the literal that opens that row in the locale, so
        // a translation gets it for free.
        while filled < mouths.len() {
            let (name, label) = &mouths[filled];
            let Some(label) = label.as_deref() else { break };
            let Some(next) = lines.get(*index) else { break };
            if next.indent != line.indent || !next.text.eq_ignore_ascii_case(label) {
                break;
            }
            *index += 1;
            let body = match indented_after(lines, *index, line.indent) {
                Some(inner) => parse_stack(lines, index, inner, language, platform)?,
                None => Vec::new(),
            };
            bindings.insert(name.clone(), Binding::Statement(body));
            filled += 1;
        }

        let mut block = catalog::build_block(&id, language, &bindings)?;
        // Behind the first condition and its mouth.
        if !arms.is_empty() {
            block.rows.splice(2..2, arms);
        }
        blocks.push(block);
        blocks.extend(continuation);
    }

    Ok(blocks)
}

/// A function: the parameters indented under its name, then the body, and at
/// the end the line with the result, at the indent of the name or the body.
fn parse_definition(
    lines: &[Line],
    index: &mut usize,
    indent: usize,
    mut bindings: HashMap<String, Binding>,
    language: &Language,
    platform: &str,
) -> Result<BlockSpec, String> {
    let mut id = procedures::DEFINE;
    let inner = indented_after(lines, *index, indent);
    if let Some(inner) = inner {
        let mut parameters = Vec::new();
        while let Some(line) = lines.get(*index).filter(|line| line.indent > indent) {
            let pattern = &language.specs[procedures::PARAMETER];
            let Some(found) = match_whole(pattern, &line.text, procedures::PARAMETER, language, platform) else { break };
            parameters.push(catalog::build_block(procedures::PARAMETER, language, &found)?);
            *index += 1;
        }
        bindings.insert("ST".to_string(), Binding::Statement(parameters));
        if lines.get(*index).is_some_and(|line| line.indent > indent) {
            let body = parse_stack(lines, index, inner, language, platform)?;
            bindings.insert("STACK".to_string(), Binding::Statement(body));
        }
    }
    if let Some(line) = lines.get(*index).filter(|line| line.indent >= indent && is_return(&line.text, language)) {
        if line.indent != indent && Some(line.indent) != inner {
            return Err(misplaced_return(line));
        }
        let row = procedures::return_row(language).cloned().unwrap_or_default();
        // The type may be left out; the value tells it.
        let untyped: Vec<Token> = row.iter().filter(|t| !matches!(t, Token::Field(name) if name == "TYPE")).cloned().collect();
        let result = [row, untyped]
            .into_iter()
            .find_map(|row| match_whole(&Pattern { rows: vec![row] }, &line.text, procedures::DEFINE_RETURN, language, platform))
            .ok_or_else(|| unknown_line_error(line, language, platform))?;
        bindings.extend(result);
        id = procedures::DEFINE_RETURN;
        *index += 1;
        if let Some(next) = lines.get(*index).filter(|next| next.indent > indent && !is_closer(&next.text)) {
            return Err(format!("nepo: line {}: nothing can follow the result of a function.", next.number));
        }
    }
    catalog::build_block(id, language, &bindings)
}

/// Does the line hand back the result of a function?
fn is_return(text: &str, language: &Language) -> bool {
    match procedures::return_row(language).and_then(|row| row.first()) {
        Some(Token::Literal(word)) => match_literal(text, 0, word)
            .is_some_and(|end| !text[end..].starts_with(|ch: char| ch.is_alphanumeric() || ch == '_')),
        _ => false,
    }
}

fn misplaced_return(line: &Line) -> String {
    format!(
        "nepo: line {}: '{}' is the last line of a function, at the indent of its name or its body.",
        line.number, line.text
    )
}

/// One pattern against a whole line.
fn match_whole(
    pattern: &Pattern,
    text: &str,
    id: &str,
    language: &Language,
    platform: &str,
) -> Option<HashMap<String, Binding>> {
    READ.with(|read| read.borrow_mut().clear());
    let mut bindings = HashMap::new();
    let end = match_tokens(&parse_tokens(pattern, id), text, 0, id, language, platform, &mut bindings)?;
    text[end..].trim().is_empty().then_some(bindings)
}

/// `name(…)`, the bracket right behind the name. An argument may be left
/// empty, and may name its parameter: `quadrat(seite: 50)`.
fn match_call(
    text: &str,
    pos: usize,
    id: &str,
    language: &Language,
    platform: &str,
) -> Option<(BlockSpec, usize)> {
    if !catalog::supports(id, platform) {
        return None;
    }
    let (Binding::Variable(name), end) = match_variable(text, pos)? else { return None };
    let mut pos = end + text[end..].starts_with('(').then_some(1)?;
    let mut arguments = Vec::new();
    loop {
        pos = skip_space(text, pos);
        if arguments.is_empty() && text[pos..].starts_with(')') {
            break;
        }
        let mut label = None;
        if let Some((Binding::Variable(word), end)) = match_variable(text, pos) {
            let colon = skip_space(text, end);
            if text[colon..].starts_with(':') {
                label = Some(word);
                pos = skip_space(text, colon + 1);
            }
        }
        let mut value = None;
        if text[pos..].starts_with("()") {
            pos += 2;
        } else if let Some((Binding::Value(block), end)) = match_value(text, pos, language, platform, TOP_LEVEL, false) {
            value = Some(block);
            pos = end;
        }
        arguments.push((label, value));
        pos = skip_space(text, pos);
        match text[pos..].chars().next()? {
            ',' | ';' => pos += 1,
            ')' => break,
            _ => return None,
        }
    }
    procedures::call(id, &name, arguments, language).ok().map(|block| (block, pos + 1))
}

/// The rows of every `sonst wenn` that follows an if: a condition and a mouth
/// each, as `domToMutation` of `robControls_if` appends them. Open Roberta
/// words the label as its else label followed by its if label, so a locale
/// needs no entry of its own.
fn else_if_arms(
    lines: &[Line],
    index: &mut usize,
    indent: usize,
    language: &Language,
    platform: &str,
) -> Result<Vec<RowSpec>, String> {
    let mut rows = Vec::new();
    let Some(label) = statement_fields_of("robControls_ifElse", language)
        .get(1)
        .and_then(|(_, label)| label.clone())
    else {
        return Ok(rows);
    };
    while let Some(line) = lines.get(*index).filter(|line| line.indent == indent) {
        let Some(rest) = line
            .text
            .get(..label.len())
            .filter(|start| start.to_lowercase() == label.to_lowercase())
            .map(|_| &line.text[label.len()..])
            .filter(|rest| rest.starts_with(char::is_whitespace))
        else {
            break;
        };
        let Some((id, mut bindings)) = match_line(rest.trim(), language, platform)
            .filter(|(id, _)| id == "robControls_if")
        else {
            break;
        };
        *index += 1;
        if let Some(inner) = indented_after(lines, *index, indent) {
            let body = parse_stack(lines, index, inner, language, platform)?;
            bindings.insert("DO0".to_string(), Binding::Statement(body));
        }
        let mut arm = catalog::build_block(&id, language, &bindings)?.rows;
        if let Some(head) = arm.first_mut() {
            head.fields.retain(|field| !matches!(field, SegmentSpec::Icon { .. }));
            for field in &mut head.fields {
                if let SegmentSpec::Text { value, .. } = field {
                    *value = format!("{label} {value}");
                    break;
                }
            }
        }
        rows.append(&mut arm);
    }
    Ok(rows)
}

/// The connection name a mouth insists on, if it has one.
fn mouth_check(id: &str, field: &str) -> Option<String> {
    catalog::catalog()
        .blocks
        .get(id)?
        .fields
        .get(field)?
        .check
        .first()
        .cloned()
}

/// Does this block's notch carry that name? `setPreviousStatement(true, name)`
/// in Blockly, `connection = "..."` in the catalog.
fn connects_as(id: &str, connection: &str) -> bool {
    catalog::catalog()
        .blocks
        .get(id)
        .and_then(|def| def.connection.as_deref())
        .map(|name| name == connection)
        .unwrap_or(false)
}

fn unknown_line_error(line: &Line, language: &Language, platform: &str) -> String {
    let mut known: Vec<&str> = language
        .specs
        .keys()
        .filter(|id| catalog::supports(id, platform))
        .map(|id| id.as_str())
        .collect();
    known.sort_unstable();
    format!(
        "nepo: line {}: no block on platform '{}' matches '{}'. Known blocks: {}.",
        line.number,
        platform,
        line.text,
        known.join(", ")
    )
}

fn indented_after(lines: &[Line], index: usize, indent: usize) -> Option<usize> {
    lines
        .get(index)
        .filter(|next| next.indent > indent)
        .map(|next| next.indent)
}

/// Every mouth the block has, in reading order, each with the label that opens
/// its row. The label is what a source file writes to start that mouth.
fn statement_fields_of(id: &str, language: &Language) -> Vec<(String, Option<String>)> {
    let Some(def) = catalog::catalog().blocks.get(id) else {
        return Vec::new();
    };
    let Some(pattern) = language.specs.get(id) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for row in &pattern.rows {
        let label = row.iter().find_map(|token| match token {
            Token::Literal(text) => Some(text.clone()),
            _ => None,
        });
        for token in row {
            if let Token::Field(name) = token {
                let is_statement = def
                    .fields
                    .get(name)
                    .map(|field| field.kind == "statement")
                    .unwrap_or(false);
                if is_statement {
                    out.push((name.clone(), label.clone()));
                }
            }
        }
    }
    out
}

/// Tokens a source line is expected to supply: everything except the rows that
/// only exist to label a mouth.
fn parse_tokens<'a>(pattern: &'a Pattern, id: &str) -> Vec<&'a Token> {
    let def = catalog::catalog().blocks.get(id);
    pattern
        .rows
        .iter()
        .filter(|row| {
            !row.iter().any(|token| match token {
                Token::Field(name) => def
                    .and_then(|def| def.fields.get(name))
                    .map(|field| field.kind == "statement")
                    .unwrap_or(false),
                _ => false,
            })
        })
        .flatten()
        .collect()
}

fn candidates<'a>(language: &'a Language, platform: &str) -> Vec<(&'a str, &'a Pattern, bool)> {
    let mut out: Vec<(&str, &Pattern, bool)> = Vec::new();
    for (id, pattern) in &language.specs {
        if catalog::supports(id, platform) && !procedures::has_own_syntax(id) {
            out.push((id.as_str(), pattern, true));
        }
    }
    for (id, pattern) in &language.aliases {
        if catalog::supports(id, platform) {
            out.push((id.as_str(), pattern, false));
        }
    }
    out
}

/// How much a matching pattern is preferred, most significant first.
///
/// Everything here is a tie-break, and every one of them has to be decided:
/// the candidates are iterated out of a hash map, so a rule left to chance
/// would make the same document render differently from run to run.
type Rank<'a> = (
    // A bare variable getter is a catch-all for any identifier. Every
    // concrete Blockly block wins against it, so `wahr`, `Herz` and aliases
    // such as `Programmstart` keep their own meaning. The setter is one too:
    // "set channel to 3" is the radio block, not a variable named `channel`
    // (which can still be written "write channel 3").
    bool,
    // Open Roberta's own wording beats an alias.
    bool,
    // The pattern that explains more of the line.
    usize,
    // The simpler block: `wenn` on its own is `robControls_if`, and becomes
    // `robControls_ifElse` only when a `sonst` line turns up. Both patterns
    // match the header, so without this the else-mouth would appear at
    // random.
    std::cmp::Reverse<usize>,
    // Nothing is left to hash order.
    std::cmp::Reverse<&'a str>,
);

/// Match a whole line. Ties are broken towards the canonical wording.
fn match_line(
    text: &str,
    language: &Language,
    platform: &str,
) -> Option<(String, HashMap<String, Binding>)> {
    // The addresses belong to this line; the next one may reuse them.
    READ.with(|read| read.borrow_mut().clear());
    let mut best: Option<(Rank, String, HashMap<String, Binding>)> = None;

    for (id, pattern, canonical) in candidates(language, platform) {
        let tokens = parse_tokens(pattern, id);
        let mut bindings = HashMap::new();
        if let Some(consumed) =
            match_tokens(&tokens, text, 0, id, language, platform, &mut bindings)
        {
            if text[consumed..].trim().is_empty() {
                let rank: Rank<'_> = (
                    !matches!(id, "variables_get" | "variables_set"),
                    canonical,
                    tokens.len(),
                    std::cmp::Reverse(pattern.rows.len()),
                    std::cmp::Reverse(id),
                );
                if best.as_ref().map(|(best, _, _)| rank > *best).unwrap_or(true) {
                    best = Some((rank, id.to_string(), bindings));
                }
            }
        }
    }

    best.map(|(_, id, bindings)| (id, bindings))
}

fn skip_space(text: &str, mut pos: usize) -> usize {
    while let Some(ch) = text[pos..].chars().next() {
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

fn match_tokens(
    tokens: &[&Token],
    text: &str,
    start: usize,
    id: &str,
    language: &Language,
    platform: &str,
    bindings: &mut HashMap<String, Binding>,
) -> Option<usize> {
    let def = catalog::catalog().blocks.get(id)?;
    let mut pos = start;

    for token in tokens {
        pos = skip_space(text, pos);
        match token {
            Token::Literal(literal) => {
                pos = match_literal(text, pos, literal)?;
            }
            Token::Field(name) => {
                let field = def.fields.get(name)?;
                // A spacer is pure layout: Open Roberta paints it, nobody
                // types it.
                if matches!(field.kind.as_str(), "spacer" | "icon") {
                    continue;
                }
                // "()" is a socket left empty on purpose, where a gap in the
                // words would not tell which one is meant.
                if matches!(field.kind.as_str(), "value" | "inline_value") && text[pos..].starts_with("()") {
                    pos += 2;
                    continue;
                }
                let matched = match field.kind.as_str() {
                    "dropdown" | "mode" | "image" => match_dropdown(text, pos, id, name, language),
                    "variable" | "variable_name" => match_variable(text, pos),
                    "config_port" => match_config_port(text, pos),
                    "label" => match_dropdown(text, pos, id, name, language),
                    "text" => match_text(text, pos),
                    "number" => match_number(text, pos),
                    "colour" => match_colour(text, pos),
                    "matrix" => match_matrix(text, pos),
                    "value" | "inline_value" => {
                        let image = field.check_from.is_some() || field.check.iter().any(|check| check == "Image");
                        match_value(text, pos, language, platform, inline_budget(id, language), image)
                    }
                    _ => return None,
                };
                match matched {
                    Some((binding, consumed)) => {
                        bindings.insert(name.clone(), binding);
                        pos = consumed;
                    }
                    // An empty socket is a legitimate thing to write: it is how
                    // a worksheet shows which type belongs in a hole. Every
                    // other field kind has to match.
                    None if matches!(field.kind.as_str(), "value" | "inline_value") => {}
                    // A unit is Open Roberta's to paint, and a port the
                    // configuration names; either may be left out, and the
                    // block shows what the lab would.
                    None if matches!(field.kind.as_str(), "label" | "config_port") => {}
                    None => return None,
                }
            }
        }
    }

    Some(pos)
}

/// The expression-precedence ladder.
///
/// A block whose pattern *starts* with an inline socket is left-recursive: on
/// its own it would happily parse itself as its own first operand, forever.
/// Blockly never has this problem, because there the nesting is done by hand
/// with the mouse. A text syntax has to say what binds tighter than what, and
/// the levels below are the usual answer:
///
///   0  plain values — a number, a sensor, a variable
///   1  arithmetic:  `Punkte + 5`
///   2  comparison:  `Punkte + 5 > 10`
///   3  logic:       `Punkte > 10 und Taste A gedrückt?`
///
/// A block of level *n* may appear where the budget is at least *n*, and its
/// own operands are parsed with a budget of *n - 1*. Brackets reset the
/// budget to the top, so anything can be written in any position.
const TOP_LEVEL: u8 = 3;

fn precedence_level(id: &str) -> u8 {
    match id {
        "math_arithmetic" => 1,
        "logic_compare" => 2,
        "logic_operation" => 3,
        // Everything else that leads with a socket — "%VALUE ist leer?" —
        // binds as tightly as arithmetic and takes plain values.
        _ => 1,
    }
}

fn inline_budget(id: &str, language: &Language) -> u8 {
    if leads_with_inline(id, language) {
        precedence_level(id).saturating_sub(1)
    } else if matches!(id, "math_modulo" | "math_single" | "math_trig" | "math_round") {
        // "Rest von 10 ÷ 3" holds the division sign itself, and a function
        // binds tighter than the calculation around it.
        0
    } else if id == "logic_negate" {
        // A prefix operator, and one that binds tighter than `und`: "nicht
        // a und b" is "(nicht a) und b", as everywhere else. A comparison may
        // still follow it unbracketed — "nicht Punkte > 3".
        precedence_level("logic_operation") - 1
    } else {
        TOP_LEVEL
    }
}

fn leads_with_inline(id: &str, language: &Language) -> bool {
    let Some(def) = catalog::catalog().blocks.get(id) else {
        return false;
    };
    let Some(pattern) = language.specs.get(id) else {
        return false;
    };
    matches!(
        pattern.rows.first().and_then(|row| row.first()),
        Some(Token::Field(name))
            if def
                .fields
                .get(name)
                .map(|field| field.kind == "inline_value")
                .unwrap_or(false)
    )
}

/// Case-insensitive literal match that is safe on multi-byte characters and
/// forgiving about how much whitespace the author typed.
///
/// Comparing `text[pos..literal.len()]` would be neither: it panics in the
/// middle of a "ü", and it insists on exactly one space where the pattern has
/// one.
fn match_literal(text: &str, pos: usize, literal: &str) -> Option<usize> {
    let mut cursor = pos;
    let mut expected = literal.chars().peekable();

    while let Some(want) = expected.next() {
        if want.is_whitespace() {
            let skipped = skip_space(text, cursor);
            if skipped == cursor {
                return None;
            }
            cursor = skipped;
            while expected
                .peek()
                .map(|ch| ch.is_whitespace())
                .unwrap_or(false)
            {
                expected.next();
            }
            continue;
        }
        let got = text[cursor..].chars().next()?;
        if !got.eq_ignore_ascii_case(&want) && got.to_lowercase().ne(want.to_lowercase()) {
            return None;
        }
        cursor += got.len_utf8();
    }

    Some(cursor)
}

fn match_dropdown(
    text: &str,
    pos: usize,
    id: &str,
    field: &str,
    language: &Language,
) -> Option<(Binding, usize)> {
    let mut options: Vec<&String> = language.dropdown_options(id, field).iter().collect();
    // Longest first, so "A+B" wins over "A".
    options.sort_by_key(|option| std::cmp::Reverse(option.chars().count()));
    for option in options {
        // "sin" is not the beginning of a variable called `single`.
        let whole = |end: &usize| {
            !(option.ends_with(char::is_alphanumeric) && text[*end..].starts_with(char::is_alphanumeric))
        };
        if let Some(end) = match_literal(text, pos, option).filter(whole) {
            return Some((Binding::Dropdown((*option).clone()), end));
        }
    }
    None
}

/// Blockly's FieldVariable is a dropdown whose entries are made by the user,
/// not a fixed toolbox list. In source, a variable is an identifier such as
/// `Punkte` or `zaehler_1`. Restricting this to identifiers keeps a variable
/// distinct from the quoted text reporter in an otherwise ambiguous socket.
fn match_variable(text: &str, pos: usize) -> Option<(Binding, usize)> {
    let rest = &text[pos..];
    let mut end = 0usize;
    for (offset, ch) in rest.char_indices() {
        if ch.is_alphanumeric() || ch == '_' {
            end = offset + ch.len_utf8();
        } else {
            break;
        }
    }
    let name = &rest[..end];
    let valid_start = name
        .chars()
        .next()
        .map(|ch| ch.is_alphabetic() || ch == '_')
        .unwrap_or(false);
    valid_start.then_some((Binding::Variable(name.to_string()), pos + end))
}

/// A port name from the robot configuration: `U`, `L`, `F2`, `_A`.
///
/// The lab names a new sensor after the capital initial of its title, and
/// an inbuilt one after `_` and that initial. Insisting on that first
/// character is what keeps a port apart from the words around it — without
/// it, "… Feuchtigkeitsensor und wahr" would read `und` as the port.
fn match_config_port(text: &str, pos: usize) -> Option<(Binding, usize)> {
    let first = text[pos..].chars().next()?;
    if !(first.is_uppercase() || first == '_') {
        return None;
    }
    match_variable(text, pos)
}

/// A quoted or bracketed literal: `"Hallo"`, `'Hallo'` or `[Hallo]`.
fn match_text(text: &str, pos: usize) -> Option<(Binding, usize)> {
    let rest = &text[pos..];
    let (open, close) = match rest.chars().next()? {
        '"' => ('"', '"'),
        '\'' => ('\'', '\''),
        '[' => ('[', ']'),
        _ => return None,
    };
    let inner_start = pos + open.len_utf8();
    let end = text[inner_start..].find(close)? + inner_start;
    Some((
        Binding::Text(text[inner_start..end].to_string()),
        end + close.len_utf8(),
    ))
}

/// A bare numeric literal, as `math_number` is written: `500`, `-3`, `0.5`.
fn match_number(text: &str, pos: usize) -> Option<(Binding, usize)> {
    let rest = &text[pos..];
    let mut end = 0;
    let mut seen_digit = false;
    let mut seen_dot = false;

    for (offset, ch) in rest.char_indices() {
        match ch {
            '-' | '+' if offset == 0 => {}
            '.' if !seen_dot && seen_digit => seen_dot = true,
            c if c.is_ascii_digit() => seen_digit = true,
            _ => break,
        }
        end = offset + ch.len_utf8();
    }

    if !seen_digit {
        return None;
    }
    Some((Binding::Number(rest[..end].to_string()), pos + end))
}

fn match_colour(text: &str, pos: usize) -> Option<(Binding, usize)> {
    let rest = &text[pos..];
    if !rest.starts_with('#') {
        return None;
    }
    let digits: String = rest[1..].chars().take(6).collect();
    if digits.len() != 6 || !digits.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    Some((Binding::Colour(format!("#{digits}")), pos + 7))
}

/// `.#.#.|.#.#.|.....|#...#|.###.` — one string per LED row.
fn match_matrix(text: &str, pos: usize) -> Option<(Binding, usize)> {
    let rest = &text[pos..];
    let end = rest
        .find(|ch: char| !matches!(ch, '.' | '#' | '|' | '/' | ' ') && !ch.is_ascii_digit())
        .unwrap_or(rest.len());
    let body = &rest[..end];
    let rows: Vec<String> = body
        .split(['|', '/'])
        .map(|row| row.trim().to_string())
        .collect();
    if rows.len() != crate::matrix::SIZE {
        return None;
    }
    if rows
        .iter()
        .any(|row| row.chars().count() != crate::matrix::SIZE)
    {
        return None;
    }
    Some((Binding::Matrix(rows), pos + end))
}

/// Parse a reporting block at this position, optionally in parentheses.
fn match_value(
    text: &str,
    pos: usize,
    language: &Language,
    platform: &str,
    inline_budget: u8,
    // The socket takes an image, so "ja" is the picture and not a variable.
    image: bool,
) -> Option<(Binding, usize)> {
    let rest = &text[pos..];

    let mut best: Option<(BlockSpec, usize)> = None;

    // Brackets say where an expression ends, so the ladder has nothing left
    // to disambiguate inside them: anything may be written there.
    if rest.starts_with('(') {
        if let Some(close) = find_closing(rest) {
            let inner = &rest[1..close];
            if let Some((block, consumed)) =
                match_value_body(inner, 0, language, platform, TOP_LEVEL, image)
            {
                if inner[consumed..].trim().is_empty() {
                    best = Some((block, pos + close + 1));
                }
            }
        }
    }

    // The bracketed group may only have been the first operand — as in
    // "(a oder b) und c" — so the unbracketed reading is tried as well and
    // the longer of the two wins. It terminates because every step down the
    // ladder lowers the budget.
    if let Some((block, consumed)) = match_value_body(text, pos, language, platform, inline_budget, image)
    {
        if best
            .as_ref()
            .map(|(_, best_consumed)| consumed > *best_consumed)
            .unwrap_or(true)
        {
            best = Some((block, consumed));
        }
    }

    best.map(|(block, consumed)| (Binding::Value(block), consumed))
}

fn find_closing(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(offset);
                }
            }
            _ => {}
        }
    }
    None
}

/// The part of a line a value was read from, by address, with the budget and
/// whether an image is wanted.
type Spot = (usize, usize, u8, bool);

thread_local! {
    /// What was read where in the current line. Every block that begins with a
    /// socket reads its first operand anew; without this the work multiplies
    /// with each bracket, and a formula six deep takes minutes.
    static READ: RefCell<HashMap<Spot, Option<(BlockSpec, usize)>>> = RefCell::new(HashMap::new());
}

fn match_value_body(
    text: &str,
    pos: usize,
    language: &Language,
    platform: &str,
    inline_budget: u8,
    image: bool,
) -> Option<(BlockSpec, usize)> {
    let start = text.as_ptr() as usize + pos;
    let spot = (start, text.as_ptr() as usize + text.len(), inline_budget, image);
    if let Some(known) = READ.with(|read| read.borrow().get(&spot).cloned()) {
        return known.map(|(block, length)| (block, pos + length));
    }
    let found = read_value_body(text, pos, language, platform, inline_budget, image);
    READ.with(|read| read.borrow_mut().insert(spot, found.clone().map(|(block, end)| (block, end - pos))));
    found
}

fn read_value_body(
    text: &str,
    pos: usize,
    language: &Language,
    platform: &str,
    inline_budget: u8,
    // The socket takes an image, so "ja" is the picture and not a variable.
    image: bool,
) -> Option<(BlockSpec, usize)> {
    let mut best: Option<((usize, bool, std::cmp::Reverse<&str>), BlockSpec)> = None;

    for (id, pattern, _) in candidates(language, platform) {
        let def = catalog::catalog().blocks.get(id)?;
        if def.shape != "value" {
            continue;
        }
        let tokens = parse_tokens(pattern, id);
        // Inline reporter patterns cannot recurse into themselves as their
        // first operand. The budget encodes raw values -> comparisons ->
        // logical operations and removes the ambiguity without flat greed.
        let leading_inline = matches!(tokens.first(), Some(Token::Field(name)) if def.fields.get(name).map(|field| field.kind == "inline_value").unwrap_or(false));
        if leading_inline && precedence_level(id) > inline_budget {
            continue;
        }
        let mut bindings = HashMap::new();
        if let Some(consumed) =
            match_tokens(&tokens, text, pos, id, language, platform, &mut bindings)
        {
            // A word that could as well name a variable is one, unless what it
            // needs to be something else is there.
            let bare = match id {
                "math_single" | "math_trig" | "math_round" => !bindings.contains_key("NUM"),
                "mbedImage_get_image" => {
                    !image
                        && matches!(bindings.get("IMAGE"), Some(Binding::Dropdown(name))
                            if !language.dropdown_options(id, "IMAGE").iter().take(5).any(|known| known == name))
                }
                _ => false,
            };
            if bare {
                continue;
            }
            // Longest match first, then the same tie-breaks as a whole line.
            let rank = (consumed, id != "variables_get", std::cmp::Reverse(id));
            if best
                .as_ref()
                .map(|(best, _)| rank > *best)
                .unwrap_or(true)
            {
                if let Ok(block) = catalog::build_block(id, language, &bindings) {
                    best = Some((rank, block));
                }
            }
        }
    }

    let best = best.map(|((consumed, _, _), block)| (block, consumed));
    match match_call(text, pos, procedures::CALL_VALUE, language, platform) {
        Some(call) if best.as_ref().is_none_or(|(_, consumed)| call.1 > *consumed) => Some(call),
        _ => best,
    }
}

pub fn render_request(input: &str) -> Result<String, String> {
    let request: Request = serde_json::from_str(input)
        .map_err(|err| format!("nepo: invalid render request: {err}"))?;
    let scripts = parse(&request.code, &request.language, &request.platform)?;

    let document = DocumentSpec {
        dialect: crate::model::Dialect::Nepo,
        scale: request.scale,
        theme: request.theme,
        font: if request.font.is_empty() {
            "Helvetica Neue, Helvetica, Arial, sans-serif".to_string()
        } else {
            request.font
        },
        scripts: scripts
            .into_iter()
            .map(|blocks| ScriptSpec { blocks })
            .collect(),
    };

    if let Some(widths) = request.widths {
        if !widths.is_empty() {
            crate::measure::set_widths(widths);
            let svg = render_document(&document);
            crate::measure::clear_widths();
            return Ok(svg);
        }
    }
    Ok(render_document(&document))
}

/// Every string the renderer will paint, so the host can measure them first.
pub fn extract_texts(input: &str) -> Result<String, String> {
    let request: Request = serde_json::from_str(input)
        .map_err(|err| format!("nepo: invalid extract request: {err}"))?;
    let scripts = parse(&request.code, &request.language, &request.platform)?;
    let mut texts = std::collections::BTreeSet::new();
    for blocks in &scripts {
        let mut expanded = blocks.clone();
        for block in expanded.iter_mut() {
            crate::matrix::expand(block);
        }
        crate::measure::collect_texts(&expanded, &mut texts);
    }
    let list: Vec<String> = texts.into_iter().collect();
    serde_json::to_string(&list).map_err(|err| format!("nepo: failed to encode texts: {err}"))
}

/// The parsed structure, for tests and for callers that want the AST.
pub fn parse_request(input: &str) -> Result<String, String> {
    let request: Request =
        serde_json::from_str(input).map_err(|err| format!("nepo: invalid parse request: {err}"))?;
    let scripts = parse(&request.code, &request.language, &request.platform)?;
    serde_json::to_string(&crate::debug::describe(&scripts))
        .map_err(|err| format!("nepo: failed to encode parse result: {err}"))
}
