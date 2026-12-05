//! Explicit, bounded Page cursor seeds. No ambient randomness.
use serde::Deserialize;
use serde_json::Value;
use turbo_surf_render::InitialCursorPolicy;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Point {
    x: f64,
    y: f64,
}
impl Point {
    fn coordinates(self) -> [f64; 2] {
        [self.x, self.y]
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seeded {
    seed: String,
    min: Point,
    max: Point,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Cursor {
    Fixed(Point),
    Seeded(Seeded),
}

pub(super) fn parse(
    args: &Value,
    viewport: [f64; 2],
) -> Result<Option<InitialCursorPolicy>, String> {
    let Some(value) = args.get("initial_cursor") else {
        return Ok(None);
    };
    let cursor: Cursor = serde_json::from_value(value.clone())
        .map_err(|error| format!("Invalid initial_cursor: {error}"))?;
    let policy = match cursor {
        Cursor::Fixed(point) => InitialCursorPolicy::fixed(point.coordinates())?,
        Cursor::Seeded(cursor) => {
            if cursor.seed.len() > 20 || !cursor.seed.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("initial_cursor.seed must be a decimal u64 string".into());
            }
            let seed = cursor
                .seed
                .parse::<u64>()
                .map_err(|_| "initial_cursor.seed must be a decimal u64 string")?;
            InitialCursorPolicy::seeded(seed, cursor.min.coordinates(), cursor.max.coordinates())?
        }
    };
    policy.resolve(viewport)?;
    Ok(Some(policy))
}

pub(super) fn schema() -> Value {
    let point = serde_json::json!({"type":"object","properties":{"x":{"type":"number","minimum":0},"y":{"type":"number","minimum":0}},"required":["x","y"],"additionalProperties":false});
    serde_json::json!({"oneOf":[point.clone(),{"type":"object","properties":{"seed":{"type":"string","pattern":"^[0-9]+$","maxLength":20},"min":point.clone(),"max":point},"required":["seed","min","max"],"additionalProperties":false}]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn seeded_descriptor_is_exact_and_repeatable() {
        let value = json!({"initial_cursor":{"seed":"18446744073709551615","min":{"x":1.25,"y":2.5},"max":{"x":9.5,"y":8.25}}});
        let policy = parse(&value, [10.0, 10.0]).unwrap().unwrap();
        assert_eq!(
            policy.resolve([10.0, 10.0]).unwrap(),
            InitialCursorPolicy::seeded(u64::MAX, [1.25, 2.5], [9.5, 8.25])
                .unwrap()
                .resolve([10.0, 10.0])
                .unwrap()
        );
        for seed in [
            json!(""),
            json!("+1"),
            json!("000000000000000000000"),
            json!("18446744073709551616"),
            json!(2),
            json!(" 1"),
        ] {
            let mut bad = value.clone();
            bad["initial_cursor"]["seed"] = seed;
            assert!(parse(&bad, [10.0, 10.0]).is_err());
        }
        for cursor in [
            json!({"x":1,"y":2,"seed":"1"}),
            json!({"seed":"1","min":{"x":3,"y":0},"max":{"x":2,"y":2}}),
            json!({"seed":"1","min":{"x":0,"y":0},"max":{"x":10,"y":2}}),
            json!({"x":1,"y":2,"ignored":true}),
        ] {
            assert!(parse(&json!({"initial_cursor":cursor}), [10.0, 10.0]).is_err());
        }
    }
}
