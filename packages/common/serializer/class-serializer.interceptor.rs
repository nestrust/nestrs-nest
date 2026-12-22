use super::{
    ClassSerializerContextOptions,
    response::{contextMetadata, mapResponse},
};
use crate::pipes::native_pipe::asHttpValue;
use crate::{
    CallHandler, ExecutionContextHost, HttpValue, Instance, InterceptorClass, MetadataReader,
    NestInterceptor,
    contracts::interceptor::InterceptorFuture,
    contracts::json_value::{from_json, to_json},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc};

type ClassProjection =
    Arc<dyn Fn(Value, &ClassSerializerContextOptions) -> Result<Value, String> + Send + Sync>;

#[derive(Clone)]
pub struct ClassSerializerInterceptor {
    reflector: Arc<dyn MetadataReader>,
    defaultOptions: ClassSerializerContextOptions,
    types: HashMap<String, ClassProjection>,
}
impl ClassSerializerInterceptor {
    pub fn new(reflector: Arc<dyn MetadataReader>) -> Self {
        Self::withOptions(reflector, ClassSerializerContextOptions::default())
    }
    pub fn withOptions(
        reflector: Arc<dyn MetadataReader>,
        defaultOptions: ClassSerializerContextOptions,
    ) -> Self {
        Self {
            reflector,
            defaultOptions,
            types: HashMap::new(),
        }
    }
    pub fn withType<T: DeserializeOwned + Serialize>(self, name: impl Into<String>) -> Self {
        self.withProjection(name, |value, options| {
            let target = std::any::type_name::<T>();
            if hasExposedFields(target) {
                return serializeDto(value, target, options);
            }
            use crate::interfaces::{SerdeTransformer, TransformerPackage};
            let instance: T = SerdeTransformer.plainToInstance(value, options)?;
            SerdeTransformer.classToPlain(&instance, options)
        })
    }
    pub fn withTransformer<T>(
        self,
        name: impl Into<String>,
        transformer: impl crate::interfaces::TransformerPackage<T> + 'static,
    ) -> Self {
        self.withProjection(name, move |value, options| {
            let value = transformer.plainToInstance(value, options)?;
            transformer.classToPlain(&value, options)
        })
    }
    pub fn withProjection(
        mut self,
        name: impl Into<String>,
        project: impl Fn(Value, &ClassSerializerContextOptions) -> Result<Value, String>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.types.insert(name.into(), Arc::new(project));
        self
    }
    pub fn interceptor(self) -> NestInterceptor {
        let this = Arc::new(self);
        Arc::new(move |context, next| this.clone().intercept(context, next))
    }
    pub fn getContextOptions(
        &self,
        context: &ExecutionContextHost,
    ) -> ClassSerializerContextOptions {
        let (handler, class) = contextMetadata(self.reflector.as_ref(), context);
        let Some(Value::Object(overrides)) = handler.or(class) else {
            return self.defaultOptions.clone();
        };
        let Ok(Value::Object(mut options)) = serde_json::to_value(&self.defaultOptions) else {
            return self.defaultOptions.clone();
        };
        options.extend(overrides);
        serde_json::from_value(Value::Object(options))
            .unwrap_or_else(|_| self.defaultOptions.clone())
    }
    pub fn serialize(
        &self,
        value: &HttpValue,
        options: &ClassSerializerContextOptions,
    ) -> Result<HttpValue, String> {
        match value {
            HttpValue::Object(_) => self.transformToPlain(value, options),
            HttpValue::Array(values) => values
                .iter()
                .map(|value| self.transformToPlain(value, options))
                .collect::<Result<Vec<_>, _>>()
                .map(HttpValue::Array),
            _ => Ok(value.clone()),
        }
    }
    pub fn transformToPlain(
        &self,
        value: &HttpValue,
        options: &ClassSerializerContextOptions,
    ) -> Result<HttpValue, String> {
        if matches!(
            value,
            HttpValue::Null
                | HttpValue::Bool(false)
                | HttpValue::Integer(0)
                | HttpValue::Unsigned(0)
        ) || matches!(value, HttpValue::Number(n) if *n == 0.0 || n.is_nan())
            || matches!(value, HttpValue::String(s) if s.is_empty())
        {
            return Ok(value.clone());
        }
        let mut json = to_json(value)?;
        if let Some(name) = options.r#type.as_deref() {
            json = match self.types.get(name) {
                Some(project) => project(json, options)?,
                None if hasExposedFields(name) => serializeDto(json, name, options)?,
                None => return Err(format!("unknown serializer type {name}")),
            };
        }
        crate::interfaces::external::transformer_package::applyExclusions(&mut json, options);
        from_json(json)
    }
}
fn hasExposedFields(name: &str) -> bool {
    class_transformer::withDefaultMetadataStorage(|storage| {
        !storage.getExposedMetadatas(name).is_empty()
    })
}

// Native responses are plain JSON. As in Nest's transformToPlain, materialize
// the DTO before applying the outbound decorators, including nested types.
fn serializeDto(
    value: Value,
    name: &str,
    options: &ClassSerializerContextOptions,
) -> Result<Value, String> {
    use class_transformer::{
        ClassTransformOptions, Strategy, TransformationType,
        transform_operation_executor::TransformOperationExecutor,
    };
    let settings = ClassTransformOptions {
        excludeExtraneousValues: options.excludeExtraneousValues,
        groups: Some(options.groups.clone()),
        version: options.version,
        excludePrefixes: Some(options.excludePrefixes.clone()),
        exposeUnsetFields: false,
        strategy: match options.strategy.as_deref() {
            Some("excludeAll") => Some(Strategy::excludeAll),
            Some("exposeAll") => Some(Strategy::exposeAll),
            Some(other) => return Err(format!("unknown serializer strategy {other}")),
            None => None,
        },
        ..Default::default()
    };
    let read =
        TransformOperationExecutor::new(TransformationType::PLAIN_TO_CLASS, settings.clone());
    let write = TransformOperationExecutor::new(TransformationType::CLASS_TO_PLAIN, settings);
    let instance = read.transform(None, value, Some(name), None, false, 0);
    Ok(write.transform(None, instance, Some(name), None, false, 0))
}

impl InterceptorClass for ClassSerializerInterceptor {
    fn intercept(
        self: Arc<Self>,
        context: ExecutionContextHost,
        next: CallHandler,
    ) -> InterceptorFuture {
        Box::pin(async move {
            let options = Arc::new(self.getContextOptions(&context));
            let value = next().await?;
            mapResponse(
                value,
                context.getType() == "http",
                Arc::new(move |value| {
                    let this = self.clone();
                    let options = options.clone();
                    Box::pin(async move {
                        let Some(value) = asHttpValue(&value) else {
                            return Ok(value);
                        };
                        Ok(Arc::new(this.serialize(&value, &options)?) as Instance)
                    })
                }),
            )
            .await
        })
    }
}
