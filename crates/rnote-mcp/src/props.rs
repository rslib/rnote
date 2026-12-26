//! Edits of the front matter for the property and task tools.

use rnote_core::{PropNode, PropScalar, PropStep, TaskStatus};
use serde_json::Value;

use super::bad;

/// The local calendar date as `YYYY-MM-DD`, from the C library's time zone rules.
fn local_today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let t = now as libc::time_t;
    // SAFETY: `localtime_r` writes only `tm`, which is a plain C struct, and reads `t`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    let offset = if ok { tm.tm_gmtoff as i64 } else { 0 };
    rnote_core::date_from_unix_days((now + offset).div_euclid(86_400))
}

fn prop_node(v: &Value) -> PropNode {
    match v {
        Value::Null => PropNode::Scalar(PropScalar::Null),
        Value::Bool(b) => PropNode::Scalar(PropScalar::Bool(*b)),
        Value::Number(n) => PropNode::Scalar(PropScalar::Number(n.to_string())),
        Value::String(s) => PropNode::Scalar(PropScalar::Text(s.clone())),
        Value::Array(a) => PropNode::List(a.iter().map(prop_node).collect()),
        Value::Object(o) => {
            PropNode::Map(o.iter().map(|(k, v)| (k.clone(), prop_node(v))).collect())
        }
    }
}

/// Sets `status` with the task rules (`closed` stamp, `repeat` advance). A note
/// with no front matter gets a block first. Returns `Ok(None)` when unchanged.
pub(super) fn apply_status(
    text: &str,
    status: TaskStatus,
    today: &str,
) -> Result<Option<String>, String> {
    let next = rnote_core::set_front_matter_status(text, status, today).map_err(bad)?;
    if next == text {
        Ok(None)
    } else {
        Ok(Some(next))
    }
}

pub(super) fn checked_today(today: Option<String>) -> Result<String, String> {
    match today {
        None => Ok(local_today()),
        Some(t) if rnote_core::parse_ymd(&t).is_some() => Ok(t),
        Some(t) => Err(bad(format!("today must be YYYY-MM-DD, not {t:?}"))),
    }
}

/// The new text for a property edit. `Ok(None)` means the note already has it.
pub(super) fn edit_property(
    text: &str,
    key: &str,
    value: Option<&Value>,
) -> Result<Option<String>, String> {
    if key.trim().is_empty() {
        return Err(bad("key is empty"));
    }
    if key.eq_ignore_ascii_case("status")
        && let Some(st) = value.and_then(Value::as_str).and_then(TaskStatus::parse)
    {
        return apply_status(text, st, &local_today());
    }
    let path = [PropStep::Key(key.to_string())];
    let tree = rnote_core::try_front_matter_tree(text).map_err(bad)?;
    let current = tree.iter().find(|(k, _)| k == key).map(|(_, n)| n);
    let Some(value) = value.filter(|v| !v.is_null()) else {
        if current.is_none() {
            return Ok(None);
        }
        let new = rnote_core::remove_prop_at(text, &path).map_err(bad)?;
        return if new == text {
            Err(bad("the property could not be removed"))
        } else {
            Ok(Some(new))
        };
    };
    let node = prop_node(value);
    if current == Some(&node) {
        return Ok(None);
    }
    let new = node.try_set_at(text, &path).map_err(bad)?;
    if new == text {
        Err(bad(
            "the property could not be set: the key is not valid or the front matter cannot be edited",
        ))
    } else {
        Ok(Some(new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn property_removal_reports_unreadable_properties_even_for_a_missing_key() {
        let text = format!("---\na: {}\n---\nBody", "x".repeat(256 * 1024));
        let why = edit_property(&text, "b", None).unwrap_err();
        assert!(why.contains("256 KB"));
    }
}
