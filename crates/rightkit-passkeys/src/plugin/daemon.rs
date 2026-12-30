//! The [`Engine`] over a verified `rightkit-daemon` connection to the signing service: one connection, one call at a
//! time, reconnected on demand. The app says which service that is and which program may answer for it.

#![forbid(unsafe_code)]

use std::sync::Mutex;
use std::time::Duration;

use rightkit_daemon::{Client, ClientConfig, ConnectError, HostExpectation, Suite};
use serde_json::Value;

use super::engine::{classify, Engine, EngineFailure, Methods, ALL_METHOD, UNLOCK_METHOD};

/// Which signing service to talk to. All values are the app's.
pub struct DaemonEngineOptions {
    /// The daemon service name of the endpoint.
    pub service: String,
    /// The `hello` app label this caller connects as.
    pub app: String,
    /// The file name, without the platform's executable suffix, of the program installed beside this one that hosts
    /// the service.
    pub program: String,
    /// The only methods that are ever sent. With [`Methods::VAULT`] the vault engine's unlock and list-all
    /// ([`UNLOCK_METHOD`], [`ALL_METHOD`]) are sent as well.
    pub methods: Methods,
    pub suite: Suite,
    /// Bound on connecting and on each call.
    pub deadline: Duration,
}

pub struct DaemonEngine {
    config: ClientConfig,
    expect: HostExpectation,
    methods: Methods,
    client: Mutex<Option<Client>>,
}

/// The least time an unlock is given: it waits for the person.
const UNLOCK_DEADLINE: Duration = Duration::from_secs(120);

impl DaemonEngine {
    fn sends(&self, method: &str) -> bool {
        self.methods.all().contains(&method)
            || (self.methods.all() == Methods::VAULT.all()
                && (method == UNLOCK_METHOD || method == ALL_METHOD))
    }
}

impl DaemonEngine {
    /// Nothing connects until the first call. The host must be [`DaemonEngineOptions::program`] installed beside this
    /// executable: the OS identifies it before any byte is sent. The environment cannot move the endpoint.
    pub fn new(options: DaemonEngineOptions) -> Result<Self, EngineFailure> {
        let file = format!("{}{}", options.program, std::env::consts::EXE_SUFFIX);
        let expect =
            HostExpectation::sibling_executable(file).map_err(|_| EngineFailure::HostIdentity)?;
        let config = ClientConfig::new(options.service, options.app)
            .deadline(Some(options.deadline))
            .ignore_env_overrides(true)
            .suite(options.suite);
        Ok(DaemonEngine {
            config,
            expect,
            methods: options.methods,
            client: Mutex::new(None),
        })
    }
}

impl Engine for DaemonEngine {
    fn call(&self, method: &str, params: Value) -> Result<Value, EngineFailure> {
        if !self.sends(method) {
            return Err(EngineFailure::Refused);
        }
        if method == UNLOCK_METHOD {
            // A connection of its own, so only this call waits that long.
            let config = self.config.clone().deadline(Some(UNLOCK_DEADLINE));
            let client = match Client::connect_expecting(&config, &self.expect) {
                Ok(client) => client,
                Err(ConnectError::Service(error)) => return Err(classify(&error.code)),
                Err(_) => return Err(EngineFailure::HostIdentity),
            };
            return client.call(method, params).map_err(|e| classify(&e.code));
        }
        let mut slot = self.client.lock().unwrap_or_else(|e| e.into_inner());
        let live = slot.as_ref().is_some_and(|client| !client.is_closed());
        if !live {
            *slot = None;
            match Client::connect_expecting(&self.config, &self.expect) {
                Ok(client) => *slot = Some(client),
                Err(ConnectError::Service(error)) => return Err(classify(&error.code)),
                // Something answered and it was the wrong program: never reported as "unavailable".
                Err(_) => return Err(EngineFailure::HostIdentity),
            }
        }
        match slot.as_ref() {
            Some(client) => client.call(method, params).map_err(|e| classify(&e.code)),
            None => Err(EngineFailure::Unavailable),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const METHODS: Methods = Methods {
        status: "status",
        list: "list",
        create: "create",
        get: "get",
    };

    fn engine(program: &str) -> Result<DaemonEngine, EngineFailure> {
        DaemonEngine::new(DaemonEngineOptions {
            service: "synthetic-passkey".to_string(),
            app: "synthetic-app".to_string(),
            program: program.to_string(),
            methods: METHODS,
            suite: Suite::per_run_temp("passkeys").map_err(|_| EngineFailure::Unavailable)?,
            deadline: Duration::from_secs(5),
        })
    }

    #[test]
    fn only_the_named_methods_reach_the_service() -> Result<(), EngineFailure> {
        let engine = engine("synthetic-engine")?;
        assert_eq!(
            engine.call("reveal", json!({})),
            Err(EngineFailure::Refused)
        );
        // A named method gets as far as connecting, and finds no service.
        assert_eq!(
            engine.call("status", json!({})),
            Err(EngineFailure::Unavailable)
        );
        Ok(())
    }

    #[test]
    fn the_host_program_is_a_bare_file_name() {
        assert!(engine("synthetic-engine").is_ok());
        assert_eq!(
            engine("elsewhere/synthetic-engine").err(),
            Some(EngineFailure::HostIdentity)
        );
    }
}
