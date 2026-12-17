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
    OpDef {
        name: "median",
        category: Category::Math,
        description: "Median of a list of numbers (the mean of the middle two for an even count).",
        args: &[],
        input: Kind::List,
        output: Kind::Number,
        run: Runner::Sync(|v, _| {
            let mut n = numbers(v)?;
            if n.is_empty() {
                return Err(Error::op("median of an empty list"));
            }
            n.sort_by(f64::total_cmp);
            let mid = n.len() / 2;
            Ok(num(if n.len() % 2 == 1 { n[mid] } else { (n[mid - 1] + n[mid]) / 2.0 }))
        }),
    },
    OpDef {
        name: "stddev",
        category: Category::Math,
        description: "Standard deviation of a list of numbers: population by default, or sample (dividing by n - 1).",
        args: &[ArgSpec::bool("sample", false, "Sample standard deviation (n - 1)")],
        input: Kind::List,
        output: Kind::Number,
        run: Runner::Sync(|v, a| variance(v, a.bool("sample")).map(|x| Value::Float(x.sqrt()))),
    },
    OpDef {
        name: "variance",
        category: Category::Math,
        description: "Variance of a list of numbers: population by default, or sample (dividing by n - 1).",
        args: &[ArgSpec::bool("sample", false, "Sample variance (n - 1)")],
        input: Kind::List,
        output: Kind::Number,
        run: Runner::Sync(|v, a| variance(v, a.bool("sample")).map(Value::Float)),
    },
    OpDef {
        name: "luhn",
        category: Category::Math,
        description: "Luhn (mod 10) checksum, as used for card numbers and IMEIs: whether the number is valid, or the check digit to append. Spaces and dashes are ignored.",
        args: &[ArgSpec::choice("output", &["valid", "check_digit"], "valid", "What to return")],
        input: Kind::Text,
        output: Kind::Any,
        run: Runner::Sync(luhn),
    },
];

/// Integral floats become Int so `3 + 4` prints as `7`, not `7.0`.
pub(crate) fn num(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9.0e15 { Value::Int(x as i64) } else { Value::Float(x) }
}

fn numbers(v: Value) -> Result<Vec<f64>> {
    v.into_list()?.iter().map(Value::as_f64).collect()
}

fn variance(v: Value, sample: bool) -> Result<f64> {
    let n = numbers(v)?;
    let dof = n.len() as f64 - if sample { 1.0 } else { 0.0 };
    if dof <= 0.0 {
        return Err(Error::op(if sample {
            "sample variance needs at least two numbers"
        } else {
            "variance of an empty list"
        }));
    }
    let mean = n.iter().sum::<f64>() / n.len() as f64;
    Ok(n.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / dof)
}

fn luhn(v: Value, a: &Args) -> Result<Value> {
    let s = v.into_text()?;
    let digits = s
        .chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .map(|c| c.to_digit(10).ok_or_else(|| Error::op(format!("{c:?} is not a digit"))))
        .collect::<Result<Vec<u32>>>()?;
    if digits.is_empty() {
        return Err(Error::op("no digits"));
    }
    // Sum with every second digit from the right doubled; `offset` says
    // whether the rightmost digit is doubled (it is when computing a check digit).
    let sum = |offset: usize| -> u32 {
        digits
            .iter()
            .rev()
            .enumerate()
            .map(|(i, &d)| if (i + offset) % 2 == 1 { if d * 2 > 9 { d * 2 - 9 } else { d * 2 } } else { d })
            .sum()
    };
    Ok(match a.str("output") {
        "check_digit" => Value::Int(((10 - sum(1) % 10) % 10) as i64),
        _ => Value::Bool(sum(0) % 10 == 0),
    })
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
        assert_eq!(op("median", list(&["5", "1", "3"]), &[]), Value::Int(3));
        assert_eq!(op("median", list(&["4", "1", "3", "2"]), &[]), Value::Float(2.5));
        // Python: statistics.pstdev / stdev([2, 4, 4, 4, 5, 5, 7, 9]).
        let data = list(&["2", "4", "4", "4", "5", "5", "7", "9"]);
        assert_eq!(op("stddev", data.clone(), &[]), Value::Float(2.0));
        assert_eq!(op("variance", data.clone(), &[("sample", true.into())]), Value::Float(32.0 / 7.0));
        assert!(try_op("stddev", list(&["1"]), &[("sample", true.into())]).is_err());
        assert_eq!(op("luhn", "4539 3195 0343 6467", &[]), Value::Bool(true));
        assert_eq!(op("luhn", "4539 3195 0343 6468", &[]), Value::Bool(false));
        assert_eq!(op("luhn", "7992739871", &[("output", "check_digit".into())]), Value::Int(3));
        assert_eq!(op("luhn", "79927398713", &[]), Value::Bool(true));
        assert!(try_op("luhn", "12a", &[]).is_err());
        assert_eq!(op("mean", list(&["1", "2"]), &[]), Value::Float(1.5));
    }
}
