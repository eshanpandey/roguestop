use roguestop::{audit, policy, pyjson};
use serde_json::json;

#[test]
fn json_like_python() {
    let value = serde_json::from_str(r#"{"b": [1.0, 1e16, 1e-7, 0.0001, 12345.678, 100000000000000000000], "a": "é🎉\u007f\n"}"#).unwrap();
    assert_eq!(pyjson::dumps(&value),
        r#"{"b": [1.0, 1e+16, 1e-07, 0.0001, 12345.678, 100000000000000000000], "a": "\u00e9\ud83c\udf89\u007f\n"}"#);
    assert_eq!(pyjson::dumps_with(&json!({"b": 1, "a": null}), pyjson::Style { sort_keys: true, compact: true }), r#"{"a":null,"b":1}"#);
}

#[test]
fn yaml_like_pyyaml() {
    let got = policy::parse_text("a: yes\nb: 'yes'\nc: off\nd: ~\ne: [x, 2]\nf: &x {k: 1}\ng: {<<: *x, j: true}").unwrap();
    assert_eq!(got, json!({"a": true, "b": "yes", "c": false, "d": null, "e": ["x", 2], "f": {"k": 1}, "g": {"k": 1, "j": true}}));
}

#[test]
fn secrets_are_masked() {
    let key = concat!("AKIA", "ABCDEFGHIJKLMNOP");
    assert_eq!(audit::mask(key), "AKIAAB***REDACTED***");
    assert_eq!(audit::mask("PASSWORD=hunter22 x"), "PASSWORD=***REDACTED*** x");
    assert_eq!(audit::mask("PASSWORD=$PW x"), "PASSWORD=$PW x");
    assert_eq!(audit::utc(1_798_630_000.5), "2026-12-30T11:26:40Z");
}
