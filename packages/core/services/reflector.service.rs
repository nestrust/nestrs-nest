use crate::injector::instance_wrapper::{InjectionToken, InstanceWrapper};
use crate::inspector::uuid_factory::UuidFactory;
pub use nest_common::contracts::metadata::{MetadataTarget, MetadataValue};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, RwLock, Weak},
};
pub type MetadataTransform = Arc<dyn Fn(MetadataValue) -> MetadataValue + Send + Sync>;
/// A transform that can distinguish a missing decorator argument from an
/// explicit null value. `None` output means the argument-less marker, as in
/// upstream's transform returning undefined.
pub type OptionalMetadataTransform =
    Arc<dyn Fn(Option<MetadataValue>) -> Option<MetadataValue> + Send + Sync>;
#[derive(Default)]
pub struct CreateDecoratorOptions {
    pub key: Option<String>,
    pub transform: Option<MetadataTransform>,
}
#[derive(Clone)]
pub struct ReflectableDecorator {
    pub KEY: String,
    transform: Option<MetadataTransform>,
    optional_transform: Option<OptionalMetadataTransform>,
}
impl AsRef<str> for ReflectableDecorator {
    fn as_ref(&self) -> &str {
        &self.KEY
    }
}
impl ReflectableDecorator {
    pub fn apply(
        &self,
        reflector: &Reflector,
        target: MetadataTarget,
        value: Option<MetadataValue>,
    ) {
        let marker = || MetadataValue::Object(BTreeMap::new());
        let v = if let Some(transform) = &self.optional_transform {
            transform(value).unwrap_or_else(marker)
        } else {
            let v = value.unwrap_or_else(marker);
            match &self.transform {
                Some(transform) => transform(v),
                None => v,
            }
        };
        reflector.set(&self.KEY, target, v);
    }
}
/// A typed key/transform backed by the same metadata registry as SetMetadata.
/// JSON-compatible values are used, just as for the existing MetadataValue API.
/// The input and output types need not be equal; the output type is inferred
/// from the transform closure. A missing output becomes the empty marker.
pub struct TypedReflectableDecorator<I, O> {
    pub KEY: String,
    transform: Arc<dyn Fn(Option<I>) -> Option<O> + Send + Sync>,
}
impl<I, O> Clone for TypedReflectableDecorator<I, O> {
    fn clone(&self) -> Self {
        Self {
            KEY: self.KEY.clone(),
            transform: self.transform.clone(),
        }
    }
}
impl<I, O> AsRef<str> for TypedReflectableDecorator<I, O> {
    fn as_ref(&self) -> &str {
        &self.KEY
    }
}
// MetadataValue deliberately retains the upstream JavaScript Number domain.
// Reject integers outside its safe range instead of silently rounding them.
fn metadata_from_json(value: serde_json::Value) -> Result<MetadataValue, String> {
    use serde_json::Value;
    Ok(match value {
        Value::Null => MetadataValue::Null,
        Value::Bool(value) => MetadataValue::Bool(value),
        Value::Number(value) => {
            const MAX_SAFE: u64 = 9_007_199_254_740_991;
            if value.as_i64().is_some_and(|n| n.unsigned_abs() > MAX_SAFE)
                || value.as_u64().is_some_and(|n| n > MAX_SAFE)
            {
                return Err("metadata integer exceeds the safe Number range".into());
            }
            MetadataValue::Number(value.as_f64().ok_or("invalid metadata number")?)
        }
        Value::String(value) => MetadataValue::String(value),
        Value::Array(values) => MetadataValue::Array(
            values
                .into_iter()
                .map(metadata_from_json)
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(values) => MetadataValue::Object(
            values
                .into_iter()
                .map(|(k, v)| Ok((k, metadata_from_json(v)?)))
                .collect::<Result<_, String>>()?,
        ),
    })
}
fn metadata_to_json(value: MetadataValue) -> Result<serde_json::Value, String> {
    use serde_json::{Number, Value};
    Ok(match value {
        MetadataValue::Null => Value::Null,
        MetadataValue::Bool(value) => Value::Bool(value),
        MetadataValue::Number(value) => {
            let number = if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
                Number::from(value as i64)
            } else {
                Number::from_f64(value).ok_or("invalid metadata number")?
            };
            Value::Number(number)
        }
        MetadataValue::String(value) => Value::String(value),
        MetadataValue::Array(values) => Value::Array(
            values
                .into_iter()
                .map(metadata_to_json)
                .collect::<Result<_, _>>()?,
        ),
        MetadataValue::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(k, v)| Ok((k, metadata_to_json(v)?)))
                .collect::<Result<_, String>>()?,
        ),
    })
}
fn decode_metadata<T: serde::de::DeserializeOwned>(value: MetadataValue) -> Result<T, String> {
    serde_json::from_value(metadata_to_json(value)?).map_err(|e| e.to_string())
}
impl<I, O: serde::Serialize + serde::de::DeserializeOwned> TypedReflectableDecorator<I, O> {
    /// Compute and encode before modifying the registry, so a failed encoding
    /// never replaces existing metadata. Some(None) (for an Option output)
    /// means explicit null, whereas a missing outer Option means the marker.
    pub fn apply(
        &self,
        reflector: &Reflector,
        target: MetadataTarget,
        input: Option<I>,
    ) -> Result<(), String> {
        let value = match (self.transform)(input) {
            Some(output) => {
                metadata_from_json(serde_json::to_value(output).map_err(|e| e.to_string())?)?
            }
            None => MetadataValue::Object(BTreeMap::new()),
        };
        reflector.set(&self.KEY, target, value);
        Ok(())
    }
    pub fn get(&self, reflector: &Reflector, target: &MetadataTarget) -> Result<Option<O>, String> {
        reflector.get(self, target).map(decode_metadata).transpose()
    }
    pub fn get_all(
        &self,
        reflector: &Reflector,
        targets: &[MetadataTarget],
    ) -> Result<Vec<Option<O>>, String> {
        reflector
            .getAll(self, targets)
            .into_iter()
            .map(|v| v.map(decode_metadata).transpose())
            .collect()
    }
    pub fn get_all_and_override(
        &self,
        reflector: &Reflector,
        targets: &[MetadataTarget],
    ) -> Result<Option<O>, String> {
        reflector
            .getAllAndOverride(self, targets)
            .map(decode_metadata)
            .transpose()
    }
    /// Scalar, array and object merges have different output types. Rust's
    /// explicit result type replaces the upstream TS conditional return type.
    pub fn get_all_and_merge<M: serde::de::DeserializeOwned>(
        &self,
        reflector: &Reflector,
        targets: &[MetadataTarget],
    ) -> Result<M, String> {
        decode_metadata(reflector.getAllAndMerge(self, targets))
    }
}
type WrapperMetadata = HashMap<
    (String, String, Option<String>),
    (
        Weak<crate::injector::instance_wrapper::InstanceWrapper>,
        MetadataValue,
    ),
>;

#[derive(Default)]
pub struct Reflector {
    metadata: RwLock<HashMap<(MetadataTarget, String), MetadataValue>>,
    parents: RwLock<HashMap<MetadataTarget, MetadataTarget>>,
    wrapperMetadata: RwLock<WrapperMetadata>,
    container: Weak<crate::injector::container::NestContainer>,
    containerBound: bool,
}
impl Reflector {
    pub fn new() -> Self {
        Self::default()
    }
    /// Read metadata from live registered wrappers. Removing or replacing a
    /// registration removes its old declared metadata from this lookup.
    pub(crate) fn with_container(
        container: &Arc<crate::injector::container::NestContainer>,
    ) -> Self {
        Self {
            container: Arc::downgrade(container),
            containerBound: true,
            ..Self::default()
        }
    }
    /// Called under the graph read guard. A bound reflector must not return
    /// metadata for an unrelated application or a removed registry entry.
    fn ownsWrapper(&self, wrapper: &crate::injector::instance_wrapper::InstanceWrapper) -> bool {
        if wrapper.isDetached() {
            return false;
        }
        match self.container.upgrade() {
            Some(container) => container.getModules().values().iter().any(|module| {
                module
                    .providers()
                    .into_iter()
                    .chain(module.controllers())
                    .chain(module.injectables())
                    .chain(module.middlewares())
                    .any(|(_, candidate)| std::ptr::eq(candidate.as_ref(), wrapper))
            }),
            None => !self.containerBound,
        }
    }
    fn get_declared(&self, key: &str, target: &MetadataTarget) -> Option<MetadataValue> {
        let container = self.container.upgrade()?;
        let _graph = container.tryGraphRead().ok()?;
        for module in container.getModules().values() {
            for (_, wrapper) in module
                .providers()
                .into_iter()
                .chain(module.controllers())
                .chain(module.injectables())
                .chain(module.middlewares())
            {
                if wrapper.isDetached() || wrapper.isAlias() {
                    continue;
                }
                let matches = match &target.token {
                    InjectionToken::Type(class) => wrapper.metadata_class() == Some(*class),
                    token => &wrapper.token == token,
                };
                if matches
                    && let Some(value) =
                        wrapper.native_metadata_value(key, target.method.as_deref())
                {
                    return Some(value);
                }
            }
        }
        None
    }
    pub fn createDecorator(options: CreateDecoratorOptions) -> ReflectableDecorator {
        ReflectableDecorator {
            KEY: options.key.unwrap_or_else(UuidFactory::random_id),
            transform: options.transform,
            optional_transform: None,
        }
    }
    /// Strongly typed identity decorator, sharing keys with the untyped API.
    pub fn create_typed_decorator<T: serde::Serialize + serde::de::DeserializeOwned>(
        key: Option<String>,
    ) -> TypedReflectableDecorator<T, T> {
        Self::create_typed_decorator_with_transform(key, |value| value)
    }
    /// A transform is required when the input/output types differ. Typed
    /// metadata may also be read using the existing untyped key API.
    ///
    /// A transform is mandatory when creating a decorator with a distinct
    /// output type; an identity decorator cannot be assigned to such a key.
    /// ```compile_fail
    /// use nest_core::{Reflector, TypedReflectableDecorator};
    /// let _: TypedReflectableDecorator<Vec<String>, usize> =
    ///     Reflector::create_typed_decorator::<Vec<String>>(None);
    /// ```
    pub fn create_typed_decorator_with_transform<
        I,
        O: serde::Serialize + serde::de::DeserializeOwned,
    >(
        key: Option<String>,
        transform: impl Fn(Option<I>) -> Option<O> + Send + Sync + 'static,
    ) -> TypedReflectableDecorator<I, O> {
        TypedReflectableDecorator {
            KEY: key.unwrap_or_else(UuidFactory::random_id),
            transform: Arc::new(transform),
        }
    }
    /// Native counterpart of a transform accepting or returning undefined.
    /// The existing value-only transform API remains backward compatible.
    pub fn create_decorator_with_optional_transform(
        key: Option<String>,
        transform: OptionalMetadataTransform,
    ) -> ReflectableDecorator {
        ReflectableDecorator {
            KEY: key.unwrap_or_else(UuidFactory::random_id),
            transform: None,
            optional_transform: Some(transform),
        }
    }
    pub fn set(&self, key: &str, target: MetadataTarget, value: MetadataValue) {
        self.metadata
            .write()
            .unwrap()
            .insert((target, key.into()), value);
    }
    pub fn setParent(&self, target: MetadataTarget, parent: MetadataTarget) {
        self.parents.write().unwrap().insert(target, parent);
    }
    fn parentTarget(&self, target: &MetadataTarget) -> Option<MetadataTarget> {
        if let Some(parent) = self.parents.read().unwrap().get(target).cloned() {
            return Some(parent);
        }
        let InjectionToken::Type(class) = &target.token else {
            return None;
        };
        crate::helpers::class_ref_registry::classHierarchy(*class)
            .get(1)
            .copied()
            .map(|parent| MetadataTarget {
                token: InjectionToken::Type(parent),
                method: target.method.clone(),
            })
    }
    pub fn get(&self, key: impl AsRef<str>, target: &MetadataTarget) -> Option<MetadataValue> {
        let key = key.as_ref();
        let mut current = target.clone();
        let mut visited = std::collections::HashSet::new();
        loop {
            if !visited.insert(current.clone()) {
                return None;
            }
            if let Some(value) = self.getOwn(key, &current) {
                return Some(value);
            }
            let parent = self.parentTarget(&current)?;
            current = parent;
        }
    }
    /// Runtime-only lookup: never consult declarations from an unrelated module.
    pub(crate) fn getRuntime(&self, key: &str, target: &MetadataTarget) -> Option<MetadataValue> {
        let mut current = target.clone();
        let mut visited = std::collections::HashSet::new();
        while visited.insert(current.clone()) {
            if let Some(value) = self
                .metadata
                .read()
                .unwrap()
                .get(&(current.clone(), key.into()))
                .cloned()
            {
                return Some(value);
            }
            let parent = self.parentTarget(&current)?;
            current = parent;
        }
        None
    }
    /// Read without traversing registered parent targets. Runtime overrides take precedence.
    pub fn getOwn(&self, key: &str, target: &MetadataTarget) -> Option<MetadataValue> {
        let value = self
            .metadata
            .read()
            .unwrap()
            .get(&(target.clone(), key.into()))
            .cloned();
        value.or_else(|| self.get_declared(key, target))
    }
    pub fn delete(&self, key: &str, target: &MetadataTarget) -> Option<MetadataValue> {
        self.metadata
            .write()
            .unwrap()
            .remove(&(target.clone(), key.into()))
    }
    /// Module-local descriptor lookup uses actual wrapper identity, not a globally
    /// ambiguous named token. Class-level runtime decorators remain class-scoped.
    pub fn setForWrapper(
        &self,
        key: &str,
        wrapper: &Arc<crate::injector::instance_wrapper::InstanceWrapper>,
        method: Option<&str>,
        value: MetadataValue,
    ) -> Result<(), String> {
        let _graph = self
            .container
            .upgrade()
            .map(|c| c.tryGraphRead())
            .transpose()?;
        if !self.ownsWrapper(wrapper) {
            return Err("metadata target detached or outside reflector registry".into());
        }
        let mut values = self.wrapperMetadata.write().unwrap();
        values.retain(|_, (w, _)| w.upgrade().is_some_and(|w| !w.isDetached()));
        let previous = values.insert(
            (
                wrapper.runtime_inquirer_id(),
                key.to_owned(),
                method.map(str::to_owned),
            ),
            (Arc::downgrade(wrapper), value),
        );
        drop(values);
        drop(previous);
        Ok(())
    }
    pub fn deleteForWrapper(
        &self,
        key: &str,
        wrapper: &crate::injector::instance_wrapper::InstanceWrapper,
        method: Option<&str>,
    ) -> Option<MetadataValue> {
        let _graph = self
            .container
            .upgrade()
            .map(|c| c.tryGraphRead())
            .transpose()
            .ok()?;
        if !self.ownsWrapper(wrapper) {
            return None;
        }
        let mut values = self.wrapperMetadata.write().unwrap();
        let key = (
            wrapper.runtime_inquirer_id(),
            key.to_owned(),
            method.map(str::to_owned),
        );
        if !values
            .get(&key)
            .and_then(|(w, _)| w.upgrade())
            .is_some_and(|w| std::ptr::eq(w.as_ref(), wrapper))
        {
            return None;
        }
        values.remove(&key).map(|(_, v)| v)
    }
    pub fn getForWrapper(
        &self,
        key: &str,
        wrapper: &crate::injector::instance_wrapper::InstanceWrapper,
        method: Option<&str>,
    ) -> Option<MetadataValue> {
        let _graph = self
            .container
            .upgrade()
            .map(|c| c.tryGraphRead())
            .transpose()
            .ok()?;
        if !self.ownsWrapper(wrapper) {
            return None;
        }
        self.metadataForOwnedWrapper(key, wrapper, method)
    }

    /// Check ownership once per discovery pass. The candidates may come from
    /// another container, so matching tokens or class IDs are insufficient.
    /// Keep the index local to the read guard to observe replacements on the
    /// very next pass without retaining providers or caching metadata.
    pub(crate) fn filterByMetadata(
        &self,
        key: &str,
        candidates: impl Iterator<Item = Arc<InstanceWrapper>>,
    ) -> Result<Vec<Arc<InstanceWrapper>>, String> {
        let container = self.container.upgrade();
        if self.containerBound && container.is_none() {
            return Ok(Vec::new());
        }
        let _graph = container.as_ref().map(|c| c.tryGraphRead()).transpose()?;
        let owned = container.as_ref().map(|container| {
            container
                .getModules()
                .values()
                .into_iter()
                .flat_map(|module| {
                    module
                        .providers()
                        .into_iter()
                        .chain(module.controllers())
                        .chain(module.injectables())
                        .chain(module.middlewares())
                })
                .map(|(_, wrapper)| Arc::as_ptr(&wrapper))
                .collect::<std::collections::HashSet<_>>()
        });
        Ok(candidates
            .filter(|wrapper| {
                !wrapper.isAlias()
                    && !wrapper.isDetached()
                    && owned.as_ref().is_none_or(|ids| ids.contains(&Arc::as_ptr(wrapper)))
                    && self.metadataForOwnedWrapper(key, wrapper, None).is_some()
            })
            .collect())
    }

    fn metadataForOwnedWrapper(
        &self,
        key: &str,
        wrapper: &InstanceWrapper,
        method: Option<&str>,
    ) -> Option<MetadataValue> {
        if let Some((identity, value)) = self.wrapperMetadata.read().unwrap().get(&(
            wrapper.runtime_inquirer_id(),
            key.to_owned(),
            method.map(str::to_owned),
        )) && identity
            .upgrade()
            .is_some_and(|w| std::ptr::eq(w.as_ref(), wrapper))
        {
            return Some(value.clone());
        }
        let class = wrapper.metadata_class();
        // String/symbol metadata can be attached to an explicit native token.
        // A TypeId token, however, is not the class of an overridden provider.
        if !matches!(&wrapper.token, InjectionToken::Type(_)) {
            let target = MetadataTarget {
                token: wrapper.token.clone(),
                method: method.map(str::to_owned),
            };
            if let Some(value) = self.getRuntime(key, &target) {
                return Some(value);
            }
        }
        if let Some(class) = class {
            let target = MetadataTarget {
                token: InjectionToken::Type(class),
                method: method.map(str::to_owned),
            };
            if let Some(value) = self
                .metadata
                .read()
                .unwrap()
                .get(&(target, key.to_owned()))
                .cloned()
            {
                return Some(value);
            }
        }
        // Local descriptor metadata takes precedence over an inherited value.
        // It is attached to this exact wrapper, including replacement metadata.
        if let Some(value) = wrapper.native_metadata_value(key, method) {
            return Some(value);
        }
        if let Some(class) = class {
            let target = MetadataTarget {
                token: InjectionToken::Type(class),
                method: method.map(str::to_owned),
            };
            if let Some(parent) = self.parentTarget(&target) {
                return self.get(key, &parent);
            }
        }
        None
    }
    pub fn getAll(
        &self,
        key: impl AsRef<str>,
        targets: &[MetadataTarget],
    ) -> Vec<Option<MetadataValue>> {
        let key = key.as_ref();
        targets.iter().map(|t| self.get(key, t)).collect()
    }
    pub fn getAllAndOverride(
        &self,
        key: impl AsRef<str>,
        targets: &[MetadataTarget],
    ) -> Option<MetadataValue> {
        let key = key.as_ref();
        targets.iter().find_map(|t| self.get(key, t))
    }
    pub fn getAllAndMerge(
        &self,
        key: impl AsRef<str>,
        targets: &[MetadataTarget],
    ) -> MetadataValue {
        use MetadataValue::*;
        let mut values = self
            .getAll(key, targets)
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .into_iter();
        let Some(first) = values.next() else {
            return Array(Vec::new());
        };
        if values.len() == 0 {
            return match first {
                Array(_) | Object(_) => first,
                v => Array(vec![v]),
            };
        }
        values.fold(first, |a, b| match (a, b) {
            (Array(mut a), Array(b)) => {
                a.extend(b);
                Array(a)
            }
            (Array(mut a), b) => {
                a.push(b);
                Array(a)
            }
            (Object(mut a), Object(b)) => {
                a.extend(b);
                Object(a)
            }
            (a, Array(b)) => {
                let mut v = vec![a];
                v.extend(b);
                Array(v)
            }
            (a, b) => Array(vec![a, b]),
        })
    }
}

impl nest_common::contracts::metadata::MetadataReader for Reflector {
    fn get(&self, key: &str, target: &MetadataTarget) -> Option<MetadataValue> {
        Reflector::get(self, key, target)
    }
}
