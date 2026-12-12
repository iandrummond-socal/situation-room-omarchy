//! The pane's wire protocol (CONTRACT.md sections 1.4 and 1.5): the auth line, the message dicts upstream's
//! `_on_ping/_on_host/_on_stop/_on_retire/_on_keys/_on_resize/_on_text` take, and their replies.
//!
//! Pure logic: the pane's OS side is behind the [`Pane`] trait, so every handler is tested with a fake.

use std::io::{self, BufRead};
use std::time::Duration;

use serde_json::{json, Value};

pub const KEYS_MAX: usize = 4096;
pub const MIN_SIZE: (u16, u16) = (20, 5);
pub const MAX_SIZE: (u16, u16) = (500, 200);
/// The wait between a typed line and its Enter (upstream `SETTLE_S`).
pub const SETTLE: Duration = Duration::from_millis(400);
pub const RETIRED: &str = "retired: this pane is read-only scrollback; nothing typed reaches it";
pub const AUTH_LINE_MAX: usize = 4 * 1024;
pub const REQUEST_LINE_MAX: usize = 64 * 1024;
pub const AUTH_REFUSED: &str = "refused: the auth line does not carry this pane's key";

/// What a handler needs from the pane.
pub trait Pane {
    fn chair(&self) -> &str;
    fn key(&self) -> &str;
    fn child_pid(&self) -> i32;
    fn retired(&self) -> bool;
    /// Write raw bytes to the vendor; -> bytes written.
    fn write(&self, data: &[u8]) -> Result<usize, String>;
    /// Resize the pty and re-index the feed; -> the new size.
    fn resize(&self, cols: u16, rows: u16) -> Result<(u16, u16), String>;
    /// Retire (mark retired, Esc, sweep the job twice); -> {"killed", "left"}.
    fn retire(&self) -> Result<Value, String>;
    /// `SETTLE` in the pane; a test's fake makes it zero.
    fn settle(&self) -> Duration {
        SETTLE
    }
}

/// Python truthiness of a JSON value (`msg.get("ping")` and kin).
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn err(text: impl Into<String>) -> (Value, bool) {
    (json!({ "error": text.into() }), false)
}

/// One request -> (reply, stop_after), upstream `_answer`: the handlers in upstream's order, then text.
pub fn answer(msg: &Value, p: &dyn Pane) -> (Value, bool) {
    let empty = serde_json::Map::new();
    let m = msg.as_object().unwrap_or(&empty);
    if truthy(m.get("ping")) {
        return (json!({ "pong": p.key() }), false);
    }
    if truthy(m.get("host")) {
        return (json!({ "key": p.key(), "hwnd": null }), false);
    }
    if truthy(m.get("stop")) {
        return (json!({ "stopping": p.key() }), true);
    }
    if truthy(m.get("retire")) {
        return match p.retire() {
            Ok(Value::Object(mut out)) => {
                out.insert("retired".into(), json!(p.key()));
                out.insert("child".into(), json!(p.child_pid()));
                (Value::Object(out), false)
            }
            Ok(_) => err("retire failed: no sweep result"),
            Err(e) => err(format!("retire failed: {e}")),
        };
    }
    if let Some(keys) = m.get("keys") {
        return on_keys(keys, p);
    }
    if let Some(size) = m.get("resize") {
        return on_resize(size, p);
    }
    on_text(m.get("text"), p)
}

fn on_keys(keys: &Value, p: &dyn Pane) -> (Value, bool) {
    if p.retired() {
        return err(RETIRED);
    }
    let ok = keys
        .as_str()
        .filter(|k| !k.is_empty() && k.chars().count() <= KEYS_MAX);
    let Some(keys) = ok else {
        return err(format!(
            "keys must be a non-empty string of at most {KEYS_MAX} characters"
        ));
    };
    match p.write(keys.as_bytes()) {
        Ok(n) => (
            json!({ "chair": p.chair(), "key": p.key(), "bytes": n }),
            false,
        ),
        Err(e) => err(e),
    }
}

/// `[cols, rows]`, two JSON integers within the bounds; None otherwise.
pub fn parse_size(size: &Value) -> Option<(u16, u16)> {
    let list = size.as_array().filter(|l| l.len() == 2)?;
    let int = |v: &Value, lo: u16, hi: u16| -> Option<u16> {
        let n = match v {
            Value::Number(n) if n.is_i64() || n.is_u64() => n.as_i64()?,
            _ => return None,
        };
        (i64::from(lo)..=i64::from(hi))
            .contains(&n)
            .then(|| u16::try_from(n).ok())?
    };
    Some((
        int(&list[0], MIN_SIZE.0, MAX_SIZE.0)?,
        int(&list[1], MIN_SIZE.1, MAX_SIZE.1)?,
    ))
}

fn on_resize(size: &Value, p: &dyn Pane) -> (Value, bool) {
    let Some((cols, rows)) = parse_size(size) else {
        return err(format!(
            "resize must be [cols, rows] within [{}, {}]..[{}, {}]",
            MIN_SIZE.0, MIN_SIZE.1, MAX_SIZE.0, MAX_SIZE.1
        ));
    };
    match p.resize(cols, rows) {
        Ok((c, r)) => (
            json!({ "chair": p.chair(), "key": p.key(), "size": [c, r] }),
            false,
        ),
        Err(e) => err(e),
    }
}

fn on_text(text: Option<&Value>, p: &dyn Pane) -> (Value, bool) {
    if p.retired() {
        return err(RETIRED);
    }
    let Some(text) = text
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
    else {
        return err("text must be a non-empty string");
    };
    if text.contains('\n') || text.contains('\r') {
        return err("text is one line: it would submit at the first newline");
    }
    let mut n = match p.write(text.as_bytes()) {
        Ok(n) => n,
        Err(e) => return err(e),
    };
    std::thread::sleep(p.settle());
    match p.write(b"\r") {
        Ok(m) => n += m,
        Err(e) => return err(e),
    }
    (
        json!({ "chair": p.chair(), "key": p.key(), "bytes": n }),
        false,
    )
}

/// Decode hex (either case). None for an odd length or a non-hex character.
pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let b = text.as_bytes();
    if !b.len().is_multiple_of(2) {
        return None;
    }
    let nib = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    b.chunks(2)
        .map(|pair| Some(nib(pair[0])? << 4 | nib(pair[1])?))
        .collect()
}

/// Equality in time that depends only on the lengths, never on where the first difference is.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

/// The chair's injection key from `inject.key`: hex text, as spawn writes it (`secrets.token_hex(32)`).
pub fn parse_key(text: &str) -> Result<Vec<u8>, String> {
    match hex_decode(text.trim()) {
        Some(k) if !k.is_empty() => Ok(k),
        _ => Err("the key file is not hex text".to_string()),
    }
}

/// True only for `{"auth": "<hex of key>"}` whose decoded bytes equal `key` (compared in constant time).
pub fn check_auth(line: &str, key: &[u8]) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    let Some(presented) = v.get("auth").and_then(Value::as_str) else {
        return false;
    };
    match hex_decode(presented) {
        Some(bytes) => ct_eq(&bytes, key),
        None => false,
    }
}

/// One `\n`-terminated line of at most `max` bytes (the newline not counted). Ok(None) at a clean EOF before any byte;
/// an error for a line over `max`, bytes that are not UTF-8, or EOF in the middle of a line.
pub fn read_line_limited(r: &mut impl BufRead, max: usize) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let chunk = r.fill_buf()?;
        if chunk.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "line ended without a newline",
            ));
        }
        let (take, done) = match chunk.iter().position(|&c| c == b'\n') {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        if buf.len() + take > max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("line longer than {max} bytes"),
            ));
        }
        buf.extend_from_slice(&chunk[..take]);
        r.consume(if done { take + 1 } else { take });
        if done {
            return String::from_utf8(buf)
                .map(Some)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "line is not UTF-8"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Cursor;

    #[derive(Default)]
    struct Fake {
        written: RefCell<Vec<Vec<u8>>>,
        retired: RefCell<bool>,
        size: RefCell<(u16, u16)>,
    }

    impl Pane for Fake {
        fn chair(&self) -> &str {
            "c1"
        }
        fn key(&self) -> &str {
            "c1.g7"
        }
        fn child_pid(&self) -> i32 {
            4242
        }
        fn retired(&self) -> bool {
            *self.retired.borrow()
        }
        fn write(&self, data: &[u8]) -> Result<usize, String> {
            self.written.borrow_mut().push(data.to_vec());
            Ok(data.len())
        }
        fn resize(&self, cols: u16, rows: u16) -> Result<(u16, u16), String> {
            *self.size.borrow_mut() = (cols, rows);
            Ok((cols, rows))
        }
        fn retire(&self) -> Result<Value, String> {
            *self.retired.borrow_mut() = true;
            Ok(json!({ "killed": [[99, "sleep"]], "left": [4242] }))
        }
        fn settle(&self) -> Duration {
            Duration::ZERO
        }
    }

    fn ask(msg: Value, p: &Fake) -> (Value, bool) {
        answer(&msg, p)
    }

    #[test]
    fn pane_proto_ping_host_stop_replies() {
        let p = Fake::default();
        assert_eq!(
            ask(json!({"ping": true}), &p),
            (json!({"pong": "c1.g7"}), false)
        );
        assert_eq!(
            ask(json!({"host": 1}), &p),
            (json!({"key": "c1.g7", "hwnd": null}), false)
        );
        assert_eq!(
            ask(json!({"stop": true}), &p),
            (json!({"stopping": "c1.g7"}), true)
        );
    }

    #[test]
    fn pane_proto_handler_order_and_truthiness_follow_upstream() {
        let p = Fake::default();
        // ping wins over everything after it
        assert_eq!(
            ask(json!({"ping": true, "stop": true, "text": "x"}), &p).0,
            json!({"pong": "c1.g7"})
        );
        // a falsy ping falls through to text
        let (r, stop) = ask(json!({"ping": false, "stop": 0, "text": "hi"}), &p);
        assert!(!stop);
        assert_eq!(r, json!({"chair": "c1", "key": "c1.g7", "bytes": 3}));
        // keys present (even null) is the keys handler, not text
        assert_eq!(
            ask(json!({"keys": null, "text": "hi"}), &p).0["error"],
            json!("keys must be a non-empty string of at most 4096 characters")
        );
        // a non-object is {}: the text refusal
        assert_eq!(
            ask(json!([1, 2]), &p).0,
            json!({"error": "text must be a non-empty string"})
        );
        assert!(truthy(Some(&json!("x"))) && !truthy(Some(&json!(""))));
        assert!(!truthy(Some(&json!({}))) && truthy(Some(&json!([0]))));
        assert!(!truthy(Some(&json!(0.0))) && truthy(Some(&json!(2))));
    }

    #[test]
    fn pane_proto_text_writes_line_then_enter() {
        let p = Fake::default();
        let (r, _) = ask(json!({"text": "héllo"}), &p);
        assert_eq!(r["bytes"], json!(7)); // 6 UTF-8 bytes + \r
        assert_eq!(
            *p.written.borrow(),
            vec![b"h\xc3\xa9llo".to_vec(), b"\r".to_vec()]
        );
    }

    #[test]
    fn pane_proto_text_refusals() {
        let p = Fake::default();
        for bad in [json!({"text": "   "}), json!({"text": 5}), json!({})] {
            assert_eq!(
                ask(bad, &p).0,
                json!({"error": "text must be a non-empty string"})
            );
        }
        for bad in ["a\nb", "a\rb"] {
            assert_eq!(
                ask(json!({ "text": bad }), &p).0,
                json!({"error": "text is one line: it would submit at the first newline"})
            );
        }
        assert!(p.written.borrow().is_empty());
    }

    #[test]
    fn pane_proto_keys_bounds_count_characters() {
        let p = Fake::default();
        let ok = "é".repeat(KEYS_MAX); // 4096 characters, 8192 bytes
        assert_eq!(
            ask(json!({ "keys": ok }), &p).0["bytes"],
            json!(KEYS_MAX * 2)
        );
        let long = "x".repeat(KEYS_MAX + 1);
        assert!(ask(json!({ "keys": long }), &p).0.get("error").is_some());
        assert!(ask(json!({"keys": ""}), &p).0.get("error").is_some());
        assert_eq!(
            ask(json!({"keys": "\u{1b}[A"}), &p).0,
            json!({"chair": "c1", "key": "c1.g7", "bytes": 3})
        );
    }

    #[test]
    fn pane_proto_resize_bounds_and_types() {
        let p = Fake::default();
        assert_eq!(
            ask(json!({"resize": [100, 30]}), &p).0,
            json!({"chair": "c1", "key": "c1.g7", "size": [100, 30]})
        );
        assert_eq!(*p.size.borrow(), (100, 30));
        let msg = "resize must be [cols, rows] within [20, 5]..[500, 200]";
        for bad in [
            json!([19, 30]),
            json!([100, 201]),
            json!([100.0, 30]),
            json!([true, 30]),
            json!([100]),
            json!("100x30"),
            json!([100, 30, 1]),
            json!([-1, 30]),
        ] {
            assert_eq!(ask(json!({ "resize": bad }), &p).0, json!({ "error": msg }));
        }
        assert_eq!(parse_size(&json!([20, 5])), Some((20, 5)));
        assert_eq!(parse_size(&json!([500, 200])), Some((500, 200)));
    }

    #[test]
    fn pane_proto_retire_then_keys_and_text_refused() {
        let p = Fake::default();
        let (r, stop) = ask(json!({"retire": true}), &p);
        assert!(!stop);
        assert_eq!(
            r,
            json!({"killed": [[99, "sleep"]], "left": [4242], "retired": "c1.g7", "child": 4242})
        );
        assert_eq!(
            ask(json!({"text": "hi"}), &p).0,
            json!({ "error": RETIRED })
        );
        assert_eq!(ask(json!({"keys": "x"}), &p).0, json!({ "error": RETIRED }));
        // retired is checked before text validation, as upstream
        assert_eq!(ask(json!({"text": ""}), &p).0, json!({ "error": RETIRED }));
        // ping still answers
        assert_eq!(ask(json!({"ping": 1}), &p).0, json!({"pong": "c1.g7"}));
    }

    #[test]
    fn pane_proto_auth_accepts_only_the_key() {
        let key = parse_key("00ff10AB\n").expect("hex");
        assert_eq!(key, vec![0x00, 0xff, 0x10, 0xab]);
        assert!(check_auth(r#"{"auth": "00ff10ab"}"#, &key));
        assert!(check_auth(r#"{"auth": "00FF10AB"}"#, &key));
        for bad in [
            r#"{"auth": "00ff10ac"}"#,
            r#"{"auth": "00ff10"}"#,
            r#"{"auth": "00ff10abab"}"#,
            r#"{"auth": "zzff10ab"}"#,
            r#"{"auth": 5}"#,
            r#"{"ping": true}"#,
            "not json",
            "",
        ] {
            assert!(!check_auth(bad, &key), "{bad} must be refused");
        }
        assert!(parse_key("").is_err());
        assert!(parse_key("abc").is_err());
    }

    #[test]
    fn pane_proto_ct_eq() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
        assert!(ct_eq(b"", b""));
    }

    #[test]
    fn pane_proto_read_line_limited() {
        let mut r = Cursor::new(b"one\ntwo\nthree".to_vec());
        assert_eq!(read_line_limited(&mut r, 10).unwrap(), Some("one".into()));
        assert_eq!(read_line_limited(&mut r, 3).unwrap(), Some("two".into()));
        assert!(read_line_limited(&mut r, 10).is_err()); // EOF mid-line
        let mut r = Cursor::new(b"".to_vec());
        assert_eq!(read_line_limited(&mut r, 10).unwrap(), None);
        let mut r = Cursor::new(b"0123456789AB\n".to_vec());
        assert!(read_line_limited(&mut r, 10).is_err());
        let mut r = Cursor::new(b"\xff\n".to_vec());
        assert!(read_line_limited(&mut r, 10).is_err());
    }
}
