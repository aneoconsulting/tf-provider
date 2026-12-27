//! Fields whose type cannot be used at this place

use tf_provider::{
    schema::{Schema, types},
    value::*,
};

#[derive(Schema)]
struct Port {
    number: Value<u16>,
}

#[derive(Schema)]
struct WithBlocks {
    #[tf(block)]
    ports: Value<Vec<Port>>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct NotValue;

#[derive(Schema)]
struct NotInSchema {
    #[tf(required)]
    field: NotValue,
}

#[derive(Schema)]
struct BlocksInAttribute {
    field: Value<WithBlocks>,
}

#[derive(Schema)]
struct BlocksInTuple {
    field: Value<(Value<i64>, Value<WithBlocks>)>,
}

#[derive(Schema)]
struct BlocksInObject {
    #[tf(optional, type = types::Object<WithBlocks>)]
    field: Value<WithBlocks>,
}

#[derive(Schema)]
struct NumberAsBlock {
    #[tf(block)]
    field: Value<i64>,
}

#[derive(Schema)]
struct NestedLists {
    #[tf(block)]
    field: Value<Vec<Vec<Port>>>,
}

fn main() {
    Schema::of::<i64>();
    Schema::of::<Vec<Port>>();
}
