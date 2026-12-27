//! Types that cannot hold all the values that Terraform can send

use tf_provider::{schema::Schema, value::*};

#[derive(Schema)]
struct Port {
    number: Value<u16>,
}

#[derive(Schema)]
struct NeverNull {
    #[tf(optional)]
    field: String,
}

#[derive(Schema)]
struct NeverUnknown {
    field: Option<String>,
}

#[derive(Schema)]
struct ElementNeverUnknown {
    field: Value<Vec<i64>>,
}

#[derive(Schema)]
struct BlockNeverUnknown {
    #[tf(block)]
    field: Option<Port>,
}

fn main() {}
