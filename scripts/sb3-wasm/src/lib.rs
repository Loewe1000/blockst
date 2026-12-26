use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::cell::RefCell;

use serde::Serialize;
use serde_json::{Map, Value};
use zip::ZipArchive;

#[cfg(target_arch = "wasm32")]
use wasm_minimal_protocol::wasm_func;

thread_local! {
  static CURRENT_LANG: RefCell<String> = const { RefCell::new(String::new()) };
}

fn current_lang() -> String {
  CURRENT_LANG.with(|lang| lang.borrow().clone())
}

#[cfg(target_arch = "wasm32")]
wasm_minimal_protocol::initiate_protocol!();

mod generated;
mod locales;

#[derive(Debug, Serialize)]
struct ScriptsDump {
  targets: Vec<ScriptsTarget>,
}

#[derive(Debug, Serialize)]
struct ScriptsTarget {
  name: String,
  is_stage: bool,
  scripts: Vec<String>,
}

#[derive(Debug, Serialize, Clone)]
struct ScriptCatalogItem {
  number: usize,
  local_number: usize,
  target_name: String,
  target_kind: String,
  is_stage: bool,
}

#[derive(Debug)]
struct NumberedScript {
  meta: ScriptCatalogItem,
  lines: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ScriptsCatalog {
  scripts: Vec<ScriptCatalogItem>,
}

#[derive(Debug, Serialize, Clone)]
struct ImageAssetCatalogItem {
  number: usize,
  local_number: usize,
  target_name: String,
  target_kind: String,
  is_stage: bool,
  asset_kind: String,
  asset_name: String,
  asset_id: String,
  md5ext: String,
  data_format: String,
}

#[derive(Debug, Serialize)]
struct ImageAssetsCatalog {
  images: Vec<ImageAssetCatalogItem>,
}

fn err_bytes(message: impl AsRef<str>) -> Vec<u8> {
  format!("ERROR: {}", message.as_ref()).into_bytes()
}

fn value_to_text(value: &Value) -> String {
  match value {
    Value::String(s) => s.clone(),
    Value::Number(n) => n.to_string(),
    Value::Bool(b) => {
      if *b {
        "true".to_string()
      } else {
        "false".to_string()
      }
    }
    Value::Null => "".to_string(),
    _ => value.to_string(),
  }
}

fn decode_literal_value(value: &Value) -> String {
  if let Some(arr) = value.as_array() {
    if arr.len() >= 2 {
      return value_to_text(&arr[1]);
    }
    if let Some(first) = arr.first() {
      return value_to_text(first);
    }
    return "".to_string();
  }

  value_to_text(value)
}

fn sanitize_square_brackets(value: &str) -> String {
  value.replace('[', "(").replace(']', ")")
}

/// Whether one pair of brackets holds the whole value: true for `<a = b>`, false
/// for `<a> and <b>`, although both start and end with a bracket. Comparison
/// signs stand between spaces and do not count.
fn is_wrapped(value: &str, open: char, close: char) -> bool {
  let mut chars = value.chars().peekable();
  let mut stack: Vec<char> = Vec::new();
  let mut before = ' ';
  if chars.peek() != Some(&open) { return false; }
  while let Some(c) = chars.next() {
    let sign = matches!(c, '<' | '>') && before == ' ' && chars.peek() == Some(&' ');
    match c {
      _ if stack.last() == Some(&'[') && c != ']' => {}
      '(' | '[' => stack.push(c),
      '<' if !sign => stack.push(c),
      ')' | ']' => { stack.pop(); }
      '>' if !sign => { stack.pop(); }
      _ => {}
    }
    if stack.is_empty() { return c == close && chars.peek().is_none(); }
    before = c;
  }
  false
}

/// A block in a slot, in the brackets of its shape.
fn as_expression_token(value: &str, boolean: bool) -> String {
  let value = value.trim();
  if is_wrapped(value, '(', ')') || is_wrapped(value, '<', '>') {
    value.to_string()
  } else if boolean {
    format!("<{value}>")
  } else {
    format!("({value})")
  }
}

/// The opcodes with pointed ends.
fn is_boolean_opcode(opcode: &str) -> bool {
  matches!(opcode, "operator_gt" | "operator_lt" | "operator_equals" | "operator_and" | "operator_or" | "operator_not"
    | "operator_contains" | "sensing_touchingobject" | "sensing_touchingcolor" | "sensing_coloristouchingcolor"
    | "sensing_keypressed" | "sensing_mousedown" | "sensing_loud" | "sensing_online" | "data_listcontainsitem"
    | "argument_reporter_boolean")
}

fn as_number_token(value: &str) -> String {
  let normalized = value.trim();
  if is_wrapped(normalized, '(', ')') || is_wrapped(normalized, '<', '>') {
    normalized.to_string()
  } else if normalized.is_empty() {
    "(0)".to_string()
  } else {
    format!("({normalized})")
  }
}

/// Typed text, to the letter: "Points: " keeps the space at its end.
fn as_text_token(value: &str) -> String {
  format!("[{}]", sanitize_square_brackets(value))
}

/// A menu that may hold a round block instead of a choice.
fn as_choice_token(value: &str) -> String {
  if is_wrapped(value.trim(), '(', ')') { value.trim().to_string() } else { as_dropdown_token(value) }
}

fn as_dropdown_token(value: &str) -> String {
  let normalized = sanitize_square_brackets(value).trim().to_string();
  if normalized.starts_with('[') && normalized.ends_with(']') && normalized.len() >= 2 {
    let inner = &normalized[1..normalized.len() - 1];
    if inner.ends_with(" v") {
      normalized
    } else {
      format!("[{} v]", inner)
    }
  } else {
    format!("[{} v]", normalized)
  }
}

fn as_variable_token(value: &str) -> String {
  as_dropdown_token(value)
}

fn as_list_token(value: &str) -> String {
  as_dropdown_token(value)
}

fn as_color_arg(value: &str) -> String {
  let normalized = value.trim();
  if normalized.starts_with('[') && normalized.ends_with(']') {
    normalized.to_string()
  } else if normalized.is_empty() {
    "[#000000]".to_string()
  } else {
    format!("[{normalized}]")
  }
}

fn normalize_clone_target(value: &str) -> String {
  let normalized = value.trim();
  let unwrapped = if normalized.starts_with('[') && normalized.ends_with(']') && normalized.len() >= 2 {
    normalized[1..normalized.len() - 1].trim()
  } else {
    normalized
  };

  if unwrapped == "_myself_" {
    "myself".to_string()
  } else {
    unwrapped.to_string()
  }
}

/// A choice of Scratch's own menus (not a name the project gave) as a dropdown
/// in the language of the import.
fn as_menu_token(value: &str) -> String {
  let lang = current_lang();
  let value = normalize_menu_value(value);
  if value.trim().starts_with('(') || value.trim().starts_with('[') {
    return as_choice_token(&value);
  }
  as_dropdown_token(&crate::locales::menu_word(&lang, &value))
}

fn normalize_menu_value(value: &str) -> String {
  match value.trim() {
    "_random_" => "random position".to_string(),
    "_mouse_" => "mouse-pointer".to_string(),
    "_stage_" => "Stage".to_string(),
    "_myself_" => "myself".to_string(),
    other => other.to_string(),
  }
}

fn as_condition_token(value: &str) -> String {
  let normalized = value.trim();
  if normalized.is_empty() {
    "< >".to_string()
  } else if is_wrapped(normalized, '<', '>') {
    normalized.to_string()
  } else {
    format!("<{}>", normalized)
  }
}

fn decode_expression_literal(value: &Value) -> Option<String> {
  let arr = value.as_array()?;
  let kind = arr.first().and_then(Value::as_i64)?;

  match kind {
    // Scratch variable literal: [12, "VariableName", "variableId"], and 13 for a list
    12 | 13 => {
      let name = arr
        .get(1)
        .map(value_to_text)
        .unwrap_or_else(|| "variable".to_string());
      Some(format!("({})", name))
    }
    _ => None,
  }
}

fn get_field_value(block: &Map<String, Value>, key: &str, fallback: &str) -> String {
  let Some(fields) = block.get("fields").and_then(Value::as_object) else {
    return fallback.to_string();
  };

  let Some(raw) = fields.get(key) else {
    return fallback.to_string();
  };

  if let Some(arr) = raw.as_array() {
    if let Some(first) = arr.first() {
      return value_to_text(first);
    }
    return fallback.to_string();
  }

  value_to_text(raw)
}

fn get_input_entry<'a>(block: &'a Map<String, Value>, key: &str) -> Option<&'a Vec<Value>> {
  block
    .get("inputs")
    .and_then(Value::as_object)
    .and_then(|inputs| inputs.get(key))
    .and_then(Value::as_array)
}

fn get_substack_start(blocks: &Map<String, Value>, block: &Map<String, Value>, key: &str) -> Option<String> {
  let entry = get_input_entry(block, key)?;
  let block_id = entry.get(1)?.as_str()?.to_string();

  if blocks.contains_key(&block_id) {
    Some(block_id)
  } else {
    None
  }
}

fn get_mutation_value(block: &Map<String, Value>, key: &str) -> Option<String> {
  block
    .get("mutation")
    .and_then(Value::as_object)
    .and_then(|mutation| mutation.get(key))
    .and_then(Value::as_str)
    .map(|value| value.to_string())
}

fn parse_string_array(raw: Option<String>) -> Vec<String> {
  let Some(raw) = raw else {
    return Vec::new();
  };

  serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default()
}

fn procedure_slot_token(value: &str) -> String {
  let trimmed = value.trim();
  if trimmed.is_empty() {
    return "[]".to_string();
  }

  if trimmed.starts_with('[') && trimmed.ends_with(']') {
    trimmed.to_string()
  } else {
    as_text_token(trimmed)
  }
}

fn resolve_procedure_signature(
  blocks: &Map<String, Value>,
  block: &Map<String, Value>,
) -> (String, Vec<String>) {
  let fallback_proccode = get_mutation_value(block, "proccode").unwrap_or_else(|| "my block".to_string());
  let fallback_arg_names = parse_string_array(get_mutation_value(block, "argumentnames"));

  let Some(proto_id) = get_input_entry(block, "custom_block")
    .and_then(|entry| entry.get(1))
    .and_then(Value::as_str)
  else {
    return (fallback_proccode, fallback_arg_names);
  };

  let Some(proto_block) = blocks.get(proto_id).and_then(Value::as_object) else {
    return (fallback_proccode, fallback_arg_names);
  };

  let proccode = get_mutation_value(proto_block, "proccode")
    .or_else(|| get_mutation_value(block, "proccode"))
    .unwrap_or_else(|| "my block".to_string());

  let arg_names = {
    let from_proto = parse_string_array(get_mutation_value(proto_block, "argumentnames"));
    if from_proto.is_empty() {
      parse_string_array(get_mutation_value(block, "argumentnames"))
    } else {
      from_proto
    }
  };

  (proccode, arg_names)
}

/// Fills the `%s` / `%b` placeholders of a proccode in the order they appear,
/// writing a boolean parameter as `<var [name]>` so it renders as a custom
/// argument instead of an unknown condition.
fn fill_definition_placeholders(proccode: &str, arg_names: &[String]) -> String {
  let mut out = String::new();
  let mut names = arg_names.iter();
  let mut rest = proccode;
  while let Some(pos) = rest.find('%') {
    let (head, tail) = rest.split_at(pos);
    out.push_str(head);
    match tail.chars().nth(1) {
      Some(kind @ ('s' | 'b')) => {
        match names.next() {
          Some(name) if kind == 'b' => out.push_str(&format!("<var [{}]>", name.trim())),
          Some(name) => out.push_str(&procedure_slot_token(name)),
          None => out.push_str(&tail[..2]),
        }
        rest = &tail[2..];
      }
      _ => {
        out.push('%');
        rest = &tail[1..];
      }
    }
  }
  out.push_str(rest);
  out
}

fn fill_procedure_placeholders(proccode: &str, values: &[String]) -> String {
  let mut out = proccode.to_string();

  for value in values {
    if out.contains("%s") {
      out = out.replacen("%s", value, 1);
    } else if out.contains("%b") {
      out = out.replacen("%b", value, 1);
    } else {
      break;
    }
  }

  out
}

fn is_expression_input(block: &Map<String, Value>, key: &str) -> bool {
  let Some(entry) = get_input_entry(block, key) else {
    return false;
  };

  let Some(kind) = entry.first().and_then(Value::as_i64) else {
    return false;
  };

  kind == 2 || kind == 3
}

fn render_input_expression(
  blocks: &Map<String, Value>,
  block: &Map<String, Value>,
  key: &str,
  seen: &mut HashSet<String>,
) -> String {
  let Some(entry) = get_input_entry(block, key) else {
    return "".to_string();
  };

  if let Some(payload) = entry.get(1) {
    if let Some(block_id) = payload.as_str() {
      if let Some(inner) = blocks.get(block_id) {
        let rendered = render_expression_by_id(blocks, block_id, seen);
        // A shadow block is the menu or the number of the slot itself.
        let shadow = inner.get("shadow").and_then(Value::as_bool).unwrap_or(false);
        if shadow || !is_expression_input(block, key) {
          return rendered;
        }
        return as_expression_token(&rendered, is_boolean_opcode(inner.get("opcode").and_then(Value::as_str).unwrap_or("")));
      }
    }

    if let Some(expression_literal) = decode_expression_literal(payload) {
      return expression_literal;
    }

    return decode_literal_value(payload);
  }

  if let Some(shadow) = entry.get(2) {
    if let Some(expression_literal) = decode_expression_literal(shadow) {
      return expression_literal;
    }
    return decode_literal_value(shadow);
  }

  "".to_string()
}

/// A slot for text: a block stays a block, everything else is typed text.
fn render_text_input(blocks: &Map<String, Value>, block: &Map<String, Value>, key: &str, seen: &mut HashSet<String>) -> String {
  let value = render_input_expression(blocks, block, key, seen);
  if is_expression_input(block, key) && (is_wrapped(value.trim(), '(', ')') || is_wrapped(value.trim(), '<', '>')) {
    value.trim().to_string()
  } else {
    as_text_token(&value)
  }
}

fn render_expression_by_id(blocks: &Map<String, Value>, block_id: &str, seen: &mut HashSet<String>) -> String {
  let lang = current_lang();
  if seen.contains(block_id) {
    return "".to_string();
  }

  let Some(block) = blocks.get(block_id).and_then(Value::as_object) else {
    return "".to_string();
  };

  seen.insert(block_id.to_string());

  let input_text = |key: &str, seen: &mut HashSet<String>| render_input_expression(blocks, block, key, seen);
  let opcode = block
    .get("opcode")
    .and_then(Value::as_str)
    .unwrap_or("unknown_opcode");

  let out = match opcode {
    "operator_add" => crate::locales::fmt_locale(&lang, "OPERATORS_ADD", &[as_number_token(&input_text("NUM1", seen)), as_number_token(&input_text("NUM2", seen))], "%1 + %2"),
    "operator_subtract" => crate::locales::fmt_locale(&lang, "OPERATORS_SUBTRACT", &[as_number_token(&input_text("NUM1", seen)), as_number_token(&input_text("NUM2", seen))], "%1 - %2"),
    "operator_multiply" => crate::locales::fmt_locale(&lang, "OPERATORS_MULTIPLY", &[as_number_token(&input_text("NUM1", seen)), as_number_token(&input_text("NUM2", seen))], "%1 * %2"),
    "operator_divide" => crate::locales::fmt_locale(&lang, "OPERATORS_DIVIDE", &[as_number_token(&input_text("NUM1", seen)), as_number_token(&input_text("NUM2", seen))], "%1 / %2"),
    "operator_mod" => crate::locales::fmt_locale(&lang, "OPERATORS_MOD", &[as_number_token(&input_text("NUM1", seen)), as_number_token(&input_text("NUM2", seen))], "%1 mod %2"),
    "operator_random" => crate::locales::fmt_locale(&lang, "OPERATORS_RANDOM", &[as_number_token(&input_text("FROM", seen)), as_number_token(&input_text("TO", seen))], "pick random %1 to %2"),
    "operator_join" => crate::locales::fmt_locale(&lang, "OPERATORS_JOIN", &[render_text_input(blocks, block, "STRING1", seen), render_text_input(blocks, block, "STRING2", seen)], "join %1 %2"),
    "operator_letter_of" => crate::locales::fmt_locale(&lang, "OPERATORS_LETTEROF", &[as_number_token(&input_text("LETTER", seen)), render_text_input(blocks, block, "STRING", seen)], "letter %1 of %2"),
    "operator_length" => crate::locales::fmt_locale(&lang, "OPERATORS_LENGTH", &[render_text_input(blocks, block, "STRING", seen)], "length of %1"),
    "operator_round" => crate::locales::fmt_locale(&lang, "OPERATORS_ROUND", &[as_number_token(&input_text("NUM", seen))], "round %1"),
    "operator_mathop" => {
      let operator = get_field_value(block, "OPERATOR", "abs");
      crate::locales::fmt_locale(&lang, "OPERATORS_MATHOP", &[as_menu_token(&operator), as_number_token(&input_text("NUM", seen))], "%1 of %2")
    }
    "operator_contains" => crate::locales::fmt_locale(&lang, "OPERATORS_CONTAINS", &[render_text_input(blocks, block, "STRING1", seen), render_text_input(blocks, block, "STRING2", seen)], "<%1 contains %2?>"),
    "operator_gt" => crate::locales::fmt_locale(&lang, "OPERATORS_GT", &[as_number_token(&input_text("OPERAND1", seen)), as_number_token(&input_text("OPERAND2", seen))], "<%1 > %2>"),
    "operator_lt" => crate::locales::fmt_locale(&lang, "OPERATORS_LT", &[as_number_token(&input_text("OPERAND1", seen)), as_number_token(&input_text("OPERAND2", seen))], "<%1 < %2>"),
    "operator_equals" => crate::locales::fmt_locale(&lang, "OPERATORS_EQUALS", &[render_text_input(blocks, block, "OPERAND1", seen), render_text_input(blocks, block, "OPERAND2", seen)], "<%1 = %2>"),
    "operator_and" => crate::locales::fmt_locale(&lang, "OPERATORS_AND", &[as_condition_token(&input_text("OPERAND1", seen)), as_condition_token(&input_text("OPERAND2", seen))], "<%1 and %2>"),
    "operator_or" => crate::locales::fmt_locale(&lang, "OPERATORS_OR", &[as_condition_token(&input_text("OPERAND1", seen)), as_condition_token(&input_text("OPERAND2", seen))], "<%1 or %2>"),
    "operator_not" => crate::locales::fmt_locale(&lang, "OPERATORS_NOT", &[as_condition_token(&input_text("OPERAND", seen))], "<not %1>"),
    "sensing_touchingobject" => {
      let object_input = input_text("TOUCHINGOBJECTMENU", seen);
      let object = if object_input.is_empty() {
        get_field_value(block, "TOUCHINGOBJECTMENU", "mouse-pointer")
      } else {
        object_input
      };
      crate::locales::fmt_locale(&lang, "SENSING_TOUCHINGOBJECT", &[as_menu_token(&object)], "<touching %1?>")
    }
    "sensing_touchingcolor" => {
      let color = as_color_arg(&input_text("COLOR", seen));
      crate::locales::fmt_locale(&lang, "SENSING_TOUCHINGCOLOR", &[as_color_arg(&color)], "<touching color %1?>")
    }
    "sensing_touchingobjectmenu" => {
      normalize_menu_value(&get_field_value(block, "TOUCHINGOBJECTMENU", "mouse-pointer"))
    }
    "sensing_distancetomenu" => {
      normalize_menu_value(&get_field_value(block, "DISTANCETOMENU", "mouse-pointer"))
    }
    "event_broadcast_menu" => get_field_value(block, "BROADCAST_OPTION", "message1"),
    "motion_goto_menu" => normalize_menu_value(&get_field_value(block, "TO", "random position")),
    "motion_glideto_menu" => normalize_menu_value(&get_field_value(block, "TO", "random position")),
    "motion_pointtowards_menu" => normalize_menu_value(&get_field_value(block, "TOWARDS", "mouse-pointer")),
    "sensing_keypressed" => {
      let key_input = input_text("KEY_OPTION", seen);
      let key = if key_input.is_empty() {
        get_field_value(block, "KEY_OPTION", "space")
      } else {
        key_input
      };
      crate::locales::fmt_locale(&lang, "SENSING_KEYPRESSED", &[as_menu_token(&key)], "<key %1 pressed?>")
    }
    "sensing_keyoptions" => get_field_value(block, "KEY_OPTION", "space"),
    "sensing_mousedown" => crate::locales::fmt_locale(&lang, "SENSING_MOUSEDOWN", &[], "<mouse down?>"),
    "sensing_mousex" => crate::locales::fmt_locale(&lang, "SENSING_MOUSEX", &[], "(mouse x)"),
    "sensing_mousey" => crate::locales::fmt_locale(&lang, "SENSING_MOUSEY", &[], "(mouse y)"),
    "motion_xposition" => crate::locales::fmt_locale(&lang, "SENSING_OF_XPOSITION", &[], "(x position)"),
    "motion_yposition" => crate::locales::fmt_locale(&lang, "SENSING_OF_YPOSITION", &[], "(y position)"),
    "motion_direction" => crate::locales::fmt_locale(&lang, "SENSING_OF_DIRECTION", &[], "(direction)"),
    "looks_costume" => get_field_value(block, "COSTUME", "costume1"),
    "looks_backdrops" => get_field_value(block, "BACKDROP", "backdrop1"),
    "music_menu_INSTRUMENT" => get_field_value(block, "INSTRUMENT", "1"),
    "control_create_clone_of_menu" => {
      normalize_clone_target(&get_field_value(block, "CLONE_OPTION", "_myself_"))
    }
    "sensing_answer" => crate::locales::fmt_locale(&lang, "SENSING_ANSWER", &[], "answer"),
    "sensing_timer" => crate::locales::fmt_locale(&lang, "SENSING_TIMER", &[], "timer"),
    "sensing_loudness" => crate::locales::fmt_locale(&lang, "SENSING_LOUDNESS", &[], "loudness"),
    "data_itemoflist" => {
      let index = input_text("INDEX", seen);
      let list = get_field_value(block, "LIST", "list");
      crate::locales::fmt_locale(&lang, "DATA_ITEMOFLIST", &[as_number_token(&index), as_list_token(&list)], "item %1 of %2")
    }
    "data_lengthoflist" => {
      let list = get_field_value(block, "LIST", "list");
      crate::locales::fmt_locale(&lang, "DATA_LENGTHOFLIST", &[as_list_token(&list)], "length of %1")
    }
    "data_variable" => {
      let variable = get_field_value(block, "VARIABLE", "variable");
      crate::locales::fmt_locale(&lang, "DATA_VARIABLE", &[variable], "(%1)")
    }
    "data_itemnumoflist" => {
      let list = get_field_value(block, "LIST", "list");
      let item = input_text("ITEM", seen);
      crate::locales::fmt_locale(&lang, "DATA_ITEMNUMOFLIST", &[as_text_token(&item), as_list_token(&list)], "item # of %1 in %2")
    }
    "data_listcontainsitem" => {
      let list = get_field_value(block, "LIST", "list");
      let item = input_text("ITEM", seen);
      crate::locales::fmt_locale(&lang, "DATA_LISTCONTAINSITEM", &[as_list_token(&list), as_text_token(&item)], "<%1 contains %2?>")
    }
    "data_listcontents" => {
      let list = get_field_value(block, "LIST", "list");
      crate::locales::fmt_locale(&lang, "DATA_LISTCONTENTS", &[as_list_token(&list)], "%1")
    }
    "argument_reporter_string_number" => {
      let arg_name = get_field_value(block, "VALUE", "input");
      crate::locales::fmt_locale(&lang, "ARGUMENT_REPORTER_STRING_NUMBER", &[arg_name], "(var [%1])")
    }
    "argument_reporter_boolean" => {
      let arg_name = get_field_value(block, "VALUE", "condition");
      crate::locales::fmt_locale(&lang, "ARGUMENT_REPORTER_BOOLEAN", &[arg_name], "<var [%1]>")
    }
    "control_get_counter" => crate::locales::fmt_locale(&lang, "CONTROL_GET_COUNTER", &[], "counter"),
    "looks_backdropnumbername" => {
      let property = get_field_value(block, "NUMBER_NAME", "number");
      crate::locales::fmt_locale(&lang, "LOOKS_BACKDROPNUMBERNAME", &[as_menu_token(&property)], "backdrop %1")
    }
    "looks_costumenumbername" => {
      let property = get_field_value(block, "NUMBER_NAME", "number");
      crate::locales::fmt_locale(&lang, "LOOKS_COSTUMENUMBERNAME", &[as_menu_token(&property)], "costume %1")
    }
    "looks_size" => crate::locales::fmt_locale(&lang, "SENSING_OF_SIZE", &[], "size"),
    "motion_xscroll" => crate::locales::fmt_locale(&lang, "MOTION_XSCROLL", &[], "x scroll"),
    "motion_yscroll" => crate::locales::fmt_locale(&lang, "MOTION_YSCROLL", &[], "y scroll"),
    "sensing_coloristouchingcolor" => crate::locales::fmt_locale(&lang, "SENSING_COLORISTOUCHINGCOLOR", &[as_color_arg(&input_text("COLOR", seen)), as_color_arg(&input_text("COLOR2", seen))], "<color %1 is touching %2?>"),
    "sensing_current" => {
      let current = get_field_value(block, "CURRENTMENU", "year");
      crate::locales::fmt_locale(&lang, "SENSING_CURRENT", &[as_menu_token(&current)], "current %1")
    }
    "sensing_dayssince2000" => crate::locales::fmt_locale(&lang, "SENSING_DAYSSINCE2000", &[], "days since 2000"),
    "sensing_distanceto" => {
      let object_input = input_text("DISTANCETOMENU", seen);
      let object = if object_input.is_empty() {
        get_field_value(block, "DISTANCETOMENU", "mouse-pointer")
      } else {
        object_input
      };
      crate::locales::fmt_locale(&lang, "SENSING_DISTANCETO", &[as_menu_token(&object)], "distance to %1")
    }
    "sensing_loud" => crate::locales::fmt_locale(&lang, "SENSING_LOUD", &[], "loudness > (10)"),
    "sensing_of" => {
      let property = get_field_value(block, "PROPERTY", "x position");
      let object_input = input_text("OBJECT", seen);
      let object = if object_input.is_empty() {
        get_field_value(block, "OBJECT", "Stage")
      } else {
        object_input
      };
      crate::locales::fmt_locale(&lang, "SENSING_OF", &[as_menu_token(&property), as_menu_token(&object)], "%1 of %2")
    }
    "sensing_of_object_menu" => get_field_value(block, "OBJECT", "Stage"),
    "sensing_userid" => crate::locales::fmt_locale(&lang, "SENSING_USERID", &[], "user id"),
    "sensing_username" => crate::locales::fmt_locale(&lang, "SENSING_USERNAME", &[], "username"),
    "sound_beats_menu" => get_field_value(block, "BEATS", "0.25"),
    "sound_effects_menu" => get_field_value(block, "EFFECT", "pitch"),
    "sound_sounds_menu" => get_field_value(block, "SOUND_MENU", "pop"),
    "sound_volume" => crate::locales::fmt_locale(&lang, "SOUND_VOLUME", &[], "volume"),
    "music_getTempo" => crate::locales::fmt_locale(&lang, "MUSIC_GETTEMPO", &[], "tempo"),
    "music_menu_DRUM" => get_field_value(block, "DRUM", "1"),
    "note" => get_field_value(block, "NOTE", "60"),
    "pen_menu_colorParam" => get_field_value(block, "colorParam", "color"),
    "videoSensing_videoOn" => {
      let attribute = get_field_value(block, "ATTRIBUTE", "motion").to_ascii_lowercase();
      let subject = get_field_value(block, "SUBJECT", "this sprite").to_ascii_lowercase();
      crate::locales::fmt_locale(&lang, "VIDEOSENSING_VIDEOON", &[as_menu_token(&attribute), as_menu_token(&subject)], "video %1 on %2")
    }
    other => sanitize_square_brackets(&format!("unsupported:{other}")),
  };

  seen.remove(block_id);
  out
}

fn render_stack(
  blocks: &Map<String, Value>,
  start_block_id: &str,
  indent: &str,
  inherited_seen: &HashSet<String>,
) -> Vec<String> {
  let mut lines = Vec::new();
  let mut local_seen = inherited_seen.clone();
  let mut current = Some(start_block_id.to_string());

  while let Some(block_id) = current {
    if local_seen.contains(&block_id) {
      lines.push(format!("{indent}// cycle detected at block {block_id}"));
      break;
    }

    local_seen.insert(block_id.clone());

    let Some(block) = blocks.get(&block_id).and_then(Value::as_object) else {
      lines.push(format!("{indent}// missing block {block_id}"));
      break;
    };

    lines.extend(render_statement(blocks, &block_id, indent, &mut local_seen));

    current = block
      .get("next")
      .and_then(Value::as_str)
      .map(|next| next.to_string());
  }

  lines
}

fn render_statement(
  blocks: &Map<String, Value>,
  block_id: &str,
  indent: &str,
  seen: &mut HashSet<String>,
) -> Vec<String> {
  let lang = current_lang();
  let Some(block) = blocks.get(block_id).and_then(Value::as_object) else {
    return vec![format!("{indent}// missing block: {block_id}")];
  };

  let mut expr_seen = HashSet::new();
  let input_text = |key: &str, expr_seen: &mut HashSet<String>| {
    render_input_expression(blocks, block, key, expr_seen)
  };
  let input_is_expression = |key: &str| is_expression_input(block, key);
  let opcode = block
    .get("opcode")
    .and_then(Value::as_str)
    .unwrap_or("unknown_opcode");

  match opcode {
    "event_whenflagclicked" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "EVENT_WHENFLAGCLICKED", &[], "when flag clicked"))],
    "event_whenkeypressed" => {
      let key = get_field_value(block, "KEY_OPTION", "space");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "EVENT_WHENKEYPRESSED", &[as_menu_token(&key)], "when %1 key pressed"))]
    }
    "event_whenthisspriteclicked" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "EVENT_WHENTHISSPRITECLICKED", &[], "when this sprite clicked"))],
    "event_whenbackdropswitchesto" => {
      let backdrop = get_field_value(block, "BACKDROP", "backdrop1");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "EVENT_WHENBACKDROPSWITCHESTO", &[as_menu_token(&backdrop)], "when backdrop switches to %1"))]
    }
    "event_whenbroadcastreceived" => {
      let message = get_field_value(block, "BROADCAST_OPTION", "message1");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "EVENT_WHENBROADCASTRECEIVED", &[as_choice_token(&message)], "when I receive %1"))]
    }
    "event_whengreaterthan" => {
      let menu = get_field_value(block, "WHENGREATERTHANMENU", "LOUDNESS").to_ascii_lowercase();
      let element = if menu == "timer" { "timer" } else { "loudness" };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "EVENT_WHENGREATERTHAN", &[as_menu_token(element), as_number_token(&input_text("VALUE", &mut expr_seen))], "when %1 > %2"))]
    }
    "event_whenstageclicked" => vec![format!("{indent}// legacy opcode: event_whenstageclicked")],
    "event_whentouchingobject" => {
      let object = get_field_value(block, "TOUCHINGOBJECTMENU", "mouse-pointer");
      vec![format!(
        "{indent}// legacy opcode: event_whentouchingobject ({})",
        sanitize_square_brackets(&object)
      )]
    }
    "event_broadcast" => {
      let input = input_text("BROADCAST_INPUT", &mut expr_seen);
      let message = if input.is_empty() {
        get_field_value(block, "BROADCAST_OPTION", "message1")
      } else {
        input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "EVENT_BROADCAST", &[as_choice_token(&message)], "broadcast %1"))]
    }
    "event_broadcastandwait" => {
      let input = input_text("BROADCAST_INPUT", &mut expr_seen);
      let message = if input.is_empty() {
        get_field_value(block, "BROADCAST_OPTION", "message1")
      } else {
        input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "EVENT_BROADCASTANDWAIT", &[as_choice_token(&message)], "broadcast %1 and wait"))]
    }
    "event_broadcast_menu" => Vec::new(),
    "motion_movesteps" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_MOVESTEPS", &[as_number_token(&input_text("STEPS", &mut expr_seen))], "move %1 steps"))],
    "motion_turnright" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_TURNRIGHT", &[as_number_token(&input_text("DEGREES", &mut expr_seen))], "turn right %1 degrees"))],
    "motion_turnleft" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_TURNLEFT", &[as_number_token(&input_text("DEGREES", &mut expr_seen))], "turn left %1 degrees"))],
    "motion_gotoxy" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_GOTOXY", &[as_number_token(&input_text("X", &mut expr_seen)), as_number_token(&input_text("Y", &mut expr_seen))], "go to x: %1 y: %2"))],
    "motion_goto" => {
      let to_input = input_text("TO", &mut expr_seen);
      let to = if to_input.is_empty() {
        get_field_value(block, "TO", "random position")
      } else {
        to_input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_GOTO", &[as_menu_token(&to)], "go to %1"))]
    }
    "motion_glideto" => {
      let to_input = input_text("TO", &mut expr_seen);
      let to = if to_input.is_empty() {
        get_field_value(block, "TO", "random position")
      } else {
        to_input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_GLIDETO", &[as_number_token(&input_text("SECS", &mut expr_seen)), as_menu_token(&to)], "glide %1 secs to %2"))]
    }
    "motion_glidesecstoxy" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_GLIDESECSTOXY", &[as_number_token(&input_text("SECS", &mut expr_seen)), as_number_token(&input_text("X", &mut expr_seen)), as_number_token(&input_text("Y", &mut expr_seen))], "glide %1 secs to x: %2 y: %3"))],
    "motion_pointindirection" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_POINTINDIRECTION", &[as_number_token(&input_text("DIRECTION", &mut expr_seen))], "point in direction %1"))],
    "motion_pointtowards" => {
      let towards_input = input_text("TOWARDS", &mut expr_seen);
      let towards = if towards_input.is_empty() {
        get_field_value(block, "TOWARDS", "mouse-pointer")
      } else {
        towards_input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_POINTTOWARDS", &[as_menu_token(&towards)], "point towards %1"))]
    }
    "motion_changexby" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_CHANGEXBY", &[as_number_token(&input_text("DX", &mut expr_seen))], "change x by %1"))],
    "motion_setx" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_SETX", &[as_number_token(&input_text("X", &mut expr_seen))], "set x to %1"))],
    "motion_changeyby" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_CHANGEYBY", &[as_number_token(&input_text("DY", &mut expr_seen))], "change y by %1"))],
    "motion_sety" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_SETY", &[as_number_token(&input_text("Y", &mut expr_seen))], "set y to %1"))],
    "motion_setrotationstyle" => {
      let style = get_field_value(block, "STYLE", "all around");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_SETROTATIONSTYLE", &[as_menu_token(&style)], "set rotation style %1"))]
    }
    "motion_align_scene" => vec![format!("{indent}// legacy opcode: motion_align_scene")],
    "motion_scroll_right" => vec![format!(
      "{indent}// legacy opcode: motion_scroll_right {}",
      as_number_token(&input_text("DISTANCE", &mut expr_seen))
    )],
    "motion_scroll_up" => vec![format!(
      "{indent}// legacy opcode: motion_scroll_up {}",
      as_number_token(&input_text("DISTANCE", &mut expr_seen))
    )],
    "motion_ifonedgebounce" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "MOTION_IFONEDGEBOUNCE", &[], "if on edge, bounce"))],
    "looks_say" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_SAY", &[render_text_input(blocks, block, "MESSAGE", &mut expr_seen)], "say %1"))],
    "looks_sayforsecs" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_SAYFORSECS", &[render_text_input(blocks, block, "MESSAGE", &mut expr_seen), as_number_token(&input_text("SECS", &mut expr_seen))], "say %1 for %2 seconds"))],
    "looks_think" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_THINK", &[render_text_input(blocks, block, "MESSAGE", &mut expr_seen)], "think %1"))],
    "looks_thinkforsecs" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_THINKFORSECS", &[render_text_input(blocks, block, "MESSAGE", &mut expr_seen), as_number_token(&input_text("SECS", &mut expr_seen))], "think %1 for %2 seconds"))],
    "looks_switchcostumeto" => {
      let input = input_text("COSTUME", &mut expr_seen);
      let costume = if input.is_empty() {
        get_field_value(block, "COSTUME", "costume1")
      } else {
        input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_SWITCHCOSTUMETO", &[as_choice_token(&costume)], "switch costume to %1"))]
    }
    "looks_nextcostume" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_NEXTCOSTUME", &[], "next costume"))],
    "looks_switchbackdropto" => {
      let input = input_text("BACKDROP", &mut expr_seen);
      let backdrop = if input.is_empty() {
        get_field_value(block, "BACKDROP", "backdrop1")
      } else {
        input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_SWITCHBACKDROPTO", &[as_menu_token(&backdrop)], "switch backdrop to %1"))]
    }
    "looks_switchbackdroptoandwait" => {
      let input = input_text("BACKDROP", &mut expr_seen);
      let backdrop = if input.is_empty() {
        get_field_value(block, "BACKDROP", "backdrop1")
      } else {
        input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_SWITCHBACKDROPTOANDWAIT", &[as_menu_token(&backdrop)], "switch backdrop to %1 and wait"))]
    }
    "looks_nextbackdrop" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_NEXTBACKDROP_BLOCK", &[], "next backdrop"))],
    "looks_changesizeby" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_CHANGESIZEBY", &[as_number_token(&input_text("CHANGE", &mut expr_seen))], "change size by %1"))],
    "looks_setsizeto" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_SETSIZETO", &[as_number_token(&input_text("SIZE", &mut expr_seen))], "set size to %1 %"))],
    "looks_changeeffectby" => {
      let effect = get_field_value(block, "EFFECT", "color").to_ascii_lowercase();
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_CHANGEEFFECTBY", &[as_menu_token(&effect), as_number_token(&input_text("CHANGE", &mut expr_seen))], "change %1 effect by %2"))]
    }
    "looks_seteffectto" => {
      let effect = get_field_value(block, "EFFECT", "color").to_ascii_lowercase();
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_SETEFFECTTO", &[as_menu_token(&effect), as_number_token(&input_text("VALUE", &mut expr_seen))], "set %1 effect to %2"))]
    }
    "looks_gotofrontback" => {
      let layer = get_field_value(block, "FRONT_BACK", "front").to_ascii_lowercase();
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_GOTOFRONTBACK", &[as_menu_token(&layer)], "go to %1 layer"))]
    }
    "looks_goforwardbackwardlayers" => {
      let direction = get_field_value(block, "FORWARD_BACKWARD", "forward").to_ascii_lowercase();
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_GOFORWARDBACKWARDLAYERS", &[as_menu_token(&direction), as_number_token(&input_text("NUM", &mut expr_seen))], "go %1 %2 layers"))]
    }
    "looks_changestretchby" => vec![format!("{indent}// legacy opcode: looks_changestretchby")],
    "looks_setstretchto" => vec![format!("{indent}// legacy opcode: looks_setstretchto")],
    "looks_hideallsprites" => vec![format!("{indent}// legacy opcode: looks_hideallsprites")],
    "looks_cleargraphiceffects" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_CLEARGRAPHICEFFECTS", &[], "clear graphic effects"))],
    "looks_show" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_SHOW", &[], "show"))],
    "looks_hide" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "LOOKS_HIDE", &[], "hide"))],
    "sound_playuntildone" => {
      let input = input_text("SOUND_MENU", &mut expr_seen);
      let sound = if input.is_empty() {
        get_field_value(block, "SOUND_MENU", "pop")
      } else {
        input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SOUND_PLAYUNTILDONE", &[as_choice_token(&sound)], "play sound %1 until done"))]
    }
    "sound_play" => {
      let input = input_text("SOUND_MENU", &mut expr_seen);
      let sound = if input.is_empty() {
        get_field_value(block, "SOUND_MENU", "pop")
      } else {
        input
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SOUND_PLAY", &[as_choice_token(&sound)], "start sound %1"))]
    }
    "music_playNoteForBeats" => {
      let note = if let Some(entry) = get_input_entry(block, "NOTE") {
        if let Some(shadow_id) = entry.get(2).and_then(Value::as_str) {
          render_expression_by_id(blocks, shadow_id, &mut expr_seen)
        } else {
          input_text("NOTE", &mut expr_seen)
        }
      } else {
        input_text("NOTE", &mut expr_seen)
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "music.playNoteForBeats", &[as_number_token(&note), as_number_token(&input_text("BEATS", &mut expr_seen))], "play note %1 for %2 beats"))]
    }
    "music_playDrumForBeats" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "music.playDrumForBeats", &[as_number_token(&input_text("DRUM", &mut expr_seen)), as_number_token(&input_text("BEATS", &mut expr_seen))], "play drum %1 for %2 beats"))],
    "music_restForBeats" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "music.restForBeats", &[as_number_token(&input_text("BEATS", &mut expr_seen))], "rest for %1 beats"))],
    "music_setInstrument" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "music.setInstrument", &[as_number_token(&input_text("INSTRUMENT", &mut expr_seen))], "set instrument to %1"))],
    "music_changeTempo" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "music.changeTempo", &[as_number_token(&input_text("TEMPO", &mut expr_seen))], "change tempo by %1"))],
    "music_setTempo" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "music.setTempo", &[as_number_token(&input_text("TEMPO", &mut expr_seen))], "set tempo to %1"))],
    "sound_stopallsounds" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SOUND_STOPALLSOUNDS", &[], "stop all sounds"))],
    "sound_changeeffectby" => {
      let effect = get_field_value(block, "EFFECT", "pitch").to_ascii_lowercase();
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SOUND_CHANGEEFFECTBY", &[as_menu_token(&effect), as_number_token(&input_text("VALUE", &mut expr_seen))], "change %1 effect by %2"))]
    }
    "sound_seteffectto" => {
      let effect = get_field_value(block, "EFFECT", "pitch").to_ascii_lowercase();
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SOUND_SETEFFECTO", &[as_menu_token(&effect), as_number_token(&input_text("VALUE", &mut expr_seen))], "set %1 effect to %2"))]
    }
    "sound_cleareffects" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SOUND_CLEAREFFECTS", &[], "clear sound effects"))],
    "sound_changevolumeby" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SOUND_CHANGEVOLUMEBY", &[as_number_token(&input_text("VOLUME", &mut expr_seen))], "change volume by %1"))],
    "sound_setvolumeto" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SOUND_SETVOLUMETO", &[as_number_token(&input_text("VOLUME", &mut expr_seen))], "set volume to %1 %"))],
    "sensing_askandwait" => {
      let question = input_text("QUESTION", &mut expr_seen);
      let final_question = if question.is_empty() {
        "What's your name?".to_string()
      } else {
        question
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SENSING_ASKANDWAIT", &[as_text_token(&final_question)], "ask %1 and wait"))]
    }
    "sensing_setdragmode" => {
      let mode = get_field_value(block, "DRAG_MODE", "draggable").to_ascii_lowercase();
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SENSING_SETDRAGMODE", &[as_menu_token(&mode)], "set drag mode %1"))]
    }
    "sensing_resettimer" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "SENSING_RESETTIMER", &[], "reset timer"))],
    "videoSensing_whenMotionGreaterThan" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "videoSensing.whenMotionGreaterThan", &[as_number_token(&input_text("REFERENCE", &mut expr_seen))], "when video motion > %1"))],
    "videoSensing_videoToggle" => {
      let state = get_field_value(block, "VIDEO_STATE", "on").to_ascii_lowercase();
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "VIDEOSENSING_VIDEOTOGGLE", &[as_menu_token(&state)], "turn video %1"))]
    }
    "videoSensing_setVideoTransparency" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "videoSensing.setVideoTransparency", &[as_number_token(&input_text("TRANSPARENCY", &mut expr_seen))], "set video transparency to %1 %"))],
    "data_setvariableto" => {
      let variable = get_field_value(block, "VARIABLE", "variable");
      let value = input_text("VALUE", &mut expr_seen);
      let rendered_value = if input_is_expression("VALUE") {
        value.trim().to_string()
      } else {
        as_text_token(&value)
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_SETVARIABLETO", &[as_variable_token(&variable), rendered_value], "set %1 to %2"))]
    }
    "data_changevariableby" => {
      let variable = get_field_value(block, "VARIABLE", "variable");
      let value = input_text("VALUE", &mut expr_seen);
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_CHANGEVARIABLEBY", &[as_variable_token(&variable), as_number_token(&value)], "change %1 by %2"))]
    }
    "data_showvariable" => {
      let variable = get_field_value(block, "VARIABLE", "variable");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_SHOWVARIABLE", &[as_variable_token(&variable)], "show variable %1"))]
    }
    "data_hidevariable" => {
      let variable = get_field_value(block, "VARIABLE", "variable");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_HIDEVARIABLE", &[as_variable_token(&variable)], "hide variable %1"))]
    }
    "data_addtolist" => {
      let list = get_field_value(block, "LIST", "list");
      let item = input_text("ITEM", &mut expr_seen);
      let rendered_item = if input_is_expression("ITEM") {
        item.trim().to_string()
      } else {
        as_text_token(&item)
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_ADDTOLIST", &[rendered_item, as_list_token(&list)], "add %1 to %2"))]
    }
    "data_deleteoflist" => {
      let list = get_field_value(block, "LIST", "list");
      let index = input_text("INDEX", &mut expr_seen);
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_DELETEOFLIST", &[as_number_token(&index), as_list_token(&list)], "delete %1 of %2"))]
    }
    "data_deletealloflist" => {
      let list = get_field_value(block, "LIST", "list");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_DELETEALLOFLIST", &[as_list_token(&list)], "delete all of %1"))]
    }
    "data_insertatlist" => {
      let list = get_field_value(block, "LIST", "list");
      let item = input_text("ITEM", &mut expr_seen);
      let index = input_text("INDEX", &mut expr_seen);
      let rendered_item = if input_is_expression("ITEM") {
        item.trim().to_string()
      } else {
        as_text_token(&item)
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_INSERTATLIST", &[rendered_item, as_number_token(&index), as_list_token(&list)], "insert %1 at %2 of %3"))]
    }
    "data_replaceitemoflist" => {
      let list = get_field_value(block, "LIST", "list");
      let item = input_text("ITEM", &mut expr_seen);
      let index = input_text("INDEX", &mut expr_seen);
      let rendered_item = if input_is_expression("ITEM") {
        item.trim().to_string()
      } else {
        as_text_token(&item)
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_REPLACEITEMOFLIST", &[as_number_token(&index), as_list_token(&list), rendered_item], "replace item %1 of %2 with %3"))]
    }
    "data_showlist" => {
      let list = get_field_value(block, "LIST", "list");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_SHOWLIST", &[as_list_token(&list)], "show list %1"))]
    }
    "data_hidelist" => {
      let list = get_field_value(block, "LIST", "list");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "DATA_HIDELIST", &[as_list_token(&list)], "hide list %1"))]
    }
    "control_wait" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_WAIT", &[as_number_token(&input_text("DURATION", &mut expr_seen))], "wait %1 seconds"))],
    "control_wait_until" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_WAITUNTIL", &[as_condition_token(&input_text("CONDITION", &mut expr_seen))], "wait until %1"))],
    "control_repeat" => {
      let mut lines = vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_REPEAT", &[as_number_token(&input_text("TIMES", &mut expr_seen))], "repeat %1"))];
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines.push(format!("{indent}{}", end_keyword(&lang)));
      lines
    }
    "control_forever" => {
      let mut lines = vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_FOREVER", &[], "forever"))];
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines.push(format!("{indent}{}", end_keyword(&lang)));
      lines
    }
    "control_if" => {
      let mut lines = vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_IF", &[as_condition_token(&input_text("CONDITION", &mut expr_seen))], "if %1 then"))];
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines.push(format!("{indent}{}", end_keyword(&lang)));
      lines
    }
    "control_if_else" => {
      let mut lines = vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_IF", &[as_condition_token(&input_text("CONDITION", &mut expr_seen))], "if %1 then"))];
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines.push(format!("{indent}{}", else_keyword(&lang)));
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK2") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines.push(format!("{indent}{}", end_keyword(&lang)));
      lines
    }
    "control_repeat_until" => {
      let mut lines = vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_REPEATUNTIL", &[as_condition_token(&input_text("CONDITION", &mut expr_seen))], "repeat until %1"))];
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines.push(format!("{indent}{}", end_keyword(&lang)));
      lines
    }
    "control_while" => {
      let mut lines = vec![format!(
        "{indent}// legacy opcode: control_while {}",
        as_condition_token(&input_text("CONDITION", &mut expr_seen))
      )];
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines
    }
    "control_for_each" => {
      let mut lines = vec![format!("{indent}// legacy opcode: control_for_each")];
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines
    }
    "control_all_at_once" => {
      let mut lines = vec![format!("{indent}// legacy opcode: control_all_at_once")];
      if let Some(start) = get_substack_start(blocks, block, "SUBSTACK") {
        lines.extend(render_stack(blocks, &start, &format!("{indent}  "), seen));
      }
      lines
    }
    "control_incr_counter" => vec![format!("{indent}// legacy opcode: control_incr_counter")],
    "control_clear_counter" => vec![format!("{indent}// legacy opcode: control_clear_counter")],
    "control_stop" => {
      let option = get_field_value(block, "STOP_OPTION", "all");
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_STOP", &[as_menu_token(&option)], "stop %1"))]
    }
    "control_start_as_clone" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_STARTASCLONE", &[], "when I start as a clone"))],
    "control_create_clone_of" => {
      let clone_input = input_text("CLONE_OPTION", &mut expr_seen);
      let clone = if clone_input.is_empty() {
        normalize_clone_target(&get_field_value(block, "CLONE_OPTION", "_myself_"))
      } else {
        normalize_clone_target(&clone_input)
      };
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_CREATECLONEOF", &[as_menu_token(&clone)], "create clone of %1"))]
    }
    "control_delete_this_clone" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "CONTROL_DELETETHISCLONE", &[], "delete this clone"))],
    "procedures_definition" => {
      let (proccode, arg_names) = resolve_procedure_signature(blocks, block);
      // The parameters of a define hat are argument reporters: a boolean one
      // (%b in the proccode) is written <var [name]>, a text/number one as before.
      let label = fill_definition_placeholders(&proccode, &arg_names);
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "PROCEDURES_DEFINITION", &[label], "define %1"))]
    }
    "procedures_call" => {
      let proccode = get_mutation_value(block, "proccode").unwrap_or_else(|| "my block".to_string());
      let arg_ids = parse_string_array(get_mutation_value(block, "argumentids"));
      let rendered_slots: Vec<String> = arg_ids
        .iter()
        .map(|arg_id| {
          let rendered = input_text(arg_id, &mut expr_seen);
          if rendered.starts_with('(') || rendered.starts_with('<') {
            rendered
          } else {
            procedure_slot_token(&rendered)
          }
        })
        .collect();
      let label = fill_procedure_placeholders(&proccode, &rendered_slots);
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "PROCEDURES_CALL", &[label], "call %1"))]
    }
    "music_menu_INSTRUMENT" => Vec::new(),
    "music_menu_DRUM" => Vec::new(),
    "sensing_keyoptions" => Vec::new(),
    "control_create_clone_of_menu" => Vec::new(),
    "note" => Vec::new(),
    "pen_menu_colorParam" => Vec::new(),
    "pen_clear" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "PEN_CLEAR", &[], "erase all"))],
    "pen_stamp" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "PEN_STAMP", &[], "stamp"))],
    "pen_penDown" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "PEN_PENDOWN", &[], "pen down"))],
    "pen_penUp" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "PEN_PENUP", &[], "pen up"))],
    "pen_setPenSizeTo" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.setSize", &[as_number_token(&input_text("SIZE", &mut expr_seen))], "set pen size to %1"))],
    "pen_changePenSizeBy" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.changeSize", &[as_number_token(&input_text("SIZE", &mut expr_seen))], "change pen size by %1"))],
    "pen_setPenColorToColor" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.setColor", &[as_color_arg(&input_text("COLOR", &mut expr_seen))], "set pen color to %1"))],
    "pen_changePenColorParamBy" => {
      let param = input_text("COLOR_PARAM", &mut expr_seen);
      let value = input_text("VALUE", &mut expr_seen);
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.changeColorParam", &[as_menu_token(&param), as_number_token(&value)], "change pen %1 by %2"))]
    }
    "pen_setPenColorParamTo" => {
      let param = input_text("COLOR_PARAM", &mut expr_seen);
      let value = input_text("VALUE", &mut expr_seen);
      vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.setColorParam", &[as_menu_token(&param), as_number_token(&value)], "set pen %1 to %2"))]
    }
    "pen_setPenHueToNumber" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.setHue", &[as_number_token(&input_text("HUE", &mut expr_seen))], "set pen color to %1"))],
    "pen_changePenHueBy" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.changeHue", &[as_number_token(&input_text("HUE", &mut expr_seen))], "change pen color by %1"))],
    "pen_setPenShadeToNumber" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.setShade", &[as_number_token(&input_text("SHADE", &mut expr_seen))], "set pen shade to %1"))],
    "pen_changePenShadeBy" => vec![format!("{indent}{}", crate::locales::fmt_locale(&lang, "pen.changeShade", &[as_number_token(&input_text("SHADE", &mut expr_seen))], "change pen shade by %1"))],
    _ => vec![format!("{indent}// unsupported opcode: {opcode}")],
  }
}

fn is_top_level_script(block: &Map<String, Value>) -> bool {
  let is_top_level = block.get("topLevel").and_then(Value::as_bool).unwrap_or(false);
  let parent_is_none = block.get("parent").map(Value::is_null).unwrap_or(true);
  is_top_level && parent_is_none
}

fn top_level_script_ids(blocks: &Map<String, Value>) -> Vec<String> {
  let mut ids = Vec::new();

  for (id, block_value) in blocks {
    if let Some(block) = block_value.as_object() {
      if is_top_level_script(block) {
        ids.push(id.clone());
      }
    }
  }

  ids.sort();
  ids
}

fn target_kind_label(is_stage: bool) -> &'static str {
  if is_stage {
    "Stage (Backdrop)"
  } else {
    "Sprite"
  }
}

fn format_script_header(meta: &ScriptCatalogItem) -> String {
  format!(
    "// [{}] {}: {} - Script {}",
    meta.number, meta.target_kind, meta.target_name, meta.local_number
  )
}

fn is_diagnostic_line(line: &str) -> bool {
  line.starts_with("// unsupported opcode:")
    || line.starts_with("// legacy opcode:")
    || line.starts_with("// missing block")
    || line.starts_with("// cycle detected at block")
}

fn is_effectively_empty_script(lines: &[String]) -> bool {
  !lines.iter().any(|line| {
    let trimmed = line.trim();
    !trimmed.is_empty() && !is_diagnostic_line(trimmed)
  })
}

fn render_top_level_script(blocks: &Map<String, Value>, block_id: &str) -> Vec<String> {
  let statement_lines = render_stack(blocks, block_id, "", &HashSet::new());
  if !is_effectively_empty_script(&statement_lines) {
    return statement_lines;
  }

  let mut seen = HashSet::new();
  let expression = render_expression_by_id(blocks, block_id, &mut seen);
  let trimmed = expression.trim();
  if trimmed.is_empty() || trimmed.starts_with("unsupported:") {
    statement_lines
  } else {
    let opcode = blocks.get(block_id).and_then(|b| b.get("opcode")).and_then(Value::as_str).unwrap_or("");
    vec![as_expression_token(trimmed, is_boolean_opcode(opcode))]
  }
}

fn is_supported_image_format(data_format: &str) -> bool {
  matches!(data_format, "png" | "jpg" | "jpeg" | "svg")
}

fn collect_image_assets(root: &Value) -> Result<Vec<ImageAssetCatalogItem>, String> {
  let targets = root
    .get("targets")
    .and_then(Value::as_array)
    .ok_or_else(|| "project.json has no targets array.".to_string())?;

  let mut assets_out: Vec<ImageAssetCatalogItem> = Vec::new();
  let mut global_number: usize = 0;

  for target in targets {
    let Some(target_obj) = target.as_object() else {
      continue;
    };

    let target_name = target_obj
      .get("name")
      .and_then(Value::as_str)
      .unwrap_or("Unnamed Target")
      .to_string();

    let is_stage = target_obj
      .get("isStage")
      .and_then(Value::as_bool)
      .unwrap_or(false);

    let Some(costumes) = target_obj.get("costumes").and_then(Value::as_array) else {
      continue;
    };

    let mut local_number: usize = 0;

    for costume in costumes {
      let Some(costume_obj) = costume.as_object() else {
        continue;
      };

      let data_format = costume_obj
        .get("dataFormat")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

      if !is_supported_image_format(&data_format) {
        continue;
      }

      let asset_id = costume_obj
        .get("assetId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

      let mut md5ext = costume_obj
        .get("md5ext")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

      if md5ext.is_empty() && !asset_id.is_empty() {
        md5ext = format!("{asset_id}.{data_format}");
      }

      if md5ext.is_empty() {
        continue;
      }

      local_number += 1;
      global_number += 1;

      let asset_name = costume_obj
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Unnamed Asset")
        .to_string();

      assets_out.push(ImageAssetCatalogItem {
        number: global_number,
        local_number,
        target_name: target_name.clone(),
        target_kind: target_kind_label(is_stage).to_string(),
        is_stage,
        asset_kind: if is_stage {
          "backdrop".to_string()
        } else {
          "costume".to_string()
        },
        asset_name,
        asset_id,
        md5ext,
        data_format,
      });
    }
  }

  Ok(assets_out)
}

fn collect_numbered_scripts(root: &Value) -> Result<Vec<NumberedScript>, String> {
  let targets = root
    .get("targets")
    .and_then(Value::as_array)
    .ok_or_else(|| "project.json has no targets array.".to_string())?;

  let mut scripts_out: Vec<NumberedScript> = Vec::new();
  let mut global_number: usize = 0;

  for target in targets {
    let Some(target_obj) = target.as_object() else {
      continue;
    };

    let name = target_obj
      .get("name")
      .and_then(Value::as_str)
      .unwrap_or("Unnamed Target")
      .to_string();

    let is_stage = target_obj
      .get("isStage")
      .and_then(Value::as_bool)
      .unwrap_or(false);

    let Some(blocks) = target_obj.get("blocks").and_then(Value::as_object) else {
      continue;
    };

    let top_scripts = top_level_script_ids(blocks);
    let mut local_number: usize = 0;

    for top_id in &top_scripts {
      let lines = render_top_level_script(blocks, top_id);
      if is_effectively_empty_script(&lines) {
        continue;
      }

      local_number += 1;
      global_number += 1;

      let meta = ScriptCatalogItem {
        number: global_number,
        local_number,
        target_name: name.clone(),
        target_kind: target_kind_label(is_stage).to_string(),
        is_stage,
      };

      scripts_out.push(NumberedScript { meta, lines });
    }
  }

  Ok(scripts_out)
}

fn parse_positive_number_arg(raw_bytes: &[u8], label: &str) -> Result<usize, String> {
  let raw = std::str::from_utf8(raw_bytes)
    .map_err(|err| format!("{label} argument is not valid UTF-8: {err}"))?;
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return Err(format!("{label} argument is empty."));
  }

  let parsed: usize = trimmed
    .parse()
    .map_err(|_| format!("{label} '{trimmed}' is not a valid positive integer."))?;

  if parsed == 0 {
    return Err(format!("{label} must be >= 1."));
  }

  Ok(parsed)
}

fn parse_non_empty_utf8_arg(raw_bytes: &[u8], label: &str) -> Result<String, String> {
  let raw = std::str::from_utf8(raw_bytes)
    .map_err(|err| format!("{label} argument is not valid UTF-8: {err}"))?;
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return Err(format!("{label} argument is empty."));
  }

  Ok(trimmed.to_string())
}

fn parse_script_number(script_number_bytes: &[u8]) -> Result<usize, String> {
  parse_positive_number_arg(script_number_bytes, "script number")
}

fn extract_project_json_raw(sb3_bytes: &[u8]) -> Result<String, String> {
  let reader = Cursor::new(sb3_bytes);
  let mut archive =
    ZipArchive::new(reader).map_err(|err| format!("Could not open sb3 (zip): {err}"))?;

  let mut project_json = String::new();

  if let Ok(mut file) = archive.by_name("project.json") {
    file
      .read_to_string(&mut project_json)
      .map_err(|err| format!("Failed to read project.json as UTF-8 text: {err}"))?;
    return Ok(project_json);
  }

  if let Ok(mut file) = archive.by_name("PROJECT.JSON") {
    file
      .read_to_string(&mut project_json)
      .map_err(|err| format!("Failed to read PROJECT.JSON as UTF-8 text: {err}"))?;
    return Ok(project_json);
  }

  Err("project.json not found inside sb3 archive.".to_string())
}

fn extract_zip_file_bytes_raw(sb3_bytes: &[u8], filename: &str) -> Result<Vec<u8>, String> {
  let reader = Cursor::new(sb3_bytes);
  let mut archive =
    ZipArchive::new(reader).map_err(|err| format!("Could not open sb3 (zip): {err}"))?;

  let mut out: Vec<u8> = Vec::new();

  if let Ok(mut file) = archive.by_name(filename) {
    file
      .read_to_end(&mut out)
      .map_err(|err| format!("Failed to read '{filename}' from sb3 archive: {err}"))?;
    return Ok(out);
  }

  let upper = filename.to_ascii_uppercase();
  if upper != filename {
    if let Ok(mut file) = archive.by_name(&upper) {
      file
        .read_to_end(&mut out)
        .map_err(|err| format!("Failed to read '{filename}' from sb3 archive: {err}"))?;
      return Ok(out);
    }
  }

  Err(format!("file '{filename}' not found inside sb3 archive."))
}

fn find_attr_span(tag: &str, attr: &str) -> Option<(usize, usize)> {
  let pattern = format!("{attr}=\"");
  let start = tag.find(&pattern)?;
  let value_start = start + pattern.len();
  let end_rel = tag[value_start..].find('"')?;
  Some((value_start, value_start + end_rel))
}

fn get_attr_value(tag: &str, attr: &str) -> Option<String> {
  let (start, end) = find_attr_span(tag, attr)?;
  Some(tag[start..end].to_string())
}

fn set_or_insert_attr(tag: &mut String, attr: &str, value: &str) {
  if let Some((start, end)) = find_attr_span(tag, attr) {
    tag.replace_range(start..end, value);
    return;
  }

  if let Some(pos) = tag.rfind('>') {
    let insertion = format!(" {attr}=\"{value}\"");
    tag.insert_str(pos, &insertion);
  }
}

fn parse_svg_length(raw: &str) -> Option<f64> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return None;
  }

  let without_px = trimmed.strip_suffix("px").unwrap_or(trimmed).trim();
  without_px.parse::<f64>().ok()
}

fn parse_viewbox(raw: &str) -> Option<[f64; 4]> {
  let normalized = raw.replace(',', " ");
  let values: Vec<f64> = normalized
    .split_whitespace()
    .filter_map(|part| part.parse::<f64>().ok())
    .collect();

  if values.len() == 4 {
    Some([values[0], values[1], values[2], values[3]])
  } else {
    None
  }
}

fn format_svg_number(value: f64) -> String {
  if (value - value.round()).abs() < 1e-9 {
    return format!("{:.0}", value.round());
  }

  let mut out = format!("{value:.6}");
  while out.contains('.') && out.ends_with('0') {
    out.pop();
  }
  if out.ends_with('.') {
    out.pop();
  }
  out
}

fn normalize_svg_for_typst(svg_text: &str) -> String {
  let Some(svg_start) = svg_text.find("<svg") else {
    return svg_text.to_string();
  };
  let Some(svg_end_rel) = svg_text[svg_start..].find('>') else {
    return svg_text.to_string();
  };

  let svg_end = svg_start + svg_end_rel;
  let mut tag = svg_text[svg_start..=svg_end].to_string();

  let mut width = get_attr_value(&tag, "width").and_then(|raw| parse_svg_length(&raw));
  let mut height = get_attr_value(&tag, "height").and_then(|raw| parse_svg_length(&raw));

  if width.unwrap_or(0.0) <= 0.0 {
    width = Some(1.0);
  }
  if height.unwrap_or(0.0) <= 0.0 {
    height = Some(1.0);
  }

  let mut viewbox = get_attr_value(&tag, "viewBox").and_then(|raw| parse_viewbox(&raw));
  if let Some(parsed) = viewbox {
    if parsed[2] <= 0.0 || parsed[3] <= 0.0 {
      viewbox = None;
    }
  }

  let width_val = width.unwrap_or(1.0);
  let height_val = height.unwrap_or(1.0);

  if viewbox.is_none() {
    viewbox = Some([0.0, 0.0, width_val, height_val]);
  }

  let view = viewbox.unwrap_or([0.0, 0.0, 1.0, 1.0]);

  set_or_insert_attr(&mut tag, "width", &format_svg_number(width_val));
  set_or_insert_attr(&mut tag, "height", &format_svg_number(height_val));
  set_or_insert_attr(
    &mut tag,
    "viewBox",
    &format!(
      "{} {} {} {}",
      format_svg_number(view[0]),
      format_svg_number(view[1]),
      format_svg_number(view[2]),
      format_svg_number(view[3])
    ),
  );

  let mut out = String::new();
  out.push_str(&svg_text[..svg_start]);
  out.push_str(&tag);
  out.push_str(&svg_text[svg_end + 1..]);
  out
}

fn normalize_svg_bytes_for_typst(bytes: Vec<u8>) -> Vec<u8> {
  let Ok(text) = String::from_utf8(bytes.clone()) else {
    return bytes;
  };

  normalize_svg_for_typst(&text).into_bytes()
}

fn extract_scripts_json_raw(project_json: &str) -> Result<String, String> {
  let root: Value =
    serde_json::from_str(project_json).map_err(|err| format!("Invalid project.json content: {err}"))?;

  let targets = root
    .get("targets")
    .and_then(Value::as_array)
    .ok_or_else(|| "project.json has no targets array.".to_string())?;

  let mut out_targets = Vec::new();

  for target in targets {
    let Some(target_obj) = target.as_object() else {
      continue;
    };

    let name = target_obj
      .get("name")
      .and_then(Value::as_str)
      .unwrap_or("Unnamed Target")
      .to_string();

    let is_stage = target_obj
      .get("isStage")
      .and_then(Value::as_bool)
      .unwrap_or(false);

    let blocks = target_obj
      .get("blocks")
      .and_then(Value::as_object)
      .ok_or_else(|| format!("Target '{name}' has no blocks map."))?;

    out_targets.push(ScriptsTarget {
      name,
      is_stage,
      scripts: top_level_script_ids(blocks),
    });
  }

  serde_json::to_string(&ScriptsDump { targets: out_targets })
    .map_err(|err| format!("Failed to serialize scripts dump: {err}"))
}

fn sb3_to_scratch_text_raw(sb3_bytes: &[u8]) -> Result<String, String> {
  let project_json = extract_project_json_raw(sb3_bytes)?;
  let root: Value =
    serde_json::from_str(&project_json).map_err(|err| format!("Invalid project.json content: {err}"))?;

  let numbered_scripts = collect_numbered_scripts(&root)?;
  let mut output_lines: Vec<String> = Vec::new();

  for script in &numbered_scripts {
    output_lines.push(format_script_header(&script.meta));
    output_lines.extend(script.lines.clone());
    output_lines.push(String::new());
  }

  if output_lines.is_empty() {
    Ok("// No top-level scripts found in this sb3.".to_string())
  } else {
    Ok(output_lines.join("\n").trim().to_string())
  }
}

fn sb3_to_scratch_text_by_number_raw(sb3_bytes: &[u8], script_number: usize) -> Result<String, String> {
  let project_json = extract_project_json_raw(sb3_bytes)?;
  let root: Value =
    serde_json::from_str(&project_json).map_err(|err| format!("Invalid project.json content: {err}"))?;

  let numbered_scripts = collect_numbered_scripts(&root)?;
  if numbered_scripts.is_empty() {
    return Ok("// No top-level scripts found in this sb3.".to_string());
  }

  let Some(script) = numbered_scripts
    .iter()
    .find(|item| item.meta.number == script_number)
  else {
    return Err(format!(
      "script number {} does not exist (available range: 1..={}).",
      script_number,
      numbered_scripts.len()
    ));
  };

  let mut output_lines: Vec<String> = Vec::new();
  output_lines.push(format_script_header(&script.meta));
  output_lines.extend(script.lines.clone());

  Ok(output_lines.join("\n").trim().to_string())
}

fn sb3_scripts_catalog_json_raw(sb3_bytes: &[u8]) -> Result<String, String> {
  let project_json = extract_project_json_raw(sb3_bytes)?;
  let root: Value =
    serde_json::from_str(&project_json).map_err(|err| format!("Invalid project.json content: {err}"))?;

  let numbered_scripts = collect_numbered_scripts(&root)?;
  let catalog = ScriptsCatalog {
    scripts: numbered_scripts.into_iter().map(|entry| entry.meta).collect(),
  };

  serde_json::to_string(&catalog).map_err(|err| format!("Failed to serialize scripts catalog: {err}"))
}

fn sb3_image_assets_catalog_json_raw(sb3_bytes: &[u8]) -> Result<String, String> {
  let project_json = extract_project_json_raw(sb3_bytes)?;
  let root: Value =
    serde_json::from_str(&project_json).map_err(|err| format!("Invalid project.json content: {err}"))?;

  let assets = collect_image_assets(&root)?;
  let catalog = ImageAssetsCatalog { images: assets };

  serde_json::to_string(&catalog).map_err(|err| format!("Failed to serialize image assets catalog: {err}"))
}

fn sb3_image_bytes_by_number_raw(sb3_bytes: &[u8], image_number: usize) -> Result<Vec<u8>, String> {
  let project_json = extract_project_json_raw(sb3_bytes)?;
  let root: Value =
    serde_json::from_str(&project_json).map_err(|err| format!("Invalid project.json content: {err}"))?;

  let assets = collect_image_assets(&root)?;
  if assets.is_empty() {
    return Err("No supported image assets (png/jpg/jpeg/svg) found in this sb3.".to_string());
  }

  let Some(asset) = assets.iter().find(|item| item.number == image_number) else {
    return Err(format!(
      "image number {} does not exist (available range: 1..={}).",
      image_number,
      assets.len()
    ));
  };

  let bytes = extract_zip_file_bytes_raw(sb3_bytes, &asset.md5ext)?;

  if asset.data_format == "svg" {
    Ok(normalize_svg_bytes_for_typst(bytes))
  } else {
    Ok(bytes)
  }
}

fn sb3_image_bytes_by_md5ext_raw(sb3_bytes: &[u8], md5ext: &str) -> Result<Vec<u8>, String> {
  let bytes = extract_zip_file_bytes_raw(sb3_bytes, md5ext)?;
  if md5ext.to_ascii_lowercase().ends_with(".svg") {
    Ok(normalize_svg_bytes_for_typst(bytes))
  } else {
    Ok(bytes)
  }
}

#[cfg_attr(target_arch = "wasm32", wasm_func)]
pub fn extract_project_json(sb3_bytes: &[u8]) -> Vec<u8> {
  match extract_project_json_raw(sb3_bytes) {
    Ok(json_text) => json_text.into_bytes(),
    Err(err) => err_bytes(err),
  }
}

#[cfg_attr(target_arch = "wasm32", wasm_func)]
pub fn extract_scripts_json(project_json_bytes: &[u8]) -> Vec<u8> {
  let project_json = match std::str::from_utf8(project_json_bytes) {
    Ok(value) => value,
    Err(err) => return err_bytes(format!("project_json argument is not valid UTF-8: {err}")),
  };

  match extract_scripts_json_raw(project_json) {
    Ok(json_text) => json_text.into_bytes(),
    Err(err) => err_bytes(err),
  }
}

#[cfg_attr(target_arch = "wasm32", wasm_func)]
pub fn sb3_to_scratch_text(sb3_bytes: &[u8], lang_bytes: &[u8]) -> Vec<u8> {
  locales::init();
  let lang = std::str::from_utf8(lang_bytes).unwrap_or("en");
  CURRENT_LANG.with(|current| *current.borrow_mut() = lang.to_string());
  match sb3_to_scratch_text_raw(sb3_bytes) {
    Ok(text) => text.into_bytes(),
    Err(err) => err_bytes(err),
  }
}

#[cfg_attr(target_arch = "wasm32", wasm_func)]
pub fn sb3_to_scratch_text_by_number(sb3_bytes: &[u8], script_number_bytes: &[u8], lang_bytes: &[u8]) -> Vec<u8> {
  locales::init();
  let lang = std::str::from_utf8(lang_bytes).unwrap_or("en");
  CURRENT_LANG.with(|current| *current.borrow_mut() = lang.to_string());
  let script_number = match parse_script_number(script_number_bytes) {
    Ok(value) => value,
    Err(err) => return err_bytes(err),
  };

  match sb3_to_scratch_text_by_number_raw(sb3_bytes, script_number) {
    Ok(text) => text.into_bytes(),
    Err(err) => err_bytes(err),
  }
}

#[cfg_attr(target_arch = "wasm32", wasm_func)]
pub fn sb3_scripts_catalog_json(sb3_bytes: &[u8], lang_bytes: &[u8]) -> Vec<u8> {
  locales::init();
  let lang = std::str::from_utf8(lang_bytes).unwrap_or("en");
  CURRENT_LANG.with(|current| *current.borrow_mut() = lang.to_string());
  match sb3_scripts_catalog_json_raw(sb3_bytes) {
    Ok(text) => text.into_bytes(),
    Err(err) => err_bytes(err),
  }
}

#[cfg_attr(target_arch = "wasm32", wasm_func)]
pub fn sb3_image_assets_catalog_json(sb3_bytes: &[u8]) -> Vec<u8> {
  match sb3_image_assets_catalog_json_raw(sb3_bytes) {
    Ok(text) => text.into_bytes(),
    Err(err) => err_bytes(err),
  }
}

#[cfg_attr(target_arch = "wasm32", wasm_func)]
pub fn sb3_image_bytes_by_number(sb3_bytes: &[u8], image_number_bytes: &[u8]) -> Vec<u8> {
  let image_number = match parse_positive_number_arg(image_number_bytes, "image number") {
    Ok(value) => value,
    Err(err) => return err_bytes(err),
  };

  match sb3_image_bytes_by_number_raw(sb3_bytes, image_number) {
    Ok(bytes) => bytes,
    Err(err) => err_bytes(err),
  }
}

#[cfg_attr(target_arch = "wasm32", wasm_func)]
pub fn sb3_image_bytes_by_md5ext(sb3_bytes: &[u8], md5ext_bytes: &[u8]) -> Vec<u8> {
  let md5ext = match parse_non_empty_utf8_arg(md5ext_bytes, "md5ext") {
    Ok(value) => value,
    Err(err) => return err_bytes(err),
  };

  match sb3_image_bytes_by_md5ext_raw(sb3_bytes, &md5ext) {
    Ok(bytes) => bytes,
    Err(err) => err_bytes(err),
  }
}

fn end_keyword(lang: &str) -> &str {
  match lang {
    "de" => "ende",
    "fr" => "fin",
    _ => "end",
  }
}

fn else_keyword(lang: &str) -> &str {
  match lang {
    "de" => "sonst",
    "fr" => "sinon",
    _ => "else",
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  fn object(value: Value) -> Map<String, Value> {
    value.as_object().expect("object").clone()
  }

  #[test]
  fn list_contains_expression_uses_list_dropdown_syntax() {
    let mut blocks = Map::new();
    blocks.insert(
      "contains".to_string(),
      json!({
        "opcode": "data_listcontainsitem",
        "fields": {
          "LIST": ["things", "list-id"]
        },
        "inputs": {
          "ITEM": [1, [10, "needle"]]
        }
      }),
    );

    let mut seen = HashSet::new();
    let rendered = render_expression_by_id(&blocks, "contains", &mut seen);
    assert_eq!(rendered, "<[things v] contains [needle]?>");
  }

  #[test]
  fn math_operator_expression_uses_dropdown_syntax() {
    let mut blocks = Map::new();
    blocks.insert(
      "math".to_string(),
      json!({
        "opcode": "operator_mathop",
        "fields": {
          "OPERATOR": ["sqrt"]
        },
        "inputs": {
          "NUM": [1, [4, "9"]]
        }
      }),
    );

    let mut seen = HashSet::new();
    let rendered = render_expression_by_id(&blocks, "math", &mut seen);
    assert_eq!(rendered, "[sqrt v] of (9)");
  }

  #[test]
  fn data_statement_uses_dropdowns_for_variable_and_list_slots() {
    let set_variable = object(json!({
      "opcode": "data_setvariableto",
      "fields": {
        "VARIABLE": ["score", "var-id"]
      },
      "inputs": {
        "VALUE": [1, [10, "0"]]
      }
    }));
    let mut set_blocks = Map::new();
    set_blocks.insert("set".to_string(), Value::Object(set_variable));
    let mut seen = HashSet::new();
    assert_eq!(
      render_statement(&set_blocks, "set", "", &mut seen),
      vec!["set [score v] to [0]".to_string()]
    );

    let add_list = object(json!({
      "opcode": "data_addtolist",
      "fields": {
        "LIST": ["items", "list-id"]
      },
      "inputs": {
        "ITEM": [1, [10, "thing"]]
      }
    }));
    let mut list_blocks = Map::new();
    list_blocks.insert("add".to_string(), Value::Object(add_list));
    let mut seen = HashSet::new();
    assert_eq!(
      render_statement(&list_blocks, "add", "", &mut seen),
      vec!["add [thing] to [items v]".to_string()]
    );
  }

  #[test]
  fn bundled_example_project_does_not_emit_unsupported_expressions() {
    let project = include_bytes!("../../../examples/Mampf-Matze Lösung.sb3");
    let rendered = sb3_to_scratch_text_raw(project).expect("example sb3 parses");
    assert!(
      !rendered.contains("unsupported:"),
      "unexpected unsupported expression in generated scratchblocks text:\n{rendered}"
    );
  }

  #[test]
  fn all_blocks_project_normalizes_scratch_vm_menu_sentinels() {
    let all_blocks = include_bytes!("../tests/fixtures/all-blocks.sb3");
    let rendered = sb3_to_scratch_text_raw(all_blocks).expect("all-blocks sb3 parses");
    assert!(
      !rendered.contains("[_random_ v]") && !rendered.contains("[_mouse_ v]"),
      "Scratch VM sentinel menu values leaked into scratchblocks text:\n{rendered}"
    );
    assert!(rendered.contains("go to [random position v]"));
    assert!(rendered.contains("point towards [mouse-pointer v]"));
    assert!(rendered.contains("glide (1) secs to [random position v]"));
    assert!(rendered.contains("when [loudness v] > (10)"));
    assert!(rendered.contains("(x position)"));
    assert!(rendered.contains("<mouse down?>"));
    assert!(rendered.contains("(0) + (0)"));
    let catalog = sb3_scripts_catalog_json_raw(all_blocks).expect("all-blocks catalog encodes");
    let parsed: Value = serde_json::from_str(&catalog).expect("catalog json parses");
    let scripts_len = parsed
      .get("scripts")
      .and_then(Value::as_array)
      .map(Vec::len)
      .unwrap_or(0);
    assert!(
      scripts_len >= 110,
      "expected all-blocks catalog to include top-level reporter/boolean blocks, got {scripts_len}"
    );
  }

  #[test]
  fn touching_object_reads_the_menu_block_in_its_input() {
    let project = include_bytes!("../../../examples/Mampf-Matze Lösung.sb3");
    let rendered = sb3_to_scratch_text_raw(project).expect("example sb3 parses");
    assert!(rendered.contains("<touching [Gobo v]?>"), "{rendered}");
    assert!(rendered.contains("<touching [Pacman v]?>"), "{rendered}");
  }

  #[test]
  fn an_import_speaks_one_language() {
    let all_blocks = include_bytes!("../tests/fixtures/all-blocks.sb3");
    let lines = |lang: &[u8]| -> HashSet<String> {
      String::from_utf8(sb3_to_scratch_text(all_blocks, lang)).expect("text").lines()
        .map(|line| line.trim().to_string())
        .filter(|line| line.chars().filter(|c| c.is_alphabetic()).count() > 3 && !line.starts_with("//"))
        // The author named this one, and Scratch has no word for "call".
        .filter(|line| !line.contains("custom block 1"))
        .collect()
    };
    let (english, german) = (lines(b"en"), lines(b"de"));
    let same: Vec<_> = german.intersection(&english).collect();
    assert!(same.is_empty(), "still English: {same:#?}");
    assert!(german.contains("gehe zu [Zufallsposition v]"), "{german:#?}");
  }

  #[test]
  fn an_input_may_contain_a_placeholder() {
    let filled = crate::locales::fill_template("say %1 for %2 seconds", &["[50%2]".into(), "(3)".into()]);
    assert_eq!(filled, "say [50%2] for (3) seconds");
  }

  #[test]
  fn typed_text_keeps_its_spaces() {
    assert_eq!(super::as_text_token("Points: "), "[Points: ]");
    assert_eq!(super::as_text_token("a [b]"), "[a (b)]");
  }

  #[test]
  fn blocks_in_slots_stay_blocks() {
    let blocks = object(json!({
      "say": { "opcode": "looks_say", "fields": {}, "inputs": { "MESSAGE": [3, "join", [10, "Hello!"]] } },
      "join": { "opcode": "operator_join", "fields": {}, "inputs": { "STRING1": [3, [12, "score", "id"], [10, "a"]], "STRING2": [1, [10, "(b)"]] } },
      "wait": { "opcode": "control_wait", "fields": {}, "inputs": { "DURATION": [3, "sum", [5, "1"]] } },
      "sum": { "opcode": "operator_add", "fields": {}, "inputs": { "NUM1": [1, [4, "1"]], "NUM2": [1, [4, "2"]] } },
      "until": { "opcode": "control_wait_until", "fields": {}, "inputs": { "CONDITION": [2, "and"] } },
      "and": { "opcode": "operator_and", "fields": {}, "inputs": { "OPERAND1": [2, "lt"], "OPERAND2": [2, "down"] } },
      "lt": { "opcode": "operator_lt", "fields": {}, "inputs": { "OPERAND1": [3, "sum", [10, ""]], "OPERAND2": [1, [10, "50"]] } },
      "down": { "opcode": "sensing_mousedown", "fields": {}, "inputs": {} },
      "costume": { "opcode": "looks_switchcostumeto", "fields": {}, "inputs": { "COSTUME": [3, [12, "score", "id"], "menu"] } },
    }));
    let line = |id: &str| render_statement(&blocks, id, "", &mut HashSet::new()).join("\n");
    assert_eq!(line("say"), "say (join (score) [(b)])");
    assert_eq!(line("wait"), "wait ((1) + (2)) seconds");
    assert_eq!(line("until"), "wait until <<((1) + (2)) < (50)> and <mouse down?>>");
    assert_eq!(line("costume"), "switch costume to (score)");
  }
}
