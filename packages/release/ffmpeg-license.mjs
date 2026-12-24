// The LGPL redistribution rule for a bundled ffmpeg or ffprobe, read from its own `-version` and `-encoders` output.
// One rule for every path that stages one (`sidecars` and `runtimeStage`).
export function ffmpegConfigurationProblem(configuration) {
  for (const flag of ["--disable-gpl", "--disable-nonfree"]) if (!configuration.includes(flag)) return `was not built with ${flag}; the LGPL redistribution terms do not hold`;
  const enabled = /--enable-(gpl|nonfree|libx264|libx265|libxvid|libfdk-aac)\b/.exec(configuration);
  return enabled ? `was built with --enable-${enabled[1]}; it cannot ship under the LGPL` : undefined;
}

export function ffmpegEncoderProblem(encoders) {
  const gpl = /\b(libx264|libx264rgb|libx265|libxvid|libfdk_aac)\b/.exec(encoders);
  return gpl ? `lists the ${gpl[1]} encoder; it cannot ship under the LGPL` : undefined;
}
