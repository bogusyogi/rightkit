use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use ggml_sys as sys;

use super::paths::ModelPaths;
use crate::Qwen3TtsError;

pub struct GgufFile {
    ctx: NonNull<sys::gguf_context>,
    meta_ctx: Option<NonNull<sys::ggml_context>>,
    path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct GgufTensorInfo {
    pub name: String,
    pub ty: sys::ggml_type,
    pub dims: Vec<usize>,
    pub offset: usize,
    pub size: usize,
}

impl GgufFile {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Qwen3TtsError> {
        let path = path.as_ref().to_path_buf();
        let path_str = path.to_str().ok_or(Qwen3TtsError::InvalidPath)?;
        let path_c = CString::new(path_str)?;

        let mut meta_ctx = std::ptr::null_mut();
        let params = sys::gguf_init_params {
            no_alloc: true,
            ctx: &mut meta_ctx,
        };

        let ctx = unsafe { sys::gguf_init_from_file(path_c.as_ptr(), params) };
        let ctx = NonNull::new(ctx).ok_or_else(|| Qwen3TtsError::InvalidGguf(path.clone()))?;

        Ok(Self {
            ctx,
            meta_ctx: NonNull::new(meta_ctx),
            path,
        })
    }

    #[must_use]
    pub fn ctx_ptr(&self) -> *mut sys::gguf_context {
        self.ctx.as_ptr()
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn meta_ctx_ptr(&self) -> Option<*mut sys::ggml_context> {
        self.meta_ctx.map(NonNull::as_ptr)
    }

    #[must_use]
    pub fn n_tensors(&self) -> i64 {
        unsafe { sys::gguf_get_n_tensors(self.ctx.as_ptr()) }
    }

    #[must_use]
    pub fn data_offset(&self) -> usize {
        unsafe { sys::gguf_get_data_offset(self.ctx.as_ptr()) }
    }

    #[must_use]
    pub fn key_index(&self, key: &str) -> Option<i64> {
        let key = CString::new(key).ok()?;
        let idx = unsafe { sys::gguf_find_key(self.ctx.as_ptr(), key.as_ptr()) };
        (idx >= 0).then_some(idx)
    }

    /// The key's index, only when the file stores it with `kv_type`: ggml aborts the process on a
    /// read of any other type.
    fn typed_key_index(&self, key: &str, kv_type: sys::gguf_type) -> Option<i64> {
        self.key_index(key)
            .filter(|&idx| unsafe { sys::gguf_get_kv_type(self.ctx.as_ptr(), idx) } == kv_type)
    }

    /// `default` when the key is missing or is not a u32.
    #[must_use]
    pub fn get_u32(&self, key: &str, default: u32) -> u32 {
        self.typed_key_index(key, sys::gguf_type_GGUF_TYPE_UINT32)
            .map(|idx| unsafe { sys::gguf_get_val_u32(self.ctx.as_ptr(), idx) })
            .unwrap_or(default)
    }

    /// `default` when the key is missing or is not an f32.
    #[must_use]
    pub fn get_f32(&self, key: &str, default: f32) -> f32 {
        self.typed_key_index(key, sys::gguf_type_GGUF_TYPE_FLOAT32)
            .map(|idx| unsafe { sys::gguf_get_val_f32(self.ctx.as_ptr(), idx) })
            .unwrap_or(default)
    }

    #[must_use]
    pub fn get_str(&self, key: &str) -> Option<String> {
        let idx = self.key_index(key)?;
        if unsafe { sys::gguf_get_kv_type(self.ctx.as_ptr(), idx) }
            != sys::gguf_type_GGUF_TYPE_STRING
        {
            return None;
        }
        let value = unsafe { sys::gguf_get_val_str(self.ctx.as_ptr(), idx) };
        if value.is_null() {
            return None;
        }
        Some(
            unsafe { CStr::from_ptr(value) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    #[must_use]
    pub fn get_arr_str(&self, key: &str) -> Option<Vec<String>> {
        let idx = self.typed_key_index(key, sys::gguf_type_GGUF_TYPE_ARRAY)?;
        if unsafe { sys::gguf_get_arr_type(self.ctx.as_ptr(), idx) }
            != sys::gguf_type_GGUF_TYPE_STRING
        {
            return None;
        }
        let n = unsafe { sys::gguf_get_arr_n(self.ctx.as_ptr(), idx) };
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let s = unsafe { sys::gguf_get_arr_str(self.ctx.as_ptr(), idx, i) };
            if s.is_null() {
                continue;
            }
            out.push(unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned());
        }
        Some(out)
    }

    pub fn tensor_info(&self, name: &str) -> Result<GgufTensorInfo, Qwen3TtsError> {
        let meta_ctx = self
            .meta_ctx_ptr()
            .ok_or_else(|| Qwen3TtsError::InvalidGguf(self.path.clone()))?;
        let name_c = CString::new(name)?;
        let tensor = unsafe { sys::ggml_get_tensor(meta_ctx, name_c.as_ptr()) };
        let tensor =
            NonNull::new(tensor).ok_or_else(|| Qwen3TtsError::MissingTensor(name.into()))?;

        let idx = self
            .tensor_index(name)
            .ok_or_else(|| Qwen3TtsError::MissingTensor(name.into()))?;
        let n_dims = unsafe { sys::ggml_n_dims(tensor.as_ptr()) } as usize;
        let dims = (0..n_dims)
            .map(|dim| unsafe { (*tensor.as_ptr()).ne[dim] as usize })
            .collect::<Vec<_>>();

        Ok(GgufTensorInfo {
            name: name.into(),
            ty: unsafe { sys::gguf_get_tensor_type(self.ctx.as_ptr(), idx) },
            dims,
            offset: unsafe { sys::gguf_get_tensor_offset(self.ctx.as_ptr(), idx) },
            size: unsafe { sys::gguf_get_tensor_size(self.ctx.as_ptr(), idx) },
        })
    }

    pub fn read_tensor_f32(&self, name: &str) -> Result<(GgufTensorInfo, Vec<f32>), Qwen3TtsError> {
        let info = self.tensor_info(name)?;
        let raw = self.read_tensor_bytes_by_info(&info)?;

        let element_count = info
            .dims
            .iter()
            .copied()
            .try_fold(1usize, |acc, dim| acc.checked_mul(dim))
            .ok_or_else(|| Qwen3TtsError::InvalidTensor(name.into()))?;

        let data = match info.ty {
            sys::ggml_type_GGML_TYPE_F32 => {
                if info.size != element_count * std::mem::size_of::<f32>() {
                    return Err(Qwen3TtsError::InvalidTensor(name.into()));
                }
                raw.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|bytes| f32::from_le_bytes(*bytes))
                    .collect()
            }
            sys::ggml_type_GGML_TYPE_F16 => {
                if info.size != element_count * std::mem::size_of::<sys::ggml_fp16_t>() {
                    return Err(Qwen3TtsError::InvalidTensor(name.into()));
                }
                let mut out = Vec::with_capacity(element_count);
                for bytes in raw.as_chunks::<2>().0 {
                    let value = u16::from_le_bytes(*bytes);
                    out.push(unsafe { sys::ggml_fp16_to_fp32(value) });
                }
                out
            }
            _ => return Err(Qwen3TtsError::UnsupportedTensorType(name.into())),
        };

        Ok((info, data))
    }

    pub fn read_tensor_bytes(
        &self,
        name: &str,
    ) -> Result<(GgufTensorInfo, Vec<u8>), Qwen3TtsError> {
        let info = self.tensor_info(name)?;
        let raw = self.read_tensor_bytes_by_info(&info)?;
        Ok((info, raw))
    }

    fn tensor_index(&self, name: &str) -> Option<i64> {
        for idx in 0..self.n_tensors() {
            let tensor_name = unsafe { sys::gguf_get_tensor_name(self.ctx.as_ptr(), idx) };
            if tensor_name.is_null() {
                continue;
            }
            if unsafe { CStr::from_ptr(tensor_name) }.to_string_lossy() == name {
                return Some(idx);
            }
        }
        None
    }

    fn read_tensor_bytes_by_info(&self, info: &GgufTensorInfo) -> Result<Vec<u8>, Qwen3TtsError> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start((self.data_offset() + info.offset) as u64))?;
        let mut raw = vec![0u8; info.size];
        file.read_exact(&mut raw)?;
        Ok(raw)
    }
}

impl Drop for GgufFile {
    fn drop(&mut self) {
        unsafe {
            sys::gguf_free(self.ctx.as_ptr());
            if let Some(meta_ctx) = self.meta_ctx {
                sys::ggml_free(meta_ctx.as_ptr());
            }
        }
    }
}

/// Validate that required model artifacts exist and the main checkpoint parses as GGUF.
pub fn load_and_validate(paths: &ModelPaths) -> Result<(), Qwen3TtsError> {
    if !paths.main_gguf.is_file() {
        return Err(Qwen3TtsError::ModelFile(paths.main_gguf.clone()));
    }
    if !paths.vocoder_onnx.is_file() {
        return Err(Qwen3TtsError::ModelFile(paths.vocoder_onnx.clone()));
    }
    validate_gguf_file(&paths.main_gguf)?;
    Ok(())
}

fn validate_gguf_file(path: &Path) -> Result<(), Qwen3TtsError> {
    GgufFile::open(path).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixture::TestGguf;

    #[test]
    fn a_wrongly_typed_key_is_not_read() {
        let fixture = TestGguf::write(&[("number", 7)], &[("text", "seven")], &[]);
        let file = GgufFile::open(&fixture.0).unwrap();
        assert_eq!(file.get_u32("number", 1), 7);
        assert_eq!(file.get_u32("text", 1), 1);
        assert_eq!(file.get_f32("number", 1.5), 1.5);
        assert_eq!(file.get_f32("text", 1.5), 1.5);
        assert_eq!(file.get_arr_str("number"), None);
        assert_eq!(file.get_arr_str("text"), None);
    }
}
