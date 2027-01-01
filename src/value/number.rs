// This file is part of the tf-provider project
//
// Copyright (C) ANEO. All rights reserved.
//
// Licensed under the Apache License, Version 2.0 (the "License")
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Numbers with all their digits

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Visitor};

use crate::encoding::NUMBER_NAME;

/// Number with all its digits, for the ones that do not fit in the types of Rust
///
/// An `f64` is not exactly the number of the configuration: `0.1` is in fact 0.1000000000000000055...,
/// so `ceil(0.1 * 10)` is 2 if it comes from an attribute that is an `f64`, and 1 if it is a [`Number`].
/// The numbers that an `f64` cannot hold, like an integer over 2^53, are refused when they are decoded.
///
/// A [`Number`] does not support any operation: convert it to the type that is needed, or to a [`str`].
///
/// ```
/// use tf_provider::value::Number;
///
/// let number: Number = "12345678901234567890.1".parse()?;
/// assert_eq!(number.as_str(), "12345678901234567890.1");
/// assert_eq!(number.to_f64(), 12345678901234567000.);
/// assert_eq!(u8::try_from(&Number::from(5)), Ok(5));
/// # Ok::<(), tf_provider::value::number::ParseNumberError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Number(String);

/// Error for a text that is not a decimal number
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseNumberError(String);

impl fmt::Display for ParseNumberError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` is not a decimal number", self.0)
    }
}
impl std::error::Error for ParseNumberError {}

/// Is the text a decimal number, without any exponent
pub(crate) fn is_number(text: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit());
    let text = text.strip_prefix('-').unwrap_or(text);
    match text.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(text),
    }
}

impl Number {
    /// Decimal representation, without any exponent nor useless zero
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Nearest floating-point number, that can lose digits
    pub fn to_f64(&self) -> f64 {
        self.0.parse().unwrap_or(f64::NAN)
    }

    fn normalized(text: &str) -> Self {
        let (sign, digits) = match text.strip_prefix('-') {
            Some(digits) => ("-", digits),
            None => ("", text),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let whole = whole.trim_start_matches('0');
        let whole = if whole.is_empty() { "0" } else { whole };
        let fraction = fraction.trim_end_matches('0');
        Self(match (whole, fraction) {
            ("0", "") => "0".into(),
            (_, "") => format!("{sign}{whole}"),
            _ => format!("{sign}{whole}.{fraction}"),
        })
    }
}

impl FromStr for Number {
    type Err = ParseNumberError;

    fn from_str(text: &str) -> Result<Self, ParseNumberError> {
        if is_number(text) {
            Ok(Self::normalized(text))
        } else {
            Err(ParseNumberError(text.into()))
        }
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Number that is displayed for this float: `0.1`, and not its exact value
///
/// The infinities, and what is not a number, are refused.
impl TryFrom<f64> for Number {
    type Error = ParseNumberError;

    fn try_from(value: f64) -> Result<Self, ParseNumberError> {
        if !value.is_finite() {
            return Err(ParseNumberError(value.to_string()));
        }
        // The integers are compared exactly by Terraform, unlike the other numbers
        Ok(Self::normalized(&if value.fract() == 0.0 {
            format!("{value:.0}")
        } else {
            value.to_string()
        }))
    }
}

macro_rules! integers {
    ($($ty:ty),*) => {
        $(impl From<$ty> for Number {
            fn from(value: $ty) -> Self {
                Self(value.to_string())
            }
        }
        impl TryFrom<&Number> for $ty {
            type Error = std::num::ParseIntError;

            fn try_from(value: &Number) -> Result<Self, Self::Error> {
                value.0.parse()
            }
        })*
    };
}
integers!(
    i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize
);

/// Like Terraform, the numbers are sent as text if they do not fit in 64 bits
impl Serialize for Number {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0.parse::<i64>() {
            Ok(value) => serializer.serialize_i64(value),
            Err(_) => serializer.serialize_str(&self.0),
        }
    }
}

impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NumberVisitor;
        impl<'de> Visitor<'de> for NumberVisitor {
            type Value = Number;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a number")
            }
            fn visit_i64<E>(self, value: i64) -> Result<Number, E> {
                Ok(value.into())
            }
            fn visit_u64<E>(self, value: u64) -> Result<Number, E> {
                Ok(value.into())
            }
            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Number, E> {
                value.try_into().map_err(E::custom)
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Number, E> {
                value.parse().map_err(E::custom)
            }
            fn visit_newtype_struct<D: Deserializer<'de>>(
                self,
                number: D,
            ) -> Result<Number, D::Error> {
                number.deserialize_any(self)
            }
        }
        deserializer.deserialize_newtype_struct(NUMBER_NAME, NumberVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{encoding::de::exact_float, value::Value};

    #[test]
    fn text() {
        for (text, expected) in [
            ("0", "0"),
            ("-0.0", "0"),
            ("007.50", "7.5"),
            ("-0.10", "-0.1"),
        ] {
            assert_eq!(text.parse::<Number>().unwrap().as_str(), expected);
        }
        for text in [
            "", "-", "+1", ".5", "1.", "1e3", "0x1", "NaN", "1.2.3", " 1",
        ] {
            assert!(text.parse::<Number>().is_err(), "{text}");
        }
        assert_eq!(Number::try_from(0.1).unwrap().as_str(), "0.1");
        assert_eq!(
            Number::try_from(1e23).unwrap().as_str(),
            "99999999999999991611392"
        );
        assert!(Number::try_from(f64::NAN).is_err());
    }

    /// The numbers sent by Terraform are the same once they are sent back, or they are refused
    #[test]
    fn floats() {
        for (text, expected) in [
            ("0.1", Some(0.1)),
            ("-0.00000012", Some(-1.2e-7)),
            ("10000000000000000000000", Some(1e22)),
            ("100000000000000000000000", None),
            ("9007199254740992", Some(9007199254740992.)),
            ("9007199254740993", None),
            ("0.33333333333333333333", None),
        ] {
            assert_eq!(exact_float(text), expected, "{text}");
            let data = rmp_serde::to_vec(text).unwrap();
            let mut diags = crate::Diagnostics::default();
            let raw = crate::RawValue::MessagePack(data);
            #[derive(Debug, PartialEq, crate::schema::Schema)]
            struct State<T: crate::schema::AttributeLike>(Value<T>);
            let decoded = raw.deserialize::<State<f64>>(&mut diags);
            assert_eq!(
                decoded,
                expected.map(|value| State(Value::Value(value))),
                "{text}"
            );
            let number = raw.deserialize::<State<Number>>(&mut diags).unwrap();
            assert_eq!(number.0, Value::Value(text.parse().unwrap()));
        }
    }
}
