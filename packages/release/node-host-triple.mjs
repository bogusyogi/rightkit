const NODE_ARCH = { x64: "x86_64", arm64: "aarch64" };
const NODE_OS = { darwin: "apple-darwin", win32: "pc-windows-msvc", linux: "unknown-linux-gnu" };

export function nodeHostTriple(platform = process.platform, arch = process.arch) {
  const cpu = NODE_ARCH[arch];
  const system = NODE_OS[platform];
  if (!cpu || !system) throw new Error(`cannot derive a target triple from ${platform}/${arch}; pass --target`);
  return `${cpu}-${system}`;
}
