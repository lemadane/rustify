use crate::hooks::{AppHook, ErrorHandler, ErrorObserver, RequestHook, SendHook};
use crate::{ApplicationHook, ErrorHook, Hook};
use http::Extensions;
use std::{
    any::{TypeId, type_name},
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

/// Resolved immutable state layers. Child values shadow ancestors without copying services.
#[derive(Debug)]
pub(crate) struct State {
    pub layers: Vec<Arc<Extensions>>,
}
impl State {
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<&T> {
        self.layers.iter().rev().find_map(|layer| layer.get::<T>())
    }
}

#[derive(Clone)]
pub(crate) struct Scope {
    pub parent: Option<usize>,
    pub name: String,
    pub prefix: String,
    pub dependencies: Vec<String>,
    pub state: Arc<Extensions>,
    pub service_names: BTreeMap<String, ()>,
    pub services: HashSet<TypeId>,
    pub required: BTreeMap<String, TypeId>,
    pub hooks: BTreeMap<Hook, Vec<RequestHook>>,
    pub on_send: Vec<SendHook>,
    pub transport: Vec<crate::transport::Observer>,
    pub observers: BTreeMap<ErrorHook, Vec<ErrorObserver>>,
    pub application_hooks: BTreeMap<ApplicationHook, Vec<AppHook>>,
    pub error_handler: Option<ErrorHandler>,
}
impl Scope {
    pub fn new(
        parent: Option<usize>,
        name: String,
        prefix: String,
        dependencies: Vec<String>,
    ) -> Self {
        Self {
            parent,
            name,
            prefix,
            dependencies,
            state: Arc::new(Extensions::new()),
            service_names: BTreeMap::new(),
            services: HashSet::new(),
            required: BTreeMap::new(),
            hooks: BTreeMap::new(),
            on_send: Vec::new(),
            transport: Vec::new(),
            observers: BTreeMap::new(),
            application_hooks: BTreeMap::new(),
            error_handler: None,
        }
    }
    pub fn decorate<T: Clone + Send + Sync + 'static>(&mut self, value: T) {
        Arc::make_mut(&mut self.state).insert(value);
        self.service_names.insert(type_name::<T>().into(), ());
        self.services.insert(TypeId::of::<T>());
    }
    pub fn require<T: Send + Sync + 'static>(&mut self) {
        self.required
            .insert(type_name::<T>().into(), TypeId::of::<T>());
    }
}
