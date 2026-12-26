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

//! Terraform types, see [`ValueLike::Type`]
//!
//! Some of them are the usual Rust types. The other ones only exist at compile time: they are never constructed.
//! The library uses them to compute the schema, and to know if a value can be used as an attribute or as a block.

use std::marker::PhantomData;

use super::{
    AttributeConstraint, AttributeLike, ValueLike,
    sealed::{AsBlock, HasFields, SchemaCallbacks},
    visitors::ValidateVisitor,
};
use crate::{AttributePath, Diagnostics};

/// String, which is the one of Rust
pub type String = std::string::String;

/// Number (int or float)
pub struct Number;

/// Boolean, which is the one of Rust
pub type Bool = bool;

/// Value whose type is only known at runtime
pub struct Dynamic;

/// Structure `T` that only has attributes: it can be used as an attribute, or as a block
pub struct Struct<T>(PhantomData<T>);

/// Structure `T` that also has [nested blocks](FieldVisitor::block): it can only be used as a block
pub struct StructWithBlocks<T>(PhantomData<T>);

/// Object with the names and the types of the attributes of `T`
///
/// Unlike [`Struct`], Terraform knows nothing else about them, like their constraints or their descriptions.
pub struct Object<T>(PhantomData<T>);

/// Ordered `T`
pub struct List<T>(PhantomData<T>);

/// Unordered, and unique `T`
pub struct Set<T>(PhantomData<T>);

/// Named `T`
pub struct Map<T>(PhantomData<T>);

/// Ordered values of different types, which is the tuple of Rust: `Tuple<(String, Number)>` is `(String, Number)`
pub type Tuple<T> = T;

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
///     fn fields<V: FieldVisitor<Self>>(visitor: V) {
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
pub trait StructType: Sized + ValueLike<Type: HasFields<Content = Self>> {
    /// Version of the schema
    const VERSION: i64 = 1;
    /// Is the structure deprecated when it is used as a block
    const DEPRECATED: bool = false;

    /// Visit all the attributes, and all the nested blocks
    ///
    /// The visit must not depend on anything: the library uses it for the schema, and for the values.
    fn fields<V: FieldVisitor<Self>>(visitor: V);

    /// Validate each field by its type, including the nested blocks
    ///
    /// It must be called by [`ValueLike::validate`], that can also have its own rules.
    fn validate_fields(&self, diags: &mut Diagnostics, path: &AttributePath) {
        Self::fields(ValidateVisitor {
            value: self,
            diags,
            path,
        });
    }
}

/// Visitor of the fields of the structure `S`
///
/// It is only implemented by the library.
pub trait FieldVisitor<S>: SchemaCallbacks + Sized {
    /// Visit an attribute, `get` giving the field of the structure
    fn attribute<T: AttributeLike>(self, info: AttributeInfo, get: impl Fn(&S) -> &T) -> Self;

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
    ///     #[tf(optional, type = types::Dynamic)]
    ///     body: serde_json::Value,
    /// }
    ///
    /// let body = &Schema::of::<Request>().block.attributes["body"];
    /// assert_eq!(body.attr_type, AttributeType::Any);
    /// ```
    ///
    /// The Rust type must be serialized as the Terraform type: the library cannot check it.
    /// The attribute is not validated by its type.
    fn typed<T: AttributeLike>(self, info: AttributeInfo) -> Self;

    /// Visit a nested block, `get` giving the field of the structure
    ///
    /// The type of the field is [`BlockLike`](super::BlockLike), or a collection of them.
    /// The Terraform type of the structure must be [`StructWithBlocks`].
    fn block<T: ValueLike<Type: AsBlock>>(self, info: BlockInfo, get: impl Fn(&S) -> &T) -> Self
    where
        S: ValueLike<Type = StructWithBlocks<S>>;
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
