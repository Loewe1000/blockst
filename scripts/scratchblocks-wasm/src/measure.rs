use crate::geometry::{geometry, Shapes};
use crate::model::{BlockSpec, SegmentSpec};
use std::cell::RefCell;
use std::collections::HashMap;

const LABEL_MARGIN: f32 = 4.447_998;
const LABEL_WORD_SPACING: f32 = 1.333_333;

// Thread-local widths map: when set, text_width() uses these values instead of
// hardcoded Helvetica Neue metrics. Activated by set_widths() / clear_widths().
thread_local! {
    static WIDTHS_ACTIVE: RefCell<bool> = const { RefCell::new(false) };
    static WIDTHS_MAP: RefCell<HashMap<String, f32>> = RefCell::new(HashMap::new());
    static INSET_SCALE: RefCell<f32> = const { RefCell::new(1.0) };
    static RTL: RefCell<bool> = const { RefCell::new(false) };
}

/// Right-to-left layout, set once per document before rendering.
///
/// This is a thread-local rather than a parameter threaded through every
/// call because the renderer is a deep tree of small functions
/// (`render_block` -> `render_segments` -> `render_block` ...) and the flag
/// is a property of the whole document, not of any one block. The plugin is
/// single-threaded WASM, so the cell is effectively a global.
pub fn set_rtl(value: bool) {
    RTL.with(|r| *r.borrow_mut() = value);
}

pub fn clear_rtl() {
    RTL.with(|r| *r.borrow_mut() = false);
}

pub fn is_rtl() -> bool {
    RTL.with(|r| *r.borrow())
}

pub fn set_widths(widths: HashMap<String, f32>) {
    WIDTHS_ACTIVE.with(|a| *a.borrow_mut() = true);
    WIDTHS_MAP.with(|m| *m.borrow_mut() = widths);
}

pub fn clear_widths() {
    WIDTHS_ACTIVE.with(|a| *a.borrow_mut() = false);
    WIDTHS_MAP.with(|m| m.borrow_mut().clear());
}

pub fn set_inset_scale(scale: f32) {
    // Backward compatible:
    // - decimal factor: 0.7 -> 70%
    // - numeric percent: 70 -> 70%
    let normalized = if scale > 8.0 { scale / 100.0 } else { scale };
    let clamped = normalized.clamp(0.01, 6.0);
    INSET_SCALE.with(|s| *s.borrow_mut() = clamped);
}

pub fn clear_inset_scale() {
    INSET_SCALE.with(|s| *s.borrow_mut() = 1.0);
}

pub fn current_inset_scale() -> f32 {
    INSET_SCALE.with(|s| *s.borrow())
}

pub fn s(value: f32) -> f32 {
    value * current_inset_scale()
}

pub fn inset(base: f32, min: f32) -> f32 {
    (base * current_inset_scale()).max(min)
}

fn v(base_child_h: f32, base_padding: f32) -> f32 {
    base_child_h + (base_padding * current_inset_scale())
}

/// How far a C-block's body is indented. Scratch indents by a fixed amount
/// scaled with the header; Blockly widens the arm to fit its mouth label
/// ("mache"), so a labelled mouth is indented by the label plus padding.
pub fn mouth_indent(block: &BlockSpec, base: f32) -> f32 {
    match block.mouth.as_deref() {
        Some(label) if !label.is_empty() => base.max(text_width(label) + 2.0 * inset(8.0, 6.0)),
        _ => base,
    }
}

pub fn input_box_height(_input: &str) -> f32 {
    let g = geometry();
    inset(g.field_height, g.field_height_min)
}

fn is_label(segment: &SegmentSpec) -> bool {
    matches!(segment, SegmentSpec::Text { .. })
}

fn is_icon(segment: &SegmentSpec) -> bool {
    matches!(segment, SegmentSpec::Icon { .. })
}

fn is_dropdown(segment: &SegmentSpec) -> bool {
    matches!(segment, SegmentSpec::Input { input, .. } if input == "dropdown" || input == "dropdown-field")
}

fn is_boolean(segment: &SegmentSpec) -> bool {
    matches!(segment, SegmentSpec::Input { input, .. } if input == "boolean")
}

fn is_round(segment: &SegmentSpec) -> bool {
    matches!(segment, SegmentSpec::Input { input, .. } if input == "number" || input == "string" || input == "color" || input == "dropdown")
        || matches!(segment, SegmentSpec::Block { block } if matches!(block.shape.as_str(), "reporter"))
}

fn horizontal_padding(block: &BlockSpec, segment: &SegmentSpec) -> f32 {
    if block.shape == "reporter" {
        if is_icon(segment) {
            inset(16.0, 12.0)
        } else if is_round(segment) {
            inset(4.0, 3.0)
        } else if is_label(segment) || is_dropdown(segment) || is_boolean(segment) {
            inset(12.0, 8.0)
        } else if is_round(segment) {
            inset(4.0, 3.0)
        } else {
            inset(8.0, 6.0)
        }
    } else if block.shape == "boolean" {
        if is_icon(segment) {
            inset(24.0, 16.0)
        } else if is_label(segment) || is_dropdown(segment) || is_round(segment) {
            inset(20.0, 12.0)
        } else if matches!(segment, SegmentSpec::Block { block } if block.shape == "reporter") {
            inset(20.0, 12.0)
        } else if matches!(segment, SegmentSpec::Block { block } if block.shape == "reporter") {
            inset(24.0, 16.0)
        } else if is_round(segment) {
            inset(20.0, 12.0)
        } else if is_boolean(segment) {
            inset(8.0, 6.0)
        } else {
            inset(8.0, 6.0)
        }
    } else {
        inset(8.0, 6.0)
    }
}

fn margin_between(a: &SegmentSpec, b: &SegmentSpec) -> f32 {
    if is_label(a) && is_label(b) {
        LABEL_MARGIN
    } else {
        inset(8.0, 6.0)
    }
}

fn icon_base_width(name: &str) -> f32 {
    match name {
        "greenFlag" | "green-flag" | "flag" => 20.0,
        "turnLeft" | "turn-left" | "arrow-left" => 24.0,
        "turnRight" | "turn-right" | "arrow-right" => 24.0,
        "loopArrow" | "loop-arrow" => 24.0,
        _ => 20.0,
    }
}

fn icon_base_height(name: &str) -> f32 {
    match name {
        "greenFlag" | "green-flag" | "flag" => 21.0,
        "turnLeft" | "turn-left" | "arrow-left" => 24.0,
        "turnRight" | "turn-right" | "arrow-right" => 24.0,
        "loopArrow" | "loop-arrow" => 24.0,
        _ => 20.0,
    }
}

fn icon_scale(name: &str) -> f32 {
    let base_h = icon_base_height(name);
    let min_h = match name {
        "greenFlag" | "green-flag" | "flag" => 16.0,
        "turnLeft" | "turn-left" | "arrow-left" => 18.0,
        "turnRight" | "turn-right" | "arrow-right" => 18.0,
        "loopArrow" | "loop-arrow" => 18.0,
        _ => 15.0,
    };
    (inset(base_h, min_h) / base_h).clamp(0.5, 1.0)
}

fn icon_width(name: &str) -> f32 {
    icon_base_width(name) * icon_scale(name)
}

pub fn text_width(text: &str) -> f32 {
    // Use measured widths from Typst if available
    if WIDTHS_ACTIVE.with(|a| *a.borrow()) {
        if let Some(w) = WIDTHS_MAP.with(|m| m.borrow().get(text).copied()) {
            return w;
        }
    }

    // Fall back to hardcoded Helvetica Neue metrics
    let mut width = 0.0;
    let mut spaces = 0u32;
    for ch in text.chars() {
        width += match ch {
            'i' | 'l' | 'I' | '|' | '!' | '.' | ',' | ':' | ';' => 4.5,
            'f' | 'j' | 't' => 5.4,
            'r' => 5.6,
            'm' | 'w' => 14.5,
            'M' | 'W' => 14.8,
            ' ' => {
                spaces += 1;
                4.447_998
            }
            _ if ch.is_ascii_digit() => 8.9,
            _ if ch.is_ascii_uppercase() => 10.5,
            _ => 8.8,
        };
    }
    // Keep measurement consistent with SVG label CSS (word-spacing: 1pt)
    width += (spaces as f32) * LABEL_WORD_SPACING;
    width
}

pub fn segment_width(segment: &SegmentSpec) -> f32 {
    match segment {
        SegmentSpec::Text { value } => text_width(value),
        SegmentSpec::Icon { name } => icon_width(name),
        SegmentSpec::Input { input, value, nested, .. } => {
            if let Some(block) = nested {
                return block_size(block).0;
            }
            match input.as_str() {
                "boolean" => inset(48.0, 34.0),
                "color" => inset(40.0, 28.0),
                "dropdown" | "dropdown-field" => {
                    // Keep a guaranteed gap between dropdown text and arrow.
                    let text_pad = inset(11.0, 7.0);
                    let arrow_w = 12.0;
                    let arrow_right = inset(12.0, 8.0);
                    let min_gap = inset(7.0, 4.0);
                    text_width(value) + text_pad + arrow_w + arrow_right + min_gap
                }
                _ => {
                    let side_pad = inset(22.0, 14.0);
                    let min_w = inset(geometry().value_min_width, geometry().value_min_width_min);
                    (text_width(value) + side_pad).max(min_w)
                }
            }
        }
        SegmentSpec::Block { block } => block_size(block).0,
    }
}

pub(crate) fn line_metrics(block: &BlockSpec) -> (f32, f32, f32, f32) {
    let segments = &block.segments;
    let mut width = 0.0;
    let mut previous: Option<&SegmentSpec> = None;
    let is_notch_block = matches!(block.shape.as_str(), "stack" | "c-block" | "c-block cap" | "hat" | "define-hat" | "cap");
    let mut first_non_label_aligned = false;

    for segment in segments {
        if let Some(prev) = previous {
            width += margin_between(prev, segment);
        }

        // Scratchblocks notch alignment: align the first non-label, non-icon
        // input so its left edge clears the notch area (right of notch is ~48px).
        // cmw = 48 - horizontal_padding(block, first_segment)
        if is_notch_block && !first_non_label_aligned && !is_label(segment) && !is_icon(segment) {
            if let Some(first) = segments.first() {
                let cmw = geometry().notch_end - horizontal_padding(block, first);
                if width < cmw {
                    width = cmw;
                }
            }
            first_non_label_aligned = true;
        }

        width += segment_width(segment);
        previous = Some(segment);
    }

    let pad_left = segments.first().map(|segment| horizontal_padding(block, segment)).unwrap_or(0.0);
    let pad_right = segments.last().map(|segment| horizontal_padding(block, segment)).unwrap_or(0.0);
    (width + pad_left + pad_right, width, pad_left, pad_right)
}

pub fn c_block_inner_width(block: &BlockSpec) -> f32 {
    let (header_inner, _, _, _) = line_metrics(block);
    // Keep c-shapes readable, but avoid a large fixed minimum that leaves
    // too much empty header area for short labels like "répéter (12) fois".
    header_inner.max(inset(geometry().mouth_min_width, geometry().mouth_min_width_min))
}

/// Returns the maximum height of any nested block/input segment within a block's segments.
/// Used to expand the outer block height when it contains tall nested blocks.
pub fn max_nested_height(block: &BlockSpec) -> f32 {
    let mut max_h: f32 = 0.0;
    for seg in &block.segments {
        let h = match seg {
            SegmentSpec::Block { block } => block_size(block).1,
            SegmentSpec::Input { nested: Some(b), .. } => block_size(b).1,
            SegmentSpec::Input { input, nested: None, .. } => input_box_height(input),
            _ => 0.0,
        };
        if h > max_h {
            max_h = h;
        }
    }
    max_h
}

pub fn block_size(block: &BlockSpec) -> (f32, f32) {
    if geometry().shapes == Shapes::Blockly {
        return crate::blockly::extent(block);
    }
    match block.shape.as_str() {
        "reporter" => {
            let (inner, _, _, _) = line_metrics(block);
            let nested_h = max_nested_height(block);
            let g = geometry();
            let height = if nested_h > g.field_height_min {
                nested_h + inset(8.0, 6.0)
            } else {
                inset(g.field_height, g.field_height_min)
            };
            let min_w = inset(g.value_min_width, g.value_min_width_min).max(height + inset(8.0, 6.0));
            (inner.max(min_w), height)
        }
        "boolean" => {
            let (inner, _, _, _) = line_metrics(block);
            let nested_h = max_nested_height(block);
            let g = geometry();
            let height = if nested_h > g.field_height_min {
                nested_h + inset(8.0, 6.0)
            } else {
                inset(g.field_height, g.field_height_min)
            };
            let min_w = inset(g.value_min_width, g.value_min_width_min).max(height + inset(8.0, 6.0));
            (inner.max(min_w), height)
        }
        "c-block" | "c-block cap" => c_block_size(block),
        "hat" => {
            let (inner, _, _, _) = line_metrics(block);
            let width = inner.max(s(100.0));
            let nested_h = max_nested_height(block);
            let g = geometry();
            let height = if nested_h > g.content_height {
                v(g.content_height, g.hat_padding) + (nested_h - g.content_height)
            } else {
                v(g.content_height, g.hat_padding)
            };
            (width, height)
        }
        "define-hat" => {
            // Layout: pad_left(8) + define-label(w) + gap(8) + remaining... + pad_right(8)
            // Use the first text segment as localized define label (e.g. "Definiere").
            let (define_w, start_idx) = match block.segments.first() {
                Some(SegmentSpec::Text { value }) => (text_width(value), 1usize),
                _ => (text_width("define"), 0usize),
            };

            // Measure the inner shape exactly like render_define_hat uses it
            // to avoid width drift and excessive right-side slack.
            let remaining_segments: Vec<SegmentSpec> = block.segments[start_idx..].to_vec();
            let inner_w = if remaining_segments.is_empty() {
                100.0
            } else {
                let temp = BlockSpec {
                    shape: "stack".to_string(),
                    category: "custom-arg".to_string(),
                    line_number: None,
                    source_line: None,
                    segments: remaining_segments,
                    body: vec![],
                    else_ifs: Vec::new(),
                    else_body: vec![],
                    else_segments: vec![],
                mouth: None,
                slots: Vec::new(),
                inline: None,
                icon: None,
                };
                block_size(&temp).0.max(100.0)
            };
            // Outer width = pad(8) + define + gap + inner_content + pad(8)
            let define_gap: f32 = s(8.0);
            let width = (s(8.0) + define_w + define_gap + inner_w + s(8.0)).max(s(100.0));
            let nested_h = max_nested_height(block);
            let ch = geometry().content_height;
            let base_h: f32 = v(ch, 52.0);
            let height = if nested_h > ch { base_h + (nested_h - ch) } else { base_h };
            (width, height)
        }
        "cap" => {
            let (inner, _, _, _) = line_metrics(block);
            let width = inner.max(s(64.0));
            let nested_h = max_nested_height(block);
            let g = geometry();
            let height = if nested_h > g.content_height { nested_h + s(8.0) } else { v(g.content_height, g.cap_padding) };
            (width, height)
        }
        _ => {
            let (inner, _, _, _) = line_metrics(block);
            let nested_h = max_nested_height(block);
            let g = geometry();
            let height = if nested_h > g.content_height { nested_h + s(g.stack_padding) } else { v(g.content_height, g.stack_padding) };
            
            // Pen blocks have an extra space for the pen icon on the left
            let pen_extra = if block.category == "pen" && !block.segments.is_empty() {
                inset(32.0, 20.0) // 24.0 (icon size) + 8.0, but keep a readable minimum at small inset
            } else {
                0.0
            };
            
            let width = (inner + pen_extra).max(s(64.0));
            (width, height)
        }
    }
}

pub fn script_size_with_inside(blocks: &[BlockSpec], inside: bool) -> (f32, f32) {
    if geometry().shapes == Shapes::Blockly {
        return crate::blockly::stack_size(blocks);
    }
    let mut width: f32 = 0.0;
    let mut y: f32 = 1.0;
    for block in blocks {
        let (w, h) = block_size(block);
        width = width.max(w);
        y += h;
    }
    let mut height = y + 1.0;
    if !inside {
        if let Some(last) = blocks.last() {
            let has_puzzle = matches!(last.shape.as_str(), "stack" | "c-block" | "hat" | "define-hat");
            if has_puzzle {
                height += 8.0;
            }
        }
    }
    (width, height.max(1.0))
}

pub fn c_block_size(block: &BlockSpec) -> (f32, f32) {
    let inner_width = c_block_inner_width(block);
    let (body_w, body_h) = script_size_with_inside(&block.body, true);
    let script_width = body_w.max(1.0);
    let body_indent = mouth_indent(block, inset(geometry().body_indent, 10.0));
    let width = inner_width.max(body_indent + script_width);

    let has_else = !block.else_body.is_empty() || !block.else_segments.is_empty();

    // Dynamic header height: expand when header contains tall nested blocks
    let header_nested_h = max_nested_height(block);
    let header_base = inset(geometry().row_height, geometry().row_height_min);
    let ch = geometry().content_height;
    let header_h = if header_nested_h > ch { header_base + (header_nested_h - ch) } else { header_base };

    let script_line_height = (body_h + s(3.0)).max(29.0) - s(2.0);
    let tail_line_height = inset(40.0, 30.0) - inset(11.0, 8.0);

    if !has_else {
        let height = header_h + script_line_height + tail_line_height;
        (width, height)
    } else {
        let (else_w, else_h) = script_size_with_inside(&block.else_body, true);
        let width = width.max(body_indent + else_w.max(1.0));
        let else_script_line_height = (else_h + s(3.0)).max(29.0) - s(2.0);
        let height = header_h + script_line_height + tail_line_height + else_script_line_height + tail_line_height;
        (width, height)
    }
}

/// `textLength`/`lengthAdjust` for a `<text>`: the width the layout used.
/// A viewer whose font differs from the measured one — a browser without
/// Helvetica Neue, or a manual built where Typst had to fall back — then fits
/// the label into its block instead of running past it.
pub fn fit(text: &str) -> String {
    let w = text_width(text);
    if text.trim().is_empty() || w <= 0.0 {
        return String::new();
    }
    format!(" textLength=\"{}\" lengthAdjust=\"spacingAndGlyphs\"", w)
}

/// Tail height, "plus" and "minus" of a C-block's arms. The layout
/// (`c_block_size`), the renderer and the outline (`svg::mouth_path`) all
/// have to use these same values, or the outline drifts away from the
/// blocks it surrounds. They depend on the inset scale only, never on the
/// header height: a taller header (a nested predicate) must not stretch
/// the arms below it.
pub fn c_arm_metrics() -> (f32, f32, f32) {
    (inset(40.0, 30.0) - inset(11.0, 8.0), s(3.0), s(2.0))
}
