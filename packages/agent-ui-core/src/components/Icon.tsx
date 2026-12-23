import { ArrowClockwise } from "@phosphor-icons/react/dist/icons/ArrowClockwise";
import { Clock } from "@phosphor-icons/react/dist/icons/Clock";
import { Cloud } from "@phosphor-icons/react/dist/icons/Cloud";
import { Command } from "@phosphor-icons/react/dist/icons/Command";
import { Copy } from "@phosphor-icons/react/dist/icons/Copy";
import { Cube } from "@phosphor-icons/react/dist/icons/Cube";
import { DownloadSimple } from "@phosphor-icons/react/dist/icons/DownloadSimple";
import { Flag } from "@phosphor-icons/react/dist/icons/Flag";
import { GithubLogo } from "@phosphor-icons/react/dist/icons/GithubLogo";
import { GridFour } from "@phosphor-icons/react/dist/icons/GridFour";
import { HardDrives } from "@phosphor-icons/react/dist/icons/HardDrives";
import { Image } from "@phosphor-icons/react/dist/icons/Image";
import { LinkSimple } from "@phosphor-icons/react/dist/icons/LinkSimple";
import { List } from "@phosphor-icons/react/dist/icons/List";
import { Minus } from "@phosphor-icons/react/dist/icons/Minus";
import { Paperclip } from "@phosphor-icons/react/dist/icons/Paperclip";
import { PaperPlaneTilt } from "@phosphor-icons/react/dist/icons/PaperPlaneTilt";
import { Pause } from "@phosphor-icons/react/dist/icons/Pause";
import { Play } from "@phosphor-icons/react/dist/icons/Play";
import { Pulse } from "@phosphor-icons/react/dist/icons/Pulse";
import { SlidersHorizontal } from "@phosphor-icons/react/dist/icons/SlidersHorizontal";
import { Sparkle } from "@phosphor-icons/react/dist/icons/Sparkle";
import { Square } from "@phosphor-icons/react/dist/icons/Square";
import { Target } from "@phosphor-icons/react/dist/icons/Target";
import { UploadSimple } from "@phosphor-icons/react/dist/icons/UploadSimple";
import type { Icon as PhosphorIcon } from "@phosphor-icons/react";
import { SUITE_GLYPHS } from "./suiteGlyphs.js";

export type IconName =
  | "folder"
  | "filter"
  | "fork"
  | "settings"
  | "tasks"
  | "activity"
  | "plus"
  | "refresh"
  | "close"
  | "minimize"
  | "maximize"
  | "search"
  | "terminal"
  | "cloud"
  | "git"
  | "key"
  | "lock"
  | "send"
  | "spark"
  | "user"
  | "chevron"
  | "branch"
  | "server"
  | "panel"
  | "panel-right"
  | "edit"
  | "trash"
  | "more"
  | "pause"
  | "play"
  | "flag"
  | "download"
  | "upload"
  | "copy"
  | "check"
  | "attachment"
  | "file"
  | "command"
  | "model"
  | "queue"
  | "stop"
  | "clock"
  | "diff"
  | "alert"
  | "image"
  | "link"
  | "document"
  | "package"
  | "github"
  | "skill"
  | "sun"
  | "moon"
  | "browser"
  | "mic"
  | "target"
  | "shield"
  | "chat"
  | "check-circle"
  | "x-circle"
  | "inbox"
  | "code"
  | "run"
  | "laptop"
  | "selector"
  | "compose"
  | "caret-right"
  | "changes"
  | "arrow-up"
  | "archive"
  | "back"
  | "arrow-right"
  | "arrow-left"
  | "bug"
  | "pull-request"
  | "gear";

const icons: Partial<Record<IconName, PhosphorIcon>> = {
  settings: SlidersHorizontal,
  activity: Pulse,
  refresh: ArrowClockwise,
  minimize: Minus,
  maximize: Square,
  cloud: Cloud,
  send: PaperPlaneTilt,
  spark: Sparkle,
  server: HardDrives,
  pause: Pause,
  play: Play,
  flag: Flag,
  download: DownloadSimple,
  upload: UploadSimple,
  copy: Copy,
  attachment: Paperclip,
  command: Command,
  model: GridFour,
  queue: List,
  clock: Clock,
  image: Image,
  link: LinkSimple,
  github: GithubLogo,
  skill: Cube,
  target: Target,
};

export default function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  const glyph = SUITE_GLYPHS[name];
  if (glyph) {
    return (
      <svg
        aria-hidden="true"
        width={size}
        height={size}
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.7"
        strokeLinecap="round"
        strokeLinejoin="round"
        className="shrink-0"
      >
        {glyph}
      </svg>
    );
  }
  const Glyph = icons[name];
  return Glyph ? (
    <Glyph size={size} weight="regular" color="currentColor" aria-hidden="true" />
  ) : null;
}
