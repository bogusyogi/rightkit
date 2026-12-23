use super::params::{req_str, str_of, Params};
use super::Product;
use std::path::{Component, Path, PathBuf};

fn env_path(name: &str) -> Result<PathBuf, String> {
    rightkit_env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| format!("{name} is not set to an absolute path"))
}

pub fn user_home() -> Result<PathBuf, String> {
    env_path(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}

pub fn system32(name: &str) -> Result<PathBuf, String> {
    Ok(env_path("SystemRoot")?.join("System32").join(name))
}

pub fn expand(text: &str) -> Result<PathBuf, String> {
    if text == "~" {
        return user_home();
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        return Ok(user_home()?.join(rest));
    }
    Ok(PathBuf::from(text))
}

pub fn under(base: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    // `\` is a separator only on Windows; a journey's path is refused alike on every system.
    let escapes = relative.starts_with('\\')
        || relative.split(['/', '\\']).any(|part| part == "..")
        || rel
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir));
    if escapes {
        return Err(format!("`{relative}` must be a relative path with no `..`"));
    }
    Ok(base.join(rel))
}

impl Product {
    pub fn install_dir(&self) -> Result<PathBuf, String> {
        if cfg!(windows) {
            Ok(env_path("LOCALAPPDATA")?.join("Programs").join(self.name))
        } else {
            Ok(PathBuf::from(format!("/Applications/{}.app", self.name)))
        }
    }

    pub fn helpers_dir(&self) -> Result<PathBuf, String> {
        let install = self.install_dir()?;
        if cfg!(windows) {
            Ok(install.join("Helpers"))
        } else {
            Ok(install.join("Contents").join("Helpers"))
        }
    }

    pub fn helper(&self, name: &str) -> Result<PathBuf, String> {
        let file = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        };
        let path = self.helpers_dir()?.join(file);
        if path.is_file() {
            Ok(path)
        } else {
            Err(format!("the installed helper is not at {}", path.display()))
        }
    }

    pub fn data_home(&self) -> Result<PathBuf, String> {
        if cfg!(windows) {
            Ok(env_path("LOCALAPPDATA")?.join(self.vendor).join(self.name))
        } else {
            Ok(user_home()?
                .join("Library")
                .join("Application Support")
                .join(self.vendor)
                .join(self.name))
        }
    }

    fn installed(&self, name: &str) -> Result<PathBuf, String> {
        if name.ends_with(".app") {
            if cfg!(windows) {
                return Err(format!("{name} is a macOS bundle"));
            }
            let parent = self
                .install_dir()?
                .parent()
                .map(Path::to_path_buf)
                .ok_or_else(|| "the install folder has no parent".to_string())?;
            return Ok(parent.join(name));
        }
        let file = if cfg!(windows) && !name.contains('.') {
            format!("{name}.exe")
        } else {
            name.to_string()
        };
        [self.helpers_dir()?, self.install_dir()?]
            .into_iter()
            .map(|dir| dir.join(&file))
            .find(|path| path.exists())
            .ok_or_else(|| format!("`installed:{name}` is not in the install folders"))
    }

    pub fn root_dir(&self, name: &str) -> Result<PathBuf, String> {
        match name {
            "install" => self.install_dir(),
            root if root == self.data_root => self.data_home(),
            other => Err(format!(
                "`root` must be {} or install, got `{other}`",
                self.data_root
            )),
        }
    }

    pub fn resolve(&self, p: &Params) -> Result<PathBuf, String> {
        let path = req_str(p, "path")?;
        if let Some(root) = str_of(p, "root") {
            return under(&self.root_dir(root)?, path);
        }
        match path.strip_prefix("installed:") {
            Some(name) => self.installed(name),
            None => expand(path),
        }
    }
}
