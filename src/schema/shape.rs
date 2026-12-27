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

use std::{any::type_name, borrow::Cow, collections::HashMap, marker::PhantomData, mem, ptr};

use super::{
    Attribute, AttributeConstraint, AttributeType, Block, Description, NestedBlock, ValueLike,
    sealed::Type,
    types::{AttributeInfo, FieldVisitor, StructType},
};
use crate::encoding::plain::Plain;

/// Rust type: what its Terraform type does not give
#[derive(Clone, Copy)]
pub struct Element {
    pub(super) shape: Shape,
    nullable: bool,
    description: fn() -> Description,
}

/// [`Element`] of the type `T`
pub(super) struct Of<T: ?Sized>(PhantomData<T>);

impl<T: ValueLike + ?Sized> Of<T> {
    pub(super) const ELEMENT: Element = Element {
        shape: T::Type::SHAPE,
        nullable: T::NULLABLE,
        description: T::description,
    };
}

/// Terraform type, that is recursive if its structures are
///
/// Contrary to [`AttributeType`], it exists for all the types.
#[derive(Clone, Copy)]
pub enum Shape {
    String,
    Number,
    Bool,
    /// The type is only known from the value
    Untyped,
    /// Value sent with its type
    Dynamic(&'static Element),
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

/// The names are not unique: the types declared in functions can have the same one
///
/// If the compiler merges the functions of two structures, their fields are the same.
impl PartialEq for Structure {
    fn eq(&self, other: &Self) -> bool {
        ptr::fn_addr_eq(self.fields, other.fields)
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

    /// Visit the fields, a structure that contains itself being an error
    fn visit(
        &self,
        parents: &mut Parents,
        mut visit: impl FnMut(&Field, &mut Parents),
    ) -> Result<(), String> {
        if parents.contains(self) {
            return Err(format!(
                "`{}` is recursive: a type that contains itself has no schema",
                (self.name)()
            ));
        }
        parents.push(*self);
        (self.fields)(&mut |field| visit(field, parents));
        parents.pop();
        Ok(())
    }
}

impl Shape {
    /// Is there a value inside that must be sent with its type, the structures being ignored
    pub(super) const fn has_dynamic(&self) -> bool {
        match self {
            Self::Dynamic(_) | Self::Untyped => true,
            Self::List(ty) | Self::Set(ty) | Self::Map(ty) => ty.shape.has_dynamic(),
            Self::Tuple(types) => {
                let mut index = 0;
                while index < types.len() {
                    if types[index].shape.has_dynamic() {
                        return true;
                    }
                    index += 1;
                }
                false
            }
            Self::String | Self::Number | Self::Bool | Self::Structure(_) => false,
        }
    }

    /// There is a number inside, except in the structures: their fields are decoded with their own type
    pub(crate) const fn has_number(&self) -> bool {
        match self {
            Self::Number => true,
            Self::List(ty) | Self::Set(ty) | Self::Map(ty) => ty.shape.has_number(),
            Self::Tuple(types) => {
                let mut index = 0;
                while index < types.len() {
                    if types[index].shape.has_number() {
                        return true;
                    }
                    index += 1;
                }
                false
            }
            Self::String | Self::Bool | Self::Untyped | Self::Dynamic(_) | Self::Structure(_) => {
                false
            }
        }
    }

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
        let visited = structure.visit(parents, |field, parents| {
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
        visited.unwrap_or_else(|err| panic!("{err}"));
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
            _ => {
                self.check_plain(&mut Vec::new());
                self.plain_type(parents, true)
                    .unwrap_or_else(|err| panic!("{err}"))
            }
        }
    }

    /// Check that nothing is lost if Terraform only knows the names and the types of the attributes inside
    ///
    /// The structures already checked are given, as the ones inside a dynamic value can be recursive.
    fn check_plain(&self, checked: &mut Vec<Structure>) {
        match self {
            Self::String | Self::Number | Self::Bool | Self::Untyped => {}
            Self::Dynamic(ty) | Self::List(ty) | Self::Set(ty) | Self::Map(ty) => {
                ty.shape.check_plain(checked);
            }
            Self::Tuple(types) => types.iter().for_each(|ty| ty.shape.check_plain(checked)),
            Self::Structure(structure) if checked.contains(structure) => {}
            Self::Structure(structure) => {
                checked.push(*structure);
                (structure.fields)(&mut |field| {
                    use AttributeConstraint::{OptionalWriteOnly, RequiredWriteOnly};
                    assert!(
                        !field.attribute.as_ref().is_some_and(|info| info.sensitive
                            || matches!(info.constraint, OptionalWriteOnly | RequiredWriteOnly)),
                        "the attribute `{}` cannot be sensitive or write-only inside a tuple, an object, nested collections, or a dynamic value: specify it for the whole value",
                        field.name
                    );
                    field.value.shape.check_plain(checked);
                });
            }
        }
    }

    /// Type of all the values, if they cannot have different types
    ///
    /// Terraform only knows the names and the types of the attributes.
    /// The nested dynamic values are not sent with their type if they are inside another one.
    fn plain_type(&self, parents: &mut Parents, dynamic: bool) -> Result<AttributeType, String> {
        let mut plain = |ty: &Element| ty.shape.plain_type(parents, dynamic);
        Ok(match self {
            Self::String => AttributeType::String,
            Self::Number => AttributeType::Number,
            Self::Bool => AttributeType::Bool,
            Self::Dynamic(_) if dynamic => AttributeType::Any,
            Self::Untyped | Self::Dynamic(_) => {
                return Err(
                    "`ValueAny` does not keep its type: use `Dynamic`, or specify the type".into(),
                );
            }
            Self::List(ty) => AttributeType::List(plain(ty)?.into()),
            Self::Set(ty) => AttributeType::Set(plain(ty)?.into()),
            Self::Map(ty) => AttributeType::Map(plain(ty)?.into()),
            Self::Tuple(types) => {
                AttributeType::Tuple(types.iter().map(|ty| plain(ty)).collect::<Result<_, _>>()?)
            }
            Self::Structure(structure) => {
                let mut types = Vec::new();
                structure.visit(parents, |field, parents| {
                    let ty = field.value.shape.plain_type(parents, dynamic);
                    types.push(ty.map(|ty| (field.name.to_string(), ty)));
                })?;
                AttributeType::Object(types.into_iter().collect::<Result<_, _>>()?)
            }
        })
    }

    /// Shape of an element of a collection
    fn element(&self, index: usize) -> &Self {
        match self {
            Self::List(ty) | Self::Set(ty) | Self::Map(ty) => &ty.shape,
            Self::Tuple(types) => types.get(index).map_or(&Self::Untyped, |ty| &ty.shape),
            _ => &Self::Untyped,
        }
    }

    /// Whole type of a value, that includes the ones of the nested values, and its representation for this type
    pub(crate) fn resolve<'a>(
        &self,
        mut value: Plain<'a>,
        received: Option<&AttributeType>,
    ) -> Result<(AttributeType, Plain<'a>), String> {
        let ty = self.type_of(&mut value, received);
        let value = value.conform(&ty)?;
        Ok((ty, value))
    }

    /// Type of a value inside a dynamic one, given the type that was received at the same place
    ///
    /// A collection keeps the kind that was received if its elements allow it.
    /// Otherwise, the type is the one of the schema, or it is inferred if the schema does not specify it.
    fn type_of(&self, value: &mut Plain, received: Option<&AttributeType>) -> AttributeType {
        use AttributeType::{Any, Bool, List, Map, Number, Object, Set, String, Tuple};

        // The type of a value of another kind is not useful, nor the one of a tuple whose length has changed
        let received = received.filter(|ty| match (&*value, ty) {
            (Plain::List(list), Tuple(types)) => types.len() == list.len(),
            (Plain::Null | Plain::Unknown | Plain::Dynamic(..), _)
            | (Plain::List(_), List(_) | Set(_))
            | (Plain::Map(_), Map(_) | Object(_)) => true,
            _ => false,
        });
        let inferred = match (value, received) {
            // A nested value that has its own type was not received there
            (Plain::Dynamic(own, value), _) => {
                let shape = match self {
                    Self::Dynamic(ty) => &ty.shape,
                    _ => &Self::Untyped,
                };
                return shape.type_of(value, if *own == Any { received } else { Some(own) });
            }
            (Plain::Null | Plain::Unknown, Some(ty)) => return ty.clone(),
            (Plain::List(list), _) => {
                let types = list.iter_mut().enumerate().map(|(i, value)| {
                    let received = received.and_then(|ty| ty.element(i));
                    self.element(i).type_of(value, received)
                });
                let types: Vec<_> = types.collect();
                if let Some(ty) = received.and_then(|ty| ty.with_elements(&types)) {
                    return ty;
                }
                Tuple(types)
            }
            (Plain::Map(map), _) => {
                let attribute = |name: &str| received.and_then(|ty| ty.attribute(name));
                let mut types = HashMap::new();
                if let Self::Structure(structure) = self {
                    // The missing attributes have been decoded as null
                    map.retain(|name, value| {
                        !matches!(value, Plain::Null)
                            || received.is_none_or(
                                |ty| matches!(ty, Object(types) if types.contains_key(&**name)),
                            )
                    });
                    (structure.fields)(&mut |field| {
                        if let Some(value) = map.get_mut(field.name) {
                            let ty = field.value.shape.type_of(value, attribute(field.name));
                            types.insert(field.name.to_string(), ty);
                        }
                    });
                }
                for (name, value) in map {
                    types
                        .entry(name.to_string())
                        .or_insert_with(|| self.element(0).type_of(value, attribute(name)));
                }
                if let Some(ty) = received.and_then(|ty| ty.with_elements(types.values())) {
                    return ty;
                }
                Object(types)
            }
            (Plain::Null | Plain::Unknown | Plain::Bytes(_), _) => Any,
            (Plain::Bool(_), _) => Bool,
            (Plain::Int(_) | Plain::Float(_), _) => Number,
            (Plain::String(_), _) => String,
        };
        match received {
            Some(Tuple(_) | Object(_)) => inferred,
            _ => self.plain_type(&mut Vec::new(), false).unwrap_or(inferred),
        }
    }

    /// Complete a value inside a dynamic one, as if Terraform knew the type of the attribute
    ///
    /// The missing attributes are null, and the nested dynamic values are marked, as their type is part of this one.
    pub(crate) fn complete(&self, value: &mut Plain) {
        match (self, value) {
            (_, Plain::Null | Plain::Unknown) => {}
            (Self::Dynamic(ty), value) => {
                ty.shape.complete(value);
                let content = mem::replace(value, Plain::Null);
                *value = Plain::Dynamic(AttributeType::Any, content.into());
            }
            (Self::Structure(structure), Plain::Map(attributes)) => {
                (structure.fields)(&mut |field| {
                    let value = attributes
                        .entry(Cow::Borrowed(field.name))
                        .or_insert(Plain::Null);
                    field.value.shape.complete(value);
                });
            }
            (_, Plain::List(list)) => {
                for (index, value) in list.iter_mut().enumerate() {
                    self.element(index).complete(value);
                }
            }
            (_, Plain::Map(map)) => {
                for value in map.values_mut() {
                    self.element(0).complete(value);
                }
            }
            _ => {}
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
