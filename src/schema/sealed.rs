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

//! Rules of each Terraform type, that are not part of the public interface

use std::collections::HashMap;

use super::{
    Attribute, AttributeConstraint, AttributeLike, AttributeType, Block, BlockLike, NestedBlock,
    ValueLike,
    types::{Dynamic, List, Map, Number, Object, Set, Struct, StructType, StructWithBlocks},
    visitors::SchemaVisitor,
};
use crate::utils::tuple_sizes;

/// Marker of the Terraform types, that is only implemented by the types of the module [`types`]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a Terraform type",
    note = "use one of `tf_provider::schema::types`, like `Number`, or the one of another type: `<T as ValueLike>::Type`"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait Type {}

/// Terraform type that can be used as an attribute
///
/// The rules depend on the Terraform type, so they cannot be directly on [`AttributeLike`]:
/// the implementations would overlap.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used as an attribute",
    note = "if it is a structure with nested blocks, it can only be used as a block: add `#[tf(block)]` to the field"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait AsAttribute: Type {
    /// Can all the values inside be unknown
    const CONTENT_ACCEPTS_UNKNOWN: bool;

    fn attribute_type() -> AttributeType;
}

/// Terraform type that is the content of a block
#[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as a block")]
#[expect(unnameable_types, reason = "sealed")]
pub trait AsStruct: AsBlock {}

/// Terraform type whose content is given by a [`StructType`]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not the Terraform type of a structure",
    note = "use `Struct<Self>`, `StructWithBlocks<Self>`, or `Object<Self>`"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait HasFields: Type {
    type Content;
}

/// Terraform type of a structure that has no nested blocks
#[diagnostic::on_unimplemented(
    message = "the blocks of the structure would be lost",
    note = "only `StructWithBlocks` supports the structures that have blocks"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait NoBlocks {}

/// The library is free to add callbacks to the visitor
#[expect(unnameable_types, reason = "sealed")]
pub trait SchemaCallbacks {}

/// Terraform type that can be used for a field that is a nested block
#[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as a block")]
pub trait AsBlock {
    /// The value is not a collection
    const SINGLE: bool;
    /// Nested block with this content
    const NESTED: fn(Block) -> NestedBlock;

    /// Block without the description of the value
    fn content() -> Block;
}

// The Terraform types are also values, to be used inside each other: `List<Number>`
macro_rules! terraform_type {
    ($([$($generic:ident)?] $type:ty;)*) => {
        $(impl$(<$generic>)? Type for $type {}
        impl$(<$generic>)? ValueLike for $type {
            type Type = Self;
        })*
    };
}

terraform_type! {
    [] Number;
    [] Dynamic;
    [T] Struct<T>;
    [T] StructWithBlocks<T>;
    [T] Object<T>;
    [T] List<T>;
    [T] Set<T>;
    [T] Map<T>;
}

// Rust types that are their own Terraform type
impl Type for String {}
impl Type for bool {}

macro_rules! scalar_type {
    ($($type:ident: $variant:ident;)*) => {
        $(impl AsAttribute for $type {
            const CONTENT_ACCEPTS_UNKNOWN: bool = true;

            fn attribute_type() -> AttributeType {
                AttributeType::$variant
            }
        })*
    };
}

scalar_type! {
    String: String;
    Number: Number;
    bool: Bool;
    Dynamic: Any;
}

/// Type of a value inside another one, for which Terraform only knows the types of the attributes
fn plain_type<T: AttributeLike>() -> AttributeType {
    let ty = T::attribute_type();
    check_plain_type(&ty);
    ty
}

fn check_plain_type(ty: &AttributeType) {
    use AttributeType::*;
    if let AttributeSingle(attrs)
    | AttributeList(attrs)
    | AttributeSet(attrs)
    | AttributeMap(attrs) = ty
    {
        check_plain_attributes(attrs);
    }
}

fn check_plain_attributes(attributes: &HashMap<String, Attribute>) {
    use AttributeConstraint::{OptionalWriteOnly, RequiredWriteOnly};
    for (name, attribute) in attributes {
        assert!(
            !attribute.sensitive
                && !matches!(attribute.constraint, OptionalWriteOnly | RequiredWriteOnly),
            "the attribute `{name}` cannot be sensitive or write-only inside a tuple, an object, or nested collections: specify it for the whole value"
        );
        check_plain_type(&attribute.attr_type);
    }
}

impl<T> NoBlocks for Struct<T> {}

impl<T> NoBlocks for Object<T> {}

impl<T: StructType<Type: NoBlocks>> AsAttribute for Struct<T> {
    // The structures check their own fields
    const CONTENT_ACCEPTS_UNKNOWN: bool = true;

    fn attribute_type() -> AttributeType {
        AttributeType::AttributeSingle(SchemaVisitor::block::<T>().attributes)
    }
}

impl<T: StructType<Type: NoBlocks>> AsAttribute for Object<T> {
    const CONTENT_ACCEPTS_UNKNOWN: bool = true;

    fn attribute_type() -> AttributeType {
        let attributes = SchemaVisitor::block::<T>().attributes;
        check_plain_attributes(&attributes);
        AttributeType::Object(
            attributes
                .into_iter()
                .map(|(name, attr)| (name, attr.attr_type))
                .collect(),
        )
    }
}

impl<T: StructType<Type: NoBlocks>> AsStruct for Struct<T> {}

impl<T: StructType<Type: NoBlocks>> AsBlock for Struct<T> {
    const SINGLE: bool = true;
    const NESTED: fn(Block) -> NestedBlock = NestedBlock::Single;

    fn content() -> Block {
        SchemaVisitor::block::<T>()
    }
}

impl<T: StructType> AsStruct for StructWithBlocks<T> {}

impl<T: StructType> AsBlock for StructWithBlocks<T> {
    const SINGLE: bool = true;
    const NESTED: fn(Block) -> NestedBlock = NestedBlock::Single;

    fn content() -> Block {
        SchemaVisitor::block::<T>()
    }
}

impl<T> HasFields for Struct<T> {
    type Content = T;
}

impl<T> HasFields for StructWithBlocks<T> {
    type Content = T;
}

impl<T> HasFields for Object<T> {
    type Content = T;
}

macro_rules! collection_type {
    ($($type:ident, $structures:ident;)*) => {
        $(impl<T: AttributeLike> AsAttribute for $type<T> {
            const CONTENT_ACCEPTS_UNKNOWN: bool = accepts_unknown::<T>();

            fn attribute_type() -> AttributeType {
                match T::attribute_type() {
                    AttributeType::AttributeSingle(attrs) => AttributeType::$structures(attrs),
                    _ => AttributeType::$type(plain_type::<T>().into()),
                }
            }
        }
        impl<T: BlockLike> AsBlock for $type<T> {
            const SINGLE: bool = false;
            const NESTED: fn(Block) -> NestedBlock = NestedBlock::$type;

            fn content() -> Block {
                <T::Type as AsBlock>::content()
            }
        })*
    };
}

collection_type! {
    List, AttributeList;
    Set, AttributeSet;
    Map, AttributeMap;
}

macro_rules! tuple_type {
    ($($name:ident $index:tt)*) => {
        #[diagnostic::do_not_recommend]
        impl<$($name),*> Type for ($($name,)*) {}
        #[diagnostic::do_not_recommend]
        impl<$($name: AttributeLike),*> AsAttribute for ($($name,)*) {
            const CONTENT_ACCEPTS_UNKNOWN: bool = $(accepts_unknown::<$name>())&&*;

            fn attribute_type() -> AttributeType {
                AttributeType::Tuple(vec![$(plain_type::<$name>()),*])
            }
        }
    };
}

tuple_sizes!(tuple_type);

/// Optional block, that is encoded as a list of at most one element
///
/// Terraform also has a nesting mode for a single block, but a `dynamic` block that is not known yet
/// would be planned as present, and the plan would be inconsistent if it is absent in the end.
pub(super) const fn is_optional_block<T: ValueLike<Type: AsBlock>>() -> bool {
    T::Type::SINGLE && T::NULLABLE
}

/// Can the value be unknown, as well as everything inside
///
/// Terraform can send a known collection that has unknown elements: `[80, other_resource.x.port]`.
pub const fn accepts_unknown<T: AttributeLike>() -> bool {
    T::UNKNOWN && T::Type::CONTENT_ACCEPTS_UNKNOWN
}

/// Constraint of an attribute that has no explicit one
pub const fn default_constraint<T: ValueLike>() -> AttributeConstraint {
    if T::NULLABLE {
        AttributeConstraint::Optional
    } else {
        AttributeConstraint::Required
    }
}

/// Can the type hold all the blocks that Terraform can send
///
/// Only a block that is always present cannot be unknown.
pub const fn accepts_blocks<T: ValueLike<Type: AsBlock>>() -> bool {
    T::UNKNOWN || (T::Type::SINGLE && !T::NULLABLE)
}
