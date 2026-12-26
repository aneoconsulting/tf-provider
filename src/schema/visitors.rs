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

//! Visits of the fields of a structure

use std::{any::type_name, cell::Cell};

use super::{
    Attribute, AttributeConstraint, AttributeLike, Block, Description, NestedBlock, ValueLike,
    sealed::{AsBlock, SchemaCallbacks, accepts_blocks, is_optional_block},
    types::{AttributeInfo, BlockInfo, FieldVisitor, StructType, StructWithBlocks},
};
use crate::{AttributePath, Diagnostics};

/// Nesting of the type whose schema is being computed
struct Nested;

impl Nested {
    const MAX: usize = 64;

    thread_local! {
        static DEPTH: Cell<usize> = const { Cell::new(0) };
    }

    /// Avoid a stack overflow if `T` contains itself, `T` being nested until the result is dropped
    fn enter<T>() -> Self {
        let depth = Self::DEPTH.get();
        assert!(
            depth < Self::MAX,
            "`{}` is nested too deeply: a type that contains itself has no schema",
            type_name::<T>()
        );
        Self::DEPTH.set(depth + 1);
        Self
    }
}

impl Drop for Nested {
    fn drop(&mut self) {
        Self::DEPTH.set(Self::DEPTH.get() - 1);
    }
}

/// Compute the schema of a structure
pub(super) struct SchemaVisitor<'a>(&'a mut Block);

impl SchemaVisitor<'_> {
    /// Block without its description
    pub(super) fn block<T: StructType>() -> Block {
        let _nested = Nested::enter::<T>();
        let mut block = Block {
            version: T::VERSION,
            deprecated: T::DEPRECATED,
            ..Default::default()
        };
        T::fields(SchemaVisitor(&mut block));
        block
    }

    fn check_name(&self, name: &str) {
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_')),
            "the name `{name}` can only have lowercase letters, digits, and underscores"
        );
        assert!(
            !self.0.attributes.contains_key(name) && !self.0.blocks.contains_key(name),
            "the field `{name}` is declared twice"
        );
    }
}

impl SchemaCallbacks for SchemaVisitor<'_> {}

impl<S> FieldVisitor<S> for SchemaVisitor<'_> {
    fn attribute<T: AttributeLike>(self, info: AttributeInfo, _: impl Fn(&S) -> &T) -> Self {
        // A write-only attribute is always null in the plan
        assert!(
            T::NULLABLE || matches!(info.constraint, AttributeConstraint::Required),
            "the attribute `{}` can be null, but not its type",
            info.name
        );
        FieldVisitor::<S>::typed::<T>(self, info)
    }

    fn typed<T: AttributeLike>(self, info: AttributeInfo) -> Self {
        self.check_name(info.name);
        let attribute = Attribute {
            attr_type: T::attribute_type(),
            description: describe(info.description, T::description),
            constraint: info.constraint,
            sensitive: info.sensitive,
            deprecated: info.deprecated,
        };
        self.0.attributes.insert(info.name.into(), attribute);
        self
    }

    fn block<T: ValueLike<Type: AsBlock>>(self, info: BlockInfo, _: impl Fn(&S) -> &T) -> Self
    where
        S: ValueLike<Type = StructWithBlocks<S>>,
    {
        assert!(
            accepts_blocks::<T>(),
            "the blocks `{}` can be unknown, but not their type",
            info.name
        );
        self.check_name(info.name);
        let block = Block {
            description: describe(info.description, T::description),
            ..T::Type::content()
        };
        let block = if is_optional_block::<T>() {
            NestedBlock::Optional(block)
        } else {
            T::Type::NESTED(block)
        };
        self.0.blocks.insert(info.name.into(), block);
        self
    }
}

/// Validate the fields of a structure by their types
pub(super) struct ValidateVisitor<'a, S> {
    pub(super) value: &'a S,
    pub(super) diags: &'a mut Diagnostics,
    pub(super) path: &'a AttributePath,
}

impl<S> SchemaCallbacks for ValidateVisitor<'_, S> {}

impl<S> FieldVisitor<S> for ValidateVisitor<'_, S> {
    fn attribute<T: AttributeLike>(self, info: AttributeInfo, get: impl Fn(&S) -> &T) -> Self {
        let path = self.path.clone().attribute(info.name);
        get(self.value).validate(self.diags, path);
        self
    }

    fn typed<T: AttributeLike>(self, _: AttributeInfo) -> Self {
        self
    }

    fn block<T: ValueLike<Type: AsBlock>>(self, info: BlockInfo, get: impl Fn(&S) -> &T) -> Self
    where
        S: ValueLike<Type = StructWithBlocks<S>>,
    {
        let mut path = self.path.clone().attribute(info.name);
        if is_optional_block::<T>() {
            path = path.index(0);
        }
        get(self.value).validate(self.diags, path);
        self
    }
}

/// The description of the field has priority over the one of its type
pub fn describe(field: &str, value: fn() -> Description) -> Description {
    match field.trim() {
        "" => value(),
        description => Description::markdown(description),
    }
}
