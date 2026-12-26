//! Functions: the definition, its parameters, the calls and the early return.
//!
//! In the lab a definition carries no word that says what it is, only its
//! colour, and a call is a block with the bare name of the function. A line of
//! source needs more than that, so the notation has a word in front of the
//! definition and brackets behind a call:
//!
//! ```text
//! Funktion verdoppeln
//!   Variable x : Zahl
//!   Zeige Text "…"
//! gib zurück x * 2
//!
//! Start
//!   Zeige Text verdoppeln(21)
//! ```
//!
//! What a call shows beside its sockets, and what it reports, is written in
//! the definition; `connect` carries it over once the document is read.

use crate::catalog::{self, Binding, Language, Token};
use crate::model::{BlockSpec, RowSpec, SegmentSpec};
use std::collections::HashMap;

/// A definition; with a `RETURN` row it becomes `DEFINE_RETURN`.
pub const DEFINE: &str = "robProcedures_defnoreturn";
pub const DEFINE_RETURN: &str = "robProcedures_defreturn";
pub const PARAMETER: &str = "robLocalVariables_declare";
pub const CALL: &str = "robProcedures_callnoreturn";
pub const CALL_VALUE: &str = "robProcedures_callreturn";
pub const LEAVE: &str = "robProcedures_ifreturn";

/// The wording these have on the block is not enough to tell them from other
/// lines, so the parser reads them by itself.
pub fn has_own_syntax(id: &str) -> bool {
    matches!(id, DEFINE | DEFINE_RETURN | PARAMETER | CALL | CALL_VALUE)
}

/// The word that opens a definition: "Funktion".
pub fn keyword(language: &Language) -> &str {
    language
        .aliases
        .iter()
        .filter(|(id, _)| id == DEFINE)
        .find_map(|(_, pattern)| match pattern.rows.first()?.first()? {
            Token::Literal(text) => Some(text.as_str()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The row of a definition that hands back the result.
pub fn return_row(language: &Language) -> Option<&Vec<Token>> {
    let is_return = |token: &Token| matches!(token, Token::Field(name) if name == "RETURN");
    language.specs.get(DEFINE_RETURN)?.rows.iter().find(|row| row.iter().any(is_return))
}

/// A call as the source has it. An argument may name its parameter.
pub fn call(
    id: &str,
    name: &str,
    arguments: Vec<(Option<String>, Option<BlockSpec>)>,
    language: &Language,
) -> Result<BlockSpec, String> {
    let bindings = HashMap::from([("NAME".to_string(), Binding::Variable(name.to_string()))]);
    let mut block = catalog::build_block(id, language, &bindings)?;
    block.rows.extend(arguments.into_iter().map(|(name, value)| argument(name, None, value)));
    Ok(block)
}

/// `appendValueInput('ARG' + x).setAlign(ALIGN_RIGHT).appendField(name)`.
fn argument(name: Option<String>, kind: Option<String>, value: Option<BlockSpec>) -> RowSpec {
    let check = match (kind, &value) {
        (Some(kind), _) => vec![kind],
        (None, Some(value)) => value.check.clone(),
        (None, None) => Vec::new(),
    };
    RowSpec {
        kind: "value".to_string(),
        align: "right".to_string(),
        fields: name.map(|value| SegmentSpec::Text { value, monospace: false }).into_iter().collect(),
        check,
        value: value.map(Box::new),
        body: Vec::new(),
    }
}

struct Signature {
    parameters: Vec<(String, Option<String>)>,
    result: Option<String>,
}

/// The first text or input of a block: the name of a function or parameter.
pub fn name_of(block: &BlockSpec) -> Option<&str> {
    block.rows.first()?.fields.iter().find_map(|field| match field {
        SegmentSpec::Text { value, .. } | SegmentSpec::Input { value } => Some(value.as_str()),
        _ => None,
    })
}

fn parameter(block: &BlockSpec) -> (String, Option<String>) {
    let name = block.rows.iter().flat_map(|row| &row.fields).find_map(|field| match field {
        SegmentSpec::Input { value } => Some(value.clone()),
        _ => None,
    });
    (name.unwrap_or_default(), block.check.first().cloned())
}

/// Give every call the names and types its definition declares.
pub fn connect(scripts: &mut [Vec<BlockSpec>]) -> Result<(), String> {
    let mut known = HashMap::new();
    for block in scripts.iter().flatten() {
        if !matches!(block.id.as_str(), DEFINE | DEFINE_RETURN) {
            continue;
        }
        let Some(name) = name_of(block) else { continue };
        let parameters = block.rows.iter().flat_map(|row| &row.body).filter(|b| b.id == PARAMETER).map(parameter).collect();
        let result = block.rows.iter().find(|row| row.is_value()).and_then(|row| row.check.first().cloned());
        if known.insert(name.to_string(), Signature { parameters, result }).is_some() {
            return Err(format!("nepo: the function '{name}' is defined twice."));
        }
    }
    for block in scripts.iter_mut().flatten() {
        let inside = match block.id.as_str() {
            DEFINE => Some(None),
            DEFINE_RETURN => Some(name_of(block).and_then(|name| known.get(name)).and_then(|s| s.result.clone())),
            _ => None,
        };
        walk(block, &known, &inside)?;
    }
    Ok(())
}

/// `inside`: the function around the block, and what it hands back.
fn walk(block: &mut BlockSpec, known: &HashMap<String, Signature>, inside: &Option<Option<String>>) -> Result<(), String> {
    match block.id.as_str() {
        CALL | CALL_VALUE => {
            let name = name_of(block).unwrap_or_default().to_string();
            if let Some(signature) = known.get(&name) {
                if let Some(kind) = &signature.result {
                    if block.id == CALL_VALUE {
                        block.check = vec![kind.clone()];
                    }
                }
                fit(block, &name, &signature.parameters)?;
            }
        }
        // `onchange` of the block: in a function without a result the socket
        // goes, in one with a result it takes the type of that.
        LEAVE => {
            if let (Some(result), Some(row)) = (inside, block.rows.first_mut()) {
                match (result, row.fields.last_mut()) {
                    (None, Some(SegmentSpec::InlineValue { value: None, .. })) => {
                        row.fields.pop();
                    }
                    (Some(kind), Some(SegmentSpec::InlineValue { check, .. })) => *check = vec![kind.clone()],
                    _ => {}
                }
            }
        }
        _ => {}
    }
    for row in &mut block.rows {
        for field in &mut row.fields {
            if let SegmentSpec::InlineValue { value: Some(inner), .. } | SegmentSpec::Block { block: inner } = field {
                walk(inner, known, inside)?;
            }
        }
        if let Some(value) = row.value.as_deref_mut() {
            walk(value, known, inside)?;
        }
        for inner in &mut row.body {
            walk(inner, known, inside)?;
        }
    }
    Ok(())
}

/// One socket for every parameter, in the order of the definition.
fn fit(block: &mut BlockSpec, name: &str, parameters: &[(String, Option<String>)]) -> Result<(), String> {
    let mut given: Vec<RowSpec> = block.rows.split_off(1);
    if given.len() > parameters.len() {
        return Err(format!(
            "nepo: the function '{name}' takes {} value(s), but a call gives it {}.",
            parameters.len(),
            given.len()
        ));
    }
    let label = |row: &RowSpec| match row.fields.first() {
        Some(SegmentSpec::Text { value, .. }) => Some(value.clone()),
        _ => None,
    };
    if let Some(wrong) = given.iter().filter_map(label).find(|l| !parameters.iter().any(|(p, _)| p == l)) {
        return Err(format!("nepo: the function '{name}' has no parameter '{wrong}'."));
    }
    for (parameter, kind) in parameters {
        let at = given.iter().position(|row| label(row).as_ref() == Some(parameter));
        let at = at.or_else(|| given.iter().position(|row| label(row).is_none()));
        let value = at.map(|at| given.remove(at)).and_then(|row| row.value).map(|value| *value);
        block.rows.push(argument(Some(parameter.clone()), kind.clone(), value));
    }
    Ok(())
}
