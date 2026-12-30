//! YAML to JSON values the way PyYAML's `safe_load` reads it: YAML 1.1 booleans (`yes`, `off`...) and
//! nulls for plain scalars, so a policy file means the same to both versions.

use serde_json::{Map, Value};
use std::collections::HashMap;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

const MAX_NODES: usize = 100_000; // aliases can multiply a small file into a huge one

#[derive(Default)]
struct Builder {
    stack: Vec<(Value, Option<String>, usize)>, // container, pending key, anchor
    anchors: HashMap<usize, Value>,
    done: Option<Value>,
    nodes: usize,
    error: Option<String>,
}

fn scalar(text: String, style: TScalarStyle) -> Value {
    if style != TScalarStyle::Plain {
        return text.into();
    }
    match text.as_str() {
        "" | "~" | "null" | "Null" | "NULL" => Value::Null,
        "true" | "True" | "TRUE" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" => true.into(),
        "false" | "False" | "FALSE" | "no" | "No" | "NO" | "off" | "Off" | "OFF" => false.into(),
        _ => {
            let digits = text.replace('_', "");
            if let Ok(n) = digits.parse::<i64>() {
                n.into()
            } else if digits.contains('.') && digits.parse::<f64>().is_ok_and(f64::is_finite) {
                digits.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map_or(text.into(), Value::Number)
            } else {
                text.into()
            }
        }
    }
}

impl Builder {
    fn put(&mut self, value: Value, anchor: usize) {
        self.nodes += 1;
        if anchor > 0 {
            self.anchors.insert(anchor, value.clone());
        }
        match self.stack.last_mut() {
            None => self.done = Some(value),
            Some((Value::Array(items), ..)) => items.push(value),
            Some((Value::Object(map), key, _)) => match key.take() {
                None => *key = Some(crate::models::flatten(&value)),
                Some(k) if k == "<<" => merge_key(map, value),
                Some(k) => {
                    map.insert(k, value);
                }
            },
            _ => {}
        }
    }
}

fn merge_key(map: &mut Map<String, Value>, value: Value) {
    match value {
        Value::Object(other) => {
            for (k, v) in other {
                map.entry(k).or_insert(v);
            }
        }
        Value::Array(items) => items.into_iter().for_each(|v| merge_key(map, v)),
        _ => {}
    }
}

impl MarkedEventReceiver for Builder {
    fn on_event(&mut self, event: Event, _: Marker) {
        if self.error.is_some() {
            return;
        }
        match event {
            Event::Scalar(text, style, anchor, _) => self.put(scalar(text, style), anchor),
            Event::SequenceStart(anchor, _) => self.stack.push((Value::Array(vec![]), None, anchor)),
            Event::MappingStart(anchor, _) => self.stack.push((Value::Object(Map::new()), None, anchor)),
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some((value, _, anchor)) = self.stack.pop() {
                    self.put(value, anchor);
                }
            }
            Event::Alias(id) => {
                let value = self.anchors.get(&id).cloned().unwrap_or_default();
                self.nodes += size(&value);
                self.put(value, 0);
            }
            _ => {}
        }
        if self.nodes > MAX_NODES || self.stack.len() > 100 {
            self.error = Some("too large or too deeply nested".into());
        }
    }
}

fn size(value: &Value) -> usize {
    match value {
        Value::Array(a) => 1 + a.iter().map(size).sum::<usize>(),
        Value::Object(o) => 1 + o.values().map(size).sum::<usize>(),
        _ => 1,
    }
}

pub fn load(text: &str) -> Result<Value, String> {
    let mut builder = Builder::default();
    Parser::new_from_str(text).load(&mut builder, false).map_err(|e| e.to_string())?;
    match builder.error {
        Some(why) => Err(why),
        None => Ok(builder.done.unwrap_or_default()),
    }
}
