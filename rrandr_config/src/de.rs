use serde::de::{self, Unexpected};
use serde::{Deserialize, Deserializer};

const EXPECTED: &str = "a finite non-negative number";

pub(crate) fn finite_non_neg_f32<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<f32, D::Error> {
    let val = f32::deserialize(deserializer)?;
    validate_finite_non_neg_f64(f64::from(val))?;
    Ok(val)
}

pub(crate) fn finite_non_neg_f64<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<f64, D::Error> {
    validate_finite_non_neg_f64(f64::deserialize(deserializer)?)
}

pub(crate) fn validate_finite_non_neg_f64<E: de::Error>(val: f64) -> Result<f64, E> {
    if val.is_finite() && val >= 0. {
        Ok(val)
    } else {
        Err(E::invalid_value(Unexpected::Float(val), &EXPECTED))
    }
}
