use rightkit_onnx::ort;
use crate::config::ModelConfig;
use crate::error::{Error, Result};
use crate::execution::ModelConfig as ExecutionConfig;
use ndarray::Array2;
use rightkit_onnx::ort::session::Session;
use std::path::Path;

pub struct ParakeetModel {
    session: Session,
    config: ModelConfig,
}

/// The built-in constants, refused when a `config.json` beside the model names other
/// values. A missing file or key keeps the built-in values.
fn checked_ctc_config(model_path: &Path) -> Result<ModelConfig> {
    let config = ModelConfig::default();
    let Some(path) = model_path.parent().map(|dir| dir.join("config.json")) else {
        return Ok(config);
    };
    if !path.is_file() {
        return Ok(config);
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| Error::Config(format!("read {}: {e}", path.display())))?;
    let json: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| Error::Config(format!("parse {}: {e}", path.display())))?;
    for (key, expected) in [
        ("vocab_size", config.vocab_size),
        ("pad_token_id", config.pad_token_id),
    ] {
        if let Some(found) = json.get(key).and_then(serde_json::Value::as_u64) {
            if found != expected as u64 {
                return Err(Error::Config(format!(
                    "{key} is {found} in {} but this CTC loader expects {expected}",
                    path.display()
                )));
            }
        }
    }
    Ok(config)
}

impl ParakeetModel {
    pub fn from_pretrained<P: AsRef<Path>>(model_path: P) -> Result<Self> {
        Self::from_pretrained_with_config(model_path, ExecutionConfig::default())
    }

    pub fn from_pretrained_with_config<P: AsRef<Path>>(
        model_path: P,
        exec_config: ExecutionConfig,
    ) -> Result<Self> {
        let model_path = model_path.as_ref();

        // Built-in constants are for Parakeet-CTC-0.6b; a config.json beside the model must agree.
        let config = checked_ctc_config(model_path)?;

        let builder = Session::builder(crate::error::onnx_environment()?)?;
        let mut builder = exec_config.apply_to_session_builder(builder)?;
        let session = builder.commit_from_file(model_path)?;

        Ok(Self { session, config })
    }
    pub fn forward(&mut self, features: Array2<f32>) -> Result<Array2<f32>> {
        let batch_size = 1;
        let time_steps = features.shape()[0];
        let feature_size = features.shape()[1];

        let input = features
            .to_shape((batch_size, time_steps, feature_size))
            .map_err(|e| Error::Model(format!("Failed to reshape input: {e}")))?
            .to_owned();

        use ndarray::Array2;
        let attention_mask = Array2::<i64>::ones((batch_size, time_steps));

        let input_value = ort::value::Value::from_array(input)?;
        let attention_mask_value = ort::value::Value::from_array(attention_mask)?;

        let outputs = self.session.run(ort::inputs!(
            "input_features" => input_value,
            "attention_mask" => attention_mask_value
        ))?;

        let logits_value = &outputs["logits"];
        let (shape, data) = logits_value
            .try_extract_tensor::<f32>()
            .map_err(|e| Error::Model(format!("Failed to extract logits: {e}")))?;

        let shape_dims = shape.as_ref();
        if shape_dims.len() != 3 {
            return Err(Error::Model(format!(
                "Expected 3D logits, got shape: {shape_dims:?}"
            )));
        }

        let batch_size = shape_dims[0] as usize;
        let time_steps_out = shape_dims[1] as usize;
        let vocab_size = shape_dims[2] as usize;

        if batch_size != 1 {
            return Err(Error::Model(format!(
                "Expected batch size 1, got {batch_size}"
            )));
        }

        let logits_2d = Array2::from_shape_vec((time_steps_out, vocab_size), data.to_vec())
            .map_err(|e| Error::Model(format!("Failed to create array: {e}")))?;

        Ok(logits_2d)
    }

    pub fn config(&self) -> &ModelConfig {
        &self.config
    }

    pub fn vocab_size(&self) -> usize {
        self.config.vocab_size
    }

    pub fn pad_token_id(&self) -> usize {
        self.config.pad_token_id
    }
}
