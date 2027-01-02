//! Options of the macro that are not valid, or not compatible

use tf_provider::{schema::*, value::*};

#[derive(Schema)]
struct Unknown {
    #[tf(optionnal)]
    field: Value<String>,
}

#[derive(Schema)]
struct RequiredOptional {
    #[tf(required, optional)]
    field: Value<String>,
}

#[derive(Schema)]
struct ComputedWriteOnly {
    #[tf(computed, write_only)]
    field: Value<String>,
}

#[derive(Schema)]
struct SensitiveBlock {
    #[tf(block, sensitive)]
    field: Value<StructEmpty>,
}

#[derive(Schema)]
struct TypeWithoutConstraint {
    #[tf(type = types::String)]
    field: serde_json::Value,
}

#[derive(Schema)]
struct OptionalElement(#[tf(optional)] Value<String>);

#[derive(Schema)]
struct SameName {
    #[tf(rename = "other")]
    field: Value<String>,
    other: Value<String>,
}

#[derive(Schema)]
struct SerdeAnnotation {
    #[serde(skip)]
    field: Value<String>,
}

#[derive(Schema)]
struct SerdeRename {
    #[serde(rename = "other")]
    field: Value<String>,
}

#[derive(Schema)]
#[serde(deny_unknown_fields)]
struct SerdeStructure {
    field: Value<String>,
}

#[derive(Schema)]
struct SerdeTwice {
    #[serde(with = "module", serialize_with = "function")]
    field: Value<String>,
}

#[derive(Schema)]
struct SerdeBlock {
    #[tf(block)]
    #[serde(with = "module")]
    field: Value<StructEmpty>,
}

#[derive(Schema)]
struct FlattenOption {
    #[tf(flatten, rename = "other")]
    field: StructEmpty,
}

#[derive(Schema)]
struct FlattenWrapper {
    #[tf(flatten)]
    field: Value<StructEmpty>,
}

#[derive(Schema)]
struct FlattenMember(#[tf(flatten)] StructEmpty, i64);

/// The fields of a structure that is not valid are not known: there are no other errors
#[derive(Schema)]
struct FlattenNotValid {
    #[tf(flatten)]
    field: Unknown,
}

#[derive(Schema)]
enum NotStructure {
    Variant,
}

/// The structures that are not valid can still be used: there are no other errors
#[derive(Schema)]
struct Uses {
    attribute: Value<Unknown>,
    list: Value<Vec<SensitiveBlock>>,
    tuple: Value<(RequiredOptional, NotStructure)>,
    #[tf(block)]
    block: Value<ComputedWriteOnly>,
    #[tf(block)]
    blocks: Vec<SameName>,
    #[tf(optional)]
    nullable: OptionalElement,
    #[tf(optional, type = types::Object<TypeWithoutConstraint>)]
    object: serde_json::Value,
}

fn main() {}
