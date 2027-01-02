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

//! Values that are sent along with their type

use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    ops::{Deref, DerefMut},
};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{
        Error as _, IgnoredAny, IntoDeserializer, MapAccess, SeqAccess, Visitor,
        value::{
            CowStrDeserializer, Error, MapAccessDeserializer, MapDeserializer, SeqDeserializer,
            UnitDeserializer,
        },
    },
    forward_to_deserialize_any,
};

use crate::{
    encoding::raw,
    schema::{AttributeLike, AttributeType, sealed::Type as _},
    utils::serde_unknown,
    value::ValueAny,
};

/// Value of a dynamic attribute, whose type is chosen by the user
///
/// Terraform sends the type along with the value, and refuses to have it changed:
/// `["a"]` is a tuple, and it is not the same value as `tolist(["a"])`.
/// The type is kept with the value, and it is used again as long as it matches.
/// Otherwise, it is deduced from the value, as if it was written in a configuration: a tuple, or an object.
///
/// `T` is the shape of the values that are accepted, the others being refused when they are decoded,
/// so they are reported during the validation.
/// It can be recursive, contrary to the types of the other attributes:
///
/// ```
/// use tf_provider::{schema::{AttributeType, Schema}, value::{Dynamic, Value, ValueList}};
///
/// #[derive(Schema)]
/// struct Tree {
///     name: Value<String>,
///     children: ValueList<Value<Tree>>,
/// }
///
/// #[derive(Schema)]
/// struct State {
///     tree: Dynamic<Value<Tree>>,
/// }
///
/// assert_eq!(Schema::of::<State>().block.attributes["tree"].attr_type, AttributeType::Any);
/// ```
///
/// As usual, `T` must support the null, and unknown values: they are not handled by [`Dynamic`].
/// Use [`ValueAny`] inside for the parts whose shape is not known,
/// or another [`Dynamic`] for the ones that must keep their own type when the rest is modified.
///
/// The type is encoded in JSON, whose depth is limited: a value nested over a few dozen levels cannot be decoded.
#[derive(Clone, Default)]
pub struct Dynamic<T = ValueAny> {
    /// Value, that can be modified
    pub value: T,
    /// Type sent by Terraform
    ty: Option<AttributeType>,
}

impl<T> Dynamic<T> {
    /// Value whose type is deduced
    pub const fn new(value: T) -> Self {
        Self { value, ty: None }
    }
}

impl<T> From<T> for Dynamic<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> Deref for Dynamic<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}
impl<T> DerefMut for Dynamic<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.value
    }
}

impl<T: fmt::Debug> fmt::Debug for Dynamic<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}
impl<T: fmt::Display> fmt::Display for Dynamic<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.fmt(f)
    }
}

/// The types are not compared
impl<T: PartialEq> PartialEq for Dynamic<T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}
impl<T: Eq> Eq for Dynamic<T> {}
impl<T: PartialOrd> PartialOrd for Dynamic<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.value.partial_cmp(&other.value)
    }
}
impl<T: Ord> Ord for Dynamic<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value.cmp(&other.value)
    }
}
impl<T: Hash> Hash for Dynamic<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.value.hash(state);
    }
}

impl<T: Serialize> Serialize for Dynamic<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let encoded = raw::to_vec(&self.value).map_err(S::Error::custom)?;
        let decode = || rmp_serde::from_slice::<Plain>(&encoded).map_err(S::Error::custom);
        let kept = match &self.ty {
            Some(ty) => decode()?.conform(ty).ok().map(|value| (ty.clone(), value)),
            None => None,
        };
        let (ty, value) = match kept {
            Some(kept) => kept,
            None => {
                let value = decode()?;
                if matches!(value, Plain::Null | Plain::Unknown) {
                    return value.serialize(serializer);
                }
                (value.ty(), value)
            }
        };
        (Plain::Type(ty), value).serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de> + AttributeLike> Deserialize<'de> for Dynamic<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let (ty, value) = match Plain::deserialize(deserializer)? {
            value @ (Plain::Null | Plain::Unknown) => (None, value),
            Plain::Dynamic(ty, value) => (Some(ty), *value),
            // `{"type": type, "value": value}` in JSON
            Plain::Map(mut pair) => {
                let mut field = |name| {
                    let value = pair.remove(name);
                    value.ok_or_else(|| D::Error::missing_field(name))
                };
                let Type(ty) = Type::deserialize(field("type")?).map_err(D::Error::custom)?;
                (Some(ty), field("value")?)
            }
            _ => return Err(D::Error::custom("expected a value with its type")),
        };
        let value = match &ty {
            Some(ty) => {
                let mut value = value.conform(ty).map_err(D::Error::custom)?;
                T::Type::SHAPE.complete(&mut value, ty);
                value
            }
            None => value,
        };
        // The errors can only be reported on the whole attribute
        let value = raw::decode(PhantomData, value).map_err(|(path, message)| {
            if path.steps.is_empty() {
                D::Error::custom(message)
            } else {
                D::Error::custom(format_args!("{message}, at `{path}`"))
            }
        })?;
        Ok(Self { value, ty })
    }
}

/// Type encoded by Terraform
struct Type(AttributeType);

impl<'de> Deserialize<'de> for Type {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TypeVisitor;
        impl<'de> Visitor<'de> for TypeVisitor {
            type Value = Type;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a Terraform type")
            }

            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Type, E> {
                Ok(Type(match name {
                    "string" => AttributeType::String,
                    "number" => AttributeType::Number,
                    "bool" => AttributeType::Bool,
                    "dynamic" => AttributeType::Any,
                    _ => return Err(E::custom(format_args!("unknown type `{name}`"))),
                }))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Type, A::Error> {
                fn argument<'de, T: Deserialize<'de>, A: SeqAccess<'de>>(
                    seq: &mut A,
                ) -> Result<T, A::Error> {
                    seq.next_element()?
                        .ok_or_else(|| A::Error::custom("incomplete type"))
                }
                let kind: Cow<str> = argument(&mut seq)?;
                let ty = match &*kind {
                    "list" => AttributeType::List(argument::<Type, _>(&mut seq)?.0.into()),
                    "set" => AttributeType::Set(argument::<Type, _>(&mut seq)?.0.into()),
                    "map" => AttributeType::Map(argument::<Type, _>(&mut seq)?.0.into()),
                    "tuple" => {
                        let types: Vec<Type> = argument(&mut seq)?;
                        AttributeType::Tuple(types.into_iter().map(|ty| ty.0).collect())
                    }
                    "object" => {
                        let types: HashMap<String, Type> = argument(&mut seq)?;
                        AttributeType::Object(types.into_iter().map(|(k, ty)| (k, ty.0)).collect())
                    }
                    _ => return Err(A::Error::custom(format_args!("unknown type `{kind}`"))),
                };
                // Terraform could add the list of the optional attributes of an object
                while seq.next_element::<Plain>()?.is_some() {}
                Ok(Type(ty))
            }
        }
        deserializer.deserialize_any(TypeVisitor)
    }
}

impl AttributeType {
    /// Type of an element of a list, a set, or a tuple
    pub(crate) fn element(&self, index: usize) -> &Self {
        match self {
            Self::List(ty) | Self::Set(ty) => ty,
            Self::Tuple(types) => types.get(index).unwrap_or(&Self::Any),
            _ => &Self::Any,
        }
    }

    /// Type of an attribute of an object, or an element of a map
    pub(crate) fn attribute(&self, name: &str) -> &Self {
        match self {
            Self::Map(ty) => ty,
            Self::Object(types) => types.get(name).unwrap_or(&Self::Any),
            _ => &Self::Any,
        }
    }
}

/// Encoded value, without its type
///
/// [`ValueAny`] does not support all the numbers.
pub enum Plain<'a> {
    Null,
    Unknown,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    String(Cow<'a, str>),
    List(Vec<Plain<'a>>),
    Map(BTreeMap<Cow<'a, str>, Plain<'a>>),
    /// Type of the next value
    Type(AttributeType),
    /// Value with its type: `[type, value]`
    Dynamic(AttributeType, Box<Plain<'a>>),
}

impl Plain<'_> {
    /// Type of the same value in a configuration
    fn ty(&self) -> AttributeType {
        match self {
            Self::Null | Self::Unknown => AttributeType::Any,
            Self::Bool(_) => AttributeType::Bool,
            Self::Int(_) | Self::Uint(_) | Self::Float(_) => AttributeType::Number,
            Self::String(_) => AttributeType::String,
            Self::List(list) => AttributeType::Tuple(list.iter().map(Self::ty).collect()),
            Self::Map(map) => {
                AttributeType::Object(map.iter().map(|(k, v)| (k.to_string(), v.ty())).collect())
            }
            Self::Type(ty) | Self::Dynamic(ty, _) => ty.clone(),
        }
    }

    /// Representation of the value for the type `ty`, or an error if it has another type
    ///
    /// A number can be encoded as a string.
    /// The null attributes that are not in an object are removed: they were not in the configuration.
    fn conform(self, ty: &AttributeType) -> Result<Self, String> {
        Ok(match (self, ty) {
            (Self::Dynamic(_, value), ty) => value.conform(ty)?,
            (value @ (Self::Null | Self::Unknown), _)
            | (value @ Self::Bool(_), AttributeType::Bool)
            | (value @ (Self::Int(_) | Self::Uint(_) | Self::Float(_)), AttributeType::Number)
            | (value @ Self::String(_), AttributeType::String) => value,
            (Self::String(number), AttributeType::Number) => Self::number(&number)?,
            (Self::List(list), AttributeType::List(ty) | AttributeType::Set(ty)) => {
                let list = list.into_iter().map(|value| value.conform(ty));
                Self::List(list.collect::<Result<_, _>>()?)
            }
            (Self::List(list), AttributeType::Tuple(types)) if list.len() == types.len() => {
                let list = list.into_iter().zip(types);
                Self::List(
                    list.map(|(value, ty)| value.conform(ty))
                        .collect::<Result<_, _>>()?,
                )
            }
            (Self::Map(map), AttributeType::Map(ty)) => {
                let map = map.into_iter().map(|(k, v)| Ok((k, v.conform(ty)?)));
                Self::Map(map.collect::<Result<_, String>>()?)
            }
            (Self::Map(map), AttributeType::Object(types))
                if types.keys().all(|name| map.contains_key(&**name)) =>
            {
                let mut object = BTreeMap::new();
                for (name, value) in map {
                    match (types.get(&*name), value) {
                        (Some(ty), value) => object.insert(name, value.conform(ty)?),
                        (None, Self::Null) => None,
                        (None, _) => return Err(format!("unexpected attribute `{name}`")),
                    };
                }
                Self::Map(object)
            }
            (_, ty) => return Err(format!("the value does not have the type {ty}")),
        })
    }

    /// Number that Terraform encodes as a string when it has no exact representation: `0.1`
    fn number(number: &str) -> Result<Self, String> {
        if let Ok(int) = number.parse() {
            return Ok(Self::Int(int));
        }
        if let Ok(int) = number.parse() {
            return Ok(Self::Uint(int));
        }
        match number.parse::<f64>() {
            // Losing digits would change the value
            Ok(float) if float.to_string() == number => Ok(Self::Float(float)),
            Ok(_) => Err(format!("the number {number} is too large, or too precise")),
            Err(_) => Err(format!("`{number}` is not a number")),
        }
    }
}

impl Serialize for Plain<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Unknown => serde_unknown::serialize(serializer),
            Self::Bool(value) => value.serialize(serializer),
            Self::Int(value) => value.serialize(serializer),
            Self::Uint(value) => value.serialize(serializer),
            // `0.1` as a float is not the one of the configuration
            Self::Float(value) if value.is_finite() => serializer.collect_str(value),
            Self::Float(value) => value.serialize(serializer),
            Self::String(value) => value.serialize(serializer),
            Self::List(value) => value.serialize(serializer),
            Self::Map(value) => value.serialize(serializer),
            Self::Type(ty) => {
                let ty = serde_json::to_vec(ty).map_err(serde::ser::Error::custom)?;
                serializer.serialize_bytes(&ty)
            }
            // Its type is part of the one of the outermost value, like Terraform does
            Self::Dynamic(_, value) => value.serialize(serializer),
        }
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Plain<'a> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(PlainVisitor)
    }
}

struct PlainVisitor;

impl<'de> Visitor<'de> for PlainVisitor {
    type Value = Plain<'de>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a value")
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(Plain::Null)
    }
    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Plain::Null)
    }
    fn visit_newtype_struct<D: Deserializer<'de>>(self, ext: D) -> Result<Self::Value, D::Error> {
        IgnoredAny::deserialize(ext)?;
        Ok(Plain::Unknown)
    }
    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(Plain::Bool(value))
    }
    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(Plain::Int(value))
    }
    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(value.try_into().map_or(Plain::Uint(value), Plain::Int))
    }
    fn visit_f32<E: serde::de::Error>(self, value: f32) -> Result<Self::Value, E> {
        // Shortest decimal number, instead of the exact value
        value
            .to_string()
            .parse()
            .map(Plain::Float)
            .map_err(E::custom)
    }
    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
        Ok(Plain::Float(value))
    }
    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(Plain::String(value.to_owned().into()))
    }
    fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E> {
        Ok(Plain::String(value.into()))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut list = Vec::new();
        while let Some(value) = seq.next_element()? {
            if let Plain::Type(ty) = value {
                let value = seq.next_element()?;
                let value =
                    value.ok_or_else(|| A::Error::custom("missing value after its type"))?;
                return Ok(Plain::Dynamic(ty, Box::new(value)));
            }
            list.push(value);
        }
        Ok(Plain::List(list))
    }
    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        BTreeMap::deserialize(MapAccessDeserializer::new(map)).map(Plain::Map)
    }
    /// The other values are never binary
    fn visit_bytes<E: serde::de::Error>(self, value: &[u8]) -> Result<Self::Value, E> {
        let Type(ty) = serde_json::from_slice(value).map_err(E::custom)?;
        Ok(Plain::Type(ty))
    }
}

impl<'de> IntoDeserializer<'de, Error> for Plain<'de> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

impl<'de> Deserializer<'de> for Plain<'de> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Plain::Null => visitor.visit_unit(),
            Plain::Unknown => visitor.visit_newtype_struct(UnitDeserializer::<Error>::new()),
            Plain::Bool(value) => visitor.visit_bool(value),
            Plain::Int(value) => visitor.visit_i64(value),
            Plain::Uint(value) => visitor.visit_u64(value),
            Plain::Float(value) => visitor.visit_f64(value),
            Plain::String(value) => {
                CowStrDeserializer::<Error>::new(value).deserialize_any(visitor)
            }
            Plain::List(list) => SeqDeserializer::new(list.into_iter()).deserialize_any(visitor),
            Plain::Map(map) => MapDeserializer::new(map.into_iter()).deserialize_any(visitor),
            Plain::Type(ty) => {
                visitor.visit_byte_buf(serde_json::to_vec(&ty).map_err(Error::custom)?)
            }
            Plain::Dynamic(ty, value) => {
                let pair = [Plain::Type(ty), *value];
                visitor.visit_seq(SeqDeserializer::new(pair.into_iter()))
            }
        }
    }
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self {
            Plain::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self {
            Plain::String(value) => {
                CowStrDeserializer::new(value).deserialize_enum(name, variants, visitor)
            }
            Plain::Map(map) => MapAccessDeserializer::new(MapDeserializer::new(map.into_iter()))
                .deserialize_enum(name, variants, visitor),
            _ => self.deserialize_any(visitor),
        }
    }
    /// Contrary to the other attributes, Terraform has not checked the names
    fn deserialize_ignored_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
        Err(Error::custom("unexpected attribute"))
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct identifier
    }
}

#[cfg(test)]
mod tests;
