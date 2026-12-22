use nest_common::{
    ClassSerializerContextOptions, ClassSerializerInterceptor, MetadataReader, MetadataTarget,
    MetadataValue,
    contracts::json_value::{from_json, to_json},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;

struct Reader;
impl MetadataReader for Reader {
    fn get(&self, _: &str, _: &MetadataTarget) -> Option<MetadataValue> {
        None
    }
}

#[derive(Serialize, Deserialize, class_transformer::TransformDto)]
struct Row {
    #[expose(name = "userId")]
    user_id: String,
    #[expose]
    #[transformer_type(Child)]
    children: Vec<Child>,
    #[expose]
    note: Option<String>,
    #[expose]
    absent: Option<String>,
    secret: String,
}

#[derive(Serialize, Deserialize, class_transformer::TransformDto)]
struct Child {
    #[expose]
    title: String,
}

#[test]
fn registered_dto_filters_single_and_array_responses_recursively() {
    Row::register_transformer_metadata();
    let mut options = ClassSerializerContextOptions {
        r#type: Some(std::any::type_name::<Row>().into()),
        excludeExtraneousValues: true,
        ..Default::default()
    };
    let input =
        json!({"userId":"abc","children":[{"title":"ok","secret":1}],"note":null,"secret":"x"});
    let expected = json!({"userId":"abc","children":[{"title":"ok"}],"note":null});
    let serializer = ClassSerializerInterceptor::new(Arc::new(Reader));
    for instance in [
        serializer.clone(),
        serializer.withType::<Row>(std::any::type_name::<Row>()),
    ] {
        for (value, output) in [
            (input.clone(), expected.clone()),
            (json!([input]), json!([expected])),
        ] {
            let filtered = instance
                .serialize(&from_json(value).unwrap(), &options)
                .unwrap();
            assert_eq!(to_json(&filtered).unwrap(), output);
        }
    }
    options.r#type = Some("unknown".into());
    assert!(
        ClassSerializerInterceptor::new(Arc::new(Reader))
            .serialize(&from_json(input).unwrap(), &options)
            .is_err()
    );
}
