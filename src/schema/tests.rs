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

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Debug,
    net::IpAddr,
    num::{NonZeroI64, NonZeroU16},
    path::Path,
    sync::Arc,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;

use crate::{
    AttributePath, Diagnostic, Diagnostics, RawValue, map,
    schema::{
        Attribute, AttributeConstraint, AttributeLike, AttributeType, Block, BlockLike,
        Description, NestedBlock, Schema, ValueLike,
        types::{self, AttributeInfo, BlockInfo, FieldVisitor, StructType},
    },
    value::{
        self, Dynamic, MaybeUnknown, Number, StructEmpty, Value, ValueAny, ValueList, ValueMap,
        ValueSet, ValueString,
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
    #[tf(optional, type = types::List<types::String>)]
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
                "custom" => attribute(AttributeType::List(AttributeType::String.into()), AttributeConstraint::Optional, ""),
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
fn default_constraint() {
    #[derive(Debug, PartialEq, Schema)]
    struct Defaults<'a> {
        optional: ValueString<'a>,
        optional_any: Dynamic,
        optional_nested: Value<Port>,
        optional_list: ValueList<Dynamic>,
        required_any: Dynamic<MaybeUnknown<Vec<Value<Leaf>>>>,
        #[tf(write_only)]
        optional_secret: Value<String>,
        optional_plain: Option<Vec<i64>>,
        required: MaybeUnknown<String>,
        required_nested: MaybeUnknown<Port>,
        required_map: MaybeUnknown<BTreeMap<String, MaybeUnknown<i64>>>,
        #[tf(required, write_only)]
        required_secret: Value<String>,
        #[tf(required)]
        required_value: Value<String>,
        required_plain: String,
        required_plain_list: Vec<i64>,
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
        required: MaybeUnknown<Port>,
        #[tf(block)]
        optional: Value<Inner>,
        #[tf(block)]
        list: ValueList<Value<Inner>>,
        #[tf(block)]
        set: ValueSet<StructEmpty>,
        #[tf(block)]
        map: MaybeUnknown<HashMap<String, MaybeUnknown<Port>>>,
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

#[derive(Debug, Clone, PartialEq, Schema)]
struct Leaf {
    even: Value<Even>,
}

#[track_caller]
fn json_round_trip<T: Serialize + DeserializeOwned>(json: serde_json::Value) -> T {
    let value = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&value).unwrap(), json);
    value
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

/// The types that cannot be unknown can be used, as long as Terraform sends no unknown value
#[test]
fn plain_blocks() {
    #[derive(Debug, PartialEq, Schema)]
    struct Leaf {
        name: String,
    }
    #[derive(Debug, PartialEq, Schema)]
    struct Plain {
        #[tf(block)]
        list: Vec<Leaf>,
        #[tf(block)]
        optional: Option<Leaf>,
    }
    let blocks = Schema::of::<Plain>().block.blocks;
    assert!(matches!(blocks["optional"], NestedBlock::Optional(_)));
    assert!(matches!(blocks["list"], NestedBlock::List(_)));

    let leaf = || Leaf { name: "a".into() };
    for (state, json) in [
        (
            Plain {
                optional: Some(leaf()),
                list: vec![leaf()],
            },
            json!({"optional": [{"name": "a"}], "list": [{"name": "a"}]}),
        ),
        (
            Plain {
                optional: None,
                list: vec![],
            },
            json!({"optional": [], "list": []}),
        ),
    ] {
        round_trip(state, &rmp_serde::to_vec(&json).unwrap());
    }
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
    assert_eq!(MaybeUnknown::Value(1).residual(), None);
    assert_eq!(MaybeUnknown::<i64>::Unknown.residual(), unknown);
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
        value: MaybeUnknown<i64>,
    }
    for (value, encoded) in [
        (MaybeUnknown::Value(1), &[1][..]),
        (MaybeUnknown::Unknown, &[0xc7, 0, 0]),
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

const REQUIRED: &str = "the value is required";
const UNKNOWN: &str = "the value is not known yet";

/// Decode the attribute `f` when it is null, and when it is unknown, `prefix` being the start of its encoding
fn null_and_unknown<T: DeserializeOwned>(prefix: &[u8]) -> [Option<String>; 2] {
    [&[0xc0][..], &[0xd4, 0, 0]].map(|value| {
        let mut diags = Diagnostics::default();
        let raw = RawValue::MessagePack([&[0x81, 0xa1, b'f'][..], prefix, value].concat());
        let decoded = raw.deserialize::<T>(&mut diags);
        let error = diags.errors.into_iter().next();
        assert_eq!(decoded.is_none(), error.is_some());
        error.map(|error| match &error.attribute.to_string()[..] {
            "f" => error.summary.into(),
            path => format!("{path}: {}", error.summary),
        })
    })
}

macro_rules! check_null_and_unknown {
    ($($(#[$attr:meta])* $ty:ty $(, [$($prefix:expr),*])? => $null:expr, $unknown:expr;)*) => {
        $({
            #[derive(Schema)]
            struct State {
                $(#[$attr])*
                f: $ty,
            }
            let expected = [$null, $unknown].map(|error: &str| (!error.is_empty()).then(|| error.to_string()));
            assert_eq!(null_and_unknown::<State>(&[$($($prefix),*)?]), expected, stringify!($(#[$attr])* $ty));
        })*
    };
}

#[test]
fn unexpected_null_and_unknown() {
    #[derive(Schema)]
    struct Newtype(u16);
    #[derive(Schema)]
    struct Leaf {
        a: String,
    }

    check_null_and_unknown! {
        i32 => REQUIRED, UNKNOWN;
        f64 => REQUIRED, UNKNOWN;
        bool => REQUIRED, UNKNOWN;
        String => REQUIRED, UNKNOWN;
        IpAddr => REQUIRED, UNKNOWN;
        Vec<String> => REQUIRED, UNKNOWN;
        Newtype => REQUIRED, UNKNOWN;
        Leaf => REQUIRED, UNKNOWN;
        Box<Leaf> => REQUIRED, UNKNOWN;
        Dynamic<Vec<bool>> => REQUIRED, UNKNOWN;
        Option<i32> => "", UNKNOWN;
        Option<Leaf> => "", UNKNOWN;
        MaybeUnknown<Newtype> => REQUIRED, "";
        Value<Newtype> => "", "";
        Dynamic<Value<Leaf>> => "", "";
        ValueAny => "", "";
        // Inside a value
        Vec<String>, [0x91] => "f[0]: the value is required", "f[0]: the value is not known yet";
        Value<Vec<i32>>, [0x91] => "f[0]: the value is required", "f[0]: the value is not known yet";
        Value<Vec<Value<i32>>>, [0x91] => "", "";
        (bool, i32), [0x92, 0xc3] => "f[1]: the value is required", "f[1]: the value is not known yet";
        BTreeMap<String, bool>, [0x81, 0xa1, b'k'] => "f.k: the value is required", "f.k: the value is not known yet";
        Value<Leaf>, [0x81, 0xa1, b'a'] => "f.a: the value is required", "f.a: the value is not known yet";
        // Blocks
        #[tf(block)] Leaf => REQUIRED, UNKNOWN;
        #[tf(block)] Vec<Leaf> => REQUIRED, UNKNOWN;
        #[tf(block)] Option<Leaf> => "", UNKNOWN;
        #[tf(block)] Value<Leaf> => "", "";
        #[tf(block)] Value<Vec<Leaf>>, [0x91, 0x81, 0xa1, b'a'] => "f[0].a: the value is required", "f[0].a: the value is not known yet";
    }
}

/// Types that are not `ValueLike`
#[test]
fn foreign_types() {
    use types::{List, Map};

    /// The type tells nothing about the elements
    #[derive(Serialize, Deserialize)]
    struct Numbers<T>(Vec<T>);
    impl<T> ValueLike for Numbers<T> {
        type Type = List<types::Number>;
    }

    /// The names are also the ones of the types used by the generated code
    #[derive(Serialize, Deserialize)]
    struct Wrapper(String);
    #[derive(Serialize, Deserialize)]
    struct NoWrapper {}
    type Alias = Value<Wrapper>;

    check_null_and_unknown! {
        #[tf(required, type = String)] Wrapper => REQUIRED, UNKNOWN;
        #[tf(required, type = Map<String>)] NoWrapper => REQUIRED, UNKNOWN;
        #[tf(required, type = String)] MaybeUnknown<Wrapper> => REQUIRED, "";
        #[tf(required, type = String)] Value<Wrapper> => "", "";
        #[tf(optional, type = String)] Value<Wrapper> => "", "";
        #[tf(computed, type = String)] Alias => "", "";
        #[tf(optional, type = String)] Option<Wrapper> => "", UNKNOWN;
        Numbers<Value<u16>>, [0x91] => "", "";
        Numbers<u16>, [0x91] => "f[0]: invalid type: unit value, expected u16", "f[0]: invalid type: newtype struct, expected u16";
        #[tf(optional, type = Vec<String>)] Value<Vec<Value<Wrapper>>>, [0x91] => "", "";
        // The type has its own representation of null, or not
        #[tf(optional, type = Map<String>)] serde_json::Value => "", UNKNOWN;
        #[tf(required, type = Map<String>)] serde_json::Value => REQUIRED, UNKNOWN;
        #[tf(optional, type = String)] Wrapper => "invalid type: unit value, expected a string", UNKNOWN;
        #[tf(optional, type = List<String>)] Value<Vec<Value<Wrapper>>>, [0x91] => "", "";
    }

    #[derive(Schema)]
    struct Generic<T: Serialize + DeserializeOwned> {
        #[tf(optional, type = String)]
        f: Value<T>,
    }
    let null_or_unknown = null_and_unknown::<Generic<Wrapper>>(&[]);
    assert_eq!(null_or_unknown, [None, None]);
}

/// The fields of a flattened structure are at the same level as the others
#[test]
fn flatten() {
    fn seen(_: &Network, diags: &mut Diagnostics, path: AttributePath) {
        diags.error_short("network", path);
    }
    #[derive(Debug, PartialEq, Schema)]
    struct Options<'a, T> {
        /// An option
        option: Value<T>,
        #[tf(borrow)]
        text: &'a str,
    }
    #[derive(Debug, PartialEq, Schema)]
    #[tf(validate = seen)]
    struct Network<'a> {
        /// An address
        #[tf(rename = "address", sensitive)]
        ip: ValueString<'a>,
        #[tf(flatten, borrow)]
        options: Options<'a, Even>,
        #[tf(write_only)]
        secret: Value<i64>,
        #[tf(block)]
        ports: Vec<Port>,
    }
    #[derive(Debug, PartialEq, Schema)]
    struct Empty {}
    // It is public, contrary to what it contains
    #[derive(Debug, PartialEq, Schema)]
    pub struct Server<'a> {
        #[tf(flatten, block, borrow, validate = seen)]
        network: Network<'a>,
        name: String,
        #[tf(flatten)]
        empty: Empty,
        #[tf(flatten)]
        last: Leaf,
    }
    // The same without `flatten`
    #[derive(Debug, PartialEq, Schema)]
    struct Expected<'a> {
        /// An address
        #[tf(sensitive)]
        address: ValueString<'a>,
        /// An option
        option: Value<Even>,
        text: &'a str,
        #[tf(write_only)]
        secret: Value<i64>,
        #[tf(block)]
        ports: Vec<Port>,
        name: String,
        even: Value<Even>,
    }
    assert_eq!(Schema::of::<Server>(), Schema::of::<Expected>());

    let json = json!({
        "address": "::1", "option": 1, "text": "a", "secret": null,
        "ports": [{"number": 80, "type": null}], "name": "b", "even": 3,
    });
    let data = rmp_serde::to_vec_named(&json).unwrap();
    let raw = RawValue::MessagePack(data);
    let mut diags = Diagnostics::default();
    let server: Server = raw.deserialize(&mut diags).unwrap();
    assert_eq!(server.network.options.text, "a");
    assert_eq!(server.last.even, Value::Value(Even(3)));
    assert_eq!(serde_json::to_value(&server).unwrap(), json);
    assert_eq!(
        RawValue::serialize(&mut diags, &server)
            .unwrap()
            .deserialize(&mut diags),
        Some(server)
    );

    let server: Server = raw.deserialize(&mut diags).unwrap();
    check_errors(
        &server,
        &[
            ("option", "odd"),
            ("", "network"),
            ("", "network"),
            ("even", "odd"),
        ],
    );

    // The errors have the same path as the other fields
    for name in ["address", "option", "text", "ports", "name", "even"] {
        let mut json = json.clone();
        json[name] = json!({"unexpected": 1});
        let raw = RawValue::MessagePack(rmp_serde::to_vec_named(&json).unwrap());
        assert_eq!(raw.deserialize::<Server>(&mut diags), None);
        let diag = diags.errors.pop().unwrap();
        assert_eq!(diag.attribute.steps[0], AttributePath::new(name).steps[0]);

        json.as_object_mut().unwrap().remove(name);
        let json = json.to_string();
        let error = serde_json::from_str::<Expected>(&json).unwrap_err();
        let flattened = serde_json::from_str::<Server>(&json).unwrap_err();
        assert_eq!(flattened.to_string(), error.to_string());
    }
    assert!(diags.errors.is_empty());
}

/// The fields of the flattened structure are also the attributes of a dynamic value
#[test]
fn flatten_dynamic() {
    #[derive(Debug, Clone, PartialEq, Schema)]
    struct Inner {
        number: Value<i64>,
        any: Value<Dynamic<ValueAny>>,
    }
    #[derive(Debug, Clone, PartialEq, Schema)]
    struct Outer<T> {
        #[tf(flatten)]
        inner: T,
        text: Value<String>,
    }
    #[derive(Debug, PartialEq, Schema)]
    struct State {
        dynamic: Value<Dynamic<Outer<Inner>>>,
        nested: Value<Vec<Outer<Inner>>>,
    }
    let outer = Outer {
        inner: Inner {
            number: Value::Value(1),
            any: Value::Value(Dynamic::new(ValueAny::String("a".into()))),
        },
        text: Value::Null,
    };
    let state = State {
        dynamic: Value::Value(Dynamic::new(outer.clone())),
        nested: Value::Value(vec![outer]),
    };
    let mut diags = Diagnostics::default();
    let raw = RawValue::serialize(&mut diags, &state).unwrap();
    assert_eq!(raw.deserialize(&mut diags), Some(state));
}

/// The arguments of the flattened structure are at the position of the field
#[test]
fn flatten_arguments() {
    #[derive(Debug, PartialEq, Schema)]
    struct Pair {
        left: i64,
        right: String,
    }
    #[derive(Debug, PartialEq, Schema)]
    struct Rest {
        flag: bool,
        #[tf(variadic)]
        numbers: Vec<i64>,
    }
    #[derive(Debug, PartialEq, Schema)]
    struct Arguments {
        first: i64,
        #[tf(flatten)]
        pair: Pair,
        #[tf(flatten)]
        rest: Rest,
    }
    let schema = crate::schema::FunctionSchema::of::<Arguments, i64>("");
    let names = schema.parameters.iter().chain(&schema.variadic);
    let names: Vec<_> = names.map(|parameter| &*parameter.name).collect();
    assert_eq!(names, ["first", "left", "right", "flag", "numbers"]);

    let arguments: Arguments = serde_json::from_value(json!([1, 2, "a", true, 3, 4])).unwrap();
    let pair = Pair {
        left: 2,
        right: "a".into(),
    };
    let rest = Rest {
        flag: true,
        numbers: vec![3, 4],
    };
    let expected = Arguments {
        first: 1,
        pair,
        rest,
    };
    assert_eq!(arguments, expected);
    assert!(serde_json::from_value::<Arguments>(json!([1, 2])).is_err());
}

/// Conversion of a text to, and from, a type that does not support serde
mod hexadecimal {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    #[derive(Debug, Clone, PartialEq)]
    pub struct Color(pub u32);

    pub fn serialize<S: Serializer>(color: &Color, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{:06x}", color.0))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Color, D::Error> {
        let text = <&str>::deserialize(deserializer)?;
        let color = u32::from_str_radix(text, 16).map_err(D::Error::custom)?;
        Ok(Color(color))
    }
}

#[test]
fn conversions() {
    use hexadecimal::Color;
    use serde::{Deserializer, Serializer};

    fn negate<S: Serializer>(value: &Value<i64>, serializer: S) -> Result<S::Ok, S::Error> {
        value.map(|value| -value).serialize(serializer)
    }
    fn length<'de: 'a, 'a, T: From<&'a str>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<(T, usize), D::Error> {
        let text = <&str>::deserialize(deserializer)?;
        Ok((text.into(), text.len()))
    }
    fn first<T: Serialize, S: Serializer>(
        value: &(T, usize),
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.0.serialize(serializer)
    }

    #[derive(Debug, PartialEq, Schema)]
    struct Pair(#[serde(serialize_with = "negate")] Value<i64>, Value<i64>);
    #[derive(Debug, PartialEq, Schema)]
    struct State<'a, T: From<&'a str> + Serialize> {
        #[tf(required, type = types::String)]
        #[serde(with = "hexadecimal")]
        color: Color,
        #[serde(serialize_with = "negate")]
        negated: Value<i64>,
        pair: Pair,
        #[tf(required, borrow, type = types::String)]
        #[serde(serialize_with = "first", deserialize_with = "length::<T, _>")]
        text: (T, usize),
        borrowed: &'a str,
    }

    let data = |color: serde_json::Value| {
        let json =
            json!({"color": color, "negated": 1, "pair": [2, 3], "text": "abc", "borrowed": "a"});
        RawValue::MessagePack(rmp_serde::to_vec_named(&json).unwrap())
    };
    let mut diags = Diagnostics::default();
    let raw = data(json!("00ff7f"));
    let state: State<&str> = raw.deserialize(&mut diags).unwrap();
    let expected = State {
        color: Color(0xff7f),
        negated: Value::Value(1),
        pair: Pair(Value::Value(2), Value::Value(3)),
        text: ("abc", 3),
        borrowed: "a",
    };
    assert_eq!(state, expected);
    let json =
        json!({"color": "00ff7f", "negated": -1, "pair": [-2, 3], "text": "abc", "borrowed": "a"});
    assert_eq!(serde_json::to_value(&state).unwrap(), json);

    // The functions are not called for the values that are refused by the schema
    for (color, error) in [
        (json!(null), "the value is required"),
        (json!("x"), "invalid digit found in string"),
    ] {
        let raw = data(color);
        assert_eq!(raw.deserialize::<State<&str>>(&mut diags), None);
        let diag = diags.errors.pop().unwrap();
        assert_eq!(diag.attribute, AttributePath::new("color"));
        assert!(diag.summary.contains(error), "{}", diag.summary);
    }
}

/// The pointers have the type of their content, even if it is not sized
#[test]
fn pointers() {
    #[derive(Debug, PartialEq, Schema)]
    struct State<'a> {
        text: &'a str,
        path: &'a Path,
        boxed: Box<str>,
        boxed_path: Box<Path>,
        shared: Arc<str>,
        maybe: Value<Arc<str>>,
        cow: Value<Cow<'a, Path>>,
    }
    for attribute in Schema::of::<State>().block.attributes.values() {
        assert_eq!(attribute.attr_type, AttributeType::String);
    }
    let state = State {
        text: "a",
        path: Path::new("b"),
        boxed: "c".into(),
        boxed_path: Path::new("d").into(),
        shared: "e".into(),
        maybe: Value::Null,
        cow: Value::Value(Path::new("f").into()),
    };
    let mut diags = Diagnostics::default();
    let raw = RawValue::serialize(&mut diags, &state).unwrap();
    assert_eq!(raw.deserialize(&mut diags), Some(state));

    assert_eq!(error_paths(&Arc::new(vec![Even(0), Even(1)])), ["[1]"]);
}

/// Zero is refused when the value is decoded
#[test]
fn non_zero() {
    #[derive(Debug, PartialEq, Schema)]
    struct State {
        port: NonZeroU16,
        offset: Value<NonZeroI64>,
    }
    for attribute in Schema::of::<State>().block.attributes.values() {
        assert_eq!(attribute.attr_type, AttributeType::Number);
    }
    let state: State = json_round_trip(json!({"port": 80, "offset": -1}));
    assert_eq!(state.port.get(), 80);

    let mut diags = Diagnostics::default();
    let raw = RawValue::Json(br#"{"port": 0, "offset": null}"#.to_vec());
    assert_eq!(raw.deserialize::<State>(&mut diags), None);
    assert_eq!(diags.errors[0].attribute, AttributePath::new("port"));
    assert!(diags.errors[0].summary.contains("nonzero"));
}

/// All the Terraform types have a name, including the ones that are usual Rust types
#[test]
fn native_types() {
    use types::{Bool, List, Number, Tuple};
    type Values = Tuple<(types::String, List<Bool>, Tuple<(Number, Bool)>)>;

    let expected = AttributeType::Tuple(vec![
        AttributeType::String,
        AttributeType::List(AttributeType::Bool.into()),
        AttributeType::Tuple(vec![AttributeType::Number, AttributeType::Bool]),
    ]);
    assert_eq!(Values::attribute_type(), expected);
    assert_eq!(
        <(String, Vec<bool>, (f64, bool))>::attribute_type(),
        expected
    );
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
                let _: $name = json_round_trip(json);
            })*
        };
    }
    check!(A D S T Visitor);
}

#[derive(Debug, Clone, PartialEq, PartialOrd, Eq, Ord, Serialize, Deserialize)]
struct Even(i64);
impl ValueLike for Even {
    type Type = types::Number;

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
    struct Tree {
        #[tf(rename = "renamed")]
        value: MaybeUnknown<Even>,
        list: ValueList<Value<Leaf>>,
        set: Value<BTreeSet<Value<Even>>>,
        map: Value<BTreeMap<IpAddr, Value<Even>>>,
        tuple: Value<(Value<i64>, Value<Even>)>,
        #[tf(write_only)]
        secret: Value<Box<Even>>,
        #[tf(optional, type = types::List<types::String>)]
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
        #[doc = include_str!("../../LICENSE")]
        included: Value<i64>,
        #[tf(block)]
        block: Value<Nested>,
        #[tf(block, description = "Replaced")]
        replaced_block: Value<Nested>,
    }
    let block = Schema::of::<Described>().block;
    assert_eq!(block.description, Description::markdown("Replaced"));
    let included = format!("Before\n{}", include_str!("../../LICENSE").trim_end());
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
        #[tf(optional, type = types::List<types::String>, validate = seen)]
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
        #[tf(optional, type = types::List<types::String>)]
        custom: Option<T>,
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
    let value: Outer = json_round_trip(json);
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

/// Custom types whose Terraform type has a content
#[test]
fn borrowed_type() {
    struct Ports(Vec<Port>);
    impl ValueLike for Ports {
        type Type = types::List<Port>;
    }
    struct Renamed;
    impl ValueLike for Renamed {
        type Type = types::Struct<Port>;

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
        pair: Value<Pair<'a, Leaf>>,
    }

    let attribute = &Schema::of::<State>().block.attributes["pair"];
    assert_eq!(attribute.attr_type, <(Even, &str, Leaf)>::attribute_type());
    assert_eq!(attribute.description.content, "A pair");

    let json = json!({"pair": [1, "a", {"even": 2}]});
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
    let state: State = json_round_trip(json);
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
    impl<T: AttributeLike, B: BlockLike> ValueLike for Manual<T, B> {
        type Type = types::StructWithBlocks<Self>;

        fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
            self.validate_fields(diags, &path);
            diags.error_short("manual", path);
        }
    }
    impl<T: AttributeLike, B: BlockLike> StructType for Manual<T, B> {
        fn fields(visitor: FieldVisitor<'_, Self>) {
            visitor
                .attribute(optional("value"), |manual| &manual.value)
                .attribute(optional("pair"), |manual| &manual.pair)
                .block(BlockInfo::new("block"), |manual| &manual.block);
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

fn optional(name: &'static str) -> AttributeInfo {
    AttributeInfo::new(name, AttributeConstraint::Optional)
}

macro_rules! invalid_struct {
    ($($test:ident: $message:literal, $attribute:ty, $block:ty, $name:literal;)*) => {
        $(#[test]
        #[should_panic(expected = $message)]
        fn $test() {
            struct Invalid($attribute, $block);
            impl ValueLike for Invalid {
                type Type = types::StructWithBlocks<Self>;
            }
            impl StructType for Invalid {
                fn fields(visitor: FieldVisitor<'_, Self>) {
                    visitor
                        .attribute(optional("a"), |value| &value.0)
                        .block(BlockInfo::new($name), |value| &value.1);
                }
            }
            Schema::of::<Invalid>();
        })*
    };
}
invalid_struct! {
    duplicate_name: "the field `a` is declared twice", Value<Even>, Value<Leaf>, "a";
    bad_name: "the name `Bad-Name` can only have", Value<Even>, Value<Leaf>, "Bad-Name";
    null_attribute: "the attribute `a` can be null", MaybeUnknown<Even>, Value<Leaf>, "b";
}

/// A public structure can have a field whose type is private
#[test]
fn terraform_types() {
    mod public {
        use super::*;

        #[derive(Schema)]
        struct Private {
            /// Lost in an object
            name: MaybeUnknown<String>,
            ports: Value<Vec<Value<u16>>>,
        }

        #[derive(Schema)]
        pub struct Public {
            private: Value<Private>,
            #[tf(optional, type = types::List<types::Object<Private>>)]
            objects: Value<Vec<Private>>,
            #[tf(optional, type = types::Map<types::String>)]
            any: serde_json::Value,
            #[tf(block)]
            block: Value<Private>,
        }
    }

    let attributes = Schema::of::<public::Public>().block.attributes;
    let ports = AttributeType::List(AttributeType::Number.into());
    let object = AttributeType::Object(map! {
        "name" => AttributeType::String,
        "ports" => ports
    });
    assert_eq!(
        attributes["objects"].attr_type,
        AttributeType::List(object.into())
    );
    assert_eq!(
        attributes["any"].attr_type,
        AttributeType::Map(AttributeType::String.into())
    );
}

#[derive(Schema)]
struct Secret {
    #[tf(sensitive)]
    password: Value<String>,
}
#[derive(Schema)]
struct Token {
    nested: Value<TokenValue>,
}
#[derive(Schema)]
struct TokenValue {
    #[tf(write_only)]
    token: Value<String>,
}
#[derive(Schema)]
struct Recursive {
    children: Value<Vec<Value<Recursive>>>,
}
#[derive(Schema)]
struct RecursiveBlock {
    #[tf(block)]
    children: Value<Vec<RecursiveBlock>>,
}

macro_rules! invalid_type {
    ($($test:ident: $message:literal, $type:ty;)*) => {
        $(#[test]
        #[should_panic(expected = $message)]
        fn $test() {
            <$type>::attribute_type();
        })*
    };
}
invalid_type! {
    sensitive_in_tuple: "the attribute `password` cannot be sensitive", (Even, Value<Secret>);
    sensitive_in_lists: "the attribute `password` cannot be sensitive", Vec<Vec<Secret>>;
    sensitive_in_object: "the attribute `password` cannot be sensitive", types::Object<Secret>;
    write_only_in_tuple: "the attribute `token` cannot be sensitive", (Even, Value<Token>);
    recursive: "Recursive", Recursive;
    untyped: "`ValueAny` does not keep its type", ValueAny;
    untyped_list: "`ValueAny` does not keep its type", Vec<ValueAny>;
    sensitive_in_dynamic: "the attribute `password` cannot be sensitive", Dynamic<Vec<Secret>>;
    sensitive_in_nested_dynamic: "the attribute `password` cannot be sensitive", Dynamic<Vec<Dynamic<Secret>>>;
}

#[test]
#[should_panic(expected = "a type that contains itself has no schema")]
fn recursive_block() {
    Schema::of::<RecursiveBlock>();
}

/// The marks are kept when Terraform knows the attributes
#[test]
fn nested_marks() {
    let AttributeType::AttributeList(attributes) = <Vec<Secret>>::attribute_type() else {
        panic!("not a list");
    };
    assert!(attributes["password"].sensitive);
    <Vec<Token>>::attribute_type();
}

#[test]
#[should_panic(expected = "the attribute `secret` can be null")]
fn write_only_not_null() {
    struct Invalid(String);
    impl ValueLike for Invalid {
        type Type = types::Struct<Self>;
    }
    impl StructType for Invalid {
        fn fields(visitor: FieldVisitor<'_, Self>) {
            let info = AttributeInfo::new("secret", AttributeConstraint::RequiredWriteOnly);
            visitor.attribute(info, |value| &value.0);
        }
    }
    Schema::of::<Invalid>();
}

/// The names of the generated code do not conflict with the ones around the structure
#[test]
fn generated_names() {
    #![allow(non_upper_case_globals)]
    const value: &str = "constant";
    const visitor: &str = "other";
    const path: &str = "";
    const diags: &str = "";
    const state: &str = "";
    const map: &str = "";
    const field0: &str = "";
    const serializer: &str = "";
    const deserializer: &str = "";
    const info: &str = "";
    const index: &str = "";
    const f: &str = "";
    fn valid<T>(_: &T, _: &mut Diagnostics, _: AttributePath) {}
    macro_rules! structure {
        ($name:ident { $($fields:tt)* }) => {
            #[derive(Debug, PartialEq, Schema)]
            #[tf(description = path, validate = valid)]
            struct $name { $($fields)* }
        };
    }
    structure!(Names {
        #[tf(description = value, validate = valid)]
        a: Value<Pair>,
        #[tf(block, description = visitor)]
        b: Value<Leaf>,
    });
    #[derive(Debug, PartialEq, Schema)]
    struct Pair(Value<i64>, #[tf(validate = valid)] Value<i64>);

    let _ = [
        diags,
        state,
        map,
        field0,
        serializer,
        deserializer,
        info,
        index,
        f,
    ];
    let block = Schema::of::<Names>().block;
    assert_eq!(block.attributes["a"].description.content, "constant");
    json_round_trip::<Names>(json!({"a": [1, 2], "b": [{"even": 2}]}));
}

#[test]
fn nested_attributes_have_no_type() {
    let attribute = |attr_type| Attribute {
        attr_type,
        ..Default::default()
    };
    let inner = HashMap::from([("inner".to_string(), attribute(AttributeType::String))]);
    let converted = super::cvt_attributes_tf6(&HashMap::from([(
        "outer".to_string(),
        attribute(AttributeType::AttributeSingle(inner)),
    )]));

    assert!(converted[0].r#type.is_empty());
    let nested = converted[0].nested_type.as_ref().unwrap();
    assert_eq!(nested.attributes[0].r#type, b"\"string\"");
    assert!(nested.attributes[0].nested_type.is_none());
}

/// The structure is an object everywhere it is used, without repeating it
#[test]
fn object_structure() {
    struct Pair {
        key: Value<String>,
        other: Value<Even>,
    }
    impl ValueLike for Pair {
        type Type = types::Object<Self>;

        fn validate(&self, diags: &mut Diagnostics, path: AttributePath) {
            self.validate_fields(diags, &path);
        }
    }
    impl StructType for Pair {
        fn fields(visitor: FieldVisitor<'_, Self>) {
            visitor
                .attribute(optional("key"), |pair| &pair.key)
                .attribute(optional("other"), |pair| &pair.other);
        }
    }

    let object = AttributeType::Object(map! {
        "key" => AttributeType::String,
        "other" => AttributeType::Number,
    });
    assert_eq!(Value::<Pair>::attribute_type(), object);
    let pairs = vec![Pair {
        key: Value::Null,
        other: Value::Value(Even(1)),
    }];
    assert_eq!(
        Vec::<Pair>::attribute_type(),
        AttributeType::List(object.into())
    );
    check_errors(&pairs, &[("[0].other", "odd")]);
}

/// Two types can have the same name, even if one contains the other
#[test]
fn same_name() {
    macro_rules! layer {
        ($inner:ty) => {{
            #[derive(Schema)]
            struct Layer {
                inner: Value<$inner>,
            }
            Schema::of::<Layer>().block.attributes["inner"]
                .attr_type
                .clone()
        }};
    }
    #[derive(Schema)]
    struct Layer {
        value: Value<i64>,
    }
    type Inner = Layer;
    let AttributeType::AttributeSingle(attributes) = layer!(Inner) else {
        panic!("not a structure");
    };
    assert_eq!(attributes["value"].attr_type, AttributeType::Number);
}

#[test]
fn dynamic() {
    #[derive(Debug, PartialEq, Schema)]
    struct Tree {
        even: Value<Even>,
        children: ValueList<Value<Tree>>,
        other: ValueAny,
        nested: Dynamic<Value<Vec<Value<Tree>>>>,
    }
    #[derive(Debug, PartialEq, Schema)]
    struct State {
        tree: Dynamic<Value<Tree>>,
    }

    let attribute = &Schema::of::<State>().block.attributes["tree"];
    assert_eq!(attribute.attr_type, AttributeType::Any);
    assert_eq!(attribute.constraint, AttributeConstraint::Optional);

    let ty = json!(["object", {"children": ["tuple", [["object", {"even": "number"}]]]}]);
    let json = json!({"tree": {"type": ty, "value": {"children": [{"even": 1}]}}});
    let json = RawValue::Json(json.to_string().into());
    let state: State = json.deserialize(&mut Diagnostics::default()).unwrap();
    check_errors(&state, &[("tree.children[0].even", "odd")]);
}

/// Terraform sends the numbers that have no exact representation as strings
#[test]
fn numbers() {
    #[derive(Clone, Debug, PartialEq, Schema)]
    struct Numbers {
        float: Value<f64>,
        single: Value<f32>,
        unsigned: Value<u64>,
        large: Value<Number>,
        #[tf(optional)]
        list: Value<Vec<f64>>,
        map: Value<BTreeMap<String, Value<f64>>>,
        tuple: Value<(Value<String>, Value<f64>)>,
        boxed: Value<Box<Newtype>>,
        #[tf(optional)]
        nested: Value<Vec<Inner>>,
        dynamic: Dynamic<Value<Inner>>,
        #[tf(optional, type = types::List<types::Number>)]
        json: serde_json::Value,
        text: Value<String>,
    }
    #[derive(Clone, Debug, PartialEq, Schema)]
    struct Newtype(Value<f64>);
    #[derive(Clone, Debug, PartialEq, Schema)]
    struct Inner {
        x: Value<f64>,
        name: Value<String>,
    }

    let inner = Inner {
        x: Value::Value(1e22),
        name: Value::Value("0.1".into()),
    };
    let numbers = Numbers {
        float: Value::Value(0.1),
        single: Value::Value(0.1),
        unsigned: Value::Value(u64::MAX),
        large: Value::Value(i128::MIN.into()),
        list: Value::Value(vec![0.1, 2.0, 1e22]),
        map: Value::Value(BTreeMap::from([
            ("a".into(), Value::Value(0.1)),
            ("b".into(), Value::Unknown),
        ])),
        tuple: Value::Value((Value::Value("0.1".into()), Value::Value(0.1))),
        boxed: Value::Value(Box::new(Newtype(Value::Value(0.1)))),
        nested: Value::Value(vec![inner.clone()]),
        dynamic: Dynamic::new(Value::Value(inner)),
        json: json!([0.1, 1]),
        text: Value::Value("0.1".into()),
    };
    let mut diags = Diagnostics::default();
    let raw = RawValue::serialize(&mut diags, &numbers).unwrap();
    let decoded = raw.deserialize(&mut diags);
    assert_eq!(decoded, Some(numbers.clone()), "{diags:?}");

    // JSON has neither unknown nor dynamic values
    let raw = RawValue::serialize(
        &mut diags,
        &Numbers {
            map: Value::Value(BTreeMap::from([("a".into(), Value::Value(0.1))])),
            dynamic: Dynamic::new(Value::Null),
            ..numbers.clone()
        },
    );
    let inner = json!({"x": 1e22, "name": "0.1"});
    assert_eq!(
        raw.unwrap().deserialize::<serde_json::Value>(&mut diags),
        Some(json!({
            "float": 0.1, "single": 0.1_f32, "unsigned": u64::MAX, "large": i128::MIN.to_string(),
            "list": [0.1, 2.0, 1e22], "map": {"a": 0.1}, "tuple": ["0.1", 0.1], "boxed": 0.1,
            "nested": [inner], "dynamic": null, "json": [0.1, 1], "text": "0.1",
        }))
    );

    let invalid = Numbers {
        float: Value::Value(f64::NAN),
        ..numbers
    };
    assert!(RawValue::serialize(&mut diags, &invalid).is_none());
    assert_eq!(
        diags.errors[0].summary,
        "`NaN` is not a number for Terraform"
    );
}

#[test]
fn manual_numbers() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    enum Choice {
        One(f64),
        Pair(f32, String),
        Fields { x: Value<f64> },
        Nested(Vec<Choice>),
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Manual {
        x: f64,
        value: Value<f64>,
        option: Option<f32>,
        large: Number,
        tuple: (String, f64),
        choices: Vec<Choice>,
    }
    let manual = Manual {
        x: 0.1,
        value: Value::Value(1e22),
        option: Some(0.5),
        large: u128::MAX.into(),
        tuple: ("0.1".into(), 0.1),
        choices: vec![
            Choice::One(0.1),
            Choice::Pair(0.5, "0.1".into()),
            Choice::Fields {
                x: Value::Value(0.1),
            },
            Choice::Nested(vec![Choice::One(0.1)]),
        ],
    };
    let mut diags = Diagnostics::default();
    let raw = RawValue::serialize(&mut diags, &manual).unwrap();
    let json: serde_json::Value = raw.deserialize(&mut diags).unwrap();
    assert_eq!(json["x"], json!(0.1));
    for raw in [raw, RawValue::Json(json.to_string().into_bytes())] {
        assert_eq!(
            raw.deserialize(&mut diags).as_ref(),
            Some(&manual),
            "{diags:?}"
        );
    }

    let raw = RawValue::Json(br#"{"x": "abc"}"#.to_vec());
    assert_eq!(raw.deserialize::<Manual>(&mut diags), None);
    assert_eq!(diags.errors[0].attribute, crate::AttributePath::new("x"));
}

/// The content of the variants also has the type of the attribute
#[test]
fn untyped_numbers_in_variants() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Choice {
        One(serde_json::Value),
        Pair(serde_json::Value, serde_json::Value),
    }
    #[derive(Debug, PartialEq, Schema)]
    struct State {
        #[tf(optional, type = types::Map<types::Number>)]
        one: Choice,
        #[tf(optional, type = types::Map<types::List<types::Number>>)]
        pair: Choice,
    }
    let state = State {
        one: Choice::One(json!(0.1)),
        pair: Choice::Pair(json!(0.1), json!(2)),
    };
    let mut diags = Diagnostics::default();
    let raw = RawValue::serialize(&mut diags, &state).unwrap();
    assert_eq!(raw.deserialize(&mut diags), Some(state), "{diags:?}");
}

#[test]
fn inexact_numbers() {
    #[derive(Debug, PartialEq, Schema)]
    struct Derived {
        x: Value<f64>,
    }
    #[derive(Debug, PartialEq, Deserialize)]
    struct Manual {
        x: f32,
    }
    let third = "0.33333333333333333333333333333333333333";
    let mut diags = Diagnostics::default();
    for (value, error) in [
        (
            third,
            format!("the number {third} is too large, or too precise"),
        ),
        (
            "9007199254740993",
            "the number 9007199254740993 is too large, or too precise".into(),
        ),
        ("abc", r#"invalid type: string "abc", expected f"#.into()),
    ] {
        let raw = RawValue::Json(json!({"x": value}).to_string().into_bytes());
        assert_eq!(raw.deserialize::<Derived>(&mut diags), None);
        assert_eq!(raw.deserialize::<Manual>(&mut diags), None);
        for diag in diags.errors.drain(..) {
            assert!(diag.summary.starts_with(&error), "{diag:?}");
            assert_eq!(diag.attribute, AttributePath::new("x"));
        }
    }
}

/// The schema of a function is deduced from its input and its output
#[test]
fn function() {
    use crate::schema::{FunctionSchema, Parameter, Type};

    /// Of the function
    #[derive(Schema)]
    #[tf(deprecated)]
    struct Args {
        /// Of the argument
        plain: Vec<String>,
        #[tf(rename = "other")]
        option: Option<i64>,
        required: MaybeUnknown<Vec<Value<bool>>>,
        /// Its elements cannot be unknown
        value: Value<Vec<i64>>,
        #[tf(required)]
        never_null: Value<ValueList<ValueString<'static>>>,
        object: Value<Inner>,
        partial: Value<Partial>,
        dynamic: Dynamic,
        #[tf(optional, type = types::Map<types::String>)]
        foreign: serde_json::Value,
        #[tf(variadic)]
        rest: Vec<Value<(Value<String>, Value<f64>)>>,
    }
    #[derive(Schema)]
    struct Inner {
        a: Value<i64>,
    }
    #[derive(Schema)]
    struct Partial {
        a: Value<i64>,
        b: Option<i64>,
    }
    #[derive(Schema)]
    struct Empty {}

    let object = |names: &[&str]| {
        let types = names.iter().map(|name| (name.to_string(), Type::Number));
        Type::Object(types.collect())
    };
    let parameter = |name: &str, param_type, allow_null, allow_unknown| Parameter {
        name: name.into(),
        param_type,
        allow_null,
        allow_unknown,
        description: Description::markdown(""),
    };
    let list = |ty| Type::List(Box::new(ty));
    let mut parameters = vec![
        parameter("plain", list(Type::String), false, false),
        parameter("other", Type::Number, true, false),
        parameter("required", list(Type::Bool), false, true),
        parameter("value", list(Type::Number), true, false),
        parameter("never_null", list(Type::String), false, true),
        parameter("object", object(&["a"]), true, true),
        parameter("partial", object(&["a", "b"]), true, false),
        parameter("dynamic", Type::Any, true, true),
        parameter("foreign", Type::Map(Type::String.into()), true, false),
    ];
    parameters[0].description = Description::markdown("Of the argument");
    parameters[3].description = Description::markdown("Its elements cannot be unknown");
    let rest = Type::Tuple(vec![Type::String, Type::Number]);

    let expected = FunctionSchema {
        parameters,
        variadic: Some(parameter("rest", rest, true, true)),
        return_type: object(&["a"]),
        summary: "Summary".into(),
        description: Description::markdown("Of the function"),
        deprecated: Some(String::new()),
    };
    assert_eq!(FunctionSchema::of::<Args, Inner>("Summary"), expected);

    let expected = FunctionSchema {
        return_type: Type::Any,
        description: Description::markdown(""),
        ..Default::default()
    };
    assert_eq!(FunctionSchema::of::<Empty, Dynamic>(""), expected);
}

#[test]
#[should_panic(expected = "the argument `secret` can only be required, or optional")]
fn function_argument_options() {
    #[derive(Schema)]
    struct Args {
        #[tf(sensitive)]
        secret: String,
    }
    crate::schema::FunctionSchema::of::<Args, bool>("");
}

/// The structures can only be read from a sequence when they are the arguments of a function
#[test]
fn structure_from_sequence() {
    #[derive(Schema)]
    struct Inner {
        field: i64,
    }
    #[derive(Schema)]
    struct State<T> {
        field: T,
    }
    fn error<T: AttributeLike + DeserializeOwned>(field: serde_json::Value) -> String {
        let raw = RawValue::Json(json!({ "field": field }).to_string().into());
        let mut diags = Diagnostics::default();
        assert!(raw.deserialize::<State<T>>(&mut diags).is_none());
        diags.errors.remove(0).summary.into_owned()
    }

    let refused = "invalid type: sequence, expected an object";
    assert!(error::<Inner>(json!([1])).starts_with(refused));
    assert!(error::<Value<Vec<Inner>>>(json!([[1]])).starts_with(refused));
    let dynamic = json!({ "type": ["tuple", ["number"]], "value": [1] });
    assert!(error::<Dynamic<Value<Inner>>>(dynamic).starts_with(refused));
}

/// The option `variadic` has no effect on the attributes, and accepts the other options
#[test]
fn variadic_attribute() {
    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Foreign(String);
    #[derive(Schema, PartialEq, Debug)]
    struct Args {
        first: i64,
        #[tf(optional, type = types::List<types::String>, variadic)]
        rest: Value<Vec<Value<Foreign>>>,
    }
    #[derive(Schema, PartialEq, Debug)]
    struct State {
        args: Args,
        #[tf(block)]
        block: Vec<Args>,
        #[tf(variadic)]
        list: Vec<i64>,
    }

    let block = Schema::of::<State>().block;
    let AttributeType::AttributeSingle(args) = &block.attributes["args"].attr_type else {
        panic!("not a structure");
    };
    let list = AttributeType::List(AttributeType::String.into());
    assert_eq!(args["rest"].attr_type, list);

    let args = |rest| Args { first: 1, rest };
    let foreign = Value::Value(Foreign("a".into()));
    let state = State {
        args: args(Value::Value(vec![foreign, Value::Null])),
        block: vec![args(Value::Null)],
        list: vec![2, 3],
    };
    let mut diags = Diagnostics::default();
    let raw = RawValue::serialize(&mut diags, &state).unwrap();
    assert_eq!(raw.deserialize(&mut diags), Some(state));

    let variadic = crate::schema::FunctionSchema::of::<Args, bool>("").variadic;
    assert_eq!(variadic.unwrap().param_type, crate::schema::Type::String);
}

#[test]
#[should_panic(expected = "only the last argument can be variadic")]
fn variadic_not_last() {
    struct Args;
    impl ValueLike for Args {
        type Type = types::Struct<Self>;
    }
    impl StructType for Args {
        fn fields(visitor: FieldVisitor<Self>) {
            let mut info = AttributeInfo::new("rest", AttributeConstraint::Required);
            info.variadic = true;
            let last = AttributeInfo::new("last", AttributeConstraint::Required);
            visitor
                .typed::<types::List<types::String>>(info)
                .typed::<types::Bool>(last);
        }
    }
    crate::schema::FunctionSchema::of::<Args, bool>("");
}

/// The private states are in plain Message Pack, without the rules of Terraform
#[test]
fn private_states() {
    #[derive(Debug, PartialEq, Schema)]
    struct Private {
        bare: f32,
        value: Value<f32>,
    }
    fn decode(bare: impl Serialize, value: impl Serialize) -> Result<Private, String> {
        #[derive(Serialize)]
        struct Plain<T, U> {
            bare: T,
            value: U,
        }
        let mut diags = Diagnostics::default();
        let private = rmp_serde::to_vec_named(&Plain { bare, value }).unwrap();
        RawValue::deserialize_private_state(&mut diags, &private)
            .ok_or_else(|| diags.errors[0].summary.to_string())
    }

    let value = Value::Value(0.1);
    assert_eq!(decode(0.1_f64, 0.1_f64), Ok(Private { bare: 0.1, value }));
    assert!(decode("0.5", 0.5).is_err());
    assert!(decode(0.5, "0.5").is_err());
    let null = "invalid type: unit value, expected f32";
    assert_eq!(decode((), 0.5).unwrap_err(), null);
}
