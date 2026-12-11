import { invoke } from "@tauri-apps/api/core";

async function start(): Promise<void> {
  const about = await invoke<string>("about");
  const app = document.querySelector<HTMLElement>("#app");
  if (app) {
    app.textContent = about;
  }
}

void start();
