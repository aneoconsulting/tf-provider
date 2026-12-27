//! Types that contradict the options of the field

use tf_provider::schema::{Schema, types};

#[derive(Schema)]
struct NeverNull {
    #[tf(optional)]
    field: String,
}

#[derive(Schema)]
struct ComputedNeverNull {
    #[tf(computed)]
    field: Vec<i64>,
}

#[derive(Schema)]
struct ForeignDynamic {
    #[tf(optional, type = types::Dynamic)]
    field: serde_json::Value,
}

#[derive(Schema)]
struct ForeignDynamicElements<'a> {
    #[tf(optional, type = types::Map<types::Dynamic>)]
    field: std::borrow::Cow<'a, serde_json::Value>,
}

fn main() {}
