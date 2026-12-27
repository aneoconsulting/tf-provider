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

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::de::DeserializeOwned;
use serde_bytes::ByteBuf;
use serde_json::json;

use super::*;
use crate::{
    Diagnostics, RawValue,
    schema::{
        AttributeConstraint, ValueLike,
        types::{AttributeInfo, FieldVisitor, Struct, StructType},
    },
    value::{MaybeUnknown, Value},
};

#[derive(Clone, Debug, PartialEq, crate::schema::Schema)]
struct Tree {
    name: Value<String>,
    #[tf(optional)]
    children: Value<Vec<Tree>>,
}

fn tree(name: &str, children: Value<Vec<Tree>>) -> Tree {
    Tree {
        name: Value::Value(name.into()),
        children,
    }
}

/// Value encoded by Terraform
fn encode(ty: serde_json::Value, value: impl Serialize) -> Vec<u8> {
    raw::to_vec(&(ByteBuf::from(ty.to_string()), value)).unwrap()
}

fn decode<T: DeserializeOwned + AttributeLike>(encoded: &[u8]) -> Result<Dynamic<T>, String> {
    let mut diags = Diagnostics::default();
    let raw = RawValue::MessagePack(encoded.to_vec());
    raw.deserialize(&mut diags)
        .ok_or_else(|| diags.errors[0].summary.to_string())
}

/// Type, and value, after having been encoded
fn encoded<T: Serialize + AttributeLike>(
    value: &Dynamic<T>,
) -> (serde_json::Value, serde_json::Value) {
    let encoded = raw::to_vec(value).unwrap();
    let (ty, value): (ByteBuf, _) = rmp_serde::from_slice(&encoded).unwrap();
    (serde_json::from_slice(&ty).unwrap(), value)
}

#[test]
fn keep_type() {
    let ty = json!(["list", "string"]);
    let mut value: Dynamic<Vec<String>> = decode(&encode(ty.clone(), ["a"])).unwrap();
    assert_eq!(value.value, ["a"]);
    assert_eq!(encoded(&value), (ty.clone(), json!(["a"])));
    value.push("b".into());
    assert_eq!(value.len(), 2);
    assert_eq!(encoded(&value), (ty.clone(), json!(["a", "b"])));

    let null: Dynamic<Value<Vec<String>>> = decode(&encode(ty.clone(), ())).unwrap();
    assert_eq!(null.value, Value::Null);
    assert_eq!(encoded(&null), (ty, json!(null)));
}

/// Two equal values are the same for all the collections, whatever their types
#[test]
fn compare() {
    let typed: Dynamic<Vec<String>> = decode(&encode(json!(["list", "string"]), ["a"])).unwrap();
    let values = [typed, Dynamic::new(vec!["a".into()])];
    assert_eq!(HashSet::from(values.clone()).len(), 1);
    assert_eq!(BTreeSet::from(values).len(), 1);
}

#[test]
fn deduce_type() {
    let ty = json!(["tuple", ["string"]]);
    let mut value: Dynamic<Vec<String>> = decode(&encode(ty, ["a"])).unwrap();
    value.value.push("b".into());
    assert_eq!(
        encoded(&value),
        (json!(["list", "string"]), json!(["a", "b"]))
    );

    // The siblings can have different types
    let value = Dynamic::new(tree("a", Value::Value(vec![tree("b", Value::Null)])));
    let leaf = json!(["object", {"name": "string", "children": "dynamic"}]);
    let ty = json!(["object", {"name": "string", "children": ["tuple", [leaf]]}]);
    let json = json!({"name": "a", "children": [{"name": "b", "children": null}]});
    assert_eq!(encoded(&value), (ty, json));
}

/// The attributes that are not in the configuration must not be added
#[test]
fn missing_attributes() {
    let leaf = json!(["object", {"name": "string"}]);
    let ty = json!(["object", {"name": "string", "children": ["tuple", [leaf]]}]);
    let json = json!({"name": "a", "children": [{"name": "b"}]});
    let value: Dynamic<Tree> = decode(&encode(ty.clone(), &json)).unwrap();
    let expected = tree("a", Value::Value(vec![tree("b", Value::Null)]));
    assert_eq!(value.value, expected);
    assert_eq!(encoded(&value), (ty, json));
}

#[test]
fn numbers() {
    let number = |value: &str| encode(json!("number"), value);
    assert_eq!(decode::<f64>(&number("0.1")).unwrap().value, 0.1);
    let max = decode::<u64>(&number("18446744073709551615")).unwrap();
    assert_eq!(max.value, u64::MAX);
    assert_eq!(encoded(&max), (json!("number"), json!(u64::MAX)));
    assert_eq!(
        encoded(&Dynamic::new(0.1f32)),
        (json!("number"), json!("0.1"))
    );
    assert!(decode::<String>(&number("0.1")).is_err());
    assert!(decode::<Value<String>>(&number("0.1")).is_err());
    assert_eq!(
        decode::<f64>(&number("0.30000000000000000001")).unwrap_err(),
        "the number 0.30000000000000000001 is too large, or too precise"
    );
    let text: Dynamic<String> = decode(&encode(json!("string"), "0.1")).unwrap();
    assert_eq!(encoded(&text), (json!("string"), json!("0.1")));
    let any: Dynamic = decode(&encode(json!(["tuple", ["number"]]), ["5"])).unwrap();
    assert_eq!(any.value, ValueAny::List(vec![ValueAny::Number(5)]));
}

#[test]
fn null_and_unknown() {
    for (value, encoded) in [
        (ValueAny::Null, &[0xc0][..]),
        (ValueAny::Unknown, &[0xc7, 0, 0]),
    ] {
        assert_eq!(decode::<ValueAny>(encoded).unwrap().value, value);
        assert_eq!(raw::to_vec(&Dynamic::new(value)).unwrap(), encoded);
    }
    assert!(decode::<String>(&[0xc0]).is_err());
    assert_eq!(
        decode::<MaybeUnknown<String>>(&[0xc0]).unwrap_err(),
        "the value is required"
    );
    let ty = json!(["tuple", ["string", "string"]]);
    let list = encode(ty.clone(), (Value::<String>::Unknown, "a"));
    let value: Dynamic<Vec<Value<String>>> = decode(&list).unwrap();
    assert_eq!(value.value, [Value::Unknown, Value::Value("a".into())]);
    assert_eq!(raw::to_vec(&value).unwrap(), list);
}

#[test]
fn errors() {
    let tree = |ty, value| {
        let ty = json!(["tuple", [["object", {"name": "string", "children": ty}]]]);
        let value = json!([{"name": "a", "children": value}]);
        decode::<Vec<Tree>>(&encode(ty, value)).unwrap_err()
    };
    assert_eq!(
        tree(json!("number"), json!(3)),
        "invalid type: integer `3`, expected a sequence, at `[0].children`"
    );
    assert_eq!(
        tree(
            json!(["tuple", [["object", {"nam": "string"}]]]),
            json!([{"nam": "b"}])
        ),
        "unexpected attribute, at `[0].children[0].nam`"
    );
}

#[test]
fn too_many_elements() {
    let sent = encode(
        json!(["tuple", ["string", "string"]]),
        json!(["first", "second"]),
    );

    assert!(decode::<Value<(Value<String>, Value<String>)>>(&sent).is_ok());
    let error = decode::<Value<(Value<String>,)>>(&sent).unwrap_err();
    assert!(error.contains("invalid length 2"), "{error}");
}

#[test]
fn json() {
    let json = r#"{"type": ["set", "number"], "value": [1.5]}"#;
    let value: Dynamic<Vec<f64>> = serde_json::from_str(json).unwrap();
    assert_eq!(value.value, [1.5]);
    assert_eq!(encoded(&value).0, json!(["set", "number"]));
}

#[derive(Clone, Debug, PartialEq, crate::schema::Schema)]
struct Outer {
    #[tf(optional)]
    direct: Dynamic<Value<Vec<String>>>,
    #[tf(optional)]
    wrapped: Option<Box<Dynamic<Vec<String>>>>,
    any: Dynamic,
    #[tf(optional)]
    list: Value<Vec<Dynamic<Value<Vec<String>>>>>,
    name: Value<String>,
}

/// Terraform sends a single type, that contains the ones of the nested values
#[test]
fn nested() {
    let list = json!(["list", "string"]);
    let mut types = json!({
        "direct": list, "wrapped": ["set", "string"], "any": ["map", "number"],
        "list": ["tuple", [list, ["tuple", ["string"]], list]], "name": "string",
    });
    let mut json = json!({
        "direct": ["a"], "wrapped": ["b"], "any": {"c": 1}, "list": [["d"], ["e"], null], "name": "f",
    });
    let sent = encode(json!(["object", types]), &json);
    let mut value: Dynamic<Outer> = decode(&sent).unwrap();
    assert_eq!(value.value.direct.value, Value::Value(vec!["a".into()]));
    assert_eq!(encoded(&value), (json!(["object", types]), json.clone()));

    // The other types are kept when the whole type does not match anymore
    value.value.name = Value::Null;
    value.value.any = Dynamic::new(ValueAny::List(vec![ValueAny::Bool(true)]));
    types["any"] = json!(["tuple", ["bool"]]);
    json["any"] = json!([true]);
    json["name"] = json!(null);
    let Value::Value(nested) = &mut value.value.list else {
        panic!("no list");
    };
    nested.remove(1);
    types["list"] = json!(["tuple", [list, list]]);
    json["list"] = json!([["d"], null]);
    assert_eq!(encoded(&value), (json!(["object", types]), json));
}

#[test]
fn nested_missing_and_unknown() {
    let ty = json!(["object", {"direct": "dynamic", "any": "string"}]);
    let sent = encode(
        ty,
        BTreeMap::from([
            ("direct", Value::<String>::Unknown),
            ("any", Value::Unknown),
        ]),
    );
    let value: Dynamic<Outer> = decode(&sent).unwrap();
    assert_eq!(value.value.direct.value, Value::Unknown);
    assert_eq!(value.value.any.value, ValueAny::Unknown);
    assert_eq!(value.value.wrapped, None);
    assert_eq!(value.value.list, Value::Null);

    let double: Dynamic<Dynamic<Vec<String>>> =
        decode(&encode(json!(["set", "string"]), ["a"])).unwrap();
    assert_eq!(encoded(&double), (json!(["set", "string"]), json!(["a"])));
    let inner = encoded(&double.value);
    assert_eq!(inner, (json!(["set", "string"]), json!(["a"])));
}

#[test]
fn nested_errors() {
    let ty = json!(["object", {"list": ["tuple", [["tuple", ["number"]]]]}]);
    assert_eq!(
        decode::<Outer>(&encode(ty, json!({"list": [[1]]}))).unwrap_err(),
        "invalid type: integer `1`, expected a string, at `[0]`, at `list[0]`"
    );
}

#[derive(Debug, PartialEq, crate::schema::Schema)]
struct Generic<T> {
    #[tf(optional)]
    value: Value<Dynamic<T>>,
}

/// Structure that does not use the generated code
#[derive(Debug, PartialEq, Deserialize)]
struct Manual {
    name: Value<String>,
    generic: (Generic<Vec<String>>, BTreeMap<String, Dynamic>),
}
impl ValueLike for Manual {
    type Type = Struct<Self>;
}
impl StructType for Manual {
    fn fields(visitor: FieldVisitor<'_, Self>) {
        visitor
            .attribute(
                AttributeInfo::new("name", AttributeConstraint::Optional),
                |v| &v.name,
            )
            .attribute(
                AttributeInfo::new("generic", AttributeConstraint::Required),
                |v| &v.generic,
            );
    }
}

/// The missing attributes, and the nested types do not depend on the implementation of `Deserialize`
#[test]
fn complete() {
    let (set, list) = (json!(["set", "string"]), json!(["list", "bool"]));
    let ty = json!(["object", {"generic": ["tuple", [
        ["object", {"value": set}], ["object", {"a": list}]
    ]]}]);
    let json = json!({"generic": [{"value": ["b"]}, {"a": [true]}]});
    let value: Dynamic<Manual> = decode(&encode(ty, json)).unwrap();
    assert_eq!(value.name, Value::Null);
    let (generic, map) = &value.generic;
    let Value::Value(nested) = &generic.value else {
        panic!("no value");
    };
    assert_eq!(encoded(nested), (set, json!(["b"])));
    assert_eq!(encoded(&map["a"]), (list, json!([true])));
}

#[test]
fn declared_type() {
    fn ty<T: Serialize + AttributeLike>(value: T) -> serde_json::Value {
        encoded(&Dynamic::new(value)).0
    }
    #[derive(crate::schema::Schema)]
    struct Leaf {
        name: Value<String>,
        sizes: Value<BTreeMap<String, Value<f64>>>,
    }
    let leaf = |name| Leaf {
        name,
        sizes: Value::Null,
    };
    let object = json!(["object", {"name": "string", "sizes": ["map", "number"]}]);
    assert_eq!(ty(leaf(Value::Null)), object);
    assert_eq!(ty(vec![leaf(Value::Null)]), json!(["list", object]));
    assert_eq!(ty(Vec::<Leaf>::new()), json!(["list", object]));
    assert_eq!(ty(BTreeMap::<String, i64>::new()), json!(["map", "number"]));
    assert_eq!(ty(Vec::<Tree>::new()), json!(["tuple", []]));

    // The nested values have their own type
    let nested = (
        Dynamic::new(vec![true]),
        vec![Dynamic::from(1), Dynamic::from(2)],
        BTreeMap::from([("a".to_string(), Dynamic::new(ValueAny::List(vec![])))]),
        Value::<String>::Null,
    );
    assert_eq!(
        ty(nested),
        json!(["tuple", [
            ["list", "bool"], ["tuple", ["number", "number"]],
            ["object", {"a": ["tuple", []]}], "string",
        ]])
    );
}

/// Number without any limit, that is a string for serde
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Decimal(String);
impl ValueLike for Decimal {
    type Type = crate::schema::types::Number;
}

#[test]
fn written_numbers() {
    let number = json!("number");
    let decimal = Dynamic::new(Decimal("0.1".into()));
    assert_eq!(encoded(&decimal), (number.clone(), json!("0.1")));
    let min = Dynamic::new(i128::MIN);
    assert_eq!(encoded(&min), (number, json!(i128::MIN.to_string())));
    assert_eq!(decode(&raw::to_vec(&min).unwrap()), Ok(min));

    // Even without the generated code
    #[derive(Serialize)]
    struct Manual {
        x: f64,
        keys: BTreeMap<u8, f32>,
    }
    let manual = Manual {
        x: 0.1,
        keys: BTreeMap::from([(1, 0.1)]),
    };
    let value: serde_json::Value = rmp_serde::from_slice(&raw::to_vec(&manual).unwrap()).unwrap();
    assert_eq!(value, json!({"x": "0.1", "keys": {"1": "0.1"}}));
}

/// A type that contains a dynamic value can be implemented by hand
#[test]
fn wrapper() {
    #[derive(Serialize, serde::Deserialize)]
    struct Wrapper(Dynamic<Value<String>>);
    impl ValueLike for Wrapper {
        type Type = crate::schema::types::Dynamic<Value<String>>;
    }
    #[derive(crate::schema::Schema)]
    struct State {
        value: Wrapper,
    }

    let sent = [&b"\x81\xa5value"[..], &encode(json!("string"), "a")].concat();
    let raw = RawValue::MessagePack(sent);
    let mut diags = Diagnostics::default();
    let state: State = raw.deserialize(&mut diags).unwrap();
    assert_eq!(state.value.0.value, Value::Value("a".into()));
    assert_eq!(RawValue::serialize(&mut diags, &state), Some(raw));
}
