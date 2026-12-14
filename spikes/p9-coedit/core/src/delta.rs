//! Property deltas as serde field sets: `set` = fields whose value changed or appeared, `clear` = fields that went away.
//! `CharProps` and `ParaProps` serialize with `skip_serializing_if` on every optional field, so a field that is absent
//! means "inherit"; a delta on two different fields merges (C3), on the same field the later step wins (C10).
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

fn obj<T: Serialize>(v: &T) -> Map<String, Value> {
    match serde_json::to_value(v) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

pub fn diff<T: Serialize>(old: &T, new: &T) -> (Map<String, Value>, Vec<String>) {
    let (o, n) = (obj(old), obj(new));
    let set: Map<String, Value> = n.iter().filter(|(k, v)| o.get(*k) != Some(*v)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let clear: Vec<String> = o.keys().filter(|k| !n.contains_key(*k)).cloned().collect();
    (set, clear)
}

/// Apply a delta to a value; a delta that does not deserialize leaves the value unchanged (deterministic either way).
pub fn apply<T: Serialize + DeserializeOwned>(v: &mut T, set: &Map<String, Value>, clear: &[String]) {
    let mut m = obj(v);
    for k in clear {
        m.remove(k);
    }
    for (k, x) in set {
        m.insert(k.clone(), x.clone());
    }
    if let Ok(n) = serde_json::from_value(Value::Object(m)) {
        *v = n;
    }
}
