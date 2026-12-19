//! `vector.similarity.cosine` and `vector.similarity.euclidean`.
//!
//! Both give a score in `[0, 1]` as Neo4j computes it: `1` for vectors that
//! point the same way (cosine) or are equal (euclidean). Neo4j stores the
//! score as a 32-bit float, so the result is rounded to `f32`.

use super::{arity, type_error};
use crate::error::CypherError;
use crate::value::Value;

/// Which similarity to compute.
#[derive(Debug, Clone, Copy)]
pub(super) enum Similarity {
    /// `(1 + cos θ) / 2`, from the angle θ between the vectors.
    Cosine,
    /// `1 / (1 + d²)`, from the squared euclidean distance `d²`.
    Euclidean,
}

/// `vector.similarity.*(a, b)`.
///
/// A `null` argument gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 2,
/// [`CypherError::TypeMismatch`] for an argument that is not a list, and
/// [`CypherError::RuntimeError`] for vectors of different lengths and for an
/// invalid vector: empty, with a non-number or `null` item, with a value
/// that a 32-bit float cannot hold (euclidean), or of length 0 (cosine).
pub(super) fn similarity(
    name: &str,
    kind: Similarity,
    args: &[Value],
) -> Result<Value, CypherError> {
    arity(name, args, 2)?;
    let (a, b) = match (&args[0], &args[1]) {
        (Value::Null, _) | (_, Value::Null) => return Ok(Value::Null),
        (Value::List(a), Value::List(b)) => (a, b),
        (Value::List(_), other) | (other, _) => return Err(type_error(name, other)),
    };
    let a = numbers(name, "a", a)?;
    let b = numbers(name, "b", b)?;
    if a.len() != b.len() {
        return Err(CypherError::RuntimeError(format!(
            "{name}(): the vectors do not have the same number of dimensions"
        )));
    }

    let score = match kind {
        Similarity::Cosine => cosine(name, &a, &b)?,
        Similarity::Euclidean => euclidean(name, &a, &b)?,
    };
    Ok(Value::Float(f64::from(score)))
}

/// The items of the vector `items` (argument `arg` of `name`) as floats.
///
/// # Errors
///
/// [`CypherError::RuntimeError`] for an empty vector and for an item that
/// is not a number.
fn numbers(name: &str, arg: &str, items: &[Value]) -> Result<Vec<f64>, CypherError> {
    let values: Option<Vec<f64>> = items.iter().map(Value::as_f64).collect();
    match values {
        Some(v) if !v.is_empty() => Ok(v),
        _ => Err(invalid(name, arg)),
    }
}

/// The error for an argument that is not a valid vector.
fn invalid(name: &str, arg: &str) -> CypherError {
    CypherError::RuntimeError(format!(
        "{name}(): argument {arg} is not a valid vector for this similarity function"
    ))
}

/// `(1 + cos θ) / 2`, computed in `f64` and rounded to `f32` as Neo4j does.
///
/// # Errors
///
/// [`CypherError::RuntimeError`] for a vector of length 0 or with a value
/// that is not finite.
fn cosine(name: &str, a: &[f64], b: &[f64]) -> Result<f32, CypherError> {
    let norm = |arg: &str, v: &[f64]| {
        let n = v.iter().map(|x| x * x).sum::<f64>();
        if n == 0.0 || !n.is_finite() {
            return Err(invalid(name, arg));
        }
        Ok(n)
    };
    let (norm_a, norm_b) = (norm("a", a)?, norm("b", b)?);

    let dot: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let cos = dot / (norm_a * norm_b).sqrt();
    Ok(to_f32(f64::midpoint(1.0, cos)).clamp(0.0, 1.0))
}

/// `1 / (1 + d²)`, computed in `f32` as Neo4j does.
///
/// # Errors
///
/// [`CypherError::RuntimeError`] for a value that a finite 32-bit float
/// cannot hold.
fn euclidean(name: &str, a: &[f64], b: &[f64]) -> Result<f32, CypherError> {
    let a = finite_f32(name, "a", a)?;
    let b = finite_f32(name, "b", b)?;
    let squared: f32 = a.iter().zip(&b).map(|(x, y)| (x - y) * (x - y)).sum();
    Ok(1.0 / (1.0 + squared))
}

/// `v` as 32-bit floats.
///
/// # Errors
///
/// [`CypherError::RuntimeError`] when an item is not finite as an `f32`.
fn finite_f32(name: &str, arg: &str, v: &[f64]) -> Result<Vec<f32>, CypherError> {
    v.iter()
        .map(|&x| Some(to_f32(x)).filter(|y| y.is_finite()))
        .collect::<Option<_>>()
        .ok_or_else(|| invalid(name, arg))
}

/// `x` rounded to the nearest `f32`. Values outside the `f32` range become
/// infinite, as in Java.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Neo4j computes the score in 32-bit floats; the rounding is the specified behavior"
)]
fn to_f32(x: f64) -> f32 {
    x as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The score for two float vectors.
    fn score(kind: Similarity, a: &[f64], b: &[f64]) -> f64 {
        let list = |v: &[f64]| Value::List(v.iter().copied().map(Value::Float).collect());
        match similarity("f", kind, &[list(a), list(b)]) {
            Ok(Value::Float(x)) => x,
            other => panic!("expected a float, got {other:?}"),
        }
    }

    /// The scores Neo4j 2026.10 gives, to the last bit.
    #[test]
    fn matches_neo4j() {
        let (a, b) = ([1.7, -2.3, 9.1], [4.4, 0.5, -3.3]);
        assert_eq!(
            score(Similarity::Cosine, &a, &b).to_bits(),
            0.275_057_464_838_027_95_f64.to_bits()
        );
        assert_eq!(
            score(Similarity::Euclidean, &a, &b).to_bits(),
            0.005_886_161_234_229_803_f64.to_bits()
        );
        let (a, b) = ([1e20, 3.0], [1.0, 4.0]);
        assert_eq!(
            score(Similarity::Cosine, &a, &b).to_bits(),
            0.621_267_795_562_744_1_f64.to_bits()
        );
        assert_eq!(
            score(Similarity::Euclidean, &a, &b).to_bits(),
            0.0_f64.to_bits()
        );
        assert_eq!(
            score(Similarity::Cosine, &[1e39], &[1.0]).to_bits(),
            1.0_f64.to_bits()
        );
    }

    /// Vectors that Neo4j rejects are errors here too.
    #[test]
    fn rejects_invalid_vectors() {
        let list = |v: Vec<Value>| Value::List(v);
        for (kind, a, b) in [
            (
                Similarity::Cosine,
                list(vec![Value::from(0), Value::from(0)]),
                list(vec![Value::from(1), Value::from(1)]),
            ),
            (Similarity::Cosine, list(vec![]), list(vec![])),
            (
                Similarity::Euclidean,
                list(vec![Value::from(1), Value::Null]),
                list(vec![Value::from(1), Value::from(1)]),
            ),
            (
                Similarity::Euclidean,
                list(vec![Value::from(1e39)]),
                list(vec![Value::from(1)]),
            ),
            (
                Similarity::Euclidean,
                list(vec![Value::from(1)]),
                list(vec![Value::from(1), Value::from(2)]),
            ),
        ] {
            assert!(matches!(
                similarity("f", kind, &[a, b]),
                Err(CypherError::RuntimeError(_))
            ));
        }
    }
}
