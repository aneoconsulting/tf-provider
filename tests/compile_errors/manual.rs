//! Handwritten implementations

use tf_provider::{
    schema::{
        Schema, ValueLike,
        types::{BlockInfo, FieldVisitor, Struct, StructType, Tuple},
    },
    value::*,
};

#[derive(Schema)]
struct Port {
    number: Value<u16>,
}

/// The Terraform type is not one of the library
struct RustType;

impl ValueLike for RustType {
    type Type = u16;
}

/// The Terraform type is the one of another structure
struct OtherStructure;

impl ValueLike for OtherStructure {
    type Type = Struct<Port>;
}

impl StructType for OtherStructure {
    fn fields(_: FieldVisitor<'_, Self>) {}
}

/// Nothing gives the fields
struct WithoutFields;

impl ValueLike for WithoutFields {
    type Type = Struct<Self>;
}

/// The Terraform type must be `StructWithBlocks<Self>`
struct UndeclaredBlocks {
    port: Port,
}

impl ValueLike for UndeclaredBlocks {
    type Type = Struct<Self>;
}

impl StructType for UndeclaredBlocks {
    fn fields(visitor: FieldVisitor<'_, Self>) {
        visitor.block(BlockInfo::new("port"), |value| &value.port);
    }
}

/// The parentheses are missing
struct NotTuple(String);

impl ValueLike for NotTuple {
    type Type = Tuple<String>;
}

fn main() {}
