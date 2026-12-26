//! Functions of the Open Roberta Lab: definition, parameters, calls.

use nepo_wasm::{debug, model::{BlockSpec, SegmentSpec}, parser};

const SQUARE: &str = r#"Funktion quadrat
  Variable seite : Zahl
  Variable farbe : Farbe
  Schalte LED an farbe
  wenn seite > 100 gib zurück 0
gib zurück Zahl seite × seite

Start
  Zeige Text quadrat(3, #ff0000) + 1
  Zeige Text quadrat(farbe: #ff0000, seite: (2 + 1) × 2)
  blinken()

Funktion blinken
  wenn wahr gib zurück
  Warte ms 500"#;

fn read(code: &str) -> Vec<Vec<BlockSpec>> {
    parser::parse(code, "de", "calliope").unwrap_or_else(|e| panic!("{e}"))
}

fn error(code: &str) -> String {
    parser::parse(code, "de", "calliope").err().expect("an error")
}

fn texts(block: &BlockSpec, row: usize) -> Vec<String> {
    let text = |field: &SegmentSpec| match field {
        SegmentSpec::Text { value, .. } | SegmentSpec::Input { value } | SegmentSpec::Dropdown { value } => Some(value.clone()),
        _ => None,
    };
    block.rows[row].fields.iter().filter_map(text).collect()
}

#[test]
fn a_definition_stands_alone() {
    let scripts = read(SQUARE);
    let first: Vec<_> = scripts.iter().map(|s| (s[0].id.as_str(), s.len())).collect();
    assert_eq!(first, [("robProcedures_defreturn", 1), ("robControls_start", 4), ("robProcedures_defnoreturn", 1)]);
    let square = &scripts[0][0];
    assert_eq!(texts(square, 0), ["quadrat", "mit:"]);
    assert_eq!(square.rows[1].body.len(), 2);
    assert_eq!(square.rows[2].body.len(), 2);
    assert_eq!(texts(square, 3), ["gib zurück", "Zahl"]);
    // No parameters: no mouth for them and no "mit:".
    assert_eq!(scripts[2][0].rows.len(), 2);
    assert_eq!(texts(&scripts[2][0], 0), ["blinken", " "]);
}

#[test]
fn a_call_shows_what_the_definition_declares() {
    let scripts = read(SQUARE);
    let named = scripts[1][2].rows[0].value.as_deref().unwrap();
    assert_eq!(named.id, "robProcedures_callreturn");
    assert_eq!(named.check, ["Number"]);
    assert_eq!(texts(named, 0), ["quadrat"]);
    assert_eq!((texts(named, 1), texts(named, 2)), (vec!["seite".to_string()], vec!["farbe".to_string()]));
    assert_eq!(named.rows[1].value.as_ref().unwrap().id, "math_arithmetic");
    assert_eq!(named.rows[2].check, ["Colour"]);
    let ids = debug::ids(&scripts);
    assert_eq!(ids.iter().filter(|id| *id == "robProcedures_callreturn").count(), 2);
}

#[test]
fn the_early_return_follows_its_function() {
    let scripts = read(SQUARE);
    let leave = |block: &BlockSpec| {
        let row = &block.rows[0].fields;
        row.iter().filter_map(|f| match f { SegmentSpec::InlineValue { check, .. } => Some(check.clone()), _ => None }).collect::<Vec<_>>()
    };
    assert_eq!(leave(&scripts[0][0].rows[2].body[1]), [vec!["Boolean".to_string()], vec!["Number".to_string()]]);
    assert_eq!(leave(&scripts[2][0].rows[1].body[0]), [vec!["Boolean".to_string()]]);
}

#[test]
fn the_result_may_be_indented_and_untyped() {
    let a = read("Funktion a\n  Variable x : Zahl\n  gib zurück \"n\"\nStart\n  Zeige Text a()");
    assert_eq!(a.len(), 2);
    assert_eq!(texts(&a[0][0], 3), ["gib zurück", "Zeichenkette"]);
    // The socket of an argument left out is there, and empty.
    let call = a[1][1].rows[0].value.as_deref().unwrap();
    assert_eq!((call.rows.len(), call.rows[1].value.is_none()), (2, true));
    // A call without its definition keeps what it says itself.
    let lone = read("hopp(hoehe: 3)");
    assert_eq!(texts(&lone[0][0], 1), ["hoehe"]);
    let english = parser::parse("function twice\n  variable x : Number\nreturn x + x", "en", "calliope").unwrap();
    assert_eq!(english[0][0].id, "robProcedures_defreturn");
}

#[test]
fn mistakes_are_named() {
    assert!(error("Funktion a\nStart\n  a(1)").contains("takes 0 value(s)"));
    assert!(error("Funktion a\n  Variable x : Zahl\nStart\n  a(y: 1)").contains("no parameter 'y'"));
    assert!(error("Funktion a\nFunktion a").contains("defined twice"));
    assert!(error("Start\n  gib zurück 3").contains("last line of a function"));
    assert!(error("Funktion a\n  wenn wahr\n    gib zurück 3").contains("last line of a function"));
    assert!(error("Funktion a\n  gib zurück 3\n  Warte ms 5").contains("nothing can follow"));
}
