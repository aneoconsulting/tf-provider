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

//! Deserialization of [`Value`] and [`ValueAny`]
//!
//! It could be derived with `#[serde(untagged)]`, but the actual errors would be lost,
//! as well as the path of the attributes where they occur.

use std::{collections::BTreeMap, fmt, marker::PhantomData};

use serde::{
    Deserialize, Deserializer,
    de::{
        Error, IgnoredAny, IntoDeserializer, MapAccess, SeqAccess, Visitor,
        value::{
            BorrowedBytesDeserializer, BorrowedStrDeserializer, BytesDeserializer,
            MapAccessDeserializer, SeqAccessDeserializer, UnitDeserializer,
        },
    },
    forward_to_deserialize_any,
};

use crate::{
    encoding::{VALUE_NAME, de::decode},
    schema::sealed::Untyped,
    value::{Value, ValueAny},
};

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Value<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let visitor = ValueVisitor {
            human_readable: deserializer.is_human_readable(),
            is_read: false,
            content: PhantomData,
        };
        deserializer.deserialize_newtype_struct(VALUE_NAME, visitor)
    }
}

/// Deserializer of an unknown value
pub(crate) fn unknown<'de, E: Error>(human_readable: bool) -> impl Deserializer<'de, Error = E> {
    Content(Unknown(PhantomData), human_readable)
}

/// Error whose message is not used
#[derive(Debug)]
struct Refused;

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the value is refused")
    }
}
impl std::error::Error for Refused {}
impl Error for Refused {
    fn custom<M: fmt::Display>(_: M) -> Self {
        Self
    }
}

struct ValueVisitor<T> {
    human_readable: bool,
    /// The value has been read, instead of its name
    is_read: bool,
    content: PhantomData<T>,
}

/// Deserialize the content of the value from what has already been read
macro_rules! visit_content {
    ($($visit:ident($type:ty) => $deserializer:expr;)*) => {
        $(
            fn $visit<E: Error>(self, value: $type) -> Result<Self::Value, E> {
                // The numbers can be sent as strings
                let content = Content($deserializer(value), self.human_readable);
                decode::<Untyped, _, _>(PhantomData, content).map(Value::Value)
            }
        )*
    };
}

impl<'de, T: Deserialize<'de>> Visitor<'de> for ValueVisitor<T> {
    type Value = Value<T>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a value")
    }

    visit_content! {
        visit_bool(bool) => IntoDeserializer::into_deserializer;
        visit_i64(i64) => IntoDeserializer::into_deserializer;
        visit_u64(u64) => IntoDeserializer::into_deserializer;
        visit_f64(f64) => IntoDeserializer::into_deserializer;
        visit_str(&str) => IntoDeserializer::into_deserializer;
        visit_borrowed_str(&'de str) => BorrowedStrDeserializer::new;
        visit_string(String) => IntoDeserializer::into_deserializer;
        visit_bytes(&[u8]) => BytesDeserializer::new;
        visit_borrowed_bytes(&'de [u8]) => BorrowedBytesDeserializer::new;
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        T::deserialize(Content(
            SeqAccessDeserializer::new(seq),
            self.human_readable,
        ))
        .map(Value::Value)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        T::deserialize(Content(
            MapAccessDeserializer::new(map),
            self.human_readable,
        ))
        .map(Value::Value)
    }
    fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
        self.visit_unit()
    }
    fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
        // The content itself might be nullable
        let content = T::deserialize(UnitDeserializer::<Refused>::new());
        Ok(content.map_or(Value::Null, Value::Value))
    }
    fn visit_some<D: Deserializer<'de>>(self, content: D) -> Result<Self::Value, D::Error> {
        T::deserialize(content).map(Value::Value)
    }
    /// Unknown values are encoded as a Message Pack extension, seen as a newtype
    fn visit_newtype_struct<D: Deserializer<'de>>(self, ext: D) -> Result<Self::Value, D::Error> {
        if !self.is_read {
            let is_read = true;
            return ext.deserialize_any(Self { is_read, ..self });
        }
        IgnoredAny::deserialize(ext)?;
        // The content itself might be able to be unknown
        let content = T::deserialize(unknown::<Refused>(self.human_readable));
        Ok(content.map_or(Value::Unknown, Value::Value))
    }
}

impl<'de> Deserialize<'de> for ValueAny {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ValueAnyVisitor)
    }
}

struct ValueAnyVisitor;

impl<'de> Visitor<'de> for ValueAnyVisitor {
    type Value = ValueAny;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a string, an integer, a boolean, a list, or a map")
    }

    fn visit_bool<E: Error>(self, value: bool) -> Result<Self::Value, E> {
        Ok(ValueAny::Bool(value))
    }
    fn visit_i64<E: Error>(self, value: i64) -> Result<Self::Value, E> {
        Ok(ValueAny::Number(value))
    }
    fn visit_u64<E: Error>(self, value: u64) -> Result<Self::Value, E> {
        i64::deserialize(value.into_deserializer()).map(ValueAny::Number)
    }
    fn visit_str<E: Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(ValueAny::String(value.into()))
    }
    fn visit_string<E: Error>(self, value: String) -> Result<Self::Value, E> {
        Ok(ValueAny::String(value))
    }
    fn visit_bytes<E: Error>(self, value: &[u8]) -> Result<Self::Value, E> {
        String::deserialize(BytesDeserializer::new(value)).map(ValueAny::String)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Vec::deserialize(SeqAccessDeserializer::new(seq)).map(ValueAny::List)
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        BTreeMap::deserialize(MapAccessDeserializer::new(map)).map(ValueAny::Map)
    }
    fn visit_none<E: Error>(self) -> Result<Self::Value, E> {
        Ok(ValueAny::Null)
    }
    fn visit_unit<E: Error>(self) -> Result<Self::Value, E> {
        Ok(ValueAny::Null)
    }
    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        ValueAny::deserialize(deserializer)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, ext: D) -> Result<Self::Value, D::Error> {
        IgnoredAny::deserialize(ext)?;
        Ok(ValueAny::Unknown)
    }
}

/// Deserializer of a value that is neither null nor unknown
///
/// The deserializers provided by [`serde::de::value`] do not support [`Option`], nor newtypes,
/// and are always human readable.
struct Content<D>(D, bool);

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Content<D> {
    type Error = D::Error;

    fn is_human_readable(&self) -> bool {
        self.1
    }
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        self.0.deserialize_any(visitor)
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, D::Error> {
        visitor.visit_some(self)
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, D::Error> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, D::Error> {
        self.0.deserialize_enum(name, variants, visitor)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

/// Deserializer of an unknown value
struct Unknown<E>(PhantomData<E>);

impl<'de, E: Error> Deserializer<'de> for Unknown<E> {
    type Error = E;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, E> {
        visitor.visit_newtype_struct(UnitDeserializer::new())
    }
    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

#[cfg(test)]
mod tests {
    use std::{fmt::Debug, net::IpAddr};

    use serde::{Serialize, de::DeserializeOwned};
    use serde_json::json;

    use super::*;
    use crate::{AttributePath, Diagnostics, RawValue};

    #[derive(Debug, PartialEq, Deserialize)]
    struct Rule {
        port: Value<i64>,
        name: Value<String>,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    struct State {
        rules: Value<Vec<Value<Rule>>>,
    }

    #[derive(Debug, PartialEq, Deserialize)]
    struct Newtype(String);

    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Protocol {
        Udp,
    }

    const UNKNOWN: [u8; 3] = [0xd4, 0, 0];

    fn decode<T: DeserializeOwned>(data: &[u8]) -> T {
        rmp_serde::from_slice(data).unwrap()
    }

    #[track_caller]
    fn check<T: DeserializeOwned + Debug + PartialEq>(json: serde_json::Value, expected: T) {
        assert_eq!(decode::<T>(&rmp_serde::to_vec(&json).unwrap()), expected);
        assert_eq!(serde_json::from_value::<T>(json).unwrap(), expected);
    }

    #[test]
    fn content() {
        check(json!(null), Value::<i64>::Null);
        check(json!(1), Value::Value(1i64));
        check(json!(-1), Value::Value(-1i8));
        check(json!(1), Value::Value(1f64));
        check(json!(1.5), Value::Value(1.5f64));
        check(json!(true), Value::Value(true));
        check(json!("a"), Value::Value("a".to_string()));
        check(json!("a"), Value::Value(Newtype("a".into())));
        check(json!("udp"), Value::Value(Protocol::Udp));
        check(json!(1), Value::Value(Some(1i64)));
        check(json!([1, null]), Value::Value(vec![Some(1i64), None]));
        let map = BTreeMap::from([("k".to_string(), Value::Value(1i64))]);
        check(json!({"k": 1}), Value::Value(map));
    }

    #[test]
    fn nested_nullable() {
        check(json!(null), Value::Value(Option::<i64>::None));
        check(json!(null), Value::Value(ValueAny::Null));
        assert_eq!(
            decode::<Value<ValueAny>>(&UNKNOWN),
            Value::Value(ValueAny::Unknown)
        );
    }

    #[test]
    fn unknown() {
        assert_eq!(decode::<Value<i64>>(&UNKNOWN), Value::Unknown);
        assert_eq!(decode::<Value<Rule>>(&UNKNOWN), Value::Unknown);
        // Unknown value with refinements
        let refined = [0xc7, 3, 12, 0x81, 1, 0xc2];
        assert_eq!(decode::<Value<String>>(&refined), Value::Unknown);
        // The whole extension must be consumed
        let list = [&[0x93][..], &UNKNOWN, &refined, &[1]].concat();
        assert_eq!(
            decode::<Value<Vec<Value<i64>>>>(&list),
            Value::Value(vec![Value::Unknown, Value::Unknown, Value::Value(1)])
        );
        assert_eq!(
            decode::<ValueAny>(&list),
            ValueAny::List(vec![
                ValueAny::Unknown,
                ValueAny::Unknown,
                ValueAny::Number(1)
            ])
        );
    }

    #[test]
    fn any() {
        let map = BTreeMap::from([
            ("b".to_string(), ValueAny::Bool(true)),
            ("n".to_string(), ValueAny::Null),
            ("s".to_string(), ValueAny::String("a".into())),
        ]);
        check(
            json!([{"b": true, "n": null, "s": "a"}, -1]),
            ValueAny::List(vec![ValueAny::Map(map), ValueAny::Number(-1)]),
        );
    }

    #[test]
    fn text_and_binary_representations() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Host {
            bare: IpAddr,
            value: Value<IpAddr>,
        }

        let mut diags = Diagnostics::default();
        let ip = IpAddr::from([1, 2, 3, 4]);
        let host = Value::Value(Host {
            bare: ip,
            value: Value::Value(ip),
        });

        // Terraform expects strings
        let state = RawValue::serialize(&mut diags, &host).unwrap();
        let json = json!({"bare": "1.2.3.4", "value": "1.2.3.4"});
        assert_eq!(
            state,
            RawValue::MessagePack(rmp_serde::to_vec(&json).unwrap())
        );
        assert_eq!(state.deserialize(&mut diags).as_ref(), Some(&host));

        // The encoding of the private states must not change
        let private = RawValue::serialize_private_state(&mut diags, &host).unwrap();
        assert_eq!(private, rmp_serde::to_vec_named(&host).unwrap());
        assert_eq!(
            RawValue::deserialize_private_state(&mut diags, &private),
            Some(host)
        );
        assert!(diags.errors.is_empty());
    }

    #[test]
    fn errors() {
        for (json, message, path) in [
            (
                json!({"rules": [null, {"port": "http", "name": "a"}]}),
                "invalid type: string \"http\", expected i64",
                AttributePath::new("rules").index(1).attribute("port"),
            ),
            (
                json!({"rules": [{"port": 1}]}),
                "missing field `name`",
                AttributePath::new("rules").index(0),
            ),
            (json!({}), "missing field `rules`", AttributePath::root()),
            // It must not be confused with an unknown value
            (
                json!({"rules": [{"port": [0, ""], "name": null}]}),
                "invalid type: sequence, expected i64",
                AttributePath::new("rules").index(0).attribute("port"),
            ),
        ] {
            for raw in [
                RawValue::MessagePack(rmp_serde::to_vec(&json).unwrap()),
                RawValue::Json(serde_json::to_vec(&json).unwrap()),
            ] {
                let mut diags = Diagnostics::default();
                assert_eq!(raw.deserialize::<Value<State>>(&mut diags), None);
                assert_eq!(diags.errors.len(), 1);
                let error = &diags.errors[0];
                assert!(error.summary.starts_with(message), "{}", error.summary);
                assert_eq!(error.attribute, path);
            }
        }
    }

    #[test]
    fn errors_in_variants() {
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Rule {
            Port(u16),
            Range { start: u16, end: u16 },
        }
        let json = json!([{"port": 80}, {"range": {"start": 1, "end": "a"}}]);
        for raw in [
            RawValue::MessagePack(rmp_serde::to_vec(&json).unwrap()),
            RawValue::Json(serde_json::to_vec(&json).unwrap()),
        ] {
            let mut diags = Diagnostics::default();
            assert_eq!(raw.deserialize::<Vec<Rule>>(&mut diags), None);
            let path = AttributePath::function_argument(1);
            assert_eq!(
                diags.errors[0].attribute,
                path.attribute("range").attribute("end")
            );
        }
    }
}
