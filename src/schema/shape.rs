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

use std::{any::type_name, borrow::Cow, marker::PhantomData, ptr};

use super::{
    Attribute, AttributeConstraint, AttributeType, Block, Description, FunctionSchema, NestedBlock,
    Parameter, Type as FunctionType, ValueLike,
    sealed::Type,
    types::{AttributeInfo, FieldVisitor, StructType},
};

/// Rust type: what its Terraform type does not give
#[derive(Clone, Copy)]
pub struct Element {
    pub(super) shape: Shape,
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

/// Schema of a function
impl Element {
    /// Can the value be unknown, along with everything inside
    ///
    /// Terraform does not make the difference: if one of them cannot be unknown,
    /// the function must not be called, instead of failing.
    fn accepts_unknown(&self, checked: &mut Vec<Structure>) -> bool {
        self.unknown
            && match &self.shape {
                Shape::String | Shape::Number | Shape::Bool | Shape::Untyped => true,
                Shape::Dynamic(ty) | Shape::List(ty) | Shape::Set(ty) | Shape::Map(ty) => {
                    ty.accepts_unknown(checked)
                }
                Shape::Tuple(types) => types.iter().all(|ty| ty.accepts_unknown(checked)),
                Shape::Structure(structure) if checked.contains(structure) => true,
                Shape::Structure(structure) => {
                    checked.push(*structure);
                    let mut accepted = true;
                    (structure.fields)(&mut |field| {
                        accepted = accepted && field.value.accepts_unknown(checked);
                    });
                    accepted
                }
            }
    }

    /// Terraform only knows the names and the types of the attributes inside
    fn function_type(&self) -> FunctionType {
        fn convert(ty: AttributeType) -> FunctionType {
            let boxed = |ty: Box<AttributeType>| Box::new(convert(*ty));
            match ty {
                AttributeType::String => FunctionType::String,
                AttributeType::Number => FunctionType::Number,
                AttributeType::Bool => FunctionType::Bool,
                AttributeType::Any => FunctionType::Any,
                AttributeType::List(ty) => FunctionType::List(boxed(ty)),
                AttributeType::Set(ty) => FunctionType::Set(boxed(ty)),
                AttributeType::Map(ty) => FunctionType::Map(boxed(ty)),
                AttributeType::Tuple(types) => {
                    FunctionType::Tuple(types.into_iter().map(convert).collect())
                }
                AttributeType::Object(types) => {
                    let types = types.into_iter().map(|(name, ty)| (name, convert(ty)));
                    FunctionType::Object(types.collect())
                }
                AttributeType::AttributeSingle(_)
                | AttributeType::AttributeList(_)
                | AttributeType::AttributeSet(_)
                | AttributeType::AttributeMap(_) => unreachable!("not a plain type"),
            }
        }
        convert(self.shape.checked_plain_type(&mut Vec::new()))
    }

    fn parameter(&self, field: &Field) -> Parameter {
        use AttributeConstraint::{Optional, Required};
        let Some(AttributeInfo {
            constraint: constraint @ (Optional | Required),
            sensitive: false,
            deprecated: false,
            ..
        }) = &field.attribute
        else {
            panic!(
                "the argument `{}` can only be required, or optional if it can be null",
                field.name
            );
        };
        Parameter {
            name: field.name.to_string(),
            param_type: self.function_type(),
            allow_null: matches!(constraint, Optional),
            allow_unknown: self.accepts_unknown(&mut Vec::new()),
            description: describe(field.description, self.description),
        }
    }

    /// Schema of the function that has these arguments
    pub(super) fn function(&self, summary: String, output: &Self) -> FunctionSchema {
        let Shape::Structure(structure) = &self.shape else {
            unreachable!("only the structures can be used as arguments");
        };
        let mut parameters = Vec::new();
        let mut variadic = None;
        (structure.fields)(&mut |field| {
            assert!(variadic.is_none(), "only the last argument can be variadic");
            if !field.attribute.as_ref().is_some_and(|info| info.variadic) {
                parameters.push(field.value.parameter(field));
                return;
            }
            let Shape::List(ty) = &field.value.shape else {
                panic!("the variadic argument `{}` must be a list", field.name);
            };
            variadic = Some(Parameter {
                allow_null: ty.nullable,
                ..ty.parameter(field)
            });
        });
        FunctionSchema {
            parameters,
            variadic,
            return_type: output.function_type(),
            summary,
            description: (self.description)(),
            deprecated: structure.deprecated.then(String::new),
        }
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
    ) -> Result<(), Cow<'static, str>> {
        if parents.contains(self) {
            return Err(format!(
                "`{}` is recursive: a type that contains itself has no schema",
                (self.name)()
            )
            .into());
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
            _ => self.checked_plain_type(parents),
        }
    }

    /// Type of a value when Terraform only knows the names and the types of the attributes inside
    fn checked_plain_type(&self, parents: &mut Parents) -> AttributeType {
        self.check_plain(&mut Vec::new());
        self.plain_type(parents, true)
            .unwrap_or_else(|err| panic!("{err}"))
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
    fn plain_type(
        &self,
        parents: &mut Parents,
        dynamic: bool,
    ) -> Result<AttributeType, Cow<'static, str>> {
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

    /// Type of all the values that are inside a dynamic one, if they cannot have different types
    pub(crate) fn declared(&self) -> Option<AttributeType> {
        self.plain_type(&mut Vec::new(), false).ok()
    }

    /// Shape of a value that is not null, without its dynamic wrapper
    pub(crate) fn content(&'static self) -> &'static Self {
        match self {
            Self::Dynamic(ty) => ty.shape.content(),
            _ => self,
        }
    }

    /// Names and shapes of the attributes of a structure
    pub(crate) fn fields(&self) -> Vec<(&'static str, &'static Self)> {
        let mut fields = Vec::new();
        if let Self::Structure(structure) = self {
            (structure.fields)(&mut |field| fields.push((field.name, &field.value.shape)));
        }
        fields
    }

    /// Shape of an element of a collection
    pub(crate) fn element(&self, index: usize) -> &'static Self {
        match self {
            Self::List(ty) | Self::Set(ty) | Self::Map(ty) => &ty.shape,
            Self::Tuple(types) => types.get(index).map_or(&Self::Untyped, |ty| &ty.shape),
            _ => &Self::Untyped,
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
