// Copyright 2020-2023 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use objc2_foundation::NSObject;
use std::ffi::{CString, c_char};

use crate::{Error, proxy::ProxyEndpoint};

pub type NwEndpoint = *mut NSObject;
pub type NwProtocolOptions = *mut NSObject;
pub type NwProxyConfig = *mut NSObject;

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
  fn nw_endpoint_create_host(host: *const c_char, port: *const c_char) -> NwEndpoint;
  pub fn nw_proxy_config_create_socksv5(proxy_endpoint: NwEndpoint) -> NwProxyConfig;
  pub fn nw_proxy_config_create_http_connect(
    proxy_endpoint: NwEndpoint,
    proxy_tls_options: NwProtocolOptions,
  ) -> NwProxyConfig;
}

impl TryFrom<ProxyEndpoint> for NwEndpoint {
  type Error = Error;
  fn try_from(endpoint: ProxyEndpoint) -> Result<Self, Error> {
    unsafe {
      let endpoint_host =
        CString::new(endpoint.host).map_err(|_| Error::ProxyEndpointCreationFailed)?;
      let endpoint_port =
        CString::new(endpoint.port).map_err(|_| Error::ProxyEndpointCreationFailed)?;
      let endpoint = nw_endpoint_create_host(endpoint_host.as_ptr(), endpoint_port.as_ptr());

      if endpoint.is_null() {
        Err(Error::ProxyEndpointCreationFailed)
      } else {
        Ok(endpoint)
      }
    }
  }
}
