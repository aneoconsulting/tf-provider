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

//! Schema deduced from the Rust types

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    convert::Infallible,
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    path::PathBuf,
};

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{DeserializeSeed, Error, Visitor, value::UnitDeserializer},
};

use crate::{
    AttributePath, Diagnostics, de,
    schema::{Attribute, AttributeType, Block, Description, NestedBlock, Schema},
    value::{Required, StructEmpty, Value, ValueAny, serde_as_vec},
};

/// Marker of the shapes, that is only implemented by the types of the module [`shape`]
///
/// It is not exported, so it cannot be implemented by the other crates.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a shape",
    note = "for a custom type, use `Leaf<{Self}>`, `Struct<{Self}>`, or the shape of another type"
)]
pub trait Shape {}

/// Types of some fields: a tuple of at most 16 types
///
/// Like [`Shape`], the lists are not exported.
#[diagnostic::on_unimplemented(message = "`{Self}` is not a list of supported fields")]
pub trait FieldList {
    const COUNT: usize;
    type Refs<'a>
    where
        Self: 'a;
}

/// Types of some attributes: a tuple of at most 16 types
#[diagnostic::on_unimplemented(message = "`{Self}` is not a list of attributes")]
pub trait AttributeList: FieldList {
    fn schema(infos: &mut Infos<'_, AttributeInfo>, attributes: &mut HashMap<String, Attribute>);
    fn validate(
        refs: Self::Refs<'_>,
        infos: &mut Infos<'_, AttributeInfo>,
        diags: &mut Diagnostics,
        path: &AttributePath,
    );
}

/// Types of some blocks: a tuple of at most 16 types
#[diagnostic::on_unimplemented(message = "`{Self}` is not a list of blocks")]
pub trait BlockList: FieldList {
    fn schema(infos: &mut Infos<'_, BlockInfo>, blocks: &mut HashMap<String, NestedBlock>);
    fn validate(
        refs: Self::Refs<'_>,
        infos: &mut Infos<'_, BlockInfo>,
        diags: &mut Diagnostics,
        path: &AttributePath,
    );
}

/// What a value is made of, see [`ValueLike::Shape`]
///
/// The shapes only exist at compile time: they are never constructed.
/// The library uses them to compute the schema, and to know if a type can be used as an attribute or as a block.
pub mod shape {
    use std::marker::PhantomData;

    use super::{AttributeList, BlockList, FieldList, private};
    use crate::{
        AttributePath, Diagnostics,
        schema::{AttributeConstraint, AttributeType},
    };

    /// The library does not look inside: `T` gives the [type](LeafType) of the attribute
    pub struct Leaf<T: ?Sized>(PhantomData<T>);
    /// Named fields of different types: `T` gives [their list](StructType)
    pub struct Struct<T>(PhantomData<T>);
    /// Ordered `T`
    pub struct List<T>(PhantomData<T>);
    /// Unordered, and unique `T`
    pub struct Set<T>(PhantomData<T>);
    /// Named `T`
    pub struct Map<T>(PhantomData<T>);
    /// Ordered values of different types, `T` being a tuple of these types
    pub struct Tuple<T>(PhantomData<T>);

    /// Type of a [`Leaf`]
    pub trait LeafType {
        /// Equivalent type
        ///
        /// Any type is possible, but the library does not check that everything inside can be unknown.
        fn attribute_type() -> AttributeType;
    }

    /// Content of a [`Struct`]
    ///
    /// It is meant to be derived with [`Schema`](derive@crate::schema::Schema).
    /// It can also be written by hand, the types, the information,
    /// and the references of the fields being in the same order:
    ///
    /// ```
    /// use tf_provider::{
    ///     AttributePath, Diagnostics,
    ///     schema::{AttributeConstraint, Schema, ValueLike, shape::*},
    ///     value::{Required, Value},
    /// };
    ///
    /// struct Server {
    ///     name: Required<String>,
    ///     port: Value<u16>,
    /// }
    ///
    /// impl ValueLike for Server {
    ///     type Shape = Struct<Self>;
    ///
    ///     fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
    ///         self.validate_fields(diags, &path);
    ///     }
    /// }
    ///
    /// impl StructType for Server {
    ///     type Attributes = (Required<String>, Value<u16>);
    ///     type Blocks = ();
    ///
    ///     const ATTRIBUTES: &'static [AttributeInfo] = &[
    ///         AttributeInfo::new("name", AttributeConstraint::Required),
    ///         AttributeInfo::new("port", AttributeConstraint::Optional),
    ///     ];
    ///
    ///     fn attributes(&self) -> Refs<'_, Self::Attributes> {
    ///         (&self.name, &self.port)
    ///     }
    ///     fn blocks(&self) -> Refs<'_, Self::Blocks> {}
    /// }
    ///
    /// assert_eq!(Schema::of::<Server>().block.attributes.len(), 2);
    /// ```
    ///
    /// The types of the fields must be at least as visible as the structure.
    pub trait StructType {
        /// Tuple of the types of the attributes, that must all be [`AttributeLike`](super::AttributeLike)
        ///
        /// See [`Typed`] for the types that are not [`ValueLike`](super::ValueLike),
        /// and [`Group`] for more than 16 attributes.
        type Attributes: AttributeList;
        /// Tuple of the types of the blocks, that must be [`BlockLike`](super::BlockLike), or collections of them
        type Blocks: BlockList;

        /// Version of the schema
        const VERSION: i64 = 1;
        /// Is the structure deprecated when it is used as a block
        const DEPRECATED: bool = false;
        /// Information about each attribute
        const ATTRIBUTES: &'static [AttributeInfo] = &[];
        /// Information about each block
        const BLOCKS: &'static [BlockInfo] = &[];

        /// References to the attributes
        fn attributes(&self) -> Refs<'_, Self::Attributes>;
        /// References to the blocks
        fn blocks(&self) -> Refs<'_, Self::Blocks>;

        /// Validate each field by its type
        ///
        /// It must be called by [`ValueLike::validate`](super::ValueLike::validate), that can also have its own rules.
        fn validate_fields(&self, diags: &mut Diagnostics, path: &AttributePath) {
            private::check_count::<Self>();
            Self::Attributes::validate(
                self.attributes(),
                &mut Self::ATTRIBUTES.iter(),
                diags,
                path,
            );
            Self::Blocks::validate(self.blocks(), &mut Self::BLOCKS.iter(), diags, path);
        }
    }

    /// Information about an attribute that is not given by its type
    #[derive(Clone, Debug)]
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
        /// Type of the attribute, that is required by [`Typed`], and ignored otherwise
        pub attribute_type: Option<fn() -> AttributeType>,
    }

    impl AttributeInfo {
        /// Attribute that only has a name, and a constraint
        pub const fn new(name: &'static str, constraint: AttributeConstraint) -> Self {
            Self {
                name,
                constraint,
                description: "",
                sensitive: false,
                deprecated: false,
                attribute_type: None,
            }
        }
    }

    /// Information about a nested block that is not given by its type
    #[derive(Clone, Debug)]
    pub struct BlockInfo {
        /// Name of the block
        pub name: &'static str,
        /// Description in markdown, the one of the type being used if it is empty
        pub description: &'static str,
    }

    impl BlockInfo {
        /// Block that only has a name
        pub const fn new(name: &'static str) -> Self {
            Self {
                name,
                description: "",
            }
        }
    }

    /// Attribute of any type `T`, whose Terraform type is given by [`AttributeInfo::attribute_type`]
    ///
    /// Such an attribute is not validated by its type.
    pub struct Typed<T>(PhantomData<T>);

    /// Tuple `T` of fields that is itself in a list of fields, to have more than 16 of them
    ///
    /// The references are also grouped in a tuple. A tuple alone would be a single field.
    pub struct Group<T>(PhantomData<T>);

    /// Tuple of references to the fields of the list `T`
    pub type Refs<'a, T> = <T as FieldList>::Refs<'a>;
}

use private::Infos;
use shape::{
    AttributeInfo, BlockInfo, Group, Leaf, LeafType, List, Map, Refs, Set, Struct, StructType,
    Tuple, Typed,
};

/// Rust type that can be used in a schema, as an [attribute](AttributeLike), or as a [block](BlockLike)
///
/// It is implemented by the usual types, the wrappers ([`Value`], [`Required`], [`Option`]), and the collections.
/// It is derived with [`Schema`](derive@crate::schema::Schema) for the structures.
/// Like with serde, a structure whose fields have no names is a tuple,
/// and it is the same as its content if it has only one field.
///
/// It must be implemented for the other custom types:
///
/// ```
/// use serde::{Deserialize, Serialize};
/// use tf_provider::{AttributePath, Diagnostics, schema::{ValueLike, shape::Leaf}};
///
/// #[derive(Serialize, Deserialize)]
/// struct Port(u16);
///
/// impl ValueLike for Port {
///     type Shape = Leaf<u16>;
///
///     fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
///         if self.0 == 0 {
///             diags.error_short("The port cannot be 0", path);
///         }
///     }
/// }
/// ```
///
/// Such a type has the same schema as the one that is in its shape, here a number.
/// Otherwise, it must implement [`LeafType`], and its shape is `Leaf<Self>`.
///
/// | Type          | Null | Unknown | Default constraint | As a block   |
/// |---------------|------|---------|--------------------|--------------|
/// | `T`           | no   | no      | must be explicit   | exactly once |
/// | `Required<T>` | no   | yes     | required           | exactly once |
/// | `Value<T>`    | yes  | yes     | optional           | at most once |
/// | `Option<T>`   | yes  | no      | must be explicit   | not possible |
///
/// A block whose type is a collection, like `Value<Vec<T>>`, can appear any number of times.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used in a schema",
    note = "structures derive `Schema`, and other types implement `ValueLike`"
)]
pub trait ValueLike {
    /// What the value is made of: one of the types of the module [`shape`]
    ///
    /// The wrappers have the shape of what they contain: `Value<Vec<T>>` has the same shape as `Vec<T>`.
    type Shape: Shape;

    /// Can the value be null
    const NULLABLE: bool = false;

    /// Can the value be unknown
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

    /// Validate the value, and all the values it contains
    ///
    /// The implementations are not called for the values that are null or unknown.
    ///
    /// With the derive macro, a field or a structure can also be validated by a function.
    /// It receives the whole field, even if it is null or unknown:
    ///
    /// ```
    /// use tf_provider::{AttributePath, Diagnostics, schema::Schema, value::{Required, Value}};
    ///
    /// #[derive(Schema)]
    /// #[tf(validate = check_range)]
    /// struct Range {
    ///     #[tf(validate = check_port)]
    ///     from: Required<u16>,
    ///     to: Value<u16>,
    /// }
    ///
    /// fn check_port(port: &Required<u16>, diags: &mut Diagnostics, path: AttributePath) {
    ///     if let Required::Value(0) = port {
    ///         diags.error_short("The port cannot be 0", path);
    ///     }
    /// }
    ///
    /// fn check_range(range: &Range, diags: &mut Diagnostics, path: AttributePath) {
    ///     if let (Required::Value(from), Value::Value(to)) = (&range.from, &range.to) {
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
/// It cannot be implemented: it is deduced from the [shape](ValueLike::Shape) of the type.
/// The collections can be used as attributes if their elements can, and the structures if they have no blocks.
#[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as an attribute")]
pub trait AttributeLike: ValueLike<Shape: private::AttributeShape> {
    /// Equivalent type
    fn attribute_type() -> AttributeType;
}

impl<T: ValueLike<Shape: private::AttributeShape> + ?Sized> AttributeLike for T {
    fn attribute_type() -> AttributeType {
        <T::Shape as private::AttributeShape>::attribute_type()
    }
}

/// Rust type that can be used as a block
///
/// It cannot be implemented: it is deduced from the [shape](ValueLike::Shape) of the type, that must be a structure.
/// A field can be used for nested blocks if its type, or the elements of its collection, can be used as a block.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used as a block",
    note = "only the structures can be used as blocks: derive `Schema`, or implement `StructType`"
)]
pub trait BlockLike: ValueLike<Shape: private::StructShape> {
    /// Content of the block
    fn block() -> Block;
}

#[diagnostic::do_not_recommend]
impl<T: ValueLike<Shape: private::StructShape> + ?Sized> BlockLike for T {
    fn block() -> Block {
        Block {
            description: T::description(),
            ..<T::Shape as private::StructShape>::block()
        }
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

macro_rules! schema_type {
    ($($variant:ident: $($ty:ty),*;)*) => {
        $($(impl ValueLike for $ty {
            type Shape = Leaf<Self>;
        }
        impl LeafType for $ty {
            fn attribute_type() -> AttributeType {
                AttributeType::$variant
            }
        })*)*
    };
}
schema_type! {
    String: String, str, char, PathBuf;
    String: IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6;
    Number: i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize, f32, f64;
    Bool: bool;
}

impl ValueLike for StructEmpty {
    type Shape = Struct<Self>;
}

impl StructType for StructEmpty {
    type Attributes = ();
    type Blocks = ();

    fn attributes(&self) -> Refs<'_, Self::Attributes> {}
    fn blocks(&self) -> Refs<'_, Self::Blocks> {}
}

impl ValueLike for ValueAny {
    type Shape = Leaf<Self>;
    const NULLABLE: bool = true;
    const UNKNOWN: bool = true;

    fn residual(&self) -> Option<Value<Infallible>> {
        match self {
            Self::Null => Some(Value::Null),
            Self::Unknown => Some(Value::Unknown),
            _ => None,
        }
    }
}

impl LeafType for ValueAny {
    fn attribute_type() -> AttributeType {
        AttributeType::Any
    }
}

macro_rules! schema_pointer {
    ($([$($generics:tt)*] $ty:ty),* $(,)?) => {
        $(impl<T: ValueLike + $($generics)*> ValueLike for $ty {
            type Shape = T::Shape;
            const NULLABLE: bool = T::NULLABLE;
            const UNKNOWN: bool = T::UNKNOWN;

            fn description() -> Description {
                T::description()
            }

            fn residual(&self) -> Option<Value<Infallible>> {
                T::residual(self)
            }

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                T::validate(self, diags, path)
            }
        })*
    };
}
schema_pointer!(
    [Sized] Box<T>,
    [?Sized] &T,
    [ToOwned + ?Sized] Cow<'_, T>,
);

macro_rules! schema_wrapper {
    ($($ty:ident: $nullable:expr, $unknown:expr, $value:path, { $($none:path => $residual:expr),* };)*) => {
        $(impl<T: ValueLike> ValueLike for $ty<T> {
            type Shape = T::Shape;
            const NULLABLE: bool = $nullable;
            const UNKNOWN: bool = $unknown;

            fn description() -> Description {
                T::description()
            }

            fn residual(&self) -> Option<Value<Infallible>> {
                match self {
                    $value(value) => value.residual(),
                    $($none => Some($residual),)*
                }
            }

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                if let $value(value) = self {
                    value.validate(diags, path);
                }
            }
        })*
    };
}
schema_wrapper! {
    Value: true, true, Value::Value, { Value::Null => Value::Null, Value::Unknown => Value::Unknown };
    Required: false, true, Required::Value, { Required::Unknown => Value::Unknown };
    Option: true, false, Some, { None => Value::Null };
}

macro_rules! schema_collection {
    ($([$($generics:tt)*] $ty:ty => $shape:ident, $validate:expr;)*) => {
        $(impl<$($generics)* T: ValueLike> ValueLike for $ty {
            type Shape = $shape<T>;

            fn description() -> Description {
                T::description()
            }

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                $validate(self, diags, path)
            }
        })*
    };
}
schema_collection! {
    [] Vec<T> => List, validate_list;
    [] BTreeSet<T> => Set, validate_set;
    [S,] HashSet<T, S> => Set, validate_set;
    [K: Serialize,] BTreeMap<K, T> => Map, validate_map;
    [K: Serialize, S,] HashMap<K, T, S> => Map, validate_map;
}

fn validate_list<T: ValueLike>(list: &[T], diags: &mut Diagnostics, path: AttributePath) {
    for (index, value) in list.iter().enumerate() {
        value.validate(diags, path.clone().index(index as i64));
    }
}

/// Terraform has no path for the elements of a set
fn validate_set<'a, T: ValueLike + 'a>(
    set: impl IntoIterator<Item = &'a T>,
    diags: &mut Diagnostics,
    path: AttributePath,
) {
    for value in set {
        value.validate(diags, path.clone());
    }
}

fn validate_map<'a, K: Serialize + 'a, T: ValueLike + 'a>(
    map: impl IntoIterator<Item = (&'a K, &'a T)>,
    diags: &mut Diagnostics,
    path: AttributePath,
) {
    for (key, value) in map {
        // The key as Terraform knows it
        let path = match serde_json::to_value(key) {
            Ok(serde_json::Value::String(key)) => path.clone().key(key),
            _ => path.clone(),
        };
        value.validate(diags, path);
    }
}

/// Call a macro for all the sizes of tuples, up to 16 like serde
macro_rules! tuple_sizes {
    ($macro:ident) => {
        tuple_sizes!($macro [] A 0 B 1 C 2 D 3 E 4 F 5 G 6 H 7 I 8 J 9 K 10 L 11 M 12 N 13 O 14 P 15);
    };
    ($macro:ident [$($done:tt)*]) => {};
    ($macro:ident [$($done:tt)*] $name:ident $index:tt $($rest:tt)*) => {
        $macro!($($done)* $name $index);
        tuple_sizes!($macro [$($done)* $name $index] $($rest)*);
    };
}

macro_rules! schema_tuple {
    ($($name:ident $index:tt)*) => {
        impl<$($name: AttributeLike),*> ValueLike for ($($name,)*) {
            type Shape = Tuple<Self>;

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                $(self.$index.validate(diags, path.clone().index($index));)*
            }
        }
    };
}
tuple_sizes!(schema_tuple);

/// Used by the generated code, and by the public traits
#[doc(hidden)]
pub mod private {
    use std::slice;

    pub use serde;

    use super::*;

    /// Shape that can be used as an attribute
    ///
    /// The rules depend on the shape, so they cannot be directly on [`AttributeLike`]:
    /// the implementations would overlap.
    #[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as an attribute")]
    pub trait AttributeShape {
        /// Can all the values inside be unknown
        const CONTENT_ACCEPTS_UNKNOWN: bool;

        fn attribute_type() -> AttributeType;
    }

    /// Shape that is the content of a block
    #[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as a block")]
    pub trait StructShape: BlockShape {
        /// Block without its description
        fn block() -> Block;
    }

    /// Shape that can be used for a field that is a nested block
    #[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as a block")]
    pub trait BlockShape {
        /// The value is not a collection
        const SINGLE: bool;
        const NESTED: fn(Block) -> NestedBlock;

        fn content() -> Block;
    }

    /// List of the blocks of a structure that is used as an attribute
    #[diagnostic::on_unimplemented(
        message = "a structure with blocks cannot be used as an attribute"
    )]
    pub trait NoBlocks {}
    impl NoBlocks for () {}

    impl<T: ?Sized> Shape for Leaf<T> {}
    impl<T: LeafType + ?Sized> AttributeShape for Leaf<T> {
        const CONTENT_ACCEPTS_UNKNOWN: bool = true;

        fn attribute_type() -> AttributeType {
            T::attribute_type()
        }
    }

    /// The types of the fields must match the information about them
    pub const fn check_count<T: StructType + ?Sized>() {
        const {
            assert!(
                T::Attributes::COUNT == T::ATTRIBUTES.len() && T::Blocks::COUNT == T::BLOCKS.len(),
                "`ATTRIBUTES` and `BLOCKS` must have one element per field"
            );
        }
    }

    fn attributes<T: StructType>() -> HashMap<String, Attribute> {
        check_count::<T>();
        let mut attributes = HashMap::with_capacity(T::ATTRIBUTES.len());
        T::Attributes::schema(&mut T::ATTRIBUTES.iter(), &mut attributes);
        attributes
    }

    impl<T> Shape for Struct<T> {}
    impl<T: StructType<Blocks: NoBlocks>> AttributeShape for Struct<T> {
        // The structures check their own fields
        const CONTENT_ACCEPTS_UNKNOWN: bool = true;

        fn attribute_type() -> AttributeType {
            AttributeType::AttributeSingle(attributes::<T>())
        }
    }
    impl<T: StructType> StructShape for Struct<T> {
        fn block() -> Block {
            let mut blocks = HashMap::with_capacity(T::BLOCKS.len());
            T::Blocks::schema(&mut T::BLOCKS.iter(), &mut blocks);
            Block {
                version: T::VERSION,
                attributes: attributes::<T>(),
                blocks,
                description: Description::markdown(""),
                deprecated: T::DEPRECATED,
            }
        }
    }
    impl<T: StructType> BlockShape for Struct<T> {
        const SINGLE: bool = true;
        const NESTED: fn(Block) -> NestedBlock = NestedBlock::Single;

        fn content() -> Block {
            Self::block()
        }
    }

    macro_rules! collection_shape {
        ($($shape:ident, $structures:ident;)*) => {
            $(impl<T> Shape for $shape<T> {}
            impl<T: AttributeLike> AttributeShape for $shape<T> {
                const CONTENT_ACCEPTS_UNKNOWN: bool = accepts_unknown::<T>();

                fn attribute_type() -> AttributeType {
                    match T::attribute_type() {
                        AttributeType::AttributeSingle(attrs) => AttributeType::$structures(attrs),
                        element => AttributeType::$shape(element.into()),
                    }
                }
            }
            impl<T: BlockLike> BlockShape for $shape<T> {
                const SINGLE: bool = false;
                const NESTED: fn(Block) -> NestedBlock = NestedBlock::$shape;

                fn content() -> Block {
                    T::block()
                }
            })*
        };
    }
    collection_shape! {
        List, AttributeList;
        Set, AttributeSet;
        Map, AttributeMap;
    }

    impl<T> Shape for Tuple<T> {}
    macro_rules! tuple_shape {
        ($($name:ident $index:tt)*) => {
            impl<$($name: AttributeLike),*> AttributeShape for Tuple<($($name,)*)> {
                const CONTENT_ACCEPTS_UNKNOWN: bool = $(accepts_unknown::<$name>())&&*;

                fn attribute_type() -> AttributeType {
                    AttributeType::Tuple(vec![$($name::attribute_type()),*])
                }
            }
        };
    }
    tuple_sizes!(tuple_shape);

    /// Element of a list of fields: one field, or a group of them
    ///
    /// The information about the fields is consumed in order.
    #[diagnostic::on_unimplemented(message = "`{Self}` cannot be used in a schema")]
    pub trait Entry {
        const COUNT: usize;
        type Refs<'a>
        where
            Self: 'a;
    }

    pub type Infos<'a, T> = slice::Iter<'a, T>;

    #[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as an attribute")]
    pub trait AttributeEntry: Entry {
        fn schema(
            infos: &mut Infos<'_, AttributeInfo>,
            attributes: &mut HashMap<String, Attribute>,
        );
        fn validate(
            refs: Self::Refs<'_>,
            infos: &mut Infos<'_, AttributeInfo>,
            diags: &mut Diagnostics,
            path: &AttributePath,
        );
    }

    #[diagnostic::on_unimplemented(message = "`{Self}` cannot be used as a block")]
    pub trait BlockEntry: Entry {
        fn schema(infos: &mut Infos<'_, BlockInfo>, blocks: &mut HashMap<String, NestedBlock>);
        fn validate(
            refs: Self::Refs<'_>,
            infos: &mut Infos<'_, BlockInfo>,
            diags: &mut Diagnostics,
            path: &AttributePath,
        );
    }

    /// Information about the next field
    fn next<'a, T>(infos: &mut Infos<'a, T>) -> &'a T {
        infos
            .next()
            .expect("the number of fields is checked at compile time")
    }

    /// The description of the field has priority over the one of its type
    pub fn describe(field: &str, value: fn() -> Description) -> Description {
        match field.trim() {
            "" => value(),
            description => Description::markdown(description),
        }
    }

    fn insert_attribute(
        attributes: &mut HashMap<String, Attribute>,
        info: &AttributeInfo,
        attr_type: AttributeType,
        description: fn() -> Description,
    ) {
        let attribute = Attribute {
            attr_type,
            description: describe(info.description, description),
            constraint: info.constraint.clone(),
            sensitive: info.sensitive,
            deprecated: info.deprecated,
        };
        attributes.insert(info.name.into(), attribute);
    }

    impl<T: ValueLike> Entry for T {
        const COUNT: usize = 1;
        type Refs<'a>
            = &'a T
        where
            T: 'a;
    }

    impl<T: AttributeLike> AttributeEntry for T {
        fn schema(
            infos: &mut Infos<'_, AttributeInfo>,
            attributes: &mut HashMap<String, Attribute>,
        ) {
            insert_attribute(attributes, next(infos), T::attribute_type(), T::description);
        }

        fn validate(
            value: &T,
            infos: &mut Infos<'_, AttributeInfo>,
            diags: &mut Diagnostics,
            path: &AttributePath,
        ) {
            ValueLike::validate(value, diags, path.clone().attribute(next(infos).name));
        }
    }

    impl<T: ValueLike<Shape: BlockShape>> BlockEntry for T {
        fn schema(infos: &mut Infos<'_, BlockInfo>, blocks: &mut HashMap<String, NestedBlock>) {
            let info = next(infos);
            let block = Block {
                description: describe(info.description, T::description),
                ..T::Shape::content()
            };
            let block = if is_optional_block::<T>() {
                NestedBlock::Optional(block)
            } else {
                T::Shape::NESTED(block)
            };
            blocks.insert(info.name.into(), block);
        }

        fn validate(
            value: &T,
            infos: &mut Infos<'_, BlockInfo>,
            diags: &mut Diagnostics,
            path: &AttributePath,
        ) {
            let mut path = path.clone().attribute(next(infos).name);
            if is_optional_block::<T>() {
                path = path.index(0);
            }
            ValueLike::validate(value, diags, path);
        }
    }

    impl<T> Entry for Typed<T> {
        const COUNT: usize = 1;
        type Refs<'a>
            = &'a T
        where
            T: 'a;
    }

    impl<T> AttributeEntry for Typed<T> {
        fn schema(
            infos: &mut Infos<'_, AttributeInfo>,
            attributes: &mut HashMap<String, Attribute>,
        ) {
            let info = next(infos);
            let Some(attribute_type) = info.attribute_type else {
                panic!("the attribute `{}` has no type", info.name);
            };
            insert_attribute(attributes, info, attribute_type(), || {
                Description::markdown("")
            });
        }

        fn validate(
            _: &T,
            infos: &mut Infos<'_, AttributeInfo>,
            _: &mut Diagnostics,
            _: &AttributePath,
        ) {
            next(infos);
        }
    }

    macro_rules! typed_list {
        ($list:ident, $entry:ident, $info:ident, $field:ident; $($name:ident $index:tt)*) => {
            #[allow(unused_variables)]
            impl<$($name: $entry),*> $list for ($($name,)*) {
                fn schema(infos: &mut Infos<'_, $info>, fields: &mut HashMap<String, $field>) {
                    $($name::schema(infos, fields);)*
                }

                fn validate(
                    refs: Self::Refs<'_>,
                    infos: &mut Infos<'_, $info>,
                    diags: &mut Diagnostics,
                    path: &AttributePath,
                ) {
                    $($name::validate(refs.$index, infos, diags, path);)*
                }
            }
        };
    }
    macro_rules! field_list {
        ($($name:ident $index:tt)*) => {
            impl<$($name: Entry),*> FieldList for ($($name,)*) {
                const COUNT: usize = 0 $(+ $name::COUNT)*;
                type Refs<'a> = ($($name::Refs<'a>,)*) where Self: 'a;
            }
            typed_list!(AttributeList, AttributeEntry, AttributeInfo, Attribute; $($name $index)*);
            typed_list!(BlockList, BlockEntry, BlockInfo, NestedBlock; $($name $index)*);
        };
    }
    field_list!();
    tuple_sizes!(field_list);

    // A group is a list that is also an element
    impl<T: FieldList> Entry for Group<T> {
        const COUNT: usize = T::COUNT;
        type Refs<'a>
            = T::Refs<'a>
        where
            Self: 'a;
    }
    macro_rules! group {
        ($($list:ident, $entry:ident, $info:ident, $field:ident;)*) => {
            $(impl<T: $list> $entry for Group<T> {
                fn schema(infos: &mut Infos<'_, $info>, fields: &mut HashMap<String, $field>) {
                    T::schema(infos, fields);
                }

                fn validate(
                    refs: Self::Refs<'_>,
                    infos: &mut Infos<'_, $info>,
                    diags: &mut Diagnostics,
                    path: &AttributePath,
                ) {
                    T::validate(refs, infos, diags, path);
                }
            })*
        };
    }
    group! {
        AttributeList, AttributeEntry, AttributeInfo, Attribute;
        BlockList, BlockEntry, BlockInfo, NestedBlock;
    }

    /// Optional block, that is encoded as a list of at most one element
    ///
    /// Terraform also has a nesting mode for a single block, but a `dynamic` block that is not known yet
    /// would be planned as present, and the plan would be inconsistent if it is absent in the end.
    const fn is_optional_block<T: ValueLike<Shape: BlockShape>>() -> bool {
        T::Shape::SINGLE && T::NULLABLE
    }

    /// Can the value be unknown, as well as everything inside
    ///
    /// Terraform can send a known collection that has unknown elements: `[80, other_resource.x.port]`.
    pub const fn accepts_unknown<T: AttributeLike>() -> bool {
        T::UNKNOWN && T::Shape::CONTENT_ACCEPTS_UNKNOWN
    }

    /// Can the type hold all the blocks that Terraform can send
    ///
    /// Only a block that is always present cannot be unknown.
    pub const fn accepts_blocks<T: ValueLike<Shape: BlockShape>>() -> bool {
        T::UNKNOWN || (T::Shape::SINGLE && !T::NULLABLE)
    }

    /// Check that the type of a field can be used as an attribute
    pub const fn check_attribute<T: AttributeLike>() {}

    /// Check that the type of a field can be used as a block
    pub const fn check_block<T: ValueLike<Shape: BlockShape>>() {}

    pub fn required<T, E: Error>(value: Option<T>, name: &'static str) -> Result<T, E> {
        value.ok_or_else(|| E::missing_field(name))
    }

    /// Get the index of the field
    pub struct FieldNames(pub &'static [&'static str]);

    impl<'de> DeserializeSeed<'de> for FieldNames {
        type Value = Option<usize>;

        fn deserialize<D: Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> Result<Self::Value, D::Error> {
            deserializer.deserialize_identifier(self)
        }
    }

    impl Visitor<'_> for FieldNames {
        type Value = Option<usize>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("field identifier")
        }

        fn visit_str<E>(self, name: &str) -> Result<Self::Value, E> {
            Ok(self.0.iter().position(|other| *other == name))
        }
    }

    /// Encoding of a nested block
    pub struct BlockRef<'a, T>(pub &'a T);

    impl<T: ValueLike<Shape: BlockShape> + Serialize> Serialize for BlockRef<'_, T> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            if !is_optional_block::<T>() {
                return self.0.serialize(serializer);
            }
            let block = match self.0.residual() {
                None => Value::Value(self.0),
                Some(residual) => residual.map(|never| match never {}),
            };
            serde_as_vec::serialize(&block, serializer)
        }
    }

    /// Decoding of a nested block
    pub struct BlockOwned<T>(pub T);

    impl<'de, T: ValueLike<Shape: BlockShape> + Deserialize<'de>> Deserialize<'de> for BlockOwned<T> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            if const { !is_optional_block::<T>() } {
                return T::deserialize(deserializer).map(Self);
            }
            let human_readable = deserializer.is_human_readable();
            match serde_as_vec::deserialize(deserializer)? {
                Value::Value(block) => Ok(block),
                Value::Null => T::deserialize(UnitDeserializer::new()),
                Value::Unknown => de::unknown(human_readable),
            }
            .map(Self)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet, HashMap},
        fmt::Debug,
        net::IpAddr,
    };

    use serde::{Deserialize, Serialize, de::DeserializeOwned};
    use serde_json::json;

    use crate::{
        AttributePath, Diagnostic, Diagnostics, RawValue, map,
        schema::{
            Attribute, AttributeConstraint, AttributeLike, AttributeType, Block, BlockLike,
            Description, NestedBlock, Schema, ValueLike,
            shape::{self, AttributeInfo, BlockInfo, Refs, StructType},
        },
        value::{
            self, Required, StructEmpty, Value, ValueAny, ValueList, ValueMap, ValueSet,
            ValueString,
        },
    };

    /// Port of a rule
    #[derive(Debug, PartialEq, Schema)]
    struct Port {
        #[tf(required)]
        number: Value<u16>,
        #[tf(optional, computed, sensitive, deprecated)]
        r#type: Option<String>,
    }

    /// A state
    ///
    /// With *details*
    #[derive(Debug, PartialEq, Schema)]
    #[tf(version = 3, deprecated)]
    struct State<'a> {
        /// Identifier
        #[tf(computed)]
        id: ValueString<'a>,
        #[tf(optional)]
        ip: Value<IpAddr>,
        #[tf(required, write_only)]
        secret: Value<String>,
        #[tf(optional)]
        ports: ValueList<Value<Port>>,
        #[tf(optional, rename = "by_name")]
        named: ValueMap<'a, Port>,
        #[tf(optional, type = AttributeType::Any)]
        custom: serde_json::Value,
        #[tf(block)]
        single: Port,
        /// Many ports
        #[tf(block)]
        many: ValueList<Port>,
        #[tf(block)]
        maybe: Value<Port>,
    }

    /// Same as `State`, but with serde
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct SerdePort {
        number: Value<u16>,
        r#type: Option<String>,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct SerdeState<'a> {
        id: ValueString<'a>,
        ip: Value<IpAddr>,
        secret: Value<String>,
        ports: ValueList<Value<SerdePort>>,
        #[serde(rename = "by_name")]
        named: ValueMap<'a, SerdePort>,
        custom: serde_json::Value,
        single: SerdePort,
        many: ValueList<SerdePort>,
        #[serde(with = "value::serde_as_vec")]
        maybe: Value<SerdePort>,
    }

    fn state() -> serde_json::Value {
        let port = json!({"number": 80, "type": null});
        json!({
            "id": "a", "ip": "1.2.3.4", "secret": null, "custom": [1, "a"],
            "ports": [port, null, {"number": 81, "type": "tcp"}],
            "by_name": {"http": port}, "single": port, "many": [port, port], "maybe": [port],
        })
    }

    #[test]
    fn schema() {
        let attribute = |attr_type, constraint, description| Attribute {
            attr_type,
            constraint,
            description: Description::markdown(description),
            ..Default::default()
        };
        let port: HashMap<String, Attribute> = map! {
            "number" => attribute(AttributeType::Number, AttributeConstraint::Required, ""),
            "type" => Attribute {
                sensitive: true,
                deprecated: true,
                ..attribute(AttributeType::String, AttributeConstraint::OptionalComputed, "")
            },
        };
        let block = |description| Block {
            attributes: port.clone(),
            description: Description::markdown(description),
            ..Default::default()
        };
        let expected = Schema {
            version: 3,
            block: Block {
                version: 3,
                attributes: map! {
                    "id" => attribute(AttributeType::String, AttributeConstraint::Computed, "Identifier"),
                    "ip" => attribute(AttributeType::String, AttributeConstraint::Optional, ""),
                    "secret" => attribute(AttributeType::String, AttributeConstraint::RequiredWriteOnly, ""),
                    "ports" => attribute(AttributeType::AttributeList(port.clone()), AttributeConstraint::Optional, "Port of a rule"),
                    "by_name" => attribute(AttributeType::AttributeMap(port.clone()), AttributeConstraint::Optional, "Port of a rule"),
                    "custom" => attribute(AttributeType::Any, AttributeConstraint::Optional, ""),
                },
                blocks: map! {
                    "single" => NestedBlock::Single(block("Port of a rule")),
                    "many" => NestedBlock::List(block("Many ports")),
                    "maybe" => NestedBlock::Optional(block("Port of a rule")),
                },
                description: Description::markdown("A state\n\nWith *details*"),
                deprecated: true,
            },
        };
        assert_eq!(Schema::of::<State>(), expected);
    }

    fn check<T: Debug + DeserializeOwned + Serialize, U: Debug + DeserializeOwned + Serialize>(
        json: &serde_json::Value,
    ) {
        for raw in [
            RawValue::MessagePack(rmp_serde::to_vec(json).unwrap()),
            RawValue::Json(serde_json::to_vec(json).unwrap()),
        ] {
            let (mut d1, mut d2) = Default::default();
            let derived = raw.deserialize::<T>(&mut d1);
            let expected = raw.deserialize::<U>(&mut d2);
            assert_eq!(
                format!("{derived:?}"),
                format!("{expected:?}").replace("Serde", "")
            );
            let error = |d: Diagnostics| {
                d.errors
                    .into_iter()
                    .map(|e| (e.summary.replace("Serde", ""), e.detail, e.attribute))
                    .next()
            };
            assert_eq!(error(d1), error(d2));
            if let (Some(derived), Some(expected)) = (derived, expected) {
                let mut diags = Diagnostics::default();
                assert_eq!(
                    RawValue::serialize(&mut diags, &derived),
                    RawValue::serialize(&mut diags, &expected)
                );
                assert!(diags.errors.is_empty());
            }
        }
    }

    #[test]
    fn same_as_serde() {
        check::<State, SerdeState>(&state());
        for (pointer, value) in [
            ("/ports/2/number", json!("http")),
            ("/ports", json!(null)),
            (
                "/ports/0",
                json!({"number": 1, "type": null, "ignored": [1, {"a": 2}]}),
            ),
            ("/by_name/http/number", json!(70000)),
            ("/single", json!(null)),
            ("/maybe", json!([])),
            ("/many/1", json!({"type": "a"})),
            ("/ip", json!("localhost")),
        ] {
            let mut state = state();
            *state.pointer_mut(pointer).unwrap() = value;
            check::<State, SerdeState>(&state);
        }
    }

    #[test]
    fn write_only() {
        #[derive(Debug, PartialEq, Schema)]
        struct Secret {
            #[tf(required, write_only)]
            value: Value<String>,
        }
        let mut diags = Diagnostics::default();
        let json = |value| RawValue::MessagePack(rmp_serde::to_vec(&value).unwrap());
        let decoded: Vec<Secret> = json(json!([{"value": "a"}]))
            .deserialize(&mut diags)
            .unwrap();
        assert_eq!(decoded[0].value, Value::Value("a".into()));
        assert_eq!(
            RawValue::serialize(&mut diags, &decoded),
            Some(json(json!([{"value": null}])))
        );
    }

    #[test]
    fn borrowed() {
        #[derive(Debug, PartialEq, Schema)]
        struct Borrowed<'a> {
            #[tf(required)]
            value: Value<&'a str>,
            #[tf(optional, borrow)]
            nested: Option<Nested<'a>>,
        }
        #[derive(Debug, PartialEq, Schema)]
        struct Nested<'a> {
            #[tf(required)]
            value: &'a str,
        }
        let data = rmp_serde::to_vec(&json!({"value": "abc", "nested": {"value": "def"}})).unwrap();
        let decoded: Borrowed = rmp_serde::from_slice(&data).unwrap();
        for value in [decoded.value.unwrap(), decoded.nested.unwrap().value] {
            assert!(data.as_ptr_range().contains(&value.as_ptr()));
        }
    }

    #[test]
    fn accepts_unknown() {
        use super::private::accepts_unknown;

        assert!(!accepts_unknown::<i64>());
        assert!(accepts_unknown::<Value<i64>>());
        assert!(!accepts_unknown::<Vec<Value<i64>>>());
        assert!(!accepts_unknown::<Value<Vec<i64>>>());
        assert!(accepts_unknown::<Value<Vec<Value<i64>>>>());
        assert!(accepts_unknown::<Box<Value<Vec<Required<i64>>>>>());
        assert!(!accepts_unknown::<Value<Vec<Value<Vec<i64>>>>>());
        assert!(accepts_unknown::<Value<Vec<Value<Vec<Value<i64>>>>>>());
        assert!(accepts_unknown::<Value<(Value<i64>, Required<String>)>>());
        assert!(!accepts_unknown::<Value<(Value<i64>, String)>>());
        assert!(!accepts_unknown::<Value<Vec<Value<(Value<Vec<i64>>,)>>>>());
    }

    #[test]
    fn default_constraint() {
        #[derive(Debug, PartialEq, Schema)]
        struct Defaults<'a> {
            optional: ValueString<'a>,
            optional_any: ValueAny,
            optional_nested: Value<Port>,
            optional_list: ValueList<ValueAny>,
            #[tf(write_only)]
            optional_secret: Value<String>,
            required: Required<String>,
            required_nested: Required<Port>,
            required_map: Required<BTreeMap<String, Required<i64>>>,
            #[tf(write_only)]
            required_secret: Required<String>,
            #[tf(required)]
            required_value: Value<String>,
            #[tf(required)]
            required_plain: String,
            #[tf(computed)]
            computed: ValueMap<'a, String>,
        }
        for (name, attribute) in Schema::of::<Defaults>().block.attributes {
            let expected = match name.as_str() {
                "computed" => AttributeConstraint::Computed,
                "optional_secret" => AttributeConstraint::OptionalWriteOnly,
                "required_secret" => AttributeConstraint::RequiredWriteOnly,
                name if name.starts_with("optional") => AttributeConstraint::Optional,
                _ => AttributeConstraint::Required,
            };
            assert_eq!(attribute.constraint, expected, "{name}");
        }
    }

    #[test]
    fn blocks() {
        #[derive(Debug, PartialEq, Schema)]
        struct Inner {
            #[tf(block)]
            port: Value<Port>,
        }
        #[derive(Debug, PartialEq, Schema)]
        struct Blocks {
            #[tf(block)]
            single: Inner,
            #[tf(block)]
            required: Required<Port>,
            #[tf(block)]
            optional: Value<Inner>,
            #[tf(block)]
            list: ValueList<Value<Inner>>,
            #[tf(block)]
            set: ValueSet<StructEmpty>,
            #[tf(block)]
            map: Required<HashMap<String, Required<Port>>>,
            #[tf(block)]
            boxed: Value<Box<Inner>>,
            #[tf(block)]
            boxes: ValueList<Box<Inner>>,
        }
        let blocks = Schema::of::<Blocks>().block.blocks;
        assert!(matches!(blocks["single"], NestedBlock::Single(_)));
        assert!(matches!(blocks["required"], NestedBlock::Single(_)));
        assert!(matches!(blocks["optional"], NestedBlock::Optional(_)));
        assert!(matches!(blocks["list"], NestedBlock::List(_)));
        assert!(matches!(blocks["set"], NestedBlock::Set(_)));
        assert!(matches!(blocks["map"], NestedBlock::Map(_)));
        assert!(matches!(blocks["boxed"], NestedBlock::Optional(_)));
        assert!(matches!(blocks["boxes"], NestedBlock::List(_)));
    }

    #[track_caller]
    fn round_trip<T: Debug + PartialEq + Serialize + DeserializeOwned>(value: T, encoded: &[u8]) {
        assert_eq!(rmp_serde::to_vec_named(&value).unwrap(), encoded);
        assert_eq!(rmp_serde::from_slice::<T>(encoded).unwrap(), value);
    }

    #[test]
    fn optional_block() {
        #[derive(Debug, PartialEq, Schema)]
        struct Optional {
            #[tf(block)]
            port: Value<Port>,
        }
        let port = Port {
            number: Value::Value(1),
            r#type: None,
        };
        let encoded = [
            &[0x91, 0x82, 0xa6][..],
            b"number",
            &[1, 0xa4],
            b"type",
            &[0xc0],
        ]
        .concat();
        for (value, encoded) in [
            (Value::Value(port), &encoded[..]),
            (Value::Null, &[0x90]),
            (Value::Unknown, &[0xc7, 0, 0]),
        ] {
            let state = Optional { port: value };
            let encoded = [&[0x81, 0xa4][..], b"port", encoded].concat();
            round_trip(state, &encoded);
        }
        // Null, and too many blocks
        let decode = |json| serde_json::from_value::<Optional>(json);
        assert_eq!(decode(json!({"port": null})).unwrap().port, Value::Null);
        assert_eq!(
            decode(json!({"port": [null, null]}))
                .unwrap_err()
                .to_string(),
            "Try to store multiple elements in a single Value"
        );
    }

    #[test]
    fn residual() {
        let null = Some(Value::Null);
        let unknown = Some(Value::Unknown);
        assert_eq!(1.residual(), None);
        assert_eq!(vec![Value::<i64>::Null].residual(), None);
        assert_eq!(Value::Value(1).residual(), None);
        assert_eq!(Value::<i64>::Null.residual(), null);
        assert_eq!(Value::<i64>::Unknown.residual(), unknown);
        assert_eq!(Required::Value(1).residual(), None);
        assert_eq!(Required::<i64>::Unknown.residual(), unknown);
        assert_eq!(None::<i64>.residual(), null);
        assert_eq!(ValueAny::Bool(true).residual(), None);
        assert_eq!(ValueAny::Unknown.residual(), unknown);
        // The content itself might have no content
        assert_eq!(Value::Value(None::<i64>).residual(), null);
        assert_eq!(Some(Box::new(ValueAny::Unknown)).residual(), unknown);
    }

    #[test]
    fn required() {
        #[derive(Debug, PartialEq, Schema)]
        struct State {
            value: Required<i64>,
        }
        for (value, encoded) in [
            (Required::Value(1), &[1][..]),
            (Required::Unknown, &[0xc7, 0, 0]),
        ] {
            let state = State { value };
            let encoded = [&[0x81, 0xa5][..], b"value", encoded].concat();
            round_trip(state, &encoded);
        }
        let mut diags = Diagnostics::default();
        let raw = RawValue::Json(br#"{"value": null}"#.to_vec());
        assert_eq!(raw.deserialize::<State>(&mut diags), None);
        assert!(diags.errors[0].summary.starts_with("the value is required"));
        assert_eq!(diags.errors[0].attribute, AttributePath::new("value"));
    }

    #[test]
    fn no_name_conflict() {
        // Names that are likely to be used by the generated code
        macro_rules! check {
            ($($name:ident)*) => {
                $({
                    #[derive(Debug, PartialEq, Schema)]
                    struct $name<'de> {
                        state: ValueString<'de>,
                        serializer: Value<i64>,
                        map: Value<i64>,
                        index: Value<i64>,
                        field0: Value<i64>,
                    }
                    let json = json!({"state": "a", "serializer": 1, "map": 2, "index": 3, "field0": 4});
                    let value: $name = serde_json::from_value(json.clone()).unwrap();
                    assert_eq!(serde_json::to_value(&value).unwrap(), json);
                })*
            };
        }
        check!(A D S T Visitor);
    }

    #[derive(Debug, Clone, PartialEq, PartialOrd, Eq, Ord, Serialize, Deserialize)]
    struct Even(i64);
    impl ValueLike for Even {
        type Shape = shape::Leaf<i64>;

        fn description() -> Description {
            Description::markdown("Even number")
        }

        fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
            if self.0 % 2 != 0 {
                diags.error_short("odd", path);
            }
        }
    }

    fn errors(value: &impl ValueLike) -> Vec<Diagnostic> {
        let mut diags = Diagnostics::default();
        value.validate(&mut diags, AttributePath::root());
        diags.errors
    }

    fn error_paths(value: &impl ValueLike) -> Vec<String> {
        let errors = errors(value).into_iter();
        errors.map(|error| error.attribute.to_string()).collect()
    }

    /// Check the path and the summary of the validation errors
    #[track_caller]
    fn check_errors(value: &impl ValueLike, expected: &[(&str, &str)]) {
        let errors = errors(value).into_iter();
        let errors: Vec<_> = errors
            .map(|error| (error.attribute.to_string(), error.summary))
            .collect();
        let errors: Vec<_> = errors
            .iter()
            .map(|(path, summary)| (&**path, &**summary))
            .collect();
        assert_eq!(errors, expected);
    }

    #[test]
    fn validate() {
        #[derive(Debug, PartialEq, Schema)]
        struct Leaf {
            even: Value<Even>,
        }
        #[derive(Debug, PartialEq, Schema)]
        struct Tree {
            #[tf(rename = "renamed")]
            value: Required<Even>,
            list: ValueList<Value<Leaf>>,
            set: Value<BTreeSet<Value<Even>>>,
            map: Value<BTreeMap<IpAddr, Value<Even>>>,
            tuple: Value<(Value<i64>, Value<Even>)>,
            #[tf(write_only)]
            secret: Value<Box<Even>>,
            #[tf(optional, type = AttributeType::Any)]
            custom: serde_json::Value,
            #[tf(block)]
            single: Leaf,
            #[tf(block)]
            maybe: Value<Leaf>,
            #[tf(block)]
            many: ValueList<Leaf>,
        }
        let paths = |tree| error_paths(&serde_json::from_value::<Tree>(tree).unwrap());
        let tree = |n: i64| {
            json!({
                "renamed": n, "list": [null, {"even": n}], "set": [n], "map": {"::1": n},
                "tuple": [1, n], "secret": n, "custom": n, "single": {"even": n},
                "maybe": [{"even": n}], "many": [{"even": 0}, {"even": n}],
            })
        };
        assert_eq!(paths(tree(2)), [""; 0]);
        assert_eq!(
            paths(tree(1)),
            [
                "renamed",
                "list[1].even",
                "set",
                "map[\"::1\"]",
                "tuple[1]",
                "secret",
                "single.even",
                "maybe[0].even",
                "many[1].even",
            ]
        );
    }

    #[test]
    fn descriptions() {
        /// From the structure
        #[derive(Debug, PartialEq, Schema)]
        struct Nested {
            x: Value<i64>,
        }
        /// Ignored
        #[derive(Debug, PartialEq, Schema)]
        #[tf(description = "Replaced")]
        struct Described {
            /// From the *field*
            field: Value<Nested>,
            fallback: ValueList<Value<Nested>>,
            custom: Value<Even>,
            none: Value<i64>,
            /// Ignored
            #[tf(description = concat!("Repl", "aced"))]
            replaced: Value<i64>,
            /// Before
            #[doc = include_str!("../LICENSE")]
            included: Value<i64>,
            #[tf(block)]
            block: Value<Nested>,
            #[tf(block, description = "Replaced")]
            replaced_block: Value<Nested>,
        }
        let block = Schema::of::<Described>().block;
        assert_eq!(block.description, Description::markdown("Replaced"));
        let included = format!("Before\n{}", include_str!("../LICENSE").trim_end());
        for (name, expected) in [
            ("field", "From the *field*"),
            ("fallback", "From the structure"),
            ("custom", "Even number"),
            ("none", ""),
            ("replaced", "Replaced"),
            ("included", &included),
        ] {
            let description = &block.attributes[name].description;
            assert_eq!(description.content, expected, "{name}");
        }
        for (name, expected) in [
            ("block", "From the structure"),
            ("replaced_block", "Replaced"),
        ] {
            let NestedBlock::Optional(block) = &block.blocks[name] else {
                panic!("{name}");
            };
            assert_eq!(block.description.content, expected, "{name}");
        }
    }

    #[test]
    fn validate_functions() {
        fn seen<T: Debug + ?Sized>(value: &T, diags: &mut Diagnostics, path: AttributePath) {
            diags.error_short(format!("{value:?}"), path);
        }
        fn slice(value: &[i64], diags: &mut Diagnostics, path: AttributePath) {
            seen(value, diags, path);
        }
        #[derive(Debug, PartialEq, Schema)]
        #[tf(validate = seen)]
        struct Leaf {
            #[tf(rename = "renamed", validate = seen, validate = seen)]
            value: Value<Even>,
        }
        #[derive(Debug, PartialEq, Schema)]
        struct Tree {
            #[tf(required, validate = slice)]
            list: Vec<i64>,
            #[tf(optional, type = AttributeType::Any, validate = seen)]
            custom: serde_json::Value,
            #[tf(block, validate = |_: &_, diags: &mut Diagnostics, path| diags.error_short("closure", path))]
            maybe: Value<Leaf>,
        }
        let check = |tree, expected: &[_]| {
            check_errors(&serde_json::from_value::<Tree>(tree).unwrap(), expected);
        };
        // The functions also see the null values, but a block that is absent has no content to validate
        check(
            json!({"list": [1], "custom": null, "maybe": []}),
            &[("list", "[1]"), ("custom", "Null"), ("maybe", "closure")],
        );
        check(
            json!({"list": [], "custom": null, "maybe": [{"renamed": 1}]}),
            &[
                ("maybe[0].renamed", "odd"),
                ("maybe[0].renamed", "Even(1)"),
                ("maybe[0].renamed", "Even(1)"),
                ("maybe[0]", "Leaf { value: Even(1) }"),
                ("list", "[]"),
                ("custom", "Null"),
                ("maybe", "closure"),
            ],
        );
    }

    #[test]
    fn generic() {
        #[derive(Debug, PartialEq, Schema)]
        struct Attributes<T, U> {
            value: Value<T>,
            list: ValueList<Value<U>>,
            fixed: Value<i64>,
        }
        #[derive(Debug, PartialEq, Schema)]
        struct Blocks<'a, T, U: Clone, const N: usize>
        where
            T: Debug,
        {
            name: ValueString<'a>,
            #[tf(block)]
            maybe: Value<T>,
            #[tf(block)]
            many: ValueList<U>,
            #[tf(optional, type = AttributeType::Any)]
            custom: Option<T>,
        }
        #[derive(Debug, Clone, PartialEq, Schema)]
        struct Leaf {
            even: Value<Even>,
        }

        type Inner = Attributes<Even, Leaf>;
        type Outer<'a> = Blocks<'a, Inner, Leaf, 1>;
        let AttributeType::AttributeSingle(attributes) = Inner::attribute_type() else {
            panic!("not a structure");
        };
        assert_eq!(attributes["value"].attr_type, AttributeType::Number);
        let blocks = Schema::of::<Outer>().block.blocks;
        assert!(
            matches!(&blocks["maybe"], NestedBlock::Optional(block) if block.attributes == attributes)
        );
        assert!(matches!(blocks["many"], NestedBlock::List(_)));

        let inner = json!({"value": 1, "list": [{"even": 3}], "fixed": 4});
        let json = json!({"name": "a", "maybe": [inner], "many": [{"even": 5}], "custom": null});
        let value: Outer = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&value).unwrap(), json);
        assert_eq!(
            error_paths(&value),
            ["maybe[0].value", "maybe[0].list[0].even", "many[0].even"]
        );
    }

    /// More fields than what a tuple supports
    #[test]
    fn many_fields() {
        macro_rules! check {
            ($($name:ident)*) => {
                #[derive(Debug, PartialEq, Schema)]
                struct Many {
                    $($name: Value<Even>,)*
                    #[tf(block)]
                    block: Value<Leaf>,
                }
                #[derive(Debug, PartialEq, Schema)]
                struct Leaf {
                    even: Value<Even>,
                }
                let names = [$(stringify!($name)),*];
                let attributes = Schema::of::<Many>().block.attributes;
                assert_eq!(attributes.len(), names.len());
                assert!(names.iter().all(|name| attributes.contains_key(*name)));

                let value = Many {
                    $($name: Value::Value(Even(1)),)*
                    block: Value::Value(Leaf { even: Value::Value(Even(1)) }),
                };
                assert_eq!(error_paths(&value), [&names[..], &["block[0].even"]].concat());
            };
        }
        check!(a0 a1 a2 a3 a4 a5 a6 a7 a8 a9 b0 b1 b2 b3 b4 b5 b6 b7 b8 b9 c0 c1 c2 c3 c4 c5 c6 c7 c8 c9 d0 d1 d2 d3);
    }

    /// Types that reuse the shape of another one
    #[test]
    fn borrowed_shape() {
        struct Ports(Vec<Port>);
        impl ValueLike for Ports {
            type Shape = shape::List<Port>;
        }
        struct Renamed;
        impl ValueLike for Renamed {
            type Shape = shape::Struct<Port>;

            fn description() -> Description {
                Description::markdown("Renamed")
            }
        }
        assert_eq!(Ports(vec![]).0.len(), 0);
        assert_eq!(Ports::attribute_type(), Vec::<Port>::attribute_type());
        let expected = Block {
            description: Description::markdown("Renamed"),
            ..Port::block()
        };
        assert_eq!(<Value<Renamed>>::block(), expected);
    }

    #[test]
    fn tuple_struct() {
        /// A pair
        #[derive(Debug, PartialEq, Schema)]
        #[tf(validate = pair)]
        struct Pair<'a, T>(#[tf(validate = even)] Value<Even>, Value<&'a str>, Value<T>);
        fn even(_: &Value<Even>, diags: &mut Diagnostics, path: AttributePath) {
            diags.error_short("member", path);
        }
        fn pair<T>(_: &Pair<T>, diags: &mut Diagnostics, path: AttributePath) {
            diags.error_short("pair", path);
        }
        #[derive(Debug, PartialEq, Schema)]
        struct State<'a> {
            #[tf(borrow)]
            pair: Value<Pair<'a, Port>>,
        }

        let attribute = &Schema::of::<State>().block.attributes["pair"];
        assert_eq!(attribute.attr_type, <(Even, &str, Port)>::attribute_type());
        assert_eq!(attribute.description.content, "A pair");

        let json = json!({"pair": [1, "a", {"number": 2, "type": null}]});
        let data = serde_json::to_string(&json).unwrap();
        let state: State = serde_json::from_str(&data).unwrap();
        assert_eq!(serde_json::to_value(&state).unwrap(), json);
        let data = rmp_serde::to_vec_named(&state).unwrap();
        assert_eq!(rmp_serde::from_slice::<State>(&data).unwrap(), state);
        check_errors(
            &state,
            &[("pair[0]", "odd"), ("pair[0]", "member"), ("pair", "pair")],
        );
        assert!(serde_json::from_str::<State>(r#"{"pair": [1, "a"]}"#).is_err());
    }

    /// A structure with only one unnamed field is transparent
    #[test]
    fn newtype() {
        #[derive(Debug, PartialEq, Schema)]
        struct Wrapped<T>(#[tf(validate = seen)] T);
        fn seen<T>(_: &T, diags: &mut Diagnostics, path: AttributePath) {
            diags.error_short("seen", path);
        }
        /// Replaced
        #[derive(Debug, PartialEq, Schema)]
        struct Ports(Value<Vec<Value<Port>>>);
        #[derive(Debug, PartialEq, Schema)]
        struct State {
            number: Wrapped<Value<Even>>,
            ports: Ports,
            #[tf(block)]
            block: Wrapped<Value<Port>>,
        }

        let block = Schema::of::<State>().block;
        let number = &block.attributes["number"];
        assert_eq!(number.attr_type, AttributeType::Number);
        assert_eq!(number.constraint, AttributeConstraint::Optional);
        assert_eq!(number.description.content, "Even number");
        let ports = &block.attributes["ports"];
        assert_eq!(ports.attr_type, Vec::<Port>::attribute_type());
        assert_eq!(ports.description.content, "Replaced");
        assert_eq!(block.blocks["block"], NestedBlock::Optional(Port::block()));

        let port = json!({"number": 2, "type": null});
        let json = json!({"number": 1, "ports": [port], "block": [port]});
        let state: State = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&state).unwrap(), json);
        check_errors(
            &state,
            &[("number", "odd"), ("number", "seen"), ("block[0]", "seen")],
        );
        assert_eq!(
            Wrapped(Value::<i64>::Unknown).residual(),
            Some(Value::Unknown)
        );
    }

    #[test]
    fn large_tuple() {
        type Even4 = (Even, Even, Even, Even);
        type Large = (
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even,
            Even4,
        );
        let AttributeType::Tuple(members) = Large::attribute_type() else {
            panic!("not a tuple");
        };
        assert_eq!(members.len(), 16);
        assert_eq!(members[15], Even4::attribute_type());
    }

    /// Structure without the derive macro
    #[test]
    fn manual_struct() {
        struct Manual<T, B> {
            value: Value<T>,
            pair: Value<(Value<T>, Value<Even>)>,
            block: Value<B>,
        }
        #[derive(Debug, PartialEq, Schema)]
        struct Leaf {
            even: Value<Even>,
        }
        impl<T: AttributeLike, B: BlockLike> ValueLike for Manual<T, B> {
            type Shape = shape::Struct<Self>;

            fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
                self.validate_fields(diags, &path);
                diags.error_short("manual", path);
            }
        }
        impl<T: AttributeLike, B: BlockLike> StructType for Manual<T, B> {
            type Attributes = (Value<T>, Value<(Value<T>, Value<Even>)>);
            type Blocks = (Value<B>,);

            const ATTRIBUTES: &'static [AttributeInfo] = &[
                AttributeInfo::new("value", AttributeConstraint::Optional),
                AttributeInfo::new("pair", AttributeConstraint::Optional),
            ];
            const BLOCKS: &'static [BlockInfo] = &[BlockInfo::new("block")];

            fn attributes(&self) -> Refs<'_, Self::Attributes> {
                (&self.value, &self.pair)
            }
            fn blocks(&self) -> Refs<'_, Self::Blocks> {
                (&self.block,)
            }
        }

        let block = Schema::of::<Manual<Even, Leaf>>().block;
        assert_eq!(block.attributes["value"].attr_type, AttributeType::Number);
        assert!(matches!(block.blocks["block"], NestedBlock::Optional(_)));
        let odd = || Value::Value(Even(1));
        let value = Manual {
            value: odd(),
            pair: Value::Value((Value::Null, odd())),
            block: Value::Value(Leaf { even: odd() }),
        };
        check_errors(
            &value,
            &[
                ("value", "odd"),
                ("pair[1]", "odd"),
                ("block[0].even", "odd"),
                ("", "manual"),
            ],
        );
    }
}
