//! The rubric's `hide_expected` flag at the API door.

use serde_json::Value;

use crate::error::ApiError;

/// The flag as the body stated it, `None` when it did not. Taken as raw JSON so that a wrong type
/// is a 400 naming the field: `"false"` read as anything else would decide what the judge is shown.
pub(crate) fn stated(raw: Option<Value>) -> Result<Option<bool>, ApiError> {
    match raw {
        None => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(b)),
        Some(other) => Err(ApiError::bad_request(format!(
            "hide_expected must be true or false (got {other})"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_boolean_states_it() {
        assert_eq!(stated(None).ok(), Some(None));
        assert_eq!(stated(Some(json!(true))).ok(), Some(Some(true)));
        assert_eq!(stated(Some(json!(false))).ok(), Some(Some(false)));
        for bad in [json!("true"), json!(1), json!([]), json!({})] {
            let e = stated(Some(bad)).unwrap_err().to_string();
            assert!(e.contains("hide_expected"), "{e}");
        }
    }
}
