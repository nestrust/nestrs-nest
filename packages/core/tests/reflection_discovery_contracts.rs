//! Native source contracts for upstream discovery, metadata and reflection.
//! These cases are delivered for local regression; not executed in this pass.
use nest_core::discovery::{
    DiscoveryModule, DiscoveryService,
    discoverable_meta_host_collection::DiscoverableMetaHostCollection as Collection,
    discovery_service::{DiscoveryOptions, FilterByInclude, FilterByMetadataKey},
};
use nest_core::helpers::class_ref_registry::{registerClassRef, registerParent};
use nest_core::injector::{
    container::NestContainer,
    instance_wrapper::{InjectionToken, Instance, NativeConstructor, Provider, Scope},
    module::ProviderRegistration,
};
use nest_core::interfaces::{
    ModuleDefinition, ModuleMetadata, NativeProvider,
    module_definition_interface::NativeMetadataEntry,
};
use nest_core::services::{CreateDecoratorOptions, MetadataTarget, MetadataValue as V, Reflector};
use nest_core::{NestFactory, NestFactoryOptions};
use std::{any::TypeId, collections::BTreeMap, sync::Arc};

fn entry(key: &str, method: Option<&str>, value: V) -> NativeMetadataEntry {
    NativeMetadataEntry {
        key: key.into(),
        method: method.map(str::to_owned),
        value,
    }
}
fn class<T: Default + Send + Sync + 'static>(name: &str) -> NativeProvider {
    NativeProvider::new(ProviderRegistration::class::<T>(name, Scope::DEFAULT, None))
        .with_constructor(NativeConstructor::sync(vec![], |_| {
            Ok(Arc::new(T::default()) as Instance)
        }))
}
fn opts(key: &str) -> DiscoveryOptions {
    DiscoveryOptions::Metadata(FilterByMetadataKey {
        metadataKey: key.into(),
    })
}
fn string(value: &str) -> V {
    V::String(value.into())
}
fn object(entries: &[(&str, V)]) -> V {
    V::Object(
        entries
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect(),
    )
}

#[test]
fn reflector_decorator_keys_transform_and_falsy_values() {
    struct A;
    struct B;
    let r = Reflector::new();
    let a = MetadataTarget::class::<A>();
    let b = MetadataTarget::class::<B>();
    let d = Reflector::createDecorator(Default::default());
    let other = Reflector::createDecorator(Default::default());
    assert_ne!(d.KEY, other.KEY);
    let custom = Reflector::createDecorator(CreateDecoratorOptions {
        key: Some("custom".into()),
        transform: None,
    });
    assert_eq!(custom.KEY, "custom");
    for value in [V::Null, V::Number(0.0), string(""), V::Bool(false)] {
        custom.apply(&r, a.clone(), Some(value.clone()));
        assert_eq!(r.get(&custom, &a), Some(value.clone()));
        assert_eq!(r.get("custom", &a), Some(value));
    }
    d.apply(&r, a.clone(), None);
    assert_eq!(r.get(&d, &a), Some(V::Object(BTreeMap::new())));
    let transformed = Reflector::createDecorator(CreateDecoratorOptions {
        key: None,
        transform: Some(Arc::new(|value| match value {
            V::Array(values) => V::Number(values.len() as f64),
            _ => V::Null,
        })),
    });
    transformed.apply(
        &r,
        a.clone(),
        Some(V::Array(vec![V::Null, V::Null, V::Null])),
    );
    assert_eq!(r.get(&transformed, &a), Some(V::Number(3.0)));
    transformed.apply(&r, b.clone(), Some(string("ignored")));
    assert_eq!(r.get(&transformed, &b), Some(V::Null));
}

#[test]
fn reflector_all_merge_and_override_cover_mixed_shapes() {
    struct A;
    struct B;
    struct C;
    let r = Reflector::new();
    let a = MetadataTarget::class::<A>();
    let b = MetadataTarget::class::<B>();
    let c = MetadataTarget::class::<C>();
    let targets = [a.clone(), b.clone()];
    let d = Reflector::createDecorator(Default::default());
    let key = d.KEY.as_str();
    let arr = |values: Vec<V>| V::Array(values);
    assert_eq!(r.getAll(&d, &targets), vec![None, None]);
    assert!(r.getAll(key, &[]).is_empty());
    assert_eq!(r.getAllAndMerge(key, &[]), arr(vec![]));
    assert_eq!(r.getAllAndMerge(key, &targets), arr(vec![]));
    assert_eq!(r.getAllAndOverride(key, &targets), None);
    r.set(key, b.clone(), string("b"));
    assert_eq!(r.getAll(&d, &targets), vec![None, Some(string("b"))]);
    assert_eq!(r.getAllAndOverride(&d, &targets), Some(string("b")));
    assert_eq!(r.getAllAndMerge(key, &targets), arr(vec![string("b")]));
    r.set(key, a.clone(), V::Null);
    assert_eq!(r.getAllAndOverride(key, &targets), Some(V::Null));
    for (first, second, expected) in [
        (
            arr(vec![string("a")]),
            arr(vec![string("b")]),
            arr(vec![string("a"), string("b")]),
        ),
        (
            arr(vec![V::Bool(true)]),
            arr(vec![V::Bool(true)]),
            arr(vec![V::Bool(true), V::Bool(true)]),
        ),
        (
            string("a"),
            string("b"),
            arr(vec![string("a"), string("b")]),
        ),
        (
            V::Number(42.0),
            V::Number(99.0),
            arr(vec![V::Number(42.0), V::Number(99.0)]),
        ),
        (
            string("a"),
            arr(vec![string("b"), string("c")]),
            arr(vec![string("a"), string("b"), string("c")]),
        ),
        (
            object(&[("a", V::Bool(false)), ("both", V::Bool(false))]),
            object(&[("b", V::Bool(true)), ("both", V::Bool(true))]),
            object(&[
                ("a", V::Bool(false)),
                ("b", V::Bool(true)),
                ("both", V::Bool(true)),
            ]),
        ),
        (
            object(&[("a", V::Bool(true))]),
            arr(vec![string("b")]),
            arr(vec![object(&[("a", V::Bool(true))]), string("b")]),
        ),
    ] {
        r.set(key, a.clone(), first.clone());
        r.set(key, b.clone(), second.clone());
        assert_eq!(r.getAll(key, &targets), vec![Some(first), Some(second)]);
        assert_eq!(r.getAllAndMerge(&d, &targets), expected);
    }
    for value in [arr(vec![string("single")]), object(&[("a", V::Bool(true))])] {
        r.set(key, a.clone(), value.clone());
        assert_eq!(r.getAllAndMerge(key, &[a.clone(), c.clone()]), value);
    }
}

#[tokio::test]
async fn discovery_override_uses_actual_class_and_replacement_descriptor() {
    #[derive(Default)]
    struct Root;
    #[derive(Default)]
    struct Original;
    #[derive(Default)]
    struct Replacement;
    #[derive(Default)]
    struct DecoratedReplacement;
    struct ValueReplacement;
    let container = Arc::new(NestContainer::default());
    let definition = ModuleDefinition::static_module(ModuleMetadata::new::<Root>("Root"));
    let module = container.addModule(&definition).await.unwrap().moduleRef;
    let original = DiscoveryService::createDecorator();
    let replacement = DiscoveryService::createDecorator();
    let reflector = Arc::new(Reflector::new());
    let modules = container.getModules();
    let service = DiscoveryService::new(&modules, reflector.clone());
    original.apply(
        &reflector,
        MetadataTarget::class::<Original>(),
        Some(string("old")),
    );
    let token = InjectionToken::of::<Original>();
    let register_original = || {
        container
            .addProvider(
                class::<Original>("Original").with_metadata(vec![entry(
                    "old-declared",
                    None,
                    string("old"),
                )]),
                &module.token(),
            )
            .unwrap()
    };
    register_original();
    assert_eq!(service.getProviders(opts(&original.KEY), None).len(), 1);
    assert_eq!(service.getProviders(opts("old-declared"), None).len(), 1);
    container
        .try_replace(&token, Provider::Value(Arc::new(ValueReplacement)), true)
        .unwrap();
    assert!(service.getProviders(opts(&original.KEY), None).is_empty());
    assert!(service.getProviders(opts("old-declared"), None).is_empty());
    register_original();
    container
        .try_replace(&token, class::<Replacement>("Replacement"), true)
        .unwrap();
    assert!(service.getProviders(opts(&original.KEY), None).is_empty());
    assert!(service.getProviders(opts("old-declared"), None).is_empty());
    container
        .try_replace(
            &token,
            class::<DecoratedReplacement>("DecoratedReplacement").with_metadata(vec![entry(
                &replacement.KEY,
                None,
                string("new"),
            )]),
            true,
        )
        .unwrap();
    let discovered = service.getProviders(opts(&replacement.KEY), None);
    assert_eq!(discovered.len(), 1);
    assert!(Arc::ptr_eq(
        &discovered[0],
        &module.getProviderByKey(&token).unwrap()
    ));
    assert_eq!(
        service.getMetadataByDecorator(&replacement, &discovered[0], None),
        Some(string("new"))
    );
    assert!(service.getProviders(opts(&original.KEY), None).is_empty());
    assert!(service.getProviders(opts("old-declared"), None).is_empty());
}

#[tokio::test]
async fn discovery_keeps_live_registration_identity_for_duplicate_tokens_and_collections() {
    #[derive(Default)]
    struct Root;
    #[derive(Default)]
    struct First;
    #[derive(Default)]
    struct Last;
    let container = Arc::new(NestContainer::default());
    let definition = ModuleDefinition::static_module(ModuleMetadata::new::<Root>("Root"));
    let module = container.addModule(&definition).await.unwrap().moduleRef;
    let reflector = Arc::new(Reflector::new());
    let modules = container.getModules();
    let service = DiscoveryService::new(&modules, reflector.clone());
    let token = InjectionToken::named("shared");
    let mut first = class::<First>("First").with_metadata(vec![entry("old", None, string("old"))]);
    first.registration.token = token.clone();
    first.registration.custom = true;
    container.addProvider(first, &module.token()).unwrap();
    let old = module.getProviderByKey(&token).unwrap();
    let mut last = class::<Last>("Last").with_metadata(vec![
        entry("new", None, string("new")),
        entry("provider", None, V::Bool(true)),
    ]);
    last.registration.token = token.clone();
    last.registration.custom = true;
    container
        .addProvider(last.clone(), &module.token())
        .unwrap();
    container.addProvider(last, &module.token()).unwrap();
    let mut controller =
        class::<Last>("Controller").with_metadata(vec![entry("controller", None, V::Bool(true))]);
    controller.registration.token = token.clone();
    container
        .addController(controller.clone(), &module.token())
        .unwrap();
    container
        .addController(controller, &module.token())
        .unwrap();
    assert!(service.getProviders(opts("old"), None).is_empty());
    assert!(reflector.getForWrapper("old", &old, None).is_none());
    assert_eq!(service.getProviders(opts("new"), None).len(), 1);
    assert_eq!(service.getProviders(opts("provider"), None).len(), 1);
    assert!(service.getProviders(opts("controller"), None).is_empty());
    assert_eq!(service.getControllers(opts("controller"), None).len(), 1);
    assert!(service.getControllers(opts("provider"), None).is_empty());
}

#[tokio::test]
async fn discovery_class_method_inheritance_factory_value_and_alias() {
    #[derive(Default)]
    struct Root;
    #[derive(Default)]
    struct Base;
    #[derive(Default)]
    struct Child;
    struct FactoryValue;
    struct MixinValue;
    struct MixinClass;
    #[derive(Default)]
    struct Unrelated;
    let container = Arc::new(NestContainer::default());
    let definition = ModuleDefinition::static_module(ModuleMetadata::new::<Root>("Root"));
    let module = container.addModule(&definition).await.unwrap().moduleRef;
    let modules = container.getModules();
    let r = Arc::new(Reflector::new());
    let service = DiscoveryService::new(&modules, r.clone());
    let marker = DiscoveryService::createDecorator();
    let other = DiscoveryService::createDecorator();
    let method = DiscoveryService::createDecorator();
    assert_ne!(marker.KEY, other.KEY);
    assert_ne!(other.KEY, method.KEY);
    assert_ne!(marker.KEY, method.KEY);
    registerParent(TypeId::of::<Child>(), TypeId::of::<Base>());
    registerClassRef(TypeId::of::<MixinValue>(), TypeId::of::<MixinClass>());
    for target in [
        MetadataTarget::class::<Base>(),
        MetadataTarget::class::<FactoryValue>(),
        MetadataTarget::class::<MixinClass>(),
    ] {
        marker.apply(&r, target, Some(string("class")));
    }
    other.apply(&r, MetadataTarget::class::<Child>(), None);
    method.apply(
        &r,
        MetadataTarget {
            token: InjectionToken::of::<Child>(),
            method: Some("run".into()),
        },
        Some(string("method")),
    );
    let child = class::<Child>("Child");
    container
        .addProvider(child.clone(), &module.token())
        .unwrap();
    container.addController(child, &module.token()).unwrap();
    let factory_token = InjectionToken::named("factory");
    let factory = NativeProvider::new(ProviderRegistration::custom(
        factory_token.clone(),
        "factory",
        Provider::Factory { inject: vec![] },
    ));
    container.addProvider(factory, &module.token()).unwrap();
    assert_eq!(service.getProviders(opts(&marker.KEY), None).len(), 1);
    module
        .getProviderByKey(&factory_token)
        .unwrap()
        .set_instance(Arc::new(FactoryValue));
    container
        .addProvider(
            NativeProvider::value(
                InjectionToken::named("mixin"),
                "mixin",
                Arc::new(MixinValue),
            ),
            &module.token(),
        )
        .unwrap();
    let alias = NativeProvider::new(ProviderRegistration::custom(
        InjectionToken::named("alias"),
        "alias",
        Provider::Existing(InjectionToken::of::<Child>()),
    ));
    container.addProvider(alias, &module.token()).unwrap();
    module
        .getProviderByKey(&InjectionToken::named("alias"))
        .unwrap()
        .set_instance(Arc::new(Child));
    container
        .addProvider(class::<Unrelated>("Unrelated"), &module.token())
        .unwrap();
    let providers = service.getProviders(opts(&marker.KEY), None);
    assert_eq!(providers.len(), 3);
    assert_eq!(service.getControllers(opts(&marker.KEY), None).len(), 1);
    assert_eq!(service.getProviders(opts(&other.KEY), None).len(), 1);
    assert_eq!(service.getControllers(opts(&other.KEY), None).len(), 1);
    assert!(service.getProviders(opts(&method.KEY), None).is_empty());
    let child = module
        .getProviderByKey(&InjectionToken::of::<Child>())
        .unwrap();
    assert_eq!(
        service.getMetadataByDecorator(&marker, &child, None),
        Some(string("class"))
    );
    assert_eq!(
        service.getMetadataByDecorator(&other, &child, None),
        Some(object(&[]))
    );
    assert_eq!(
        service.getMetadataByDecorator(&method, &child, Some("run")),
        Some(string("method"))
    );
    assert_eq!(
        service.getMetadataByDecorator(&method, &child, Some("missing")),
        None
    );
    assert_eq!(service.getMetadataByDecorator(&method, &child, None), None);
    assert!(!Collection::getMetaKeysByInstanceWrapper(&child).contains(&method.KEY));
    assert!(Collection::getMetaKeysByInstanceWrapper(&child).contains(&marker.KEY));
    assert!(Collection::getMetaKeysByInstanceWrapper(&child).contains(&other.KEY));
    assert_eq!(
        Collection::getProvidersByMetaKey(&modules, &marker.KEY).len(),
        3
    );
    assert_eq!(
        Collection::getControllersByMetaKey(&modules, &marker.KEY).len(),
        1
    );
}

#[tokio::test]
async fn discovery_includes_and_explicit_modules_are_live_and_filter_both_collections() {
    #[derive(Default)]
    struct A;
    #[derive(Default)]
    struct B;
    #[derive(Default)]
    struct Host;
    let container = Arc::new(NestContainer::default());
    let a = container
        .addModule(&ModuleDefinition::static_module(ModuleMetadata::new::<A>(
            "A",
        )))
        .await
        .unwrap()
        .moduleRef;
    let b = container
        .addModule(&ModuleDefinition::static_module(ModuleMetadata::new::<B>(
            "B",
        )))
        .await
        .unwrap()
        .moduleRef;
    let modules = container.getModules();
    let r = Arc::new(Reflector::new());
    let service = DiscoveryService::new(&modules, r.clone());
    let marker = DiscoveryService::createDecorator();
    marker.apply(&r, MetadataTarget::class::<Host>(), None);
    for m in [&a, &b] {
        container
            .addProvider(class::<Host>("Host"), &m.token())
            .unwrap();
        container
            .addController(class::<Host>("Host"), &m.token())
            .unwrap();
    }
    let all = DiscoveryOptions::All;
    assert_eq!(
        service
            .getProviders(all.clone(), None)
            .iter()
            .filter(|w| w.token == InjectionToken::of::<Host>())
            .count(),
        2
    );
    assert_eq!(service.getControllers(all.clone(), None).len(), 2);
    let include = DiscoveryOptions::Include(FilterByInclude {
        include: vec![InjectionToken::of::<A>()],
    });
    assert_eq!(
        service
            .getProviders(include.clone(), None)
            .iter()
            .filter(|w| w.token == InjectionToken::of::<Host>())
            .count(),
        1
    );
    assert_eq!(service.getControllers(include, None).len(), 1);
    let none = DiscoveryOptions::Include(FilterByInclude { include: vec![] });
    assert!(service.getProviders(none.clone(), None).is_empty());
    assert!(service.getControllers(none, None).is_empty());
    assert_eq!(service.getProviders(opts(&marker.KEY), None).len(), 2);
    assert_eq!(service.getControllers(opts(&marker.KEY), None).len(), 2);
    assert_eq!(
        service
            .getProviders(opts(&marker.KEY), Some(std::slice::from_ref(&b)))
            .len(),
        1
    );
    assert_eq!(
        service
            .getControllers(opts(&marker.KEY), Some(std::slice::from_ref(&b)))
            .len(),
        1
    );
    assert!(service.getProviders(opts("unknown"), None).is_empty());
    assert!(service.getControllers(opts("unknown"), None).is_empty());
    container.removeModules(std::slice::from_ref(&b));
    assert!(
        service
            .getProviders(opts(&marker.KEY), Some(std::slice::from_ref(&b)))
            .is_empty()
    );
    assert!(service.getControllers(all, Some(&[b])).is_empty());
}

#[test]
fn discovery_empty_registry_and_collection_links() {
    use nest_core::injector::modules_container::ModulesContainer;
    let modules = Arc::new(ModulesContainer::new());
    let r = Arc::new(Reflector::new());
    let service = DiscoveryService::new(&modules, r);
    assert!(service.getProviders(DiscoveryOptions::All, None).is_empty());
    assert!(
        service
            .getControllers(DiscoveryOptions::All, None)
            .is_empty()
    );
    assert!(Collection::getProvidersByMetaKey(&modules, "missing").is_empty());
    assert!(Collection::getControllersByMetaKey(&modules, "missing").is_empty());
}

#[tokio::test]
async fn bound_reflector_reads_new_descriptor_and_rejects_foreign_wrapper() {
    #[derive(Default)]
    struct Root;
    #[derive(Default)]
    struct Original;
    #[derive(Default)]
    struct Replacement;
    let mut root = ModuleMetadata::new::<Root>("Root");
    root.imports.push(DiscoveryModule::definition());
    root.providers
        .push(class::<Original>("Original").with_metadata(vec![entry("old", None, V::Bool(true))]));
    let app = NestFactory::createApplicationContext(
        &ModuleDefinition::static_module(root),
        NestFactoryOptions::default(),
    )
    .await
    .unwrap();
    let r = app
        .get(&InjectionToken::of::<Reflector>(), Default::default())
        .unwrap()
        .one()
        .unwrap()
        .downcast::<Reflector>()
        .unwrap();
    let container = app.container();
    let module = container.getModuleByKey(&app.selectedModuleKey()).unwrap();
    let token = InjectionToken::of::<Original>();
    let discovery = DiscoveryService::new(&container.getModules(), r.clone());
    let old = discovery.tryGetProviders(opts("old"), None).unwrap();
    assert_eq!(old.len(), 1);
    assert!(Arc::ptr_eq(&old[0], &module.getProviderByKey(&token).unwrap()));
    let old_target = MetadataTarget::class::<Original>();
    let new_target = MetadataTarget::class::<Replacement>();
    assert_eq!(r.get("old", &old_target), Some(V::Bool(true)));
    container
        .try_replace(
            &token,
            class::<Replacement>("Replacement").with_metadata(vec![entry(
                "new",
                None,
                V::Bool(true),
            )]),
            true,
        )
        .unwrap();
    let wrapper = module.getProviderByKey(&token).unwrap();
    assert!(discovery.tryGetProviders(opts("old"), None).unwrap().is_empty());
    let fresh = discovery.tryGetProviders(opts("new"), None).unwrap();
    assert_eq!(fresh.len(), 1);
    assert!(Arc::ptr_eq(&fresh[0], &wrapper));
    assert_eq!(r.get("old", &old_target), None);
    assert_eq!(r.get("new", &new_target), Some(V::Bool(true)));
    assert_eq!(r.getForWrapper("new", &wrapper, None), Some(V::Bool(true)));
    let foreign = Arc::new(NestContainer::default());
    let foreign_module = foreign
        .addModule(&ModuleDefinition::static_module(
            ModuleMetadata::new::<Root>("Foreign"),
        ))
        .await
        .unwrap()
        .moduleRef;
    foreign
        .addProvider(
            class::<Replacement>("Replacement").with_metadata(vec![entry(
                "new",
                None,
                V::Bool(false),
            )]),
            &foreign_module.token(),
        )
        .unwrap();
    let foreign_wrapper = foreign_module
        .getProviderByKey(&InjectionToken::of::<Replacement>())
        .unwrap();
    assert_eq!(r.getForWrapper("new", &foreign_wrapper, None), None);
    let foreign_modules = foreign.getModules();
    let foreign_discovery = DiscoveryService::new(&foreign_modules, r.clone());
    assert!(foreign_discovery.tryGetProviders(opts("new"), None).unwrap().is_empty());
    app.close(None).await.unwrap();
}

#[test]
fn optional_transform_distinguishes_undefined_from_null() {
    struct A;
    let reflector = Reflector::new();
    let target = MetadataTarget::class::<A>();
    let d = Reflector::create_decorator_with_optional_transform(
        None,
        Arc::new(|value| match value {
            None => Some(string("missing")),
            Some(V::Null) => Some(V::Null),
            Some(_) => None,
        }),
    );
    d.apply(&reflector, target.clone(), None);
    assert_eq!(reflector.get(&d, &target), Some(string("missing")));
    d.apply(&reflector, target.clone(), Some(V::Null));
    assert_eq!(reflector.get(&d, &target), Some(V::Null));
    d.apply(&reflector, target.clone(), Some(V::Bool(true)));
    assert_eq!(reflector.get(&d, &target), Some(object(&[])));
}

#[tokio::test]
async fn collection_live_index_tracks_links_replacements_and_removal() {
    #[derive(Default)]
    struct Root;
    #[derive(Default)]
    struct First;
    #[derive(Default)]
    struct Last;
    #[derive(Default)]
    struct Unlinked;
    let container = Arc::new(NestContainer::default());
    let definition = ModuleDefinition::static_module(ModuleMetadata::new::<Root>("Root"));
    let module = container.addModule(&definition).await.unwrap().moduleRef;
    let modules = container.getModules();
    let key = "r3-collection-live";
    let other = "r3-collection-other";
    let token = InjectionToken::named("link");
    let mut first = class::<First>("First");
    first.registration.token = token.clone();
    first.registration.custom = true;
    container
        .addProvider(first.clone(), &module.token())
        .unwrap();
    assert!(Collection::getProvidersByMetaKey(&modules, key).is_empty());
    Collection::addClassMetaHostLink(TypeId::of::<First>(), key);
    Collection::addClassMetaHostLink(TypeId::of::<First>(), other);
    let old = module.getProviderByKey(&token).unwrap();
    assert_eq!(Collection::getMetaKeysByInstanceWrapper(&old).len(), 2);
    assert_eq!(Collection::getProvidersByMetaKey(&modules, key).len(), 1);
    assert_eq!(Collection::getProvidersByMetaKey(&modules, other).len(), 1);
    Collection::addClassMetaHostLink(TypeId::of::<Last>(), key);
    let mut last = class::<Last>("Last");
    last.registration.token = token.clone();
    last.registration.custom = true;
    container
        .addProvider(last.clone(), &module.token())
        .unwrap();
    let current = module.getProviderByKey(&token).unwrap();
    assert!(!Arc::ptr_eq(&old, &current));
    assert_eq!(Collection::getProvidersByMetaKey(&modules, key).len(), 1);
    assert!(Arc::ptr_eq(
        &Collection::getProvidersByMetaKey(&modules, key)[0],
        &current
    ));
    assert!(Collection::getProvidersByMetaKey(&modules, other).is_empty());
    container
        .addProvider(class::<First>("First"), &module.token())
        .unwrap();
    assert_eq!(Collection::getProvidersByMetaKey(&modules, key).len(), 2);
    container
        .addController(class::<Unlinked>("Unlinked"), &module.token())
        .unwrap();
    assert!(Collection::getControllersByMetaKey(&modules, key).is_empty());
    container.addController(last, &module.token()).unwrap();
    container
        .addController(class::<First>("First"), &module.token())
        .unwrap();
    assert_eq!(Collection::getControllersByMetaKey(&modules, key).len(), 2);
    assert_eq!(
        Collection::getControllersByMetaKey(&modules, other).len(),
        1
    );
    container.removeModules(&[module]);
    assert!(Collection::getProvidersByMetaKey(&modules, key).is_empty());
    assert!(Collection::getControllersByMetaKey(&modules, key).is_empty());
}

#[test]
fn execution_context_preserves_arguments_identity_and_context_switching() {
    use nest_core::helpers::execution_context_host::{ContextArgument, ExecutionContextHost};
    let values: Vec<ContextArgument> = vec![
        Arc::new("a"),
        Arc::new("b"),
        Arc::new("c"),
        Arc::new("pattern"),
    ];
    let mut host = ExecutionContextHost::new(values.clone(), None, None);
    assert_eq!(host.getArgs().len(), values.len());
    for (actual, expected) in host.getArgs().iter().zip(&values) {
        assert!(Arc::ptr_eq(actual, expected));
    }
    assert_eq!(host.getType(), "http");
    host.setType("ws");
    assert_eq!(host.getType(), "ws");
    host.setType("");
    assert_eq!(host.getType(), "ws");
    assert!(Arc::ptr_eq(
        host.switchToWs().getPattern().unwrap(),
        &values[3]
    ));
}
