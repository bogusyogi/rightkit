//! A published method table: who may call each method, under which scope, and whether it is served.
//! The table is the host's; this is its record type, its build-time soundness check and its JSON form.
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exposure {
    HumanOnly,
    ModelTool,
    Internal,
}

impl Exposure {
    pub const fn word(self) -> &'static str {
        match self {
            Exposure::HumanOnly => "human-only",
            Exposure::ModelTool => "model-tool",
            Exposure::Internal => "internal",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MethodSpec {
    pub name: &'static str,
    pub domain: &'static str,
    pub exposure: Exposure,
    pub scope: Option<&'static str>,
    pub changes: bool,
    pub switch: Option<&'static str>,
    pub served: bool,
}

impl MethodSpec {
    /// Behind the named switch.
    pub const fn off(mut self, switch: &'static str) -> MethodSpec {
        self.switch = Some(switch);
        self
    }

    pub const fn live(mut self) -> MethodSpec {
        self.served = true;
        self
    }

    pub const fn writes(mut self) -> MethodSpec {
        self.changes = true;
        self
    }
}

const fn plain(name: &'static str, domain: &'static str, exposure: Exposure) -> MethodSpec {
    MethodSpec {
        name,
        domain,
        exposure,
        scope: None,
        changes: false,
        switch: None,
        served: false,
    }
}

pub const fn human(name: &'static str, domain: &'static str) -> MethodSpec {
    plain(name, domain, Exposure::HumanOnly)
}

pub const fn internal(name: &'static str, domain: &'static str) -> MethodSpec {
    plain(name, domain, Exposure::Internal)
}

pub const fn model(name: &'static str, domain: &'static str, scope: &'static str) -> MethodSpec {
    let mut spec = plain(name, domain, Exposure::ModelTool);
    spec.scope = Some(scope);
    spec
}

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut index = 0;
    while index < a.len() {
        if a[index] != b[index] {
            return false;
        }
        index += 1;
    }
    true
}

const fn listed(list: &[&str], word: &str) -> bool {
    let mut index = 0;
    while index < list.len() {
        if same(list[index], word) {
            return true;
        }
        index += 1;
    }
    false
}

/// Every domain is listed, names are unique, only model tools carry a scope (and every one does),
/// and no method of a `never_model` domain is a model tool.
pub const fn methods_are_sound(
    table: &[MethodSpec],
    domains: &[&str],
    never_model: &[&str],
) -> bool {
    let mut index = 0;
    while index < table.len() {
        let spec = &table[index];
        if !listed(domains, spec.domain) {
            return false;
        }
        let scoped = spec.scope.is_some();
        match spec.exposure {
            Exposure::ModelTool => {
                if !scoped {
                    return false;
                }
            }
            Exposure::HumanOnly | Exposure::Internal => {
                if scoped {
                    return false;
                }
            }
        }
        if matches!(spec.exposure, Exposure::ModelTool) && listed(never_model, spec.domain) {
            return false;
        }
        let mut other = index + 1;
        while other < table.len() {
            if same(table[other].name, spec.name) {
                return false;
            }
            other += 1;
        }
        index += 1;
    }
    true
}

pub fn method_spec(table: &'static [MethodSpec], name: &str) -> Option<&'static MethodSpec> {
    table.iter().find(|spec| spec.name == name)
}

/// The scope a model tool is called under; `None` for anything that is not a model tool.
pub fn gateway_scope(table: &'static [MethodSpec], name: &str) -> Option<&'static str> {
    method_spec(table, name)
        .filter(|spec| spec.exposure == Exposure::ModelTool)
        .and_then(|spec| spec.scope)
}

pub fn method_table(
    contract: &str,
    revision: u32,
    domains: &[&str],
    table: &[MethodSpec],
) -> Value {
    let methods: Vec<Value> = table
        .iter()
        .map(|spec| {
            json!({
                "name": spec.name,
                "domain": spec.domain,
                "exposure": spec.exposure.word(),
                "scope": spec.scope,
                "changes": spec.changes,
                "switch": spec.switch,
                "served": spec.served,
            })
        })
        .collect();
    json!({
        "contract": contract,
        "revision": revision,
        "domains": domains,
        "exposures": [
            Exposure::HumanOnly.word(),
            Exposure::ModelTool.word(),
            Exposure::Internal.word(),
        ],
        "methods": methods,
    })
}
