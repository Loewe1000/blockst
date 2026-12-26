mod blockly;
mod blockly_modern;
mod blockly_zelos;
mod geometry;
mod measure;
mod model;
mod generated;
mod makecode_project;
mod parser;
mod protocol;
mod render;
mod palette;
mod svg;

use model::DocumentSpec;
pub use parser::{parse_request_json, render_request_json, extract_texts_json};
use protocol::{read_args, send_error, send_string};
use render::render_document;

#[no_mangle]
pub extern "C" fn render_json(json_len: u32) -> i32 {
    let input = read_args(json_len as usize);
    let input = match std::str::from_utf8(&input) {
        Ok(text) => text,
        Err(_) => return send_error("scratchblocks-wasm: render_json expected UTF-8 bytes."),
    };

    let document: DocumentSpec = match serde_json::from_str(input) {
        Ok(document) => document,
        Err(err) => return send_error(format!("scratchblocks-wasm: invalid JSON input: {err}")),
    };

    send_string(render_document(&document))
}

/// A saved MakeCode project and `{"language": …, "target": …}`, answered with
/// its scripts in Blockst's notation.
#[no_mangle]
pub extern "C" fn read_makecode(options_len: u32, file_len: u32) -> i32 {
    let input = read_args((options_len + file_len) as usize);
    let (options, file) = input.split_at(options_len as usize);
    match makecode_project::read(options, file) {
        Ok(result) => send_string(result),
        Err(err) => send_error(format!("scratchblocks-wasm: {err}")),
    }
}

#[no_mangle]
pub extern "C" fn parse_json(json_len: u32) -> i32 {
    let input = read_args(json_len as usize);
    let input = match std::str::from_utf8(&input) {
        Ok(text) => text,
        Err(_) => return send_error("scratchblocks-wasm: parse_json expected UTF-8 bytes."),
    };

    match parse_request_json(input) {
        Ok(result) => send_string(result),
        Err(err) => send_error(err),
    }
}

#[no_mangle]
pub extern "C" fn render_code_json(json_len: u32) -> i32 {
    let input = read_args(json_len as usize);
    let input = match std::str::from_utf8(&input) {
        Ok(text) => text,
        Err(_) => return send_error("scratchblocks-wasm: render_code_json expected UTF-8 bytes."),
    };

    match render_request_json(input) {
        Ok(result) => send_string(result),
        Err(err) => send_error(err),
    }
}

#[no_mangle]
pub extern "C" fn extract_texts(json_len: u32) -> i32 {
    let input = read_args(json_len as usize);
    let input = match std::str::from_utf8(&input) {
        Ok(text) => text,
        Err(_) => return send_error("scratchblocks-wasm: extract_texts expected UTF-8 bytes."),
    };

    match extract_texts_json(input) {
        Ok(result) => send_string(result),
        Err(err) => send_error(err),
    }
}
