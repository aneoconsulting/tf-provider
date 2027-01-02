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

//! Numbers with the precision of Terraform

use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Rem, RemAssign, Sub, SubAssign},
    str::FromStr,
};

use dashu_float::{Context, FBig, FpError, FpResult, Repr as Float, round::mode::HalfEven};
use dashu_int::IBig;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Visitor};

use crate::encoding::NUMBER_NAME;

type Binary = FBig<HalfEven, 2>;
type Decimal = FBig<HalfEven, 10>;

/// Precision of the numbers in Terraform, in bits
const PRECISION: usize = 512;
/// The results are computed with more bits, and then rounded by [`Number::new`]
///
/// With at least `2 * PRECISION + 2` bits, rounding twice gives the same result as rounding once
/// for the operations and the square root.
const COMPUTE: Context<HalfEven> = Context::new(2 * PRECISION + 2);

/// Number with the precision of Terraform: a binary floating-point number of 512 bits, so about 154 digits
///
/// An `f64` is not exactly the number of the configuration: `0.1` is in fact 0.1000000000000000055...,
/// so `ceil(0.1 * 10)` is 2 if it comes from an attribute that is an `f64`, and 1 if it is a [`Number`].
/// The numbers that an `f64` cannot hold, like an integer over 2^53, are refused when they are decoded.
///
/// The operations give the same results as in the configuration, and accept the integers:
///
/// ```
/// use tf_provider::value::Number;
///
/// let price: Number = "0.1".parse()?;
/// assert_eq!(&price + "0.2".parse::<Number>()?, "0.3".parse()?);
/// assert_eq!((price * 25).to_string(), "2.5");
/// assert_eq!(u8::try_from(&(Number::from(10) / 2)), Ok(5));
/// assert_eq!(Number::from(1) / 3 * 3, 1.into());
/// # Ok::<(), tf_provider::value::number::NumberError>(())
/// ```
///
/// Like for the integers of Rust, a division by zero panics: see [`checked_div`](Self::checked_div).
///
/// There is no infinity, and no NaN: the mathematical functions return [`None`] when they have no result,
/// or when it is too large. They are more precise than the functions `log` and `pow` of Terraform,
/// that compute with an `f64`, so their results can be different:
///
/// ```
/// use tf_provider::value::Number;
///
/// assert_eq!(Number::from(16).sqrt(), Some(4.into()));
/// assert_eq!(Number::from(-1).sqrt(), None);
/// assert_eq!(Number::from(2).pow(100).unwrap().to_string(), "1267650600228229401496703205376");
/// assert_eq!(Number::pi().to_f64(), std::f64::consts::PI);
/// ```
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Number(Repr);

/// An integer that fits is always an `Integer`, so that equal numbers have the same representation
#[derive(Clone, PartialEq, Eq)]
enum Repr {
    Integer(i64),
    /// Always finite, and rounded to the precision of Terraform
    Float(Float<2>),
}
use Repr::Integer;

impl Hash for Repr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Integer(value) => value.hash(state),
            Repr::Float(value) => (value.significand(), value.exponent()).hash(state),
        }
    }
}

/// Error for a text, or a float, that is not a decimal number, or for a number that does not fit in an integer
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumberError(String);

impl NumberError {
    fn not_a_number(value: impl fmt::Display) -> Self {
        Self(format!("`{value}` is not a decimal number"))
    }
}
impl fmt::Display for NumberError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NumberError {}

/// Is the text a decimal number, without any exponent
pub(crate) fn is_number(text: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit());
    let text = text.strip_prefix('-').unwrap_or(text);
    match text.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(text),
    }
}

/// The integer, if it has at most 128 bits, or a bit more
fn to_integer(value: &Float<2>) -> Option<IBig> {
    if value.significand().is_zero() {
        return Some(IBig::ZERO);
    }
    let exponent = usize::try_from(value.exponent()).ok()?;
    (exponent <= 128).then(|| value.significand() << exponent)
}

impl Number {
    /// Nearest number, or [`None`] if the value is infinite
    fn new(value: Binary) -> Option<Self> {
        if value.repr().is_infinite() {
            return None;
        }
        let value = value.with_precision(PRECISION).value().into_repr();
        // The exponent has 32 bits in Terraform
        let size = value.exponent().saturating_add_unsigned(value.digits());
        if size > i32::MAX as isize {
            return None;
        } else if size < i32::MIN as isize {
            return Some(Self::default());
        }
        let integer = to_integer(&value).and_then(|value| value.try_into().ok());
        Some(Self(integer.map_or(Repr::Float(value), Integer)))
    }

    fn from_result(result: FpResult<Binary>) -> Option<Self> {
        match result {
            Ok(value) => Self::new(value.value()),
            Err(FpError::Underflow(_)) => Some(Self::default()),
            Err(_) => None,
        }
    }

    /// Nearest number of `digits * 10^exponent`, the exponent being negative
    fn from_decimal(digits: IBig, exponent: isize) -> Option<Self> {
        let scale = IBig::from(10).pow(exponent.unsigned_abs());
        // It is rounded only once, because the digits can be more precise than a number
        let context = Context::new(PRECISION);
        Self::from_result(context.div(&digits.into(), &scale.into()))
    }

    /// Shortest decimal number that gives the same number
    fn to_decimal(value: &Float<2>) -> Float<10> {
        let (digits, exponent) = value.clone().into_parts();
        let exact = match usize::try_from(exponent) {
            Ok(exponent) => Decimal::from_parts(digits << exponent, 0),
            Err(_) => {
                let scale = IBig::from(5).pow(exponent.unsigned_abs());
                Decimal::from_parts(digits * scale, exponent)
            }
        };
        let round = |digits| exact.clone().with_precision(digits).value().into_repr();
        // The decimal numbers of 153 digits are all different with 512 bits,
        // and 156 digits are enough for all the numbers
        (153..156)
            .map(round)
            .find(|decimal| {
                let (digits, exponent) = decimal.clone().into_parts();
                let same = match usize::try_from(exponent) {
                    Ok(exponent) => Self::new(Binary::from(digits * IBig::from(10).pow(exponent))),
                    Err(_) => Self::from_decimal(digits, exponent),
                };
                same.is_some_and(|same| same.to_float() == *value)
            })
            .unwrap_or_else(|| round(156))
    }

    fn to_float(&self) -> Float<2> {
        match &self.0 {
            Integer(value) => IBig::from(*value).into(),
            Repr::Float(value) => value.clone(),
        }
    }

    /// Nearest floating-point number, that can lose digits
    pub fn to_f64(&self) -> f64 {
        match &self.0 {
            Integer(value) => *value as f64,
            Repr::Float(value) => value.to_f64().value(),
        }
    }

    /// Is it a whole number
    pub fn is_integer(&self) -> bool {
        match &self.0 {
            Integer(_) => true,
            Repr::Float(value) => value.is_int(),
        }
    }

    /// Absolute value
    pub fn abs(&self) -> Self {
        if *self < Self::default() {
            -self
        } else {
            self.clone()
        }
    }

    /// The integers are computed directly if their result fits
    fn compute(
        &self,
        rhs: &Self,
        integers: impl FnOnce(i64, i64) -> Option<i64>,
        floats: impl FnOnce(&Float<2>, &Float<2>) -> FpResult<Binary>,
    ) -> Option<Self> {
        if let (Integer(lhs), Integer(rhs)) = (&self.0, &rhs.0)
            && let Some(result) = integers(*lhs, *rhs)
        {
            return Some(Self(Integer(result)));
        }
        Self::from_result(floats(&self.to_float(), &rhs.to_float()))
    }

    fn round_with(&self, round: impl FnOnce(&Binary) -> Binary) -> Self {
        match &self.0 {
            Integer(_) => self.clone(),
            Repr::Float(value) => {
                let value = Binary::from_repr(value.clone(), COMPUTE);
                Self::new(round(&value)).expect(FINITE)
            }
        }
    }

    /// Integer part of the number
    pub fn trunc(&self) -> Self {
        self.round_with(Binary::trunc)
    }

    /// Largest integer that is not greater than the number
    pub fn floor(&self) -> Self {
        self.round_with(Binary::floor)
    }

    /// Smallest integer that is not less than the number
    pub fn ceil(&self) -> Self {
        self.round_with(Binary::ceil)
    }

    /// Nearest integer, the farthest from zero if there are two, like for an `f64`
    pub fn round(&self) -> Self {
        self.round_with(Binary::round)
    }

    /// Quotient, or [`None`] if the divisor is zero
    pub fn checked_div(&self, rhs: impl Into<Self>) -> Option<Self> {
        let exact = |lhs: i64, rhs| (lhs.checked_rem(rhs)? == 0).then(|| lhs / rhs);
        self.compute(&rhs.into(), exact, |lhs, rhs| COMPUTE.div(lhs, rhs))
    }

    /// Square root, or [`None`] for a negative number
    pub fn sqrt(&self) -> Option<Self> {
        Self::from_result(COMPUTE.sqrt(&self.to_float()))
    }

    /// Cube root
    pub fn cbrt(&self) -> Self {
        Self::from_result(COMPUTE.cbrt(&self.to_float())).expect(FINITE)
    }

    /// Power, or [`None`] if it does not exist, like a fractional power of a negative number
    pub fn pow(&self, exponent: impl Into<Self>) -> Option<Self> {
        let base = self.to_float();
        Self::from_result(match exponent.into().0 {
            Integer(exponent) => COMPUTE.powi(&base, exponent.into()),
            Repr::Float(exponent) => COMPUTE.powf(&base, &exponent, None),
        })
    }

    /// Logarithm in any base, or [`None`] if the number, or the base, is not valid
    pub fn log(&self, base: impl Into<Self>) -> Option<Self> {
        let ln = |value: &Self| {
            let result = COMPUTE.ln(&value.to_float(), None).ok()?;
            Some(result.value().into_repr()).filter(Float::is_finite)
        };
        Self::from_result(COMPUTE.div(&ln(self)?, &ln(&base.into())?))
    }

    /// Pi
    pub fn pi() -> Self {
        Self::new(COMPUTE.pi(None).value()).expect(FINITE)
    }
}

const FINITE: &str = "the result is always finite";

macro_rules! functions {
    ($Output:ty, $output:expr; $($(#[$doc:meta])* $name:ident;)*) => {
        impl Number {
            $($(#[$doc])*
            pub fn $name(&self) -> $Output {
                $output(Number::from_result(COMPUTE.$name(&self.to_float(), None)))
            })*
        }
    };
}
functions! { Option<Number>, std::convert::identity;
    /// Exponential, or [`None`] if it is too large
    exp;
    /// Natural logarithm, or [`None`] if the number is not positive
    ln;
    /// Logarithm in base 2, or [`None`] if the number is not positive
    log2;
    /// Logarithm in base 10, or [`None`] if the number is not positive
    log10;
    /// Arcsine in radians, or [`None`] if the number is not between -1 and 1
    asin;
    /// Arccosine in radians, or [`None`] if the number is not between -1 and 1
    acos;
    /// Hyperbolic sine, or [`None`] if it is too large
    sinh;
    /// Hyperbolic cosine, or [`None`] if it is too large
    cosh;
    /// Inverse hyperbolic cosine, or [`None`] if the number is less than 1
    acosh;
    /// Inverse hyperbolic tangent, or [`None`] if the number is not strictly between -1 and 1
    atanh;
}
functions! { Number, |result: Option<Number>| result.expect(FINITE);
    /// Sine of an angle in radians
    sin;
    /// Cosine of an angle in radians
    cos;
    /// Tangent of an angle in radians
    tan;
    /// Arctangent in radians
    atan;
    /// Hyperbolic tangent
    tanh;
    /// Inverse hyperbolic sine
    asinh;
}

impl Default for Number {
    fn default() -> Self {
        Self(Integer(0))
    }
}

const NO_RESULT: &str = "division by zero, or result that is too large";

macro_rules! operators {
    ($($Op:ident $op:ident $Assign:ident $assign:ident $result:expr;)*) => {
        $(impl<T: Into<Number>> $Op<T> for &Number {
            type Output = Number;

            fn $op(self, rhs: T) -> Number {
                let result: fn(&Number, &Number) -> Option<Number> = $result;
                result(self, &rhs.into()).expect(NO_RESULT)
            }
        }
        impl<T: Into<Number>> $Op<T> for Number {
            type Output = Number;

            fn $op(self, rhs: T) -> Number {
                (&self).$op(rhs)
            }
        }
        impl<T: Into<Number>> $Assign<T> for Number {
            fn $assign(&mut self, rhs: T) {
                *self = (&*self).$op(rhs);
            }
        })*
    };
}
operators! {
    Add add AddAssign add_assign |lhs, rhs| lhs.compute(rhs, i64::checked_add, |lhs, rhs| COMPUTE.add(lhs, rhs));
    Sub sub SubAssign sub_assign |lhs, rhs| lhs.compute(rhs, i64::checked_sub, |lhs, rhs| COMPUTE.sub(lhs, rhs));
    Mul mul MulAssign mul_assign |lhs, rhs| lhs.compute(rhs, i64::checked_mul, |lhs, rhs| COMPUTE.mul(lhs, rhs));
    Div div DivAssign div_assign |lhs, rhs| lhs.checked_div(rhs);
    Rem rem RemAssign rem_assign |lhs, rhs| Some(lhs - lhs.checked_div(rhs)?.trunc() * rhs);
}

impl Neg for &Number {
    type Output = Number;

    fn neg(self) -> Number {
        Number::default() - self
    }
}
impl Neg for Number {
    type Output = Number;

    fn neg(self) -> Number {
        -&self
    }
}

impl PartialOrd for Number {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Number {
    fn cmp(&self, other: &Self) -> Ordering {
        match (&self.0, &other.0) {
            (Integer(lhs), Integer(rhs)) => lhs.cmp(rhs),
            _ => self.to_float().cmp(&other.to_float()),
        }
    }
}
impl FromStr for Number {
    type Err = NumberError;

    fn from_str(text: &str) -> Result<Self, NumberError> {
        if !is_number(text) {
            return Err(NumberError::not_a_number(text));
        }
        if let Ok(value) = text.parse() {
            return Ok(Self(Integer(value)));
        }
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let digits = format!("{whole}{fraction}").parse();
        let digits = digits.map_err(|_| NumberError::not_a_number(text))?;
        let number = Self::from_decimal(digits, -(fraction.len() as isize));
        number.ok_or_else(|| NumberError::not_a_number(text))
    }
}

/// Shortest decimal representation that gives the same number, without any exponent, like in Terraform
impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match &self.0 {
            Integer(value) => return value.fmt(f),
            Repr::Float(value) => value,
        };
        let (digits, exponent) = Self::to_decimal(value).into_parts();
        let digits = digits.to_string();
        let digits = digits.trim_start_matches('-');
        let count = exponent.unsigned_abs();
        let text = if exponent >= 0 {
            format!("{digits}{}", "0".repeat(count))
        } else {
            let digits = format!("{digits:0>0$}", count + 1);
            let (whole, fraction) = digits.split_at(digits.len() - count);
            format!("{whole}.{fraction}")
        };
        f.pad_integral(*self >= Self::default(), "", &text)
    }
}
impl fmt::Debug for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Number that is displayed for this float: `0.1`, and not its exact value
///
/// The infinities, and what is not a number, are refused.
impl TryFrom<f64> for Number {
    type Error = NumberError;

    fn try_from(value: f64) -> Result<Self, NumberError> {
        // The integers are compared exactly by Terraform, unlike the other numbers
        if value.fract() == 0.0 {
            format!("{value:.0}").parse()
        } else {
            value.to_string().parse()
        }
    }
}

impl From<&Number> for Number {
    fn from(value: &Number) -> Self {
        value.clone()
    }
}

macro_rules! integers {
    ($($ty:ty),*) => {
        $(impl From<$ty> for Number {
            fn from(value: $ty) -> Self {
                match value.try_into() {
                    Ok(value) => Self(Integer(value)),
                    Err(_) => Self::new(IBig::from(value).into()).expect(FINITE),
                }
            }
        }
        impl TryFrom<&Number> for $ty {
            type Error = NumberError;

            fn try_from(value: &Number) -> Result<Self, NumberError> {
                let integer = match &value.0 {
                    Integer(value) => (*value).try_into().ok(),
                    Repr::Float(value) => to_integer(value).and_then(|value| value.try_into().ok()),
                };
                integer.ok_or_else(|| NumberError(format!("{value} does not fit in the type `{}`", stringify!($ty))))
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
        match &self.0 {
            Integer(value) => serializer.serialize_i64(*value),
            Repr::Float(_) => serializer.collect_str(self),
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

    fn number(text: &str) -> Number {
        text.parse().unwrap()
    }

    #[test]
    fn text() {
        for (text, expected) in [
            ("0", "0"),
            ("-0.0", "0"),
            ("007.50", "7.5"),
            ("-0.10", "-0.1"),
            ("0.00000000012", "0.00000000012"),
            (
                "-123456789012345678901234567890.5",
                "-123456789012345678901234567890.5",
            ),
            ("100000000000000000000000000", "100000000000000000000000000"),
        ] {
            assert_eq!(number(text).to_string(), expected);
        }
        for text in [
            "", "-", "+1", ".5", "1.", "1e3", "0x1", "NaN", "1.2.3", " 1",
        ] {
            assert!(text.parse::<Number>().is_err(), "{text}");
        }
        assert_eq!(Number::try_from(0.1).unwrap(), number("0.1"));
        assert_eq!(
            Number::try_from(1e23).unwrap().to_string(),
            "99999999999999991611392"
        );
        assert!(Number::try_from(f64::NAN).is_err());
        assert!(Number::try_from(f64::INFINITY).is_err());
    }

    /// The results are the ones of `terraform console`
    #[test]
    fn operations() {
        assert_ne!(number("1.1") * number("1.1"), number("1.21"));
        let third = Number::from(1) / 3;
        assert_eq!(third.to_string(), format!("0.{}5", "3".repeat(154)));
        assert_eq!(third * 3, 1.into());

        assert_eq!(number("5.5") % 2, number("1.5"));
        assert_eq!(-number("5.5") % 2, number("-1.5"));
        assert_eq!(number("-5.5").abs(), number("5.5"));
        assert_eq!(number("-0.3").round(), 0.into());
        assert_eq!(number("-2.5").round(), (-3).into());
    }

    #[test]
    fn no_result() {
        assert_eq!(Number::from(1).checked_div(0), None);
        assert_eq!(Number::from(-1).sqrt(), None);
        assert_eq!(Number::default().ln(), None);
    }

    /// The exact result is just above the middle of two numbers: it must not be rounded twice
    #[test]
    fn rounding() {
        let step = Number::from(2).pow(-511).unwrap();
        let half = Number::from(2).pow(-512).unwrap();
        let more = &half + Number::from(2).pow(-1000).unwrap();
        assert_eq!(half + 1, 1.into());
        assert_eq!(more + 1, step + 1);
    }

    /// The representation is the same when the limits of the integers are crossed, in both directions
    #[test]
    fn large_integers() {
        let max = Number::from(i64::MAX);
        let over = &max + 1;
        assert_eq!(over, Number::from(1u64 << 63));
        assert_eq!(over.to_string(), "9223372036854775808");
        assert_eq!(u64::try_from(&over), Ok(1 << 63));
        assert!(i64::try_from(&over).is_err());
        assert_eq!(over.clone() - 1, max);
        assert!(over > max);
        assert_eq!(Number::from(i64::MIN) / -1, over);
        assert_eq!(Number::from(i64::MIN) % number("-1"), 0.into());
        assert_eq!(-over, i64::MIN.into());
        assert_eq!(u128::try_from(&Number::from(u128::MAX)), Ok(u128::MAX));
        assert!(u8::try_from(&number("1.5")).is_err());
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
