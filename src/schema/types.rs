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

//! Terraform types, to describe the Rust types that the library does not know
//!
//! There is nothing to do for the usual types, like `String`, `u16`, or `Vec<T>`,
//! nor for the structures that derive [`Schema`](derive@crate::schema::Schema).
//! For the other ones, choose the Terraform type that matches the way they are serialized:
//!
//! ```
//! use serde::{Deserialize, Serialize};
//! use tf_provider::schema::{Schema, ValueLike, types};
//!
//! /// Type of your crate: implement `ValueLike`
//! #[derive(Serialize, Deserialize)]
//! struct Hostname(String);
//!
//! impl ValueLike for Hostname {
//!     type Type = types::String;
//! }
//!
//! #[derive(Schema)]
//! struct Server {
//!     host: Hostname,
//!     /// Type of another crate: use the option `type`
//!     #[tf(optional, type = types::Map<types::String>)]
//!     labels: serde_json::Value,
//! }
//! ```
//!
//! | In Terraform     | In this module                         | Usual Rust types               |
//! |------------------|----------------------------------------|--------------------------------|
//! | `string`         | [`String`]                             | `String`, `&str`, `IpAddr`     |
//! | `number`         | [`Number`]                             | `i64`, `NonZeroU16`, `f64`     |
//! | `bool`           | [`Bool`]                               | `bool`                         |
//! | `list(T)`        | [`List<T>`](List)                      | `Vec<T>`                       |
//! | `set(T)`         | [`Set<T>`](Set)                        | `HashSet<T>`, `BTreeSet<T>`    |
//! | `map(T)`         | [`Map<T>`](Map)                        | `HashMap<String, T>`           |
//! | `tuple([A, B])`  | [`Tuple<(A, B)>`](Tuple)               | `(A, B)`                       |
//! | `object({ .. })` | [`Struct<T>`](Struct), [`Object<T>`](Object) | structure that derives `Schema` |
//! | `dynamic`        | [`Dynamic<T>`](Dynamic)                | `value::Dynamic<T>`            |
//!
//! `T` is either a type of this module, or a Rust type: `List<Number>` and `List<u16>` are the same for Terraform.
//!
//! A reference, a [`Box`], an [`Arc`](std::sync::Arc), or a [`Cow`](std::borrow::Cow) has the type of its content:
//! `Arc<str>` is a `string`.

use std::marker::PhantomData;

use super::{
    AttributeConstraint, AttributeLike, ValueLike,
    sealed::{AsBlock, AsStruct, IsTuple},
    shape::{Field, Of},
};
use crate::{AttributePath, Diagnostics};

/// `string` of Terraform
///
/// This is the usual [`String`](std::string::String) under another name: both can be used.
pub type String = std::string::String;

/// `dynamic` of Terraform: a value of any type, that is sent along with its type
///
/// To have such an attribute, use [`value::Dynamic`](crate::value::Dynamic) as the type of the field.
///
/// Here, it is only useful to implement [`ValueLike`] for a type that contains a `value::Dynamic`.
/// The option `type` of the derive macro refuses it: a type of another crate does not send the type of its value.
#[doc(inline)]
pub use crate::value::Dynamic;

/// `number` of Terraform: an integer, or a floating-point number
///
/// This is also a value, that keeps all the digits.
#[doc(inline)]
pub use crate::value::Number;

/// `bool` of Terraform
///
/// This is the usual [`bool`] under another name: both can be used.
pub type Bool = bool;

/// Structure `T` that only has attributes: it can be used as an attribute, or as a block
pub struct Struct<T>(PhantomData<T>);

/// Structure `T` that also has [nested blocks](FieldVisitor::block): it can only be used as a block
pub struct StructWithBlocks<T>(PhantomData<T>);

/// Object with the names and the types of the attributes of `T`
///
/// Unlike [`Struct`], Terraform knows nothing else about them, like their constraints or their descriptions.
pub struct Object<T>(PhantomData<T>);

/// `list(T)` of Terraform: ordered elements of the same type
pub struct List<T>(PhantomData<T>);

/// `set(T)` of Terraform: unique elements of the same type, without order
pub struct Set<T>(PhantomData<T>);

/// `map(T)` of Terraform: elements of the same type, identified by a string
pub struct Map<T>(PhantomData<T>);

/// `tuple([A, B])` of Terraform: a fixed number of elements, each one having its own type
///
/// The types are given as a tuple of Rust: `Tuple<(String, Number)>`, or `Tuple<(String,)>` if there is only one.
/// This is the usual tuple under another name: `(String, Number)` can be used directly.
pub type Tuple<T> = <T as IsTuple>::Tuple;

/// Structure that has attributes, and nested blocks
///
/// It is meant to be derived with [`Schema`](derive@crate::schema::Schema).
/// It can also be written by hand:
///
/// ```
/// use tf_provider::{
///     AttributePath, Diagnostics,
///     schema::{AttributeConstraint, Schema, ValueLike, types::*},
///     value::{MaybeUnknown, Value},
/// };
///
/// struct Server {
///     name: MaybeUnknown<String>,
///     port: Value<u16>,
/// }
///
/// impl ValueLike for Server {
///     type Type = Struct<Self>;
///
///     fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
///         self.validate_fields(diags, &path);
///     }
/// }
///
/// impl StructType for Server {
///     fn fields(visitor: FieldVisitor<'_, Self>) {
///         let name = AttributeInfo::new("name", AttributeConstraint::Required);
///         let port = AttributeInfo::new("port", AttributeConstraint::Optional);
///         visitor
///             .attribute(name, |server| &server.name)
///             .attribute(port, |server| &server.port);
///     }
/// }
///
/// assert_eq!(Schema::of::<Server>().block.attributes.len(), 2);
/// ```
pub trait StructType: Sized + ValueLike<Type: AsStruct<Content = Self>> {
    /// Version of the schema
    const VERSION: i64 = 1;
    /// Is the structure deprecated when it is used as a block
    const DEPRECATED: bool = false;

    /// Visit all the attributes, and all the nested blocks
    ///
    /// The visit must not depend on anything: the library uses it for the schema, and for the values.
    fn fields(visitor: FieldVisitor<'_, Self>);

    /// Validate each field by its type, including the nested blocks
    ///
    /// It must be called by [`ValueLike::validate`], that can also have its own rules.
    fn validate_fields(&self, diags: &mut Diagnostics, path: &AttributePath) {
        Self::fields(FieldVisitor(&mut |field, validate| {
            let mut path = path.clone().attribute(field.name);
            if field.attribute.is_none() && field.value.is_optional_block() {
                path = path.index(0);
            }
            validate(self, diags, path);
        }));
    }
}

/// Visitor of the fields of the structure `S`
///
/// It is only created by the library.
pub struct FieldVisitor<'a, S>(pub(super) &'a mut dyn FnMut(&Field, &Validate<'_, S>));

/// Validate a field of the structure `S` by its type
type Validate<'a, S> = dyn Fn(&S, &mut Diagnostics, AttributePath) + 'a;

impl<S> FieldVisitor<'_, S> {
    /// Visit an attribute, `get` giving the field of the structure
    pub fn attribute<T: AttributeLike>(self, info: AttributeInfo, get: impl Fn(&S) -> &T) -> Self {
        // A write-only attribute is always null in the plan
        assert!(
            T::NULLABLE || matches!(info.constraint, AttributeConstraint::Required),
            "the attribute `{}` can be null, but not its type",
            info.name
        );
        self.field::<T>(
            info.name,
            info.description,
            Some(info),
            &|value, diags, path| {
                get(value).validate(diags, path);
            },
        )
    }

    /// Visit an attribute whose Rust type is not [`ValueLike`], `T` being its Terraform type,
    /// or a type that has the same one
    ///
    /// The derive macro uses it for the option `type`:
    ///
    /// ```
    /// use tf_provider::schema::{AttributeType, Schema, types};
    ///
    /// #[derive(Schema)]
    /// struct Request {
    ///     #[tf(optional, type = types::Map<types::String>)]
    ///     headers: serde_json::Value,
    /// }
    ///
    /// let headers = &Schema::of::<Request>().block.attributes["headers"];
    /// assert_eq!(headers.attr_type, AttributeType::Map(AttributeType::String.into()));
    /// ```
    ///
    /// The Rust type must be serialized as the Terraform type: the library cannot check it.
    ///
    /// The type of another crate cannot be unknown, and it receives the null values only if the attribute can be null.
    /// Like the other types, it can be wrapped to accept more: `Value<Url>`.
    /// `T` tells nothing about the elements of a collection: the Rust type decides if they can be null or unknown.
    /// The attribute is not validated by its type.
    pub fn typed<T: AttributeLike>(self, info: AttributeInfo) -> Self {
        self.field::<T>(info.name, info.description, Some(info), &|_, _, _| {})
    }

    /// Visit a nested block, `get` giving the field of the structure
    ///
    /// The type of the field is [`BlockLike`](super::BlockLike), or a collection of them.
    /// The Terraform type of the structure must be [`StructWithBlocks`].
    pub fn block<T: ValueLike<Type: AsBlock>>(self, info: BlockInfo, get: impl Fn(&S) -> &T) -> Self
    where
        S: ValueLike<Type = StructWithBlocks<S>>,
    {
        self.field::<T>(info.name, info.description, None, &|value, diags, path| {
            get(value).validate(diags, path);
        })
    }

    /// Visit all the fields of another structure, that are at the same level
    ///
    /// They are not validated: the macro validates the whole structure, that can have its own rules.
    #[doc(hidden)]
    pub fn flatten<T: StructType>(self) -> Self {
        T::fields(FieldVisitor(&mut |field, _| (self.0)(field, &|_, _, _| {})));
        self
    }

    fn field<T: ValueLike>(
        self,
        name: &'static str,
        description: &'static str,
        attribute: Option<AttributeInfo>,
        validate: &Validate<'_, S>,
    ) -> Self {
        let field = Field {
            name,
            description,
            attribute,
            value: &Of::<T>::ELEMENT,
        };
        (self.0)(&field, validate);
        self
    }
}

/// Information about an attribute that is not given by its type
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AttributeInfo {
    /// Name of the attribute
    pub name: &'static str,
    /// Constraint of the attribute
    pub constraint: AttributeConstraint,
    /// Description in markdown, the one of the type being used if it is empty
    pub description: &'static str,
    /// Is the attribute sensitive
    pub sensitive: bool,
    /// Is the attribute deprecated
    pub deprecated: bool,
    /// Does it contain all the remaining arguments when the structure is the input of a function
    ///
    /// It must be the last field, and a list. Otherwise, it is an attribute like the others.
    pub variadic: bool,
}

impl AttributeInfo {
    /// Attribute that only has a name, and a constraint: the other fields can be set afterwards
    pub const fn new(name: &'static str, constraint: AttributeConstraint) -> Self {
        Self {
            name,
            constraint,
            description: "",
            sensitive: false,
            deprecated: false,
            variadic: false,
        }
    }
}

/// Information about a nested block that is not given by its type
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct BlockInfo {
    /// Name of the block
    pub name: &'static str,
    /// Description in markdown, the one of the type being used if it is empty
    pub description: &'static str,
}

impl BlockInfo {
    /// Block that only has a name: the other fields can be set afterwards
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            description: "",
        }
    }
}
