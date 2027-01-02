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

//! Rust types that can be used in a schema

use std::convert::Infallible;

use serde::{Deserializer, de::DeserializeSeed};

use super::{
    AttributeType, Block, Description, Schema,
    sealed::{AsAttribute, AsBlock, AsStruct, Type},
};
use crate::{AttributePath, Diagnostics, value::Value};

/// Rust type that can be used in a schema, as an [attribute](AttributeLike), or as a [block](BlockLike)
///
/// It is implemented by the usual types, the wrappers ([`Value`], [`MaybeUnknown`](crate::value::MaybeUnknown), [`Option`]), and the collections.
/// It is derived with [`Schema`](derive@crate::schema::Schema) for the structures.
/// Like with serde, a structure whose fields have no names is a tuple,
/// and it is the same as its content if it has only one field.
///
/// It must be implemented for the other custom types:
///
/// ```
/// use serde::{Deserialize, Serialize};
/// use tf_provider::{AttributePath, Diagnostics, schema::{ValueLike, types::Number}};
///
/// #[derive(Serialize, Deserialize)]
/// struct Port(u16);
///
/// impl ValueLike for Port {
///     type Type = Number;
///
///     fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
///         if self.0 == 0 {
///             diags.error_short("The port cannot be 0", path);
///         }
///     }
/// }
/// ```
///
/// The attributes and the blocks that are shared by several structures can be in another one, that is flattened:
///
/// ```
/// use tf_provider::{schema::Schema, value::Value};
///
/// #[derive(Schema)]
/// struct Network {
///     /// Address of the interface
///     address: Value<String>,
/// }
///
/// #[derive(Schema)]
/// struct Server {
///     name: String,
///     #[tf(flatten)]
///     network: Network,
/// }
///
/// // For Terraform, `address` is an attribute of the server
/// let attributes = Schema::of::<Server>().block.attributes;
/// assert!(attributes.contains_key("address") && !attributes.contains_key("network"));
///
/// let server: Server = serde_json::from_str(r#"{"name": "a", "address": "::1"}"#)?;
/// assert_eq!(server.network.address, Value::Value("::1".into()));
/// # Ok::<(), serde_json::Error>(())
/// ```
///
/// The flattened structure also derives `Schema`, and is not in a wrapper: nothing would tell that it is null.
/// If it has nested blocks, the field needs `#[tf(flatten, block)]`.
/// Its description, its version, and its deprecation are ignored, but it is validated as usual.
///
/// With the derive macro, a field can also be converted by functions, with the annotations of serde:
/// `with`, `serialize_with`, and `deserialize_with`. They receive the whole field.
/// To convert the elements of a collection, or the content of a wrapper, use a structure that only has this field:
///
/// ```
/// use tf_provider::{schema::Schema, value::Value};
///
/// /// Text that is always in lowercase in Rust
/// #[derive(Debug, PartialEq, Schema)]
/// struct Lowercase(#[serde(deserialize_with = "lowercase")] String);
///
/// fn lowercase<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
///     let text: String = serde::Deserialize::deserialize(deserializer)?;
///     Ok(text.to_lowercase())
/// }
///
/// #[derive(Schema)]
/// struct Server {
///     #[serde(deserialize_with = "lowercase")]
///     host: String,
///     aliases: Value<Vec<Lowercase>>,
/// }
///
/// let server: Server = serde_json::from_str(r#"{"host": "A", "aliases": ["B"]}"#)?;
/// assert_eq!(server.host, "a");
/// assert_eq!(server.aliases, Value::Value(vec![Lowercase("b".into())]));
/// # Ok::<(), serde_json::Error>(())
/// ```
///
/// The other annotations of serde are refused, as the value would not match the schema.
///
/// | Type              | Null | Unknown | Default constraint | As a block   |
/// |-------------------|------|---------|--------------------|--------------|
/// | `T`               | no   | no      | required           | exactly once |
/// | `MaybeUnknown<T>` | no   | yes     | required           | exactly once |
/// | `Value<T>`        | yes  | yes     | optional           | at most once |
/// | `Option<T>`       | yes  | no      | optional           | at most once |
///
/// A value is unknown during the plan if it refers to a resource that is not created yet, even if it is required.
/// Decoding then fails if the type cannot be unknown. This is also true for the elements of a collection:
/// `[80, other_resource.x.port]` needs a `Value<Vec<Value<u16>>>`.
///
/// A block whose type is a collection, like `Value<Vec<T>>`, can appear any number of times.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used in a schema",
    note = "structures derive `Schema`, and other types implement `ValueLike`",
    note = "the numbers that do not fit in 64 bits use `tf_provider::value::Number`"
)]
pub trait ValueLike {
    /// Terraform type of the value: one of the types of the module [`types`](super::types)
    ///
    /// The wrappers have the type of what they contain: `Value<Vec<T>>` has the same type as `Vec<T>`.
    /// It does not tell if the value, or its elements, can be null or unknown.
    type Type: Type;

    /// Can the value be null
    ///
    /// Otherwise, a null value is refused before this type is decoded.
    const NULLABLE: bool = false;

    /// Can the value be unknown
    ///
    /// Otherwise, an unknown value is refused before this type is decoded.
    const UNKNOWN: bool = false;

    /// Description of the attributes and blocks of this type that have none
    fn description() -> Description {
        Description::markdown("")
    }

    /// What remains of a value that has no content: either null or unknown
    ///
    /// It is [`None`] if the value has a content.
    fn residual(&self) -> Option<Value<Infallible>> {
        None
    }

    /// Decode an element of the value, that is refused if its Rust type cannot be null or unknown
    ///
    /// By default, this type is not known: the element is always given to it.
    #[doc(hidden)]
    fn decode_element<'de, V: DeserializeSeed<'de>, D: Deserializer<'de>>(
        index: usize,
        seed: V,
        deserializer: D,
    ) -> Result<V::Value, D::Error> {
        Self::Type::decode_element(index, seed, deserializer)
    }

    /// Validate the value, and all the values it contains
    ///
    /// The implementations are not called for the values that are null or unknown.
    ///
    /// With the derive macro, a field or a structure can also be validated by a function.
    /// It receives the whole field, even if it is null or unknown:
    ///
    /// ```
    /// use tf_provider::{AttributePath, Diagnostics, schema::Schema, value::{MaybeUnknown, Value}};
    ///
    /// #[derive(Schema)]
    /// #[tf(validate = check_range)]
    /// struct Range {
    ///     #[tf(validate = check_port)]
    ///     from: MaybeUnknown<u16>,
    ///     to: Value<u16>,
    /// }
    ///
    /// fn check_port(port: &MaybeUnknown<u16>, diags: &mut Diagnostics, path: AttributePath) {
    ///     if let MaybeUnknown::Value(0) = port {
    ///         diags.error_short("The port cannot be 0", path);
    ///     }
    /// }
    ///
    /// fn check_range(range: &Range, diags: &mut Diagnostics, path: AttributePath) {
    ///     if let (MaybeUnknown::Value(from), Value::Value(to)) = (&range.from, &range.to) {
    ///         if from > to {
    ///             diags.error_short("The range is empty", path.attribute("to"));
    ///         }
    ///     }
    /// }
    /// ```
    ///
    /// It is not called automatically: call it on the configuration from the `validate` method
    /// of the provider, the resource, or the data source:
    ///
    /// ```
    /// # use tf_provider::{AttributePath, Diagnostics, schema::ValueLike};
    /// # fn validate(diags: &mut Diagnostics, config: impl ValueLike) -> Option<()> {
    /// config.validate(diags, AttributePath::root());
    /// # Some(())
    /// # }
    /// ```
    ///
    /// # Arguments
    ///
    /// * `diags` - Diagnostics to record warnings and errors
    /// * `path` - Path of the value
    fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
        let _ = (diags, path);
    }
}

/// Rust type that can be used as an attribute
///
/// It cannot be implemented: it is deduced from the [Terraform type](ValueLike::Type).
/// The collections can be used as attributes if their elements can, and the structures if they have no blocks.
#[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as an attribute")]
pub trait AttributeLike: ValueLike<Type: AsAttribute> {
    /// Equivalent type
    fn attribute_type() -> AttributeType;
}

impl<T: ValueLike<Type: AsAttribute> + ?Sized> AttributeLike for T {
    fn attribute_type() -> AttributeType {
        T::Type::SHAPE.attribute_type(&mut Vec::new())
    }
}

/// Rust type that can be used as a block
///
/// It cannot be implemented: it is deduced from the [Terraform type](ValueLike::Type), that must be a structure.
/// A field can be used for nested blocks if its type, or the elements of its collection, can be used as a block.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used as a block",
    note = "only the structures can be used as blocks: derive `Schema`, or implement `StructType`"
)]
pub trait BlockLike: ValueLike<Type: AsStruct + AsBlock> {
    /// Content of the block
    fn block() -> Block;
}

#[diagnostic::do_not_recommend]
impl<T: ValueLike<Type: AsStruct + AsBlock> + ?Sized> BlockLike for T {
    fn block() -> Block {
        T::Type::SHAPE.block(T::description(), &mut Vec::new())
    }
}

impl Schema {
    /// Schema of a structure
    ///
    /// The version of the schema is the one of the block.
    pub fn of<T: BlockLike>() -> Self {
        let block = T::block();
        Self {
            version: block.version,
            block,
        }
    }
}
