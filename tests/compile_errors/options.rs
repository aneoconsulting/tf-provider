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
enum NotStructure {
    Variant,
}

fn main() {}
