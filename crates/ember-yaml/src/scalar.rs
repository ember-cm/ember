use ember_model::{Origin, Value};
use saphyr_parser::ScalarStyle;

use crate::Error;

const YAML11_BOOLEANS: &[&str] = &[
    "yes", "Yes", "YES", "no", "No", "NO", "on", "On", "ON", "off", "Off", "OFF",
];

pub(crate) fn resolve(text: &str, style: ScalarStyle, origin: &Origin) -> Result<Value, Error> {
    if style != ScalarStyle::Plain {
        return Ok(Value::Str(text.to_owned()));
    }
    match text {
        "" | "~" | "null" | "Null" | "NULL" => return Ok(Value::Null),
        "true" | "True" | "TRUE" => return Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" => return Ok(Value::Bool(false)),
        _ => {}
    }
    reject_yaml11_boolean(text, origin)?;
    if let Some(int) = integer(text, origin)? {
        return Ok(Value::Int(int));
    }
    if let Some(float) = float(text) {
        return Ok(Value::Float(float));
    }
    Ok(Value::Str(text.to_owned()))
}

pub(crate) fn check_key(text: &str, origin: &Origin) -> Result<(), Error> {
    reject_yaml11_boolean(text, origin)
}

fn reject_yaml11_boolean(text: &str, origin: &Origin) -> Result<(), Error> {
    if YAML11_BOOLEANS.contains(&text) {
        return Err(Error::new(
            origin.clone(),
            format!("`{text}` is ambiguous: Ansible reads it as a boolean, YAML 1.2 as text"),
        )
        .hint(format!(
            "write true or false, or quote it ('{text}') if it is text"
        )));
    }
    Ok(())
}

fn integer(text: &str, origin: &Origin) -> Result<Option<i64>, Error> {
    if let Some(digits) = text.strip_prefix("0o") {
        return radix(digits, 8, text, origin);
    }
    if let Some(digits) = text.strip_prefix("0x") {
        return radix(digits, 16, text, origin);
    }
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    if unsigned.is_empty() || !unsigned.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    if unsigned.len() > 1 && unsigned.starts_with('0') {
        let mut error = Error::new(
            origin.clone(),
            format!("`{text}` has a leading zero, which Ansible and YAML 1.2 read differently"),
        );
        error = if unsigned.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            let octal = unsigned.trim_start_matches('0');
            let octal = if octal.is_empty() { "0" } else { octal };
            error.hint(format!(
                "quote it ('{text}') if it is text, or write 0o{octal} for an octal number"
            ))
        } else {
            error.hint(format!("quote it ('{text}') if it is text"))
        };
        return Err(error);
    }
    text.parse::<i64>()
        .map(Some)
        .map_err(|_| out_of_range(text, origin))
}

fn radix(digits: &str, radix: u32, text: &str, origin: &Origin) -> Result<Option<i64>, Error> {
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return Ok(None);
    }
    i64::from_str_radix(digits, radix)
        .map(Some)
        .map_err(|_| out_of_range(text, origin))
}

fn out_of_range(text: &str, origin: &Origin) -> Error {
    Error::new(
        origin.clone(),
        format!("`{text}` does not fit in a 64-bit integer"),
    )
    .hint(format!("quote it ('{text}') if it is text"))
}

fn float(text: &str) -> Option<f64> {
    match text {
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => return Some(f64::INFINITY),
        "-.inf" | "-.Inf" | "-.INF" => return Some(f64::NEG_INFINITY),
        ".nan" | ".NaN" | ".NAN" => return Some(f64::NAN),
        _ => {}
    }
    if is_core_float(text.as_bytes()) {
        text.parse().ok()
    } else {
        None
    }
}

fn is_core_float(bytes: &[u8]) -> bool {
    let mut at = usize::from(matches!(bytes.first(), Some(b'-' | b'+')));
    if bytes.get(at) == Some(&b'.') {
        at = at.saturating_add(1);
        if digits(bytes, &mut at) == 0 {
            return false;
        }
    } else {
        if digits(bytes, &mut at) == 0 {
            return false;
        }
        if bytes.get(at) == Some(&b'.') {
            at = at.saturating_add(1);
            digits(bytes, &mut at);
        }
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at = at.saturating_add(1);
        if matches!(bytes.get(at), Some(b'-' | b'+')) {
            at = at.saturating_add(1);
        }
        if digits(bytes, &mut at) == 0 {
            return false;
        }
    }
    at == bytes.len()
}

fn digits(bytes: &[u8], at: &mut usize) -> usize {
    let start = *at;
    while bytes.get(*at).is_some_and(u8::is_ascii_digit) {
        *at = at.saturating_add(1);
    }
    at.saturating_sub(start)
}
