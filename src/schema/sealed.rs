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

use std::marker::PhantomData;

use serde::{Deserializer, de::DeserializeSeed};

use super::{
    AttributeConstraint, AttributeLike, BlockLike, ValueLike,
    shape::{Of, Shape, Structure},
    types::{
        Arguments, Bool, List, Map, Number, Object, Set, Struct, StructType, StructWithBlocks,
    },
};
use crate::{
    encoding::de::{Typed, decode},
    utils::tuple_sizes,
    value::Dynamic,
};

/// Terraform type, that is only implemented by the types of the module [`types`](super::types)
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a Terraform type",
    note = "use one of `tf_provider::schema::types`, like `Number`, or the one of another type: `<T as ValueLike>::Type`"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait Type {
    /// Same type as a value
    const SHAPE: Shape;
    /// The value is the JSON of Terraform
    const IS_JSON: bool = false;

    /// Decode an element of a value of this type
    ///
    /// Its Rust type is not known, so it can be null or unknown.
    fn decode_element<'de, V: DeserializeSeed<'de>, D: Deserializer<'de>>(
        _index: usize,
        seed: V,
        d: D,
    ) -> Result<V::Value, D::Error> {
        seed.deserialize(d)
    }
}

/// Terraform type that can be used as an attribute
///
/// The rules depend on the Terraform type, so they cannot be directly on [`AttributeLike`]:
/// the implementations would overlap.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used as an attribute",
    note = "if it is a structure with nested blocks, it can only be used as a block: add `#[tf(block)]` to the field"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait AsAttribute: Type {}

/// Terraform type that can be used for a field that is a nested block
#[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as a block")]
pub trait AsBlock: Type {}

/// Terraform type whose content is given by a [`StructType`]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not the Terraform type of a structure",
    note = "use `Struct<Self>`, `StructWithBlocks<Self>`, or `Object<Self>`"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait AsStruct: Type {
    type Content;
}

/// Terraform type whose fields can be the arguments of a function
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be the arguments of a function",
    note = "the arguments are the fields of a structure that derives `Schema`, and that has no blocks: Terraform requires their names, so a tuple cannot be used"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait AsArguments: Type {
    /// The last field contains all the remaining arguments
    const VARIADIC: bool;
}

/// Tuple of Rust
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a tuple",
    note = "the types must be in parentheses: `Tuple<(String, Number)>`, or `Tuple<(String,)>` if there is only one"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait IsTuple {
    type Tuple;
}

/// Terraform type of a structure that has no nested blocks
#[diagnostic::on_unimplemented(
    message = "the blocks of the structure would be lost",
    note = "only `StructWithBlocks` supports the structures that have blocks"
)]
#[expect(unnameable_types, reason = "sealed")]
pub trait NoBlocks {}

/// Terraform type of [`ValueAny`](crate::value::ValueAny), that can only be used inside a dynamic value
///
/// `JSON` is set for the JSON of Terraform.
pub struct Untyped<const JSON: bool = false>;

// The Terraform types are also values, to be used inside each other: `List<Number>`
macro_rules! terraform_type {
    ($([$($generic:ident: $bound:ident)?] $type:ty => $shape:expr;)*) => {
        $(impl$(<$generic: $bound>)? Type for $type {
            const SHAPE: Shape = $shape;
        }
        impl$(<$generic: $bound>)? ValueLike for $type {
            type Type = Self;
        })*
    };
}

terraform_type! {
    [] Number => Shape::Number;
    [T: StructType] Struct<T> => Shape::Structure(Structure::new::<T>(false));
    [T: StructType] StructWithBlocks<T> => Shape::Structure(Structure::new::<T>(false));
    [T: StructType] Arguments<T> => Shape::Structure(Structure::new::<T>(true));
    [T: StructType] Object<T> => Shape::Structure(Structure::new::<T>(true));
}

// Rust types that are their own Terraform type
impl Type for String {
    const SHAPE: Shape = Shape::String;
}
impl Type for Bool {
    const SHAPE: Shape = Shape::Bool;
}
impl<T: ValueLike> Type for Dynamic<T> {
    const SHAPE: Shape = Shape::Dynamic(&Of::<T>::ELEMENT);
}

/// Terraform type `A`, for a Rust type of another crate
pub struct Foreign<A: ?Sized, const NULLABLE: bool, const UNKNOWN: bool>(PhantomData<A>);

impl<A: ValueLike + ?Sized, const NULLABLE: bool, const UNKNOWN: bool> ValueLike
    for Foreign<A, NULLABLE, UNKNOWN>
{
    type Type = A::Type;
    const NULLABLE: bool = NULLABLE;
    const UNKNOWN: bool = UNKNOWN;
}

impl<const JSON: bool> ValueLike for Untyped<JSON> {
    type Type = Self;
    const NULLABLE: bool = true;
    const UNKNOWN: bool = true;
}
#[diagnostic::do_not_recommend]
impl<const JSON: bool> Type for Untyped<JSON> {
    const SHAPE: Shape = Shape::Untyped;
    const IS_JSON: bool = JSON;

    /// The numbers inside can still be requested by the Rust type
    fn decode_element<'de, V: DeserializeSeed<'de>, D: Deserializer<'de>>(
        _: usize,
        seed: V,
        d: D,
    ) -> Result<V::Value, D::Error> {
        seed.deserialize(Typed::<Self, _>::new(d))
    }
}

macro_rules! collection_type {
    ($($type:ident)*) => {
        $(impl<T: ValueLike> ValueLike for $type<T> {
            type Type = Self;
        }
        impl<T: ValueLike> Type for $type<T> {
            const SHAPE: Shape = Shape::$type(&Of::<T>::ELEMENT);

            fn decode_element<'de, V: DeserializeSeed<'de>, D: Deserializer<'de>>(
                _: usize,
                seed: V,
                d: D,
            ) -> Result<V::Value, D::Error> {
                decode::<Foreign<T, true, true>, _, _>(seed, d)
            }
        }
        impl<T: AttributeLike> AsAttribute for $type<T> {}
        impl<T: BlockLike> AsBlock for $type<T> {})*
    };
}

collection_type! { List Set Map }

macro_rules! tuple_type {
    ($($name:ident $index:tt)*) => {
        impl<$($name),*> IsTuple for ($($name,)*) {
            type Tuple = Self;
        }
        #[diagnostic::do_not_recommend]
        impl<$($name: AttributeLike),*> Type for ($($name,)*) {
            const SHAPE: Shape = Shape::Tuple(&[$(&Of::<$name>::ELEMENT),*]);

            fn decode_element<'de, Seed: DeserializeSeed<'de>, De: Deserializer<'de>>(
                index: usize,
                seed: Seed,
                d: De,
            ) -> Result<Seed::Value, De::Error> {
                match index {
                    $($index => decode::<Foreign<$name, true, true>, _, _>(seed, d),)*
                    _ => seed.deserialize(d),
                }
            }
        }
        #[diagnostic::do_not_recommend]
        impl<$($name: AttributeLike),*> AsAttribute for ($($name,)*) {}
    };
}

tuple_sizes!(tuple_type);

impl<T: StructType<Type: NoBlocks>> AsArguments for Struct<T> {
    const VARIADIC: bool = false;
}
impl<T: StructType> AsArguments for Arguments<T> {
    const VARIADIC: bool = true;
}

impl AsAttribute for String {}
impl AsAttribute for Number {}
impl AsAttribute for Bool {}
impl AsAttribute for Untyped {}
impl<T: AttributeLike> AsAttribute for Dynamic<T> {}
impl<T: StructType<Type: NoBlocks>> AsAttribute for Struct<T> {}
impl<T: StructType<Type: NoBlocks>> AsAttribute for Object<T> {}

impl<T: StructType<Type: NoBlocks>> AsBlock for Struct<T> {}
impl<T: StructType> AsBlock for StructWithBlocks<T> {}

impl<T: StructType> AsStruct for Struct<T> {
    type Content = T;
}
impl<T: StructType> AsStruct for StructWithBlocks<T> {
    type Content = T;
}
impl<T: StructType> AsStruct for Object<T> {
    type Content = T;
}
impl<T: StructType> AsStruct for Arguments<T> {
    type Content = T;
}

impl<T> NoBlocks for Struct<T> {}
impl<T> NoBlocks for Object<T> {}

/// See `Element::is_optional_block`
pub(super) const fn is_optional_block<T: ValueLike<Type: AsBlock>>() -> bool {
    Of::<T>::ELEMENT.is_optional_block()
}

/// Constraint of an attribute that has no explicit one
pub const fn default_constraint<T: ValueLike>() -> AttributeConstraint {
    if T::NULLABLE {
        AttributeConstraint::Optional
    } else {
        AttributeConstraint::Required
    }
}

/// Is there a value inside that must be sent with its type
pub const fn has_dynamic<T: ValueLike>() -> bool {
    Of::<T>::ELEMENT.shape.has_dynamic()
}
