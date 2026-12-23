import { commands } from "../host/commands.js";

let announced = false;

export function announceShellReady(): Promise<boolean> {
  if (announced) return Promise.resolve(true);
  announced = true;
  return new Promise<boolean>((resolve) => {
    window.setTimeout(() => {
      commands.shell_ready().then(
        () => resolve(true),
        () => {
          announced = false;
          resolve(false);
        },
      );
    }, 0);
  });
}
