use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveDirectInferenceConnection {
    pub(super) name: String,
    pub(super) protocol: crate::inference_runtime::InferenceProtocol,
    pub(super) normalized_base_url: String,
    pub(super) auth_kind: crate::inference_runtime::DirectAuthKind,
    pub(super) auth_header_name: Option<String>,
    #[serde(default)]
    pub(super) public_headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub(super) manual_model_ids: Vec<String>,
    #[serde(default)]
    pub(super) trust_private_network: bool,
}
