//! Types that contradict the options of the field

use tf_provider::schema::Schema;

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

fn main() {}
