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

//! Description of the types as values: the schema, and all the other rules, are computed from it

use std::{any::type_name, collections::HashMap, marker::PhantomData, ptr};

use super::{
    Attribute, AttributeConstraint, AttributeType, Block, Description, NestedBlock, ValueLike,
    sealed::Type,
    types::{AttributeInfo, FieldVisitor, StructType},
};

/// Rust type: what its Terraform type does not give
#[derive(Clone, Copy)]
pub struct Element {
    shape: Shape,
    nullable: bool,
    unknown: bool,
    description: fn() -> Description,
}

/// [`Element`] of the type `T`
pub(super) struct Of<T: ?Sized>(PhantomData<T>);

impl<T: ValueLike + ?Sized> Of<T> {
    pub(super) const ELEMENT: Element = Element {
        shape: T::Type::SHAPE,
        nullable: T::NULLABLE,
        unknown: T::UNKNOWN,
        description: T::description,
    };
}

/// Terraform type, that is recursive if its structures are
///
/// Contrary to [`AttributeType`], it exists for all the types.
#[derive(Clone, Copy)]
pub enum Shape {
    Text,
    Number,
    Bool,
    Dynamic,
    List(&'static Element),
    Set(&'static Element),
    Map(&'static Element),
    Tuple(&'static [&'static Element]),
    Structure(Structure),
}

/// Call a function on each field of a structure
type VisitFields = fn(&mut dyn FnMut(&Field));

/// The fields are visited lazily, because a structure can contain itself
#[derive(Clone, Copy)]
pub struct Structure {
    name: fn() -> &'static str,
    version: i64,
    deprecated: bool,
    /// Terraform only knows the names and the types of the attributes
    object: bool,
    fields: VisitFields,
}

/// Attribute, or nested block, of a structure
pub struct Field {
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    /// Only for the attributes
    pub(super) attribute: Option<AttributeInfo>,
    pub(super) value: &'static Element,
}

/// Structures that contain the one being visited
type Parents = Vec<Structure>;

impl Element {
    /// Optional block, that is encoded as a list of at most one element
    ///
    /// Terraform also has a nesting mode for a single block, but a `dynamic` block that is not known yet
    /// would be planned as present, and the plan would be inconsistent if it is absent in the end.
    pub(super) const fn is_optional_block(&self) -> bool {
        self.nullable && matches!(self.shape, Shape::Structure(_))
    }

    /// Can the type hold all the blocks that Terraform can send
    ///
    /// Only a block that is always present cannot be unknown.
    pub(super) const fn accepts_blocks(&self) -> bool {
        self.unknown || (!self.nullable && matches!(self.shape, Shape::Structure(_)))
    }

    /// Can the value be unknown, as well as everything inside
    ///
    /// Terraform can send a known collection that has unknown elements: `[80, other_resource.x.port]`.
    pub(super) const fn accepts_unknown(&self) -> bool {
        self.unknown
            && match self.shape {
                Shape::List(ty) | Shape::Set(ty) | Shape::Map(ty) => ty.accepts_unknown(),
                Shape::Tuple(types) => {
                    let mut index = 0;
                    while index < types.len() && types[index].accepts_unknown() {
                        index += 1;
                    }
                    index == types.len()
                }
                // The structures check their own fields
                Shape::Text
                | Shape::Number
                | Shape::Bool
                | Shape::Dynamic
                | Shape::Structure(_) => true,
            }
    }

    fn nested_block(&self, description: Description, parents: &mut Parents) -> NestedBlock {
        let (nesting, content): (fn(Block) -> NestedBlock, _) = match &self.shape {
            Shape::List(ty) => (NestedBlock::List, &ty.shape),
            Shape::Set(ty) => (NestedBlock::Set, &ty.shape),
            Shape::Map(ty) => (NestedBlock::Map, &ty.shape),
            shape if self.nullable => (NestedBlock::Optional, shape),
            shape => (NestedBlock::Single, shape),
        };
        nesting(content.block(description, parents))
    }
}

impl Structure {
    pub(super) const fn new<T: StructType>(object: bool) -> Self {
        Self {
            name: type_name::<T>,
            version: T::VERSION,
            deprecated: T::DEPRECATED,
            object,
            fields: |visit| T::fields(FieldVisitor(&mut |field, _| visit(field))),
        }
    }

    fn visit(&self, parents: &mut Parents, mut visit: impl FnMut(&Field, &mut Parents)) {
        // The names are not unique: the types declared in functions can have the same one.
        // If the compiler merges two functions, their fields are the same, so the type is really recursive.
        let same = |parent: &Self| ptr::fn_addr_eq(parent.fields, self.fields);
        assert!(
            !parents.iter().any(same),
            "`{}` is recursive: a type that contains itself has no schema",
            (self.name)()
        );
        parents.push(*self);
        (self.fields)(&mut |field| visit(field, parents));
        parents.pop();
    }
}

impl Shape {
    /// Schema of a structure
    pub(super) fn block(&self, description: Description, parents: &mut Parents) -> Block {
        let Self::Structure(structure) = self else {
            unreachable!("only the structures can be used as blocks");
        };
        let mut block = Block {
            version: structure.version,
            deprecated: structure.deprecated,
            description,
            ..Default::default()
        };
        structure.visit(parents, |field, parents| {
            check_name(field.name, &block);
            let (name, value) = (field.name.to_string(), field.value);
            let description = describe(field.description, value.description);
            if let Some(info) = &field.attribute {
                let attribute = Attribute {
                    attr_type: value.shape.attribute_type(parents),
                    description,
                    constraint: info.constraint.clone(),
                    sensitive: info.sensitive,
                    deprecated: info.deprecated,
                };
                block.attributes.insert(name, attribute);
            } else {
                let nested = value.nested_block(description, parents);
                block.blocks.insert(name, nested);
            }
        });
        block
    }

    /// Type of an attribute, Terraform knowing everything about the nested ones if possible
    pub(super) fn attribute_type(&self, parents: &mut Parents) -> AttributeType {
        let (nesting, content): (fn(_) -> _, _) = match self {
            Self::List(ty) => (AttributeType::AttributeList, &ty.shape),
            Self::Set(ty) => (AttributeType::AttributeSet, &ty.shape),
            Self::Map(ty) => (AttributeType::AttributeMap, &ty.shape),
            _ => (AttributeType::AttributeSingle, self),
        };
        match content {
            Self::Structure(Structure { object: false, .. }) => {
                nesting(content.block("".into(), parents).attributes)
            }
            _ => self.plain_type(parents),
        }
    }

    /// Type of a value, for which Terraform only knows the names and the types of the attributes
    fn plain_type(&self, parents: &mut Parents) -> AttributeType {
        let mut plain = |ty: &Element| ty.shape.plain_type(parents);
        match self {
            Self::Text => AttributeType::String,
            Self::Number => AttributeType::Number,
            Self::Bool => AttributeType::Bool,
            Self::Dynamic => AttributeType::Any,
            Self::List(ty) => AttributeType::List(plain(ty).into()),
            Self::Set(ty) => AttributeType::Set(plain(ty).into()),
            Self::Map(ty) => AttributeType::Map(plain(ty).into()),
            Self::Tuple(types) => AttributeType::Tuple(types.iter().map(|ty| plain(ty)).collect()),
            Self::Structure(structure) => {
                let mut types = HashMap::new();
                structure.visit(parents, |field, parents| {
                    use AttributeConstraint::{OptionalWriteOnly, RequiredWriteOnly};
                    let name = field.name;
                    assert!(
                        !field.attribute.as_ref().is_some_and(|info| info.sensitive
                            || matches!(info.constraint, OptionalWriteOnly | RequiredWriteOnly)),
                        "the attribute `{name}` cannot be sensitive or write-only inside a tuple, an object, or nested collections: specify it for the whole value"
                    );
                    types.insert(name.to_string(), field.value.shape.plain_type(parents));
                });
                AttributeType::Object(types)
            }
        }
    }
}

fn check_name(name: &str, block: &Block) {
    assert!(
        !name.is_empty()
            && name
                .bytes()
                .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'_')),
        "the name `{name}` can only have lowercase letters, digits, and underscores"
    );
    assert!(
        !block.attributes.contains_key(name) && !block.blocks.contains_key(name),
        "the field `{name}` is declared twice"
    );
}

/// The description of the field has priority over the one of its type
pub fn describe(field: &str, value: fn() -> Description) -> Description {
    match field.trim() {
        "" => value(),
        description => Description::markdown(description),
    }
}
