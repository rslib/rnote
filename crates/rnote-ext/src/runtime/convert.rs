//! Reads the values that a script returns, with limits, and tells what is wrong in them.

use rnote_client::script::{CanvasShape, ExtError, UiNode};
use rnote_core::CustomBlockOutput;
use rquickjs::{ArrayBuffer, CatchResultExt, Ctx, Filter, Object, TypedArray, Value};
use serde::de::DeserializeOwned;
use serde_json::Value as JsonValue;

use super::{format_js_error, js_to_json};

const MAX_BLOCK_TEXT_BYTES: usize = 32 * 1024;
const MAX_BLOCK_LIST_ITEMS: usize = 200;
const MAX_BLOCK_LIST_ITEM_BYTES: usize = 512;
const MAX_BLOCK_KV_PAIRS: usize = 100;
const MAX_BLOCK_KV_KEY_BYTES: usize = 128;
const MAX_BLOCK_KV_VALUE_BYTES: usize = 512;
const MAX_BLOCK_TABLE_COLS: usize = 16;
const MAX_BLOCK_TABLE_ROWS: usize = 200;
const MAX_BLOCK_TABLE_CELL_BYTES: usize = 256;
const MAX_BLOCK_TABLE_LINK_BYTES: usize = 512;
const MAX_UI_DEPTH: usize = 12;
const MAX_UI_NODES: usize = 512;
const MAX_CANVAS_SHAPES: usize = 2048;
const MAX_CANVAS_DIM: u32 = 512;
const MAX_INPUT_ID_BYTES: usize = 128;
const MAX_INPUT_VALUE_BYTES: usize = 4096;
const MAX_INPUT_PLACEHOLDER_BYTES: usize = 256;
const MAX_INPUT_ACTION_BYTES: usize = 128;

pub(super) fn truncate_utf8(mut s: String, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s
}

// Avoid rquickjs Array::len(), which panics when length > i32::MAX.
fn js_array_len<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    cap: usize,
    what: &str,
) -> Result<usize, ExtError> {
    let len_val: Value = obj
        .get("length")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if let Some(n) = len_val.as_int() {
        if n < 0 {
            return Err(ExtError::Output(format!("{what} has negative length")));
        }
        return Ok((n as usize).min(cap));
    }
    if let Some(f) = len_val.as_float()
        && f.is_finite()
        && f >= 0.0
    {
        return Ok(f.min(cap as f64) as usize);
    }
    Err(ExtError::Output(format!("{what} has invalid array length")))
}

fn js_scalar_string<'js>(val: Value<'js>, what: &str) -> Result<String, ExtError> {
    if val.is_null() || val.is_undefined() {
        return Ok(String::new());
    }
    if let Some(s) = val.as_string() {
        return s.to_string().map_err(|e| ExtError::Output(e.to_string()));
    }
    if let Some(b) = val.as_bool() {
        return Ok(b.to_string());
    }
    if let Some(n) = val.as_int() {
        return Ok(n.to_string());
    }
    if let Some(f) = val.as_float() {
        return Ok(f.to_string());
    }
    Err(ExtError::Output(format!("{what} must be a scalar value")))
}

fn expect_plain_object<'js>(val: Value<'js>, what: &str) -> Result<Object<'js>, ExtError> {
    if val.is_array() {
        return Err(ExtError::Output(format!("{what} must be a plain object")));
    }
    val.into_object()
        .ok_or_else(|| ExtError::Output(format!("{what} must be a string or object")))
}

fn parse_string_list<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    what: &str,
) -> Result<Vec<String>, ExtError> {
    let items_val: Value = obj
        .get("items")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let arr = items_val
        .into_array()
        .ok_or_else(|| ExtError::Output(format!("{what} list output requires items array")))?;
    let count = js_array_len(
        ctx,
        arr.as_object(),
        MAX_BLOCK_LIST_ITEMS,
        &format!("{what}.items"),
    )?;
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        let item_val: Value = arr.get(i).catch(ctx).map_err(|e| format_js_error(ctx, e))?;
        let s = js_scalar_string(item_val, &format!("{what}.items[{i}]"))?;
        items.push(truncate_utf8(s, MAX_BLOCK_LIST_ITEM_BYTES));
    }
    Ok(items)
}

fn parse_kv_pair_array<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    what: &str,
) -> Result<Vec<(String, String)>, ExtError> {
    let arr = val
        .into_array()
        .ok_or_else(|| ExtError::Output(format!("{what} must be an array")))?;
    let count = js_array_len(ctx, arr.as_object(), MAX_BLOCK_KV_PAIRS, what)?;
    let mut pairs = Vec::with_capacity(count);
    for i in 0..count {
        let pair_val: Value = arr.get(i).catch(ctx).map_err(|e| format_js_error(ctx, e))?;
        let pair = pair_val
            .into_array()
            .ok_or_else(|| ExtError::Output(format!("{what}[{i}] must be a [key, value] array")))?;
        let pair_obj = pair.as_object();
        if js_array_len(ctx, pair_obj, 3, &format!("{what}[{i}]"))? != 2 {
            return Err(ExtError::Output(format!(
                "{what}[{i}] must have 2 elements"
            )));
        }
        let k_val: Value = pair_obj
            .get(0)
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let v_val: Value = pair_obj
            .get(1)
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let k = js_scalar_string(k_val, &format!("{what}[{i}][0]"))?;
        let v = js_scalar_string(v_val, &format!("{what}[{i}][1]"))?;
        pairs.push((
            truncate_utf8(k, MAX_BLOCK_KV_KEY_BYTES),
            truncate_utf8(v, MAX_BLOCK_KV_VALUE_BYTES),
        ));
    }
    Ok(pairs)
}

fn parse_kv_record<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    what: &str,
) -> Result<Vec<(String, String)>, ExtError> {
    let entries = expect_plain_object(val, what)?;
    let keys: Vec<String> = entries
        .own_keys::<String>(Filter::new().string())
        .take(MAX_BLOCK_KV_PAIRS)
        .collect::<Result<Vec<_>, _>>()
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let mut pairs = Vec::with_capacity(keys.len());
    for key in keys {
        let v_val: Value = entries
            .get(key.as_str())
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let v = js_scalar_string(v_val, &format!("{what}[\"{key}\"]"))?;
        pairs.push((
            truncate_utf8(key, MAX_BLOCK_KV_KEY_BYTES),
            truncate_utf8(v, MAX_BLOCK_KV_VALUE_BYTES),
        ));
    }
    Ok(pairs)
}

struct ParsedTable {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    links: Vec<Option<String>>,
}

fn parse_table<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    what: &str,
) -> Result<ParsedTable, ExtError> {
    let cols_val: Value = obj
        .get("columns")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let cols_arr = cols_val
        .into_array()
        .ok_or_else(|| ExtError::Output(format!("{what} table output requires columns array")))?;
    let col_count = js_array_len(
        ctx,
        cols_arr.as_object(),
        MAX_BLOCK_TABLE_COLS,
        &format!("{what}.columns"),
    )?;
    let mut columns = Vec::with_capacity(col_count);
    for i in 0..col_count {
        let c_val: Value = cols_arr
            .get(i)
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let s = js_scalar_string(c_val, &format!("{what}.columns[{i}]"))?;
        columns.push(truncate_utf8(s, MAX_BLOCK_TABLE_CELL_BYTES));
    }

    let rows_val: Value = obj
        .get("rows")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let rows_arr = rows_val
        .into_array()
        .ok_or_else(|| ExtError::Output(format!("{what} table output requires rows array")))?;
    let row_count = js_array_len(
        ctx,
        rows_arr.as_object(),
        MAX_BLOCK_TABLE_ROWS,
        &format!("{what}.rows"),
    )?;
    let mut rows = Vec::with_capacity(row_count);
    for r in 0..row_count {
        let row_val: Value = rows_arr
            .get(r)
            .catch(ctx)
            .map_err(|e| format_js_error(ctx, e))?;
        let row_arr = row_val
            .into_array()
            .ok_or_else(|| ExtError::Output(format!("{what}.rows[{r}] must be an array")))?;
        let present = js_array_len(
            ctx,
            row_arr.as_object(),
            col_count,
            &format!("{what}.rows[{r}]"),
        )?;
        let mut cells = Vec::with_capacity(col_count);
        for c in 0..present {
            let cell_val: Value = row_arr
                .get(c)
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let s = js_scalar_string(cell_val, &format!("{what}.rows[{r}][{c}]"))?;
            cells.push(truncate_utf8(s, MAX_BLOCK_TABLE_CELL_BYTES));
        }
        cells.resize(col_count, String::new());
        rows.push(cells);
    }

    let links_val: Value = obj
        .get("links")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let mut links = Vec::with_capacity(row_count);
    if !links_val.is_undefined() && !links_val.is_null() {
        let links_arr = links_val
            .into_array()
            .ok_or_else(|| ExtError::Output(format!("{what}.links must be an array")))?;
        let present = js_array_len(
            ctx,
            links_arr.as_object(),
            row_count,
            &format!("{what}.links"),
        )?;
        for r in 0..present {
            let l_val: Value = links_arr
                .get(r)
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            if l_val.is_null() || l_val.is_undefined() {
                links.push(None);
            } else if let Some(s) = l_val.as_string() {
                let s = s.to_string().map_err(|e| ExtError::Output(e.to_string()))?;
                links.push(Some(truncate_utf8(s, MAX_BLOCK_TABLE_LINK_BYTES)));
            } else {
                return Err(ExtError::Output(format!(
                    "{what}.links[{r}] must be a string or null"
                )));
            }
        }
    }
    links.resize(row_count, None);
    Ok(ParsedTable {
        columns,
        rows,
        links,
    })
}

pub(super) fn parse_block_output<'js>(
    ctx: &Ctx<'js>,
    name: &str,
    val: Value<'js>,
) -> Result<CustomBlockOutput, ExtError> {
    if let Some(s) = val.as_string() {
        let text = s.to_string().map_err(|e| ExtError::Output(e.to_string()))?;
        return Ok(CustomBlockOutput::Text(truncate_utf8(
            text,
            MAX_BLOCK_TEXT_BYTES,
        )));
    }
    let what = format!("blocks[{name}]");
    let obj = expect_plain_object(val, &what)?;
    let kind_val: Value = obj
        .get("kind")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let kind = kind_val
        .as_string()
        .ok_or_else(|| ExtError::Output(format!("{what} return object missing kind")))?
        .to_string()
        .map_err(|e| ExtError::Output(e.to_string()))?;
    match kind.as_str() {
        "text" => {
            let text_val: Value = obj
                .get("text")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let text = text_val
                .as_string()
                .ok_or_else(|| {
                    ExtError::Output(format!("{what} text output requires text string"))
                })?
                .to_string()
                .map_err(|e| ExtError::Output(e.to_string()))?;
            Ok(CustomBlockOutput::Text(truncate_utf8(
                text,
                MAX_BLOCK_TEXT_BYTES,
            )))
        }
        "list" => Ok(CustomBlockOutput::List(parse_string_list(
            ctx, &obj, &what,
        )?)),
        "kv" => {
            let items_val: Value = obj
                .get("items")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            if !items_val.is_undefined() && !items_val.is_null() {
                return Ok(CustomBlockOutput::Kv(parse_kv_pair_array(
                    ctx,
                    items_val,
                    &format!("{what}.items"),
                )?));
            }
            let entries_val: Value = obj
                .get("entries")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            if !entries_val.is_undefined() && !entries_val.is_null() {
                return Ok(CustomBlockOutput::Kv(parse_kv_record(
                    ctx,
                    entries_val,
                    &format!("{what}.entries"),
                )?));
            }
            Err(ExtError::Output(format!(
                "{what} kv output requires items or entries"
            )))
        }
        "table" => {
            let table = parse_table(ctx, &obj, &what)?;
            Ok(CustomBlockOutput::Table {
                columns: table.columns,
                rows: table.rows,
                links: table.links,
            })
        }
        other => Err(ExtError::Output(format!(
            "{what} returned unsupported kind \"{other}\""
        ))),
    }
}

fn js_req_string<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    max_bytes: usize,
    what: &str,
) -> Result<String, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let s = val
        .as_string()
        .ok_or_else(|| ExtError::Output(format!("{what}.{field} must be a string")))?
        .to_string()
        .map_err(|e| ExtError::Output(e.to_string()))?;
    Ok(truncate_utf8(s, max_bytes))
}

fn js_opt_string<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    max_bytes: usize,
    what: &str,
) -> Result<Option<String>, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let s = val
        .as_string()
        .ok_or_else(|| ExtError::Output(format!("{what}.{field} must be a string")))?
        .to_string()
        .map_err(|e| ExtError::Output(e.to_string()))?;
    Ok(Some(truncate_utf8(s, max_bytes)))
}

fn js_bounded_string<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    max_bytes: usize,
    what: &str,
) -> Result<Option<String>, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let s = val
        .as_string()
        .ok_or_else(|| ExtError::Output(format!("{what}.{field} must be a string")))?
        .to_string()
        .map_err(|e| ExtError::Output(e.to_string()))?;
    if s.len() > max_bytes {
        return Err(ExtError::Output(format!(
            "{what}.{field} exceeds maximum {max_bytes} bytes"
        )));
    }
    Ok(Some(s))
}

fn js_opt_bool<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    what: &str,
) -> Result<bool, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(false);
    }
    val.as_bool()
        .ok_or_else(|| ExtError::Output(format!("{what}.{field} must be a boolean")))
}

fn js_finite_f32<'js>(val: Value<'js>, what: &str) -> Result<f32, ExtError> {
    if let Some(n) = val.as_int() {
        return Ok(n as f32);
    }
    if let Some(f) = val.as_float() {
        if f.is_finite() {
            let out = f as f32;
            if out.is_finite() {
                return Ok(out);
            }
        }
        return Err(ExtError::Output(format!("{what} must be a finite number")));
    }
    Err(ExtError::Output(format!("{what} must be a number")))
}

fn js_req_f32<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    non_negative: bool,
    what: &str,
) -> Result<f32, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let v = js_finite_f32(val, &format!("{what}.{field}"))?;
    if non_negative && v < 0.0 {
        return Err(ExtError::Output(format!(
            "{what}.{field} must be non-negative"
        )));
    }
    Ok(v)
}

fn js_opt_f32<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    non_negative: bool,
    what: &str,
) -> Result<Option<f32>, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let v = js_finite_f32(val, &format!("{what}.{field}"))?;
    if non_negative && v < 0.0 {
        return Err(ExtError::Output(format!(
            "{what}.{field} must be non-negative"
        )));
    }
    Ok(Some(v))
}

fn js_canvas_dim<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    field: &str,
    what: &str,
) -> Result<u32, ExtError> {
    let val: Value = obj
        .get(field)
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    let dim = if let Some(n) = val.as_int() {
        if n < 0 {
            return Err(ExtError::Output(format!(
                "{what}.{field} must be non-negative"
            )));
        }
        n as u32
    } else if let Some(f) = val.as_float() {
        if !f.is_finite() || f < 0.0 || f.fract() != 0.0 || f > u32::MAX as f64 {
            return Err(ExtError::Output(format!(
                "{what}.{field} must be a non-negative integer"
            )));
        }
        f as u32
    } else {
        return Err(ExtError::Output(format!("{what}.{field} must be a number")));
    };
    if dim > MAX_CANVAS_DIM {
        return Err(ExtError::Output(format!(
            "{what}.{field} exceeds maximum {MAX_CANVAS_DIM}: {dim}"
        )));
    }
    Ok(dim)
}

fn parse_canvas_shape<'js>(
    ctx: &Ctx<'js>,
    val: Value<'js>,
    what: &str,
) -> Result<CanvasShape, ExtError> {
    let obj = expect_plain_object(val, what)?;
    let kind = js_req_string(ctx, &obj, "kind", 32, what)?;
    match kind.as_str() {
        "rect" => Ok(CanvasShape::Rect {
            x: js_req_f32(ctx, &obj, "x", false, what)?,
            y: js_req_f32(ctx, &obj, "y", false, what)?,
            w: js_req_f32(ctx, &obj, "w", true, what)?,
            h: js_req_f32(ctx, &obj, "h", true, what)?,
            fill: js_opt_string(ctx, &obj, "fill", 64, what)?,
            stroke: js_opt_string(ctx, &obj, "stroke", 64, what)?,
            stroke_width: js_opt_f32(ctx, &obj, "strokeWidth", true, what)?,
        }),
        "line" => Ok(CanvasShape::Line {
            x1: js_req_f32(ctx, &obj, "x1", false, what)?,
            y1: js_req_f32(ctx, &obj, "y1", false, what)?,
            x2: js_req_f32(ctx, &obj, "x2", false, what)?,
            y2: js_req_f32(ctx, &obj, "y2", false, what)?,
            stroke: js_opt_string(ctx, &obj, "stroke", 64, what)?,
            stroke_width: js_opt_f32(ctx, &obj, "strokeWidth", true, what)?,
        }),
        "circle" => Ok(CanvasShape::Circle {
            cx: js_req_f32(ctx, &obj, "cx", false, what)?,
            cy: js_req_f32(ctx, &obj, "cy", false, what)?,
            r: js_req_f32(ctx, &obj, "r", true, what)?,
            fill: js_opt_string(ctx, &obj, "fill", 64, what)?,
            stroke: js_opt_string(ctx, &obj, "stroke", 64, what)?,
            stroke_width: js_opt_f32(ctx, &obj, "strokeWidth", true, what)?,
        }),
        "text" => Ok(CanvasShape::Text {
            x: js_req_f32(ctx, &obj, "x", false, what)?,
            y: js_req_f32(ctx, &obj, "y", false, what)?,
            text: js_req_string(ctx, &obj, "text", MAX_BLOCK_LIST_ITEM_BYTES, what)?,
            color: js_opt_string(ctx, &obj, "color", 64, what)?,
            size: js_opt_f32(ctx, &obj, "size", true, what)?,
        }),
        other => Err(ExtError::Output(format!(
            "{what} has unsupported shape kind \"{other}\""
        ))),
    }
}

fn parse_canvas_rgba<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    width: u32,
    height: u32,
    what: &str,
) -> Result<Option<Vec<u8>>, ExtError> {
    let val: Value = obj
        .get("rgba")
        .catch(ctx)
        .map_err(|e| format_js_error(ctx, e))?;
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| ExtError::Output(format!("{what}.rgba buffer size overflow")))?;
    let bytes = if let Ok(ta) = TypedArray::<u8>::from_value(val.clone()) {
        // Safe: no JS runs while the slice is borrowed.
        let slice = unsafe { ta.as_bytes() }
            .ok_or_else(|| ExtError::Output(format!("{what}.rgba Uint8Array is detached")))?;
        if slice.len() != expected {
            return Err(ExtError::Output(format!(
                "{what}.rgba length mismatch: expected {expected}, got {}",
                slice.len()
            )));
        }
        slice.to_vec()
    } else if let Some(ab) = ArrayBuffer::from_value(val) {
        // Safe: no JS runs while the slice is borrowed.
        let slice = unsafe { ab.as_bytes() }
            .ok_or_else(|| ExtError::Output(format!("{what}.rgba ArrayBuffer is detached")))?;
        if slice.len() != expected {
            return Err(ExtError::Output(format!(
                "{what}.rgba length mismatch: expected {expected}, got {}",
                slice.len()
            )));
        }
        slice.to_vec()
    } else {
        return Err(ExtError::Output(format!(
            "{what}.rgba must be a Uint8Array or ArrayBuffer"
        )));
    };
    Ok(Some(bytes))
}

pub(super) fn parse_ui_node<'js>(
    ctx: &Ctx<'js>,
    what: &str,
    val: Value<'js>,
    depth: usize,
    node_count: &mut usize,
) -> Result<UiNode, ExtError> {
    if depth > MAX_UI_DEPTH {
        return Err(ExtError::Output(format!(
            "{what} exceeds maximum depth {MAX_UI_DEPTH}"
        )));
    }
    *node_count += 1;
    if *node_count > MAX_UI_NODES {
        return Err(ExtError::Output(format!(
            "{what} exceeds maximum node count {MAX_UI_NODES}"
        )));
    }
    if let Some(s) = val.as_string() {
        let text = s.to_string().map_err(|e| ExtError::Output(e.to_string()))?;
        return Ok(UiNode::Text {
            text: truncate_utf8(text, MAX_BLOCK_TEXT_BYTES),
            muted: false,
            bold: false,
            mono: false,
        });
    }
    let obj = expect_plain_object(val, what)?;
    let kind = js_req_string(ctx, &obj, "kind", 32, what)?;
    match kind.as_str() {
        "text" => Ok(UiNode::Text {
            text: js_req_string(ctx, &obj, "text", MAX_BLOCK_TEXT_BYTES, what)?,
            muted: js_opt_bool(ctx, &obj, "muted", what)?,
            bold: js_opt_bool(ctx, &obj, "bold", what)?,
            mono: js_opt_bool(ctx, &obj, "mono", what)?,
        }),
        "badge" => Ok(UiNode::Badge {
            text: js_req_string(ctx, &obj, "text", MAX_BLOCK_LIST_ITEM_BYTES, what)?,
            tone: js_opt_string(ctx, &obj, "tone", 32, what)?,
        }),
        "divider" => Ok(UiNode::Divider),
        "button" => {
            let payload_val: Value = obj
                .get("payload")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let payload = if payload_val.is_undefined() || payload_val.is_null() {
                None
            } else {
                Some(js_to_json(ctx, payload_val)?)
            };
            Ok(UiNode::Button {
                label: js_req_string(ctx, &obj, "label", MAX_BLOCK_LIST_ITEM_BYTES, what)?,
                action: js_req_string(ctx, &obj, "action", MAX_BLOCK_KV_KEY_BYTES, what)?,
                payload,
            })
        }
        "input" => {
            let id = js_bounded_string(ctx, &obj, "id", MAX_INPUT_ID_BYTES, what)?
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| ExtError::Output(format!("{what}.id must be a non-empty string")))?;
            let value = js_bounded_string(ctx, &obj, "value", MAX_INPUT_VALUE_BYTES, what)?
                .unwrap_or_default();
            let placeholder =
                js_bounded_string(ctx, &obj, "placeholder", MAX_INPUT_PLACEHOLDER_BYTES, what)?;
            let submit_action =
                js_bounded_string(ctx, &obj, "submitAction", MAX_INPUT_ACTION_BYTES, what)?
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        ExtError::Output(format!("{what}.submitAction must be a non-empty string"))
                    })?;
            Ok(UiNode::Input {
                id,
                value,
                placeholder,
                submit_action,
            })
        }
        "link" => Ok(UiNode::Link {
            label: js_req_string(ctx, &obj, "label", MAX_BLOCK_LIST_ITEM_BYTES, what)?,
            path: js_req_string(ctx, &obj, "path", MAX_BLOCK_TABLE_LINK_BYTES, what)?,
        }),
        "kv" => {
            let entries_val: Value = obj
                .get("entries")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            if entries_val.is_array() {
                return Ok(UiNode::Kv {
                    entries: parse_kv_pair_array(ctx, entries_val, &format!("{what}.entries"))?,
                });
            }
            if !entries_val.is_undefined() && !entries_val.is_null() {
                return Ok(UiNode::Kv {
                    entries: parse_kv_record(ctx, entries_val, &format!("{what}.entries"))?,
                });
            }
            Err(ExtError::Output(format!("{what} kv node requires entries")))
        }
        "list" => Ok(UiNode::List {
            items: parse_string_list(ctx, &obj, what)?,
        }),
        "table" => {
            let table = parse_table(ctx, &obj, what)?;
            Ok(UiNode::Table {
                columns: table.columns,
                rows: table.rows,
                links: table.links,
            })
        }
        "row" | "col" => {
            let gap = js_opt_f32(ctx, &obj, "gap", true, what)?.unwrap_or(0.0);
            let children_val: Value = obj
                .get("children")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let mut children = Vec::new();
            if !children_val.is_undefined() && !children_val.is_null() {
                let arr = children_val
                    .into_array()
                    .ok_or_else(|| ExtError::Output(format!("{what}.children must be an array")))?;
                let count = js_array_len(
                    ctx,
                    arr.as_object(),
                    MAX_UI_NODES + 1,
                    &format!("{what}.children"),
                )?;
                if count > MAX_UI_NODES {
                    return Err(ExtError::Output(format!(
                        "{what} exceeds maximum node count {MAX_UI_NODES}"
                    )));
                }
                children.reserve(count);
                for i in 0..count {
                    let child_val: Value =
                        arr.get(i).catch(ctx).map_err(|e| format_js_error(ctx, e))?;
                    let child_what = format!("{what}.children[{i}]");
                    children.push(parse_ui_node(
                        ctx,
                        &child_what,
                        child_val,
                        depth + 1,
                        node_count,
                    )?);
                }
            }
            if kind == "row" {
                Ok(UiNode::Row { gap, children })
            } else {
                Ok(UiNode::Col { gap, children })
            }
        }
        "canvas" => {
            let width = js_canvas_dim(ctx, &obj, "width", what)?;
            let height = js_canvas_dim(ctx, &obj, "height", what)?;
            let shapes_val: Value = obj
                .get("shapes")
                .catch(ctx)
                .map_err(|e| format_js_error(ctx, e))?;
            let mut shapes = Vec::new();
            if !shapes_val.is_undefined() && !shapes_val.is_null() {
                let arr = shapes_val
                    .into_array()
                    .ok_or_else(|| ExtError::Output(format!("{what}.shapes must be an array")))?;
                let count = js_array_len(
                    ctx,
                    arr.as_object(),
                    MAX_CANVAS_SHAPES + 1,
                    &format!("{what}.shapes"),
                )?;
                if count > MAX_CANVAS_SHAPES {
                    return Err(ExtError::Output(format!(
                        "{what}.shapes exceeds maximum {MAX_CANVAS_SHAPES}"
                    )));
                }
                shapes.reserve(count);
                for i in 0..count {
                    let shape_val: Value =
                        arr.get(i).catch(ctx).map_err(|e| format_js_error(ctx, e))?;
                    shapes.push(parse_canvas_shape(
                        ctx,
                        shape_val,
                        &format!("{what}.shapes[{i}]"),
                    )?);
                }
            }
            let rgba = parse_canvas_rgba(ctx, &obj, width, height, what)?;
            Ok(UiNode::Canvas {
                width,
                height,
                shapes,
                rgba,
            })
        }
        other => Err(ExtError::Output(format!(
            "{what} returned unsupported kind \"{other}\""
        ))),
    }
}

pub(super) fn parse_optional_typed<T: DeserializeOwned>(
    val: JsonValue,
    what: &str,
) -> Result<Option<T>, ExtError> {
    if val.is_null() {
        return Ok(None);
    }
    serde_json::from_value(val)
        .map(Some)
        .map_err(|e| ExtError::Output(format!("{what} returned invalid value: {e}")))
}
