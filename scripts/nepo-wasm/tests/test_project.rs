//! Programs exported from the Open Roberta Lab, read into the notation.

use nepo_wasm::{parser, project};

fn scripts(file: &str, language: &str) -> Vec<String> {
    project::read_xml(file.as_bytes(), language, "").unwrap().scripts
}

const PUNKTE: &str = include_str!("fixtures/punkte.xml");

#[test]
fn an_export_becomes_its_text() {
    let project = project::read_xml(PUNKTE.as_bytes(), "de", "").unwrap();
    assert_eq!(project.platform, "calliope");
    assert_eq!(project.unknown, ["mbedActions_motor_on"]);
    assert_eq!(project.scripts.len(), 2, "the robot configuration is no script");
    assert_eq!(project.scripts[0], r#"Start
  Variable Punkte : Zahl ← 0
  Wiederhole unendlich oft
    wenn (Taste B gedrückt?)
      Zeige Bild (kleines Herz)
    sonst wenn ((Rest von Punkte ÷ 3) ≥ (-1))
      Spiele Viertelnote A#4
      Unbekannter Block "mbedActions_motor_on"
    sonst
      Zeige Text "siehe https://x.de""#);
    assert_eq!(project.scripts[1], "(Quadratwurzel 9) × ()");
}

#[test]
fn the_text_draws_the_same_blocks() {
    for language in ["de", "en"] {
        for script in scripts(PUNKTE, language) {
            let parsed = parser::parse(&script, language, "calliope").unwrap();
            assert!(!nepo_wasm::debug::ids(&parsed).is_empty());
        }
    }
    let ids = nepo_wasm::debug::ids(&parser::parse(&scripts(PUNKTE, "de")[1], "de", "calliope").unwrap());
    assert_eq!(ids, ["math_arithmetic", "math_single", "math_number"]);
}

#[test]
fn a_function_comes_with_its_calls() {
    let file = r#"<block_set xmlns="http://de.fhg.iais.roberta.blockly" robottype="calliope" xmlversion="3.1">
      <instance x="1" y="1">
        <block type="robControls_start"/>
        <block type="robProcedures_callnoreturn"><mutation name="melde"/></block>
        <block type="mbedActions_display_text"><field name="TYPE">TEXT</field><value name="OUT">
          <block type="robProcedures_callreturn"><mutation name="plus" output_type="Number"><arg name="x" type="Number"/><arg name="y" type="Number"/></mutation>
            <value name="ARG1"><block type="math_number"><field name="NUM">-4</field></block></value></block>
        </value></block>
      </instance>
      <instance x="1" y="9">
        <block type="robProcedures_defreturn"><mutation declare="true" return_type="Number"/><field name="NAME">plus</field><field name="TYPE">Number</field>
          <repetitions>
            <statement name="ST">
              <block type="robLocalVariables_declare"><field name="VAR">x</field><field name="TYPE">Number</field></block>
              <block type="robLocalVariables_declare"><field name="VAR">y</field><field name="TYPE">Number</field></block>
            </statement>
            <value name="RETURN"><block type="variables_get"><field name="VAR">x</field></block></value>
          </repetitions></block>
      </instance>
      <instance x="1" y="19">
        <block type="robProcedures_defnoreturn"><mutation declare="false"/><field name="NAME">melde</field>
          <statement name="STACK"><block type="robProcedures_ifreturn"><mutation value="0"/></block></statement></block>
      </instance>
    </block_set>"#;
    let project = project::read_xml(file.as_bytes(), "de", "").unwrap();
    assert_eq!(project.scripts, [
        "Start\n  melde()\n  Zeige Text plus(x: (), y: (-4))",
        "Funktion plus\n  Variable x : Zahl\n  Variable y : Zahl\ngib zurück Zahl x",
        "Funktion melde\n  wenn () gib zurück",
    ]);
    let parsed = parser::parse(&project.scripts.join("\n"), "de", "calliope").unwrap();
    assert_eq!(parsed.len(), 3);
}

#[test]
fn another_robot_is_named() {
    let ev3 = PUNKTE.replace("\"calliope\"", "\"ev3lejosv1\"");
    assert!(project::read_xml(ev3.as_bytes(), "de", "").err().unwrap().contains("ev3lejosv1"));
    assert_eq!(project::read_xml(ev3.as_bytes(), "de", "microbit").unwrap().platform, "microbit");
    assert!(project::read_xml(b"hello", "de", "").err().unwrap().contains("not an Open Roberta program"));
    assert!(project::read_xml(b"<xml/>", "de", "").err().unwrap().contains("not an Open Roberta program"));
}

#[test]
fn a_word_stays_a_variable() {
    // Menu entries that could as well be names.
    for name in ["Quadrat", "single", "ja", "Kuh", "lnx"] {
        let script = parser::parse(&format!("Zeige Text {name}"), "de", "calliope").unwrap();
        assert_eq!(nepo_wasm::debug::ids(&script)[1], "variables_get", "{name}");
    }
}

#[test]
fn deep_brackets_are_read_at_once() {
    let deep = (0..12).fold("1".to_string(), |inner, _| format!("({inner} + 1)"));
    let started = std::time::Instant::now();
    parser::parse(&format!("Zeige Text {deep}"), "de", "calliope").unwrap();
    assert!(started.elapsed().as_secs() < 5);
}

/// Every file of a folder of programs has to come back block for block:
/// BLOCKST_NEPO_CORPUS=/path cargo test --test test_project corpus -- --nocapture
#[test]
fn corpus() {
    let Ok(folder) = std::env::var("BLOCKST_NEPO_CORPUS") else { return };
    let (mut files, mut lines, mut wrong, mut unknown) = (0, 0, Vec::new(), std::collections::BTreeMap::<String, usize>::new());
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for language in ["de", "en"] {
            let project = match project::read_xml(text.as_bytes(), language, "calliope") {
                Ok(project) => project,
                Err(e) => { if language == "de" { println!("{name}: {e}"); } continue; }
            };
            files += 1;
            for id in &project.unknown { *unknown.entry(id.clone()).or_default() += 1; }
            let mut found = Vec::new();
            for script in &project.scripts {
                lines += script.lines().count();
                for line in script.lines() {
                    let line = line.trim_start();
                    if line == "sonst" || line == "else" || line.starts_with("sonst ") || line.starts_with("else ") { continue; }
                    // Means something at the end of a function only.
                    if line.starts_with("gib zurück") || line.starts_with("return") { continue; }
                    if let Err(e) = parser::parse(line, language, "calliope") {
                        wrong.push(format!("{language} {name}: {}", e.chars().take(200).collect::<String>()));
                    }
                }
                match parser::parse(script, language, "calliope") {
                    Ok(parsed) => found.extend(nepo_wasm::debug::ids(&parsed)),
                    Err(e) => wrong.push(format!("{language} {name}: {}\n{script}", e.chars().take(200).collect::<String>())),
                }
            }
            // An if becomes an if-else once its else turns up.
            let sorted = |mut ids: Vec<String>| {
                ids.iter_mut().filter(|id| *id == "robControls_ifElse").for_each(|id| *id = "robControls_if".into());
                ids.sort();
                ids
            };
            let (written, found) = (sorted(project.written), sorted(found));
            if written != found {
                let count = |all: &[String], id: &String| all.iter().filter(|x| *x == id).count();
                let mut ids: Vec<_> = written.iter().chain(&found).collect();
                ids.sort();
                ids.dedup();
                let differ: Vec<_> = ids.into_iter().filter(|id| count(&written, id) != count(&found, id)).map(|id| format!("{id} {}→{}", count(&written, id), count(&found, id))).collect();
                wrong.push(format!("{language} {name}: {differ:?}"));
            }
        }
    }
    println!("{files} files, {lines} lines, {} wrong", wrong.len());
    let mut unknown: Vec<_> = unknown.into_iter().collect();
    unknown.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("not in the catalog: {unknown:?}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
