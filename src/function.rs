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

//! [`Function`] module
use std::slice;

use async_trait::async_trait;
use serde::{
    Deserialize, Serialize,
    de::{self, value::BorrowedStrDeserializer},
    forward_to_deserialize_any,
};

use crate::{
    __private::{ARGUMENTS, VARIADIC},
    Diagnostics,
    attribute_path::AttributePathStep,
    encoding::raw::RawValue,
    schema::FunctionSchema,
};

#[async_trait]
/// Trait for implementing a function with automatic serialization/deserialization
///
/// See also: [`DynamicFunction`]
pub trait Function: Send + Sync {
    /// Function Input
    ///
    /// The input will be automatically serialized/deserialized at the border of the request.
    /// The arguments are the fields of a structure, or the elements of a tuple or a [`Vec`].
    ///
    /// The schema can be deduced from a structure that derives `Schema`, see [`FunctionSchema::of`].
    type Input<'a>: Deserialize<'a> + Send;

    /// Function Output
    ///
    /// The output will be automatically serialized/deserialized at the border of the request.
    type Output<'a>: Serialize + Send;

    /// Get the schema of the function
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured when getting back the schema
    ///
    /// # Remarks
    ///
    /// The return is ignored if there is an error in diagnostics.
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    fn schema(&self, diags: &mut Diagnostics) -> Option<FunctionSchema>;

    /// Call Function
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured when calling the function
    /// * `params` - Function parameters packed into the input type
    ///
    /// # Remarks
    ///
    /// The return is ignored if there is an error in diagnostics.
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    ///
    /// The protocol cannot carry warnings for functions:
    /// a warning in diagnostics makes the call fail, even if there is no error.
    ///
    /// The path of a diagnostic starts with the argument: either its index, or its name in the schema.
    /// The input can thus be validated with [`ValueLike::validate`](crate::schema::ValueLike::validate).
    async fn call<'a>(
        &self,
        diags: &mut Diagnostics,
        params: Self::Input<'a>,
    ) -> Option<Self::Output<'a>>;
}

#[async_trait]
/// Trait for implementing a function *without* automatic serialization/deserialization
///
/// See also: [`Function`]
pub trait DynamicFunction: Send + Sync {
    /// Get the schema of the function
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured when getting back the schema
    ///
    /// # Remarks
    ///
    /// The return is ignored if there is an error in diagnostics.
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    fn schema(&self, diags: &mut Diagnostics) -> Option<FunctionSchema>;

    /// Call Function
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors that occured when calling the function
    /// * `params` - Function parameters
    ///
    /// # Remarks
    ///
    /// The return is ignored if there is an error in diagnostics.
    /// If the return is [`None`], an ad-hoc error is added to diagnostics.
    ///
    /// The protocol cannot carry warnings for functions:
    /// a warning in diagnostics makes the call fail, even if there is no error.
    async fn call<'a>(&self, diags: &mut Diagnostics, params: Vec<RawValue>) -> Option<RawValue>;
}

#[async_trait]
impl<T: Function> DynamicFunction for T {
    /// Get the schema of the function
    fn schema(&self, diags: &mut Diagnostics) -> Option<FunctionSchema> {
        <T as Function>::schema(self, diags)
    }
    /// CallFunction
    async fn call<'a>(&self, diags: &mut Diagnostics, params: Vec<RawValue>) -> Option<RawValue> {
        let mut decoder = Decoder {
            params: &params,
            index: 0,
        };
        match Deserialize::deserialize(&mut decoder) {
            Ok(_) if !decoder.params.is_empty() => {
                diags.function_error(
                    decoder.index as i64,
                    "Provider Bug: Argument is not read by the function",
                );
                None
            }
            Ok(params) => {
                let value = <T as Function>::call(self, diags, params).await;
                locate_arguments(diags, || {
                    <T as Function>::schema(self, &mut Diagnostics::default())
                });
                RawValue::serialize(diags, &value?)
            }
            Err(DecoderError::UnsupportedFormat) => {
                diags.root_error("Provider Bug: Unsupported format", "This is a provider bug.\nThe input type is not a struct, a vec, or a tuple.\nTherefore, it can not be parsed as a list of arguments.");
                None
            }
            Err(DecoderError::Argument(index, msg)) => {
                diags.function_error(index as i64, msg);
                None
            }
            Err(DecoderError::Custom(msg)) => {
                diags.root_error_short(msg);
                None
            }
        }
    }
}

impl<T: Function + 'static> From<T> for Box<dyn DynamicFunction> {
    fn from(value: T) -> Self {
        Box::new(value)
    }
}

/// Replace the names of the arguments by their positions, as Terraform only knows the latter
///
/// The names come from the validation of the input.
fn locate_arguments(diags: &mut Diagnostics, schema: impl FnOnce() -> Option<FunctionSchema>) {
    use AttributePathStep::{Attribute, Index};

    let all = diags.errors.iter_mut().chain(&mut diags.warnings);
    let mut named = all
        .map(|diag| &mut diag.attribute.steps)
        .filter(|steps| matches!(steps[..], [Attribute(_), ..]))
        .peekable();
    if named.peek().is_none() {
        return;
    }
    let Some(FunctionSchema {
        parameters,
        variadic,
        ..
    }) = schema()
    else {
        return;
    };
    for steps in named {
        let Attribute(name) = &steps[0] else { continue };
        let index = if let Some(index) = parameters.iter().position(|param| param.name == *name) {
            index as i64
        } else if variadic.as_ref().is_some_and(|param| param.name == *name) {
            // Each element is an argument
            let mut index = parameters.len() as i64;
            if let Some(Index(element)) = steps.get(1) {
                index += element;
                steps.remove(1);
            }
            index
        } else {
            continue;
        };
        steps[0] = Index(index);
    }
}

struct Decoder<'de> {
    params: &'de [RawValue],
    index: usize,
}

#[derive(Debug, PartialEq)]
enum DecoderError {
    /// The input type is not a list of arguments
    UnsupportedFormat,
    Argument(usize, String),
    Custom(String),
}

impl std::fmt::Display for DecoderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedFormat => f.write_str("Bad format"),
            Self::Argument(_, msg) | Self::Custom(msg) => f.write_str(msg),
        }
    }
}
impl std::error::Error for DecoderError {}

impl de::Error for DecoderError {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self::Custom(msg.to_string())
    }
    /// The arguments are always given as a sequence, and have their own errors
    fn invalid_type(_: de::Unexpected, _: &dyn de::Expected) -> Self {
        Self::UnsupportedFormat
    }
}

impl<'de> de::Deserializer<'de> for &mut Decoder<'de> {
    type Error = DecoderError;

    fn deserialize_any<V: de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_seq(self)
    }

    fn deserialize_struct<V: de::Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        let (names, variadic) = match fields {
            [ARGUMENTS, names @ ..] => (names, None),
            [VARIADIC, names @ .., last] => (names, Some(*last)),
            _ => return visitor.visit_seq(self),
        };
        visitor.visit_map(Named {
            decoder: self,
            names: names.iter(),
            variadic,
        })
    }

    fn deserialize_unit<V: de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: de::Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }

    fn deserialize_newtype_struct<V: de::Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option
        seq tuple tuple_struct map enum identifier ignored_any
    }
}

impl<'de> de::SeqAccess<'de> for Decoder<'de> {
    type Error = DecoderError;

    fn next_element_seed<T: de::DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Self::Error> {
        let Some((param, params)) = self.params.split_first() else {
            return Ok(None);
        };
        let index = self.index;
        self.index += 1;
        self.params = params;
        match param.decode(seed) {
            Ok(value) => Ok(Some(value)),
            Err((path, message)) => {
                let message = if path.steps.is_empty() {
                    message
                } else {
                    format!("could not decode `{path}`: {message}")
                };
                Err(DecoderError::Argument(index, message))
            }
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.params.len())
    }
}

/// Arguments with the names of the fields
struct Named<'a, 'de> {
    decoder: &'a mut Decoder<'de>,
    names: slice::Iter<'static, &'static str>,
    /// Name of all the remaining arguments
    variadic: Option<&'static str>,
}

impl<'de> de::MapAccess<'de> for Named<'_, 'de> {
    type Error = DecoderError;

    fn next_key_seed<K: de::DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        if self.decoder.params.is_empty() {
            return Ok(None);
        }
        let name = self.names.next().copied().or(self.variadic);
        name.map(|name| seed.deserialize(BorrowedStrDeserializer::new(name)))
            .transpose()
    }

    fn next_value_seed<T: de::DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<T::Value, Self::Error> {
        let value = de::SeqAccess::next_element_seed(self.decoder, seed)?;
        value.ok_or_else(|| de::Error::custom("missing argument"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AttributePath,
        schema::{Schema, ValueLike, types::Number},
        tfplugin6::FunctionError,
    };

    fn decode<'a, T: Deserialize<'a>>(params: &'a [RawValue]) -> (Result<T, DecoderError>, usize) {
        let mut decoder = Decoder { params, index: 0 };
        let result = T::deserialize(&mut decoder);
        (result, decoder.params.len())
    }

    #[test]
    fn decode_unit() {
        let (result, remaining) = decode::<()>(&[]);
        assert!(result.is_ok());
        assert_eq!(remaining, 0);
    }

    struct First;

    #[async_trait]
    impl Function for First {
        type Input<'a> = (i64,);
        type Output<'a> = i64;

        fn schema(&self, _diags: &mut Diagnostics) -> Option<FunctionSchema> {
            Some(Default::default())
        }
        async fn call<'a>(&self, _diags: &mut Diagnostics, params: (i64,)) -> Option<i64> {
            Some(params.0)
        }
    }

    #[test]
    fn extra_arguments_are_rejected() {
        let call = |params: Vec<RawValue>| {
            let mut diags = Diagnostics::default();
            let result =
                futures::executor::block_on(DynamicFunction::call(&First, &mut diags, params));
            (result, diags.errors.len())
        };
        let arg = |n| RawValue::MessagePack(vec![n]);

        assert_eq!(call(vec![arg(1)]), (Some(arg(1)), 0));
        assert_eq!(call(vec![arg(1), arg(2)]), (None, 1));
    }

    /// The names of the arguments are replaced by their positions
    #[test]
    fn validated_arguments() {
        #[derive(Schema)]
        struct Args {
            first: i64,
            #[tf(rename = "other")]
            ports: Vec<Port>,
            #[tf(variadic, validate = not_empty)]
            rest: Vec<Port>,
        }
        #[derive(Serialize, Deserialize)]
        struct Port(u16);
        impl ValueLike for Port {
            type Type = Number;
            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                if self.0 == 0 {
                    diags.error_short("zero", path);
                }
            }
        }
        fn not_empty(rest: &[Port], diags: &mut Diagnostics, path: AttributePath) {
            if rest.is_empty() {
                diags.error_short("empty", path);
            }
        }

        struct Validated;
        #[async_trait]
        impl Function for Validated {
            type Input<'a> = Args;
            type Output<'a> = i64;

            fn schema(&self, _diags: &mut Diagnostics) -> Option<FunctionSchema> {
                Some(FunctionSchema::of::<Args, i64>())
            }
            async fn call<'a>(&self, diags: &mut Diagnostics, args: Args) -> Option<i64> {
                args.validate(diags, AttributePath::root());
                Some(args.first)
            }
        }

        let error = |params: &[&str]| {
            let params = params.iter().map(|json| RawValue::Json((*json).into()));
            let mut diags = Diagnostics::default();
            let call = DynamicFunction::call(&Validated, &mut diags, params.collect());
            futures::executor::block_on(call);
            Option::<FunctionError>::from(diags).map(|error| (error.function_argument, error.text))
        };
        let expected = |index, text: &str| Some((index, text.to_string()));

        assert_eq!(error(&["1", "[2]", "3"]), None);
        assert_eq!(
            error(&["1", "[2, 0]", "3"]),
            expected(Some(1), "in `[1]`: zero")
        );
        assert_eq!(error(&["1", "[]", "3", "0"]), expected(Some(3), "zero"));
        // Terraform still gives the name of the argument
        assert_eq!(error(&["1", "[]"]), expected(Some(2), "empty"));
        assert_eq!(
            error(&["1", "[0]", "0"]),
            expected(None, "Argument #2: in `[0]`: zero\nArgument #3: zero")
        );
    }

    #[test]
    fn arguments_are_decoded_like_states() {
        let json = |json: &str| RawValue::Json(json.into());

        let (result, _) = decode::<(Option<i64>, i64)>(&[RawValue::MessagePack(vec![]), json("2")]);
        assert_eq!(result.unwrap(), (None, 2));

        let error = |params: &[RawValue]| decode::<(i64, i64)>(params).0.unwrap_err();
        assert!(matches!(
            error(&[json("1"), json("2 3")]),
            DecoderError::Argument(1, message) if message.starts_with("trailing characters")
        ));
        assert!(matches!(
            error(&[json("null"), json("2")]),
            DecoderError::Argument(0, message) if message.starts_with("invalid type: null")
        ));
        let error = decode::<(Vec<Vec<i64>>,)>(&[json("[[1], [2, null]]")]).0;
        assert!(matches!(
            error.unwrap_err(),
            DecoderError::Argument(0, message) if message.starts_with("could not decode `[1][1]`: invalid type: null")
        ));
        let error = |params: &[RawValue]| decode::<(i64, i64)>(params).0.unwrap_err();
        assert!(matches!(
            error(&[json("1")]),
            DecoderError::Custom(message) if message.starts_with("invalid length 1")
        ));
    }

    #[test]
    fn input_must_be_a_list() {
        let params = [RawValue::Json("1".into())];
        let unsupported = |error| matches!(error, DecoderError::UnsupportedFormat);
        assert!(unsupported(decode::<i64>(&params).0.unwrap_err()));
        assert!(unsupported(decode::<Option<i64>>(&params).0.unwrap_err()));
        assert!(decode::<Vec<i64>>(&params).0.is_ok());
    }

    /// The structures that derive `Schema` receive the arguments by position
    #[test]
    fn derived_structures() {
        #[derive(Schema, PartialEq, Debug)]
        struct Two {
            #[tf(rename = "first")]
            a: i64,
            b: Option<i64>,
        }
        #[derive(Schema, PartialEq, Debug)]
        struct Rest<'a> {
            a: i64,
            #[tf(variadic)]
            rest: Vec<Option<&'a str>>,
        }
        #[derive(Schema, PartialEq, Debug)]
        struct Empty {}
        /// The aliases of serde are not arguments
        #[derive(Deserialize, PartialEq, Debug)]
        struct Aliased {
            #[serde(alias = "c")]
            a: i64,
            b: i64,
        }

        let args = |list: &[&str]| -> Vec<_> {
            let list = list.iter();
            list.map(|json| RawValue::Json((*json).into())).collect()
        };
        let one = args(&["1"]);
        let two = args(&["1", "null"]);
        let more = args(&["1", "null", "\"a\""]);

        assert_eq!(decode(&two), (Ok(Two { a: 1, b: None }), 0));
        assert_eq!(decode(&more), (Ok(Two { a: 1, b: None }), 1));
        assert_eq!(decode(&[]), (Ok(Empty {}), 0));
        assert_eq!(decode(&one), (Ok(Empty {}), 1));
        assert_eq!(decode(&args(&["1", "2"])), (Ok(Aliased { a: 1, b: 2 }), 0));

        let rest = |rest| (Ok(Rest { a: 1, rest }), 0);
        assert_eq!(decode(&one), rest(vec![]));
        assert_eq!(decode(&more), rest(vec![None, Some("a")]));

        let missing = DecoderError::Custom("missing field `b`".into());
        assert_eq!(decode::<Two>(&one).0, Err(missing));
        let index = |error| match error {
            DecoderError::Argument(index, _) => Some(index),
            _ => None,
        };
        let error = decode::<Two>(&args(&["null", "1"])).0.unwrap_err();
        assert_eq!(index(error), Some(0));
        let error = decode::<Rest>(&args(&["1", "\"a\"", "2"])).0.unwrap_err();
        assert_eq!(index(error), Some(2));
    }
}
