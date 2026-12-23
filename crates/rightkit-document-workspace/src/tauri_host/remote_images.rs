//! Remote images in Markdown: the grants, address policy, caps and fetch are
//! `crate::remote_images`; only the main webview may ask.
use super::path_broker::PathBroker;
use crate::remote_images::{RemoteImage, RemoteImages};
use tauri::{State, Webview};

const NOT_MAIN: &str = "Image permission requires the active Markdown document";

#[derive(Default)]
pub struct MarkdownRemoteImages(RemoteImages);

impl MarkdownRemoteImages {
    pub fn revoke_closed_document(&self, broker: &PathBroker) {
        self.0.revoke_closed_document(broker);
    }
}

#[tauri::command]
pub fn set_markdown_image_origin(
    document_path: String,
    session: String,
    origin: Option<String>,
    allowed: bool,
    webview: Webview,
    broker: State<'_, PathBroker>,
    images: State<'_, MarkdownRemoteImages>,
) -> Result<(), String> {
    if webview.label() != "main" {
        return Err(NOT_MAIN.into());
    }
    images
        .0
        .set_origin(broker.inner(), document_path, session, origin, allowed)
}

#[tauri::command]
pub async fn fetch_markdown_image(
    document_path: String,
    session: String,
    source: String,
    webview: Webview,
    broker: State<'_, PathBroker>,
    images: State<'_, MarkdownRemoteImages>,
) -> Result<RemoteImage, String> {
    if webview.label() != "main" {
        return Err(NOT_MAIN.into());
    }
    images
        .0
        .fetch(broker.inner(), document_path, session, source)
        .await
}
