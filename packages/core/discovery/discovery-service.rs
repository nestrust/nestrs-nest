use super::discoverable_meta_host_collection::DiscoverableMetaHostCollection;
use crate::{
    injector::{
        instance_wrapper::{InjectionToken, InstanceWrapper},
        module::Module,
        modules_container::ModulesContainer,
    },
    services::reflector_service::{
        CreateDecoratorOptions, MetadataTarget, MetadataValue, ReflectableDecorator, Reflector,
    },
};
use std::sync::{Arc, Weak};
#[derive(Clone, Default)]
pub struct FilterByInclude {
    pub include: Vec<InjectionToken>,
}
#[derive(Clone)]
pub struct FilterByMetadataKey {
    pub metadataKey: String,
}
#[derive(Clone, Default)]
pub enum DiscoveryOptions {
    #[default]
    All,
    Include(FilterByInclude),
    Metadata(FilterByMetadataKey),
}
#[derive(Clone)]
pub struct DiscoverableDecorator {
    pub KEY: String,
    inner: ReflectableDecorator,
}
impl AsRef<str> for DiscoverableDecorator {
    fn as_ref(&self) -> &str {
        &self.KEY
    }
}
impl DiscoverableDecorator {
    pub fn apply(
        &self,
        reflector: &Reflector,
        target: MetadataTarget,
        value: Option<MetadataValue>,
    ) {
        if target.method.is_none()
            && let InjectionToken::Type(id) = target.token
        {
            DiscoverableMetaHostCollection::addClassMetaHostLink(id, &self.KEY);
        }
        self.inner.apply(reflector, target, value);
    }
}
pub struct DiscoveryService {
    modulesContainer: Weak<ModulesContainer>,
    reflector: Arc<Reflector>,
}
impl DiscoveryService {
    pub fn new(container: &Arc<ModulesContainer>, reflector: Arc<Reflector>) -> Self {
        Self {
            modulesContainer: Arc::downgrade(container),
            reflector,
        }
    }
    pub fn createDecorator() -> DiscoverableDecorator {
        let inner = Reflector::createDecorator(CreateDecoratorOptions::default());
        DiscoverableDecorator {
            KEY: inner.KEY.clone(),
            inner,
        }
    }
    pub fn getProviders(
        &self,
        options: DiscoveryOptions,
        modules: Option<&[Arc<Module>]>,
    ) -> Vec<Arc<InstanceWrapper>> {
        self.tryGetProviders(options, modules).unwrap_or_default()
    }
    /// Unlike the legacy Vec-returning API, distinguish an empty registry
    /// from a temporarily unavailable graph during structural publication.
    pub fn tryGetProviders(
        &self,
        options: DiscoveryOptions,
        modules: Option<&[Arc<Module>]>,
    ) -> Result<Vec<Arc<InstanceWrapper>>, String> {
        self.discover(options, modules, false)
    }
    pub fn getControllers(
        &self,
        options: DiscoveryOptions,
        modules: Option<&[Arc<Module>]>,
    ) -> Vec<Arc<InstanceWrapper>> {
        self.tryGetControllers(options, modules).unwrap_or_default()
    }
    pub fn tryGetControllers(
        &self,
        options: DiscoveryOptions,
        modules: Option<&[Arc<Module>]>,
    ) -> Result<Vec<Arc<InstanceWrapper>>, String> {
        self.discover(options, modules, true)
    }
    fn discover(
        &self,
        options: DiscoveryOptions,
        modules: Option<&[Arc<Module>]>,
        controllers: bool,
    ) -> Result<Vec<Arc<InstanceWrapper>>, String> {
        let Some(container) = self.modulesContainer.upgrade() else {
            return Ok(vec![]);
        };
        let _graph = container.tryGraphRead()?;
        let live = container.values();
        let selected = modules.map(|modules| {
            let live_ids: std::collections::HashSet<_> = live.iter().map(Arc::as_ptr).collect();
            let mut seen = std::collections::HashSet::new();
            modules
                .iter()
                .filter(|m| live_ids.contains(&Arc::as_ptr(*m)) && seen.insert(Arc::as_ptr(*m)))
                .cloned()
                .collect::<Vec<_>>()
        });
        let modules = selected.as_deref();
        if let DiscoveryOptions::Metadata(key) = &options {
            // Macro/provider descriptors and runtime decorators share the app-local
            // reflector. Requiring a process-wide runtime link would hide declared
            // metadata and leak the distinction between the two native entry points.
            // Metadata results are filtered by module membership. Preserve
            // the discovery order even if the filter is reversed or repeated.
            let allowed = modules.map(|items| {
                items.iter().map(Arc::as_ptr).collect::<std::collections::HashSet<_>>()
            });
            let candidates = live
                .iter()
                .filter(|m| allowed.as_ref().is_none_or(|ids| ids.contains(&Arc::as_ptr(*m))))
                .flat_map(|m| {
                    if controllers {
                        m.controllers()
                    } else {
                        m.providers()
                    }
                })
                .map(|(_, wrapper)| wrapper);
            return self.reflector.filterByMetadata(&key.metadataKey, candidates);
        }
        let selected = modules
            .map(|m| m.to_vec())
            .unwrap_or_else(|| self.getModules(&options));
        Ok(selected
            .iter()
            .flat_map(|m| {
                if controllers {
                    m.controllers()
                } else {
                    m.providers()
                }
            })
            .map(|(_, w)| w)
            .filter(|w| !w.isDetached())
            .collect())
    }
    pub fn getMetadataByDecorator(
        &self,
        decorator: &DiscoverableDecorator,
        wrapper: &InstanceWrapper,
        methodKey: Option<&str>,
    ) -> Option<MetadataValue> {
        let container = self.modulesContainer.upgrade()?;
        let _graph = container.tryGraphRead().ok()?;
        if !container.values().iter().any(|module| {
            module
                .providers()
                .into_iter()
                .chain(module.controllers())
                .any(|(_, candidate)| std::ptr::eq(candidate.as_ref(), wrapper))
        }) {
            return None;
        }
        self.metadataForWrapper(&decorator.KEY, wrapper, methodKey)
    }
    fn metadataForWrapper(
        &self,
        key: &str,
        wrapper: &InstanceWrapper,
        methodKey: Option<&str>,
    ) -> Option<MetadataValue> {
        if wrapper.isDetached() {
            return None;
        }
        // The reflector already performs class/method inheritance and enforces
        // registry ownership. Do not bypass its decision via a token fallback.
        self.reflector.getForWrapper(key, wrapper, methodKey)
    }
    fn getModules(&self, options: &DiscoveryOptions) -> Vec<Arc<Module>> {
        if let DiscoveryOptions::Include(filter) = options {
            return self.includeWhitelisted(&filter.include);
        }
        self.modulesContainer
            .upgrade()
            .map_or_else(Vec::new, |m| m.values())
    }
    fn includeWhitelisted(&self, include: &[InjectionToken]) -> Vec<Arc<Module>> {
        self.modulesContainer.upgrade().map_or_else(Vec::new, |m| {
            m.values()
                .into_iter()
                .filter(|m| include.contains(m.metatype()))
                .collect()
        })
    }
}
