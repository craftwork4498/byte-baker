use super::prelude::*;

pub static OPS: &[OpDef] = &[
    OpDef {
        name: "math",
        category: Category::Math,
        description: "Arithmetic with a constant: value <op> operand. Integer in, integer out where exact.",
        args: &[
            ArgSpec::choice("op", &["+", "-", "*", "/", "%", "pow", "min", "max"], "+", "Operator"),
            ArgSpec {
                name: "value",
                kind: crate::registry::ArgKind::Float,
                default: Dflt::Float(0.0),
                help: "Operand",
            },
        ],
        input: Kind::Number,
        output: Kind::Number,
        run: Runner::Sync(math),
    },
    OpDef {
        name: "round",
        category: Category::Math,
        description: "Round to a number of decimal places (0 gives an integer).",
        args: &[ArgSpec::int("digits", 0, "Decimal places")],
        input: Kind::Number,
        output: Kind::Number,
        run: Runner::Sync(|v, a| {
            let d = a.int("digits").clamp(0, 15) as i32;
            let x = v.as_f64()?;
            Ok(if d == 0 { num(x.round()) } else { Value::Float((x * 10f64.powi(d)).round() / 10f64.powi(d)) })
        }),
    },
    OpDef {
        name: "sum",
        category: Category::Math,
        description: "Sum of a list of numbers (text items are parsed).",
        args: &[],
        input: Kind::List,
        output: Kind::Number,
        run: Runner::Sync(|v, _| Ok(num(numbers(v)?.iter().sum()))),
    },
    OpDef {
        name: "min",
        category: Category::Math,
        description: "Smallest number in a list.",
        args: &[],
        input: Kind::List,
        output: Kind::Number,
        run: Runner::Sync(|v, _| extreme(v, f64::min)),
    },
    OpDef {
        name: "max",
        category: Category::Math,
        description: "Largest number in a list.",
        args: &[],
        input: Kind::List,
        output: Kind::Number,
        run: Runner::Sync(|v, _| extreme(v, f64::max)),
    },
    OpDef {
        name: "mean",
        category: Category::Math,
        description: "Arithmetic mean of a list of numbers.",
        args: &[],
        input: Kind::List,
        output: Kind::Number,
        run: Runner::Sync(|v, _| {
            let n = numbers(v)?;
            if n.is_empty() {
                return Err(Error::op("mean of an empty list"));
            }
            Ok(Value::Float(n.iter().sum::<f64>() / n.len() as f64))
        }),
    },
];

/// Integral floats become Int so `3 + 4` prints as `7`, not `7.0`.
fn num(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9.0e15 { Value::Int(x as i64) } else { Value::Float(x) }
}

fn numbers(v: Value) -> Result<Vec<f64>> {
    v.into_list()?.iter().map(Value::as_f64).collect()
}

fn extreme(v: Value, f: fn(f64, f64) -> f64) -> Result<Value> {
    numbers(v)?.into_iter().reduce(f).map(num).ok_or_else(|| Error::op("empty list"))
}

fn math(v: Value, a: &Args) -> Result<Value> {
    let x = v.as_f64()?;
    let y = a.get("value").as_f64()?;
    let r = match a.str("op") {
        "-" => x - y,
        "*" => x * y,
        "/" if y == 0.0 => return Err(Error::op("division by zero")),
        "/" => x / y,
        "%" if y == 0.0 => return Err(Error::op("division by zero")),
        "%" => x.rem_euclid(y),
        "pow" => x.powf(y),
        "min" => x.min(y),
        "max" => x.max(y),
        _ => x + y,
    };
    Ok(num(r))
}

#[cfg(test)]
mod tests {
    use super::super::test_util::{op, try_op};
    use crate::Value;

    fn list(v: &[&str]) -> Value {
        Value::List(v.iter().map(|s| Value::from(*s)).collect())
    }

    #[test]
    fn math_ops() {
        assert_eq!(op("math", "3", &[("op", "*".into()), ("value", Value::Float(2.0))]), Value::Int(6));
        assert_eq!(op("math", "7", &[("op", "/".into()), ("value", Value::Float(2.0))]), Value::Float(3.5));
        assert!(try_op("math", "1", &[("op", "/".into())]).is_err());
        assert_eq!(op("round", "2.345", &[("digits", Value::Int(2))]), Value::Float(2.35));
        assert_eq!(op("sum", list(&["1", "2.5", " 3 "]), &[]), Value::Float(6.5));
        assert_eq!(op("max", list(&["1", "10", "9"]), &[]), Value::Int(10));
        assert_eq!(op("mean", list(&["1", "2"]), &[]), Value::Float(1.5));
    }
}
